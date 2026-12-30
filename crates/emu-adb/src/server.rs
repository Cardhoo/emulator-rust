use std::fs;
use std::path::Path;
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::time::timeout;

use crate::client::{AdbError, DEFAULT_TIMEOUT};

pub const DEFAULT_ADB_SERVER_ADDR: &str = "127.0.0.1:5037";

/// Pure-Rust client for the standard ADB host server smart-socket protocol (`127.0.0.1:5037`).
///
/// Allows authenticated Android Play Store AVDs and USB/Wi-Fi devices managed by the host
/// `adb` daemon to be controlled without requiring raw unauthenticated `adbd` access.
#[derive(Debug, Clone)]
pub struct AdbServerClient {
    server_addr: String,
    io_timeout: Duration,
}

impl Default for AdbServerClient {
    fn default() -> Self {
        Self::new(DEFAULT_ADB_SERVER_ADDR)
    }
}

impl AdbServerClient {
    pub fn new(server_addr: impl Into<String>) -> Self {
        Self {
            server_addr: server_addr.into(),
            io_timeout: DEFAULT_TIMEOUT,
        }
    }

    pub fn with_timeout(mut self, io_timeout: Duration) -> Self {
        self.io_timeout = io_timeout;
        self
    }

    async fn connect_raw(&self) -> Result<TcpStream, AdbError> {
        let stream = timeout(self.io_timeout, TcpStream::connect(&self.server_addr))
            .await
            .map_err(|_| AdbError::Timeout)??;
        let _ = stream.set_nodelay(true);
        Ok(stream)
    }

    async fn send_request(&self, stream: &mut TcpStream, req: &str) -> Result<(), AdbError> {
        let framed = format!("{:04x}{req}", req.len());
        timeout(self.io_timeout, stream.write_all(framed.as_bytes()))
            .await
            .map_err(|_| AdbError::Timeout)??;
        timeout(self.io_timeout, stream.flush())
            .await
            .map_err(|_| AdbError::Timeout)??;
        self.expect_okay(stream).await
    }

    async fn expect_okay(&self, stream: &mut TcpStream) -> Result<(), AdbError> {
        let mut status = [0u8; 4];
        timeout(self.io_timeout, stream.read_exact(&mut status))
            .await
            .map_err(|_| AdbError::Timeout)??;
        match &status {
            b"OKAY" => Ok(()),
            b"FAIL" => {
                let msg = self.read_len_prefixed_string(stream).await?;
                Err(AdbError::CommandFailed(msg))
            }
            other => Err(AdbError::Protocol(format!(
                "expected OKAY/FAIL from adb server, got {:?}",
                String::from_utf8_lossy(other)
            ))),
        }
    }

    async fn read_len_prefixed_string(&self, stream: &mut TcpStream) -> Result<String, AdbError> {
        let mut hex_len = [0u8; 4];
        timeout(self.io_timeout, stream.read_exact(&mut hex_len))
            .await
            .map_err(|_| AdbError::Timeout)??;
        let len_str = std::str::from_utf8(&hex_len)
            .map_err(|_| AdbError::Protocol("non-UTF8 hex length from adb server".to_owned()))?;
        let len = usize::from_str_radix(len_str, 16)
            .map_err(|_| AdbError::Protocol(format!("invalid hex length '{len_str}'")))?;
        let mut buf = vec![0u8; len];
        timeout(self.io_timeout, stream.read_exact(&mut buf))
            .await
            .map_err(|_| AdbError::Timeout)??;
        Ok(String::from_utf8(buf)?)
    }

    async fn open_transport(&self, serial: Option<&str>) -> Result<TcpStream, AdbError> {
        let mut stream = self.connect_raw().await?;
        let target = match serial {
            Some(s) if !s.trim().is_empty() => format!("host:transport:{s}"),
            _ => "host:transport-any".to_owned(),
        };
        self.send_request(&mut stream, &target).await?;
        Ok(stream)
    }

