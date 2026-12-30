use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use emu_adb::{AdbClient, AdbError};
use thiserror::Error;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;
use tracing::{debug, warn};

use crate::frame::{Frame, FrameRingBuffer, PixelFormat};

pub const RAW_FRAME_MAGIC: [u8; 4] = *b"EFR1";
pub const RAW_FRAME_HEADER_LEN: usize = 20;
pub const MAX_FRAME_BYTES: usize = 32 * 1024 * 1024;

#[derive(Debug, Error)]
pub enum GfxError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("ADB error: {0}")]
    Adb(#[from] AdbError),

    #[error("invalid frame: {0}")]
    InvalidFrame(String),

    #[error("frame payload exceeds limit ({0} bytes)")]
    PayloadTooLarge(usize),

    #[error("window error: {0}")]
    Window(String),

    #[error("GPU initialization error: {0}")]
    Gpu(String),
}

pub fn encode_raw_frame(frame: &Frame) -> Result<Vec<u8>, GfxError> {
    frame.validate()?;
    if frame.bytes.len() > MAX_FRAME_BYTES {
        return Err(GfxError::PayloadTooLarge(frame.bytes.len()));
    }
    let mut out = Vec::with_capacity(RAW_FRAME_HEADER_LEN + frame.bytes.len());
    out.extend_from_slice(&RAW_FRAME_MAGIC);
    out.extend_from_slice(&frame.width.to_le_bytes());
    out.extend_from_slice(&frame.height.to_le_bytes());
    out.extend_from_slice(&(frame.format as u32).to_le_bytes());
    out.extend_from_slice(&(frame.bytes.len() as u32).to_le_bytes());
    out.extend_from_slice(&frame.bytes);
    Ok(out)
}

pub async fn write_raw_frame<W: AsyncWrite + Unpin>(
    writer: &mut W,
    frame: &Frame,
) -> Result<(), GfxError> {
    let bytes = encode_raw_frame(frame)?;
    writer.write_all(&bytes).await?;
    writer.flush().await?;
    Ok(())
}

pub async fn read_raw_frame<R: AsyncRead + Unpin>(
    reader: &mut R,
    seq: u64,
    ring: Option<&FrameRingBuffer>,
) -> Result<Frame, GfxError> {
    let mut header = [0u8; RAW_FRAME_HEADER_LEN];
    reader.read_exact(&mut header).await?;

    if header[0..4] != RAW_FRAME_MAGIC {
        return Err(GfxError::InvalidFrame("bad raw frame magic".to_owned()));
    }
    let width = u32::from_le_bytes(header[4..8].try_into().unwrap());
    let height = u32::from_le_bytes(header[8..12].try_into().unwrap());
    let fmt_raw = u32::from_le_bytes(header[12..16].try_into().unwrap());
    let byte_len = u32::from_le_bytes(header[16..20].try_into().unwrap()) as usize;

    let format = PixelFormat::from_u32(fmt_raw)
        .ok_or_else(|| GfxError::InvalidFrame(format!("unsupported pixel format id {fmt_raw}")))?;

    if byte_len > MAX_FRAME_BYTES {
        return Err(GfxError::PayloadTooLarge(byte_len));
    }

    let expected = Frame::expected_len(width, height, format)
        .ok_or_else(|| GfxError::InvalidFrame("frame dimensions overflow".to_owned()))?;
    if byte_len != expected {
        return Err(GfxError::InvalidFrame(format!(
            "header byte_len {byte_len} does not match {width}x{height} ({expected})"
        )));
    }

    let mut bytes = match ring {
        Some(r) => r.take_reusable(byte_len),
        None => vec![0u8; byte_len],
    };
    reader.read_exact(&mut bytes).await?;

    Ok(Frame {
        width,
        height,
        format,
        bytes,
        seq,
        captured_at: Instant::now(),
    })
}

/// Parses raw output of Android's `screencap` command (12-byte v1 or 16-byte v2 header).
pub fn parse_adb_screencap(raw: &[u8], seq: u64) -> Result<Frame, GfxError> {
    if raw.len() < 12 {
        return Err(GfxError::InvalidFrame(
            "screencap buffer shorter than 12-byte header".to_owned(),
        ));
    }
    let width = u32::from_le_bytes(raw[0..4].try_into().unwrap());
    let height = u32::from_le_bytes(raw[4..8].try_into().unwrap());
    let format_id = u32::from_le_bytes(raw[8..12].try_into().unwrap());

    // Android PixelFormat::RGBA_8888 == 1, BGRA_8888 == 5.
    let format = match format_id {
        1 => PixelFormat::Rgba8,
        5 => PixelFormat::Bgra8,
        other => {
            return Err(GfxError::InvalidFrame(format!(
                "unsupported screencap pixel format {other}"
            )));
        }
    };

    let expected = Frame::expected_len(width, height, format)
        .ok_or_else(|| GfxError::InvalidFrame("screencap dimensions overflow".to_owned()))?;

    let payload_offset = if raw.len() == 12 + expected {
        12
    } else if raw.len() == 16 + expected {
        16
    } else {
        return Err(GfxError::InvalidFrame(format!(
            "unexpected screencap size {} for {}x{} (expected {} or {})",
            raw.len(),
            width,
            height,
            12 + expected,
            16 + expected
        )));
    };

    Ok(Frame {
        width,
        height,
        format,
        bytes: raw[payload_offset..].to_vec(),
        seq,
        captured_at: Instant::now(),
    })
}

