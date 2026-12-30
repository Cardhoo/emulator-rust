use std::fs;
use std::path::Path;
use std::time::Duration;

use thiserror::Error;
use tokio::net::TcpStream;
use tokio::time::timeout;
use tracing::debug;

use crate::protocol::{command_name, AdbPacket, A_AUTH, A_CLSE, A_CNXN, A_OKAY, A_WRTE};

pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(10);
pub const MAX_STREAM_BYTES: usize = 64 * 1024 * 1024;

#[derive(Debug, Error)]
pub enum AdbError {
    #[error("ADB I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("ADB connection timed out")]
    Timeout,

    #[error("ADB protocol error: {0}")]
    Protocol(String),

    #[error("ADB payload exceeds maximum size ({0} bytes)")]
    PayloadTooLarge(usize),

    #[error("ADB peer requires RSA authentication (use standard adb auth or an unauthenticated debug endpoint)")]
    AuthRequired,

    #[error("invalid argument: {0}")]
    InvalidArgument(String),

    #[error("ADB command failed: {0}")]
    CommandFailed(String),

    #[error("ADB stream closed unexpectedly before response")]
    StreamClosed,

    #[error("ADB response contained invalid UTF-8: {0}")]
    Utf8(#[from] std::string::FromUtf8Error),
}

#[derive(Debug)]
pub struct AdbClient {
    stream: TcpStream,
    banner: String,
    next_local_id: u32,
    io_timeout: Duration,
}

impl AdbClient {
    pub async fn connect(addr: &str) -> Result<Self, AdbError> {
        Self::connect_with_timeout(addr, DEFAULT_TIMEOUT).await
    }

    pub async fn connect_with_timeout(addr: &str, io_timeout: Duration) -> Result<Self, AdbError> {
        let mut stream = timeout(io_timeout, TcpStream::connect(addr))
            .await
            .map_err(|_| AdbError::Timeout)??;
        let _ = stream.set_nodelay(true);

        let cnxn = AdbPacket::cnxn("host::");
        timeout(io_timeout, cnxn.write_to(&mut stream))
            .await
            .map_err(|_| AdbError::Timeout)??;

        let reply = timeout(io_timeout, AdbPacket::read_from(&mut stream))
            .await
            .map_err(|_| AdbError::Timeout)??;

        match reply.command {
            A_CNXN => {
                let banner = String::from_utf8_lossy(&reply.data)
                    .trim_end_matches('\0')
                    .to_owned();
                debug!(addr = %addr, banner = %banner, "ADB handshake complete");
                Ok(Self {
                    stream,
                    banner,
                    next_local_id: 1,
                    io_timeout,
                })
            }
            A_AUTH => Err(AdbError::AuthRequired),
            other => Err(AdbError::Protocol(format!(
                "expected CNXN during handshake, got {}",
                command_name(other)
            ))),
        }
    }

    pub fn banner(&self) -> &str {
        &self.banner
    }

    pub async fn open_stream(&mut self, destination: &str) -> Result<Vec<u8>, AdbError> {
        let local_id = self.next_local_id;
        self.next_local_id = self.next_local_id.wrapping_add(1).max(1);

        let open_pkt = AdbPacket::open(local_id, destination);
        timeout(self.io_timeout, open_pkt.write_to(&mut self.stream))
            .await
            .map_err(|_| AdbError::Timeout)??;

        let pkt = timeout(self.io_timeout, AdbPacket::read_from(&mut self.stream))
            .await
            .map_err(|_| AdbError::Timeout)??;
        let remote_id = match pkt.command {
            A_OKAY if pkt.arg1 == local_id => pkt.arg0,
            A_CLSE if pkt.arg1 == local_id => return Err(AdbError::StreamClosed),
            other => {
                return Err(AdbError::Protocol(format!(
                    "expected OKAY for stream {local_id}, got {}",
                    command_name(other)
                )));
            }
        };

        let mut output = Vec::new();
        loop {
            let pkt = timeout(self.io_timeout, AdbPacket::read_from(&mut self.stream))
                .await
                .map_err(|_| AdbError::Timeout)??;

            match pkt.command {
                A_WRTE if pkt.arg1 == local_id => {
                    if output.len() + pkt.data.len() > MAX_STREAM_BYTES {
                        return Err(AdbError::PayloadTooLarge(output.len() + pkt.data.len()));
                    }
                    output.extend_from_slice(&pkt.data);
                    let ack = AdbPacket::okay(local_id, remote_id);
                    timeout(self.io_timeout, ack.write_to(&mut self.stream))
                        .await
                        .map_err(|_| AdbError::Timeout)??;
                }
                A_CLSE if pkt.arg1 == local_id => {
                    let close = AdbPacket::clse(local_id, remote_id);
                    let _ = timeout(self.io_timeout, close.write_to(&mut self.stream)).await;
                    break;
                }
                A_OKAY if pkt.arg1 == local_id => continue,
                other => {
                    return Err(AdbError::Protocol(format!(
                        "unexpected packet {} while reading stream {local_id}",
                        command_name(other)
                    )));
                }
            }
        }

        Ok(output)
    }

