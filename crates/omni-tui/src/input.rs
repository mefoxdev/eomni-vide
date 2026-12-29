//! What a terminal sends: keys, the mouse, pasted text and answers.
//!
//! With the keyboard protocol of Kitty every key is told exactly. Without it
//! some keys look alike, and Escape looks like the beginning of anything: only
//! the time tells.

use omni_term::keys::{Key, KeyEvent, Kind, Latin, Modifiers, Other};
use omni_term::mouse::{Action, Button};
use omni_term::parser::{Csi, Handler, Parser, StringKind};
use omni_term::style::Rgb;
use omni_term::terminal::parse_color;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    Key(KeyEvent),
    Mouse {
        action: Action,
        /// The cell, from 0.
        x: u16,
        y: u16,
        held: Modifiers,
    },
    Paste(String),
    /// The terminal has got the focus or has lost it.
    Focus(bool),
    Answer(Answer),
    /// The terminal has another size.
    Resize,
    /// The terminal is gone, or somebody asks the program to leave.
    Leave,
}

/// What the terminal says of itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Answer {
    /// Its name and version.
    Name(String),
    /// It knows the keyboard protocol of Kitty.
    Keyboard,
    /// It knows this mode.
    Mode(u16),
    /// 10, 11 and 12 are the text, the window and the cursor.
    Color(u16, Rgb),
    Palette(u8, Rgb),
    /// To the last question: nothing more will come.
    End,
}

#[derive(Default)]
pub struct Decoder {
    /// Escape is not the beginning of something else any more.
    pub is_exact: bool,
    parser: Parser,
    held: Held,
    /// `ESC` and this byte have begun a sequence, and nothing has followed.
    opened: Option<u8>,
    sink: Sink,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Held {
    #[default]
    Nothing,
    Escape,
    /// `ESC O`: a function key, or Alt with a capital O.
    Ss3,
}

#[derive(Default)]
struct Sink {
    events: Vec<Event>,
    /// The next character was pressed with Alt.
    alt: bool,
    pasted: Option<String>,
}

const ESC: u8 = 0x1b;
/// More is not pasted by a person, and it must not fill the memory.
const MAX_PASTE: usize = 64 << 20;

impl Decoder {
    pub fn feed(&mut self, bytes: &[u8]) -> Vec<Event> {
        for &b in bytes {
            self.byte(b);
        }
        std::mem::take(&mut self.sink.events)
    }

    /// Something was held back: if nothing more comes soon, call `settle`.
    pub fn is_waiting(&self) -> bool {
        !self.is_exact && (self.held != Held::Nothing || self.opened.is_some())
    }

    /// Nothing more has come: what was held back is keys by themselves.
    pub fn settle(&mut self) -> Vec<Event> {
        let held = std::mem::take(&mut self.held);
        match (held, self.opened.take()) {
            (Held::Escape, _) => self.sink.key(Key::Escape, Modifiers::NONE),
            (Held::Ss3, _) => self.sink.typed('O', true),
            (Held::Nothing, Some(opened)) => {
                self.parser = Parser::default();
                self.sink.typed(char::from(opened), true);
            }
            _ => {}
        }
        std::mem::take(&mut self.sink.events)
    }

    fn byte(&mut self, b: u8) {
        self.opened = None;
        match std::mem::take(&mut self.held) {
            Held::Escape => match b {
                b'[' | b']' | b'P' | b'_' => {
                    self.opened = Some(b);
                    self.parser.feed(&[ESC, b], &mut self.sink);
                }
                b'O' => self.held = Held::Ss3,
                ESC => {
                    self.sink.key(Key::Escape, Modifiers::NONE);
                    self.held = Held::Escape;
                }
                _ => {
                    self.sink.alt = true;
                    self.plain(b);
                }
            },
            Held::Ss3 => match functional(b) {
                Some(key) => self.sink.key(key, Modifiers::NONE),
                None => {
                    self.sink.typed('O', true);
                    self.byte(b);
                }
            },
            Held::Nothing if b == ESC && self.parser.is_ground() => self.held = Held::Escape,
            Held::Nothing => self.plain(b),
        }
    }

    fn plain(&mut self, b: u8) {
        // the parser has no use for it, and here it is a key
        if b == 0x7f && self.parser.is_ground() {
            return self.sink.control(b);
        }
        self.parser.feed(&[b], &mut self.sink);
    }
}

impl Sink {
    fn key(&mut self, key: Key, modifiers: Modifiers) {
        self.events.push(Event::Key(KeyEvent::new(key, modifiers)));
    }

