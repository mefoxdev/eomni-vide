//! What can be in a pane. The tabs, their order, the panes and the menu know
//! nothing of it: a new kind is one more variant here.

use omni_daemon::client::{Link, Session};
use omni_proto::{SessionInfo, Size, Theme};
use omni_term::input;
use omni_term::keys::{Key, KeyEvent, Kind, Modifiers, encode};
use omni_term::mouse::{self, Action, Button};
use omni_term::terminal::Event;
use omni_term::viewer::{Done, LINES_OF_A_STEP, Point, Viewer};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// What the agent is called. It is written here and nowhere else: `find` is a
/// program of Unix, and no command of omni has this name.
pub const AGENT: &str = "Find";

pub enum Page {
    /// The place of the agent. It can be left out.
    Agent,
    Sessions,
    Terminal(Box<TerminalPage>),
}

/// A page as the next omni finds it again.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Saved {
    /// It was saved by the name it had once.
    #[serde(alias = "videops")]
    Agent,
    Sessions,
    Terminal {
        session: u64,
    },
}

impl Page {
    pub fn title(&self) -> String {
        match self {
            Page::Agent => AGENT.into(),
            Page::Sessions => "Сессии".into(),
            Page::Terminal(page) => page.title(),
        }
    }

    pub fn is_terminal(&self) -> bool {
        matches!(self, Page::Terminal(_))
    }

    pub fn saved(&self) -> Saved {
        match self {
            Page::Agent => Saved::Agent,
            Page::Sessions => Saved::Sessions,
            Page::Terminal(page) => Saved::Terminal {
                session: page.number,
            },
        }
    }
}

/// A terminal of the daemon.
pub struct TerminalPage {
    pub number: u64,
    program: String,
    session: Session,
    viewer: Viewer,
    /// Keys the program has been told of and that are still down.
    pressed: Vec<Key>,
    /// It has called while its tab was not shown.
    pub calls: bool,
    /// The size the daemon was asked for.
    wanted: Option<Size>,
    /// The last reversal of the screen: which one, and when it was seen.
    reversal: (u64, Instant),
    /// Since when a program has been drawing in secret (mode 2026).
    held: Option<Instant>,
}

/// What is to be done for the terminal.
#[derive(Debug, PartialEq, Eq)]
pub enum News {
    Bell,
    Title,
    Copy { text: String, primary: bool },
}

/// A program that reverses the screen for less than this means a bell.
const FLASH: Duration = Duration::from_millis(250);
/// A program that has died in the middle of a picture must not hold it.
const HELD_AT_MOST: Duration = Duration::from_millis(150);

impl TerminalPage {
    pub fn open(link: &Arc<Link>, info: &SessionInfo, theme: Theme) -> TerminalPage {
        TerminalPage {
            number: info.session,
            program: info.program.clone(),
            session: Session::attach(link, info.session, theme, true),
            viewer: Viewer::default(),
            pressed: vec![],
            calls: false,
            wanted: None,
            reversal: (0, Instant::now()),
            held: None,
        }
    }

    pub fn session(&self) -> &Session {
        &self.session
    }

    pub fn title(&self) -> String {
        let terminal = self.session.terminal.lock();
        match terminal.title().trim() {
            "" => self.program.clone(),
            title => title.into(),
        }
    }

    pub fn resize(&mut self, size: Size) {
        if self.wanted.replace(size) != Some(size) {
            self.session.resize(size);
        }
    }

    pub fn news(&mut self) -> Vec<News> {
        let mut news = vec![];
        while let Ok(event) = self.session.events.try_recv() {
            news.push(match event {
                Event::Bell => News::Bell,
                Event::Title => News::Title,
                Event::Copy { text, primary } => News::Copy { text, primary },
            });
        }
        let times = self.session.terminal.lock().reversals();
        if times != self.reversal.0 {
            // the first look at an old terminal is no news
            if self.reversal.0 != 0 || times == 1 {
                news.push(News::Bell);
            }
            self.reversal = (times, Instant::now());
        }
        news
    }

