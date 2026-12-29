//! All that omni does, without a word of how it looks: the tabs, the commands
//! with their names and keys, the questions and the texts. Whoever draws it
//! only shows this and passes on what a person does.

use crate::page::{News, Page, Saved, TerminalPage};
use crate::settings::Settings;
use omni_daemon::client::{self, Link, wait};
use omni_daemon::strip::Strip;
use omni_proto::{Action as Ask, Opener, SessionInfo, Size, Theme};
use omni_term::keys::{Key, KeyEvent, Kind, Modifiers};
use omni_term::mouse::{Action, Button};
use omni_term::viewer::Point;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::sync::Arc;
use std::sync::mpsc::Sender;
use std::thread;
use std::time::{Duration, Instant};

const APP: &str = "omni";
const HISTORY: u32 = 10_000;
/// Titles can change many times in a second: the list is asked for less often.
const LIST_AT_MOST: Duration = Duration::from_millis(100);

/// The key of the menu. It is one that every terminal can tell, whatever the
/// language of the keyboard is.
const MENU: Key = Key::F(12);

pub struct Desk {
    link: Arc<Link>,
    theme: Theme,
    tell: Sender<Signal>,
    settings: Settings,
    pub strip: Strip<Page>,
    pub sessions: Vec<SessionInfo>,
    /// The number of the session Enter would open.
    chosen: Option<u64>,
    /// The line of the menu, while it is open.
    pub menu: Option<usize>,
    pub question: Option<Question>,
    /// Something to be read once. It stays until a key is pressed.
    pub notice: Option<String>,
    size: Size,
    has_focus: bool,
    /// The tab that is moved with the mouse.
    dragged: Option<usize>,
    list_is_old: bool,
    listed: Instant,
    out: Vec<Out>,
}

/// What wakes the desk besides a person.
pub enum Signal {
    Input(omni_tui::input::Event),
    /// A session has something new to show.
    Changed(u64),
    /// Its program has left, or it could not be opened.
    Ended(u64),
    /// The list of sessions is another one.
    Listed,
}

/// What the terminal around has to do.
#[derive(Debug, PartialEq, Eq)]
pub enum Out {
    Bell,
    Copy { text: String, primary: bool },
    Quit,
}

/// What is under the mouse.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    Nothing,
    Tab(usize),
    Cross(usize),
    Open,
    Menu,
    /// A line of the list of sessions.
    Row(usize),
    /// A line of the menu.
    Line(usize),
    Answer(bool),
    Page,
}

pub struct Question {
    pub text: String,
    pub yes: &'static str,
    pub no: &'static str,
    then: Then,
}

enum Then {
    End(u64),
}

/// Everything a person can ask for. The menu is made of this list, so nothing
/// can be had in one terminal and not in another.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    Open,
    Close,
    End,
    Next,
    Previous,
    MoveRight,
    MoveLeft,
    List,
    Copy,
    Videops,
    Quit,
}

impl Command {
    pub const ALL: [Command; 11] = [
        Command::Open,
        Command::Close,
        Command::End,
        Command::Next,
        Command::Previous,
        Command::MoveRight,
        Command::MoveLeft,
        Command::List,
        Command::Copy,
        Command::Videops,
        Command::Quit,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Command::Open => "Новая сессия",
            Command::Close => "Закрыть вкладку, сессия останется",
            Command::End => "Завершить сессию",
            Command::Next => "Следующая вкладка",
            Command::Previous => "Предыдущая вкладка",
            Command::MoveRight => "Передвинуть вкладку вправо",
            Command::MoveLeft => "Передвинуть вкладку влево",
            Command::List => "Список сессий",
            Command::Copy => "Копировать выделенное",
            Command::Videops => "Показать или скрыть Videops",
            Command::Quit => "Выйти, сессии останутся",
        }
    }

    /// Its key in the menu: the same key in every language.
    pub fn letter(self) -> char {
        match self {
            Command::Open => 'n',
            Command::Close => 'w',
            Command::End => 'x',
            Command::Next => 'l',
            Command::Previous => 'h',
            Command::MoveRight => 'k',
            Command::MoveLeft => 'j',
            Command::List => 's',
            Command::Copy => 'c',
            Command::Videops => 'v',
            Command::Quit => 'q',
        }
    }

    /// A key that works without the menu.
    fn direct(self) -> Option<(Modifiers, Key)> {
        match self {
            Command::Next => Some((Modifiers::CONTROL, Key::PageDown)),
            Command::Previous => Some((Modifiers::CONTROL, Key::PageUp)),
            _ => None,
        }
    }

    pub fn direct_name(self) -> &'static str {
        match self {
            Command::Next => "Ctrl+PageDown",
            Command::Previous => "Ctrl+PageUp",
            _ => "",
        }
    }
}