    /// A character of the old encoding.
    fn typed(&mut self, c: char, alt: bool) {
        let plain = c.to_lowercase().next().filter(|p| *p != c);
        let modifiers = Modifiers {
            shift: plain.is_some(),
            alt,
            ..Modifiers::NONE
        };
        let key = plain.unwrap_or(c);
        self.events.push(Event::Key(KeyEvent {
            shifted: plain.map(|_| c),
            latin: latin(key),
            text: c.into(),
            ..KeyEvent::new(Key::Char(key), modifiers)
        }));
    }
}

impl Handler for Sink {
    fn print(&mut self, text: &str) {
        if let Some(pasted) = &mut self.pasted {
            if pasted.len() < MAX_PASTE {
                pasted.push_str(text);
            }
            return;
        }
        for c in text.chars() {
            let alt = std::mem::take(&mut self.alt);
            self.typed(c, alt);
        }
    }

    fn control(&mut self, byte: u8) {
        if let Some(pasted) = &mut self.pasted {
            // the end of a line comes as Enter
            match byte {
                b'\r' | b'\n' => pasted.push('\n'),
                b'\t' => pasted.push('\t'),
                _ => {}
            }
            return;
        }
        let alt = std::mem::take(&mut self.alt);
        let (key, control) = match byte {
            b'\r' => (Key::Enter, false),
            b'\t' => (Key::Tab, false),
            0x7f => (Key::Backspace, false),
            0x08 => (Key::Backspace, true),
            0 => (Key::Char(' '), true),
            1..=26 => (Key::Char(char::from(byte + b'a' - 1)), true),
            0x1c..=0x1f => (
                Key::Char(char::from(b"\\]^_"[usize::from(byte - 0x1c)])),
                true,
            ),
            _ => return,
        };
        let modifiers = Modifiers {
            alt,
            control,
            ..Modifiers::NONE
        };
        let latin = match key {
            Key::Char(c) => latin(c),
            _ => None,
        };
        self.events.push(Event::Key(KeyEvent {
            latin,
            ..KeyEvent::new(key, modifiers)
        }));
    }

    /// The decoder lets none of them through.
    fn escape(&mut self, _: u8, _: u8) {}

    fn csi(&mut self, csi: &Csi) {
        let groups: Vec<&[u16]> = csi.groups().collect();
        let first = csi.get(0, 0);
        let event = match (csi.prefix, csi.intermediate, csi.last) {
            (0, 0, b'~') if first == 200 => {
                self.pasted = Some(String::new());
                return;
            }
            (0, 0, b'~') if first == 201 => match self.pasted.take() {
                Some(text) => Event::Paste(text),
                None => return,
            },
            _ if self.pasted.is_some() => return,
            (0, 0, b'I') => Event::Focus(true),
            (0, 0, b'O') => Event::Focus(false),
            (b'<', 0, b'M' | b'm') => match mouse(csi) {
                Some(event) => event,
                None => return,
            },
            (b'?', 0, b'u') => Event::Answer(Answer::Keyboard),
            (b'?', b'$', b'y') if csi.get(1, 0) != 0 => Event::Answer(Answer::Mode(first)),
            (b'?', 0, b'c') => Event::Answer(Answer::End),
            (0, 0, last) => match key(last, &groups) {
                Some(event) => Event::Key(event),
                None => return,
            },
            _ => return,
        };
        self.events.push(event);
    }

