//! Everything the terminal writes back to the program.
//!
//! A reply lands on the input of a program or a shell: text of a stranger in
//! it can become a command. So replies are made only here, out of numbers and
//! of text that has passed a check, and there is no way to send raw bytes.

use crate::keys::Flags;
use crate::style::Rgb;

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

/// How a mode is, for a program that asks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModeState {
    Unknown = 0,
    Set = 1,
    Reset = 2,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reply<'a> {
    /// To `CSI c`. Programs ask it after every other question to learn that
    /// there will be no answer, so replies keep the order of the questions.
    DeviceAttributes,
    /// To `CSI > c`.
    SecondaryAttributes,
    /// To `CSI > q`: name and version.
    Version,
    /// To `CSI 5 n`: all is well.
    Status,
    /// To `CSI 6 n`, counted from 1.
    CursorPosition {
        row: usize,
        column: usize,
    },
    /// To `CSI ? mode $ p`, or without the question mark.
    Mode {
        private: bool,
        mode: u16,
        state: ModeState,
    },
    /// To `CSI ? u`.
    KeyboardFlags(Flags),
    /// To `CSI 14 t`, 16 and 18: the text in pixels, a cell in pixels, the
    /// text in cells.
    Size {
        kind: u16,
        height: u32,
        width: u32,
    },
    /// To `OSC 10 ; ?`, 11 and 12.
    Color {
        code: u16,
        color: Rgb,
    },
    /// To `OSC 4 ; index ; ?`.
    PaletteColor {
        index: u8,
        color: Rgb,
    },
    /// To XTGETTCAP and DECRQSS: nothing is known of that.
    UnknownCapability,
    UnknownSetting,
    /// A desktop notification (OSC 99) was clicked.
    NotificationActivated {
        id: EchoedId<'a>,
    },
}

impl Reply<'_> {
    pub fn write(self, out: &mut Vec<u8>) {
        let text = match self {
            // VT220 with ANSI colours
            Reply::DeviceAttributes => "\x1b[?62;22c".to_string(),
            Reply::SecondaryAttributes => "\x1b[>1;1;0c".to_string(),
            Reply::Version => format!("\x1bP>|omniterm {}\x1b\\", env!("CARGO_PKG_VERSION")),
            Reply::Status => "\x1b[0n".to_string(),
            Reply::CursorPosition { row, column } => format!("\x1b[{row};{column}R"),
            Reply::Mode {
                private,
                mode,
                state,
            } => {
                let prefix = if private { "?" } else { "" };
                format!("\x1b[{prefix}{mode};{}$y", state as u8)
            }
            Reply::KeyboardFlags(flags) => format!("\x1b[?{}u", flags.bits()),
            Reply::Size {
                kind,
                height,
                width,
            } => {
                // the answer to 14 is 4, to 16 is 6, to 18 is 8
                format!("\x1b[{};{height};{width}t", kind - 10)
            }
            Reply::Color { code, color } => format!("\x1b]{code};{}\x1b\\", spelled(color)),
            Reply::PaletteColor { index, color } => {
                format!("\x1b]4;{index};{}\x1b\\", spelled(color))
            }
            Reply::UnknownCapability => "\x1bP0+r\x1b\\".to_string(),
            Reply::UnknownSetting => "\x1bP0$r\x1b\\".to_string(),
            Reply::NotificationActivated { id } => format!("\x1b]99;i={};\x1b\\", id.0),
        };
        out.extend_from_slice(text.as_bytes());
    }
}

fn spelled(Rgb(r, g, b): Rgb) -> String {
    format!("rgb:{r:02x}{r:02x}/{g:02x}{g:02x}/{b:02x}{b:02x}")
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
        let state = ModeState::Set;
        let mode = Reply::Mode {
            private: true,
            mode: 2026,
            state,
        };
        assert_eq!(bytes(mode), b"\x1b[?2026;1$y");
        let color = Reply::Color {
            code: 11,
            color: Rgb(30, 30, 46),
        };
        assert_eq!(bytes(color), b"\x1b]11;rgb:1e1e/1e1e/2e2e\x1b\\");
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
        assert_eq!(EchoedId::new(&"a".repeat(EchoedId::MAX_LEN + 1)), None);
    }
}
