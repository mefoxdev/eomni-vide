//! The mouse and the focus, as bytes for a program that has asked for them.
//!
//! <https://invisible-island.net/xterm/ctlseqs/ctlseqs.html#h2-Mouse-Tracking>

use crate::keys::Modifiers;
use crate::terminal::{Modes, Mouse};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    Left = 0,
    Middle = 1,
    Right = 2,
    /// One step of the wheel is one press.
    WheelUp = 64,
    WheelDown = 65,
    WheelLeft = 66,
    WheelRight = 67,
    Back = 128,
    Forward = 129,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Press(Button),
    Release(Button),
    /// With the button that is held down.
    Move(Option<Button>),
}

/// The bytes for what the mouse did over the cell at `x`, `y`, counted from 0;
/// none: the program is not to know of it.
pub fn encode(action: Action, x: usize, y: usize, held: Modifiers, modes: Modes) -> Vec<u8> {
    let wanted = match (modes.mouse, action) {
        (Mouse::Off, _) => false,
        (_, Action::Press(_) | Action::Release(_)) => true,
        (mode, Action::Move(button)) => {
            mode == Mouse::Motion || mode == Mouse::Drag && button.is_some()
        }
    };
    if !wanted {
        return vec![];
    }
    const NO_BUTTON: u8 = 3;
    let (button, moved) = match action {
        // the old encoding cannot tell which button was let go
        Action::Release(_) if !modes.sgr_mouse => (NO_BUTTON, 0),
        Action::Press(button) | Action::Release(button) => (button as u8, 0),
        Action::Move(button) => (button.map_or(NO_BUTTON, |b| b as u8), 32),
    };
    let held = u8::from(held.shift) << 2 | u8::from(held.alt) << 3 | u8::from(held.control) << 4;
    let code = button + moved + held;
    if modes.sgr_mouse {
        let last = match action {
            Action::Release(_) => 'm',
            _ => 'M',
        };
        return format!("\x1b[<{code};{};{}{last}", x + 1, y + 1).into_bytes();
    }
    // one byte each: there is no way to name a place further than 223
    let byte = |n: usize| u8::try_from(n + 33).ok();
    let (Some(code), Some(x), Some(y)) = (code.checked_add(32), byte(x), byte(y)) else {
        return vec![];
    };
    vec![0x1b, b'[', b'M', code, x, y]
}

/// The window has got the focus or has lost it.
pub fn focus(has: bool, modes: Modes) -> Vec<u8> {
    match (modes.focus_events, has) {
        (false, _) => vec![],
        (true, true) => b"\x1b[I".into(),
        (true, false) => b"\x1b[O".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn modes(mouse: Mouse, sgr_mouse: bool) -> Modes {
        let mut modes = Modes::default();
        (modes.mouse, modes.sgr_mouse) = (mouse, sgr_mouse);
        modes
    }

    fn sent(action: Action, held: Modifiers, modes: Modes) -> String {
        String::from_utf8(encode(action, 9, 4, held, modes)).unwrap()
    }

    #[test]
    fn a_program_hears_only_what_it_has_asked_for() {
        let press = Action::Press(Button::Left);
        let (drag, hover) = (Action::Move(Some(Button::Left)), Action::Move(None));
        let heard = |mode| {
            [press, drag, hover].map(|a| !sent(a, Modifiers::NONE, modes(mode, true)).is_empty())
        };
        assert_eq!(heard(Mouse::Off), [false, false, false]);
        assert_eq!(heard(Mouse::Buttons), [true, false, false]);
        assert_eq!(heard(Mouse::Drag), [true, true, false]);
        assert_eq!(heard(Mouse::Motion), [true, true, true]);
    }

    #[test]
    fn the_new_encoding() {
        let modes = modes(Mouse::Motion, true);
        let plain = |action| sent(action, Modifiers::NONE, modes);
        assert_eq!(plain(Action::Press(Button::Left)), "\x1b[<0;10;5M");
        assert_eq!(plain(Action::Release(Button::Right)), "\x1b[<2;10;5m");
        assert_eq!(plain(Action::Move(Some(Button::Middle))), "\x1b[<33;10;5M");
        assert_eq!(plain(Action::Move(None)), "\x1b[<35;10;5M");
        assert_eq!(plain(Action::Press(Button::WheelDown)), "\x1b[<65;10;5M");
        assert_eq!(plain(Action::Press(Button::Forward)), "\x1b[<129;10;5M");
        let held = Modifiers {
            alt: true,
            ..Modifiers::CONTROL
        };
        let press = Action::Press(Button::Left);
        assert_eq!(sent(press, held, modes), "\x1b[<24;10;5M");
    }

    #[test]
    fn the_old_encoding_ends_at_column_223() {
        let modes = modes(Mouse::Buttons, false);
        let at = |action, x| encode(action, x, 0, Modifiers::NONE, modes);
        let press = Action::Press(Button::Left);
        assert_eq!(at(press, 0), b"\x1b[M !!");
        assert_eq!(at(Action::Release(Button::Left), 0), b"\x1b[M#!!");
        assert_eq!(at(press, 222), b"\x1b[M \xff!");
        assert_eq!(at(press, 223), b"");
    }

    #[test]
    fn focus_is_told_on_request() {
        let mut modes = Modes::default();
        assert_eq!(focus(true, modes), b"");
        modes.focus_events = true;
        assert_eq!(
            (focus(true, modes), focus(false, modes)),
            (b"\x1b[I".into(), b"\x1b[O".into())
        );
    }
}
