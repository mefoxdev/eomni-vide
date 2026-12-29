//! The view of one terminal: draws it, and turns keys and the mouse into bytes.

use crate::frames::FrameLog;
use crate::keyboard::{Heard, Keyboard};
use crate::paint::{Frame, Metrics, Painter, Picture, View, grounds, hsla};
use crate::tabs::Wish;
use gpui::{
    Bounds, ClipboardItem, Context, DispatchPhase, ElementInputHandler, Entity, EntityInputHandler,
    EventEmitter, FocusHandle, Hitbox, HitboxBehavior, Hsla, KeyDownEvent, KeyUpEvent,
    ModifiersChangedEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    NavigationDirection, Pixels, Point, ScrollDelta, ScrollEvent, UTF16Selection, Window, canvas,
    div, prelude::*,
};
use omni_daemon::client::Session;
use omni_term::input;
use omni_term::keys::{self, Key, KeyEvent, Kind, Modifiers};
use omni_term::mouse::{self, Action, Button};
use omni_term::style::Rgb;
use omni_term::terminal::{Event, Mouse, Size};
use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;
use std::time::{Duration, Instant};

/// What the window has to know of a terminal.
pub enum TerminalEvent {
    /// There is another title.
    Title,
    Bell,
    /// The program has left.
    Ended,
    /// A shortcut that is not for the terminal.
    Wish(Wish),
}

impl EventEmitter<TerminalEvent> for TerminalView {}

/// A place in the text: a line of the grid and a column.
type Place = (u64, usize);

pub struct TerminalView {
    session: Session,
    focus: FocusHandle,
    painter: Rc<RefCell<Painter>>,
    /// The top line of the window, when it is not at the end.
    top: Option<f64>,
    selection: Option<(Place, Place)>,
    marked: Option<String>,
    /// Keys the program has been told of and that are still down.
    pressed: Vec<u32>,
    metrics: Option<(Metrics, Bounds<Pixels>)>,
    /// The size the daemon was asked for. The terminal may have another: there
    /// can be another window that shows it.
    wanted: Option<omni_proto::Size>,
    /// The size at the last frame.
    size: Option<Size>,
    frame: Rc<Frame>,
    /// Since when a program has been drawing in secret (mode 2026).
    held: Option<Instant>,
    /// The last reversal of the screen: which one, and when it was seen.
    reversal: (u64, Instant),
    reversed: bool,
    /// When the program last called for attention.
    rung: Option<Instant>,
    /// The left button is down and text is being selected.
    selecting: bool,
    /// Buttons the program has been told of and that are still down.
    buttons: Vec<Button>,
    /// The cell the program believes the mouse is over.
    pointed: Option<(usize, usize)>,
    /// What the wheel has moved, across and down, and was not enough to send.
    unsent: (f64, f64),
    pub pictures: Vec<Picture>,
    pub frames: Option<FrameLog>,
}

/// A program that has died in the middle of a picture must not hold it.
const HELD_AT_MOST: Duration = Duration::from_millis(150);
/// A program that reverses the screen for less than this means a bell: vi does
/// so at every mistake. A window that flashes hurts the eyes, and a held key
/// would make it a strobe light.
const FLASH: Duration = Duration::from_millis(250);
/// The sign of the bell, a frame around the window, stays for this long and
/// then fades. Many bells in a row make one steady sign.
const SIGN_STAYS: Duration = Duration::from_millis(200);
const SIGN_FADES: Duration = Duration::from_millis(250);

impl TerminalView {
    pub fn new(
        session: Session,
        painter: Rc<RefCell<Painter>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        cx.on_focus(&focus, window, |view, _, cx| {
            cx.global_mut::<Keyboard>().forget();
            view.pressed.clear();
            // whoever works here decides how large it is
            view.wanted = None;
            view.tell_focus(true);
        })
        .detach();
        cx.on_blur(&focus, window, |view, _, _| view.tell_focus(false))
            .detach();
        let (changed, events) = (session.changed.clone(), session.events.clone());
        cx.spawn(async move |view, cx| {
            while changed.recv().await.is_ok() {
                let shown = view.update(cx, |_, cx| cx.notify());
                if shown.is_err() {
                    return;
                }
            }
            _ = view.update(cx, |_, cx| cx.emit(TerminalEvent::Ended));
        })
        .detach();
        cx.spawn(async move |view, cx| {
            while let Ok(event) = events.recv().await {
                let done = view.update(cx, |view, cx| view.event(event, cx));
                if done.is_err() {
                    return;
                }
            }
        })
        .detach();
        TerminalView {
            session,
            focus,
            painter,
            top: None,
            selection: None,
            marked: None,
            pressed: vec![],
            metrics: None,
            wanted: None,
            size: None,
            frame: Rc::default(),
            held: None,
            reversal: (0, Instant::now()),
            reversed: false,
            rung: None,
            selecting: false,
            buttons: vec![],
            pointed: None,
            unsent: (0., 0.),
            pictures: vec![],
            frames: None,
        }
    }

