//! All that omni does, without a word of how it looks: the tabs with their
//! panes, the commands with their names and keys, the questions and the texts. Whoever draws it
//! only shows this and passes on what a person does.

use crate::page::{AGENT, News, Page, Saved, TerminalPage};
use crate::panes::{Line, Panes, Side, Way};
use crate::settings::Settings;
use crate::term::{self, Wanted};
use omni_daemon::client::{self, Link, wait};
use omni_daemon::strip::Strip;
use omni_proto::{Action as Ask, Arrangement, Opener, SessionInfo, Size, Theme};
use omni_term::keys::{Key, KeyEvent, Kind, Modifiers};
use omni_term::mouse::{Action, Button};
use omni_term::viewer::Point;
use omni_tui::{Position, Rect};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::Sender;
use std::thread;
use std::time::{Duration, Instant};

const APP: &str = "omni";
const HISTORY: u32 = 10_000;
/// Titles can change many times in a second: the list is asked for less often.
const LIST_AT_MOST: Duration = Duration::from_millis(100);

const ALT: Modifiers = Modifiers {
    alt: true,
    ..Modifiers::NONE
};
const ALT_SHIFT: Modifiers = Modifiers { shift: true, ..ALT };
/// More is not typed by a person.
const LONGEST_LINE: usize = 200;

pub struct Desk {
    link: Arc<Link>,
    around: Around,
    tell: Sender<Signal>,
    pub settings: Settings,
    /// Where the command `term` is, for the shells.
    tools: Option<PathBuf>,
    /// The first tabs are pinned: that of the agent, if there is one, and that
    /// of the list. Each may have terminals too. The tab of the agent stays
    /// while it has some, also when the agent is not shown.
    pub strip: Strip<Panes<Page>>,
    pub sessions: Vec<SessionInfo>,
    /// The number of the session Enter would open.
    chosen: Option<u64>,
    /// What lies over the tab and has the keys.
    pub over: Option<Over>,
    /// Something to be read once. It stays until a key is pressed.
    pub notice: Option<String>,
    has_focus: bool,
    dragged: Option<Dragged>,
    list_is_old: bool,
    listed: Instant,
    out: Vec<Out>,
}

/// The place for the desk.
pub struct Around {
    pub theme: Theme,
    /// What a tab has of the screen, in cells.
    pub area: Rect,
    /// The width and the height of a cell in pixels, if known.
    pub cell: (u16, u16),
}

impl Around {
    fn size(&self, area: Rect) -> Size {
        Size {
            columns: area.width.max(2),
            rows: area.height.max(1),
            cell_width: self.cell.0,
            cell_height: self.cell.1,
        }
    }
}

pub enum Over {
    /// The line of the menu.
    Menu(usize),
    Question(Question),
    /// A command as it is typed.
    Line(String),
    /// Arrows change the size of the pane.
    Sizes,
}

/// What is moved with the mouse.
#[derive(Clone, Copy)]
enum Dragged {
    Tab(usize),
    /// A line between panes.
    Border(usize),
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
    /// Somebody in this session wants more terminals beside it.
    Wish(u64, Arrangement),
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
    Pane(usize),
    /// A line between panes.
    Border(usize),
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
    Term(Arrangement),
    Type,
    NextPane,
    Sizes,
    ClosePane,
    Close,
    End,
    Next,
    Previous,
    MoveRight,
    MoveLeft,
    List,
    Copy,
    Agent,
    Quit,
}

impl Command {
    pub const ALL: [Command; 18] = [
        Command::Term(Arrangement::One),
        Command::Term(Arrangement::VDouble),
        Command::Term(Arrangement::HDouble),
        Command::NextPane,
        Command::Sizes,
        Command::ClosePane,
        Command::Open,
        Command::Next,
        Command::Previous,
        Command::MoveRight,
        Command::MoveLeft,
        Command::Close,
        Command::End,
        Command::List,
        Command::Copy,
        Command::Agent,
        Command::Type,
        Command::Quit,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Command::Open => "Новая сессия в своей вкладке",
            Command::Term(Arrangement::One) => "Терминал рядом",
            Command::Term(Arrangement::VDouble) => "Два терминала друг над другом",
            Command::Term(Arrangement::HDouble) => "Два терминала бок о бок",
            Command::Type => "Набрать команду",
            Command::NextPane => "Следующая панель",
            Command::Sizes => "Изменить размер панели",
            Command::ClosePane => "Закрыть панель, сессия останется",
            Command::Close => "Закрыть вкладку, сессии останутся",
            Command::End => "Завершить сессию",
            Command::Next => "Следующая вкладка",
            Command::Previous => "Предыдущая вкладка",
            Command::MoveRight => "Передвинуть вкладку вправо",
            Command::MoveLeft => "Передвинуть вкладку влево",
            Command::List => "Список сессий",
            Command::Copy => "Копировать выделенное",
            Command::Agent => "Показать или скрыть агента",
            Command::Quit => "Выйти, сессии останутся",
        }
    }

    /// Its key in the menu: the same key in every language.
    pub fn letter(self) -> char {
        match self {
            Command::Open => 'n',
            Command::Term(Arrangement::One) => 't',
            Command::Term(Arrangement::VDouble) => 'v',
            Command::Term(Arrangement::HDouble) => 'h',
            Command::Type => 'i',
            Command::NextPane => 'o',
            Command::Sizes => 'r',
            Command::ClosePane => 'e',
            Command::Close => 'w',
            Command::End => 'x',
            Command::Next => 'l',
            Command::Previous => 'p',
            Command::MoveRight => 'k',
            Command::MoveLeft => 'j',
            Command::List => 's',
            Command::Copy => 'c',
            Command::Agent => 'a',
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

    /// How the same can be had without the menu.
    pub fn hint(self) -> &'static str {
        match self {
            Command::Next => "Ctrl+PageDown",
            Command::Previous => "Ctrl+PageUp",
            Command::NextPane => "Alt+стрелки",
            Command::Sizes => "Alt+Shift+стрелки",
            Command::Term(Arrangement::One) => "term",
            Command::Term(Arrangement::VDouble) => "term --vdouble",
            Command::Term(Arrangement::HDouble) => "term --hdouble",
            _ => "",
        }
    }
}

fn side_of(key: Key) -> Option<Side> {
    Some(match key {
        Key::Left => Side::Left,
        Key::Right => Side::Right,
        Key::Up => Side::Up,
        Key::Down => Side::Down,
        _ => return None,
    })
}

/// What the next omni needs to look like this one. A page is kept as it is
/// written: one of a kind that is not known is left out, and the rest stays.
#[derive(Default, Serialize, Deserialize)]
struct Layout {
    /// Each is a [`Panes`] of [`Saved`], or a page by itself in a layout from
    /// before there were panes.
    tabs: Vec<Value>,
    /// The tab of the agent, and that of the list.
    #[serde(default)]
    home: Option<Value>,
    #[serde(default)]
    list: Option<Value>,
    /// The page that had the keys.
    shown: Option<Value>,
}

fn panes_of(tab: Value) -> Panes<Saved> {
    let tab = serde_json::from_value(tab.clone()).unwrap_or_else(|_| Panes::one(tab));
    tab.keep(|page: Value| serde_json::from_value(page).ok())
}

