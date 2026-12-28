//! What a person does, as bytes for the program.

use crate::terminal::Modes;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    /// The Latin character of the key, whatever the layout: with Ctrl and Alt
    /// programs mean the key, not the letter on it.
    Char(char),
    Enter,
    Tab,
    Backspace,
    Escape,
    Insert,
    Delete,
    Home,
    End,
    PageUp,
    PageDown,
    Up,
    Down,
    Left,
    Right,
    F(u8),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Modifiers {
    pub shift: bool,
    pub alt: bool,
    pub control: bool,
}

/// The bytes of a key; None: it is plain text, which comes from the input
/// method. These are the old encodings; the ones of Kitty come later.
pub fn key(key: Key, modifiers: Modifiers, modes: Modes) -> Option<Vec<u8>> {
    let Modifiers {
        shift,
        alt,
        control,
    } = modifiers;
    let mark = 1 + u8::from(shift) + 2 * u8::from(alt) + 4 * u8::from(control);
    let with_alt = |bytes: &[u8]| {
        let mut out = if alt { vec![0x1b] } else { vec![] };
        out.extend_from_slice(bytes);
        Some(out)
    };
    // CSI 1 ; mark X, without modifiers CSI X or SS3 X
    let letter = |last: char, ss3: bool| {
        Some(match (mark, ss3) {
            (1, true) => format!("\x1bO{last}").into_bytes(),
            (1, false) => format!("\x1b[{last}").into_bytes(),
            _ => format!("\x1b[1;{mark}{last}").into_bytes(),
        })
    };
    let number = |n: u8| {
        Some(match mark {
            1 => format!("\x1b[{n}~").into_bytes(),
            _ => format!("\x1b[{n};{mark}~").into_bytes(),
        })
    };
    match key {
        Key::Char(c) if control => with_alt(&[control_code(c)?]),
        Key::Char(c) if alt => with_alt(c.encode_utf8(&mut [0; 4]).as_bytes()),
        Key::Char(_) => None,
        Key::Enter => with_alt(b"\r"),
        Key::Tab if shift => with_alt(b"\x1b[Z"),
        Key::Tab => with_alt(b"\t"),
        Key::Backspace if control => with_alt(b"\x08"),
        Key::Backspace => with_alt(b"\x7f"),
        Key::Escape => with_alt(b"\x1b"),
        Key::Up => letter('A', modes.cursor_keys),
        Key::Down => letter('B', modes.cursor_keys),
        Key::Right => letter('C', modes.cursor_keys),
        Key::Left => letter('D', modes.cursor_keys),
        Key::Home => letter('H', modes.cursor_keys),
        Key::End => letter('F', modes.cursor_keys),
        Key::Insert => number(2),
        Key::Delete => number(3),
        Key::PageUp => number(5),
        Key::PageDown => number(6),
        Key::F(n @ 1..=4) => letter(char::from(b'P' + n - 1), true),
        Key::F(5) => number(15),
        Key::F(n @ 6..=10) => number(n + 11),
        Key::F(n @ 11..=12) => number(n + 12),
        Key::F(_) => Some(vec![]),
    }
}

fn control_code(c: char) -> Option<u8> {
    Some(match c.to_ascii_lowercase() {
        c @ 'a'..='z' => c as u8 & 0x1f,
        ' ' | '@' | '2' => 0x00,
        '[' | '3' => 0x1b,
        '\\' | '4' => 0x1c,
        ']' | '5' => 0x1d,
        '^' | '6' => 0x1e,
        '_' | '/' | '-' | '7' => 0x1f,
        '?' | '8' => 0x7f,
        c if c.is_ascii() => c as u8,
        _ => return None,
    })
}

/// Pasted text. It may come from anywhere, so it must not be able to press
/// keys: control characters go, and with them the end of the bracket.
pub fn paste(text: &str, modes: Modes) -> Vec<u8> {
    let text = text.replace("\r\n", "\n");
    let clean = text
        .chars()
        .filter(|&c| c == '\n' || c == '\t' || !c.is_control());
    if modes.bracketed_paste {
        format!("\x1b[200~{}\x1b[201~", clean.collect::<String>()).into_bytes()
    } else {
        // a program that knows no brackets expects the Enter key
        let typed = clean.map(|c| if c == '\n' { '\r' } else { c });
        typed.collect::<String>().into_bytes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NONE: Modifiers = Modifiers {
        shift: false,
        alt: false,
        control: false,
    };
    const CONTROL: Modifiers = Modifiers {
        control: true,
        ..NONE
    };
    const ALT: Modifiers = Modifiers { alt: true, ..NONE };

    fn sent(k: Key, m: Modifiers) -> String {
        String::from_utf8(key(k, m, Modes::default()).unwrap()).unwrap()
    }

    #[test]
    fn control_and_alt() {
        assert_eq!(sent(Key::Char('c'), CONTROL), "\x03");
        assert_eq!(sent(Key::Char('['), CONTROL), "\x1b");
        assert_eq!(sent(Key::Char(' '), CONTROL), "\0");
        assert_eq!(sent(Key::Char('b'), ALT), "\x1bb");
        assert_eq!(sent(Key::Backspace, ALT), "\x1b\x7f");
        assert_eq!(key(Key::Char('c'), NONE, Modes::default()), None);
    }

    #[test]
    fn keys_without_text() {
        let mut modes = Modes::default();
        assert_eq!(sent(Key::Up, NONE), "\x1b[A");
        assert_eq!(sent(Key::Left, CONTROL), "\x1b[1;5D");
        assert_eq!(sent(Key::Delete, NONE), "\x1b[3~");
        assert_eq!(sent(Key::PageUp, CONTROL), "\x1b[5;5~");
        let f: Vec<_> = [1, 4, 5, 6, 10, 11, 12]
            .map(|n| sent(Key::F(n), NONE))
            .into();
        assert_eq!(
            f,
            [
                "\x1bOP", "\x1bOS", "\x1b[15~", "\x1b[17~", "\x1b[21~", "\x1b[23~", "\x1b[24~"
            ]
        );
        modes.cursor_keys = true;
        assert_eq!(key(Key::Up, NONE, modes).unwrap(), b"\x1bOA");
        assert_eq!(key(Key::Up, CONTROL, modes).unwrap(), b"\x1b[1;5A");
    }

    #[test]
    fn a_paste_cannot_press_keys() {
        let mut modes = Modes::default();
        assert_eq!(paste("ls\r\npwd\n", modes), b"ls\rpwd\r");
        modes.bracketed_paste = true;
        let evil = "a\x1b[201~\nrm -rf ~\n\u{9b}201~\x03";
        let sent = String::from_utf8(paste(evil, modes)).unwrap();
        assert_eq!(sent, "\x1b[200~a[201~\nrm -rf ~\n201~\x1b[201~");
    }
}