    pub fn focus(&self, window: &mut Window, cx: &mut gpui::App) {
        self.focus.focus(window, cx);
    }

    pub fn title(&self) -> String {
        self.session.terminal.lock().title().to_owned()
    }

    /// The number of the session.
    pub fn session(&self) -> Option<u64> {
        self.session.number()
    }

    /// Ends the program.
    pub fn end(&self) {
        self.session.close();
    }

    fn event(&mut self, event: Event, cx: &mut Context<Self>) {
        match event {
            Event::Copy(text) => cx.write_to_clipboard(ClipboardItem::new_string(text)),
            Event::Bell => {
                self.rung = Some(Instant::now());
                cx.emit(TerminalEvent::Bell);
                cx.notify();
            }
            Event::Title => cx.emit(TerminalEvent::Title),
        }
    }

    /// Scrolls by so many lines, up when below zero. True: there was room.
    pub fn scroll_by(&mut self, lines: f64) -> bool {
        let terminal = self.session.terminal.lock();
        let (first, end) = (
            terminal.grid().first_line() as f64,
            terminal.grid().screen_line() as f64,
        );
        let old = self.top.unwrap_or(end);
        let new = (old + lines).clamp(first, end);
        self.top = (new < end).then_some(new);
        new != old
    }

    /// The colour behind the text. Decides if the screen is shown reversed.
    fn background(&mut self, window: &Window, cx: &Context<Self>) -> Rgb {
        let terminal = self.session.terminal.lock();
        let times = terminal.reversals();
        if times != self.reversal.0 {
            self.reversal = (times, Instant::now());
            self.rung = Some(Instant::now());
        }
        let is_on = terminal.modes().reverse_screen;
        self.reversed = is_on && self.reversal.1.elapsed() >= FLASH;
        if is_on && !self.reversed {
            again(window, cx);
        }
        grounds(&terminal, self.reversed).1
    }

    /// The colour of the sign of the bell, while there is one.
    fn sign(&mut self, window: &Window, cx: &Context<Self>) -> Option<Hsla> {
        let strength = strength(self.rung?.elapsed());
        if strength <= 0. {
            self.rung = None;
            return None;
        }
        again(window, cx);
        let yellow = self.session.terminal.lock().colors().palette[3];
        Some(hsla(yellow).opacity(strength))
    }

    /// Fits the terminal to the window and takes what is to be drawn.
    fn prepare(&mut self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let mut painter = self.painter.borrow_mut();
        let metrics = painter.metrics(window);
        self.metrics = Some((metrics, bounds));
        let fits = metrics.fit(bounds.size, window.scale_factor());
        if fits.is_some() && fits != self.wanted {
            self.wanted = fits;
            fits.inspect(|size| self.session.resize(*size));
        }

        let terminal = self.session.terminal.lock();
        if terminal.modes().synchronized {
            let since = *self.held.get_or_insert_with(Instant::now);
            if since.elapsed() < HELD_AT_MOST {
                return again(window, cx);
            }
        } else {
            self.held = None;
        }
        if self.size.replace(terminal.size()) != Some(terminal.size()) {
            // lines have new numbers
            (self.selection, self.top) = (None, None);
        }
        let grid = terminal.grid();
        let (first, screen) = (grid.first_line() as f64, grid.screen_line() as f64);
        let view = View {
            // what was at the top may have left the history
            top: self.top.map_or(screen, |top| top.max(first)),
            selection: self.selection.map(in_order),
            marked: self.marked.as_deref(),
            focused: self.focus.is_focused(window) && window.is_window_active(),
            reversed: self.reversed,
        };
        self.frame = Rc::new(painter.frame(&terminal, &view, bounds, window));
        if self.frame.unfinished {
            again(window, cx);
        }
    }

    // ---- keys ----