impl Desk {
    pub fn new(
        link: Arc<Link>,
        around: Around,
        settings: Settings,
        tools: Option<PathBuf>,
        tell: Sender<Signal>,
    ) -> Result<Desk, String> {
        let mut pinned = vec![Panes::aside(Page::Sessions)];
        if settings.agent {
            pinned.insert(0, Panes::aside(Page::Agent));
        }
        let mut desk = Desk {
            link,
            around,
            tell,
            settings,
            tools,
            strip: Strip::new(pinned),
            sessions: vec![],
            chosen: None,
            over: None,
            notice: None,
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
        match wait(desk.link.serve_panes()) {
            Ok(wishes) => {
                let tell = desk.tell.clone();
                thread::spawn(move || {
                    while let Ok((session, arrangement)) = wishes.recv_blocking()
                        && tell.send(Signal::Wish(session, arrangement)).is_ok()
                    {
                    }
                });
            }
            Err(e) if term::is_old(&e) => desk.say(&format!(
                "Команда term в оболочках пока не сработает: {}. Меню работает.",
                term::OLD_DAEMON
            )),
            Err(e) => return Err(e),
        }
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
            let mut is_empty = true;
            for (tab, aside) in [(layout.home, Page::Agent), (layout.list, Page::Sessions)] {
                let Some(panes) = tab.map(|tab| self.revive(panes_of(tab), Some(&aside))) else {
                    continue;
                };
                is_empty &= !panes.iter().any(Page::is_terminal);
                self.put_in_pinned(aside, panes);
            }
            for tab in layout.tabs {
                let panes = self.revive(panes_of(tab), None);
                if !panes.is_empty() {
                    self.strip.add(panes);
                    is_empty = false;
                }
            }
            // one that had no terminals has nothing to say
            if !is_empty || shown.is_none() {
                shown = layout.shown;
            }
        }
        let shown = shown.and_then(|page| serde_json::from_value::<Saved>(page).ok());
        let place = |saved| {
            let has = |panes: &Panes<Page>| panes.iter().any(|page| page.saved() == saved);
            self.strip.iter().position(has)
        };
        let start = shown.and_then(place).or_else(|| place(Saved::Sessions));
        self.show(start.unwrap_or(0));
    }

    /// The same panes with their terminals. Those that have ended or are shown
    /// elsewhere are left out.
    fn revive(&self, panes: Panes<Saved>, aside: Option<&Page>) -> Panes<Page> {
        panes.keep(|page| match (page, aside) {
            (Saved::Terminal { session }, _) => {
                let known = self.sessions.iter().find(|info| info.session == session);
                let is_free = known.is_some_and(|info| info.windows == 0 && !info.is_here);
                if is_free { self.attach(session) } else { None }
            }
            (Saved::Agent, Some(Page::Agent)) if self.settings.agent => Some(Page::Agent),
            (Saved::Sessions, Some(Page::Sessions)) => Some(Page::Sessions),
            _ => None,
        })
    }

    /// The panes of a pinned tab come back in it. If it has terminals already,
    /// from another omni, they get a tab of their own.
    fn put_in_pinned(&mut self, aside: Page, mut panes: Panes<Page>) {
        if !panes.iter().any(Page::is_terminal) {
            return;
        }
        let is_home = matches!(aside, Page::Agent);
        let place = match (is_home, self.home()) {
            // the agent is not shown, but its terminals are
            (true, None) => {
                self.strip.pin(panes);
                return;
            }
            (true, Some(home)) => home,
            (false, home) => home.map_or(0, |home| home + 1),
        };
        let tab = self.strip.iter_mut().nth(place);
        match tab.filter(|tab| !tab.iter().any(Page::is_terminal)) {
            Some(tab) => {
                if !is_home || self.settings.agent {
                    panes.put_aside(aside);
                }
                *tab = panes;
            }
            None => {
                let own = panes.keep(|page| page.is_terminal().then_some(page));
                self.strip.add(own);
            }
        }
    }

    /// The tab of the agent.
    fn home(&self) -> Option<usize> {
        self.strip.is_pinned(1).then_some(0)
    }

    fn save_layout(&self) {
        let value = |panes: &Panes<Page>| {
            let pages = panes.as_ref().keep(|page| Some(page.saved()));
            serde_json::to_value(pages).ok()
        };
        let home = self.home();
        let list = home.map_or(0, |home| home + 1);
        let layout = Layout {
            tabs: self.strip.iter().skip(list + 1).filter_map(value).collect(),
            home: home.and_then(|home| self.strip.get(home)).and_then(value),
            list: self.strip.get(list).and_then(value),
            shown: self
                .active()
                .and_then(|page| serde_json::to_value(page.saved()).ok()),
        };
        if let Ok(layout) = serde_json::to_value(layout) {
            self.link.save_layout(APP, layout);
        }
    }

    /// Something to be read, after what is there already.
    pub fn say(&mut self, text: &str) {
        match &mut self.notice {
            None => self.notice = Some(text.into()),
            // the same again is no news
            Some(notice) if notice.contains(text) => {}
            Some(notice) => *notice = format!("{notice} {text}"),
        }
    }

    pub fn take_out(&mut self) -> Vec<Out> {
        std::mem::take(&mut self.out)
    }

    // ---- what comes from the sessions ----

    /// False: nothing of it is seen.
    pub fn changed(&mut self, session: u64) -> bool {
        let Some((tab, pane)) = self.find(session) else {
            return false;
        };
        let is_shown = tab == self.strip.active();
        let Some(page) = self.terminal(tab, pane) else {
            return false;
        };
        let news = page.news();
        let is_seen = is_shown || !news.is_empty();
        page.calls |= !is_shown && news.contains(&News::Bell);
        for news in news {
            match news {
                News::Bell if is_shown => self.out.push(Out::Bell),
                News::Bell | News::Title => {}
                News::Copy { text, primary } => self.out.push(Out::Copy { text, primary }),
            }
        }
        is_seen
    }

    pub fn ended(&mut self, session: u64) {
        if self.link.is_over() {
            self.notice = Some("Демон omnid завершился, и сессии пропали вместе с ним.".into());
            self.over = None;
            self.strip.clear();
            let first = |tab: &Panes<Page>| tab.iter().position(Page::is_terminal);
            for tab in self.strip.iter_mut() {
                while let Some(pane) = first(tab) {
                    tab.take(pane);
                }
            }
            if self.strip.get(0).is_some_and(Panes::is_empty) {
                self.strip.unpin();
            }
            self.sessions.clear();
            return;
        }
        let Some((tab, pane)) = self.find(session) else {
            return;
        };
        if let Some(page) = self.terminal(tab, pane)
            && page.session().refusal().is_some()
        {
            self.list();
            let is_there = self.sessions.iter().any(|info| info.session == session);
            let why = match is_there {
                true => "внутри неё работает этот самый omni, и показу не было бы конца",
                false => "её уже нет",
            };
            self.say(&format!("Сессию {session} открыть нельзя: {why}."));
        }
        self.remove_pane(tab, pane);
    }

