//! How the desk looks, and what is under the mouse. Nothing is decided here.

use crate::desk::{Command, Desk, Target};
use crate::page::Page;
use omni_term::viewer::Point;
use omni_tui::screen::Cursor;
use omni_tui::widgets::{self, CHOSEN, Item, PLAIN, QUIET, RAISED, TITLE};
use omni_tui::{Buffer, Color, Position, Rect};

/// Where things were drawn.
#[derive(Default)]
pub struct Places {
    page: Rect,
    targets: Vec<(Rect, Target)>,
}

impl Places {
    /// What was drawn last lies on top.
    pub fn at(&self, x: u16, y: u16) -> (Target, Point) {
        let place = Position::new(x, y);
        let hit = |(area, _): &&(Rect, Target)| area.contains(place);
        let target = self.targets.iter().rev().find(hit);
        let point = Point {
            x: f64::from(x) - f64::from(self.page.x) + 0.5,
            y: f64::from(y) - f64::from(self.page.y) + 0.5,
        };
        (target.map_or(Target::Nothing, |(_, target)| *target), point)
    }

    fn put(&mut self, area: Rect, target: Target) {
        self.targets.push((area, target));
    }
}

/// The part of the screen that a page has.
pub fn page_area(screen: Rect) -> Rect {
    Rect {
        y: screen.y + 1.min(screen.height),
        height: screen.height.saturating_sub(1),
        ..screen
    }
}

/// `mode`: said at the end of the bar when it is not the usual one.
pub fn draw(
    desk: &mut Desk,
    mode: &str,
    buffer: &mut Buffer,
    places: &mut Places,
) -> Option<Cursor> {
    let screen = buffer.area;
    let page = page_area(screen);
    *places = Places {
        page,
        targets: vec![],
    };
    draw_bar(desk, mode, buffer, screen, places);
    let is_covered = desk.menu.is_some() || desk.question.is_some();
    let mut cursor = None;
    match desk.active() {
        Some(Page::Terminal(_)) => {
            places.put(page, Target::Page);
            if let Some(terminal) = desk.active_terminal() {
                cursor = terminal.show(|terminal, viewer, reversed| {
                    widgets::terminal(terminal, viewer, reversed, buffer, page)
                });
            }
        }
        Some(Page::Sessions) => draw_sessions(desk, buffer, page, places),
        Some(Page::Videops) => {
            let area = inset(page);
            let text = [
                ("Videops", TITLE),
                ("Здесь будет агент. Его пока нет.", PLAIN),
                ("Скрыть вкладку: F12, затем V.", QUIET),
            ];
            for (y, (line, style)) in (area.y..area.bottom()).zip(text) {
                widgets::text(buffer, area.x, y, area.width, line, style);
            }
        }
        None => {}
    }
    if let (Some(notice), false) = (&desk.notice, matches!(desk.active(), Some(Page::Sessions))) {
        let lines = widgets::wrap(notice, usize::from(page.width.saturating_sub(4)));
        let within = widgets::field(buffer, page, page.width, lines.len() as u16);
        for (y, line) in (within.y..within.bottom()).zip(&lines) {
            widgets::text(buffer, within.x, y, within.width, line, RAISED);
        }
    }
    draw_menu(desk, buffer, page, places);
    draw_question(desk, buffer, page, places);
    cursor.filter(|_| !is_covered)
}

fn inset(area: Rect) -> Rect {
    Rect::new(
        area.x + 2.min(area.width),
        area.y + 1.min(area.height),
        area.width.saturating_sub(4),
        area.height.saturating_sub(2),
    )
}

fn draw_bar(desk: &Desk, mode: &str, buffer: &mut Buffer, screen: Rect, places: &mut Places) {
    let menu = " F12 меню ";
    let mode = if mode.is_empty() {
        String::new()
    } else {
        format!(" {mode} ")
    };
    let width = |text: &str| text.chars().count() as u16;
    let bar = Rect {
        height: 1.min(screen.height),
        ..screen
    };
    buffer.set_style(bar, RAISED);
    let items: Vec<Item> = desk
        .strip
        .iter()
        .enumerate()
        .map(|(index, page)| Item {
            title: page.title(),
            mark: match page {
                Page::Videops => Some(('◆', Color::Magenta)),
                // drawn by omni and not a part of the title: a program cannot
                // give itself this mark
                Page::Terminal(page) if desk.is_agents(page.number) => Some(('◆', Color::Magenta)),
                Page::Terminal(page) if page.calls => Some(('●', Color::Yellow)),
                _ => None,
            },
            has_cross: !desk.strip.is_pinned(index),
        })
        .collect();
    // the tabs matter more than what is after them
    let mut right = bar.right();
    for (text, target, least) in [
        (menu, Target::Menu, 40),
        (mode.as_str(), Target::Nothing, 70),
    ] {
        if bar.width >= least && !text.is_empty() {
            right -= width(text);
            widgets::text(buffer, right, bar.y, width(text), text, RAISED);
            places.put(Rect::new(right, bar.y, width(text), 1), target);
        }
    }
    let plus = 3;
    let room = Rect {
        width: right.saturating_sub(bar.x + plus),
        ..bar
    };
    let tabs = widgets::bar(buffer, room, &items, desk.strip.active());
    for tab in &tabs {
        places.put(tab.area, Target::Tab(tab.index));
        if let Some(cross) = tab.cross {
            places.put(Rect::new(cross, bar.y, 1, 1), Target::Cross(tab.index));
        }
    }
    let end = tabs.last().map_or(bar.x, |tab| tab.area.right());
    if end + plus <= right {
        widgets::text(buffer, end, bar.y, plus, " + ", RAISED);
        places.put(Rect::new(end, bar.y, plus, 1), Target::Open);
    }
}