    fn key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        for key in cx.global_mut::<Keyboard>().down(event) {
            if !key.event.text.is_empty() {
                // the character that was being put together is whole
                self.marked = None;
            }
            if !self.shortcut(&key.event, cx) {
                self.send(&key, cx);
            }
        }
        // else GPUI would type it once more
        cx.stop_propagation();
    }

    fn key_up(&mut self, event: &KeyUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        for key in cx.global_mut::<Keyboard>().up(event) {
            self.send(&key, cx);
        }
    }

    fn modifiers_changed(
        &mut self,
        _: &ModifiersChangedEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        for key in cx.global_mut::<Keyboard>().modifiers() {
            self.send(&key, cx);
        }
    }

    /// The shortcuts of Omni itself. True: it was one.
    fn shortcut(&mut self, key: &KeyEvent, cx: &mut Context<Self>) -> bool {
        if key.is(Modifiers::CONTROL_SHIFT, Key::Char('c')) {
            self.copy(cx);
        } else if key.is(Modifiers::CONTROL_SHIFT, Key::Char('v')) {
            self.paste_from(cx.read_from_clipboard(), cx);
        } else if key.is(Modifiers::SHIFT, Key::Insert) {
            self.paste_from(cx.read_from_primary(), cx);
        } else if let Some(wish) = Wish::of(key) {
            cx.emit(TerminalEvent::Wish(wish));
        } else {
            return false;
        }
        true
    }

    fn send(&mut self, key: &Heard, cx: &mut Context<Self>) {
        if key.event.kind == Kind::Release {
            // the program must not hear the end of what it has not seen begin
            let Some(at) = self.pressed.iter().position(|&code| code == key.code) else {
                return;
            };
            self.pressed.swap_remove(at);
        } else if !self.pressed.contains(&key.code) {
            self.pressed.push(key.code);
        }
        let modes = self.session.terminal.lock().modes();
        let bytes = keys::encode(&key.event, modes);
        if bytes.is_empty() {
            return;
        }
        let is_modifier = matches!(key.event.key, Key::Other(key) if key.is_modifier());
        if is_modifier || key.event.kind == Kind::Release {
            self.session.write(&bytes);
        } else {
            self.type_in(bytes, cx);
        }
    }

    /// Typing goes back to the end of the text.
    fn type_in(&mut self, bytes: Vec<u8>, cx: &mut Context<Self>) {
        self.session.write(&bytes);
        (self.top, self.selection) = (None, None);
        cx.notify();
    }

    fn copy(&mut self, cx: &mut Context<Self>) {
        if let Some(text) = self.selected() {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    fn paste_from(&mut self, item: Option<ClipboardItem>, cx: &mut Context<Self>) {
        if let Some(text) = item.and_then(|i| i.text()) {
            let modes = self.session.terminal.lock().modes();
            self.type_in(input::paste(&text, modes), cx);
        }
    }

    // ---- the mouse ----

    fn selected(&self) -> Option<String> {
        let (from, to) = in_order(self.selection?);
        Some(self.session.terminal.lock().text(from, to))
    }

    fn place(&self, at: Point<Pixels>) -> Option<Place> {
        let (metrics, bounds) = self.metrics?;
        let terminal = self.session.terminal.lock();
        let screen = terminal.grid().screen_line() as f64;
        let y = f64::from((at.y - bounds.top()).max(Pixels::ZERO) / metrics.cell.height);
        let x = (at.x - bounds.left()).max(Pixels::ZERO) / metrics.cell.width;
        let line = (self.top.unwrap_or(screen) + y) as u64;
        let last = terminal.size().columns - 1;
        Some((line, (x as usize).min(last)))
    }

    /// The mouse belongs to the program, if it wants it. With Shift it is
    /// always the person's, and so is it over the history, which the program
    /// knows nothing of.
    fn is_programs(&self, held: gpui::Modifiers) -> bool {
        let wanted = self.session.terminal.lock().modes().mouse != Mouse::Off;
        wanted && !held.shift && self.top.is_none()
    }

    fn tell(&mut self, action: Action, at: Point<Pixels>, held: gpui::Modifiers) {
        let Some((metrics, bounds)) = self.metrics else {
            return;
        };
        let (modes, size) = {
            let terminal = self.session.terminal.lock();
            (terminal.modes(), terminal.size())
        };
        // a button that is held is followed outside the window too
        let cell = |at: Pixels, one: Pixels, count: usize| {
            ((at.max(Pixels::ZERO) / one) as usize).min(count - 1)
        };
        let x = cell(at.x - bounds.left(), metrics.cell.width, size.columns);
        let y = cell(at.y - bounds.top(), metrics.cell.height, size.rows);
        let was = self.pointed.replace((x, y));
        if matches!(action, Action::Move(_)) && was == Some((x, y)) {
            return;
        }
        let held = Modifiers {
            shift: held.shift,
            alt: held.alt,
            control: held.control,
            ..Modifiers::NONE
        };
        self.session
            .write(&mouse::encode(action, x, y, held, modes));
    }

    fn tell_focus(&mut self, has: bool) {
        let modes = self.session.terminal.lock().modes();
        self.session.write(&mouse::focus(has, modes));
    }

    fn mouse_down(&mut self, event: &MouseDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.is_programs(event.modifiers) {
            let button = button(event.button);
            self.buttons.push(button);
            self.tell(Action::Press(button), event.position, event.modifiers);
            self.selection = None;
        } else if event.button == MouseButton::Left {
            self.selecting = true;
            self.selection = self.place(event.position).map(|p| (p, p));
        } else if event.button == MouseButton::Middle {
            self.paste_from(cx.read_from_primary(), cx);
        }
        cx.notify();
    }

    /// `inside`: the mouse is over the terminal. What has begun there goes on
    /// outside of it.
    fn mouse_move(&mut self, event: &MouseMoveEvent, inside: bool, cx: &mut Context<Self>) {
        if self.selecting {
            if let (Some((from, _)), Some(to)) = (self.selection, self.place(event.position)) {
                self.selection = Some((from, to));
                cx.notify();
            }
        } else if let Some(&button) = self.buttons.last() {
            let action = Action::Move(Some(button));
            self.tell(action, event.position, event.modifiers);
        } else if inside && self.is_programs(event.modifiers) {
            self.tell(Action::Move(None), event.position, event.modifiers);
        }
    }

    fn mouse_up(&mut self, event: &MouseUpEvent, cx: &mut Context<Self>) {
        let released = button(event.button);
        if let Some(at) = self.buttons.iter().position(|&b| b == released) {
            self.buttons.remove(at);
            self.tell(Action::Release(released), event.position, event.modifiers);
        } else if self.selecting && released == Button::Left {
            self.selecting = false;
            match self.selection {
                // a click selects nothing
                Some((from, to)) if from == to => self.selection = None,
                _ => {
                    if let Some(text) = self.selected() {
                        cx.write_to_primary(ClipboardItem::new_string(text));
                    }
                }
            }
            cx.notify();
        }
    }

    fn wheel(&mut self, event: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some((metrics, _)) = self.metrics else {
            return;
        };
        let (mut across, mut down) = match event.delta {
            ScrollDelta::Lines(delta) => (-f64::from(delta.x), -f64::from(delta.y)),
            ScrollDelta::Pixels(delta) => (
                -f64::from(delta.x / metrics.cell.width),
                -f64::from(delta.y / metrics.cell.height),
            ),
        };
        if event.modifiers.shift {
            // GPUI turns the wheel sideways with Shift, which here means
            // that the program is not to get it
            (across, down) = (0., across + down);
        }
        if self.is_programs(event.modifiers) {
            let steps = |rest: &mut f64, moved: f64, back: Button, on: Button| {
                let count = whole_lines(rest, moved / LINES_OF_A_STEP);
                let button = if count < 0 { back } else { on };
                (button, count.unsigned_abs())
            };
            let (mut x, mut y) = self.unsent;
            let turned = [
                steps(&mut y, down, Button::WheelUp, Button::WheelDown),
                steps(&mut x, across, Button::WheelLeft, Button::WheelRight),
            ];
            self.unsent = (x, y);
            for (button, count) in turned {
                for _ in 0..count {
                    self.tell(Action::Press(button), event.position, event.modifiers);
                }
            }
            return;
        }
        let (modes, alternate) = {
            let terminal = self.session.terminal.lock();
            (terminal.modes(), terminal.is_alternate())
        };
        if alternate {
            // a full screen program has no history: it gets the arrows
            if modes.alternate_scroll && !event.modifiers.shift {
                let count = whole_lines(&mut self.unsent.1, down);
                let key = if count < 0 { Key::Up } else { Key::Down };
                let arrow = keys::encode(&KeyEvent::new(key, Modifiers::NONE), modes);
                self.session.write(&arrow.repeat(count.unsigned_abs()));
            }
        } else if self.scroll_by(down) {
            cx.notify();
        }
    }
}

/// GPUI makes so many lines of one step of the wheel, and moves as much more
/// for a finger. A program counts steps by itself.
const LINES_OF_A_STEP: f64 = 3.;

fn button(button: MouseButton) -> Button {
    match button {
        MouseButton::Left => Button::Left,
        MouseButton::Middle => Button::Middle,
        MouseButton::Right => Button::Right,
        MouseButton::Navigate(NavigationDirection::Back) => Button::Back,
        MouseButton::Navigate(NavigationDirection::Forward) => Button::Forward,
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

/// How well the sign of the bell is seen so long after the bell: from 1 to 0.
fn strength(after: Duration) -> f32 {
    let fading = after.saturating_sub(SIGN_STAYS);
    1. - (fading.as_secs_f32() / SIGN_FADES.as_secs_f32()).min(1.)
}

/// Elements hear only of a mouse that is over them, and what was begun with a
/// button down must be ended wherever the mouse is.
fn listen(view: &Entity<TerminalView>, hitbox: Hitbox, window: &mut Window) {
    let (moved, released) = (view.clone(), view.clone());
    window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
        if phase == DispatchPhase::Bubble {
            // a tab that is dragged over is none of the program's business
            let inside = hitbox.is_hovered(window) && !cx.has_active_drag();
            moved.update(cx, |view, cx| view.mouse_move(event, inside, cx));
        }
    });
    window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
        if phase == DispatchPhase::Bubble {
            released.update(cx, |view, cx| view.mouse_up(event, cx));
        }
    });
}