/// What the next omni needs to look like this one. A tab is kept as it is
/// written: one of a kind that is not known is left out, and the rest stays.
#[derive(Default, Serialize, Deserialize)]
struct Layout {
    tabs: Vec<Value>,
    shown: Option<Value>,
}

impl Desk {
    pub fn new(
        link: Arc<Link>,
        theme: Theme,
        size: Size,
        settings: Settings,
        notice: Option<String>,
        tell: Sender<Signal>,
    ) -> Result<Desk, String> {
        let mut pinned = vec![Page::Sessions];
        if settings.videops {
            pinned.insert(0, Page::Videops);
        }
        let mut strip = Strip::new(pinned);
        strip.show(usize::from(settings.videops));
        let mut desk = Desk {
            link,
            theme,
            tell,
            settings,
            strip,
            sessions: vec![],
            chosen: None,
            menu: None,
            question: None,
            notice,
            size,
            has_focus: true,
            dragged: None,
            list_is_old: false,
            listed: Instant::now(),
            out: vec![],
        };
        let (changed, tell) = (desk.link.watch(), desk.tell.clone());
        thread::spawn(move || {
            while changed.recv_blocking().is_ok() && tell.send(Signal::Listed).is_ok() {}
        });
        let layouts = wait(desk.link.take_layouts(APP))?;
        desk.list();
        desk.restore(layouts);
        Ok(desk)
    }

    /// The tabs of the last omni, if nobody shows them now.
    fn restore(&mut self, layouts: Vec<Value>) {
        let mut shown = None;
        for layout in layouts {
            let layout: Layout = serde_json::from_value(layout).unwrap_or_default();
            let before = self.strip.len();
            for tab in layout.tabs {
                let Ok(Saved::Terminal { session }) = serde_json::from_value(tab) else {
                    continue;
                };
                let known = self.sessions.iter().find(|info| info.session == session);
                if known.is_some_and(|info| info.windows == 0 && !info.is_here) {
                    self.attach(session);
                }
            }
            // one that had no tabs of its own has nothing to say
            if self.strip.len() > before || shown.is_none() {
                shown = layout.shown;
            }
        }
        let shown = shown.and_then(|page| serde_json::from_value::<Saved>(page).ok());
        let place = |saved| self.strip.iter().position(|page| page.saved() == saved);
        let start = shown.and_then(place).or_else(|| place(Saved::Sessions));
        self.show(start.unwrap_or(0));
    }

    fn save_layout(&self) {
        let value = |page: &Page| serde_json::to_value(page.saved()).ok();
        let tabs = self.strip.iter().enumerate();
        let own = tabs.filter(|(index, _)| !self.strip.is_pinned(*index));
        let layout = Layout {
            tabs: own.filter_map(|(_, page)| value(page)).collect(),
            shown: self.strip.get(self.strip.active()).and_then(value),
        };
        if let Ok(layout) = serde_json::to_value(layout) {
            self.link.save_layout(APP, layout);
        }
    }

    pub fn take_out(&mut self) -> Vec<Out> {
        std::mem::take(&mut self.out)
    }

    // ---- what comes from the sessions ----

