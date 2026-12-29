//! Keys as a person presses them, and what a program gets for them.
//!
//! A shortcut means a key, not the letter the present language has on it. So
//! an event carries both: `key` is the letter, `latin` is what Ctrl, Alt and
//! the shortcuts of omniterm and omni go by. Ctrl+С is Ctrl+C in every layout.
//!
//! Encodings: the old ones, and those of the Kitty keyboard protocol
//! (<https://sw.kovidgoyal.net/kitty/keyboard-protocol/>) with all its flags.

use crate::terminal::Modes;
use serde::{Deserialize, Serialize};
use std::fmt::Write;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    /// What the key types without Shift in the present layout.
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
    Other(Other),
}

/// Keys the old encodings know nothing of, or take for others. The value is
/// the code in the protocol of Kitty.
#[repr(u16)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Other {
    CapsLock = 57358,
    ScrollLock,
    NumLock,
    PrintScreen,
    Pause,
    Menu,
    Pad0 = 57399,
    Pad1,
    Pad2,
    Pad3,
    Pad4,
    Pad5,
    Pad6,
    Pad7,
    Pad8,
    Pad9,
    PadDecimal,
    PadDivide,
    PadMultiply,
    PadSubtract,
    PadAdd,
    PadEnter,
    PadEqual,
    PadSeparator,
    PadLeft,
    PadRight,
    PadUp,
    PadDown,
    PadPageUp,
    PadPageDown,
    PadHome,
    PadEnd,
    PadInsert,
    PadDelete,
    PadBegin,
    MediaPlay,
    MediaPause,
    MediaPlayPause,
    MediaReverse,
    MediaStop,
    MediaFastForward,
    MediaRewind,
    MediaNext,
    MediaPrevious,
    MediaRecord,
    VolumeDown,
    VolumeUp,
    VolumeMute,
    LeftShift,
    LeftControl,
    LeftAlt,
    LeftSuper,
    LeftHyper,
    LeftMeta,
    RightShift,
    RightControl,
    RightAlt,
    RightSuper,
    RightHyper,
    RightMeta,
    Level3Shift,
    Level5Shift,
}

impl Other {
    pub const ALL: [Other; 62] = [
        Other::CapsLock,
        Other::ScrollLock,
        Other::NumLock,
        Other::PrintScreen,
        Other::Pause,
        Other::Menu,
        Other::Pad0,
        Other::Pad1,
        Other::Pad2,
        Other::Pad3,
        Other::Pad4,
        Other::Pad5,
        Other::Pad6,
        Other::Pad7,
        Other::Pad8,
        Other::Pad9,
        Other::PadDecimal,
        Other::PadDivide,
        Other::PadMultiply,
        Other::PadSubtract,
        Other::PadAdd,
        Other::PadEnter,
        Other::PadEqual,
        Other::PadSeparator,
        Other::PadLeft,
        Other::PadRight,
        Other::PadUp,
        Other::PadDown,
        Other::PadPageUp,
        Other::PadPageDown,
        Other::PadHome,
        Other::PadEnd,
        Other::PadInsert,
        Other::PadDelete,
        Other::PadBegin,
        Other::MediaPlay,
        Other::MediaPause,
        Other::MediaPlayPause,
        Other::MediaReverse,
        Other::MediaStop,
        Other::MediaFastForward,
        Other::MediaRewind,
        Other::MediaNext,
        Other::MediaPrevious,
        Other::MediaRecord,
        Other::VolumeDown,
        Other::VolumeUp,
        Other::VolumeMute,
        Other::LeftShift,
        Other::LeftControl,
        Other::LeftAlt,
        Other::LeftSuper,
        Other::LeftHyper,
        Other::LeftMeta,
        Other::RightShift,
        Other::RightControl,
        Other::RightAlt,
        Other::RightSuper,
        Other::RightHyper,
        Other::RightMeta,
        Other::Level3Shift,
        Other::Level5Shift,
    ];

    /// The key with this code in the protocol of Kitty.
    pub fn from_code(code: u16) -> Option<Other> {
        Other::ALL.into_iter().find(|key| *key as u16 == code)
    }

    /// Keys that only change what other keys do.
    pub fn is_modifier(self) -> bool {
        matches!(self, Other::CapsLock | Other::NumLock) || self as u16 >= Other::LeftShift as u16
    }

