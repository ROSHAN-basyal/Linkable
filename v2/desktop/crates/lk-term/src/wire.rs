//! Frames on a host's Unix socket, without blocking.

use crate::sys;
use lk_proto::{Frame, MAX_PAYLOAD, kind};
use std::collections::VecDeque;
use std::io::{self, Read, Write};

/// The most that waits for a phone, or for a program that does not read its input (PROTOCOL.md 4.4).
pub(crate) const QUEUE_LIMIT: usize = 1024 * 1024;

/// JSON messages are small. Anything longer is not one of ours.
const MAX_JSON: usize = 64 * 1024;

/// Only from a host to our own viewer: output that phones never get and that the screen model cannot
/// follow, such as images. Not part of PROTOCOL.md, because it never leaves this crate.
pub(crate) const PC_ONLY: u8 = 0x22;

pub(crate) fn json(message: &impl serde::Serialize) -> io::Result<Vec<u8>> {
    Frame::json(message).and_then(|frame| frame.encode()).map_err(io::Error::other)
}

pub(crate) fn frame(kind: u8, payload: Vec<u8>) -> io::Result<Vec<u8>> {
    Frame::new(kind, payload).encode().map_err(io::Error::other)
}

/// Messages between a host and our own viewer that PROTOCOL.md leaves out. Other viewers and older
/// hosts ignore them like every unknown message.
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
// The prefix keeps the names apart from those in the protocol.
#[allow(clippy::enum_variant_names)]
pub(crate) enum Local {
    /// Bytes for the program that nobody typed, as Base64: focus changes and mouse movement.
    PcReport { bytes: String },
    /// The window has everything that was printed until this snapshot, counted from 1, and follows the
    /// output. Without this the host cannot know: the window may have got another size in the meantime.
    PcFollows { snapshot: u64 },
    /// What the PC terminal said about itself after `attach`.
    PcTerminal(TerminalFacts),
}

/// What only the viewer can find out about the PC terminal.
#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub(crate) struct TerminalFacts {
    /// Number, red, green, blue. After the 256 colours come foreground, background and cursor.
    pub(crate) colors: Vec<(u16, u16, u16, u16)>,
    pub(crate) kitty_keyboard: bool,
}

/// Extra fields in the `size` message to our own viewer. They describe the snapshot after it.
#[derive(Clone, Copy, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub(crate) struct LocalSize {
    /// Every line that the window has not seen yet is there. Otherwise it is only for a picture.
    pub(crate) whole: bool,
    /// The viewer has not received everything that was printed before.
    pub(crate) gap: bool,
    /// Rows at the top that stand in for what was in the window before.
    pub(crate) older: u16,
    /// Rows at the beginning that the window already had above its screen when it last followed the output.
    pub(crate) seen: u16,
    /// The snapshot after which it last did so. `None`: the lines may begin earlier than that.
    pub(crate) since: Option<u64>,
}

/// Extra fields in the `resize` message of our own viewer.
#[derive(Clone, Copy, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub(crate) struct LocalResize {
    /// Where the terminal has put the cursor now, and how many bytes of output it had until then.
    pub(crate) row: Option<u16>,
    pub(crate) seen: u64,
}

/// A message of PROTOCOL.md with extra fields.
#[derive(serde::Serialize)]
pub(crate) struct With<M, L> {
    #[serde(flatten)]
    pub(crate) message: M,
    #[serde(flatten)]
    pub(crate) local: L,
}

/// Extra fields in the `attach` message of our own viewer.
#[derive(Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub(crate) struct LocalAttach {
    pub(crate) settings: Option<sys::Settings>,
    pub(crate) facts: TerminalFacts,
    /// Lines in the window above the first one that the shared terminal uses. Only the viewer that
    /// comes with a new terminal sends this, and the shell starts then.
    pub(crate) start_below: Option<u16>,
}

/// One read or write that does not block. `None`: nothing to do right now.
pub(crate) fn attempt(mut act: impl FnMut() -> io::Result<usize>) -> io::Result<Option<usize>> {
    loop {
        match act() {
            Ok(count) => return Ok(Some(count)),
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => return Ok(None),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => (),
            Err(error) => return Err(error),
        }
    }
}

/// Collects a frame over as many reads as it takes.
#[derive(Default)]
pub(crate) struct Reader {
    header: [u8; 5],
    header_read: usize,
    payload: Vec<u8>,
}

