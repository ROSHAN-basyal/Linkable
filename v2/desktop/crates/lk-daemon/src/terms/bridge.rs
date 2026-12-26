//! Connects one viewer on a phone with one host, frame by frame.
//!
//! Each direction holds a single frame and waits until it is written before it reads the next. A phone that is too
//! slow is therefore felt by its own host connection only, where the host drops the backlog and sends a fresh screen.

use super::{Fence, HOST_TIMEOUT, Terms};
use crate::wire;
use anyhow::{Result, bail};
use lk_proto::{
    Frame, FrameError,
    frame::aio,
    kind,
    msg::{ErrorCode, FromHost, PhoneAttach, SNAPSHOT_MORE, ToHost, ViewerKind},
};
use std::{io, ops::RangeInclusive};
use tokio::{
    io::{AsyncRead, AsyncWrite},
    net::UnixStream,
    sync::Notify,
    time,
};

const COLS: RangeInclusive<u16> = 10..=500;
const ROWS: RangeInclusive<u16> = 3..=300;
/// All parts of one snapshot together (PROTOCOL.md 4.1).
const MAX_SNAPSHOT: usize = 8 * 1024 * 1024;

impl Terms {
    /// Input reaches the host only through `fence`, which is also asked before each frame to the phone.
    pub(crate) async fn serve(
        &self,
        phone: &mut (impl AsyncRead + AsyncWrite + Unpin),
        fence: Fence<'_>,
    ) -> Result<()> {
        let frame = time::timeout(HOST_TIMEOUT, aio::read(phone)).await?.map_err(wire::frame_error)?;
        let PhoneAttach::Attach { term, cols, rows } = frame.parse().map_err(wire::frame_error)?;
        let (cols, rows) = clamp(cols, rows);
        let Ok(mut host) = self.connect(&term).await else { return Err(wire::error(ErrorCode::NotFound)) };
        let attach = Frame::json(&ToHost::Attach { viewer: ViewerKind::Phone, cols, rows })?;
        if !time::timeout(HOST_TIMEOUT, write_fenced(&host, &attach, fence)).await?? {
            return Ok(());
        }

        let (mut from_phone, mut to_phone) = tokio::io::split(phone);
        let (mut from_host, to_host) = host.split();
        let input = async {
            loop {
                let frame = aio::read(&mut from_phone).await.map_err(wire::frame_error)?;
                let Some(frame) = from_viewer(frame)? else { continue };
                if !write_fenced(to_host.as_ref(), &frame, fence).await? {
                    return Ok(());
                }
            }
        };
        let stop = Notify::new();
        let output = async {
            let mut snapshot = 0;
            loop {
                let frame = tokio::select! {
                    biased;
                    _ = stop.notified() => return Ok(()),
                    frame = aio::read(&mut from_host) => match frame {
                        Err(FrameError::Io(error)) if disconnected(&error) => return Ok(()),
                        frame => frame?,
                    },
                };
                let Some((frame, last)) = from_host_frame(frame, &term, &mut snapshot)? else { continue };
                if !fence(&mut || ()) {
                    return Ok(());
                }
                aio::write(&mut to_phone, &frame).await?;
                if last {
                    return Ok(());
                }
            }
        };
        tokio::pin!(output);
        tokio::select! {
            result = &mut output => result,
            result = input => match result {
                Err(error) if wire::is_protocol(&error) => {
                    // The error has to be a frame of its own, so the output finishes the one it is writing first.
                    stop.notify_one();
                    time::timeout(HOST_TIMEOUT, &mut output).await??;
                    Err(error)
                }
                result => result,
            },
        }
    }
}

/// Write a frame to a host, and stop in the middle when the right to do so is gone. A host never acts on part of a frame,
/// so nothing typed before a permission was switched off can take effect after it.
pub(super) async fn write_fenced(host: &UnixStream, frame: &Frame, fence: Fence<'_>) -> Result<bool> {
    let bytes = frame.encode()?;
    let mut rest = bytes.as_slice();
    while !rest.is_empty() {
        host.writable().await?;
        let mut written = Ok(0);
        if !fence(&mut || written = host.try_write(rest)) {
            return Ok(false);
        }
        match written {
            Ok(count) => rest = &rest[count..],
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
            Err(error) => return Err(error.into()),
        }
    }
    Ok(true)
}

/// Only typing and the messages of 4.1 go to the host. They are written anew, so nothing hides in extra fields.
fn from_viewer(frame: Frame) -> Result<Option<Frame>> {
    if frame.kind == kind::INPUT {
        return Ok(Some(frame));
    }
    match frame.parse::<ToHost>().map_err(wire::frame_error)? {
        ToHost::Unknown | ToHost::Share { .. } => Ok(None),
        ToHost::Attach { .. } => Err(wire::bad_request()),
        ToHost::Resize { cols, rows } => {
            let (cols, rows) = clamp(cols, rows);
            Ok(Some(Frame::json(&ToHost::Resize { cols, rows })?))
        }
        message => Ok(Some(Frame::json(&message)?)),
    }
}

/// What the phone gets to see, and whether it is the last frame. `snapshot` counts the parts of the present snapshot.
fn from_host_frame(frame: Frame, term: &str, snapshot: &mut usize) -> Result<Option<(Frame, bool)>> {
    let last = match frame.kind {
        kind::OUTPUT => false,
        kind::SNAPSHOT => {
            let Some(([a, b, c, d], _)) = frame.payload.split_first_chunk() else { bail!("Short snapshot") };
            let (cols, rows) = (u16::from_be_bytes([*a, *b]), u16::from_be_bytes([*c, *d]));
            if cols & !SNAPSHOT_MORE == 0 || rows == 0 {
                bail!("Empty snapshot");
            }
            *snapshot += frame.payload.len();
            if *snapshot > MAX_SNAPSHOT {
                bail!("The snapshot is too large");
            }
            if cols & SNAPSHOT_MORE == 0 {
                *snapshot = 0;
            }
            false
        }
        kind::JSON => match frame.parse::<FromHost>()? {
            FromHost::Meta { info, .. } if info.id != term => bail!("Meta of another terminal"),
            FromHost::Meta { .. } | FromHost::Size { .. } => false,
            FromHost::Exit { .. } | FromHost::Error { .. } => true,
            // Alerts reach the phone on its control connection.
            FromHost::Alert { .. } | FromHost::AlertClear | FromHost::Sharing { .. } | FromHost::Unknown => {
                return Ok(None);
            }
        },
        _ => return Ok(None),
    };
    Ok(Some((frame, last)))
}

/// A folded or tiny phone may ask for a size no program can use. It gets the nearest one that works.
fn clamp(cols: u16, rows: u16) -> (u16, u16) {
    (cols.clamp(*COLS.start(), *COLS.end()), rows.clamp(*ROWS.start(), *ROWS.end()))
}

fn disconnected(error: &io::Error) -> bool {
    matches!(error.kind(), io::ErrorKind::UnexpectedEof | io::ErrorKind::BrokenPipe | io::ErrorKind::ConnectionReset)
}