    pub async fn shell(&mut self, command: &str) -> Result<String, AdbError> {
        let dest = format!("shell:{command}");
        let bytes = self.open_stream(&dest).await?;
        Ok(String::from_utf8(bytes)?)
    }

    pub async fn getprop(&mut self, property: &str) -> Result<String, AdbError> {
        let out = self.shell(&format!("getprop {property}")).await?;
        Ok(out.trim().to_owned())
    }

    pub async fn screencap_png(&mut self) -> Result<Vec<u8>, AdbError> {
        self.open_stream("exec:screencap -p").await
    }

    pub async fn screencap_raw(&mut self) -> Result<Vec<u8>, AdbError> {
        self.open_stream("exec:screencap").await
    }

    /// Opens an ADB stream and returns `(local_id, remote_id)`.
    async fn open_raw_stream(&mut self, destination: &str) -> Result<(u32, u32), AdbError> {
        let local_id = self.next_local_id;
        self.next_local_id = self.next_local_id.wrapping_add(1).max(1);

        let open_pkt = AdbPacket::open(local_id, destination);
        timeout(self.io_timeout, open_pkt.write_to(&mut self.stream))
            .await
            .map_err(|_| AdbError::Timeout)??;

        let pkt = timeout(self.io_timeout, AdbPacket::read_from(&mut self.stream))
            .await
            .map_err(|_| AdbError::Timeout)??;
        let remote_id = match pkt.command {
            A_OKAY if pkt.arg1 == local_id => pkt.arg0,
            A_CLSE if pkt.arg1 == local_id => return Err(AdbError::StreamClosed),
            other => {
                return Err(AdbError::Protocol(format!(
                    "expected OKAY for stream {local_id}, got {}",
                    command_name(other)
                )));
            }
        };
        Ok((local_id, remote_id))
    }

    async fn send_wrte_wait_okay(
        &mut self,
        local_id: u32,
        remote_id: u32,
        data: Vec<u8>,
    ) -> Result<(), AdbError> {
        let pkt = AdbPacket::wrte(local_id, remote_id, data);
        timeout(self.io_timeout, pkt.write_to(&mut self.stream))
            .await
            .map_err(|_| AdbError::Timeout)??;

        let ack = timeout(self.io_timeout, AdbPacket::read_from(&mut self.stream))
            .await
            .map_err(|_| AdbError::Timeout)??;
        match ack.command {
            A_OKAY if ack.arg1 == local_id => Ok(()),
            A_CLSE if ack.arg1 == local_id => Err(AdbError::StreamClosed),
            other => Err(AdbError::Protocol(format!(
                "expected OKAY after WRTE on stream {local_id}, got {}",
                command_name(other)
            ))),
        }
    }

