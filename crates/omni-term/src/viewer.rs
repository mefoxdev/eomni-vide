//! What a person does with a terminal that is shown: looks into the history,
//! selects text, uses the mouse. Whoever shows it, a window or a program in
//! another terminal, only tells where the mouse is, in cells.

use crate::keys::{self, Key, KeyEvent, Modifiers};
use crate::mouse::{self, Action, Button};
use crate::terminal::{Mouse, Size, Terminal};

/// A place in the text: a line of the grid and a column.
pub type Place = (u64, usize);

/// Where the mouse is, in cells from the top left corner of the terminal. It
/// can be outside: what was begun with a button down goes on there.
#[derive(Clone, Copy, Debug)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

/// What came of it.
#[derive(Debug, PartialEq, Eq)]
pub enum Done {
    Nothing,
    /// It looks different now.
    Redraw,
    /// The program is to get these bytes.
    Send(Vec<u8>),
    /// This text has been selected.
    Selected(String),
}

/// One step of the wheel, in lines. A program counts steps by itself.
pub const LINES_OF_A_STEP: f64 = 3.;

#[derive(Debug, Default)]
pub struct Viewer {
    /// The top line that is shown, when it is not at the end.
    top: Option<f64>,
    selection: Option<(Place, Place)>,
    /// The left button is down and text is being selected.
    selecting: bool,
    /// Buttons the program has been told of and that are still down.
    buttons: Vec<Button>,
    /// The cell the program believes the mouse is over.
    pointed: Option<(usize, usize)>,
    /// What the wheel has moved, across and down, and was not enough to send.
    unsent: (f64, f64),
    /// The size at the last look.
    size: Option<Size>,
}

impl Viewer {
    /// To be called before the terminal is drawn.
    pub fn look(&mut self, terminal: &Terminal) {
        if self.size.replace(terminal.size()) != Some(terminal.size()) {
            // lines have new numbers
            (self.selection, self.top) = (None, None);
        }
    }

    /// The line at the top, with a part of it scrolled away.
    pub fn top(&self, terminal: &Terminal) -> f64 {
        let (first, screen) = bounds(terminal);
        // what was at the top may have left the history
        self.top.map_or(screen, |top| top.max(first))
    }

    /// The first and the last place, both within.
    pub fn selection(&self) -> Option<(Place, Place)> {
        let (a, b) = self.selection?;
        Some(if a <= b { (a, b) } else { (b, a) })
    }

    pub fn selected(&self, terminal: &Terminal) -> Option<String> {
        let (from, to) = self.selection()?;
        Some(terminal.text(from, to))
    }

    /// Something was typed: back to the end of the text.
    pub fn typed(&mut self) {
        (self.top, self.selection) = (None, None);
    }

    /// Something was begun with a button that is still down.
    pub fn is_holding(&self) -> bool {
        self.selecting || !self.buttons.is_empty()
    }

    /// Scrolls by so many lines, up when below zero. True: there was room.
    pub fn scroll_by(&mut self, terminal: &Terminal, lines: f64) -> bool {
        let (first, screen) = bounds(terminal);
        let old = self.top.unwrap_or(screen);
        let new = (old + lines).clamp(first, screen);
        self.top = (new < screen).then_some(new);
        new != old
    }

    /// The mouse belongs to the program, if it wants it. With Shift it is
    /// always the person's, and so is it over the history, which the program
    /// knows nothing of.
    fn is_programs(&self, terminal: &Terminal, held: Modifiers) -> bool {
        terminal.modes().mouse != Mouse::Off && !held.shift && self.top.is_none()
    }

    /// `Nothing`: the button means nothing here and is free for something else.
    pub fn press(
        &mut self,
        terminal: &Terminal,
        button: Button,
        at: Point,
        held: Modifiers,
    ) -> Done {
        if self.is_programs(terminal, held) {
            self.buttons.push(button);
            self.selection = None;
            return self.tell(terminal, Action::Press(button), at, held);
        }
        if button != Button::Left {
            return Done::Nothing;
        }
        self.selecting = true;
        let place = self.place(terminal, at);
        self.selection = Some((place, place));
        Done::Redraw
    }

    /// `inside`: the mouse is over the terminal.
    pub fn moved(&mut self, terminal: &Terminal, at: Point, inside: bool, held: Modifiers) -> Done {
        if self.selecting {
            let Some((from, _)) = self.selection else {
                return Done::Nothing;
            };
            self.selection = Some((from, self.place(terminal, at)));
            return Done::Redraw;
        }
        let button = self.buttons.last().copied();
        if button.is_some() || inside && self.is_programs(terminal, held) {
            return self.tell(terminal, Action::Move(button), at, held);
        }
        Done::Nothing
    }