    /// False: nothing of it is seen.
    pub fn changed(&mut self, session: u64) -> bool {
        let Some(index) = self.find(session) else {
            return false;
        };
        let is_shown = index == self.strip.active();
        let Some(Page::Terminal(page)) = self.strip.iter_mut().nth(index) else {
            return false;
        };
        let news = page.news();
        let is_seen = is_shown || !news.is_empty();
        for news in news {
            match news {
                News::Bell if is_shown => self.out.push(Out::Bell),
                News::Bell => page.calls = true,
                News::Title => {}
                News::Copy { text, primary } => self.out.push(Out::Copy { text, primary }),
            }
        }
        is_seen
    }

    pub fn ended(&mut self, session: u64) {
        if self.link.is_over() {
            self.notice = Some("Демон omnid завершился, и сессии пропали вместе с ним.".into());
            self.strip.clear();
            self.sessions.clear();
            return;
        }
        let Some(index) = self.find(session) else {
            return;
        };
        if let Some(Page::Terminal(page)) = self.strip.get(index)
            && page.session().refusal().is_some()
        {
            self.list();
            let is_there = self.sessions.iter().any(|info| info.session == session);
            let why = match is_there {
                true => "внутри неё работает этот самый omni, и показу не было бы конца",
                false => "её уже нет",
            };
            self.notice = Some(format!("Сессию {session} открыть нельзя: {why}."));
        }
        self.remove(index);
    }

    /// The list is asked for when the time has come.
    pub fn listed(&mut self) {
        self.list_is_old = true;
    }

    /// Does what was put off. Gives the time of the next such thing.
    pub fn tick(&mut self) -> Option<Instant> {
        if !self.list_is_old {
            return None;
        }
        let then = self.listed + LIST_AT_MOST;
        if Instant::now() < then {
            return Some(then);
        }
        self.list();
        None
    }

    fn list(&mut self) {
        self.list_is_old = false;
        self.listed = Instant::now();
        match wait(self.link.sessions()) {
            Ok(sessions) => self.sessions = sessions,
            Err(_) => self.sessions.clear(),
        }
        if self.chosen_row().is_none() {
            // the one after it takes its place
            let old = self.chosen.unwrap_or(0);
            let mut all = self.sessions.iter().filter(|info| !info.is_here);
            let next = all.clone().find(|info| info.session >= old);
            let next = next.or_else(|| all.next_back()).or(self.sessions.first());
            self.chosen = next.map(|info| info.session);
        }
    }

    // ---- the list of sessions ----

    /// The line of the session Enter would open.
    pub fn chosen_row(&self) -> Option<usize> {
        let chosen = self.chosen?;
        self.sessions.iter().position(|info| info.session == chosen)
    }

    pub fn session_title(info: &SessionInfo) -> &str {
        match info.title.trim() {
            "" => &info.program,
            title => title,
        }
    }

    /// What is to be known of a session besides its name.
    pub fn session_note(&self, info: &SessionInfo) -> String {
        let mut notes = vec![];
        if info.is_here {
            notes.push("здесь работает omni");
        } else if self.find(info.session).is_some() {
            notes.push("открыта в этом omni");
        } else if info.windows > 0 {
            notes.push("открыта в другом окне");
        }
        if info.by == Opener::Agent {
            notes.push("открыл Videops");
        }
        notes.join(", ")
    }

    fn choose(&mut self, step: isize) {
        let Some(last) = self.sessions.len().checked_sub(1) else {
            return;
        };
        let now = self.chosen_row().unwrap_or(0);
        let next = now.saturating_add_signed(step).min(last);
        self.chosen = Some(self.sessions[next].session);
    }

    /// Opens the chosen session, or shows the tab where it is open already.
    fn open_chosen(&mut self) {
        let Some(row) = self.chosen_row() else { return };
        let info = &self.sessions[row];
        if info.is_here {
            self.notice =
                Some("В этой сессии работает сам omni: показать её внутри нельзя.".into());
            return;
        }
        let session = info.session;
        match self.find(session) {
            Some(index) => self.show(index),
            None => {
                self.attach(session);
                self.show(self.strip.len() - 1);
            }
        }
    }

