//! Splits the bytes of a program into text and control sequences.
//!
//! The states are those of the DEC parser (<https://vt100.net/emu/dec_ansi_parser>)
//! with UTF-8 and with subparameters after a colon. Any input is fine: what is
//! unknown or too long is skipped to its end and costs no memory.

use serde::{Deserialize, Serialize};

/// What a sequence turns into.
pub trait Handler {
    /// Text without control characters, in pieces of any size.
    fn print(&mut self, text: &str);
    /// A C0 control character.
    fn control(&mut self, byte: u8);
    /// `ESC intermediate last`; the intermediate is 0 when there is none.
    fn escape(&mut self, intermediate: u8, last: u8);
    fn csi(&mut self, csi: &Csi);
    /// The content of an OSC, DCS or APC string that came whole.
    fn string(&mut self, kind: StringKind, data: &[u8]);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum StringKind {
    Osc,
    Dcs,
    Apc,
    /// PM and SOS: nobody uses them.
    Other,
}

pub const MAX_PARAMS: usize = 32;

/// `CSI prefix params intermediate last`; 0 stands for a missing byte.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Csi {
    pub prefix: u8,
    pub intermediate: u8,
    pub last: u8,
    values: [u16; MAX_PARAMS],
    /// Bit n: value n follows a colon and belongs to the value before it.
    joined: u32,
    len: usize,
}

impl Csi {
    /// The parameter, or `default` when it is missing or zero.
    pub fn get(&self, index: usize, default: u16) -> u16 {
        match self.values[..self.len].get(index) {
            None | Some(0) => default,
            Some(&v) => v,
        }
    }

