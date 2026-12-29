//! The window: the sessions of the daemon, each in a tab.

use crate::frames::FrameLog;
use crate::keyboard::Keyboard;
use crate::paint::Painter;
use crate::strip::Strip;
use crate::theme::{BAR, BASE, BLUE, MAUVE, QUIET, RAISED, TEXT, YELLOW, theme};
use crate::view::{TerminalEvent, TerminalView};
use gpui::{
    App, Bounds, Context, Div, Entity, EntityId, FocusHandle, KeyDownEvent, MouseButton, Pixels,
    ScrollHandle, SharedString, Stateful, Subscription, Window, canvas, div, prelude::*, px, rgb,
};
use omni_daemon::client::{Link, Session};
use omni_daemon::place;
use omni_proto::{Open, Opener, SessionInfo};
use omni_term::keys::{Key, KeyEvent, Modifiers};
use std::cell::RefCell;
use std::io::{self, ErrorKind};
use std::os::unix::process::CommandExt;
use std::process::Command;
use std::rc::Rc;
use std::sync::Arc;

pub struct Tabs {
    painter: Rc<RefCell<Painter>>,
    history: u32,
    /// The program for the first tab, instead of the shell.
    program: Option<Vec<String>>,
    link: Option<Arc<Link>>,
    strip: Strip<Tab>,
    /// Where the bar is scrolled to.
    scroll: ScrollHandle,
    /// The place for a terminal, once it is known.
    area: Option<Bounds<Pixels>>,
    over: Option<Over>,
    /// Has the keys while there is no terminal to have them.
    focus: FocusHandle,
    /// For the first terminal of the window.
    frames: Option<FrameLog>,
}

enum Tab {
    /// The place of the agent. It stays where it is, and it can be left out.
    Agent,
    Session(SessionTab),
}

struct SessionTab {
    view: Entity<TerminalView>,
    by: Opener,
    program: String,
    /// It has called while another tab was shown.
    calls: bool,
    _events: Subscription,
}

/// What lies over the terminal and waits for an answer.
enum Over {
    /// Something would be lost with this tab.
    Close { tab: EntityId, running: String },
    /// There is no session to show, and why.
    Trouble(String),
    /// Something else went wrong.
    Notice(String),
}

/// What a person can ask of the tabs with the keyboard.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wish {
    Open,
    Close,
    /// The tab so many places away.
    Neighbour(isize),
    /// The tab with this number, from 0.
    Show(usize),
    /// Move the tab so many places.
    Move(isize),
}

impl Wish {
    pub fn of(key: &KeyEvent) -> Option<Wish> {
        const BOTH: Modifiers = Modifiers::CONTROL_SHIFT;
        let all = [
            (BOTH, Key::Char('t'), Wish::Open),
            (BOTH, Key::Char('w'), Wish::Close),
            (Modifiers::CONTROL, Key::Tab, Wish::Neighbour(1)),
            (BOTH, Key::Tab, Wish::Neighbour(-1)),
            (BOTH, Key::PageUp, Wish::Move(-1)),
            (BOTH, Key::PageDown, Wish::Move(1)),
        ];
        let numbers = ('1'..='9').zip(0..);
        let numbers = numbers.map(|(c, index)| (BOTH, Key::Char(c), Wish::Show(index)));
        all.into_iter()
            .chain(numbers)
            .find_map(|(held, on, wish)| key.is(held, on).then_some(wish))
    }
}

/// A tab under the mouse, on its way to another place.
struct Dragged {
    tab: EntityId,
    title: SharedString,
}

impl Render for Dragged {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .px_3()
            .py_1()
            .rounded_md()
            .bg(rgb(RAISED))
            .text_color(rgb(TEXT))
            .text_size(px(13.))
            .child(self.title.clone())
    }
}

