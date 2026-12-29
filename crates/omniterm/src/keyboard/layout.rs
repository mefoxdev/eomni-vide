//! What a key means in the layouts a person has.

use omni_term::keys::{Key, KeyEvent, Kind, Latin, Modifiers, Other};
use std::env;
use xkbcommon::xkb::{self, Keysym};

/// X11 counted keys from 8, and layouts still do.
const FIRST_CODE: u32 = 8;

pub struct Layout {
    state: xkb::State,
    compose: Option<xkb::compose::State>,
    shift: xkb::ModMask,
    /// For each layout of the keymap: whether it has Latin letters.
    is_latin: Vec<bool>,
}

/// A key as the keyboard sent it, and what it means.
#[derive(Clone, Debug)]
pub struct Stroke {
    /// The number of the key itself, whatever the layout.
    pub code: u32,
    pub event: KeyEvent,
    /// Shift and the like: GPUI does not report them as keys.
    pub is_modifier: bool,
    /// A part of a character that is not whole yet, like ´ before e.
    pub is_composing: bool,
}

impl Layout {
    /// From the text of a keymap, as the compositor sends it.
    pub fn new(keymap: String) -> Option<Layout> {
        let context = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
        let keymap = xkb::Keymap::new_from_string(
            &context,
            keymap,
            xkb::KEYMAP_FORMAT_TEXT_V1,
            xkb::KEYMAP_COMPILE_NO_FLAGS,
        )?;
        let locale = ["LC_ALL", "LC_CTYPE", "LANG"]
            .iter()
            .filter_map(env::var_os)
            .find(|v| !v.is_empty())
            .unwrap_or_else(|| "C".into());
        let flags = xkb::compose::COMPILE_NO_FLAGS;
        let table = xkb::compose::Table::new_from_locale(&context, &locale, flags);
        let mut layout = Layout {
            state: xkb::State::new(&keymap),
            compose: table
                .ok()
                .map(|t| xkb::compose::State::new(&t, xkb::compose::STATE_NO_FLAGS)),
            shift: 1 << keymap.mod_get_index(xkb::MOD_NAME_SHIFT),
            is_latin: vec![],
        };
        layout.is_latin = (0..keymap.num_layouts())
            .map(|group| {
                let letters = (KEY_Q..=KEY_SLASH)
                    .filter_map(|code| layout.char_in(code, group, false))
                    .filter(char::is_ascii_lowercase);
                // a few are missing in some Latin layouts: Turkish has ı for i
                letters.count() >= 20
            })
            .collect();
        Some(layout)
    }

    pub fn set_modifiers(&mut self, depressed: u32, latched: u32, locked: u32, group: u32) {
        let state = &mut self.state;
        state.update_mask(depressed, latched, locked, 0, 0, group);
    }

    pub fn modifiers(&self) -> Modifiers {
        let held = |name| {
            self.state
                .mod_name_is_active(name, xkb::STATE_MODS_EFFECTIVE)
        };
        Modifiers {
            shift: held(xkb::MOD_NAME_SHIFT),
            alt: held(xkb::MOD_NAME_ALT),
            control: held(xkb::MOD_NAME_CTRL),
            logo: held(xkb::MOD_NAME_LOGO),
            caps_lock: held(xkb::MOD_NAME_CAPS),
            num_lock: held(xkb::MOD_NAME_NUM),
        }
    }

    /// The window has lost the keyboard: a character begun in it is no more.
    pub fn forget_composed(&mut self) {
        if let Some(compose) = &mut self.compose {
            compose.reset();
        }
    }