impl Reader {
    /// `None`: the rest has not arrived yet.
    pub(crate) fn next(&mut self, stream: &mut impl Read) -> io::Result<Option<Frame>> {
        while self.header_read < self.header.len() {
            match attempt(|| stream.read(&mut self.header[self.header_read..]))? {
                Some(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
                Some(count) => self.header_read += count,
                None => return Ok(None),
            }
        }
        let [a, b, c, d, kind] = self.header;
        let length = (u32::from_be_bytes([a, b, c, d]) as usize).wrapping_sub(1);
        if length > if kind == kind::JSON { MAX_JSON } else { MAX_PAYLOAD } {
            return Err(io::ErrorKind::InvalidData.into());
        }
        // Grows with what really arrives, so that a header alone cannot claim memory.
        let mut buffer = [0; 16 * 1024];
        while self.payload.len() < length {
            let wanted = (length - self.payload.len()).min(buffer.len());
            match attempt(|| stream.read(&mut buffer[..wanted]))? {
                Some(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
                Some(count) => self.payload.extend_from_slice(&buffer[..count]),
                None => return Ok(None),
            }
        }
        self.header_read = 0;
        Ok(Some(Frame::new(kind, std::mem::take(&mut self.payload))))
    }
}

struct Packet {
    parts: VecDeque<Vec<u8>>,
    snapshot: bool,
    started: bool,
}

/// Bytes waiting to be written. A snapshot is one packet of several frames that belong together.
#[derive(Default)]
pub(crate) struct Queue {
    packets: VecDeque<Packet>,
    /// How much of the first part is already written.
    written: usize,
    ordinary: usize,
}

impl Queue {
    pub(crate) fn is_empty(&self) -> bool {
        self.packets.is_empty()
    }

    /// Bytes that wait, without snapshots.
    pub(crate) fn len(&self) -> usize {
        self.ordinary
    }

    #[cfg(test)]
    pub(crate) fn snapshots(&self) -> usize {
        self.packets.iter().filter(|packet| packet.snapshot).count()
    }

    pub(crate) fn push(&mut self, bytes: Vec<u8>) {
        if !bytes.is_empty() {
            self.ordinary += bytes.len();
            self.packets.push_back(Packet { parts: [bytes].into(), snapshot: false, started: false });
        }
    }

    pub(crate) fn push_snapshot(&mut self, frames: impl IntoIterator<Item = Vec<u8>>) {
        self.packets.push_back(Packet { parts: frames.into_iter().collect(), snapshot: true, started: false });
    }

    /// Drops everything except a packet that the other side already has a part of.
    pub(crate) fn drop_unstarted(&mut self) {
        self.packets.retain(|packet| packet.started);
        self.ordinary = match self.packets.front() {
            Some(packet) if !packet.snapshot => packet.parts.iter().map(Vec::len).sum::<usize>() - self.written,
            _ => 0,
        };
    }

    /// Writes up to about `limit` bytes. Returns whether anything went out.
    pub(crate) fn write(&mut self, stream: &mut impl Write, limit: usize) -> io::Result<bool> {
        let mut total = 0;
        while total < limit
            && let Some(packet) = self.packets.front_mut()
        {
            let Some(part) = packet.parts.front() else {
                self.packets.pop_front();
                continue;
            };
            match attempt(|| stream.write(&part[self.written..]))? {
                Some(0) => return Err(io::ErrorKind::WriteZero.into()),
                None => break,
                Some(count) => {
                    total += count;
                    self.written += count;
                    packet.started = true;
                    if !packet.snapshot {
                        self.ordinary -= count;
                    }
                }
            }
            if self.written == part.len() {
                self.written = 0;
                packet.parts.pop_front();
                if packet.parts.is_empty() {
                    self.packets.pop_front();
                }
            }
        }
        Ok(total > 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Takes a few bytes at a time and then blocks.
    struct Slow {
        taken: Vec<u8>,
        room: usize,
    }

    impl Write for Slow {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            if self.room == 0 {
                return Err(io::ErrorKind::WouldBlock.into());
            }
            let count = bytes.len().min(self.room).min(3);
            self.room -= count;
            self.taken.extend_from_slice(&bytes[..count]);
            Ok(count)
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn a_packet_that_was_begun_is_finished() {
        let mut queue = Queue::default();
        queue.push(b"first".to_vec());
        queue.push(b"second".to_vec());
        queue.push_snapshot([b"size".to_vec(), b"part".to_vec()]);
        let mut slow = Slow { taken: Vec::new(), room: 4 };
        assert!(queue.write(&mut slow, 1000).unwrap());
        assert_eq!(queue.len(), 7);
        queue.drop_unstarted();
        assert_eq!((queue.len(), queue.snapshots() == 1), (1, false));

        queue.push_snapshot([b"size".to_vec(), b"part".to_vec()]);
        queue.push(b"after".to_vec());
        slow.room = 3;
        queue.write(&mut slow, 1000).unwrap();
        queue.drop_unstarted();
        assert_eq!((queue.len(), queue.snapshots() == 1), (0, true));
        slow.room = 100;
        queue.write(&mut slow, 1000).unwrap();
        assert!(queue.is_empty() && !queue.write(&mut slow, 1000).unwrap());
        assert_eq!(slow.taken, b"firstsizepart");
    }

    #[test]
    fn frames_arrive_in_any_pieces() {
        struct Pieces(VecDeque<Option<u8>>);
        impl Read for Pieces {
            fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
                match self.0.pop_front() {
                    Some(Some(byte)) => {
                        buffer[0] = byte;
                        Ok(1)
                    }
                    Some(None) => Err(io::ErrorKind::WouldBlock.into()),
                    None => Ok(0),
                }
            }
        }
        let bytes = [frame(kind::INPUT, b"hello".to_vec()).unwrap(), frame(kind::OUTPUT, Vec::new()).unwrap()].concat();
        let mut pieces = Pieces(bytes.iter().flat_map(|&byte| [None, Some(byte)]).collect());
        let (mut reader, mut frames) = (Reader::default(), Vec::new());
        let end = loop {
            match reader.next(&mut pieces) {
                Ok(Some(frame)) => frames.push((frame.kind, frame.payload)),
                Ok(None) => (),
                Err(error) => break error.kind(),
            }
        };
        assert_eq!(end, io::ErrorKind::UnexpectedEof);
        assert_eq!(frames, [(kind::INPUT, b"hello".to_vec()), (kind::OUTPUT, Vec::new())]);

        for header in [[0, 0, 0, 0, kind::INPUT], [0xff, 0, 0, 0, kind::INPUT], [0, 2, 0, 0, kind::JSON]] {
            let error = Reader::default().next(&mut header.as_slice()).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        }
    }
}