/// Low-overhead animated test pattern generator for verifying frame pacing and latency.
pub struct SyntheticFrameGenerator {
    width: u32,
    height: u32,
    seq: u64,
}

impl SyntheticFrameGenerator {
    pub fn new(width: u32, height: u32) -> Self {
        Self {
            width: width.max(1),
            height: height.max(1),
            seq: 0,
        }
    }

    pub fn next_frame(&mut self, ring: &FrameRingBuffer) -> Frame {
        self.seq = self.seq.wrapping_add(1);
        let required = (self.width as usize) * (self.height as usize) * 4;
        let mut bytes = ring.take_reusable(required);

        let w = self.width as usize;
        let h = self.height as usize;
        let bar_x = ((self.seq as usize) * 8) % w.max(1);
        let bar_width = (w / 48).max(4);
        let phase = (self.seq & 0xFF) as u8;

        for y in 0..h {
            let row_off = y * w * 4;
            let row_g = ((y * 180) / h.max(1)) as u8;
            let is_hgrid = y % 64 == 0;
            for x in 0..w {
                let idx = row_off + x * 4;
                let dist = x.abs_diff(bar_x);
                if dist < bar_width {
                    bytes[idx] = 240;
                    bytes[idx + 1] = 250;
                    bytes[idx + 2] = 255;
                    bytes[idx + 3] = 255;
                } else if is_hgrid || x % 64 == 0 {
                    bytes[idx] = 44;
                    bytes[idx + 1] = 68;
                    bytes[idx + 2] = 96;
                    bytes[idx + 3] = 255;
                } else {
                    let r = (((x * 160) / w.max(1)) as u8).wrapping_add(phase / 4);
                    bytes[idx] = r / 2 + 12;
                    bytes[idx + 1] = row_g / 2 + 20;
                    bytes[idx + 2] = 68u8.wrapping_add(phase / 3);
                    bytes[idx + 3] = 255;
                }
            }
        }

        Frame {
            width: self.width,
            height: self.height,
            format: PixelFormat::Rgba8,
            bytes,
            seq: self.seq,
            captured_at: Instant::now(),
        }
    }
}

pub fn spawn_synthetic_source(
    width: u32,
    height: u32,
    target_fps: Arc<AtomicU32>,
    ring: FrameRingBuffer,
    stop: Arc<AtomicBool>,
) -> JoinHandle<()> {
    thread::Builder::new()
        .name("emu-synthetic-src".to_owned())
        .spawn(move || {
            let mut gen = SyntheticFrameGenerator::new(width, height);
            let mut next_tick = Instant::now();
            while !stop.load(Ordering::Relaxed) {
                let fps = target_fps.load(Ordering::Relaxed).clamp(1, 240);
                let interval = Duration::from_secs_f64(1.0 / fps as f64);
                let frame = gen.next_frame(&ring);
                ring.publish(frame);
                next_tick += interval;
                let now = Instant::now();
                if next_tick > now {
                    thread::sleep(next_tick - now);
                } else {
                    next_tick = now;
                }
            }
        })
        .expect("spawn synthetic frame source thread")
}

pub fn spawn_raw_tcp_source(
    addr: String,
    ring: FrameRingBuffer,
    stop: Arc<AtomicBool>,
) -> JoinHandle<()> {
    thread::Builder::new()
        .name("emu-tcp-src".to_owned())
        .spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("build tcp frame source runtime");
            rt.block_on(async move {
                let mut seq = 0u64;
                while !stop.load(Ordering::Relaxed) {
                    match TcpStream::connect(&addr).await {
                        Ok(mut stream) => {
                            let _ = stream.set_nodelay(true);
                            debug!(addr = %addr, "connected to raw framebuffer stream");
                            while !stop.load(Ordering::Relaxed) {
                                seq = seq.wrapping_add(1);
                                match read_raw_frame(&mut stream, seq, Some(&ring)).await {
                                    Ok(frame) => ring.publish(frame),
                                    Err(err) => {
                                        warn!(addr = %addr, error = %err, "raw frame stream ended");
                                        break;
                                    }
                                }
                            }
                        }
                        Err(err) => {
                            debug!(addr = %addr, error = %err, "waiting for raw frame server");
                            tokio::time::sleep(Duration::from_millis(500)).await;
                        }
                    }
                }
            });
        })
        .expect("spawn tcp frame source thread")
}