    fn attach(&mut self, session: u64) {
        let Some(info) = self.sessions.iter().find(|info| info.session == session) else {
            return;
        };
        let page = TerminalPage::open(&self.link, info, self.theme.clone());
        let (changed, tell) = (page.session().changed.clone(), self.tell.clone());
        thread::spawn(move || {
            while changed.recv_blocking().is_ok() {
                if tell.send(Signal::Changed(session)).is_err() {
                    return;
                }
            }
            _ = tell.send(Signal::Ended(session));
        });
        self.strip.add(Page::Terminal(Box::new(page)));
    }

    // ---- tabs ----

    fn find(&self, session: u64) -> Option<usize> {
        let is_it = |page: &Page| matches!(page, Page::Terminal(page) if page.number == session);
        self.strip.iter().position(is_it)
    }

    /// Whether the agent has opened this session. The daemon says so.
    pub fn is_agents(&self, session: u64) -> bool {
        let mut all = self.sessions.iter();
        all.any(|info| info.session == session && info.by == Opener::Agent)
    }

    pub fn active(&self) -> Option<&Page> {
        self.strip.get(self.strip.active())
    }

    pub fn active_terminal(&mut self) -> Option<&mut TerminalPage> {
        let active = self.strip.active();
        match self.strip.iter_mut().nth(active)? {
            Page::Terminal(page) => Some(page),
            _ => None,
        }
    }

    fn focus(&mut self, has: bool) {
        if let Some(page) = self.active_terminal() {
            page.focus(has);
        }
    }

    fn show(&mut self, index: usize) {
        if self.has_focus {
            self.focus(false);
        }
        self.strip.show(index);
        if self.has_focus {
            self.focus(true);
        }
        self.save_layout();
    }

    fn remove(&mut self, index: usize) {
        self.strip.remove(index);
        self.show(self.strip.active());
    }

    /// The place for a page has this size.
    pub fn resize(&mut self, size: Size) {
        self.size = size;
        if let Some(page) = self.active_terminal() {
            page.resize(size);
        }
    }

    // ---- commands ----

    /// Whether the command has a meaning now. The menu shows only such.
    pub fn can(&self, command: Command) -> bool {
        let terminal = matches!(self.active(), Some(Page::Terminal(_)));
        match command {
            Command::Close | Command::MoveLeft | Command::MoveRight => terminal,
            Command::Copy => match self.active() {
                Some(Page::Terminal(page)) => page.selected().is_some(),
                _ => false,
            },
            Command::End => terminal || self.chosen_row().is_some(),
            _ => true,
        }
    }

    pub fn commands(&self) -> Vec<Command> {
        let all = Command::ALL.into_iter();
        all.filter(|command| self.can(*command)).collect()
    }

    pub fn run(&mut self, command: Command) {
        if !self.can(command) {
            return;
        }
        let active = self.strip.active();
        match command {
            Command::Open => self.open(),
            Command::Close => self.remove(active),
            Command::End => self.ask_to_end(),
            Command::Next => self.show(self.strip.neighbour(1)),
            Command::Previous => self.show(self.strip.neighbour(-1)),
            Command::MoveRight => self.put(active, active + 1),
            Command::MoveLeft => self.put(active, active.saturating_sub(1)),
            Command::List => {
                let place = |page: &Page| matches!(page, Page::Sessions);
                let list = self.strip.iter().position(place);
                self.show(list.unwrap_or(0));
            }
            Command::Copy => {
                if let Some(text) = self.active_terminal().and_then(|page| page.selected()) {
                    let primary = false;
                    self.out.push(Out::Copy { text, primary });
                }
            }
            Command::Videops => self.toggle_videops(),
            Command::Quit => self.out.push(Out::Quit),
        }
    }

    fn put(&mut self, from: usize, to: usize) {
        self.strip.put(from, to);
        self.save_layout();
    }