    /// None: nothing is known of such a key.
    pub fn stroke(&mut self, code: u32, kind: Kind) -> Option<Stroke> {
        let key = xkb::Keycode::new(code + FIRST_CODE);
        let group = self.state.serialize_layout(xkb::STATE_LAYOUT_EFFECTIVE);
        let symbol = self.state.key_get_one_sym(key);
        let is_modifier = symbol.is_modifier_key();

        let mut text = match self.state.key_get_utf32(key) {
            0..=31 | 127 => String::new(),
            _ => self.state.key_get_utf8(key),
        };
        let mut is_composing = false;
        if kind == Kind::Press && !is_modifier {
            is_composing = self.compose(symbol, &mut text);
        }

        let char_here = self.char_in(code, group, false);
        let english = english(code);
        // the keypad changes with Num Lock, the other keys of this kind with
        // Shift and Alt: that is not what they are
        let named = if symbol.is_keypad_key() {
            named(symbol)
        } else {
            named(self.symbol_in(code, group, false))
        };
        let own = named.or_else(|| {
            // what types nothing by itself, like a dead key, is called by its place
            let c = char_here.or(english.map(|e| e.plain))?;
            Some(Key::Char(c.to_lowercase().next().unwrap_or(c)))
        })?;
        let is_character = matches!(own, Key::Char(_));
        let shifted = self.char_in(code, group, true);
        let event = KeyEvent {
            key: own,
            shifted: shifted.filter(|&c| is_character && Key::Char(c) != own),
            base: english.map(|e| e.plain).filter(|_| is_character),
            latin: is_character
                .then(|| self.latin(code, key, group, symbol))
                .flatten(),
            text,
            modifiers: self.modifiers(),
            kind,
        };
        Some(Stroke {
            code,
            event,
            is_modifier,
            is_composing,
        })
    }

    /// Makes ´ and e into é. True: there is more to come.
    fn compose(&mut self, symbol: Keysym, text: &mut String) -> bool {
        let Some(compose) = &mut self.compose else {
            return false;
        };
        compose.feed(symbol);
        match compose.status() {
            xkb::Status::Composing => text.clear(),
            xkb::Status::Composed => *text = compose.utf8().unwrap_or_default(),
            xkb::Status::Cancelled => {
                // the key that has broken it off may begin the next one
                compose.feed(symbol);
            }
            xkb::Status::Nothing => {}
        }
        compose.status() == xkb::Status::Composing
    }

    /// The key for shortcuts: in this layout if it is Latin, else in the
    /// Latin one the person has besides it, else in English.
    fn latin(&self, code: u32, key: xkb::Keycode, group: u32, symbol: Keysym) -> Option<Latin> {
        // with AltGr: where [ is AltGr+8, Ctrl+[ is Ctrl+AltGr+8
        if self.state.key_get_level(key, group) >= 2
            && let Some(c) = char_of(symbol).filter(char::is_ascii_graphic)
        {
            return Some(Latin {
                plain: c,
                shifted: c,
            });
        }
        let of = |group| {
            let plain = self.char_in(code, group, false)?;
            let shifted = self.char_in(code, group, true).unwrap_or(plain);
            plain.is_ascii().then_some(Latin { plain, shifted })
        };
        if self.is_latin(group) {
            return of(group);
        }
        let latin = (0..self.is_latin.len() as u32).find(|&g| self.is_latin(g));
        latin.and_then(of).or_else(|| english(code))
    }

    fn is_latin(&self, group: u32) -> bool {
        self.is_latin.get(group as usize) == Some(&true)
    }

    fn symbol_in(&self, code: u32, group: u32, shift: bool) -> Keysym {
        let mut state = xkb::State::new(&self.state.get_keymap());
        let held = if shift { self.shift } else { 0 };
        state.update_mask(held, 0, 0, 0, 0, group);
        state.key_get_one_sym(xkb::Keycode::new(code + FIRST_CODE))
    }

    fn char_in(&self, code: u32, group: u32, shift: bool) -> Option<char> {
        char_of(self.symbol_in(code, group, shift))
    }
}

fn char_of(symbol: Keysym) -> Option<char> {
    char::from_u32(xkb::keysym_to_utf32(symbol)).filter(|c| !c.is_control())
}

const KEY_Q: u32 = 16;
const KEY_SLASH: u32 = 53;

/// What an English PC-101 keyboard has at this place.
fn english(code: u32) -> Option<Latin> {
    let rows = [
        (2, "1234567890-=", "!@#$%^&*()_+"),
        (KEY_Q, "qwertyuiop[]", "QWERTYUIOP{}"),
        (30, "asdfghjkl;'`", "ASDFGHJKL:\"~"),
        (43, "\\zxcvbnm,./", "|ZXCVBNM<>?"),
        (57, " ", " "),
    ];
    rows.iter().find_map(|(first, plain, shifted)| {
        let at = code.checked_sub(*first)? as usize;
        Some(Latin {
            plain: plain.chars().nth(at)?,
            shifted: shifted.chars().nth(at)?,
        })
    })
}