    /// When it is to be drawn once more though nothing comes from the program.
    /// None: it can be drawn now and needs nothing else.
    pub fn is_held(&mut self) -> Option<Instant> {
        if !self.session.terminal.lock().modes().synchronized {
            self.held = None;
            return None;
        }
        let end = *self.held.get_or_insert_with(Instant::now) + HELD_AT_MOST;
        (Instant::now() < end).then_some(end)
    }

    /// When the screen will look reversed, if the program leaves it so.
    pub fn turns(&self) -> Option<Instant> {
        let is_on = self.session.terminal.lock().modes().reverse_screen;
        let then = self.reversal.1 + FLASH;
        (is_on && Instant::now() < then).then_some(then)
    }

    /// Shows the terminal to who draws it: with its history and selection, and
    /// whether it is reversed.
    pub fn show<T>(
        &mut self,
        draw: impl FnOnce(&omni_term::terminal::Terminal, &Viewer, bool) -> T,
    ) -> T {
        let terminal = self.session.terminal.lock();
        self.viewer.look(&terminal);
        let is_on = terminal.modes().reverse_screen;
        let reversed = is_on && self.reversal.1.elapsed() >= FLASH;
        draw(&terminal, &self.viewer, reversed)
    }

    pub fn key(&mut self, key: &KeyEvent) {
        if key.kind == Kind::Release {
            // the program must not hear the end of what it has not seen begin
            let Some(at) = self.pressed.iter().position(|k| *k == key.key) else {
                return;
            };
            self.pressed.swap_remove(at);
        } else if !self.pressed.contains(&key.key) {
            self.pressed.push(key.key);
        }
        let modes = self.session.terminal.lock().modes();
        let bytes = encode(key, modes);
        if bytes.is_empty() {
            return;
        }
        self.session.write(&bytes);
        let is_modifier = matches!(key.key, Key::Other(key) if key.is_modifier());
        if !is_modifier && key.kind != Kind::Release {
            self.viewer.typed();
        }
    }

    pub fn paste(&mut self, text: &str) {
        let modes = self.session.terminal.lock().modes();
        self.session.write(&input::paste(text, modes));
        self.viewer.typed();
    }

    /// A person works in this tab: that decides how large the terminal is,
    /// whoever else shows it.
    pub fn claim(&mut self) {
        self.calls = false;
        self.wanted = None;
    }

    /// The pane has the keys now, or not any more.
    pub fn focus(&mut self, has: bool) {
        self.pressed.clear();
        let modes = self.session.terminal.lock().modes();
        self.session.write(&mouse::focus(has, modes));
    }

    /// Whether what the mouse does belongs here, wherever it is.
    pub fn holds_mouse(&self) -> bool {
        self.viewer.is_holding()
    }

    /// Whether the program wants to hear of the mouse without a button too.
    pub fn follows_mouse(&self) -> bool {
        let modes = self.session.terminal.lock().modes();
        modes.mouse == omni_term::terminal::Mouse::Motion
    }

    /// Gives the text that has been selected with it.
    pub fn mouse(&mut self, action: Action, at: Point, held: Modifiers) -> Option<String> {
        let terminal = self.session.terminal.lock();
        let viewer = &mut self.viewer;
        let step = |across: f64, down: f64| (across * LINES_OF_A_STEP, down * LINES_OF_A_STEP);
        let done = match action {
            Action::Press(Button::WheelUp) => viewer.wheel(&terminal, step(0., -1.), at, held),
            Action::Press(Button::WheelDown) => viewer.wheel(&terminal, step(0., 1.), at, held),
            Action::Press(Button::WheelLeft) => viewer.wheel(&terminal, step(-1., 0.), at, held),
            Action::Press(Button::WheelRight) => viewer.wheel(&terminal, step(1., 0.), at, held),
            Action::Press(button) => viewer.press(&terminal, button, at, held),
            Action::Move(_) => viewer.moved(&terminal, at, true, held),
            Action::Release(button) => viewer.release(&terminal, button, at, held),
        };
        drop(terminal);
        match done {
            Done::Send(bytes) => self.session.write(&bytes),
            Done::Selected(text) => return Some(text),
            Done::Redraw | Done::Nothing => {}
        }
        None
    }

    pub fn selected(&self) -> Option<String> {
        self.viewer.selected(&self.session.terminal.lock())
    }
}
