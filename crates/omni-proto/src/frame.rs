//! Frames: `length u32 | stream u32 | kind u8 | payload`, little-endian.
//!
//! Many streams share one connection. Stream 0 carries messages, the others
//! carry raw bytes of terminals and files.

use crate::action::Size;
use std::io::{self, ErrorKind, Read, Write};

/// The other side may be a hostile server: nothing larger is ever allocated.
pub const MAX_PAYLOAD: usize = 1 << 20;
/// The stream of messages.
pub const CONTROL: u32 = 0;
const HEADER: usize = 9;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Kind {
    /// JSON of a `Message`, on the control stream only.
    Message = 1,
    /// Raw bytes of a stream: to the client what a program has written, to the
    /// daemon what is typed.
    Data = 2,
    /// The receiver is ready for so many more bytes of a stream (u32), so that
    /// a flood in one tab does not hold up the others.
    Credit = 3,
    /// The stream is over: the session has ended, or the window has gone.
    Close = 4,
    /// The terminal has another size from this byte on: a [`Size`].
    Resize = 5,
    /// A part of a snapshot of the terminal.
    Snapshot = 6,
    /// The snapshot is whole and takes the place of all that came before.
    Restore = 7,
}

impl Kind {
    fn from_byte(byte: u8) -> Option<Kind> {
        [
            Kind::Message,
            Kind::Data,
            Kind::Credit,
            Kind::Close,
            Kind::Resize,
            Kind::Snapshot,
            Kind::Restore,
        ]
        .into_iter()
        .find(|k| *k as u8 == byte)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Frame {
    pub stream: u32,
    pub kind: Kind,
    pub payload: Vec<u8>,
}

/// Writes a frame in one piece: a key and its echo are not to wait for a
/// second call.
pub fn write(to: &mut impl Write, stream: u32, kind: Kind, payload: &[u8]) -> io::Result<()> {
    if payload.len() > MAX_PAYLOAD {
        return Err(invalid("the frame is too long"));
    }
    let mut frame = Vec::with_capacity(HEADER + payload.len());
    frame.extend((payload.len() as u32).to_le_bytes());
    frame.extend(stream.to_le_bytes());
    frame.push(kind as u8);
    frame.extend_from_slice(payload);
    to.write_all(&frame)
}

impl Size {
    pub fn to_bytes(self) -> [u8; 8] {
        let [[a, b], [c, d], [e, f], [g, h]] =
            [self.columns, self.rows, self.cell_width, self.cell_height].map(u16::to_le_bytes);
        [a, b, c, d, e, f, g, h]
    }

    pub fn from_bytes(bytes: &[u8]) -> Option<Size> {
        let &[a, b, c, d, e, f, g, h] = bytes else {
            return None;
        };
        Some(Size {
            columns: u16::from_le_bytes([a, b]),
            rows: u16::from_le_bytes([c, d]),
            cell_width: u16::from_le_bytes([e, f]),
            cell_height: u16::from_le_bytes([g, h]),
        })
    }
}

impl Frame {
    pub fn write(&self, to: &mut impl Write) -> io::Result<()> {
        write(to, self.stream, self.kind, &self.payload)
    }

    /// The next frame; None: the other side closed the connection between
    /// frames, as it should.
    pub fn read(from: &mut impl Read) -> io::Result<Option<Frame>> {
        let mut header = [0; HEADER];
        let mut have = 0;
        while have < HEADER {
            match from.read(&mut header[have..]) {
                Ok(0) if have == 0 => return Ok(None),
                Ok(0) => return Err(ErrorKind::UnexpectedEof.into()),
                Ok(n) => have += n,
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
        let [l0, l1, l2, l3, s0, s1, s2, s3, kind] = header;
        let length = u32::from_le_bytes([l0, l1, l2, l3]) as usize;
        if length > MAX_PAYLOAD {
            return Err(invalid("the frame is too long"));
        }
        let kind = Kind::from_byte(kind).ok_or_else(|| invalid("unknown kind of frame"))?;
        let mut payload = vec![0; length];
        from.read_exact(&mut payload)?;
        Ok(Some(Frame {
            stream: u32::from_le_bytes([s0, s1, s2, s3]),
            kind,
            payload,
        }))
    }
}

fn invalid(what: &str) -> io::Error {
    io::Error::new(ErrorKind::InvalidData, what)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn written(frame: &Frame) -> Vec<u8> {
        let mut out = vec![];
        frame.write(&mut out).unwrap();
        out
    }

    #[test]
    fn frames_come_back_one_by_one() {
        let first = Frame {
            stream: 7,
            kind: Kind::Data,
            payload: b"\x1b[31mhi".to_vec(),
        };
        let second = Frame {
            stream: 7,
            kind: Kind::Close,
            payload: vec![],
        };
        let mut bytes = written(&first);
        bytes.extend(written(&second));
        let mut from = &bytes[..];
        assert_eq!(Frame::read(&mut from).unwrap(), Some(first));
        assert_eq!(Frame::read(&mut from).unwrap(), Some(second));
        assert_eq!(Frame::read(&mut from).unwrap(), None);
    }

    #[test]
    fn a_size_survives_a_frame() {
        let size = Size {
            columns: 300,
            rows: 24,
            cell_width: 9,
            cell_height: 18,
        };
        assert_eq!(Size::from_bytes(&size.to_bytes()), Some(size));
        assert_eq!(Size::from_bytes(&[1, 2, 3]), None);
    }

    #[test]
    fn a_torn_frame_is_an_error() {
        let bytes = written(&Frame {
            stream: 1,
            kind: Kind::Data,
            payload: b"abc".to_vec(),
        });
        for cut in 1..bytes.len() {
            let e = Frame::read(&mut &bytes[..cut]).unwrap_err();
            assert_eq!(e.kind(), ErrorKind::UnexpectedEof, "cut at {cut}");
        }
    }

    #[test]
    fn a_huge_length_is_refused_before_allocating() {
        let mut bytes = u32::MAX.to_le_bytes().to_vec();
        bytes.extend([1, 0, 0, 0, Kind::Data as u8]);
        let e = Frame::read(&mut &bytes[..]).unwrap_err();
        assert_eq!(e.kind(), ErrorKind::InvalidData);
    }

    #[test]
    fn an_unknown_kind_is_refused() {
        let bytes = [0, 0, 0, 0, 1, 0, 0, 0, 99];
        let e = Frame::read(&mut &bytes[..]).unwrap_err();
        assert_eq!(e.kind(), ErrorKind::InvalidData);
    }
}