    fn open(&mut self) {
        let open = client::request(APP, self.size, HISTORY, self.theme.clone(), None);
        match wait(self.link.start(open)) {
            Ok(Some(info)) => {
                let session = info.session;
                self.list();
                self.chosen = Some(session);
                self.attach(session);
                self.show(self.strip.len() - 1);
            }
            Ok(None) => {}
            Err(e) => self.notice = Some(format!("Сессия не открылась: {e}")),
        }
    }

    /// Of the terminal that is shown, or of the chosen line.
    fn ask_to_end(&mut self) {
        let session = match self.active() {
            Some(Page::Terminal(page)) => Some(page.number),
            _ => self.chosen,
        };
        self.list();
        let info = self.sessions.iter().find(|i| Some(i.session) == session);
        let Some(info) = info else { return };
        let what = match &info.running {
            Some(running) => format!("В ней работает {running}."),
            None if info.is_here => "В ней работает omni.".into(),
            None => return self.end(info.session),
        };
        self.question = Some(Question {
            text: format!(
                "Завершить сессию {}? {what} Программа закроется.",
                info.session
            ),
            yes: "Завершить",
            no: "Оставить",
            then: Then::End(info.session),
        });
    }

    fn end(&mut self, session: u64) {
        match self.strip.get(self.find(session).unwrap_or(usize::MAX)) {
            Some(Page::Terminal(page)) => page.end(),
            _ => _ = self.link.ask(&Ask::SessionClose { session }),
        }
    }

    fn toggle_videops(&mut self) {
        self.settings.videops = !self.settings.videops;
        if self.settings.videops {
            self.strip.pin(Page::Videops);
        } else {
            self.strip.unpin();
        }
        self.show(self.strip.active());
        if let Err(e) = self.settings.save() {
            self.notice = Some(format!("Настройка не сохранилась: {e}"));
        }
    }

    pub fn answer(&mut self, yes: bool) {
        match self.question.take().map(|question| question.then) {
            Some(Then::End(session)) if yes => self.end(session),
            _ => {}
        }
    }

    // ---- a person ----

    pub fn key(&mut self, key: &KeyEvent) {
        if key.kind != Kind::Release {
            self.notice = None;
        }
        let is_pressed = key.kind == Kind::Press;
        if self.question.is_some() {
            match key.key {
                Key::Enter if is_pressed => self.answer(true),
                Key::Escape if is_pressed => self.answer(false),
                _ => {}
            }
            return;
        }
        if let Some(line) = self.menu {
            if key.kind != Kind::Release {
                self.menu_key(line, key);
            }
            return;
        }
        if key.is(Modifiers::NONE, MENU) {
            self.menu = Some(0);
            return;
        }
        let direct = Command::ALL.into_iter().find(|command| {
            let its = command.direct();
            its.is_some_and(|(held, on)| key.is(held, on))
        });
        if let Some(command) = direct {
            return self.run(command);
        }
        match self.active() {
            Some(Page::Terminal(_)) => {
                if let Some(page) = self.active_terminal() {
                    page.key(key);
                }
            }
            Some(Page::Sessions) if key.kind != Kind::Release => self.list_key(key),
            _ => {}
        }
    }

    fn menu_key(&mut self, line: usize, key: &KeyEvent) {
        let commands = self.commands();
        let last = commands.len() - 1;
        match key.key {
            Key::Up => self.menu = Some(line.checked_sub(1).unwrap_or(last)),
            Key::Down => self.menu = Some(if line < last { line + 1 } else { 0 }),
            Key::Home => self.menu = Some(0),
            Key::End => self.menu = Some(last),
            Key::Enter => self.pick(line),
            Key::Escape => self.menu = None,
            // twice: it was meant for the program
            key_of_menu if key_of_menu == MENU => {
                self.menu = None;
                if let Some(page) = self.active_terminal() {
                    page.key(&KeyEvent::new(MENU, Modifiers::NONE));
                }
            }
            _ => {
                let is_it = |c| key.is(Modifiers::NONE, Key::Char(c));
                if let Some(command) = commands.into_iter().find(|c| is_it(c.letter())) {
                    self.menu = None;
                    self.run(command);
                } else if let Some((_, index)) = ('1'..='9').zip(0..).find(|(c, _)| is_it(*c)) {
                    self.menu = None;
                    self.show(index);
                }
            }
        }
    }

