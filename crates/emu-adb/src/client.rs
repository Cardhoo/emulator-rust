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

    #[error("ADB peer requires RSA authentication (not yet supported)")]
    AuthRequired,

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
}
