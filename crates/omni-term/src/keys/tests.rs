use super::*;

const ALT: Modifiers = Modifiers {
    alt: true,
    ..Modifiers::NONE
};
const CONTROL: Modifiers = Modifiers::CONTROL;
const SHIFT: Modifiers = Modifiers::SHIFT;
const NONE: Modifiers = Modifiers::NONE;
const LOCKS: Modifiers = Modifiers {
    caps_lock: true,
    num_lock: true,
    ..NONE
};

fn modes(flags: u16) -> Modes {
    let mut modes = Modes::default();
    modes.keyboard = Flags::from_bits(flags);
    modes
}

/// A key with a character: what it types without and with Shift, in the
/// layout and in English.
fn typing(own: [char; 2], english: [char; 2], modifiers: Modifiers) -> KeyEvent {
    let [c, shifted] = own;
    let text = if modifiers.shift { shifted } else { c };
    KeyEvent {
        shifted: Some(shifted),
        base: Some(english[0]),
        latin: Some(Latin {
            plain: english[0],
            shifted: english[1],
        }),
        text: text.into(),
        ..KeyEvent::new(Key::Char(c), modifiers)
    }
}

fn english(own: [char; 2], modifiers: Modifiers) -> KeyEvent {
    typing(own, own, modifiers)
}

fn russian_s(modifiers: Modifiers) -> KeyEvent {
    typing(['с', 'С'], ['c', 'C'], modifiers)
}

fn sent(event: &KeyEvent, flags: u16) -> String {
    let bytes = encode(event, modes(flags));
    String::from_utf8(bytes).unwrap().replace('\x1b', "ESC ")
}

fn kind(kind: Kind, event: KeyEvent) -> KeyEvent {
    KeyEvent { kind, ..event }
}

#[test]
fn text_keys_as_in_the_table_of_the_specification() {
    let held = [
        NONE,
        SHIFT,
        ALT,
        CONTROL,
        Modifiers { shift: true, ..ALT },
        Modifiers {
            control: true,
            ..ALT
        },
        Modifiers::CONTROL_SHIFT,
    ];
    let row = |own| held.map(|m| sent(&english(own, m), 0));
    let i = ["i", "I", "ESC i", "\t", "ESC I", "ESC \t", "ESC [105;6u"];
    assert_eq!(row(['i', 'I']), i);
    let three = ["3", "#", "ESC 3", "ESC ", "ESC #", "ESC ESC ", "ESC [51;6u"];
    assert_eq!(row(['3', '#']), three);
    let semicolon = [";", ":", "ESC ;", ";", "ESC :", "ESC ;", "ESC [59;6u"];
    assert_eq!(row([';', ':']), semicolon);
}

#[test]
fn old_control_codes() {
    let code = |own, m| encode(&english(own, m), modes(0));
    assert_eq!(code(['c', 'C'], CONTROL), b"\x03");
    assert_eq!(code([' ', ' '], CONTROL), b"\0");
    assert_eq!(code(['[', '{'], CONTROL), b"\x1b");
    // undo and the mark of readline and Emacs
    assert_eq!(code(['-', '_'], Modifiers::CONTROL_SHIFT), b"\x1f");
    assert_eq!(code(['2', '@'], Modifiers::CONTROL_SHIFT), b"\0");
}

#[test]
fn a_shortcut_does_not_depend_on_the_language() {
    let shift = Modifiers::CONTROL_SHIFT;
    assert_eq!(sent(&russian_s(NONE), 0), "с");
    assert_eq!(sent(&russian_s(SHIFT), 0), "С");
    assert_eq!(encode(&russian_s(CONTROL), modes(0)), b"\x03");
    assert_eq!(sent(&russian_s(ALT), 0), "ESC c");
    assert!(russian_s(shift).is(shift, Key::Char('c')));
    assert!(!russian_s(shift).is(CONTROL, Key::Char('c')));
    let locked = Modifiers {
        num_lock: true,
        ..shift
    };
    assert!(russian_s(locked).is(shift, Key::Char('c')));

    // Neovim asks for 1 and 2: it must know Ctrl+С too
    assert_eq!(sent(&russian_s(CONTROL), 3), "ESC [99;5u");
    // who asks for both keys gets them as the protocol says
    assert_eq!(sent(&russian_s(CONTROL), 5), "ESC [1089::99;5u");
    assert_eq!(sent(&russian_s(shift), 5), "ESC [1089:1057:99;6u");
    // text stays Russian
    assert_eq!(sent(&russian_s(NONE), 3), "с");
    assert_eq!(sent(&russian_s(SHIFT), 24), "ESC [1089;2;1057u");
}

#[test]
fn a_letter_of_a_latin_layout_is_itself() {
    let o = |modifiers| KeyEvent {
        latin: None,
        ..typing(['ö', 'Ö'], [';', ':'], modifiers)
    };
    assert_eq!(sent(&o(ALT), 0), "ESC ö");
    assert_eq!(sent(&o(CONTROL), 0), "ESC [246;5u");
    assert_eq!(sent(&o(CONTROL), 4), "ESC [246::59;5u");
}