    /// The key of the main part a key of the keypad stands for.
    pub fn main(self) -> Option<Key> {
        Some(match self {
            Other::PadEnter => Key::Enter,
            Other::PadLeft => Key::Left,
            Other::PadRight => Key::Right,
            Other::PadUp => Key::Up,
            Other::PadDown => Key::Down,
            Other::PadPageUp => Key::PageUp,
            Other::PadPageDown => Key::PageDown,
            Other::PadHome => Key::Home,
            Other::PadEnd => Key::End,
            Other::PadInsert => Key::Insert,
            Other::PadDelete => Key::Delete,
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Modifiers {
    pub shift: bool,
    pub alt: bool,
    pub control: bool,
    /// The key with a logo, Super.
    pub logo: bool,
    pub caps_lock: bool,
    pub num_lock: bool,
}

impl Modifiers {
    pub const NONE: Modifiers = Modifiers {
        shift: false,
        alt: false,
        control: false,
        logo: false,
        caps_lock: false,
        num_lock: false,
    };
    pub const SHIFT: Modifiers = Modifiers {
        shift: true,
        ..Modifiers::NONE
    };
    pub const CONTROL: Modifiers = Modifiers {
        control: true,
        ..Modifiers::NONE
    };
    pub const CONTROL_SHIFT: Modifiers = Modifiers {
        shift: true,
        ..Modifiers::CONTROL
    };

    pub fn without_locks(self) -> Modifiers {
        Modifiers {
            caps_lock: false,
            num_lock: false,
            ..self
        }
    }

    /// With one of these a key gives a command, not text.
    pub fn commands(self) -> bool {
        self.control || self.alt || self.logo
    }

    fn bits(self) -> u8 {
        u8::from(self.shift)
            | u8::from(self.alt) << 1
            | u8::from(self.control) << 2
            | u8::from(self.logo) << 3
            | u8::from(self.caps_lock) << 6
            | u8::from(self.num_lock) << 7
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Kind {
    #[default]
    Press = 1,
    Repeat = 2,
    Release = 3,
}

/// A key as shortcuts see it: without Shift and with it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Latin {
    pub plain: char,
    pub shifted: char,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyEvent {
    pub key: Key,
    /// What the key types with Shift, when that is something else.
    pub shifted: Option<char>,
    /// What is at this place of an English PC-101 keyboard.
    pub base: Option<char>,
    /// The key in the Latin layout of the person. None: it is not a key with
    /// a character, or a Latin layout has a letter of its own there, like ö.
    pub latin: Option<Latin>,
    /// What the key types now, also when it is let go.
    pub text: String,
    pub modifiers: Modifiers,
    pub kind: Kind,
}

impl KeyEvent {
    pub fn new(key: Key, modifiers: Modifiers) -> KeyEvent {
        KeyEvent {
            key,
            shifted: None,
            base: None,
            latin: None,
            text: String::new(),
            modifiers,
            kind: Kind::Press,
        }
    }

    /// Whether this is a shortcut, whatever the language is.
    pub fn is(&self, modifiers: Modifiers, key: Key) -> bool {
        let same = match (key, self.latin) {
            (Key::Char(c), Some(latin)) => latin.plain == c,
            _ => self.key == key,
        };
        same && self.modifiers.without_locks() == modifiers && self.kind != Kind::Release
    }

    /// What is typed; a command types nothing.
    fn typed(&self) -> &str {
        let is_text = !self.modifiers.commands() && !self.text.contains(char::is_control);
        if is_text { &self.text } else { "" }
    }
}

/// What a program has asked for with the protocol of Kitty.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Flags(u8);

impl Flags {
    /// Nothing is sent that could be taken for another key.
    pub const DISAMBIGUATE: Flags = Flags(1);
    /// Repeats and releases are told apart.
    pub const EVENTS: Flags = Flags(2);
    /// The shifted key and the English one are named too.
    pub const ALTERNATES: Flags = Flags(4);
    /// Even text comes as keys.
    pub const ALL: Flags = Flags(8);
    /// And its characters with it.
    pub const TEXT: Flags = Flags(16);

    pub fn from_bits(bits: u16) -> Flags {
        Flags((bits & 31) as u8)
    }

    pub fn bits(self) -> u8 {
        self.0
    }

    pub fn has(self, flag: Flags) -> bool {
        self.0 & flag.0 != 0
    }
}

/// The bytes for an event; none: the program is not to know of it.
pub fn encode(event: &KeyEvent, modes: Modes) -> Vec<u8> {
    let flags = modes.keyboard;
    let released = event.kind == Kind::Release;
    if released && !flags.has(Flags::EVENTS) {
        return vec![];
    }
    if flags.has(Flags::ALL) {
        return csi(event, flags);
    }
    let held = event.modifiers.without_locks();
    let old = if matches!(event.key, Key::Other(key) if key.is_modifier()) {
        Some(vec![])
    } else if !event.typed().is_empty() {
        Some(event.typed().into())
    } else if !flags.has(Flags::DISAMBIGUATE) {
        old_encoding(event, held, modes.cursor_keys)
    } else {
        match event.key {
            // whoever finds a broken terminal can still type `reset`
            Key::Enter | Key::Tab | Key::Backspace if held == Modifiers::NONE => {
                old_encoding(event, held, false)
            }
            Key::Enter | Key::Tab | Key::Backspace if released => Some(vec![]),
            _ => None,
        }
    };
    match old {
        // old bytes have no way to tell a release
        Some(_) if released => vec![],
        Some(bytes) => bytes,
        None => csi(event, flags),
    }
}

/// Text that no key has typed: from an input method.
pub fn text(text: &str, modes: Modes) -> Vec<u8> {
    let clean = text.chars().filter(|c| !c.is_control());
    if modes.keyboard.has(Flags::ALL) && modes.keyboard.has(Flags::TEXT) {
        format!("\x1b[0;;{}u", numbers(clean)).into_bytes()
    } else {
        clean.collect::<String>().into_bytes()
    }
}

fn numbers(text: impl Iterator<Item = char>) -> String {
    let mut out = String::new();
    for c in text {
        let colon = if out.is_empty() { "" } else { ":" };
        _ = write!(out, "{colon}{}", u32::from(c));
    }
    out
}

/// The encoding from before there was a protocol. None: it has none for this,
/// and the new one is to be used.
fn old_encoding(event: &KeyEvent, held: Modifiers, cursor_keys: bool) -> Option<Vec<u8>> {
    let with_alt = |bytes: &[u8]| {
        let mut out = if held.alt { vec![0x1b] } else { vec![] };
        out.extend_from_slice(bytes);
        Some(out)
    };
    let ss3 = |last: char| Some(format!("\x1bO{last}").into_bytes());
    let plain = held == Modifiers::NONE;
    match event.key {
        // nobody means to type anything with these
        Key::Char(_) if held.logo => Some(vec![]),
        Key::Char(c) => old_character(event, c, held),
        Key::Enter => with_alt(b"\r"),
        Key::Tab if held.shift => with_alt(b"\x1b[Z"),
        Key::Tab => with_alt(b"\t"),
        Key::Backspace if held.control => with_alt(b"\x08"),
        Key::Backspace => with_alt(b"\x7f"),
        Key::Escape => with_alt(b"\x1b"),
        Key::Up if plain && cursor_keys => ss3('A'),
        Key::Down if plain && cursor_keys => ss3('B'),
        Key::Right if plain && cursor_keys => ss3('C'),
        Key::Left if plain && cursor_keys => ss3('D'),
        Key::Home if plain && cursor_keys => ss3('H'),
        Key::End if plain && cursor_keys => ss3('F'),
        Key::F(n @ 1..=4) if plain => ss3(char::from(b'P' + n - 1)),
        Key::Other(Other::Menu) if plain => Some(b"\x1b[29~".into()),
        Key::Other(other) => match other.main() {
            Some(key) => {
                let main = KeyEvent::new(key, held);
                old_encoding(&main, held, cursor_keys).or_else(|| Some(csi(&main, Flags(0))))
            }
            // a shell would take a volume key for garbage
            None => Some(vec![]),
        },
        _ => None,
    }
}

fn old_character(event: &KeyEvent, c: char, held: Modifiers) -> Option<Vec<u8>> {
    let own = Latin {
        plain: c,
        shifted: event.shifted.unwrap_or(c),
    };
    let Latin { plain, shifted } = event.latin.unwrap_or(own);
    let c = if held.shift { shifted } else { plain };
    let mut out = if held.alt { vec![0x1b] } else { vec![] };
    if held.control {
        let code = control_code(c);
        // Ctrl+Shift+A was Ctrl+A once and is a key of its own now; but
        // Ctrl+_ and Ctrl+@ need Shift, and people do use them
        if held.shift && (held.alt || code.is_none() || c.is_alphabetic()) {
            return None;
        }
        out.push(code.or_else(|| u8::try_from(c).ok().filter(u8::is_ascii))?);
    } else if held.alt {
        out.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes());
    }
    Some(out)
}

fn control_code(c: char) -> Option<u8> {
    Some(match c.to_ascii_lowercase() {
        c @ 'a'..='z' => c as u8 & 0x1f,
        ' ' | '@' | '2' => 0x00,
        '[' | '3' => 0x1b,
        '\\' | '4' => 0x1c,
        ']' | '5' => 0x1d,
        '^' | '~' | '6' => 0x1e,
        '_' | '/' | '7' => 0x1f,
        '?' | '8' => 0x7f,
        _ => return None,
    })
}

/// `CSI key : shifted : english ; modifiers : kind ; text u`, or with another
/// letter at the end.
fn csi(event: &KeyEvent, flags: Flags) -> Vec<u8> {
    let (number, last) = code_of(event, flags);
    let mut out = String::from("\x1b[");
    let mut head = number.to_string();
    if let Key::Char(_) = event.key
        && flags.has(Flags::ALTERNATES)
    {
        let other = |c: Option<char>| c.map(u32::from).filter(|&c| c != number);
        let shifted = other(event.shifted).filter(|_| event.modifiers.shift);
        let base = other(event.base);
        if let Some(c) = shifted {
            _ = write!(head, ":{c}");
        }
        if let Some(c) = base {
            let empty = if shifted.is_none() { ":" } else { "" };
            _ = write!(head, "{empty}:{c}");
        }
    }

    let types = matches!(
        event.key,
        Key::Char(_) | Key::Enter | Key::Tab | Key::Backspace
    );
    let modifiers = if types && !flags.has(Flags::ALL) {
        event.modifiers.without_locks()
    } else {
        event.modifiers
    };
    let mut marks = match modifiers.bits() {
        0 => String::new(),
        bits => (1 + u16::from(bits)).to_string(),
    };
    if flags.has(Flags::EVENTS) && event.kind != Kind::Press {
        if marks.is_empty() {
            marks.push('1');
        }
        _ = write!(marks, ":{}", event.kind as u8);
    }

    let has_text = flags.has(Flags::ALL) && flags.has(Flags::TEXT) && event.kind != Kind::Release;
    let text = if has_text { event.typed() } else { "" };
    if !text.is_empty() {
        _ = write!(out, "{head};{marks};{}", numbers(text.chars()));
    } else if !marks.is_empty() {
        _ = write!(out, "{head};{marks}");
    } else if last == 'u' || last == '~' {
        out += &head;
    }
    out.push(last);
    out.into_bytes()
}

fn code_of(event: &KeyEvent, flags: Flags) -> (u32, char) {
    match event.key {
        Key::Char(c) => {
            // A program that has not asked for the English key could make
            // nothing of Ctrl+С: the protocol would send the Russian letter,
            // here it gets the Latin one.
            let named = flags.has(Flags::ALTERNATES) || !event.modifiers.commands();
            let latin = event.latin.filter(|_| !named);
            (u32::from(latin.map_or(c, |l| l.plain)), 'u')
        }
        Key::Escape => (27, 'u'),
        Key::Enter => (13, 'u'),
        Key::Tab => (9, 'u'),
        Key::Backspace => (127, 'u'),
        Key::Insert => (2, '~'),
        Key::Delete => (3, '~'),
        Key::PageUp => (5, '~'),
        Key::PageDown => (6, '~'),
        Key::Up => (1, 'A'),
        Key::Down => (1, 'B'),
        Key::Right => (1, 'C'),
        Key::Left => (1, 'D'),
        Key::Home => (1, 'H'),
        Key::End => (1, 'F'),
        Key::Other(Other::PadBegin) => (1, 'E'),
        Key::Other(other) => (other as u32, 'u'),
        Key::F(1) => (1, 'P'),
        Key::F(2) => (1, 'Q'),
        Key::F(4) => (1, 'S'),
        // there are holes in the row, and F3 looked like a cursor report
        Key::F(n @ (3 | 5)) => (u32::from(n) + 10, '~'),
        Key::F(n @ 6..=10) => (u32::from(n) + 11, '~'),
        Key::F(n @ 11..=12) => (u32::from(n) + 12, '~'),
        Key::F(n) => (57376 - 13 + u32::from(n), 'u'),
    }
}

#[cfg(test)]
mod tests;
