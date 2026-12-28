//! Everything the terminal writes back to the program.
//!
//! A reply lands on the input of a program or a shell: text of a stranger in
//! it can become a command. So replies are made only here, out of numbers and
//! of text that has passed a check, and there is no way to send raw bytes.

/// An identifier a program gave and wants back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EchoedId<'a>(&'a str);

impl<'a> EchoedId<'a> {
    pub const MAX_LEN: usize = 256;

    /// None: it has something in it that must not be sent back.
    pub fn new(id: &'a str) -> Option<Self> {
        let safe = |b: u8| b.is_ascii_alphanumeric() || b"-_+.".contains(&b);
        (!id.is_empty() && id.len() <= Self::MAX_LEN && id.bytes().all(safe)).then_some(Self(id))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reply<'a> {
    /// To `CSI c`. Programs ask it after every other question to learn that
    /// there will be no answer, so replies keep the order of the questions.
    DeviceAttributes,
    /// To `CSI 6 n`, counted from 1.
    CursorPosition { row: u16, column: u16 },
    /// A desktop notification (OSC 99) was clicked.
    NotificationActivated { id: EchoedId<'a> },
}

impl Reply<'_> {
    pub fn write(self, out: &mut Vec<u8>) {
        let text = match self {
            // VT220 with ANSI colours
            Reply::DeviceAttributes => "\x1b[?62;22c".to_string(),
            Reply::CursorPosition { row, column } => format!("\x1b[{row};{column}R"),
            Reply::NotificationActivated { id } => format!("\x1b]99;i={};\x1b\\", id.0),
        };
        out.extend_from_slice(text.as_bytes());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bytes(reply: Reply) -> Vec<u8> {
        let mut out = vec![];
        reply.write(&mut out);
        out
    }

    #[test]
    fn replies_are_exact() {
        assert_eq!(bytes(Reply::DeviceAttributes), b"\x1b[?62;22c");
        assert_eq!(
            bytes(Reply::CursorPosition { row: 3, column: 7 }),
            b"\x1b[3;7R"
        );
        let id = EchoedId::new("build-1").unwrap();
        assert_eq!(
            bytes(Reply::NotificationActivated { id }),
            b"\x1b]99;i=build-1;\x1b\\"
        );
    }

    #[test]
    fn a_dangerous_id_never_comes_back() {
        for id in ["", "a\nrm -rf ~\n", "a;b", "\x1b[c", "\u{9b}c", "имя"] {
            assert_eq!(EchoedId::new(id), None, "{id:?}");
        }
        assert_eq!(
            EchoedId::new(&"a".repeat(EchoedId::MAX_LEN + 1)),
            None
        );
    }
}