/// Keys that are known by a name, not by a character.
fn named(symbol: Keysym) -> Option<Key> {
    const F1: u32 = Keysym::F1.raw();
    const F35: u32 = Keysym::F35.raw();
    if let raw @ F1..=F35 = symbol.raw() {
        return Some(Key::F((raw - F1) as u8 + 1));
    }
    let other = match symbol {
        Keysym::Return => return Some(Key::Enter),
        Keysym::Tab | Keysym::ISO_Left_Tab => return Some(Key::Tab),
        Keysym::BackSpace => return Some(Key::Backspace),
        Keysym::Escape => return Some(Key::Escape),
        Keysym::Insert => return Some(Key::Insert),
        Keysym::Delete => return Some(Key::Delete),
        Keysym::Home => return Some(Key::Home),
        Keysym::End => return Some(Key::End),
        Keysym::Page_Up => return Some(Key::PageUp),
        Keysym::Page_Down => return Some(Key::PageDown),
        Keysym::Up => return Some(Key::Up),
        Keysym::Down => return Some(Key::Down),
        Keysym::Left => return Some(Key::Left),
        Keysym::Right => return Some(Key::Right),
        Keysym::Caps_Lock => Other::CapsLock,
        Keysym::Scroll_Lock => Other::ScrollLock,
        Keysym::Num_Lock => Other::NumLock,
        Keysym::Print | Keysym::Sys_Req => Other::PrintScreen,
        Keysym::Pause | Keysym::Break => Other::Pause,
        Keysym::Menu => Other::Menu,
        Keysym::KP_0 => Other::Pad0,
        Keysym::KP_1 => Other::Pad1,
        Keysym::KP_2 => Other::Pad2,
        Keysym::KP_3 => Other::Pad3,
        Keysym::KP_4 => Other::Pad4,
        Keysym::KP_5 => Other::Pad5,
        Keysym::KP_6 => Other::Pad6,
        Keysym::KP_7 => Other::Pad7,
        Keysym::KP_8 => Other::Pad8,
        Keysym::KP_9 => Other::Pad9,
        Keysym::KP_Decimal => Other::PadDecimal,
        Keysym::KP_Divide => Other::PadDivide,
        Keysym::KP_Multiply => Other::PadMultiply,
        Keysym::KP_Subtract => Other::PadSubtract,
        Keysym::KP_Add => Other::PadAdd,
        Keysym::KP_Enter => Other::PadEnter,
        Keysym::KP_Equal => Other::PadEqual,
        Keysym::KP_Separator => Other::PadSeparator,
        Keysym::KP_Left => Other::PadLeft,
        Keysym::KP_Right => Other::PadRight,
        Keysym::KP_Up => Other::PadUp,
        Keysym::KP_Down => Other::PadDown,
        Keysym::KP_Page_Up => Other::PadPageUp,
        Keysym::KP_Page_Down => Other::PadPageDown,
        Keysym::KP_Home => Other::PadHome,
        Keysym::KP_End => Other::PadEnd,
        Keysym::KP_Insert => Other::PadInsert,
        Keysym::KP_Delete => Other::PadDelete,
        Keysym::KP_Begin => Other::PadBegin,
        Keysym::XF86_AudioPlay => Other::MediaPlayPause,
        Keysym::XF86_AudioPause => Other::MediaPause,
        Keysym::XF86_AudioStop => Other::MediaStop,
        Keysym::XF86_AudioForward => Other::MediaFastForward,
        Keysym::XF86_AudioRewind => Other::MediaRewind,
        Keysym::XF86_AudioNext => Other::MediaNext,
        Keysym::XF86_AudioPrev => Other::MediaPrevious,
        Keysym::XF86_AudioRecord => Other::MediaRecord,
        Keysym::XF86_AudioLowerVolume => Other::VolumeDown,
        Keysym::XF86_AudioRaiseVolume => Other::VolumeUp,
        Keysym::XF86_AudioMute => Other::VolumeMute,
        Keysym::Shift_L => Other::LeftShift,
        Keysym::Control_L => Other::LeftControl,
        Keysym::Alt_L => Other::LeftAlt,
        Keysym::Super_L => Other::LeftSuper,
        Keysym::Hyper_L => Other::LeftHyper,
        Keysym::Meta_L => Other::LeftMeta,
        Keysym::Shift_R => Other::RightShift,
        Keysym::Control_R => Other::RightControl,
        Keysym::Alt_R => Other::RightAlt,
        Keysym::Super_R => Other::RightSuper,
        Keysym::Hyper_R => Other::RightHyper,
        Keysym::Meta_R => Other::RightMeta,
        Keysym::ISO_Level3_Shift => Other::Level3Shift,
        Keysym::ISO_Level5_Shift => Other::Level5Shift,
        _ => return None,
    };
    Some(Key::Other(other))
}

