//! Length-prefixed frames (PROTOCOL.md 1.1), blocking and async.

use serde::{Serialize, de::DeserializeOwned};
use std::fmt;
use std::io::{self, Read, Write};

/// Largest payload of one frame.
pub const MAX_PAYLOAD: usize = 1024 * 1024;

pub mod kind {
    pub const JSON: u8 = 0x01;
    pub const DATA: u8 = 0x02;
    pub const INPUT: u8 = 0x10;
    pub const SNAPSHOT: u8 = 0x20;
    pub const OUTPUT: u8 = 0x21;
}

#[derive(Clone, PartialEq, Eq)]
pub struct Frame {
    pub kind: u8,
    pub payload: Vec<u8>,
}

/// Payloads can hold typed text or messages, so `Debug` shows only their size.
impl fmt::Debug for Frame {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Frame(kind={:#04x}, {} bytes)", self.kind, self.payload.len())
    }
}

#[derive(Debug)]
pub enum FrameError {
    Io(io::Error),
    /// Length was zero or above the maximum.
    BadLength(u32),
    BadJson(serde_json::Error),
    /// A JSON frame was expected.
    NotJson(u8),
}

impl fmt::Display for FrameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => write!(f, "connection: {e}"),
            Self::BadLength(n) => write!(f, "frame length {n} is not allowed"),
            // serde errors can quote the input, so only the position is shown.
            Self::BadJson(e) => write!(f, "invalid JSON message at column {}", e.column()),
            Self::NotJson(k) => write!(f, "expected a JSON frame, got kind {k:#04x}"),
        }
    }
}

impl std::error::Error for FrameError {}

impl From<io::Error> for FrameError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

fn payload_len(header: [u8; 4]) -> Result<usize, FrameError> {
    let len = u32::from_be_bytes(header);
    if len == 0 || len as usize > MAX_PAYLOAD + 1 {
        return Err(FrameError::BadLength(len));
    }
    Ok(len as usize - 1)
}

impl Frame {
    pub fn new(kind: u8, payload: impl Into<Vec<u8>>) -> Self {
        Self { kind, payload: payload.into() }
    }

    pub fn json<T: Serialize>(message: &T) -> Result<Self, FrameError> {
        Ok(Self { kind: kind::JSON, payload: serde_json::to_vec(message).map_err(FrameError::BadJson)? })
    }

    pub fn parse<T: DeserializeOwned>(&self) -> Result<T, FrameError> {
        if self.kind != kind::JSON {
            return Err(FrameError::NotJson(self.kind));
        }
        serde_json::from_slice(&self.payload).map_err(FrameError::BadJson)
    }

    /// Header and payload in one buffer, so a small frame is one packet.
    pub fn encode(&self) -> Result<Vec<u8>, FrameError> {
        if self.payload.len() > MAX_PAYLOAD {
            return Err(FrameError::BadLength(u32::try_from(self.payload.len()).unwrap_or(u32::MAX)));
        }
        let mut out = Vec::with_capacity(self.payload.len() + 5);
        out.extend_from_slice(&(self.payload.len() as u32 + 1).to_be_bytes());
        out.push(self.kind);
        out.extend_from_slice(&self.payload);
        Ok(out)
    }

    pub fn write_to(&self, w: &mut impl Write) -> Result<(), FrameError> {
        w.write_all(&self.encode()?)?;
        Ok(w.flush()?)
    }

    pub fn read_from(r: &mut impl Read) -> Result<Self, FrameError> {
        let mut header = [0u8; 4];
        r.read_exact(&mut header)?;
        let len = payload_len(header)?;
        let mut kind = [0u8; 1];
        r.read_exact(&mut kind)?;
        let mut payload = Vec::new();
        // `take` grows the buffer as bytes arrive: a lying length cannot reserve memory.
        if r.take(len as u64).read_to_end(&mut payload)? != len {
            return Err(FrameError::Io(io::ErrorKind::UnexpectedEof.into()));
        }
        Ok(Self { kind: kind[0], payload })
    }
}

/// Async versions. `read` is **not** cancel-safe: give each connection one reader task.
#[cfg(feature = "tokio")]
pub mod aio {
    use super::{Frame, FrameError, payload_len};
    use std::io;
    use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

    pub async fn read<R: AsyncRead + Unpin>(r: &mut R) -> Result<Frame, FrameError> {
        let mut header = [0u8; 4];
        r.read_exact(&mut header).await?;
        let len = payload_len(header)?;
        let kind = r.read_u8().await?;
        let mut payload = Vec::new();
        if r.take(len as u64).read_to_end(&mut payload).await? != len {
            return Err(FrameError::Io(io::ErrorKind::UnexpectedEof.into()));
        }
        Ok(Frame { kind, payload })
    }

    pub async fn write<W: AsyncWrite + Unpin>(w: &mut W, frame: &Frame) -> Result<(), FrameError> {
        w.write_all(&frame.encode()?).await?;
        Ok(w.flush().await?)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let frame = Frame::new(kind::OUTPUT, b"hi".to_vec());
        let bytes = frame.encode().unwrap();
        assert_eq!(bytes, [0, 0, 0, 3, 0x21, b'h', b'i']);
        assert_eq!(Frame::read_from(&mut bytes.as_slice()).unwrap(), frame);
    }

    #[test]
    fn empty_payload_is_allowed() {
        let bytes = Frame::new(kind::DATA, vec![]).encode().unwrap();
        assert_eq!(Frame::read_from(&mut bytes.as_slice()).unwrap().payload.len(), 0);
    }

    #[test]
    fn largest_frame_passes_and_one_more_fails() {
        let bytes = Frame::new(kind::DATA, vec![7; MAX_PAYLOAD]).encode().unwrap();
        assert_eq!(Frame::read_from(&mut bytes.as_slice()).unwrap().payload.len(), MAX_PAYLOAD);
        assert!(Frame::new(kind::DATA, vec![7; MAX_PAYLOAD + 1]).encode().is_err());
        let too_long = (MAX_PAYLOAD as u32 + 2).to_be_bytes();
        assert!(matches!(Frame::read_from(&mut too_long.as_slice()), Err(FrameError::BadLength(_))));
        assert!(matches!(Frame::read_from(&mut [0u8; 4].as_slice()), Err(FrameError::BadLength(0))));
    }

    #[test]
    fn truncated_frame_is_an_error() {
        assert!(Frame::read_from(&mut [0u8, 0, 0, 9, 1, b'{'].as_slice()).is_err());
    }

    #[tokio::test]
    async fn async_matches_sync() {
        let frame = Frame::new(kind::INPUT, vec![1, 2, 3]);
        let mut buffer = Vec::new();
        aio::write(&mut buffer, &frame).await.unwrap();
        assert_eq!(buffer, frame.encode().unwrap());
        assert_eq!(aio::read(&mut buffer.as_slice()).await.unwrap(), frame);
    }
}