    /// Somebody has typed `term` in this session.
    pub fn wished(&mut self, session: u64, arrangement: Arrangement) {
        if let Some((tab, pane)) = self.find(session) {
            self.add_panes(tab, pane, arrangement);
        }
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
        let mut notes: Vec<String> = vec![];
        if info.is_here {
            notes.push("здесь работает omni".into());
        } else if self.find(info.session).is_some() {
            notes.push("открыта в этом omni".into());
        } else if info.windows > 0 {
            notes.push("открыта в другом окне".into());
        }
        if info.by == Opener::Agent {
            notes.push(format!("открыл {AGENT}"));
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
            Some((tab, pane)) => {
                self.show(tab);
                self.choose_pane(pane);
            }
            None => {
                if let Some(page) = self.attach(session) {
                    self.add_tab(page);
                }
            }
        }
    }

    fn attach(&self, session: u64) -> Option<Page> {
        let mut known = self.sessions.iter();
        let info = known.find(|info| info.session == session)?;
        let page = TerminalPage::open(&self.link, info, self.around.theme.clone());
        let (changed, tell) = (page.session().changed.clone(), self.tell.clone());
        thread::spawn(move || {
            while changed.recv_blocking().is_ok() {
                if tell.send(Signal::Changed(session)).is_err() {
                    return;
                }
            }
            _ = tell.send(Signal::Ended(session));
        });
        Some(Page::Terminal(Box::new(page)))
    }

    // ---- tabs and panes ----

    /// Its tab and its pane.
    fn find(&self, session: u64) -> Option<(usize, usize)> {
        let is_it = |page: &Page| matches!(page, Page::Terminal(page) if page.number == session);
        let mut tabs = self.strip.iter().enumerate();
        tabs.find_map(|(tab, panes)| Some((tab, panes.iter().position(is_it)?)))
    }

    /// Whether the agent has opened this session. The daemon says so.
    pub fn is_agents(&self, session: u64) -> bool {
        let mut all = self.sessions.iter();
        all.any(|info| info.session == session && info.by == Opener::Agent)
    }

    /// The tab that is shown.
    pub fn tab(&self) -> Option<&Panes<Page>> {
        self.strip.get(self.strip.active())
    }

    /// The page that has the keys.
    pub fn active(&self) -> Option<&Page> {
        let tab = self.tab()?;
        tab.get(tab.active())
    }

    fn terminal(&mut self, tab: usize, pane: usize) -> Option<&mut TerminalPage> {
        match self.strip.iter_mut().nth(tab)?.iter_mut().nth(pane)? {
            Page::Terminal(page) => Some(page),
            _ => None,
        }
    }

    pub fn active_terminal(&mut self) -> Option<&mut TerminalPage> {
        let pane = self.tab()?.active();
        self.terminal(self.strip.active(), pane)
    }

    /// Where each pane of the shown tab is.
    pub fn areas(&self) -> Vec<Rect> {
        let tab = self.tab();
        tab.map_or(vec![], |tab| tab.areas(self.around.area))
    }

    pub fn borders(&self) -> Vec<Line> {
        let tab = self.tab();
        tab.map_or(vec![], |tab| tab.lines(self.around.area))
    }

    /// The terminals of the shown tab, each with the number of its pane.
    pub fn visible(&mut self) -> impl Iterator<Item = (usize, &mut TerminalPage)> {
        let active = self.strip.active();
        let tab = self.strip.iter_mut().nth(active);
        let pages = tab.into_iter().flat_map(Panes::iter_mut).enumerate();
        pages.filter_map(|(pane, page)| match page {
            Page::Terminal(page) => Some((pane, page.as_mut())),
            _ => None,
        })
    }

    /// When a program at the latest has drawn what it is drawing in secret.
    /// None: there is something to be shown now.
    pub fn is_held(&mut self) -> Option<Instant> {
        let all: Option<Vec<_>> = self.visible().map(|(_, page)| page.is_held()).collect();
        all?.into_iter().min()
    }

    /// When something is to be drawn again, though nothing new comes.
    pub fn is_unfinished(&mut self) -> Option<Instant> {
        self.visible()
            .flat_map(|(_, page)| [page.is_held(), page.turns()])
            .flatten()
            .min()
    }

    /// Changes the tabs and the panes. The programs are told if the keys go
    /// from one to another by this, and only then.
    fn switch(&mut self, change: impl FnOnce(&mut Strip<Panes<Page>>)) {
        let before = self.active_terminal().map(|page| page.number);
        change(&mut self.strip);
        let after = self.active_terminal().map(|page| page.number);
        if self.has_focus {
            self.visible().for_each(|(_, page)| page.claim());
            if before != after {
                let old = before.and_then(|session| self.find(session));
                if let Some(page) = old.and_then(|(tab, pane)| self.terminal(tab, pane)) {
                    page.focus(false);
                }
                self.tell_focus(true);
            }
        }
        self.save_layout();
    }

    fn tell_focus(&mut self, has: bool) {
        if let Some(page) = self.active_terminal() {
            page.focus(has);
        }
    }

    /// The active page is about to be closed, and its program lives on.
    fn leave_active(&mut self) {
        if self.has_focus {
            self.tell_focus(false);
        }
    }

    fn show(&mut self, index: usize) {
        self.switch(|strip| strip.show(index));
    }

    fn add_tab(&mut self, page: Page) {
        self.switch(|strip| {
            strip.add(Panes::one(page));
            strip.show(strip.len() - 1);
        });
    }

    fn remove_tab(&mut self, index: usize) {
        if index == self.strip.active() {
            self.leave_active();
        }
        self.switch(|strip| _ = strip.remove(index));
    }

    fn choose_pane(&mut self, pane: usize) {
        if self.tab().is_none_or(|tab| tab.active() == pane) {
            return;
        }
        self.switch(|strip| {
            let active = strip.active();
            if let Some(tab) = strip.iter_mut().nth(active) {
                tab.choose(pane);
            }
        });
    }

    /// The tab goes with its last pane, but the pinned ones stay.
    fn remove_pane(&mut self, tab: usize, pane: usize) {
        if tab == self.strip.active() && self.tab().is_some_and(|tab| tab.active() == pane) {
            self.leave_active();
        }
        self.switch(|strip| {
            let Some(panes) = strip.iter_mut().nth(tab) else {
                return;
            };
            panes.take(pane);
            if !panes.is_empty() {
                return;
            }
            if strip.is_pinned(tab) {
                // that of the agent, which is not shown
                strip.unpin();
            } else {
                strip.remove(tab);
            }
        });
    }

    /// A tab has this place, and a cell so many pixels.
    pub fn resize(&mut self, area: Rect, cell: (u16, u16)) {
        (self.around.area, self.around.cell) = (area, cell);
        let areas = self.areas();
        let sizes: Vec<_> = areas.iter().map(|area| self.around.size(*area)).collect();
        for (pane, page) in self.visible() {
            if !areas[pane].is_empty() {
                page.resize(sizes[pane]);
            }
        }
    }

    // ---- commands ----