#[cfg(test)]
mod tests {
    use super::*;
    use omni_term::keys::encode;
    use omni_term::terminal::Modes;

    const NONE: u32 = 0;
    const SHIFT: u32 = 1;
    const CONTROL: u32 = 4;
    const ALT: u32 = 8;
    const NUM_LOCK: u32 = 16;
    const ALT_GR: u32 = 128;

    const KEY_2: u32 = 3;
    const KEY_8: u32 = 9;
    const KEY_E: u32 = 18;
    const KEY_LEFT_BRACKET: u32 = 26;
    const KEY_LEFT_CONTROL: u32 = 29;
    const KEY_A: u32 = 30;
    const KEY_APOSTROPHE: u32 = 40;
    const KEY_C: u32 = 46;
    const KEY_PAD_1: u32 = 79;

    /// The layouts and their variants as in the settings of a compositor.
    fn layout(names: &str, variants: &str) -> Layout {
        let context = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
        let flags = xkb::KEYMAP_COMPILE_NO_FLAGS;
        let keymap =
            xkb::Keymap::new_from_names(&context, "evdev", "pc105", names, variants, None, flags);
        let keymap = keymap.expect("xkeyboard-config has it");
        Layout::new(keymap.get_as_string(xkb::KEYMAP_FORMAT_TEXT_V1)).unwrap()
    }

    fn pressed(layout: &mut Layout, code: u32, held: u32, group: u32) -> KeyEvent {
        layout.set_modifiers(held, 0, 0, group);
        layout.stroke(code, Kind::Press).unwrap().event
    }

    fn sent(event: &KeyEvent) -> String {
        String::from_utf8(encode(event, Modes::default())).unwrap()
    }

    #[test]
    fn shortcuts_work_in_every_language() {
        // alone, without a Latin layout beside it
        let alphabets = [
            ("ru", ""),
            ("ru", "phonetic"),
            ("ua", ""),
            ("by", ""),
            ("bg", ""),
            ("rs", ""),
            ("gr", ""),
            ("il", ""),
            ("ara", ""),
            ("ir", ""),
            ("am", ""),
            ("ge", ""),
            ("in", ""),
            ("th", ""),
            ("kh", ""),
            ("mn", ""),
        ];
        for (name, variant) in alphabets {
            let mut own = layout(name, variant);
            let typed = pressed(&mut own, KEY_A, NONE, 0);
            assert!(!typed.text.is_ascii(), "{name} {typed:?}");
            for group in [0, 1] {
                let mut l = match group {
                    0 => layout(name, variant),
                    _ => layout(&format!("us,{name}"), &format!(",{variant}")),
                };
                let c = pressed(&mut l, KEY_C, CONTROL, group);
                assert_eq!(sent(&c), "\x03", "{name} {variant} {c:?}");
                let copy = pressed(&mut l, KEY_C, CONTROL | SHIFT, group);
                assert!(
                    copy.is(Modifiers::CONTROL_SHIFT, Key::Char('c')),
                    "{copy:?}"
                );
                let escape = pressed(&mut l, KEY_LEFT_BRACKET, CONTROL, group);
                assert_eq!(sent(&escape), "\x1b", "{name} {escape:?}");
                let slash = pressed(&mut l, KEY_SLASH, CONTROL, group);
                assert_eq!(sent(&slash), "\x1f", "{name} {slash:?}");
                let word = pressed(&mut l, KEY_A, ALT | SHIFT, group);
                assert_eq!(sent(&word), "\x1bA", "{name} {word:?}");
            }
        }
    }

