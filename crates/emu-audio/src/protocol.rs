use std::io::Read;
use std::net::TcpStream;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::Duration;

use tracing::{debug, warn};

use crate::output::AudioError;
use crate::ring::{AudioRingBuffer, PcmFormat};

/// Compact 16-byte PCM framing header matching `EFR1` (video) and `EIN1` (input).
pub const AUDIO_MAGIC: [u8; 4] = *b"EAU1";
pub const AUDIO_HEADER_LEN: usize = 16;
pub const MAX_AUDIO_PACKET_BYTES: usize = 1024 * 1024;

#[derive(Debug, Clone, PartialEq)]
pub struct AudioPacket {
    pub format: PcmFormat,
    pub samples: Vec<f32>,
}

pub fn encode_pcm_i16_packet(format: PcmFormat, samples: &[i16]) -> Result<Vec<u8>, AudioError> {
    let payload_len = samples.len() * 2;
    if payload_len > MAX_AUDIO_PACKET_BYTES {
        return Err(AudioError::Protocol(format!(
            "audio packet payload too large ({payload_len} bytes)"
        )));
    }
    let mut out = Vec::with_capacity(AUDIO_HEADER_LEN + payload_len);
    out.extend_from_slice(&AUDIO_MAGIC);
    out.extend_from_slice(&format.sample_rate.to_le_bytes());
    out.extend_from_slice(&format.channels.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(&(payload_len as u32).to_le_bytes());
    for &s in samples {
        out.extend_from_slice(&s.to_le_bytes());
    }
    Ok(out)
}

pub fn read_audio_packet<R: Read>(reader: &mut R) -> Result<AudioPacket, AudioError> {
    let mut hdr = [0u8; AUDIO_HEADER_LEN];
    reader.read_exact(&mut hdr)?;

    if hdr[0..4] != AUDIO_MAGIC {
        return Err(AudioError::Protocol("bad EAU1 audio magic".to_owned()));
    }
    let sample_rate = u32::from_le_bytes(hdr[4..8].try_into().unwrap());
    let channels = u16::from_le_bytes(hdr[8..10].try_into().unwrap());
    let bits = u16::from_le_bytes(hdr[10..12].try_into().unwrap());
    let payload_len = u32::from_le_bytes(hdr[12..16].try_into().unwrap()) as usize;

    if sample_rate == 0 || channels == 0 {
        return Err(AudioError::Protocol(
            "audio sample_rate and channels must be non-zero".to_owned(),
        ));
    }
    if payload_len > MAX_AUDIO_PACKET_BYTES {
        return Err(AudioError::Protocol(format!(
            "audio payload exceeds limit ({payload_len} bytes)"
        )));
    }

    let mut raw = vec![0u8; payload_len];
    reader.read_exact(&mut raw)?;

    let samples = match bits {
        16 if payload_len % 2 == 0 => {
            const INV_I16: f32 = 1.0_f32 / 32_768.0_f32;
            raw.chunks_exact(2)
                .map(|b| (i16::from_le_bytes([b[0], b[1]]) as f32) * INV_I16)
                .collect()
        }
        32 if payload_len % 4 == 0 => raw
            .chunks_exact(4)
            .map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
            .collect(),
        _ => {
            return Err(AudioError::Protocol(format!(
                "unsupported PCM format: {bits}-bit, {payload_len} bytes"
            )));
        }
    };

    Ok(AudioPacket {
        format: PcmFormat {
            sample_rate,
            channels,
        },
        samples,
    })
}

pub fn spawn_tcp_audio_source(
    addr: String,
    ring: AudioRingBuffer,
    stop: Arc<AtomicBool>,
) -> JoinHandle<()> {
    thread::Builder::new()
        .name("emu-audio-tcp".to_owned())
        .spawn(move || {
            while !stop.load(Ordering::Relaxed) {
                match TcpStream::connect(&addr) {
                    Ok(mut stream) => {
                        let _ = stream.set_nodelay(true);
                        let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
                        debug!(addr = %addr, "connected to EAU1 audio stream");
                        while !stop.load(Ordering::Relaxed) {
                            match read_audio_packet(&mut stream) {
                                Ok(pkt) => {
                                    ring.push_f32(&pkt.samples);
                                }
                                Err(AudioError::Io(ref e))
                                    if e.kind() == std::io::ErrorKind::WouldBlock
                                        || e.kind() == std::io::ErrorKind::TimedOut =>
                                {
                                    continue;
                                }
                                Err(err) => {
                                    warn!(addr = %addr, error = %err, "EAU1 audio stream ended");
                                    break;
                                }
                            }
                        }
                    }
                    Err(err) => {
                        debug!(addr = %addr, error = %err, "waiting for EAU1 audio endpoint");
                        thread::sleep(Duration::from_millis(500));
                    }
                }
            }
        })
        .expect("spawn audio tcp thread")
}

/// Generates a gentle sine wave into `ring` for host audio pipeline verification.
pub fn spawn_test_tone_source(
    freq_hz: f32,
    format: PcmFormat,
    ring: AudioRingBuffer,
    stop: Arc<AtomicBool>,
) -> JoinHandle<()> {
    thread::Builder::new()
        .name("emu-audio-tone".to_owned())
        .spawn(move || {
            let sr = format.sample_rate.max(8_000) as f32;
            let ch = format.channels.max(1) as usize;
            let chunk_frames = 256usize;
            let mut buf = vec![0.0_f32; chunk_frames * ch];
            let mut phase = 0.0_f32;
            let step = std::f32::consts::TAU * freq_hz / sr;

            while !stop.load(Ordering::Relaxed) {
                if ring.fill_ratio() > 0.75 {
                    thread::sleep(Duration::from_millis(2));
                    continue;
                }
                for frame in 0..chunk_frames {
                    let s = phase.sin() * 0.25_f32;
                    phase = (phase + step) % std::f32::consts::TAU;
                    let base = frame * ch;
                    for c in 0..ch {
                        buf[base + c] = s;
                    }
                }
                ring.push_f32(&buf);
            }
        })
        .expect("spawn audio tone thread")
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    #[test]
    fn eau1_i16_packet_roundtrips() {
        let fmt = PcmFormat {
            sample_rate: 48_000,
            channels: 2,
        };
        let encoded = encode_pcm_i16_packet(fmt, &[0, 16_384, -16_384, 0]).unwrap();
        assert_eq!(encoded.len(), AUDIO_HEADER_LEN + 8);

        let mut cursor = Cursor::new(encoded);
        let pkt = read_audio_packet(&mut cursor).unwrap();
        assert_eq!(pkt.format, fmt);
        assert_eq!(pkt.samples.len(), 4);
        assert!((pkt.samples[1] - 0.5).abs() < 1e-4);
        assert!((pkt.samples[2] + 0.5).abs() < 1e-4);
    }

    #[test]
    fn rejects_invalid_audio_magic() {
        let mut buf = vec![0u8; AUDIO_HEADER_LEN];
        buf[0..4].copy_from_slice(b"BAD!");
        let mut cursor = Cursor::new(buf);
        assert!(read_audio_packet(&mut cursor).is_err());
    }
}
