//! The protocol on one `file` connection: one transfer after the other.

use std::io;
use std::time::Duration;

use anyhow::Result;
use lk_proto::msg::{BadFile, ErrorCode, FileMsg};
use lk_proto::{Frame, MAX_PAYLOAD, kind};
use tokio::io::{self as aio, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::{mpsc, oneshot, watch};
use tokio::time::timeout;

use crate::registry::Grant;

use super::pipeline::{self, Download, QUEUE_DEPTH, Upload};
use super::{
    Files, IncomingAttempt, Lease, PHONE_DISK_ERROR, Push, Receipt, SOURCE_CHANGED, bad_file, safe_name, valid_id, wire,
};

const FRAME_TIMEOUT: Duration = Duration::from_secs(30);
const IDLE_TIMEOUT: Duration = Duration::from_secs(150);

impl Files {
    pub(crate) async fn serve(&self, stream: &mut (impl AsyncRead + AsyncWrite + Unpin), grant: &Grant) -> Result<()> {
        let (mut reader, mut writer) = aio::split(stream);
        let mut frames = FileReader::default();
        loop {
            match frames.message(&mut reader, IDLE_TIMEOUT).await? {
                FileMsg::FilePush { id, name, size, mime, mtime } => {
                    if !valid_id(&id) || size.is_some_and(|size| size > pipeline::MAX_FILE_SIZE) || mime.len() > 255 {
                        return Err(wire::bad_request());
                    }
                    let push = Push { name: safe_name(&name), size, mime, mtime };
                    let lease = match self.begin_push(grant, &id, push.clone()).await {
                        Ok(IncomingAttempt::Receive(lease)) => lease,
                        Ok(IncomingAttempt::Acknowledge(receipt)) => {
                            if !acknowledge(&mut frames, &mut reader, &mut writer, receipt).await? {
                                self.forget_receipt(grant, &id);
                            }
                            continue;
                        }
                        Err(error) => {
                            wire::report(&mut writer, &error).await;
                            continue;
                        }
                    };
                    let mut stopped = lease.stopped.clone();
                    tokio::select! {
                        biased;
                        _ = wait_until_stopped(&mut stopped) => return Err(interrupted()),
                        result = self.upload(&mut frames, &mut reader, &mut writer, grant, lease, push) => result?,
                    }
                }
                FileMsg::FilePull { id, offset } => {
                    if !valid_id(&id) {
                        return Err(wire::bad_request());
                    }
                    let (lease, source, restart) = match self.begin_pull(grant, &id).await {
                        Ok(attempt) => attempt,
                        Err(error) => {
                            wire::report(&mut writer, &error).await;
                            continue;
                        }
                    };
                    let offset = if restart || offset > source.size { 0 } else { offset };
                    let mut stopped = lease.stopped.clone();
                    tokio::select! {
                        biased;
                        _ = wait_until_stopped(&mut stopped) => return Err(interrupted()),
                        result = self.download(&mut frames, &mut reader, &mut writer, lease, source, offset) => result?,
                    }
                }
                FileMsg::FileCancel { id } => {
                    self.cancel_for(grant, &id)?;
                }
                FileMsg::Unknown => {}
                _ => return Err(wire::bad_request()),
            }
        }
    }

    fn cancel_for(&self, grant: &Grant, id: &str) -> Result<()> {
        grant.run(|| self.cancel(id, Some(grant.phone()))).transpose().map(|_| ())
    }

    async fn upload(
        &self,
        frames: &mut FileReader,
        reader: &mut (impl AsyncRead + Unpin),
        writer: &mut (impl AsyncWrite + Unpin),
        grant: &Grant,
        lease: Lease,
        push: Push,
    ) -> Result<()> {
        let id = lease.key.id.clone();
        let (ready_tx, ready_rx) = oneshot::channel();
        let (commands, from_network) = mpsc::channel(QUEUE_DEPTH);
        let (recycle_tx, mut recycle_rx) = mpsc::channel(QUEUE_DEPTH + 1);
        let worker =
            tokio::task::spawn_blocking(move || pipeline::receive(lease, push, ready_tx, from_network, recycle_tx));
        let Ok(offset) = ready_rx.await else {
            // The folder cannot be used or the disk is full.
            return wire::json(writer, &FileMsg::FileBad { reason: BadFile::Disk }).await;
        };
        wire::json(writer, &FileMsg::FileGo { offset }).await?;
        loop {
            if frames.payload.capacity() == 0
                && let Ok(buffer) = recycle_rx.try_recv()
            {
                frames.payload = buffer;
                frames.payload.clear();
            }
            let frame = frames.read(reader, FRAME_TIMEOUT).await?;
            if frame.kind == kind::DATA {
                commands.send(Upload::Data(frame.payload)).await.map_err(|_| interrupted())?;
                continue;
            }
            let message = frame.parse::<FileMsg>().map_err(wire::frame_error)?;
            frames.reuse(frame);
            match message {
                FileMsg::FileEnd { sha256 } => {
                    commands.send(Upload::End(sha256)).await.map_err(|_| interrupted())?;
                    let reply = worker.await?.map_err(|_| wire::error(ErrorCode::Internal))?;
                    return wire::json(writer, &reply).await;
                }
                FileMsg::FileCancel { id: cancel_id } => {
                    self.cancel_for(grant, &cancel_id)?;
                    if id == cancel_id {
                        return Err(interrupted());
                    }
                }
                FileMsg::Unknown => {}
                _ => return Err(wire::bad_request()),
            }
        }
    }

    async fn download(
        &self,
        frames: &mut FileReader,
        reader: &mut (impl AsyncRead + Unpin),
        writer: &mut (impl AsyncWrite + Unpin),
        lease: Lease,
        source: pipeline::Source,
        offset: u64,
    ) -> Result<()> {
        let (event_tx, mut events) = mpsc::channel(QUEUE_DEPTH);
        let (recycle_tx, recycle_rx) = mpsc::channel(QUEUE_DEPTH + 1);
        let stopped = lease.stopped.clone();
        let disk_source = source.clone();
        let worker =
            tokio::task::spawn_blocking(move || pipeline::send(disk_source, offset, stopped, event_tx, recycle_rx));
        let writing = write_download(writer, &lease, source, offset, &mut events, recycle_tx);
        tokio::pin!(writing);
        let mut written = false;
        let mut reply = None;
        // The phone may give up in the middle, so its messages are read while the file is being written.
        loop {
            tokio::select! {
                biased;
                result = &mut writing, if !written => match result? {
                    Written::All => written = true,
                    Written::Nothing => {
                        lease.fail(SOURCE_CHANGED);
                        return Ok(());
                    }
                    Written::Part => {
                        // There is no way to take back what was sent. Only closing tells the phone.
                        lease.fail(SOURCE_CHANGED);
                        return Err(wire::error(ErrorCode::Internal));
                    }
                },
                message = frames.reply(reader, written), if reply.is_none() => match message? {
                    message @ (FileMsg::FileDone { .. } | FileMsg::FileBad { .. }) => reply = Some(message),
                    FileMsg::FileCancel { id } => {
                        self.cancel_for(&lease.grant, &id)?;
                        if id == lease.key.id {
                            return Err(interrupted());
                        }
                    }
                    FileMsg::Unknown => {}
                    _ => return Err(wire::bad_request()),
                }
            }
            if written && reply.is_some() {
                break;
            }
        }
        worker.await??;
        match reply {
            Some(FileMsg::FileDone { .. }) => lease.sent(),
            Some(FileMsg::FileBad { reason: BadFile::Disk }) => lease.bad(BadFile::Disk, PHONE_DISK_ERROR),
            Some(FileMsg::FileBad { reason }) => lease.bad(reason, bad_file(reason)),
            _ => return Err(wire::bad_request()),
        }
        Ok(())
    }
}

/// The phone may have lost `file_done` after the file was saved. Let it check and finish.
/// Returns false when the phone means another file by now.
async fn acknowledge(
    frames: &mut FileReader,
    reader: &mut (impl AsyncRead + Unpin),
    writer: &mut (impl AsyncWrite + Unpin),
    receipt: Receipt,
) -> Result<bool> {
    wire::json(writer, &FileMsg::FileGo { offset: receipt.size }).await?;
    loop {
        let reply = match frames.message(reader, FRAME_TIMEOUT).await? {
            FileMsg::FileEnd { sha256 } if receipt.sha256.eq_ignore_ascii_case(&sha256) => {
                FileMsg::FileDone { name: Some(receipt.name) }
            }
            FileMsg::FileEnd { .. } => FileMsg::FileBad { reason: BadFile::Hash },
            FileMsg::Unknown => continue,
            _ => return Err(wire::bad_request()),
        };
        wire::json(writer, &reply).await?;
        return Ok(matches!(reply, FileMsg::FileDone { .. }));
    }
}

enum Written {
    All,
    Part,
    /// The file could not be opened. The phone was told, and the connection is free for the next transfer.
    Nothing,
}

async fn write_download(
    writer: &mut (impl AsyncWrite + Unpin),
    lease: &Lease,
    source: pipeline::Source,
    offset: u64,
    events: &mut mpsc::Receiver<Download>,
    recycle: mpsc::Sender<Vec<u8>>,
) -> Result<Written> {
    if !matches!(events.recv().await, Some(Download::Ready)) {
        wire::report(writer, &wire::error(ErrorCode::NotFound)).await;
        return Ok(Written::Nothing);
    }
    wire::json(writer, &source.info(lease.key.id.clone(), offset)).await?;
    lease.started();
    let mut done = offset;
    lease.progress(done);
    while let Some(event) = events.recv().await {
        match event {
            Download::Data(packet) => {
                timeout(FRAME_TIMEOUT, writer.write_all(&packet)).await??;
                done += (packet.len() - 5) as u64;
                lease.progress(done);
                let _ = recycle.try_send(packet);
            }
            Download::End(sha256) => {
                wire::json(writer, &FileMsg::FileEnd { sha256 }).await?;
                return Ok(Written::All);
            }
            Download::Ready => break,
        }
    }
    Ok(Written::Part)
}

#[derive(Default)]
struct FileReader {
    header: [u8; 5],
    used: usize,
    payload: Vec<u8>,
}

impl FileReader {
    async fn reply(&mut self, source: &mut (impl AsyncRead + Unpin), written: bool) -> Result<FileMsg> {
        if written {
            return self.message(source, FRAME_TIMEOUT).await;
        }
        let frame = self.read_frame(source).await?;
        let message = frame.parse().map_err(wire::frame_error);
        self.reuse(frame);
        message
    }

    async fn message(&mut self, source: &mut (impl AsyncRead + Unpin), deadline: Duration) -> Result<FileMsg> {
        let frame = self.read(source, deadline).await?;
        let message = frame.parse().map_err(wire::frame_error);
        self.reuse(frame);
        message
    }

    async fn read(&mut self, source: &mut (impl AsyncRead + Unpin), deadline: Duration) -> Result<Frame> {
        timeout(deadline, self.read_frame(source)).await?
    }

    // Retain partial reads through select transitions. Buffers grow only as bytes arrive.
    async fn read_frame(&mut self, source: &mut (impl AsyncRead + Unpin)) -> Result<Frame> {
        while self.used < 4 {
            let count = source.read(&mut self.header[self.used..4]).await?;
            if count == 0 {
                return Err(io::Error::from(io::ErrorKind::UnexpectedEof).into());
            }
            self.used += count;
        }
        let size = u32::from_be_bytes([self.header[0], self.header[1], self.header[2], self.header[3]]) as usize;
        if size == 0 || size > MAX_PAYLOAD + 1 {
            return Err(wire::bad_request());
        }
        if self.used == 4 {
            self.header[4] = source.read_u8().await?;
            self.used = 5;
        }
        while self.payload.len() < size - 1 {
            let remaining = (size - 1 - self.payload.len()) as u64;
            if (&mut *source).take(remaining).read_buf(&mut self.payload).await? == 0 {
                return Err(io::Error::from(io::ErrorKind::UnexpectedEof).into());
            }
        }
        self.used = 0;
        Ok(Frame::new(self.header[4], std::mem::take(&mut self.payload)))
    }

    fn reuse(&mut self, frame: Frame) {
        self.payload = frame.payload;
        self.payload.clear();
    }
}

fn interrupted() -> anyhow::Error {
    io::Error::from(io::ErrorKind::Interrupted).into()
}

async fn wait_until_stopped(stopped: &mut watch::Receiver<bool>) {
    if stopped.wait_for(|stopped| *stopped).await.is_err() {
        std::future::pending::<()>().await;
    }
}