pub fn spawn_adb_screencap_source(
    addr: String,
    target_fps: u32,
    ring: FrameRingBuffer,
    stop: Arc<AtomicBool>,
) -> JoinHandle<()> {
    let fps = target_fps.clamp(1, 30);
    let interval = Duration::from_secs_f64(1.0 / fps as f64);
    thread::Builder::new()
        .name("emu-adb-src".to_owned())
        .spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("build adb frame source runtime");
            rt.block_on(async move {
                let mut seq = 0u64;
                while !stop.load(Ordering::Relaxed) {
                    match AdbClient::connect(&addr).await {
                        Ok(mut client) => {
                            debug!(addr = %addr, "connected to ADB screencap source");
                            while !stop.load(Ordering::Relaxed) {
                                let tick = Instant::now();
                                match client.screencap_raw().await {
                                    Ok(raw) => {
                                        seq = seq.wrapping_add(1);
                                        match parse_adb_screencap(&raw, seq) {
                                            Ok(frame) => ring.publish(frame),
                                            Err(err) => {
                                                warn!(error = %err, "failed to parse ADB screencap");
                                            }
                                        }
                                    }
                                    Err(err) => {
                                        warn!(addr = %addr, error = %err, "ADB screencap failed");
                                        break;
                                    }
                                }
                                let elapsed = tick.elapsed();
                                if elapsed < interval {
                                    tokio::time::sleep(interval - elapsed).await;
                                }
                            }
                        }
                        Err(err) => {
                            debug!(addr = %addr, error = %err, "waiting for ADB endpoint");
                            tokio::time::sleep(Duration::from_millis(750)).await;
                        }
                    }
                }
            });
        })
        .expect("spawn adb frame source thread")
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    #[tokio::test]
    async fn raw_frame_roundtrips_over_stream() {
        let frame = Frame {
            width: 4,
            height: 2,
            format: PixelFormat::Bgra8,
            bytes: (0u8..32).collect(),
            seq: 9,
            captured_at: Instant::now(),
        };
        let encoded = encode_raw_frame(&frame).unwrap();
        assert_eq!(encoded.len(), RAW_FRAME_HEADER_LEN + 32);

        let mut cursor = Cursor::new(encoded);
        let decoded = read_raw_frame(&mut cursor, 9, None).await.unwrap();
        assert_eq!(decoded.width, frame.width);
        assert_eq!(decoded.height, frame.height);
        assert_eq!(decoded.format, frame.format);
        assert_eq!(decoded.bytes, frame.bytes);
    }

    #[tokio::test]
    async fn raw_frame_rejects_bad_magic() {
        let mut buf = vec![0u8; RAW_FRAME_HEADER_LEN];
        buf[0..4].copy_from_slice(b"NOPE");
        let mut cursor = Cursor::new(buf);
        assert!(read_raw_frame(&mut cursor, 1, None).await.is_err());
    }

    #[test]
    fn parses_adb_screencap_v1_and_v2_headers() {
        let mut v1 = Vec::new();
        v1.extend_from_slice(&2u32.to_le_bytes());
        v1.extend_from_slice(&2u32.to_le_bytes());
        v1.extend_from_slice(&1u32.to_le_bytes());
        v1.extend_from_slice(&[0xAA; 16]);
        let f1 = parse_adb_screencap(&v1, 1).unwrap();
        assert_eq!((f1.width, f1.height, f1.format), (2, 2, PixelFormat::Rgba8));
        assert_eq!(f1.bytes.len(), 16);

        let mut v2 = Vec::new();
        v2.extend_from_slice(&2u32.to_le_bytes());
        v2.extend_from_slice(&2u32.to_le_bytes());
        v2.extend_from_slice(&5u32.to_le_bytes());
        v2.extend_from_slice(&0u32.to_le_bytes()); // colorspace
        v2.extend_from_slice(&[0x55; 16]);
        let f2 = parse_adb_screencap(&v2, 2).unwrap();
        assert_eq!((f2.width, f2.height, f2.format), (2, 2, PixelFormat::Bgra8));
        assert_eq!(f2.bytes.len(), 16);
    }

    #[test]
    fn synthetic_generator_produces_valid_frames() {
        let ring = FrameRingBuffer::new(2);
        let mut gen = SyntheticFrameGenerator::new(64, 32);
        let frame = gen.next_frame(&ring);
        assert!(frame.validate().is_ok());
        assert_eq!(frame.seq, 1);
    }
}
