use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

use crate::client::AdbError;

pub const HEADER_LEN: usize = 24;
pub const A_VERSION: u32 = 0x0100_0001;
pub const MAX_DATA: usize = 1024 * 1024;

pub const A_CNXN: u32 = u32::from_le_bytes(*b"CNXN");
pub const A_AUTH: u32 = u32::from_le_bytes(*b"AUTH");
pub const A_OPEN: u32 = u32::from_le_bytes(*b"OPEN");
pub const A_OKAY: u32 = u32::from_le_bytes(*b"OKAY");
pub const A_CLSE: u32 = u32::from_le_bytes(*b"CLSE");
pub const A_WRTE: u32 = u32::from_le_bytes(*b"WRTE");

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdbPacket {
    pub command: u32,
    pub arg0: u32,
    pub arg1: u32,
    pub data: Vec<u8>,
}

impl AdbPacket {
    pub fn new(command: u32, arg0: u32, arg1: u32, data: Vec<u8>) -> Self {
        Self {
            command,
            arg0,
            arg1,
            data,
        }
    }

    pub fn cnxn(identity: &str) -> Self {
        let mut data = identity.as_bytes().to_vec();
        if !data.ends_with(&[0]) {
            data.push(0);
        }
        Self::new(A_CNXN, A_VERSION, MAX_DATA as u32, data)
    }

    pub fn open(local_id: u32, destination: &str) -> Self {
        let mut data = destination.as_bytes().to_vec();
        data.push(0);
        Self::new(A_OPEN, local_id, 0, data)
    }

    pub fn okay(local_id: u32, remote_id: u32) -> Self {
        Self::new(A_OKAY, local_id, remote_id, Vec::new())
    }

    pub fn clse(local_id: u32, remote_id: u32) -> Self {
        Self::new(A_CLSE, local_id, remote_id, Vec::new())
    }

    pub fn wrte(local_id: u32, remote_id: u32, data: Vec<u8>) -> Self {
        Self::new(A_WRTE, local_id, remote_id, data)
    }

    pub fn encode(&self) -> Result<Vec<u8>, AdbError> {
        if self.data.len() > MAX_DATA {
            return Err(AdbError::PayloadTooLarge(self.data.len()));
        }
        let mut buf = Vec::with_capacity(HEADER_LEN + self.data.len());
        buf.extend_from_slice(&self.command.to_le_bytes());
        buf.extend_from_slice(&self.arg0.to_le_bytes());
        buf.extend_from_slice(&self.arg1.to_le_bytes());
        buf.extend_from_slice(&(self.data.len() as u32).to_le_bytes());
        buf.extend_from_slice(&payload_checksum(&self.data).to_le_bytes());
        buf.extend_from_slice(&(self.command ^ 0xFFFF_FFFF).to_le_bytes());
        buf.extend_from_slice(&self.data);
        Ok(buf)
    }

    pub async fn write_to<W: AsyncWrite + Unpin>(&self, writer: &mut W) -> Result<(), AdbError> {
        let bytes = self.encode()?;
        writer.write_all(&bytes).await?;
        writer.flush().await?;
        Ok(())
    }

    pub async fn read_from<R: AsyncRead + Unpin>(reader: &mut R) -> Result<Self, AdbError> {
        let mut header = [0u8; HEADER_LEN];
        reader.read_exact(&mut header).await?;

        let command = u32::from_le_bytes(header[0..4].try_into().unwrap());
        let arg0 = u32::from_le_bytes(header[4..8].try_into().unwrap());
        let arg1 = u32::from_le_bytes(header[8..12].try_into().unwrap());
        let data_len = u32::from_le_bytes(header[12..16].try_into().unwrap()) as usize;
        let checksum = u32::from_le_bytes(header[16..20].try_into().unwrap());
        let magic = u32::from_le_bytes(header[20..24].try_into().unwrap());

        if magic != (command ^ 0xFFFF_FFFF) {
            return Err(AdbError::Protocol(format!(
                "invalid packet magic: expected 0x{:08X}, got 0x{magic:08X}",
                command ^ 0xFFFF_FFFF
            )));
        }

        if data_len > MAX_DATA {
            return Err(AdbError::PayloadTooLarge(data_len));
        }

        let mut data = vec![0u8; data_len];
        if data_len > 0 {
            reader.read_exact(&mut data).await?;
        }

        // ADB protocol 0x0100_0001 (A_VERSION_SKIP_CHECKSUM) permits peers to send 0
        // in the checksum field to avoid redundant payload hashing over loopback/USB.
        let computed = payload_checksum(&data);
        if checksum != 0 && computed != checksum {
            return Err(AdbError::Protocol(format!(
                "checksum mismatch: expected 0x{checksum:08X}, got 0x{computed:08X}"
            )));
        }

        Ok(Self {
            command,
            arg0,
            arg1,
            data,
        })
    }
}

pub fn payload_checksum(data: &[u8]) -> u32 {
    data.iter().fold(0u32, |acc, &b| acc.wrapping_add(b as u32))
}

pub fn command_name(cmd: u32) -> &'static str {
    match cmd {
        A_CNXN => "CNXN",
        A_AUTH => "AUTH",
        A_OPEN => "OPEN",
        A_OKAY => "OKAY",
        A_CLSE => "CLSE",
        A_WRTE => "WRTE",
        _ => "UNKNOWN",
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    #[tokio::test]
    async fn packet_roundtrips_with_header_and_checksum() {
        let pkt = AdbPacket::wrte(7, 19, b"hello adb".to_vec());
        let encoded = pkt.encode().unwrap();
        assert_eq!(encoded.len(), HEADER_LEN + 9);

        let mut cursor = Cursor::new(encoded);
        let decoded = AdbPacket::read_from(&mut cursor).await.unwrap();
        assert_eq!(decoded, pkt);
    }

    #[tokio::test]
    async fn rejects_corrupted_magic() {
        let mut encoded = AdbPacket::okay(1, 2).encode().unwrap();
        encoded[20] ^= 0xFF;

        let mut cursor = Cursor::new(encoded);
        let err = AdbPacket::read_from(&mut cursor).await.unwrap_err();
        assert!(matches!(err, AdbError::Protocol(_)));
    }

    #[tokio::test]
    async fn accepts_zero_checksum_for_skip_checksum_peers() {
        let mut encoded = AdbPacket::wrte(1, 2, b"android-17".to_vec())
            .encode()
            .unwrap();
        encoded[16..20].copy_from_slice(&0u32.to_le_bytes());

        let mut cursor = Cursor::new(encoded);
        let decoded = AdbPacket::read_from(&mut cursor).await.unwrap();
        assert_eq!(decoded.data, b"android-17");
    }

    #[tokio::test]
    async fn rejects_corrupted_checksum() {
        let mut encoded = AdbPacket::wrte(1, 2, b"abc".to_vec()).encode().unwrap();
        encoded[HEADER_LEN] = b'z';

        let mut cursor = Cursor::new(encoded);
        let err = AdbPacket::read_from(&mut cursor).await.unwrap_err();
        assert!(matches!(err, AdbError::Protocol(_)));
    }

    #[test]
    fn rejects_oversized_payload() {
        let pkt = AdbPacket::wrte(1, 2, vec![0u8; MAX_DATA + 1]);
        let err = pkt.encode().unwrap_err();
        assert!(matches!(err, AdbError::PayloadTooLarge(_)));
    }
}