    /// A line of the menu.
    pub fn pick(&mut self, line: usize) {
        self.menu = None;
        if let Some(command) = self.commands().get(line) {
            self.run(*command);
        }
    }

    fn list_key(&mut self, key: &KeyEvent) {
        match key.key {
            Key::Up => self.choose(-1),
            Key::Down => self.choose(1),
            Key::PageUp => self.choose(-10),
            Key::PageDown => self.choose(10),
            Key::Home => self.choose(isize::MIN),
            Key::End => self.choose(isize::MAX),
            Key::Enter => self.open_chosen(),
            Key::Delete => self.run(Command::End),
            _ => {
                let own = [Command::Open, Command::End, Command::Quit];
                let is_it = |c: &Command| key.is(Modifiers::NONE, Key::Char(c.letter()));
                if let Some(command) = own.into_iter().find(is_it) {
                    self.run(command);
                }
            }
        }
    }

    pub fn paste(&mut self, text: &str) {
        if self.menu.is_none()
            && self.question.is_none()
            && let Some(page) = self.active_terminal()
        {
            page.paste(text);
        }
    }

    pub fn focused(&mut self, has: bool) {
        self.has_focus = has;
        self.focus(has);
    }

    /// `at`: the place on the page, also when something lies over it.
    pub fn mouse(&mut self, action: Action, target: Target, at: Point, held: Modifiers) {
        let is_held = self
            .active_terminal()
            .is_some_and(|page| page.holds_mouse());
        if is_held {
            return self.mouse_on_page(action, at, held);
        }
        if self.menu.is_some() || self.question.is_some() {
            if action == Action::Press(Button::Left) {
                match target {
                    Target::Line(line) => self.pick(line),
                    Target::Answer(yes) => self.answer(yes),
                    _ => self.menu = None,
                }
            }
            return;
        }
        match (action, target) {
            (Action::Release(_), _) if self.dragged.take().is_some() => self.save_layout(),
            (Action::Move(Some(Button::Left)), _) if self.dragged.is_some() => {
                if let (Some(from), Target::Tab(to) | Target::Cross(to)) = (self.dragged, target)
                    && from != to
                {
                    self.strip.put(from, to);
                    self.dragged = Some(self.strip.active());
                }
            }
            (_, Target::Page) => self.mouse_on_page(action, at, held),
            (Action::Press(Button::Left), Target::Tab(index)) => {
                self.show(index);
                self.dragged = (!self.strip.is_pinned(index)).then_some(index);
            }
            (Action::Press(Button::Left), Target::Cross(index))
            | (Action::Press(Button::Middle), Target::Tab(index) | Target::Cross(index)) => {
                if !self.strip.is_pinned(index) {
                    self.remove(index);
                }
            }
            (Action::Press(Button::Left), Target::Open) => self.open(),
            (Action::Press(Button::Left), Target::Menu) => self.menu = Some(0),
            (Action::Press(Button::Left), Target::Row(row)) => {
                self.notice = None;
                let session = self.sessions.get(row).map(|info| info.session);
                // the second click opens what the first one has chosen
                if session.is_some() && session == self.chosen {
                    self.open_chosen();
                }
                self.chosen = session.or(self.chosen);
            }
            (Action::Press(Button::WheelUp), Target::Row(_)) => self.choose(-1),
            (Action::Press(Button::WheelDown), Target::Row(_)) => self.choose(1),
            _ => {}
        }
    }