fn draw_sessions(desk: &Desk, buffer: &mut Buffer, page: Rect, places: &mut Places) {
    let area = inset(page);
    let help = "Enter — открыть, N — новая сессия, X — завершить, Q — выйти, F12 — всё остальное";
    let mut foot = widgets::wrap(help, usize::from(area.width));
    let help_lines = foot.len();
    if let Some(notice) = &desk.notice {
        foot.push(String::new());
        foot.extend(widgets::wrap(notice, usize::from(area.width)));
    }
    let rows = usize::from(area.height).saturating_sub(foot.len() + 1);
    if desk.sessions.is_empty() {
        let text = "Сессий нет. Нажмите N, чтобы открыть новую.";
        widgets::text(buffer, area.x, area.y, area.width, text, PLAIN);
    }
    let chosen = desk.chosen_row();
    let first = widgets::first_seen(chosen.unwrap_or(0), desk.sessions.len(), rows);
    let numbers = desk.sessions.iter().map(|s| s.session.to_string().len());
    let first_width = numbers.max().unwrap_or(1) as u16;
    let seen = desk.sessions.iter().enumerate().skip(first).take(rows);
    for (y, (index, info)) in (area.y..).zip(seen) {
        let line = Rect::new(area.x, y, area.width, 1);
        let style = if chosen == Some(index) { CHOSEN } else { PLAIN };
        buffer.set_style(line, style);
        places.put(line, Target::Row(index));
        let number = format!("{:>1$}", info.session, usize::from(first_width));
        widgets::text(
            buffer,
            line.x + 1,
            y,
            line.width.saturating_sub(1),
            &number,
            style,
        );
        let x = line.x + first_width + 3;
        let left = line.right().saturating_sub(x + 1);
        let note = desk.session_note(info);
        let note_width = (note.chars().count() as u16).min(left / 2);
        let title = widgets::fit(
            Desk::session_title(info),
            usize::from(left.saturating_sub(note_width + 2)),
        );
        widgets::text(buffer, x, y, left, &title, style);
        let from = line.right().saturating_sub(note_width + 1);
        let note = widgets::fit(&note, usize::from(note_width));
        let quiet = if chosen == Some(index) { style } else { QUIET };
        widgets::text(buffer, from, y, note_width, &note, quiet);
    }
    let start = area.bottom().saturating_sub(foot.len() as u16);
    for (y, (index, line)) in (start..area.bottom()).zip(foot.iter().enumerate()) {
        let style = if index < help_lines { QUIET } else { PLAIN };
        widgets::text(buffer, area.x, y, area.width, line, style);
    }
}

fn draw_menu(desk: &Desk, buffer: &mut Buffer, page: Rect, places: &mut Places) {
    let Some(chosen) = desk.menu else { return };
    let commands = desk.commands();
    let width = |text: &str| text.chars().count() as u16;
    let names = commands.iter().map(|c| width(c.name())).max().unwrap_or(0);
    let direct = Command::ALL
        .map(|c| width(c.direct_name()))
        .into_iter()
        .max();
    let direct = direct.unwrap_or(0);
    let foot = "1–9 — вкладка по номеру, F12 — сама клавиша F12";
    let wanted = (4 + names + 3 + direct).max(width(foot));
    let within = widgets::field(buffer, page, wanted, commands.len() as u16 + 2);
    let rows = usize::from(within.height).saturating_sub(2).max(1);
    let first = widgets::first_seen(chosen, commands.len(), rows);
    let seen = commands.iter().enumerate().skip(first).take(rows);
    for (y, (index, command)) in (within.y..within.bottom()).zip(seen) {
        let line = Rect::new(within.x, y, within.width, 1);
        let style = if index == chosen { CHOSEN } else { RAISED };
        buffer.set_style(line, style);
        places.put(line, Target::Line(index));
        let letter = command.letter().to_ascii_uppercase().to_string();
        widgets::text(buffer, line.x + 1, y, 1, &letter, style);
        let room = line.width.saturating_sub(4);
        widgets::text(buffer, line.x + 4, y, room, command.name(), style);
        let key = command.direct_name();
        let from = line.right().saturating_sub(width(key) + 1);
        if from > line.x + 4 + width(command.name()) {
            widgets::text(buffer, from, y, width(key), key, style);
        }
    }
    if usize::from(within.height) > rows + 1 {
        let y = within.bottom() - 1;
        widgets::text(buffer, within.x, y, within.width, foot, RAISED);
    }
}

fn draw_question(desk: &Desk, buffer: &mut Buffer, page: Rect, places: &mut Places) {
    let Some(question) = &desk.question else {
        return;
    };
    let width = 60.min(page.width.saturating_sub(4));
    let lines = widgets::wrap(&question.text, usize::from(width));
    let within = widgets::field(buffer, page, width, lines.len() as u16 + 2);
    for (y, line) in (within.y..within.bottom()).zip(&lines) {
        widgets::text(buffer, within.x, y, within.width, line, RAISED);
    }
    let y = within.bottom().saturating_sub(1);
    let mut x = within.x;
    for (name, key, yes) in [(question.yes, "Enter", true), (question.no, "Esc", false)] {
        let text = format!(" {name} ({key}) ");
        let style = if yes { CHOSEN } else { PLAIN };
        let room = within.right().saturating_sub(x);
        let width = widgets::text(buffer, x, y, room, &text, style);
        places.put(Rect::new(x, y, width, 1), Target::Answer(yes));
        x += width + 2;
    }
}