#[test]
fn keys_without_text() {
    let key = |key, m| sent(&KeyEvent::new(key, m), 0);
    assert_eq!(key(Key::Up, NONE), "ESC [A");
    assert_eq!(key(Key::Left, CONTROL), "ESC [1;5D");
    assert_eq!(key(Key::Delete, NONE), "ESC [3~");
    assert_eq!(key(Key::PageUp, CONTROL), "ESC [5;5~");
    assert_eq!(key(Key::Backspace, ALT), "ESC \x7f");
    assert_eq!(key(Key::Tab, SHIFT), "ESC [Z");
    let f: Vec<_> = [1, 3, 4, 5, 6, 10, 11, 12, 13, 35]
        .map(|n| key(Key::F(n), NONE))
        .into();
    let expected = [
        "OP", "OR", "OS", "[15~", "[17~", "[21~", "[23~", "[24~", "[57376u", "[57398u",
    ];
    assert_eq!(f, expected.map(|e| format!("ESC {e}")));
    assert_eq!(key(Key::F(3), SHIFT), "ESC [13;2~");

    let mut application = Modes::default();
    application.cursor_keys = true;
    let up = |m| encode(&KeyEvent::new(Key::Up, m), application);
    assert_eq!(up(NONE), b"\x1bOA");
    assert_eq!(up(CONTROL), b"\x1b[1;5A");
    // the locks are none of the business of old programs
    assert_eq!(up(LOCKS), b"\x1bOA");
}

#[test]
fn the_keypad_is_told_apart_only_on_request() {
    let enter = KeyEvent::new(Key::Other(Other::PadEnter), NONE);
    assert_eq!(sent(&enter, 0), "\r");
    assert_eq!(sent(&enter, 1), "ESC [57414u");
    let left = KeyEvent::new(Key::Other(Other::PadLeft), CONTROL);
    assert_eq!(sent(&left, 0), "ESC [1;5D");
    assert_eq!(sent(&left, 1), "ESC [57417;5u");
    let one = KeyEvent {
        text: "1".into(),
        ..KeyEvent::new(Key::Other(Other::Pad1), NONE)
    };
    assert_eq!(sent(&one, 1), "1");
    assert_eq!(sent(&one, 8), "ESC [57400u");
}

#[test]
fn no_key_is_taken_for_another() {
    let key = |key, m| sent(&KeyEvent::new(key, m), 1);
    assert_eq!(key(Key::Escape, NONE), "ESC [27u");
    assert_eq!(key(Key::Enter, NONE), "\r");
    assert_eq!(key(Key::Enter, LOCKS), "\r");
    assert_eq!(key(Key::Enter, SHIFT), "ESC [13;2u");
    assert_eq!(key(Key::Tab, SHIFT), "ESC [9;2u");
    assert_eq!(key(Key::Up, NONE), "ESC [A");
    assert_eq!(sent(&english(['i', 'I'], CONTROL), 1), "ESC [105;5u");
    assert_eq!(sent(&english(['a', 'A'], ALT), 1), "ESC [97;3u");
    assert_eq!(sent(&english(['a', 'A'], SHIFT), 1), "A");
}

#[test]
fn repeats_and_releases() {
    let up = || KeyEvent::new(Key::Up, NONE);
    assert_eq!(sent(&kind(Kind::Repeat, up()), 0), "ESC [A");
    assert_eq!(sent(&kind(Kind::Release, up()), 0), "");
    assert_eq!(sent(&kind(Kind::Repeat, up()), 3), "ESC [1;1:2A");
    assert_eq!(sent(&kind(Kind::Release, up()), 3), "ESC [1;1:3A");
    // text and the keys that save a broken terminal
    let a = || english(['a', 'A'], NONE);
    assert_eq!(sent(&kind(Kind::Release, a()), 3), "");
    assert_eq!(sent(&kind(Kind::Release, a()), 10), "ESC [97;1:3u");
    let enter = || KeyEvent::new(Key::Enter, NONE);
    assert_eq!(sent(&kind(Kind::Release, enter()), 3), "");
    assert_eq!(sent(&kind(Kind::Release, enter()), 10), "ESC [13;1:3u");
}

#[test]
fn every_key_as_a_code() {
    let shift = KeyEvent::new(Key::Other(Other::LeftShift), SHIFT);
    assert_eq!(sent(&shift, 7), "");
    assert_eq!(sent(&shift, 8), "ESC [57441;2u");
    assert_eq!(sent(&english(['a', 'A'], NONE), 8), "ESC [97u");
    assert_eq!(sent(&english(['a', 'A'], NONE), 24), "ESC [97;;97u");
    assert_eq!(sent(&english(['a', 'A'], LOCKS), 8), "ESC [97;193u");
    assert_eq!(sent(&english(['a', 'A'], SHIFT), 28), "ESC [97:65;2;65u");
    assert_eq!(
        String::from_utf8(text("å", modes(24))).unwrap(),
        "\x1b[0;;229u"
    );
    assert_eq!(text("日本", modes(8)), "日本".as_bytes());
    assert_eq!(text("a\x1b[c", modes(0)), b"a[c");
}