    fn mouse_on_page(&mut self, action: Action, at: Point, held: Modifiers) {
        let page = self.active_terminal();
        if let Some(text) = page.and_then(|page| page.mouse(action, at, held)) {
            let primary = true;
            self.out.push(Out::Copy { text, primary });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use omni_daemon::server::Daemon;
    use omni_tui::input::{Decoder, Event};
    use std::os::unix::net::UnixStream;
    use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};

    /// The rule: what omni can do does not depend on the terminal. Everything
    /// is in the menu, and an old terminal can tell every key of it.
    #[test]
    fn every_command_can_be_had_in_any_terminal() {
        let old = |bytes: &str| {
            let mut decoder = Decoder::default();
            let mut events = decoder.feed(bytes.as_bytes());
            events.extend(decoder.settle());
            match events.as_slice() {
                [Event::Key(key)] => key.clone(),
                other => panic!("{bytes:?}: {other:?}"),
            }
        };
        assert!(old("\x1b[24~").is(Modifiers::NONE, MENU));
        assert_eq!((old("\x1b[A").key, old("\x1b[B").key), (Key::Up, Key::Down));
        assert_eq!((old("\r").key, old("\x1b").key), (Key::Enter, Key::Escape));
        // the keys of the letters in a Russian layout
        let russian = [
            ('n', "т"),
            ('w', "ц"),
            ('x', "ч"),
            ('l', "д"),
            ('h', "р"),
            ('k', "л"),
            ('j', "о"),
            ('s', "ы"),
            ('c', "с"),
            ('v', "м"),
            ('q', "й"),
        ];
        let mut letters = vec![];
        for command in Command::ALL {
            let letter = command.letter();
            assert!(!letters.contains(&letter), "{letter} is taken twice");
            letters.push(letter);
            let (_, other) = russian.iter().find(|(l, _)| *l == letter).unwrap();
            for typed in [&letter.to_string(), *other] {
                assert!(old(typed).is(Modifiers::NONE, Key::Char(letter)), "{typed}");
            }
            assert!(!command.name().is_empty());
            assert_eq!(
                command.direct().is_some(),
                !command.direct_name().is_empty()
            );
        }
        assert!(old("\x1b[5;5~").is(Modifiers::CONTROL, Key::PageUp));
        assert!(old("\x1b[6;5~").is(Modifiers::CONTROL, Key::PageDown));
    }

    /// A test that waits for a daemon must fail when no answer comes, and not
    /// hang.
    fn within_a_minute(test: fn()) {
        let (tell, done) = channel();
        let thread = std::thread::spawn(move || {
            test();
            _ = tell.send(());
        });
        match done.recv_timeout(Duration::from_secs(60)) {
            Err(RecvTimeoutError::Timeout) => panic!("it took longer than a minute"),
            // it may have failed by itself: so does the test
            _ => thread
                .join()
                .unwrap_or_else(|panic| std::panic::resume_unwind(panic)),
        }
    }

    /// A desk with a daemon of its own.
    struct Room {
        daemon: Arc<Daemon>,
        desk: Desk,
        signals: Receiver<Signal>,
    }

    fn enter(daemon: &Arc<Daemon>) -> Room {
        let (here, there) = UnixStream::pair().unwrap();
        daemon.serve(there);
        let theme = Theme {
            palette: [0; 16],
            foreground: 0,
            background: 0,
            cursor: 0,
        };
        let size = Size {
            columns: 80,
            rows: 24,
            cell_width: 0,
            cell_height: 0,
        };
        let (tell, signals) = channel();
        let (link, settings) = (Link::new(here).unwrap(), Settings::default());
        let desk = Desk::new(link, theme, size, settings, None, tell).unwrap();
        Room {
            daemon: daemon.clone(),
            desk,
            signals,
        }
    }

    impl Room {
        fn press(&mut self, key: Key) {
            self.desk.key(&KeyEvent::new(key, Modifiers::NONE));
        }

        fn wait(&mut self, what: &str, done: impl Fn(&Desk) -> bool) {
            let begun = Instant::now();
            while !done(&self.desk) {
                assert!(
                    begun.elapsed() < Duration::from_secs(20),
                    "waited for {what}"
                );
                self.desk.tick();
                match self.signals.recv_timeout(Duration::from_millis(20)) {
                    Ok(Signal::Changed(session)) => _ = self.desk.changed(session),
                    Ok(Signal::Ended(session)) => self.desk.ended(session),
                    Ok(Signal::Listed) => self.desk.listed(),
                    _ => {}
                }
            }
        }

        fn titles(&self) -> Vec<Saved> {
            self.desk.strip.iter().map(Page::saved).collect()
        }
    }

    const PINNED: [Saved; 2] = [Saved::Videops, Saved::Sessions];

    #[test]
    fn tabs_of_every_kind_are_closed_moved_and_found_again() {
        within_a_minute(|| {
            let mut room = enter(&Daemon::new(|| {}));
            assert_eq!(room.titles(), PINNED);
            room.press(Key::Char('n'));
            room.desk.run(Command::Open);
            let [a, b] = [1, 2].map(|session| Saved::Terminal { session });
            assert_eq!(room.titles()[2..], [a.clone(), b.clone()]);
            // the second one goes before the first, and cannot pass the pinned
            for _ in 0..3 {
                room.press(MENU);
                room.press(Key::Char('j'));
            }
            assert_eq!(room.titles()[2..], [b.clone(), a.clone()]);
            assert_eq!(room.desk.active().unwrap().saved(), b);

            // another omni finds them as they were, once this one has gone
            let daemon = room.daemon.clone();
            assert_eq!(enter(&daemon).titles(), PINNED);
            drop(room);
            let begun = Instant::now();
            let mut room = loop {
                let room = enter(&daemon);
                if room.titles().len() == 4 {
                    break room;
                }
                assert!(begun.elapsed() < Duration::from_secs(20));
                drop(room);
                std::thread::sleep(Duration::from_millis(20));
            };
            assert_eq!(room.titles()[2..], [b.clone(), a.clone()]);
            assert_eq!(room.desk.active().unwrap().saved(), b);

            // a closed tab leaves its session, which can be opened again
            room.desk.run(Command::Close);
            assert_eq!(room.titles()[2..], std::slice::from_ref(&a)[..]);
            room.desk.run(Command::List);
            room.wait("the list", |desk| desk.sessions.len() == 2);
            room.press(Key::End);
            room.press(Key::Enter);
            assert_eq!(room.titles()[2..], [a.clone(), b.clone()]);
            // the one that is open already is only shown
            room.desk.run(Command::List);
            room.press(Key::Home);
            room.press(Key::Enter);
            assert_eq!(room.titles().len(), 4);
            assert_eq!(room.desk.active().unwrap().saved(), a);
        });
    }

    #[test]
    fn a_session_with_something_in_it_ends_only_after_a_yes() {
        within_a_minute(|| {
            let mut room = enter(&Daemon::new(|| {}));
            room.desk.run(Command::Open);
            let page = room.desk.active_terminal().unwrap();
            page.paste("sleep 30\n");
            room.wait("the program", |desk| {
                let info = wait(desk.link.sessions()).unwrap();
                info[0].running.as_deref() == Some("sleep")
            });
            room.desk.run(Command::End);
            assert!(room.desk.question.as_ref().unwrap().text.contains("sleep"));
            // keys are for the question now, and not for the program
            room.press(Key::Char('n'));
            room.press(Key::Escape);
            assert!(room.desk.question.is_none());
            assert_eq!(room.titles().len(), 3);
            room.desk.run(Command::End);
            room.press(Key::Enter);
            room.wait("the end", |desk| desk.sessions.is_empty());
            room.wait("the tab to go", |desk| desk.strip.len() == 2);
            room.press(Key::Char('q'));
            assert_eq!(room.desk.take_out(), [Out::Quit]);
        });
    }

    #[test]
    fn a_tab_of_an_unknown_kind_does_not_spoil_a_layout() {
        let layout = r#"{"tabs": [{"kind": "editor", "path": "/etc/hosts"},
            {"kind": "terminal", "session": 4}], "shown": {"kind": "sessions"}}"#;
        let layout: Layout = serde_json::from_str(layout).unwrap();
        let known: Vec<Saved> = layout
            .tabs
            .into_iter()
            .filter_map(|tab| serde_json::from_value(tab).ok())
            .collect();
        assert_eq!(known, [Saved::Terminal { session: 4 }]);
    }
}
