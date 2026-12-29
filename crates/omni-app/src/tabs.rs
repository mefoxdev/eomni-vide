//! The window: the sessions of the daemon, each in a tab.

use crate::frames::FrameLog;
use crate::paint::Painter;
use crate::theme::{BASE, TEXT, theme};
use crate::view::{TerminalEvent, TerminalView};
use gpui::{
    App, Bounds, Context, Entity, Pixels, Subscription, Window, canvas, div, prelude::*, rgb,
};
use omni_daemon::client::{Link, Session};
use omni_daemon::place;
use omni_proto::{Open, SessionInfo};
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
    tabs: Vec<Tab>,
    active: usize,
    /// The place for a terminal, once it is known.
    area: Option<Bounds<Pixels>>,
    /// Why there is nothing to show.
    trouble: Option<String>,
    /// For the first terminal of the window.
    frames: Option<FrameLog>,
}

struct Tab {
    view: Entity<TerminalView>,
    _events: Subscription,
}

impl Tabs {
    pub fn new(
        painter: Painter,
        history: u32,
        program: Option<Vec<String>>,
        frames: Option<FrameLog>,
    ) -> Tabs {
        Tabs {
            painter: Rc::new(RefCell::new(painter)),
            history,
            program,
            link: None,
            tabs: vec![],
            active: 0,
            area: None,
            trouble: None,
            frames,
        }
    }

    /// Joins the daemon as soon as the size of a terminal is known: a program
    /// is to see the right one from the beginning.
    fn measured(&mut self, area: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        if self.area.replace(area).is_some() || !self.tabs.is_empty() {
            return;
        }
        let program = self.program.take();
        let first = self.open_request(program, window);
        let own = first.as_ref().is_some_and(|open| open.program.is_some());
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
                    for session in sessions {
                        tabs.attach(session, window, cx);
                    }
                }
                Err(e) => tabs.fail(e, cx),
            });
        })
        .detach();
    }

    fn open_request(&self, program: Option<Vec<String>>, window: &Window) -> Option<Open> {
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
        self.add(session, window, cx);
    }

    pub fn add(&mut self, session: Session, window: &mut Window, cx: &mut Context<Self>) {
        let painter = self.painter.clone();
        let view = cx.new(|cx| TerminalView::new(session, painter, window, cx));
        if let Some(frames) = self.frames.take() {
            view.update(cx, |view, _| view.frames = Some(frames));
        }
        let events = cx.subscribe_in(&view, window, |tabs, view, event, window, cx| {
            tabs.heard(view, event, window, cx);
        });
        self.tabs.push(Tab {
            view,
            _events: events,
        });
        self.show(self.tabs.len() - 1, window, cx);
    }

    fn show(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.active = index;
        if let Some(tab) = self.tabs.get(index) {
            tab.view
                .clone()
                .update(cx, |view, cx| view.focus(window, cx));
        }
        cx.notify();
    }

    fn heard(
        &mut self,
        view: &Entity<TerminalView>,
        event: &TerminalEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(index) = self.tabs.iter().position(|tab| tab.view == *view) else {
            return;
        };
        match event {
            TerminalEvent::Ended => self.remove(index, window, cx),
            TerminalEvent::Title | TerminalEvent::Bell => cx.notify(),
        }
    }

    fn remove(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.save_frames(cx);
        self.tabs.remove(index);
        if self.link.as_ref().is_some_and(|link| link.is_over()) {
            self.fail(
                "Демон omnid завершился, и сессии пропали вместе с ним.".into(),
                cx,
            );
        } else if self.tabs.is_empty() {
            cx.quit();
        } else {
            let next = self.active - usize::from(index < self.active);
            self.show(next.min(self.tabs.len() - 1), window, cx);
        }
    }

    fn fail(&mut self, why: String, cx: &mut Context<Self>) {
        eprintln!("omni: {why}");
        self.trouble = Some(why);
        cx.notify();
    }

    pub fn save_frames(&self, cx: &App) {
        for tab in &self.tabs {
            if let Some(frames) = &tab.view.read(cx).frames {
                frames.save();
            }
        }
    }

    pub fn active(&self) -> Option<&Entity<TerminalView>> {
        self.tabs.get(self.active).map(|tab| &tab.view)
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
        let open = open.ok_or("the window is too small for a terminal")?;
        let number = link.start(open).await?;
        let known = link.sessions().await?;
        // it can be over already: then there is nothing to show
        lonely = known.into_iter().filter(|s| s.session == number).collect();
    }
    Ok((link, lonely))
}

/// This very program is the daemon too when it is told so: the two sides are
/// always of one build.
fn join() -> io::Result<Arc<Link>> {
    let mut daemon = Command::new(std::env::current_exe()?);
    daemon.arg0("omnid").arg("--daemon");
    Link::open(&place::directory()?, daemon)
}

fn refusal(e: &io::Error) -> String {
    if e.kind() != ErrorKind::InvalidData {
        return format!("Нет связи с демоном omnid: {e}");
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
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tabs = cx.entity();
        let area = div().flex_1().min_h_0().w_full().relative();
        let area = match (&self.trouble, self.active()) {
            (Some(why), _) => area.p_8().text_color(rgb(TEXT)).child(why.clone()),
            (None, Some(view)) => area.child(view.clone()),
            // nothing yet
            (None, None) => area.child(
                canvas(
                    move |bounds, window, cx| {
                        tabs.update(cx, |tabs, cx| tabs.measured(bounds, window, cx));
                    },
                    |_, (), _, _| {},
                )
                .size_full(),
            ),
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(BASE))
            .child(area)
    }
}