/// Draws once more with the next frame.
fn again(window: &Window, cx: &Context<TerminalView>) {
    let view = cx.entity_id();
    window.on_next_frame(move |_, cx| cx.notify(view));
}

fn in_order((a, b): (Place, Place)) -> (Place, Place) {
    if a <= b { (a, b) } else { (b, a) }
}

impl Render for TerminalView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let background = self.background(window, cx);
        let sign = self.sign(window, cx);
        let (measured, drawn) = (cx.entity(), cx.entity());
        let started = Instant::now();
        div()
            .relative()
            .size_full()
            .bg(hsla(background))
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key_down))
            .on_key_up(cx.listener(Self::key_up))
            .on_modifiers_changed(cx.listener(Self::modifiers_changed))
            .on_scroll(cx.listener(Self::wheel))
            .on_any_mouse_down(cx.listener(Self::mouse_down))
            .child(
                canvas(
                    move |bounds, window, cx| {
                        measured.update(cx, |view, cx| view.prepare(bounds, window, cx));
                        window.insert_hitbox(bounds, HitboxBehavior::Normal)
                    },
                    move |bounds, hitbox, window, cx| {
                        let view = drawn.read(cx);
                        let (focus, frame) = (view.focus.clone(), view.frame.clone());
                        let (painter, pictures) = (view.painter.clone(), view.pictures.clone());
                        let handler = ElementInputHandler::new(bounds, drawn.clone());
                        window.handle_input(&focus, handler, cx);
                        painter.borrow().paint(&frame, &pictures, bounds, window);
                        listen(&drawn, hitbox, window);
                        drawn.update(cx, |view, _| {
                            if let Some(frames) = &mut view.frames {
                                frames.add(started);
                            }
                        });
                    },
                )
                .size_full(),
            )
            .children(sign.map(|color| div().absolute().inset_0().border_2().border_color(color)))
    }
}

/// The input method sees a line of its own that is always empty: the terminal
/// has no text it could change.
impl EntityInputHandler for TerminalView {
    fn text_for_range(
        &mut self,
        _: Range<usize>,
        _: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        None
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: 0..0,
            reversed: false,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        let marked = self.marked.as_ref()?;
        Some(0..marked.encode_utf16().count())
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.marked = None;
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.marked = None;
        let modes = self.session.terminal.lock().modes();
        self.type_in(keys::text(text, modes), cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        _: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.marked = (!text.is_empty()).then(|| text.to_owned());
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        _: Range<usize>,
        _: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        self.frame.cursor
    }

    fn character_index_for_point(
        &mut self,
        _: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::{strength, whole_lines};
    use std::time::Duration;

    #[test]
    fn bells_in_a_row_make_one_steady_sign() {
        let after = |ms| strength(Duration::from_millis(ms));
        // vi rings every tenth of a second while a key is held
        assert_eq!((after(0), after(110)), (1., 1.));
        assert!((0.1..0.9).contains(&after(325)));
        assert_eq!((after(450), after(100_000)), (0., 0.));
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