    pub fn release(
        &mut self,
        terminal: &Terminal,
        button: Button,
        at: Point,
        held: Modifiers,
    ) -> Done {
        if let Some(index) = self.buttons.iter().position(|&b| b == button) {
            self.buttons.remove(index);
            return self.tell(terminal, Action::Release(button), at, held);
        }
        if !self.selecting || button != Button::Left {
            return Done::Nothing;
        }
        self.selecting = false;
        match self.selection {
            // a click selects nothing
            Some((from, to)) if from == to => {
                self.selection = None;
                Done::Redraw
            }
            _ => self.selected(terminal).map_or(Done::Redraw, Done::Selected),
        }
    }

    /// The wheel has turned by so many lines, across and down.
    pub fn wheel(
        &mut self,
        terminal: &Terminal,
        (across, down): (f64, f64),
        at: Point,
        held: Modifiers,
    ) -> Done {
        if self.is_programs(terminal, held) {
            let mut sent = vec![];
            let y = whole_lines(&mut self.unsent.1, down / LINES_OF_A_STEP);
            let x = whole_lines(&mut self.unsent.0, across / LINES_OF_A_STEP);
            for (count, back, on) in [
                (y, Button::WheelUp, Button::WheelDown),
                (x, Button::WheelLeft, Button::WheelRight),
            ] {
                let button = if count < 0 { back } else { on };
                for _ in 0..count.unsigned_abs() {
                    if let Done::Send(bytes) = self.tell(terminal, Action::Press(button), at, held)
                    {
                        sent.extend(bytes);
                    }
                }
            }
            return some(sent);
        }
        if !terminal.is_alternate() {
            return match self.scroll_by(terminal, down) {
                true => Done::Redraw,
                false => Done::Nothing,
            };
        }
        // a full screen program has no history: it gets the arrows
        if !terminal.modes().alternate_scroll || held.shift {
            return Done::Nothing;
        }
        let count = whole_lines(&mut self.unsent.1, down);
        let key = if count < 0 { Key::Up } else { Key::Down };
        let arrow = keys::encode(&KeyEvent::new(key, Modifiers::NONE), terminal.modes());
        some(arrow.repeat(count.unsigned_abs()))
    }

    fn tell(&mut self, terminal: &Terminal, action: Action, at: Point, held: Modifiers) -> Done {
        let size = terminal.size();
        let cell = |at: f64, count: usize| (at.max(0.) as usize).min(count - 1);
        let (x, y) = (cell(at.x, size.columns), cell(at.y, size.rows));
        let was = self.pointed.replace((x, y));
        if matches!(action, Action::Move(_)) && was == Some((x, y)) {
            return Done::Nothing;
        }
        some(mouse::encode(action, x, y, held, terminal.modes()))
    }

    fn place(&self, terminal: &Terminal, at: Point) -> Place {
        let line = (self.top(terminal) + at.y.max(0.)) as u64;
        let last = terminal.size().columns - 1;
        (line, (at.x.max(0.) as usize).min(last))
    }
}

/// The first line of the history and the first of the screen.
fn bounds(terminal: &Terminal) -> (f64, f64) {
    let grid = terminal.grid();
    (grid.first_line() as f64, grid.screen_line() as f64)
}

fn some(bytes: Vec<u8>) -> Done {
    if bytes.is_empty() {
        Done::Nothing
    } else {
        Done::Send(bytes)
    }
}