impl Tabs {
    pub fn new(
        painter: Painter,
        history: u32,
        program: Option<Vec<String>>,
        agent: bool,
        frames: Option<FrameLog>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Tabs {
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        Tabs {
            painter: Rc::new(RefCell::new(painter)),
            history,
            program,
            link: None,
            strip: Strip::new(if agent { vec![Tab::Agent] } else { vec![] }),
            scroll: ScrollHandle::new(),
            area: None,
            over: None,
            focus,
            frames,
        }
    }

    // ---- sessions ----

    /// Joins the daemon as soon as the size of a terminal is known: a program
    /// is to see the right one from the beginning.
    fn measured(&mut self, area: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let is_first = self.area.replace(area).is_none();
        if is_first && self.sessions().next().is_none() {
            self.begin(window, cx);
        }
    }

    fn begin(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let program = self.program.take();
        let own = program.is_some();
        let first = self.request(program, window);
        cx.spawn_in(window, async move |tabs, cx| {
            let link = cx.background_executor().spawn(async { join() }).await;
            let joined = match link {
                Ok(link) => begin(link, first, own).await,
                Err(e) => Err(refusal(&e)),
            };
            // the window may have been closed meanwhile
            _ = tabs.update_in(cx, |tabs, window, cx| match joined {
                Ok((link, sessions)) => {
                    tabs.link = Some(link);
                    let is_over = sessions.is_empty();
                    for info in sessions {
                        tabs.attach(info, window, cx);
                    }
                    if is_over {
                        tabs.leave_if_empty(cx);
                    }
                }
                Err(e) => tabs.ask(Over::Trouble(e), window, cx),
            });
        })
        .detach();
    }

    fn open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(link), Some(open)) = (self.link.clone(), self.request(None, window)) else {
            return;
        };
        cx.spawn_in(window, async move |tabs, cx| {
            let started = start(&link, open).await;
            _ = tabs.update_in(cx, |tabs, window, cx| match started {
                Ok(Some(info)) => tabs.attach(info, window, cx),
                Ok(None) => {}
                Err(e) => {
                    let notice = format!("Вкладка не открылась: {e}");
                    tabs.ask(Over::Notice(notice), window, cx);
                }
            });
        })
        .detach();
    }

    /// None: there is no room for a terminal.
    fn request(&self, program: Option<Vec<String>>, window: &Window) -> Option<Open> {
        let metrics = self.painter.borrow_mut().metrics(window);
        Some(Open {
            size: metrics.fit(self.area?.size, window.scale_factor())?,
            history: self.history,
            theme: theme(),
            program,
            // what is not UTF-8 cannot go through JSON
            environment: Some(
                std::env::vars_os()
                    .filter_map(|(n, v)| Some((n.into_string().ok()?, v.into_string().ok()?)))
                    .collect(),
            ),
            directory: std::env::current_dir()
                .ok()
                .and_then(|d| Some(d.to_str()?.to_owned())),
        })
    }

    fn attach(&mut self, info: SessionInfo, window: &mut Window, cx: &mut Context<Self>) {
        let Some(link) = &self.link else { return };
        let session = Session::attach(link, info.session, theme());
        self.add(session, info.by, info.program, window, cx);
    }

    pub fn add(
        &mut self,
        session: Session,
        by: Opener,
        program: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let painter = self.painter.clone();
        let view = cx.new(|cx| TerminalView::new(session, painter, window, cx));
        if let Some(frames) = self.frames.take() {
            view.update(cx, |view, _| view.frames = Some(frames));
        }
        let events = cx.subscribe_in(&view, window, |tabs, view, event, window, cx| {
            tabs.heard(view, event, window, cx);
        });
        self.strip.add(Tab::Session(SessionTab {
            view,
            by,
            program,
            calls: false,
            _events: events,
        }));
        self.show(self.strip.len() - 1, window, cx);
    }

    fn heard(
        &mut self,
        view: &Entity<TerminalView>,
        event: &TerminalEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(index) = self.find(view.entity_id()) else {
            return;
        };
        match event {
            TerminalEvent::Ended => self.remove(index, window, cx),
            TerminalEvent::Title => self.name_window(window, cx),
            TerminalEvent::Bell => {
                let shown = self.strip.active();
                if let Some(Tab::Session(tab)) = self.strip.iter_mut().nth(index) {
                    tab.calls = index != shown;
                }
            }
            TerminalEvent::Wish(wish) => self.grant(*wish, window, cx),
        }
        cx.notify();
    }

    // ---- tabs ----

    fn sessions(&self) -> impl Iterator<Item = &SessionTab> {
        self.strip.iter().filter_map(|tab| match tab {
            Tab::Agent => None,
            Tab::Session(tab) => Some(tab),
        })
    }

    fn find(&self, view: EntityId) -> Option<usize> {
        let is_it = |tab: &Tab| matches!(tab, Tab::Session(tab) if tab.view.entity_id() == view);
        self.strip.iter().position(is_it)
    }

    fn session(&self, index: usize) -> Option<&SessionTab> {
        match self.strip.get(index)? {
            Tab::Agent => None,
            Tab::Session(tab) => Some(tab),
        }
    }

    /// The terminal that is shown.
    pub fn active(&self) -> Option<&Entity<TerminalView>> {
        Some(&self.session(self.strip.active())?.view)
    }

    fn grant(&mut self, wish: Wish, window: &mut Window, cx: &mut Context<Self>) {
        let active = self.strip.active();
        match wish {
            Wish::Open => self.open(window, cx),
            Wish::Close => self.close(active, window, cx),
            Wish::Neighbour(step) => self.show(self.strip.neighbour(step), window, cx),
            Wish::Show(index) => self.show(index, window, cx),
            Wish::Move(step) => {
                if let Some(to) = active.checked_add_signed(step) {
                    self.strip.put(active, to);
                    self.scroll.scroll_to_item(self.strip.active());
                    cx.notify();
                }
            }
        }
    }

    fn show(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.strip.show(index);
        let active = self.strip.active();
        if let Some(Tab::Session(tab)) = self.strip.iter_mut().nth(active) {
            tab.calls = false;
        }
        self.scroll.scroll_to_item(active);
        self.name_window(window, cx);
        self.give_focus(window, cx);
        cx.notify();
    }

    /// To the terminal, if nothing lies over it.
    fn give_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.active().cloned() {
            Some(view) if self.over.is_none() => {
                view.update(cx, |view, cx| view.focus(window, cx));
            }
            _ => self.focus.focus(window, cx),
        }
    }

    fn name_window(&self, window: &mut Window, cx: &App) {
        let title = match self.strip.get(self.strip.active()) {
            Some(tab) => format!("{} — EoMNI ViDE", tab.title(cx)),
            None => "EoMNI ViDE".into(),
        };
        window.set_window_title(&title);
    }

    /// Ends the session of a tab, but asks first if something runs in it.
    fn close(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(tab), Some(link)) = (self.session(index), self.link.clone()) else {
            return;
        };
        let id = tab.view.entity_id();
        let number = tab.view.read(cx).session();
        cx.spawn_in(window, async move |tabs, cx| {
            let known = link.sessions().await.unwrap_or_default();
            let running = known
                .into_iter()
                .find(|info| Some(info.session) == number)
                .and_then(|info| info.running);
            _ = tabs.update_in(cx, |tabs, window, cx| match running {
                None => tabs.end(id, window, cx),
                Some(running) => {
                    if let Some(index) = tabs.find(id) {
                        tabs.show(index, window, cx);
                        tabs.ask(Over::Close { tab: id, running }, window, cx);
                    }
                }
            });
        })
        .detach();
    }

    fn end(&mut self, tab: EntityId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.find(tab) else { return };
        if let Some(tab) = self.session(index) {
            tab.view.read(cx).end();
        }
        self.remove(index, window, cx);
    }

    fn remove(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.save_frames(cx);
        let Some(Tab::Session(tab)) = self.strip.remove(index) else {
            return;
        };
        let gone = tab.view.entity_id();
        if matches!(&self.over, Some(Over::Close { tab, .. }) if *tab == gone) {
            self.over = None;
        }
        if self.link.as_ref().is_some_and(|link| link.is_over()) {
            // the others are about to hear the same
            self.strip.clear();
            self.link = None;
            let why = "Демон omnid завершился, и сессии пропали вместе с ним.";
            self.ask(Over::Trouble(why.into()), window, cx);
        } else if !matches!(self.over, Some(Over::Trouble(_))) {
            self.leave_if_empty(cx);
            self.show(self.strip.active(), window, cx);
        }
    }

    fn leave_if_empty(&self, cx: &mut Context<Self>) {
        if self.strip.len() == 0 {
            cx.quit();
        }
    }

    pub fn save_frames(&self, cx: &App) {
        for tab in self.sessions() {
            if let Some(frames) = &tab.view.read(cx).frames {
                frames.save();
            }
        }
    }

    // ---- what lies over ----

    fn ask(&mut self, over: Over, window: &mut Window, cx: &mut Context<Self>) {
        if let Over::Trouble(why) | Over::Notice(why) = &over {
            eprintln!("omni: {why}");
        }
        self.over = Some(over);
        self.give_focus(window, cx);
        cx.notify();
    }

    fn answer(&mut self, yes: bool, window: &mut Window, cx: &mut Context<Self>) {
        match self.over.take() {
            Some(Over::Close { tab, .. }) if yes => self.end(tab, window, cx),
            Some(Over::Trouble(_)) if yes => self.begin(window, cx),
            Some(Over::Trouble(_)) => cx.quit(),
            _ => {}
        }
        self.give_focus(window, cx);
        cx.notify();
    }

    fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        for key in cx.global_mut::<Keyboard>().down(event) {
            if self.over.is_some() {
                match key.event.key {
                    Key::Enter => self.answer(true, window, cx),
                    Key::Escape => self.answer(false, window, cx),
                    _ => {}
                }
            } else if let Some(wish) = Wish::of(&key.event) {
                self.grant(wish, window, cx);
            }
        }
        cx.stop_propagation();
    }

    fn render_over(&self, over: &Over, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (text, yes, no) = match over {
            Over::Close { running, .. } => (
                format!("В этой вкладке работает {running}. Закрыть её? Программа завершится."),
                Some("Закрыть"),
                "Оставить",
            ),
            Over::Trouble(why) => (why.clone(), Some("Начать заново"), "Закрыть окно"),
            Over::Notice(what) => (what.clone(), None, "Понятно"),
        };
        let button = |name: &'static str, key: &'static str, yes: bool, cx: &mut Context<Self>| {
            div()
                .id(name)
                .px_3()
                .py_1()
                .rounded_md()
                .bg(rgb(if yes { BLUE } else { BASE }))
                .text_color(rgb(if yes { BAR } else { TEXT }))
                .cursor_pointer()
                .child(format!("{name} ({key})"))
                .on_click(cx.listener(move |tabs, _, window, cx| tabs.answer(yes, window, cx)))
        };
        let yes = yes.map(|name| button(name, "Enter", true, cx));
        let buttons = div()
            .flex()
            .gap_2()
            .children(yes)
            .child(button(no, "Esc", false, cx));
        div()
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            .p_4()
            .flex()
            .flex_col()
            .gap_3()
            .bg(rgb(RAISED))
            .text_color(rgb(TEXT))
            .text_size(px(14.))
            .occlude()
            .child(text)
            .child(buttons)
    }

    // ---- the bar ----

    fn render_tab(&self, index: usize, tab: &Tab, cx: &mut Context<Self>) -> Stateful<Div> {
        let is_active = index == self.strip.active();
        let title: SharedString = tab.title(cx).into();
        let group: SharedString = format!("tab {index}").into();
        let dot = |color: u32| div().flex_none().size(px(7.)).rounded_full().bg(rgb(color));
        let body = div()
            .id(("tab", index))
            .group(group.clone())
            .h_full()
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .px_3()
            .text_color(rgb(if is_active { TEXT } else { QUIET }))
            .bg(rgb(if is_active { BASE } else { BAR }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |tabs, _, window, cx| tabs.show(index, window, cx)),
            );
        // both ends tell tabs apart: the host is at the beginning and the
        // directory at the end
        let name = div()
            .flex_1()
            .min_w_0()
            .overflow_hidden()
            .whitespace_nowrap()
            .text_ellipsis_middle()
            .child(title.clone());
        let Tab::Session(tab) = tab else {
            return body.child(dot(MAUVE)).child(name);
        };
        let id = tab.view.entity_id();
        let cross = div()
            .id(("close", index))
            .flex_none()
            .px_1()
            .rounded_sm()
            .cursor_pointer()
            .text_color(rgb(QUIET))
            .hover(|style| style.bg(rgb(RAISED)).text_color(rgb(TEXT)))
            .when(!is_active, |cross| {
                cross
                    .invisible()
                    .group_hover(group, |style| style.visible())
            })
            .child("×")
            // the tab is not to be shown first
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |tabs, _, window, cx| tabs.close(index, window, cx)));
        body.w(px(180.))
            .when(tab.by == Opener::Agent, |body| {
                // drawn by us and not a part of the title: a program cannot
                // give itself this mark
                body.child(div().flex_none().text_color(rgb(MAUVE)).child("◆"))
            })
            .when(tab.calls, |body| body.child(dot(YELLOW)))
            .child(name)
            .child(cross)
            .on_mouse_up(
                MouseButton::Middle,
                cx.listener(move |tabs, _, window, cx| tabs.close(index, window, cx)),
            )
            .on_drag(Dragged { tab: id, title }, |dragged, _, _, cx| {
                let (tab, title) = (dragged.tab, dragged.title.clone());
                cx.new(|_| Dragged { tab, title })
            })
            .drag_over::<Dragged>(|style, _, _, _| style.bg(rgb(RAISED)))
            .on_drop(cx.listener(move |tabs, dragged: &Dragged, window, cx| {
                if let Some(from) = tabs.find(dragged.tab) {
                    tabs.strip.put(from, index);
                    tabs.show(tabs.strip.active(), window, cx);
                }
            }))
    }

    fn render_bar(&self, height: Pixels, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let mut tabs = vec![];
        for (index, tab) in self.strip.iter().enumerate() {
            tabs.push(self.render_tab(index, tab, cx));
        }
        let row = div()
            .id("tabs")
            .flex()
            .h_full()
            .min_w_0()
            .overflow_x_scroll()
            .track_scroll(&self.scroll)
            .children(tabs);
        let plus = div()
            .id("open")
            .flex_none()
            .px_3()
            .h_full()
            .flex()
            .items_center()
            .cursor_pointer()
            .text_color(rgb(QUIET))
            .hover(|style| style.bg(rgb(RAISED)).text_color(rgb(TEXT)))
            .child("+")
            .on_click(cx.listener(|tabs, _, window, cx| tabs.open(window, cx)));
        div()
            .flex()
            .flex_none()
            .h(height)
            .w_full()
            .bg(rgb(BAR))
            .text_size(px(13.))
            .child(row)
            .child(plus)
    }
}