    /// Pushes a local file to `remote_path` using the ADB `sync:` protocol.
    pub async fn push_file(
        &mut self,
        local_path: &Path,
        remote_path: &str,
    ) -> Result<usize, AdbError> {
        let contents = fs::read(local_path)?;
        let (local_id, remote_id) = self.open_raw_stream("sync:").await?;

        let spec = format!("{remote_path},33188"); // 0o100644
        let mut send_req = Vec::with_capacity(8 + spec.len());
        send_req.extend_from_slice(b"SEND");
        send_req.extend_from_slice(&(spec.len() as u32).to_le_bytes());
        send_req.extend_from_slice(spec.as_bytes());
        self.send_wrte_wait_okay(local_id, remote_id, send_req)
            .await?;

        const SYNC_CHUNK: usize = 65_536;
        for chunk in contents.chunks(SYNC_CHUNK) {
            let mut pkt = Vec::with_capacity(8 + chunk.len());
            pkt.extend_from_slice(b"DATA");
            pkt.extend_from_slice(&(chunk.len() as u32).to_le_bytes());
            pkt.extend_from_slice(chunk);
            self.send_wrte_wait_okay(local_id, remote_id, pkt).await?;
        }

        let mut done = Vec::with_capacity(8);
        done.extend_from_slice(b"DONE");
        done.extend_from_slice(&0u32.to_le_bytes());
        self.send_wrte_wait_okay(local_id, remote_id, done).await?;

        // Read sync status reply (`OKAY` + 4 bytes or `FAIL` + len + message).
        let mut status_buf = Vec::new();
        loop {
            let pkt = timeout(self.io_timeout, AdbPacket::read_from(&mut self.stream))
                .await
                .map_err(|_| AdbError::Timeout)??;
            match pkt.command {
                A_WRTE if pkt.arg1 == local_id => {
                    status_buf.extend_from_slice(&pkt.data);
                    let ack = AdbPacket::okay(local_id, remote_id);
                    timeout(self.io_timeout, ack.write_to(&mut self.stream))
                        .await
                        .map_err(|_| AdbError::Timeout)??;
                    if status_buf.len() >= 8 {
                        break;
                    }
                }
                A_CLSE if pkt.arg1 == local_id => break,
                other => {
                    return Err(AdbError::Protocol(format!(
                        "unexpected packet {} waiting for sync status",
                        command_name(other)
                    )));
                }
            }
        }

        let close = AdbPacket::clse(local_id, remote_id);
        let _ = timeout(self.io_timeout, close.write_to(&mut self.stream)).await;

        if status_buf.starts_with(b"OKAY") {
            Ok(contents.len())
        } else if status_buf.starts_with(b"FAIL") {
            let msg = if status_buf.len() > 8 {
                String::from_utf8_lossy(&status_buf[8..]).into_owned()
            } else {
                "unknown sync failure".to_owned()
            };
            Err(AdbError::CommandFailed(msg))
        } else {
            Err(AdbError::Protocol("missing sync OKAY/FAIL reply".to_owned()))
        }
    }

    /// Uploads a local APK and installs it on the Android guest via `pm install -r`.
    pub async fn install_apk(&mut self, apk_path: &Path) -> Result<String, AdbError> {
        let filename = apk_path
            .file_name()
            .and_then(|n| n.to_str())
            .filter(|n| {
                n.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'_' || b == b'-')
            })
            .unwrap_or("app.apk");
        let remote = format!("/data/local/tmp/emu_install_{filename}");
        self.push_file(apk_path, &remote).await?;
        let out = self.shell(&format!("pm install -r {remote}")).await?;
        let _ = self.shell(&format!("rm -f {remote}")).await;
        if !out.contains("Success") {
            return Err(AdbError::CommandFailed(out.trim().to_owned()));
        }
        Ok(out.trim().to_owned())
    }

    /// Launches an installed Android app package using its main launcher intent.
    pub async fn launch_package(&mut self, package: &str) -> Result<String, AdbError> {
        if package.is_empty()
            || !package
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'_')
        {
            return Err(AdbError::InvalidArgument(format!(
                "invalid Android package name '{package}'"
            )));
        }
        let out = self
            .shell(&format!(
                "monkey -p {package} -c android.intent.category.LAUNCHER 1"
            ))
            .await?;
        Ok(out.trim().to_owned())
    }

    /// Injects a single tap at guest pixel coordinates `(x, y)`.
    pub async fn input_tap(&mut self, x: u32, y: u32) -> Result<(), AdbError> {
        let _ = self.shell(&format!("input tap {x} {y}")).await?;
        Ok(())
    }

    /// Injects a swipe gesture from `(x1, y1)` to `(x2, y2)` over `duration_ms`.
    pub async fn input_swipe(
        &mut self,
        x1: u32,
        y1: u32,
        x2: u32,
        y2: u32,
        duration_ms: u32,
    ) -> Result<(), AdbError> {
        let _ = self
            .shell(&format!("input swipe {x1} {y1} {x2} {y2} {duration_ms}"))
            .await?;
        Ok(())
    }
}