/// How many whole lines to go. A touchpad moves by a pixel or two at a time:
/// what is less than a line waits in `rest` for more, unless it turns back.
fn whole_lines(rest: &mut f64, moved: f64) -> isize {
    if *rest * moved < 0. {
        *rest = 0.;
    }
    let all = (*rest + moved).clamp(-50., 50.);
    *rest = all.fract();
    all.trunc() as isize
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::style::Rgb;
    use crate::terminal::Colors;

    const NONE: Modifiers = Modifiers::NONE;

    /// Ten lines on a screen of four, and what the program has asked for.
    fn terminal(asked: &str) -> Terminal {
        let size = Size {
            columns: 20,
            rows: 4,
            cell_width: 8,
            cell_height: 16,
        };
        let black = Rgb::default();
        let colors = Colors::new([black; 16], black, black, black);
        let mut terminal = Terminal::new(size, 100, colors);
        for i in 0..10 {
            terminal.feed(format!("line {i}\r\n").as_bytes());
        }
        terminal.feed(asked.as_bytes());
        terminal
    }

    fn at(x: f64, y: f64) -> Point {
        Point { x, y }
    }

    fn sent(done: Done) -> String {
        match done {
            Done::Send(bytes) => String::from_utf8(bytes).unwrap(),
            other => format!("{other:?}"),
        }
    }

    #[test]
    fn text_is_selected_also_in_the_history_and_past_the_edge() {
        let (terminal, mut viewer) = (terminal(""), Viewer::default());
        viewer.look(&terminal);
        assert!(viewer.scroll_by(&terminal, -5.));
        assert_eq!(viewer.top(&terminal), 2.);
        // upwards: the first place comes first all the same
        viewer.press(&terminal, Button::Left, at(3.5, 1.2), NONE);
        assert_eq!(
            viewer.moved(&terminal, at(-9., 0.4), true, NONE),
            Done::Redraw
        );
        let done = viewer.release(&terminal, Button::Left, at(-9., 0.4), NONE);
        assert_eq!(done, Done::Selected("line 2\nline".into()));
        // a click takes the selection away
        viewer.press(&terminal, Button::Left, at(3., 1.), NONE);
        viewer.release(&terminal, Button::Left, at(3., 1.), NONE);
        assert_eq!(viewer.selection(), None);
        viewer.typed();
        assert_eq!(viewer.top(&terminal), 7.);
        // the middle button is free for a paste
        let done = viewer.press(&terminal, Button::Middle, at(1., 1.), NONE);
        assert_eq!(done, Done::Nothing);
    }

    #[test]
    fn the_mouse_is_the_programs_except_with_shift_and_over_the_history() {
        let (terminal, mut viewer) = (terminal("\x1b[?1002;1006h"), Viewer::default());
        viewer.look(&terminal);
        let press = |viewer: &mut Viewer, held| {
            sent(viewer.press(&terminal, Button::Left, at(4.9, 2.1), held))
        };
        assert_eq!(press(&mut viewer, NONE), "\x1b[<0;5;3M");
        // the same cell is no news, and outside the nearest one counts
        assert_eq!(
            sent(viewer.moved(&terminal, at(4.1, 2.9), true, NONE)),
            "Nothing"
        );
        let moved = viewer.moved(&terminal, at(99., -3.), false, NONE);
        assert_eq!(sent(moved), "\x1b[<32;20;1M");
        let released = viewer.release(&terminal, Button::Left, at(99., -3.), NONE);
        assert_eq!(sent(released), "\x1b[<0;20;1m");
        // nobody has asked to hear of it without a button
        assert_eq!(
            sent(viewer.moved(&terminal, at(1., 1.), true, NONE)),
            "Nothing"
        );
        let down = viewer.wheel(&terminal, (0., 6.), at(0., 0.), NONE);
        assert_eq!(sent(down), "\x1b[<65;1;1M\x1b[<65;1;1M");

        assert_eq!(press(&mut viewer, Modifiers::SHIFT), "Redraw");
        viewer.release(&terminal, Button::Left, at(4.9, 2.1), Modifiers::SHIFT);
        let up = viewer.wheel(&terminal, (0., -3.), at(0., 0.), Modifiers::SHIFT);
        assert_eq!(up, Done::Redraw);
        assert_eq!(press(&mut viewer, NONE), "Redraw");
    }

    #[test]
    fn a_full_screen_program_without_a_mouse_gets_arrows() {
        let (terminal, mut viewer) = (terminal("\x1b[?1049h"), Viewer::default());
        viewer.look(&terminal);
        let mut wheel = |lines, held| sent(viewer.wheel(&terminal, (0., lines), at(0., 0.), held));
        assert_eq!(wheel(-3., NONE), "\x1b[A\x1b[A\x1b[A");
        assert_eq!(wheel(0.6, NONE), "Nothing");
        assert_eq!(wheel(0.6, NONE), "\x1b[B");
        assert_eq!(wheel(3., Modifiers::SHIFT), "Nothing");
    }

    #[test]
    fn a_slow_finger_moves_as_far_as_a_quick_one() {
        let mut rest = 0.;
        let sent: isize = (0..190).map(|_| whole_lines(&mut rest, 2. / 19.)).sum();
        assert!((19..=20).contains(&sent), "{sent}");
        assert_eq!(whole_lines(&mut 0., 3.), 3);

        // it turns back at once, and not first through what was left
        let mut rest = 0.9;
        assert_eq!(whole_lines(&mut rest, -1.), -1);
        assert_eq!(whole_lines(&mut 0., -1e9), -50);
    }
}