    pub async fn list_devices(&self) -> Result<Vec<(String, String)>, AdbError> {
        let mut stream = self.connect_raw().await?;
        self.send_request(&mut stream, "host:devices").await?;
        let body = self.read_len_prefixed_string(&mut stream).await?;
        let mut devices = Vec::new();
        for line in body.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            if let Some((serial, state)) = trimmed.split_once('\t') {
                devices.push((serial.to_owned(), state.to_owned()));
            }
        }
        Ok(devices)
    }

    pub async fn exec_bytes(
        &self,
        serial: Option<&str>,
        service: &str,
    ) -> Result<Vec<u8>, AdbError> {
        let mut stream = self.open_transport(serial).await?;
        self.send_request(&mut stream, service).await?;
        let mut out = Vec::new();
        timeout(self.io_timeout, stream.read_to_end(&mut out))
            .await
            .map_err(|_| AdbError::Timeout)??;
        Ok(out)
    }

    pub async fn shell(&self, serial: Option<&str>, command: &str) -> Result<String, AdbError> {
        let bytes = self.exec_bytes(serial, &format!("shell:{command}")).await?;
        Ok(String::from_utf8(bytes)?)
    }

    pub async fn getprop(&self, serial: Option<&str>, property: &str) -> Result<String, AdbError> {
        let out = self.shell(serial, &format!("getprop {property}")).await?;
        Ok(out.trim().to_owned())
    }

    pub async fn screencap_png(&self, serial: Option<&str>) -> Result<Vec<u8>, AdbError> {
        self.exec_bytes(serial, "exec:screencap -p").await
    }

    pub async fn push_file(
        &self,
        serial: Option<&str>,
        local_path: &Path,
        remote_path: &str,
    ) -> Result<usize, AdbError> {
        let contents = fs::read(local_path)?;
        let mut stream = self.open_transport(serial).await?;
        self.send_request(&mut stream, "sync:").await?;

        let spec = format!("{remote_path},33188"); // 0o100644
        let mut send_req = Vec::with_capacity(8 + spec.len());
        send_req.extend_from_slice(b"SEND");
        send_req.extend_from_slice(&(spec.len() as u32).to_le_bytes());
        send_req.extend_from_slice(spec.as_bytes());
        timeout(self.io_timeout, stream.write_all(&send_req))
            .await
            .map_err(|_| AdbError::Timeout)??;

        const SYNC_CHUNK: usize = 65_536;
        for chunk in contents.chunks(SYNC_CHUNK) {
            let mut hdr = [0u8; 8];
            hdr[0..4].copy_from_slice(b"DATA");
            hdr[4..8].copy_from_slice(&(chunk.len() as u32).to_le_bytes());
            timeout(self.io_timeout, stream.write_all(&hdr))
                .await
                .map_err(|_| AdbError::Timeout)??;
            timeout(self.io_timeout, stream.write_all(chunk))
                .await
                .map_err(|_| AdbError::Timeout)??;
        }

        let mut done = [0u8; 8];
        done[0..4].copy_from_slice(b"DONE");
        timeout(self.io_timeout, stream.write_all(&done))
            .await
            .map_err(|_| AdbError::Timeout)??;
        timeout(self.io_timeout, stream.flush())
            .await
            .map_err(|_| AdbError::Timeout)??;

        let mut reply = [0u8; 8];
        timeout(self.io_timeout, stream.read_exact(&mut reply))
            .await
            .map_err(|_| AdbError::Timeout)??;

        let _ = stream.write_all(b"QUIT\0\0\0\0").await;

        if &reply[0..4] == b"OKAY" {
            Ok(contents.len())
        } else if &reply[0..4] == b"FAIL" {
            let msg_len = u32::from_le_bytes(reply[4..8].try_into().unwrap()) as usize;
            let mut msg_buf = vec![0u8; msg_len];
            let _ = stream.read_exact(&mut msg_buf).await;
            Err(AdbError::CommandFailed(
                String::from_utf8_lossy(&msg_buf).into_owned(),
            ))
        } else {
            Err(AdbError::Protocol("invalid sync status from adb server".to_owned()))
        }
    }

    pub async fn install_apk(
        &self,
        serial: Option<&str>,
        apk_path: &Path,
    ) -> Result<String, AdbError> {
        let filename = apk_path
            .file_name()
            .and_then(|n| n.to_str())
            .filter(|n| {
                n.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'_' || b == b'-')
            })
            .unwrap_or("app.apk");
        let remote = format!("/data/local/tmp/emu_install_{filename}");
        self.push_file(serial, apk_path, &remote).await?;
        let out = self.shell(serial, &format!("pm install -r {remote}")).await?;
        let _ = self.shell(serial, &format!("rm -f {remote}")).await;
        if !out.contains("Success") {
            return Err(AdbError::CommandFailed(out.trim().to_owned()));
        }
        Ok(out.trim().to_owned())
    }

    pub async fn launch_package(
        &self,
        serial: Option<&str>,
        package: &str,
    ) -> Result<String, AdbError> {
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
            .shell(
                serial,
                &format!("monkey -p {package} -c android.intent.category.LAUNCHER 1"),
            )
            .await?;
        Ok(out.trim().to_owned())
    }

    pub async fn input_tap(
        &self,
        serial: Option<&str>,
        x: u32,
        y: u32,
    ) -> Result<(), AdbError> {
        let _ = self.shell(serial, &format!("input tap {x} {y}")).await?;
        Ok(())
    }

    pub async fn set_display(
        &self,
        serial: Option<&str>,
        width: u32,
        height: u32,
        dpi: u32,
    ) -> Result<(), AdbError> {
        let _ = self
            .shell(serial, &format!("wm size {width}x{height}"))
            .await?;
        let _ = self.shell(serial, &format!("wm density {dpi}")).await?;
        Ok(())
    }
}
