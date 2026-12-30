use std::io::Write;
use std::net::TcpStream;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{sync_channel, RecvTimeoutError, SyncSender, TrySendError};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::Duration;

use emu_input::{
    encode_virtio_touch, InputError, InputSink, LinuxInputEvent, TouchEvent,
};
use tracing::{debug, warn};

use crate::input::encode_input_event;

pub const INPUT_STREAM_MAGIC: [u8; 4] = *b"EIN1";

/// Non-blocking `InputSink` that forwards `TouchEvent`s over a bounded channel to a
/// background TCP writer speaking the compact `EIN1` VirtIO-input wire protocol.
///
/// The render/input thread never blocks on network I/O; when the channel is full,
/// events are dropped and counted rather than stalling frame pacing.
pub struct TcpVirtioInputSink {
    tx: SyncSender<TouchEvent>,
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
    sent: u64,
    dropped: Arc<AtomicU64>,
}

impl TcpVirtioInputSink {
    pub fn spawn(
        addr: String,
        queue_capacity: usize,
        max_x: u32,
        max_y: u32,
    ) -> Self {
        let cap = queue_capacity.max(16);
        let (tx, rx) = sync_channel::<TouchEvent>(cap);
        let stop = Arc::new(AtomicBool::new(false));
        let dropped = Arc::new(AtomicU64::new(0));

        let stop_bg = Arc::clone(&stop);
        let worker = thread::Builder::new()
            .name("emu-input-tcp".to_owned())
            .spawn(move || {
                let mut stream: Option<TcpStream> = None;
                let mut events = Vec::<LinuxInputEvent>::with_capacity(8);
                let mut frame = Vec::<u8>::with_capacity(64);

                while !stop_bg.load(Ordering::Relaxed) {
                    let touch = match rx.recv_timeout(Duration::from_millis(100)) {
                        Ok(t) => t,
                        Err(RecvTimeoutError::Timeout) => continue,
                        Err(RecvTimeoutError::Disconnected) => break,
                    };

                    if stream.is_none() {
                        match TcpStream::connect(&addr) {
                            Ok(s) => {
                                let _ = s.set_nodelay(true);
                                debug!(addr = %addr, "connected to EIN1 virtio-input endpoint");
                                stream = Some(s);
                            }
                            Err(err) => {
                                debug!(addr = %addr, error = %err, "input endpoint unavailable");
                                continue;
                            }
                        }
                    }

                    events.clear();
                    encode_virtio_touch(touch, max_x, max_y, &mut events);
                    frame.clear();
                    frame.extend_from_slice(&INPUT_STREAM_MAGIC);
                    frame.extend_from_slice(&(events.len() as u32).to_le_bytes());
                    for ev in &events {
                        frame.extend_from_slice(&encode_input_event(*ev));
                    }

                    if let Some(conn) = stream.as_mut() {
                        if let Err(err) = conn.write_all(&frame) {
                            warn!(addr = %addr, error = %err, "EIN1 write failed; reconnecting");
                            stream = None;
                        }
                    }
                }
            })
            .expect("spawn TCP virtio-input writer thread");

        Self {
            tx,
            stop,
            worker: Some(worker),
            sent: 0,
            dropped,
        }
    }

    pub fn stats(&self) -> (u64, u64) {
        (self.sent, self.dropped.load(Ordering::Relaxed))
    }
}

impl InputSink for TcpVirtioInputSink {
    fn send(&mut self, event: TouchEvent) -> Result<(), InputError> {
        match self.tx.try_send(event) {
            Ok(()) => {
                self.sent = self.sent.saturating_add(1);
                Ok(())
            }
            Err(TrySendError::Full(_)) => {
                self.dropped.fetch_add(1, Ordering::Relaxed);
                Ok(())
            }
            Err(TrySendError::Disconnected(_)) => {
                Err(InputError::Sink("input writer thread disconnected".to_owned()))
            }
        }
    }
}

impl Drop for TcpVirtioInputSink {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io::Read;
    use std::net::TcpListener;

    use super::*;
    use crate::input::{VirtioEventQueue, VIRTIO_INPUT_EVENT_SIZE};

    #[test]
    fn streams_ein1_packets_over_tcp() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();

        let server = thread::spawn(move || {
            let (mut sock, _) = listener.accept().unwrap();
            let mut hdr = [0u8; 8];
            sock.read_exact(&mut hdr).unwrap();
            assert_eq!(&hdr[0..4], &INPUT_STREAM_MAGIC);
            let count = u32::from_le_bytes(hdr[4..8].try_into().unwrap()) as usize;
            let mut payload = vec![0u8; count * VIRTIO_INPUT_EVENT_SIZE];
            sock.read_exact(&mut payload).unwrap();
            VirtioEventQueue::decode_wire_batch(&payload).unwrap()
        });

        let mut sink = TcpVirtioInputSink::spawn(addr.to_string(), 64, 32_767, 32_767);
        sink.send(TouchEvent::Down {
            slot: 1,
            x: 0.5,
            y: 0.5,
        })
        .unwrap();

        let events = server.join().unwrap();
        assert_eq!(events.len(), 5);
        assert_eq!(sink.stats().0, 1);
    }
}
