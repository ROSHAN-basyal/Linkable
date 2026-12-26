//! Small helpers around frames: errors that may be told to the peer, bounded writes, resumable reads.

use std::{fmt, io, time::Duration};

use lk_proto::{
    Frame, FrameError, MAX_PAYLOAD,
    frame::aio,
    msg::{ErrorCode, Welcome},
};
use serde::Serialize;
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite},
    time::timeout,
};

/// The same as TCP_USER_TIMEOUT: a phone that takes nothing for this long is gone.
const WRITE_LIMIT: Duration = Duration::from_secs(20);

#[derive(Debug)]
struct ProtocolError(ErrorCode);

impl fmt::Display for ProtocolError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(message(self.0))
    }
}

impl std::error::Error for ProtocolError {}

pub(crate) fn error(code: ErrorCode) -> anyhow::Error {
    ProtocolError(code).into()
}

pub(crate) fn bad_request() -> anyhow::Error {
    error(ErrorCode::BadRequest)
}

/// Whether the peer is told about this error.
pub(crate) fn is_protocol(error: &anyhow::Error) -> bool {
    error.is::<ProtocolError>()
}

pub(crate) fn frame_error(error: FrameError) -> anyhow::Error {
    match error {
        FrameError::Io(err) => err.into(),
        _ => bad_request(),
    }
}

fn message(code: ErrorCode) -> &'static str {
    match code {
        ErrorCode::NotPaired => "Pair this phone first.",
        ErrorCode::PairingClosed => "Open pairing on the PC.",
        ErrorCode::Busy => "Try again shortly.",
        ErrorCode::Version => "Linkable version 2 is required.",
        ErrorCode::BadRequest => "Invalid message.",
        ErrorCode::NotFound => "This item is no longer available.",
        ErrorCode::NotAllowed => "Permission is off on the PC.",
        ErrorCode::Internal => "Linkable could not complete the request.",
    }
}

pub(crate) async fn report(writer: &mut (impl AsyncWrite + Unpin), err: &anyhow::Error) {
    if let Some(ProtocolError(code)) = err.downcast_ref() {
        let _ = timeout(
            Duration::from_secs(1),
            json(writer, &Welcome::Error { code: *code, message: message(*code).into() }),
        )
        .await;
    }
}

pub(crate) async fn json(writer: &mut (impl AsyncWrite + Unpin), value: &impl Serialize) -> anyhow::Result<()> {
    timeout(WRITE_LIMIT, aio::write(writer, &Frame::json(value).map_err(frame_error)?)).await??;
    Ok(())
}

/// A select branch can be dropped at any await. Keep partial reads in the connection's reader.
#[derive(Default)]
pub(crate) struct Reader {
    header: [u8; 5],
    used: usize,
    payload: Vec<u8>,
}

impl Reader {
    pub(crate) async fn read(&mut self, source: &mut (impl AsyncRead + Unpin)) -> anyhow::Result<Frame> {
        while self.used < 4 {
            let received = source.read(&mut self.header[self.used..4]).await?;
            if received == 0 {
                return Err(io::Error::from(io::ErrorKind::UnexpectedEof).into());
            }
            self.used += received;
        }
        let len = u32::from_be_bytes([self.header[0], self.header[1], self.header[2], self.header[3]]) as usize;
        if len == 0 || len > MAX_PAYLOAD + 1 {
            return Err(bad_request());
        }
        if self.used == 4 {
            self.header[4] = source.read_u8().await?;
            self.used = 5;
        }
        let mut bytes = [0; 8192];
        while self.payload.len() < len - 1 {
            let needed = (len - 1 - self.payload.len()).min(bytes.len());
            let received = source.read(&mut bytes[..needed]).await?;
            if received == 0 {
                return Err(io::Error::from(io::ErrorKind::UnexpectedEof).into());
            }
            self.payload.extend_from_slice(&bytes[..received]);
        }
        self.used = 0;
        Ok(Frame::new(self.header[4], std::mem::take(&mut self.payload)))
    }
}