    fn string(&mut self, kind: StringKind, data: &[u8]) {
        let Ok(text) = std::str::from_utf8(data) else {
            return;
        };
        let answer = match kind {
            StringKind::Dcs => text.strip_prefix(">|").map(|n| Answer::Name(n.into())),
            StringKind::Osc => color(text),
            _ => None,
        };
        self.events.extend(answer.map(Event::Answer));
    }
}

/// `11;rgb:1e1e/1e1e/2e2e` or `4;7;rgb:…`.
fn color(text: &str) -> Option<Answer> {
    let (code, rest) = text.split_once(';')?;
    match code {
        "4" => {
            let (index, color) = rest.split_once(';')?;
            Some(Answer::Palette(index.parse().ok()?, parse_color(color)?))
        }
        "10" | "11" | "12" => Some(Answer::Color(code.parse().ok()?, parse_color(rest)?)),
        _ => None,
    }
}

fn mouse(csi: &Csi) -> Option<Event> {
    let (code, x, y) = (csi.get(0, 0), csi.get(1, 1), csi.get(2, 1));
    let button = match code & 0b1100_0011 {
        0 => Some(Button::Left),
        1 => Some(Button::Middle),
        2 => Some(Button::Right),
        3 => None,
        64 => Some(Button::WheelUp),
        65 => Some(Button::WheelDown),
        66 => Some(Button::WheelLeft),
        67 => Some(Button::WheelRight),
        128 => Some(Button::Back),
        129 => Some(Button::Forward),
        _ => return None,
    };
    let action = match (code & 32 != 0, csi.last == b'M') {
        (true, _) => Action::Move(button),
        (false, true) => Action::Press(button?),
        (false, false) => Action::Release(button?),
    };
    let held = Modifiers {
        shift: code & 4 != 0,
        alt: code & 8 != 0,
        control: code & 16 != 0,
        ..Modifiers::NONE
    };
    Some(Event::Mouse {
        action,
        x: x - 1,
        y: y - 1,
        held,
    })
}

/// A key of `CSI … last`: of the protocol of Kitty or of the old one, which is
/// a part of it.
fn key(last: u8, groups: &[&[u16]]) -> Option<KeyEvent> {
    let group = |i: usize| groups.get(i).copied().unwrap_or_default();
    let number = |i: usize, sub: usize| group(i).get(sub).copied().unwrap_or(0);
    let (modifiers, kind) = held(number(1, 0), number(1, 1));
    let of = |key| KeyEvent {
        kind,
        ..KeyEvent::new(key, modifiers)
    };
    let character = |code: u16| char::from_u32(code.into()).filter(|c| *c != '\0');
    match last {
        b'u' => {
            let code = number(0, 0);
            let mut event = of(match code {
                27 => Key::Escape,
                13 => Key::Enter,
                9 => Key::Tab,
                127 => Key::Backspace,
                57376..=57398 => Key::F((code - 57376 + 13) as u8),
                57344..=63743 => Key::Other(Other::from_code(code)?),
                _ => Key::Char(character(code)?),
            });
            if let Key::Char(c) = event.key {
                event.shifted = character(number(0, 1));
                event.base = character(number(0, 2));
                event.latin = event.base.map_or_else(|| latin(c), latin);
            }
            event.text = group(2).iter().filter_map(|&c| character(c)).collect();
            Some(event)
        }
        b'~' => {
            let code = number(0, 0);
            // the way of xterm to tell any key: 27 ; modifiers ; character
            if code == 27 {
                let c = character(number(2, 0))?;
                let key = match c {
                    '\r' => Key::Enter,
                    '\t' => Key::Tab,
                    '\u{1b}' => Key::Escape,
                    '\u{7f}' => Key::Backspace,
                    c => Key::Char(c.to_lowercase().next().unwrap_or(c)),
                };
                return Some(KeyEvent {
                    latin: latin(c),
                    ..of(key)
                });
            }
            Some(of(match code {
                1 | 7 => Key::Home,
                2 => Key::Insert,
                3 => Key::Delete,
                4 | 8 => Key::End,
                5 => Key::PageUp,
                6 => Key::PageDown,
                11..=15 => Key::F((code - 10) as u8),
                17..=21 => Key::F((code - 11) as u8),
                23..=24 => Key::F((code - 12) as u8),
                29 => Key::Other(Other::Menu),
                _ => return None,
            }))
        }
        b'Z' => Some(KeyEvent::new(Key::Tab, Modifiers::SHIFT)),
        // `CSI 1 ; 2 R` is where the cursor is, and not F3
        b'R' => None,
        _ => functional(last).map(of),
    }
}

/// Keys that end with a letter, after `CSI` as after `ESC O`.
fn functional(last: u8) -> Option<Key> {
    Some(match last {
        b'A' => Key::Up,
        b'B' => Key::Down,
        b'C' => Key::Right,
        b'D' => Key::Left,
        b'E' => Key::Other(Other::PadBegin),
        b'F' => Key::End,
        b'H' => Key::Home,
        b'P'..=b'S' => Key::F(last - b'P' + 1),
        b'M' => Key::Enter,
        _ => return None,
    })
}

fn held(modifiers: u16, kind: u16) -> (Modifiers, Kind) {
    let bits = modifiers.saturating_sub(1);
    let held = Modifiers {
        shift: bits & 1 != 0,
        alt: bits & 2 != 0,
        control: bits & 4 != 0,
        logo: bits & 8 != 0,
        caps_lock: bits & 64 != 0,
        num_lock: bits & 128 != 0,
    };
    let kind = match kind {
        2 => Kind::Repeat,
        3 => Kind::Release,
        _ => Kind::Press,
    };
    (held, kind)
}

/// The Latin letter shortcuts go by. An old terminal does not tell which key
/// has typed a letter, so here only the usual Russian layout is known; for the
/// others there is a menu.
fn latin(c: char) -> Option<Latin> {
    const RUSSIAN: &str = "йцукенгшщзхъфывапролджэячсмитьбюё";
    const ENGLISH: &str = "qwertyuiop[]asdfghjkl;'zxcvbnm,.`";
    let plain = if c.is_ascii() {
        c.to_ascii_lowercase()
    } else {
        let c = c.to_lowercase().next()?;
        let place = RUSSIAN.chars().position(|r| r == c)?;
        ENGLISH.chars().nth(place)?
    };
    Some(Latin {
        plain,
        shifted: plain.to_ascii_uppercase(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use omni_term::keys::{Flags, encode};
    use omni_term::mouse;
    use omni_term::terminal::{Modes, Mouse};

    fn keys(bytes: &[u8]) -> Vec<KeyEvent> {
        let mut decoder = Decoder::default();
        let mut events = decoder.feed(bytes);
        events.extend(decoder.settle());
        events
            .into_iter()
            .map(|event| match event {
                Event::Key(key) => key,
                other => panic!("{other:?}"),
            })
            .collect()
    }

    fn with(shift: bool, alt: bool, control: bool) -> Modifiers {
        Modifiers {
            shift,
            alt,
            control,
            ..Modifiers::NONE
        }
    }

    #[test]
    fn every_key_of_omniterm_comes_back() {
        let mut modes = Modes::default();
        modes.keyboard = Flags::from_bits(31);
        let mut all = vec![
            Key::Enter,
            Key::Tab,
            Key::Backspace,
            Key::Escape,
            Key::Insert,
            Key::Delete,
            Key::Home,
            Key::End,
            Key::PageUp,
            Key::PageDown,
            Key::Up,
            Key::Down,
            Key::Left,
            Key::Right,
        ];
        all.extend((1..=35).map(Key::F));
        all.extend(Other::ALL.map(Key::Other));
        let mut decoder = Decoder {
            is_exact: true,
            ..Decoder::default()
        };
        for key in all {
            for bits in 0..8 {
                for kind in [Kind::Press, Kind::Repeat, Kind::Release] {
                    let event = KeyEvent {
                        kind,
                        ..KeyEvent::new(key, with(bits & 1 != 0, bits & 2 != 0, bits & 4 != 0))
                    };
                    let came = decoder.feed(&encode(&event, modes));
                    assert_eq!(came, [Event::Key(event)]);
                }
            }
        }
        // a letter with all that is known of it: Shift and the key of Ж
        let event = KeyEvent {
            shifted: Some('Ж'),
            base: Some(';'),
            latin: latin(';'),
            text: "Ж".into(),
            ..KeyEvent::new(Key::Char('ж'), Modifiers::SHIFT)
        };
        assert_eq!(decoder.feed(&encode(&event, modes)), [Event::Key(event)]);
    }

    #[test]
    fn an_old_terminal_is_understood() {
        let told = |bytes: &[u8]| {
            let all = keys(bytes);
            assert_eq!(all.len(), 1, "{bytes:?}: {all:?}");
            (all[0].key, all[0].modifiers, all[0].text.clone())
        };
        let (none, alt) = (Modifiers::NONE, with(false, true, false));
        let control = Modifiers::CONTROL;
        assert_eq!(told(b"a"), (Key::Char('a'), none, "a".into()));
        assert_eq!(told(b"A"), (Key::Char('a'), Modifiers::SHIFT, "A".into()));
        assert_eq!(told("ж".as_bytes()), (Key::Char('ж'), none, "ж".into()));
        assert_eq!(told(b"\x1bb"), (Key::Char('b'), alt, "b".into()));
        assert_eq!(told("\x1bж".as_bytes()), (Key::Char('ж'), alt, "ж".into()));
        let nothing = String::new();
        for (bytes, key, held) in [
            (&b"\x03"[..], Key::Char('c'), control),
            (b"\x00", Key::Char(' '), control),
            (b"\x1f", Key::Char('_'), control),
            (b"\r", Key::Enter, none),
            (b"\x7f", Key::Backspace, none),
            (b"\x1b\x7f", Key::Backspace, alt),
            (b"\x1b\r", Key::Enter, alt),
            (b"\x1b\x03", Key::Char('c'), with(false, true, true)),
            (b"\x1b", Key::Escape, none),
            (b"\x1b[A", Key::Up, none),
            (b"\x1bOA", Key::Up, none),
            (b"\x1bOP", Key::F(1), none),
            (b"\x1b[24~", Key::F(12), none),
            (b"\x1b[5;5~", Key::PageUp, control),
            (b"\x1b[1;2D", Key::Left, Modifiers::SHIFT),
            (b"\x1b[Z", Key::Tab, Modifiers::SHIFT),
            (b"\x1b[27;5;9~", Key::Tab, control),
        ] {
            assert_eq!(told(bytes), (key, held, nothing.clone()), "{bytes:?}");
        }
        // what looks like the beginning of a sequence was a key by itself
        for c in ['[', ']', 'P', '_', 'O'] {
            let (key, held, _) = told(&[ESC, c as u8]);
            assert_eq!(key, Key::Char(c.to_ascii_lowercase()));
            assert!(held.alt, "{c}");
        }
        let two = keys(b"\x1b\x1b");
        assert!(two.iter().all(|k| k.key == Key::Escape) && two.len() == 2);
    }

    #[test]
    fn a_sequence_may_be_torn_anywhere() {
        let all = "\x1b[1;5Cж\x1bOB\x1b[<0;3;4M\x1b[200~a\rб\x1b[201~\x1b[I";
        let whole = Decoder::default().feed(all.as_bytes());
        assert_eq!(whole.len(), 6);
        assert_eq!(whole[4], Event::Paste("a\nб".into()));
        for cut in 0..all.len() {
            let mut decoder = Decoder::default();
            let mut events = decoder.feed(&all.as_bytes()[..cut]);
            events.extend(decoder.feed(&all.as_bytes()[cut..]));
            assert_eq!(events, whole, "cut at {cut}");
        }
    }

    #[test]
    fn a_shortcut_is_known_in_russian_too() {
        let key = &keys("т".as_bytes())[0];
        assert!(key.is(Modifiers::NONE, Key::Char('n')));
        assert!(keys(b"n")[0].is(Modifiers::NONE, Key::Char('n')));
    }

    #[test]
    fn the_mouse_comes_back() {
        let mut modes = Modes::default();
        (modes.mouse, modes.sgr_mouse) = (Mouse::Motion, true);
        let held = with(false, true, true);
        for action in [
            Action::Press(Button::Left),
            Action::Release(Button::Right),
            Action::Move(None),
            Action::Move(Some(Button::Middle)),
            Action::Press(Button::WheelDown),
            Action::Press(Button::Forward),
        ] {
            let bytes = mouse::encode(action, 300, 7, held, modes);
            let event = Event::Mouse {
                action,
                x: 300,
                y: 7,
                held,
            };
            assert_eq!(Decoder::default().feed(&bytes), [event]);
        }
    }

    #[test]
    fn answers_are_told_from_keys() {
        let bytes = b"\x1bP>|omniterm 0.1.0\x1b\\\x1b[?0u\x1b[?2026;2$y\x1b[?1;0$y\
            \x1b]11;rgb:1e1e/1e1e/2e2e\x1b\\\x1b]4;3;rgb:ffff/0/0\x1b\\\x1b[?62;22c";
        let answers = [
            Answer::Name("omniterm 0.1.0".into()),
            Answer::Keyboard,
            Answer::Mode(2026),
            Answer::Color(11, Rgb(30, 30, 46)),
            Answer::Palette(3, Rgb(255, 0, 0)),
            Answer::End,
        ];
        let events = Decoder::default().feed(bytes);
        assert_eq!(events, answers.map(Event::Answer));
    }
}
