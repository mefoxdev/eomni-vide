//! Frames: `length u32 | stream u32 | kind u8 | payload`, little-endian.
//!
//! Many streams share one connection. Stream 0 carries messages, the others
//! carry raw bytes of terminals and files.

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
    /// Raw bytes of a stream.
    Data = 2,
    /// The receiver is ready for so many more bytes of a stream (u32), so that
    /// a flood in one tab does not hold up the others.
    Credit = 3,
    /// No more data will come in this stream.
    Close = 4,
}

impl Kind {
    fn from_byte(byte: u8) -> Option<Kind> {
        [Kind::Message, Kind::Data, Kind::Credit, Kind::Close]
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

impl Frame {
    pub fn write(&self, to: &mut impl Write) -> io::Result<()> {
        if self.payload.len() > MAX_PAYLOAD {
            return Err(invalid("the frame is too long"));
        }
        let mut header = [0; HEADER];
        header[..4].copy_from_slice(&(self.payload.len() as u32).to_le_bytes());
        header[4..8].copy_from_slice(&self.stream.to_le_bytes());
        header[8] = self.kind as u8;
        to.write_all(&header)?;
        to.write_all(&self.payload)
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