impl Tab {
    fn title(&self, cx: &App) -> String {
        let Tab::Session(tab) = self else {
            return "Videops".into();
        };
        let title = tab.view.read(cx).title();
        if title.trim().is_empty() {
            tab.program.clone()
        } else {
            title
        }
    }
}

/// Sessions nobody looks at come back with a new window. With a program of its
/// own, or when there is none, one more is started.
async fn begin(
    link: Arc<Link>,
    open: Option<Open>,
    own: bool,
) -> Result<(Arc<Link>, Vec<SessionInfo>), String> {
    let known = link.sessions().await?;
    let mut lonely: Vec<_> = known.into_iter().filter(|s| s.windows == 0).collect();
    if own || lonely.is_empty() {
        let open = open.ok_or("окно слишком маленькое для терминала")?;
        lonely = start(&link, open).await?.into_iter().collect();
    }
    Ok((link, lonely))
}

/// None: the program has ended already.
async fn start(link: &Link, open: Open) -> Result<Option<SessionInfo>, String> {
    let number = link.start(open).await?;
    let known = link.sessions().await?;
    Ok(known.into_iter().find(|info| info.session == number))
}

/// This very program is the daemon too when it is told so: a daemon that is
/// started here is always of the same build.
fn join() -> io::Result<Arc<Link>> {
    let mut daemon = Command::new(std::env::current_exe()?);
    daemon.arg0("omnid").arg("--daemon");
    Link::open(&place::directory()?, daemon)
}