    /// The parameters, each with its subparameters: `4:3;1` is `[4, 3]`, `[1]`.
    pub fn groups(&self) -> impl Iterator<Item = &[u16]> {
        let mut at = 0;
        std::iter::from_fn(move || {
            let start = at;
            if start >= self.len {
                return None;
            }
            at += 1;
            while at < self.len && self.joined & (1 << at) != 0 {
                at += 1;
            }
            Some(&self.values[start..at])
        })
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    fn digit(&mut self, digit: u8) {
        self.len = self.len.max(1);
        if let Some(v) = self.values.get_mut(self.len - 1) {
            *v = v.saturating_mul(10).saturating_add(u16::from(digit));
        }
    }

    /// False: there are more parameters than any sequence has.
    fn separator(&mut self, joined: bool) -> bool {
        self.len = self.len.max(1);
        if self.len == MAX_PARAMS {
            return false;
        }
        if joined {
            self.joined |= 1 << self.len;
        }
        self.len += 1;
        true
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
enum State {
    #[default]
    Ground,
    Escape,
    EscapeIntermediate,
    /// More than one intermediate: no such sequence is known.
    EscapeIgnore,
    CsiStart,
    CsiParam,
    CsiIntermediate,
    CsiIgnore,
    String(StringKind),
    /// ESC inside a string: `\` ends it, anything else begins a new sequence.
    StringEscape(StringKind),
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Parser {
    state: State,
    csi: Csi,
    intermediate: u8,
    string: Vec<u8>,
    /// The string is over the limit: it is skipped to its end.
    overflow: bool,
    /// The start of a character whose rest has not come yet.
    partial: Vec<u8>,
}

const BEL: u8 = 0x07;
const CAN: u8 = 0x18;
const SUB: u8 = 0x1a;
const ESC: u8 = 0x1b;
const DEL: u8 = 0x7f;

impl Parser {
    /// A longer OSC, DCS or APC string is dropped whole.
    pub const MAX_STRING: usize = 1 << 20;

    /// It is not in the middle of a sequence.
    pub fn is_ground(&self) -> bool {
        self.state == State::Ground
    }

    /// Whether a parser that came from elsewhere can be used.
    pub(crate) fn is_sound(&self) -> bool {
        self.csi.len <= MAX_PARAMS
            && self.string.len() <= Self::MAX_STRING
            && self.partial.len() < 4
    }

    pub fn feed(&mut self, mut bytes: &[u8], to: &mut impl Handler) {
        while let Some(&first) = bytes.first() {
            let used = match self.state {
                State::Ground => self.ground(bytes, to),
                State::String(kind) => self.string(kind, bytes, to),
                _ => {
                    self.sequence(first, to);
                    1
                }
            };
            bytes = &bytes[used..];
        }
    }

    fn ground(&mut self, bytes: &[u8], to: &mut impl Handler) -> usize {
        let end = text_end(bytes);
        if end > 0 {
            self.text(&bytes[..end], end == bytes.len(), to);
            return end;
        }
        if !self.partial.is_empty() {
            self.partial.clear();
            to.print("\u{fffd}");
        }
        match bytes[0] {
            ESC => self.begin_escape(),
            DEL => {}
            c => to.control(c),
        }
        1
    }

    /// Text without control characters; `open`: more bytes of it may come.
    fn text(&mut self, mut bytes: &[u8], open: bool, to: &mut impl Handler) {
        while !self.partial.is_empty() && !bytes.is_empty() {
            self.partial.push(bytes[0]);
            match std::str::from_utf8(&self.partial) {
                Ok(s) => {
                    to.print(s);
                    self.partial.clear();
                    bytes = &bytes[1..];
                }
                Err(e) if e.error_len().is_none() => bytes = &bytes[1..],
                Err(_) => {
                    // this byte does not belong to it and is looked at again
                    to.print("\u{fffd}");
                    self.partial.clear();
                }
            }
        }
        while !bytes.is_empty() {
            let e = match std::str::from_utf8(bytes) {
                Ok(s) => return to.print(s),
                Err(e) => e,
            };
            let (good, rest) = bytes.split_at(e.valid_up_to());
            if let Ok(s) = std::str::from_utf8(good)
                && !s.is_empty()
            {
                to.print(s);
            }
            match e.error_len() {
                Some(n) => {
                    to.print("\u{fffd}");
                    bytes = &rest[n..];
                }
                None if open => {
                    self.partial.extend_from_slice(rest);
                    return;
                }
                None => return to.print("\u{fffd}"),
            }
        }
    }

    fn begin_escape(&mut self) {
        self.state = State::Escape;
        self.intermediate = 0;
    }

    /// One byte of an escape or control sequence.
    fn sequence(&mut self, byte: u8, to: &mut impl Handler) {
        if let State::StringEscape(kind) = self.state {
            self.state = State::Ground;
            if byte == b'\\' {
                return self.end_string(kind, to);
            }
            self.drop_string();
            self.begin_escape();
        }
        match byte {
            ESC => return self.begin_escape(),
            CAN | SUB => {
                self.state = State::Ground;
                return;
            }
            // control characters work in the middle of a sequence too
            0..=0x1f => return to.control(byte),
            DEL.. => {
                // not ASCII: the sequence is broken
                if byte != DEL {
                    self.state = State::Ground;
                }
                return;
            }
            _ => {}
        }
        match self.state {
            State::Escape => self.escape(byte, to),
            State::EscapeIntermediate => match byte {
                0x20..=0x2f => self.state = State::EscapeIgnore,
                _ => {
                    self.state = State::Ground;
                    to.escape(self.intermediate, byte);
                }
            },
            State::EscapeIgnore => {
                if byte >= 0x30 {
                    self.state = State::Ground;
                }
            }
            _ => self.csi(byte, to),
        }
    }

    fn escape(&mut self, byte: u8, to: &mut impl Handler) {
        let string = |parser: &mut Self, kind| {
            parser.drop_string();
            parser.state = State::String(kind);
        };
        match byte {
            b'[' => {
                self.csi = Csi::default();
                self.state = State::CsiStart;
            }
            b']' => string(self, StringKind::Osc),
            b'P' => string(self, StringKind::Dcs),
            b'_' => string(self, StringKind::Apc),
            b'^' | b'X' => string(self, StringKind::Other),
            0x20..=0x2f => {
                self.intermediate = byte;
                self.state = State::EscapeIntermediate;
            }
            _ => {
                self.state = State::Ground;
                to.escape(0, byte);
            }
        }
    }

    fn csi(&mut self, byte: u8, to: &mut impl Handler) {
        let next = match (self.state, byte) {
            (State::CsiIgnore, 0x40..) => State::Ground,
            (State::CsiIgnore, _) => State::CsiIgnore,
            (_, 0x40..) => {
                self.state = State::Ground;
                self.csi.last = byte;
                return to.csi(&self.csi);
            }
            (State::CsiStart, b'<'..=b'?') => {
                self.csi.prefix = byte;
                State::CsiParam
            }
            (State::CsiStart | State::CsiParam, b'0'..=b'9') => {
                self.csi.digit(byte - b'0');
                State::CsiParam
            }
            (State::CsiStart | State::CsiParam, b';' | b':') => {
                if self.csi.separator(byte == b':') {
                    State::CsiParam
                } else {
                    State::CsiIgnore
                }
            }
            (State::CsiStart | State::CsiParam, 0x20..=0x2f) => {
                self.csi.intermediate = byte;
                State::CsiIntermediate
            }
            _ => State::CsiIgnore,
        };
        self.state = next;
    }

    fn string(&mut self, kind: StringKind, bytes: &[u8], to: &mut impl Handler) -> usize {
        let ends = |b: &u8| matches!(*b, ESC | CAN | SUB) || *b == BEL && kind == StringKind::Osc;
        let end = bytes.iter().position(ends).unwrap_or(bytes.len());
        if self.overflow || self.string.len() + end > Self::MAX_STRING {
            self.drop_string();
            self.overflow = true;
        } else {
            self.string.extend_from_slice(&bytes[..end]);
        }
        let Some(&last) = bytes.get(end) else {
            return end;
        };
        match last {
            ESC => self.state = State::StringEscape(kind),
            BEL => {
                self.state = State::Ground;
                self.end_string(kind, to);
            }
            _ => {
                self.state = State::Ground;
                self.drop_string();
            }
        }
        end + 1
    }

    fn end_string(&mut self, kind: StringKind, to: &mut impl Handler) {
        if !self.overflow {
            to.string(kind, &self.string);
        }
        self.drop_string();
    }

    fn drop_string(&mut self) {
        self.string.clear();
        // one long string must not hold its memory for ever
        self.string.shrink_to(4096);
        self.overflow = false;
    }
}

/// Where the text at the start of `bytes` ends: at a control character.
fn text_end(bytes: &[u8]) -> usize {
    let is_text = |b: u8| b >= 0x20 && b != DEL;
    // whole blocks first: the compiler turns this into vector instructions
    let (blocks, _) = bytes.as_chunks::<32>();
    let good = blocks
        .iter()
        .take_while(|block| block.iter().fold(true, |ok, &b| ok & is_text(b)))
        .count();
    let start = good * 32;
    let rest = &bytes[start..];
    start + rest.iter().position(|&b| !is_text(b)).unwrap_or(rest.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Log(Vec<String>);

    impl Handler for Log {
        fn print(&mut self, text: &str) {
            match self.0.last_mut() {
                Some(last) if last.starts_with('"') => last.push_str(text),
                _ => self.0.push(format!("\"{text}")),
            }
        }
        fn control(&mut self, byte: u8) {
            self.0.push(format!("^{byte:02x}"));
        }
        fn escape(&mut self, intermediate: u8, last: u8) {
            self.0.push(format!("esc {intermediate} {}", last as char));
        }
        fn csi(&mut self, csi: &Csi) {
            let groups: Vec<_> = csi.groups().collect();
            let (p, i, l) = (csi.prefix, csi.intermediate, csi.last as char);
            self.0.push(format!("csi {p} {groups:?} {i} {l}"));
        }
        fn string(&mut self, kind: StringKind, data: &[u8]) {
            let data = String::from_utf8_lossy(data);
            self.0.push(format!("{kind:?} {data}"));
        }
    }

    fn parse(bytes: &[u8]) -> Vec<String> {
        let mut log = Log::default();
        Parser::default().feed(bytes, &mut log);
        // a program's writes are cut anywhere: byte by byte is the same
        let (mut slow, mut parser) = (Log::default(), Parser::default());
        for b in bytes {
            parser.feed(&[*b], &mut slow);
        }
        assert_eq!(log.0, slow.0, "{:?}", String::from_utf8_lossy(bytes));
        log.0
    }

    #[test]
    fn text_and_controls() {
        assert_eq!(
            parse("hi, мир 漢\r\n".as_bytes()),
            ["\"hi, мир 漢", "^0d", "^0a"]
        );
        let long = "x".repeat(100);
        assert_eq!(
            parse(format!("{long}\t").as_bytes()),
            [&format!("\"{long}"), "^09"]
        );
    }

    #[test]
    fn broken_utf8_becomes_a_mark() {
        assert_eq!(parse(b"a\xffb"), ["\"a\u{fffd}b"]);
        assert_eq!(parse(b"\xd0\xd0\xbc"), ["\"\u{fffd}м"]);
        assert_eq!(parse(b"\xe6\xbc\n"), ["\"\u{fffd}", "^0a"]);
        assert_eq!(parse(b"\xe6\xbca"), ["\"\u{fffd}a"]);
    }

    #[test]
    fn parameters_and_subparameters() {
        assert_eq!(parse(b"\x1b[m"), ["csi 0 [] 0 m"]);
        assert_eq!(parse(b"\x1b[;5H"), ["csi 0 [[0], [5]] 0 H"]);
        assert_eq!(
            parse(b"\x1b[4:3;58:2::1:2:3m"),
            ["csi 0 [[4, 3], [58, 2, 0, 1, 2, 3]] 0 m"]
        );
        assert_eq!(parse(b"\x1b[?2026$p"), ["csi 63 [[2026]] 36 p"]);
        assert_eq!(parse(b"\x1b[99999999m"), ["csi 0 [[65535]] 0 m"]);
    }

    #[test]
    fn escapes() {
        assert_eq!(parse(b"\x1b7\x1b(0"), ["esc 0 7", "esc 40 0"]);
        // a control character inside, a sequence cut off by another one
        assert_eq!(parse(b"\x1b[3\n1m"), ["^0a", "csi 0 [[31]] 0 m"]);
        assert_eq!(parse(b"\x1b[3\x1b[1mx"), ["csi 0 [[1]] 0 m", "\"x"]);
        assert_eq!(parse(b"\x1b[3\x18x"), ["\"x"]);
    }

    #[test]
    fn too_many_parameters_are_skipped_whole() {
        let many = format!("\x1b[{}mx", "1;".repeat(500));
        assert_eq!(parse(many.as_bytes()), ["\"x"]);
    }

    #[test]
    fn strings() {
        assert_eq!(parse(b"\x1b]0;hi\x07x"), ["Osc 0;hi", "\"x"]);
        assert_eq!(parse(b"\x1b]0;hi\x1b\\x"), ["Osc 0;hi", "\"x"]);
        // BEL ends only an OSC
        assert_eq!(parse(b"\x1b_Ga\x07b\x1b\\"), ["Apc Ga\x07b"]);
        assert_eq!(parse(b"\x1bPq\x18x"), ["\"x"]);
        // cut off by another sequence
        assert_eq!(parse(b"\x1b]0;hi\x1b[1mx"), ["csi 0 [[1]] 0 m", "\"x"]);
    }

    #[test]
    fn a_string_without_an_end_costs_no_memory() {
        let (mut parser, mut log) = (Parser::default(), Log::default());
        parser.feed(b"\x1b_G", &mut log);
        for _ in 0..64 {
            parser.feed(&[b'A'; 1 << 16], &mut log);
            assert!(parser.string.capacity() <= 2 * Parser::MAX_STRING);
        }
        assert!(parser.string.capacity() <= 4096);
        parser.feed(b"\x1b\\ok", &mut log);
        assert_eq!(log.0, ["\"ok"]);
    }
}