    /// Whether the command has a meaning now. The menu shows only such.
    pub fn can(&self, command: Command) -> bool {
        let is_terminal = self.active().is_some_and(Page::is_terminal);
        let is_pinned = self.strip.is_pinned(self.strip.active());
        let has_more = self.tab().is_some_and(|tab| tab.len() > 1);
        match command {
            Command::Close | Command::MoveLeft | Command::MoveRight => !is_pinned,
            // else it is the same as to close the tab
            Command::ClosePane => is_terminal && (has_more || is_pinned),
            Command::NextPane | Command::Sizes => has_more,
            Command::Copy => match self.active() {
                Some(Page::Terminal(page)) => page.selected().is_some(),
                _ => false,
            },
            Command::End => is_terminal || self.chosen_row().is_some(),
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
            Command::Term(arrangement) => {
                let pane = self.tab().map_or(0, Panes::active);
                self.add_panes(active, pane, arrangement);
            }
            Command::Type => self.over = Some(Over::Line(String::new())),
            Command::NextPane => {
                if let Some(tab) = self.tab() {
                    self.choose_pane((tab.active() + 1) % tab.len().max(1));
                }
            }
            Command::Sizes => self.over = Some(Over::Sizes),
            Command::ClosePane => {
                if let Some(tab) = self.tab() {
                    self.remove_pane(active, tab.active());
                }
            }
            Command::Close => self.remove_tab(active),
            Command::End => self.ask_to_end(),
            Command::Next => self.show(self.strip.neighbour(1)),
            Command::Previous => self.show(self.strip.neighbour(-1)),
            Command::MoveRight => self.put(active, active + 1),
            Command::MoveLeft => self.put(active, active.saturating_sub(1)),
            Command::List => {
                self.show(self.home().map_or(0, |home| home + 1));
                // the list is aside
                self.choose_pane(0);
            }
            Command::Copy => {
                if let Some(text) = self.active_terminal().and_then(|page| page.selected()) {
                    let primary = false;
                    self.out.push(Out::Copy { text, primary });
                }
            }
            Command::Agent => self.toggle_agent(),
            Command::Quit => self.out.push(Out::Quit),
        }
    }

    fn put(&mut self, from: usize, to: usize) {
        self.strip.put(from, to);
        self.save_layout();
    }

    fn open(&mut self) {
        if let Some(page) = self.start(self.around.area, None) {
            self.add_tab(page);
        }
    }

    /// Starts the shell of the person. `directory`: None is where omni is.
    fn start(&mut self, area: Rect, directory: Option<String>) -> Option<Page> {
        let (size, theme) = (self.around.size(area), self.around.theme.clone());
        let mut open = client::request(APP, size, HISTORY, theme, None);
        if let (Some(tools), Some(variables)) = (&self.tools, &mut open.environment) {
            term::put_in_path(variables, tools);
        }
        #[cfg(test)]
        tests::take_a_plain_shell(&mut open);
        open.directory = directory.or(open.directory);
        match wait(self.link.start(open)) {
            Ok(info) => {
                let session = info?.session;
                self.list();
                self.chosen = Some(session);
                self.attach(session)
            }
            Err(e) => {
                self.say(&format!("Сессия не открылась: {e}"));
                None
            }
        }
    }

    /// Opens terminals after a pane. The keys go with them only if this pane
    /// has them: what a person types must not get into another program because
    /// of what happens elsewhere.
    fn add_panes(&mut self, tab: usize, pane: usize, arrangement: Arrangement) {
        let (count, inner) = match arrangement {
            Arrangement::One => (1, Way::Down),
            Arrangement::VDouble => (2, Way::Down),
            Arrangement::HDouble => (2, Way::Across),
        };
        let Some(panes) = self.strip.get(tab) else {
            return;
        };
        let has_keys = panes.active() == pane && self.over.is_none();
        let session = match panes.get(pane) {
            Some(Page::Terminal(page)) => Some(page.number),
            _ => None,
        };
        let Some((way, areas)) = panes.plan(pane, inner, count, self.around.area) else {
            self.say("Для ещё одного терминала в этой вкладке мало места.");
            return;
        };
        self.list();
        let from = self.sessions.iter().find(|i| Some(i.session) == session);
        let directory = from.and_then(|info| info.directory.clone());
        let new: Vec<_> = areas
            .into_iter()
            .filter_map(|area| self.start(area, directory.clone()))
            .collect();
        if new.is_empty() {
            return;
        }
        self.switch(|strip| {
            if let Some(panes) = strip.iter_mut().nth(tab) {
                let first = panes.add(pane, way, inner, new);
                if has_keys {
                    panes.choose(first);
                }
            }
        });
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
        self.over = Some(Over::Question(Question {
            text: format!(
                "Завершить сессию {}? {what} Программа закроется.",
                info.session
            ),
            yes: "Завершить",
            no: "Оставить",
            then: Then::End(info.session),
        }));
    }

    fn end(&mut self, session: u64) {
        self.link.ask(&Ask::SessionClose { session });
    }

    /// The terminals beside the agent stay where they are and get its room.
    fn toggle_agent(&mut self) {
        self.settings.agent = !self.settings.agent;
        let (is_on, home) = (self.settings.agent, self.home());
        self.switch(|strip| {
            let Some(tab) = home.and_then(|home| strip.iter_mut().nth(home)) else {
                if is_on {
                    strip.pin(Panes::aside(Page::Agent));
                }
                return;
            };
            if is_on {
                tab.put_aside(Page::Agent);
            } else if tab.is_aside(0) {
                tab.take(0);
                if tab.is_empty() {
                    strip.unpin();
                }
            }
        });
        if let Err(e) = self.settings.save_agent() {
            self.say(&format!("Настройка не сохранилась: {e}"));
        }
    }

    pub fn answer(&mut self, yes: bool) {
        if let Some(Over::Question(question)) = self.over.take() {
            match question.then {
                Then::End(session) if yes => self.end(session),
                Then::End(_) => {}
            }
        }
    }

    /// The pane on this side gets the keys.
    fn go(&mut self, side: Side) {
        if let Some(tab) = self.tab()
            && let Some(pane) = tab.neighbour(tab.active(), side, self.around.area)
        {
            self.choose_pane(pane);
        }
    }

    fn nudge(&mut self, side: Side) {
        let (active, area) = (self.strip.active(), self.around.area);
        if let Some(tab) = self.strip.iter_mut().nth(active) {
            tab.nudge(tab.active(), side, area);
        }
        self.save_layout();
    }

    /// A command as it is typed in the line of the menu.
    fn run_line(&mut self, line: &str) {
        let mut words = line.split_whitespace();
        match words.next() {
            None => {}
            Some(term::NAME) => match term::parse(words) {
                Ok(Wanted::Panes(arrangement)) => self.run(Command::Term(arrangement)),
                Ok(Wanted::Help) => self.say(term::short_help()),
                Err(e) => self.say(&format!("term: {e}.")),
            },
            Some(other) => self.say(&format!(
                "Нет такой команды: {other}. {}",
                term::short_help()
            )),
        }
    }

    // ---- a person ----