    #[test]
    fn a_latin_layout_has_its_own_places() {
        // A is where Q is in English
        let mut french = layout("fr", "");
        assert_eq!(sent(&pressed(&mut french, KEY_Q, CONTROL, 0)), "\x01");
        assert_eq!(sent(&pressed(&mut french, KEY_Q, NONE, 0)), "a");
        // who types in Dvorak looks for C there, in Russian too
        let mut dvorak = layout("us,ru", "dvorak,");
        let c = pressed(&mut dvorak, KEY_C, CONTROL, 1);
        assert_eq!(c.latin.unwrap().plain, 'j');
        assert_eq!(c.base, Some('c'));
        // [ is AltGr+8
        let mut german = layout("de", "");
        let bracket = pressed(&mut german, KEY_8, ALT_GR, 0);
        assert_eq!(sent(&bracket), "[");
        let escape = pressed(&mut german, KEY_8, ALT_GR | CONTROL, 0);
        assert_eq!(sent(&escape), "\x1b");
        // ě is a letter of theirs
        let mut czech = layout("cz", "");
        let e = pressed(&mut czech, KEY_2, NONE, 0);
        assert_eq!((e.text.as_str(), e.latin, e.base), ("ě", None, Some('2')));
        assert_eq!(sent(&pressed(&mut czech, KEY_2, ALT, 0)), "\x1bě");
    }

    #[test]
    fn a_russian_letter_keeps_its_name() {
        let mut l = layout("us,ru", "");
        let c = pressed(&mut l, KEY_C, SHIFT, 1);
        assert_eq!((c.key, c.shifted), (Key::Char('с'), Some('С')));
        assert_eq!((c.base, c.text.as_str()), (Some('c'), "С"));
        // Shift does not change what the key is
        let two = pressed(&mut l, KEY_2, SHIFT, 1);
        assert_eq!((two.key, two.shifted), (Key::Char('2'), Some('"')));
        assert_eq!(two.latin.unwrap().shifted, '@');
    }

    #[test]
    fn sides_and_the_keypad() {
        let mut l = layout("us", "");
        l.set_modifiers(NONE, 0, 0, 0);
        let control = l.stroke(KEY_LEFT_CONTROL, Kind::Press).unwrap();
        assert!(control.is_modifier);
        assert_eq!(control.event.key, Key::Other(Other::LeftControl));
        // Alt is Meta when Shift is held, and still Alt
        l.set_modifiers(SHIFT, 0, 0, 0);
        let alt = l.stroke(56, Kind::Press).unwrap();
        assert_eq!(alt.event.key, Key::Other(Other::LeftAlt));

        let end = pressed(&mut l, KEY_PAD_1, NONE, 0);
        assert_eq!(
            (end.key, end.text.as_str()),
            (Key::Other(Other::PadEnd), "")
        );
        l.set_modifiers(0, 0, NUM_LOCK, 0);
        let one = l.stroke(KEY_PAD_1, Kind::Press).unwrap().event;
        assert_eq!((one.key, one.text.as_str()), (Key::Other(Other::Pad1), "1"));
        assert!(one.modifiers.num_lock);
        assert_eq!(sent(&one), "1");
    }

    #[test]
    fn dead_keys_make_one_character() {
        let mut l = layout("us", "intl");
        if l.compose.is_none() {
            return; // no rules for this locale
        }
        l.set_modifiers(NONE, 0, 0, 0);
        let dead = l.stroke(KEY_APOSTROPHE, Kind::Press).unwrap();
        assert!(dead.is_composing);
        assert_eq!(dead.event.text, "");
        l.stroke(KEY_APOSTROPHE, Kind::Release).unwrap();
        let e = l.stroke(KEY_E, Kind::Press).unwrap();
        assert!(!e.is_composing);
        assert_eq!((e.event.key, e.event.text.as_str()), (Key::Char('e'), "é"));
        let e = l.stroke(KEY_E, Kind::Press).unwrap();
        assert_eq!(e.event.text, "e");
    }
}