fn refusal(e: &io::Error) -> String {
    if e.kind() != ErrorKind::InvalidData {
        return format!("Нет связи с демоном omnid: {e}.");
    }
    let end = match place::directory().and_then(|d| place::holder(&d)) {
        Ok(pid) => format!("командой: kill {pid}"),
        Err(_) => "сами".into(),
    };
    format!(
        "Работает демон omnid другой версии ({e}). Пока он держит сессии, новая версия \
         к ним подключиться не может. Сохраните в них работу и завершите его {end}"
    )
}

impl Render for Tabs {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // whole pixels of the screen, else the terminal below would be blurred
        let scale = window.scale_factor();
        let height = px((32. * scale).round() / scale);
        let tabs = cx.entity();
        let measure = canvas(
            move |bounds, window, cx| {
                tabs.update(cx, |tabs, cx| tabs.measured(bounds, window, cx));
            },
            |_, (), _, _| {},
        );
        let page = match self.strip.get(self.strip.active()) {
            Some(Tab::Session(tab)) => Some(tab.view.clone().into_any_element()),
            Some(Tab::Agent) => Some(
                div()
                    .p_8()
                    .text_color(rgb(QUIET))
                    .child("Здесь будет агент Videops. Его пока нет.")
                    .into_any_element(),
            ),
            None => None,
        };
        let bar = self.render_bar(height, cx);
        let over = self.over.as_ref().map(|over| self.render_over(over, cx));
        let area = div()
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .child(measure.absolute().size_full())
            .children(page)
            .children(over);
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(BASE))
            // else a click on the bar would take the keys from the terminal
            .when(self.active().is_none() || self.over.is_some(), |window| {
                window
                    .track_focus(&self.focus)
                    .on_key_down(cx.listener(Self::key_down))
            })
            .child(bar)
            .child(area)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use omni_term::keys::Latin;

    #[test]
    fn the_shortcuts_work_in_every_language() {
        // the key of T in a Russian layout
        let russian = KeyEvent {
            latin: Some(Latin {
                plain: 't',
                shifted: 'T',
            }),
            ..KeyEvent::new(Key::Char('е'), Modifiers::CONTROL_SHIFT)
        };
        assert_eq!(Wish::of(&russian), Some(Wish::Open));
        let tab = |held| Wish::of(&KeyEvent::new(Key::Tab, held));
        assert_eq!(tab(Modifiers::CONTROL), Some(Wish::Neighbour(1)));
        assert_eq!(tab(Modifiers::CONTROL_SHIFT), Some(Wish::Neighbour(-1)));
        // programs have these
        assert_eq!((tab(Modifiers::NONE), tab(Modifiers::SHIFT)), (None, None));
        let plain = KeyEvent::new(Key::Char('t'), Modifiers::CONTROL);
        assert_eq!(Wish::of(&plain), None);
        let third = KeyEvent::new(Key::Char('3'), Modifiers::CONTROL_SHIFT);
        assert_eq!(Wish::of(&third), Some(Wish::Show(2)));
    }
}