    pub fn key(&mut self, key: &KeyEvent) {
        if key.kind == Kind::Release {
            // whatever lies over it now: it has seen the beginning
            if let Some(page) = self.active_terminal() {
                page.key(key);
            }
            return;
        }
        self.notice = None;
        match &self.over {
            Some(Over::Menu(line)) => return self.menu_key(*line, key),
            Some(Over::Question(_)) => {
                match key.key {
                    Key::Enter if key.kind == Kind::Press => self.answer(true),
                    Key::Escape if key.kind == Kind::Press => self.answer(false),
                    _ => {}
                }
                return;
            }
            Some(Over::Line(_)) => return self.line_key(key),
            Some(Over::Sizes) => {
                match (key.key, side_of(key.key)) {
                    (_, Some(side)) => self.nudge(side),
                    (Key::Enter | Key::Escape, _) => self.over = None,
                    _ if self.settings.menu.is(key) => self.over = Some(Over::Menu(0)),
                    _ => {}
                }
                return;
            }
            None => {}
        }
        if self.settings.menu.is(key) {
            self.over = Some(Over::Menu(0));
            return;
        }
        // where there is nowhere to go, the program has these keys
        if let Some(side) = side_of(key.key)
            && self.can(Command::NextPane)
        {
            if key.is(ALT, key.key) {
                return self.go(side);
            }
            if key.is(ALT_SHIFT, key.key) {
                return self.nudge(side);
            }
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
            Some(Page::Sessions) => self.list_key(key),
            _ => {}
        }
    }

    fn menu_key(&mut self, line: usize, key: &KeyEvent) {
        // twice: it was meant for the program
        if self.settings.menu.is(key) {
            if key.kind == Kind::Press {
                self.over = None;
                if let Some(page) = self.active_terminal() {
                    page.key(key);
                }
            }
            return;
        }
        let commands = self.commands();
        let last = commands.len() - 1;
        let to = |line| Some(Over::Menu(line));
        match key.key {
            Key::Up => self.over = to(line.checked_sub(1).unwrap_or(last)),
            Key::Down => self.over = to(if line < last { line + 1 } else { 0 }),
            Key::Home => self.over = to(0),
            Key::End => self.over = to(last),
            Key::Enter => self.pick(line),
            Key::Escape => self.over = None,
            _ => {
                let is_it = |c| key.is(Modifiers::NONE, Key::Char(c));
                if let Some(command) = commands.into_iter().find(|c| is_it(c.letter())) {
                    self.over = None;
                    self.run(command);
                } else if let Some((_, index)) = ('1'..='9').zip(0..).find(|(c, _)| is_it(*c)) {
                    self.over = None;
                    self.show(index);
                }
            }
        }
    }

    /// A line of the menu.
    pub fn pick(&mut self, line: usize) {
        self.over = None;
        if let Some(command) = self.commands().get(line) {
            self.run(*command);
        }
    }

    fn line_key(&mut self, key: &KeyEvent) {
        let Some(Over::Line(line)) = &mut self.over else {
            return;
        };
        match key.key {
            Key::Enter => {
                let line = std::mem::take(line);
                self.over = None;
                self.run_line(&line);
            }
            Key::Escape => self.over = None,
            Key::Backspace => {
                if line.pop().is_none() {
                    self.over = None;
                }
            }
            _ if key.is(Modifiers::CONTROL, Key::Char('u')) => line.clear(),
            _ if key.modifiers.commands() => {}
            _ => {
                // commands are in Latin letters, whatever the language is now
                let latin = key.latin.map(|latin| match key.modifiers.shift {
                    true => latin.shifted,
                    false => latin.plain,
                });
                line.extend(latin.or_else(|| key.text.chars().next()));
                line.truncate(LONGEST_LINE);
            }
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
        match &mut self.over {
            Some(Over::Line(line)) => {
                let room = LONGEST_LINE.saturating_sub(line.len());
                let clean = text.chars().filter(|c| !c.is_control());
                line.extend(clean.take(room));
            }
            Some(_) => {}
            None => {
                if let Some(page) = self.active_terminal() {
                    page.paste(text);
                }
            }
        }
    }

    pub fn focused(&mut self, has: bool) {
        self.has_focus = has;
        if has {
            self.visible().for_each(|(_, page)| page.claim());
        }
        self.tell_focus(has);
    }

    /// `at`: the cell of the screen.
    pub fn mouse(&mut self, action: Action, target: Target, at: Position, held: Modifiers) {
        // it began there and ends there, wherever it goes
        let holding = self.visible().find(|(_, page)| page.holds_mouse());
        if let Some((pane, _)) = holding {
            return self.mouse_on_pane(pane, action, at, held);
        }
        if matches!(
            self.over,
            Some(Over::Menu(_) | Over::Question(_) | Over::Line(_))
        ) {
            if action == Action::Press(Button::Left) {
                match target {
                    Target::Line(line) => self.pick(line),
                    Target::Answer(yes) => self.answer(yes),
                    _ if matches!(self.over, Some(Over::Question(_))) => {}
                    _ => self.over = None,
                }
            }
            return;
        }
        if let Some(dragged) = self.dragged {
            return self.drag(dragged, action, target, at);
        }
        match (action, target) {
            (_, Target::Pane(pane)) => {
                if let Action::Press(Button::Left | Button::Middle | Button::Right) = action {
                    self.choose_pane(pane);
                }
                self.mouse_on_pane(pane, action, at, held);
            }
            (Action::Press(Button::Left), Target::Border(line)) => {
                self.dragged = Some(Dragged::Border(line));
            }
            (Action::Press(Button::Left), Target::Tab(index)) => {
                self.show(index);
                self.dragged = (!self.strip.is_pinned(index)).then_some(Dragged::Tab(index));
            }
            (Action::Press(Button::Left), Target::Cross(index))
            | (Action::Press(Button::Middle), Target::Tab(index) | Target::Cross(index)) => {
                if !self.strip.is_pinned(index) {
                    self.remove_tab(index);
                }
            }
            (Action::Press(Button::Left), Target::Open) => self.open(),
            (Action::Press(Button::Left), Target::Menu) => self.over = Some(Over::Menu(0)),
            (Action::Press(Button::Left), Target::Row(row)) => {
                self.notice = None;
                let had_keys = matches!(self.active(), Some(Page::Sessions));
                // the list is aside
                self.choose_pane(0);
                let session = self.sessions.get(row).map(|info| info.session);
                // the second click opens what the first one has chosen
                if had_keys && session.is_some() && session == self.chosen {
                    self.open_chosen();
                }
                self.chosen = session.or(self.chosen);
            }
            (Action::Press(Button::WheelUp), Target::Row(_)) => self.choose(-1),
            (Action::Press(Button::WheelDown), Target::Row(_)) => self.choose(1),
            _ => {}
        }
    }

    fn drag(&mut self, dragged: Dragged, action: Action, target: Target, at: Position) {
        if !matches!(action, Action::Move(Some(Button::Left))) {
            // the button is up, even if nobody has told of it
            self.dragged = None;
            return self.save_layout();
        }
        match (dragged, target) {
            (Dragged::Tab(from), Target::Tab(to) | Target::Cross(to)) if from != to => {
                self.strip.put(from, to);
                self.dragged = Some(Dragged::Tab(self.strip.active()));
            }
            (Dragged::Border(line), _) => {
                let (active, area) = (self.strip.active(), self.around.area);
                if let Some(tab) = self.strip.iter_mut().nth(active) {
                    tab.drag(line, at, area);
                }
            }
            _ => {}
        }
    }

    fn mouse_on_pane(&mut self, pane: usize, action: Action, at: Position, held: Modifiers) {
        let areas = self.areas();
        let Some(area) = areas.get(pane) else { return };
        // the middle of the cell; it may be outside
        let at = Point {
            x: f64::from(at.x) - f64::from(area.x) + 0.5,
            y: f64::from(at.y) - f64::from(area.y) + 0.5,
        };
        let page = self.terminal(self.strip.active(), pane);
        if let Some(text) = page.and_then(|page| page.mouse(action, at, held)) {
            let primary = true;
            self.out.push(Out::Copy { text, primary });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::Shortcut;
    use crate::view::{self, Places};
    use omni_daemon::server::Daemon;
    use omni_tui::Buffer;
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
        assert!(Settings::default().menu.is(&old("\0")));
        assert_eq!((old("\x1b[A").key, old("\x1b[B").key), (Key::Up, Key::Down));
        assert_eq!((old("\r").key, old("\x1b").key), (Key::Enter, Key::Escape));
        // the keys of the letters in a Russian layout
        let russian = "aф cс eу hр iш jо kл lд nт oщ pз qй rк sы tе vм wц xч";
        let mut letters = vec![];
        for command in Command::ALL {
            let letter = command.letter();
            assert!(!letters.contains(&letter), "{letter} is taken twice");
            letters.push(letter);
            let pair = russian.split(' ').find(|pair| pair.starts_with(letter));
            for typed in pair.unwrap().chars() {
                let key = old(&typed.to_string());
                assert!(key.is(Modifiers::NONE, Key::Char(letter)), "{typed}");
            }
            assert!(!command.name().is_empty());
            assert!(command.direct().is_none() || !command.hint().is_empty());
        }
        assert!(old("\x1b[5;5~").is(Modifiers::CONTROL, Key::PageUp));
        assert!(old("\x1b[6;5~").is(Modifiers::CONTROL, Key::PageDown));
        assert!(old("\x1b[1;3D").is(ALT, Key::Left));
        assert!(old("\x1b[1;4A").is(ALT_SHIFT, Key::Up));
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

    /// The shell of the person may take seconds to begin, and may be anything.
    pub fn take_a_plain_shell(open: &mut omni_proto::Open) {
        let variables = open.environment.iter_mut().flatten();
        let shell = variables.filter(|(name, _)| name == "SHELL");
        shell.for_each(|(_, value)| *value = "/bin/sh".into());
    }

    /// A line for the shell. A pasted one would wait for Enter.
    fn type_in(page: &TerminalPage, line: &str) {
        page.session().write(format!("{line}\r").as_bytes());
    }

    /// A desk with a daemon of its own.
    struct Room {
        daemon: Arc<Daemon>,
        desk: Desk,
        signals: Receiver<Signal>,
    }

    const AREA: Rect = Rect {
        x: 0,
        y: 1,
        width: 201,
        height: 50,
    };

    fn enter_with(daemon: &Arc<Daemon>, settings: Settings) -> Room {
        let (here, there) = UnixStream::pair().unwrap();
        daemon.serve(there);
        let theme = Theme {
            palette: [0; 16],
            foreground: 0,
            background: 0,
            cursor: 0,
        };
        let around = Around {
            theme,
            area: AREA,
            cell: (0, 0),
        };
        let (tell, signals) = channel();
        let link = Link::new(here).unwrap();
        let desk = Desk::new(link, around, settings, None, tell).unwrap();
        Room {
            daemon: daemon.clone(),
            desk,
            signals,
        }
    }

    fn enter(daemon: &Arc<Daemon>) -> Room {
        enter_with(daemon, Settings::default())
    }

    impl Room {
        fn press(&mut self, key: Key) {
            self.desk.key(&KeyEvent::new(key, Modifiers::NONE));
        }

        fn press_with(&mut self, held: Modifiers, key: Key) {
            self.desk.key(&KeyEvent::new(key, held));
        }

        /// A command by its letter, as a person takes it from the menu.
        fn menu(&mut self, letter: char) {
            self.press_with(Modifiers::CONTROL, Key::Char(' '));
            assert!(matches!(self.desk.over, Some(Over::Menu(_))));
            self.press(Key::Char(letter));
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

        /// What is in each tab: the numbers of sessions, `a` and `l` for the
        /// agent and the list. The page with the keys has a star.
        fn tabs(&self) -> Vec<String> {
            let tabs = self.desk.strip.iter().enumerate();
            let tab = |(index, panes): (usize, &Panes<Page>)| {
                let page = |(pane, page): (usize, &Page)| {
                    let has_keys = index == self.desk.strip.active() && pane == panes.active();
                    let name = match page {
                        Page::Agent => "a".into(),
                        Page::Sessions => "l".into(),
                        Page::Terminal(page) => page.number.to_string(),
                    };
                    name + if has_keys { "*" } else { "" }
                };
                panes
                    .iter()
                    .enumerate()
                    .map(page)
                    .collect::<Vec<_>>()
                    .join(" ")
            };
            tabs.map(tab).collect()
        }

        /// The next omni, once this one has gone.
        fn leave(self, settings: Settings, tabs: usize) -> Room {
            let daemon = self.daemon.clone();
            drop(self);
            let begun = Instant::now();
            loop {
                let room = enter_with(&daemon, settings.clone());
                if room.tabs().len() == tabs && room.tabs().concat().contains(char::is_numeric) {
                    return room;
                }
                assert!(
                    begun.elapsed() < Duration::from_secs(20),
                    "{:?}",
                    room.tabs()
                );
                drop(room);
                std::thread::sleep(Duration::from_millis(20));
            }
        }
    }

    #[test]
    fn tabs_of_every_kind_are_closed_moved_and_found_again() {
        within_a_minute(|| {
            let mut room = enter(&Daemon::new(|| {}));
            assert_eq!(room.tabs(), ["a", "l*"]);
            room.press(Key::Char('n'));
            room.menu('n');
            assert_eq!(room.tabs(), ["a", "l", "1", "2*"]);
            // the second one goes before the first, and cannot pass the pinned
            for _ in 0..3 {
                room.menu('j');
            }
            assert_eq!(room.tabs(), ["a", "l", "2*", "1"]);

            // another omni finds them as they were, once this one has gone
            assert_eq!(enter(&room.daemon).tabs(), ["a", "l*"]);
            let mut room = room.leave(Settings::default(), 4);
            assert_eq!(room.tabs(), ["a", "l", "2*", "1"]);

            // a closed tab leaves its session, which can be opened again
            room.menu('w');
            assert_eq!(room.tabs(), ["a", "l", "1*"]);
            room.menu('s');
            room.wait("the list", |desk| desk.sessions.len() == 2);
            room.press(Key::End);
            room.press(Key::Enter);
            assert_eq!(room.tabs(), ["a", "l", "1", "2*"]);
            // the one that is open already is only shown
            room.menu('s');
            room.press(Key::Home);
            room.press(Key::Enter);
            assert_eq!(room.tabs(), ["a", "l", "1*", "2"]);
        });
    }

    /// The picture that was asked for: the agent at the left, two terminals
    /// one over the other at the right.
    #[test]
    fn terminals_stand_beside_the_agent_and_are_found_there_again() {
        within_a_minute(|| {
            let mut room = enter(&Daemon::new(|| {}));
            room.press(Key::Char('q'));
            assert_eq!(room.desk.take_out(), [Out::Quit]);
            room.menu('1');
            room.menu('v');
            assert_eq!(room.tabs(), ["a 1* 2", "l"]);
            let areas = room.desk.areas();
            assert_eq!(areas[0], Rect::new(0, 1, 74, 50));
            assert_eq!((areas[1].x, areas[2].x), (75, 75));
            assert_eq!(areas[1].bottom() + 1, areas[2].y);

            // from pane to pane, with the keys and through the menu
            room.press_with(ALT, Key::Down);
            assert_eq!(room.tabs()[0], "a 1 2*");
            room.press_with(ALT, Key::Left);
            assert_eq!(room.tabs()[0], "a* 1 2");
            room.press_with(ALT, Key::Right);
            assert_eq!(room.tabs()[0], "a 1 2*");
            room.menu('o');
            assert_eq!(room.tabs()[0], "a* 1 2");
            // and with the mouse
            let none = Modifiers::NONE;
            let press = Action::Press(Button::Left);
            let at = Position::new(80, 5);
            room.desk.mouse(press, Target::Pane(1), at, none);
            room.desk
                .mouse(Action::Release(Button::Left), Target::Pane(1), at, none);
            assert_eq!(room.tabs()[0], "a 1* 2");

            // sizes: with the keys, through the menu and with the mouse
            room.press_with(ALT_SHIFT, Key::Left);
            room.menu('r');
            room.press(Key::Left);
            room.press(Key::Enter);
            assert_eq!(room.desk.areas()[0].width, 70);
            room.desk
                .mouse(press, Target::Border(0), Position::new(70, 9), none);
            let moved = Action::Move(Some(Button::Left));
            room.desk
                .mouse(moved, Target::Pane(1), Position::new(100, 9), none);
            room.desk
                .mouse(Action::Release(Button::Left), Target::Nothing, at, none);
            room.desk
                .mouse(moved, Target::Pane(1), Position::new(20, 9), none);
            assert_eq!(room.desk.areas()[0].width, 100);

            // the next omni has the same picture, to a cell
            let areas = room.desk.areas();
            let mut room = room.leave(Settings::default(), 2);
            assert_eq!(room.tabs(), ["a 1* 2", "l"]);
            assert_eq!(room.desk.areas(), areas);

            // without the agent the terminals have the whole tab
            room.menu('a');
            assert_eq!(room.tabs(), ["1* 2", "l"]);
            assert_eq!(room.desk.areas()[0].width, AREA.width);
            let settings = room.desk.settings.clone();
            assert!(!settings.agent);
            let mut room = room.leave(settings, 2);
            assert_eq!(room.tabs(), ["1* 2", "l"]);
            room.menu('a');
            assert_eq!(room.tabs(), ["a 1* 2", "l"]);

            // a closed pane leaves its session, and the tab goes with the last
            room.menu('a');
            room.menu('e');
            assert_eq!(room.tabs(), ["2*", "l"]);
            room.menu('e');
            assert_eq!(room.tabs(), ["l*"]);
            room.wait("the list", |desk| desk.sessions.len() == 2);
            assert!(room.desk.sessions.iter().all(|info| info.running.is_none()));
            room.menu('a');
            assert_eq!(room.tabs(), ["a", "l*"]);
        });
    }

    #[test]
    fn term_in_a_shell_does_not_take_the_keys_from_another_pane() {
        within_a_minute(|| {
            let mut room = enter(&Daemon::new(|| {}));
            room.menu('n');
            // typed here: the new one stands beside and has the keys
            room.desk.wished(1, Arrangement::One);
            assert_eq!(room.tabs(), ["a", "l", "1 2*"]);
            // a program in the first one asks while a person types in the second
            room.desk.wished(1, Arrangement::One);
            assert_eq!(room.tabs(), ["a", "l", "1 3 2*"]);
            // and the same while the tab is not shown
            room.menu('n');
            room.desk.wished(2, Arrangement::HDouble);
            assert_eq!(room.tabs(), ["a", "l", "1 3 2 5 6", "4*"]);
            assert_eq!(room.desk.strip.get(2).unwrap().active(), 3);
            // nobody shows this one
            room.desk.wished(77, Arrangement::One);
            assert_eq!(room.desk.sessions.len(), 6);
            // there is an end to it, and it is said once
            for _ in 0..60 {
                room.desk.wished(4, Arrangement::VDouble);
            }
            let notice = room.desk.notice.take().unwrap();
            assert_eq!(notice.matches("мало места").count(), 1, "{notice}");
            let panes = room.desk.tab().unwrap().len();
            assert!(panes < 40, "{panes}");
        });
    }

    #[test]
    fn a_program_hears_of_the_focus_only_when_it_changes() {
        within_a_minute(|| {
            let mut room = enter(&Daemon::new(|| {}));
            room.menu('n');
            room.menu('n');
            let page = room.desk.active_terminal().unwrap();
            type_in(page, "printf '\\033[?1004h'; exec cat -v");
            room.wait("the mode", |desk| {
                let Some(Page::Terminal(page)) = desk.active() else {
                    return false;
                };
                page.session().terminal.lock().modes().focus_events
            });
            // the shell in the other tab ends: that is no news for this one
            room.desk.end(1);
            room.wait("the other tab to go", |desk| desk.strip.len() == 3);
            room.menu('t');
            room.press_with(ALT, Key::Left);
            type_in(room.desk.active_terminal().unwrap(), ".");
            let seen = |desk: &Desk| {
                let Some(Page::Terminal(page)) = desk.active() else {
                    return String::new();
                };
                page.session().terminal.lock().text((0, 0), (49, 0))
            };
            // the terminal shows the line as it is typed, and then the program
            room.wait("the line", |desk| seen(desk).matches('.').count() == 2);
            let text = seen(&room.desk);
            assert_eq!(text.lines().nth(2), Some("^[[O^[[I."), "{text}");
        });
    }

    #[test]
    fn a_new_shell_begins_where_the_one_beside_it_is() {
        within_a_minute(|| {
            let mut room = enter(&Daemon::new(|| {}));
            room.menu('n');
            let page = room.desk.active_terminal().unwrap();
            type_in(page, "cd /usr/share");
            let is_there = |session| {
                move |desk: &Desk| {
                    let info = wait(desk.link.sessions()).unwrap();
                    let own = info.iter().find(|info| info.session == session);
                    own.and_then(|i| i.directory.as_deref()) == Some("/usr/share")
                }
            };
            room.wait("the first shell", is_there(1));
            room.menu('t');
            room.wait("the second shell", is_there(2));
        });
    }

    #[test]
    fn a_command_is_typed_in_any_language() {
        within_a_minute(|| {
            let mut room = enter(&Daemon::new(|| {}));
            let mut decoder = Decoder::default();
            let mut typed = |room: &mut Room, text: &str| {
                for event in decoder.feed(text.as_bytes()) {
                    let Event::Key(key) = event else {
                        panic!("{event:?}")
                    };
                    room.desk.key(&key);
                }
            };
            // the keys of `term --vdouble` in a Russian layout
            room.menu('i');
            typed(&mut room, "еукь --мвщгидуу\x7f\r");
            assert_eq!(room.desk.notice, None);
            assert_eq!(room.tabs(), ["a", "l 1* 2"]);
            for (line, answer) in [
                ("term vi\r", "не запускает"),
                ("term --help\r", "--hdouble"),
                ("vi /etc/hosts\r", "Нет такой команды: vi"),
            ] {
                room.menu('i');
                typed(&mut room, line);
                let notice = room.desk.notice.take().unwrap();
                assert!(notice.contains(answer), "{notice}");
            }
            room.menu('i');
            room.desk.paste("term\n");
            assert!(matches!(&room.desk.over, Some(Over::Line(line)) if line == "term"));
            typed(&mut room, "\x15\x7f");
            assert!(room.desk.over.is_none());
            assert_eq!(room.tabs(), ["a", "l 1* 2"]);
        });
    }

    #[test]
    fn the_menu_key_pressed_twice_is_for_the_program() {
        within_a_minute(|| {
            let mut settings = Settings::default();
            settings.menu = Shortcut::parse("alt+m").unwrap();
            let mut room = enter_with(&Daemon::new(|| {}), settings);
            room.desk.run(Command::Open);
            let page = room.desk.active_terminal().unwrap();
            type_in(page, "cat -v");
            room.wait("the program", |desk| {
                let info = wait(desk.link.sessions()).unwrap();
                info[0].running.as_deref() == Some("cat")
            });
            // this one is for the program at once, now that the menu has another
            room.press_with(Modifiers::CONTROL, Key::Char(' '));
            assert!(room.desk.over.is_none());
            for _ in 0..2 {
                room.press_with(ALT, Key::Char('m'));
            }
            assert!(room.desk.over.is_none());
            room.press(Key::Enter);
            room.wait("both keys", |desk| {
                let Some(Page::Terminal(page)) = desk.active() else {
                    return false;
                };
                let terminal = page.session().terminal.lock();
                terminal.text((0, 0), (49, 200)).contains("^@^[m")
            });
        });
    }

    #[test]
    fn a_session_with_something_in_it_ends_only_after_a_yes() {
        within_a_minute(|| {
            let mut room = enter(&Daemon::new(|| {}));
            room.desk.run(Command::Open);
            let page = room.desk.active_terminal().unwrap();
            type_in(page, "sleep 30");
            room.wait("the program", |desk| {
                let info = wait(desk.link.sessions()).unwrap();
                info[0].running.as_deref() == Some("sleep")
            });
            room.desk.run(Command::End);
            let Some(Over::Question(question)) = &room.desk.over else {
                panic!("nothing was asked");
            };
            assert!(question.text.contains("sleep"));
            // keys are for the question now, and not for the program
            room.press(Key::Char('n'));
            room.press(Key::Escape);
            assert!(room.desk.over.is_none());
            assert_eq!(room.tabs(), ["a", "l", "1*"]);
            room.desk.run(Command::End);
            room.press(Key::Enter);
            room.wait("the end", |desk| desk.sessions.is_empty());
            room.wait("the tab to go", |desk| desk.strip.len() == 2);
            room.press(Key::Char('q'));
            assert_eq!(room.desk.take_out(), [Out::Quit]);
        });
    }

    /// All that is seen, line by line.
    fn picture(room: &mut Room, places: &mut Places) -> String {
        let mut buffer = Buffer::empty(Rect::new(0, 0, AREA.width, AREA.height + 1));
        room.desk.resize(AREA, (0, 0));
        view::draw(&mut room.desk, "", &mut buffer, places);
        let line = |y| (0..AREA.width).map(|x| buffer[(x, y)].symbol()).collect();
        (0..=AREA.height)
            .map(line)
            .collect::<Vec<String>>()
            .join("\n")
    }

    #[test]
    fn a_picture_that_is_not_whole_does_not_hold_the_pane_beside_it() {
        within_a_minute(|| {
            let mut room = enter(&Daemon::new(|| {}));
            room.menu('n');
            room.menu('t');
            let mut places = Places::default();
            picture(&mut room, &mut places);
            let text = |desk: &Desk, pane: usize| {
                let Some(Page::Terminal(page)) = desk.tab().unwrap().get(pane) else {
                    return String::new();
                };
                let terminal = page.session().terminal.lock();
                terminal.text((0, 0), (60, 0))
            };
            let page = room.desk.active_terminal().unwrap();
            type_in(
                page,
                "clear; printf 'who''le'; read x; printf '\\033[?2026h\\033[2Jha''lf'; read x",
            );
            room.wait("the first picture", |desk| text(desk, 1).contains("whole"));
            assert!(picture(&mut room, &mut places).contains("whole"));
            room.press(Key::Enter);
            room.wait("half of the next", |desk| text(desk, 1).contains("half"));
            room.press_with(ALT, Key::Left);
            type_in(room.desk.active_terminal().unwrap(), "echo ne''ws");
            room.wait("the other pane", |desk| text(desk, 0).contains("news"));
            // both are seen from the first look on: one as it was, one as it is
            let begun = Instant::now();
            let seen = picture(&mut room, &mut places);
            if begun.elapsed() < Duration::from_millis(100) {
                assert!(seen.contains("news") && seen.contains("whole"), "{seen}");
                assert!(!seen.contains("half"), "{seen}");
            }
            // it has died in the middle of it: that must not be for ever
            std::thread::sleep(Duration::from_millis(200));
            let seen = picture(&mut room, &mut places);
            assert!(seen.contains("half") && !seen.contains("whole"), "{seen}");
            // the lines meet, and the active pane is told by its half
            assert!(seen.contains('│') && !seen.contains('─'));
        });
    }

    #[test]
    fn what_an_older_or_a_newer_omni_has_saved_is_understood() {
        let read = |text: &str| -> Layout { serde_json::from_str(text).unwrap() };
        let pages = |tab: Value| panes_of(tab).iter().cloned().collect::<Vec<_>>();
        let terminal = |session| Saved::Terminal { session };
        // from before there were panes
        let layout = read(
            r#"{"tabs": [{"kind": "editor", "path": "/etc/hosts"},
            {"kind": "terminal", "session": 4}], "shown": {"kind": "videops"}}"#,
        );
        let tabs: Vec<_> = layout.tabs.into_iter().map(pages).collect();
        assert_eq!(tabs, [vec![], vec![terminal(4)]]);
        let shown: Saved = serde_json::from_value(layout.shown.unwrap()).unwrap();
        assert_eq!(shown, Saved::Agent);
        // a page of an unknown kind among others
        let layout = read(
            r#"{"tabs": [], "home": {"has_aside": true, "root": {"way": "across", "parts": [
            [37, {"page": {"kind": "agent"}, "used": 0}],
            [63, {"way": "down", "parts": [
                [1, {"page": {"kind": "editor", "path": "/etc/hosts"}, "used": 1}],
                [1, {"page": {"kind": "terminal", "session": 4}, "used": 2}]]}]]}}}"#,
        );
        assert_eq!(pages(layout.home.unwrap()), [Saved::Agent, terminal(4)]);
    }
}
