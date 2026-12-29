//! How the desk looks, and what is under the mouse. Nothing is decided here.

use crate::desk::{Command, Desk, Over, Question, Target};
use crate::frame::Frame;
use crate::page::{AGENT, Page};
use crate::panes::Way;
use omni_term::terminal::CursorShape;
use omni_tui::screen::Cursor;
use omni_tui::widgets::{self, CHOSEN, Item, Line, PLAIN, QUIET, RAISED, TITLE};
use omni_tui::{Buffer, Color, Modifier, Position, Rect, Style};

/// What was drawn, and where.
#[derive(Default)]
pub struct Places {
    targets: Vec<(Rect, Target)>,
    /// The last whole picture of each terminal, by the number of its session.
    pictures: Vec<Picture>,
}

struct Picture {
    session: u64,
    cells: Buffer,
    cursor: Option<Cursor>,
}

/// The line round the pane that has the keys.
const LIT: Style = Style::new().fg(Color::Green);
/// The other lines. Faint and not dark grey, which some themes have for the
/// window itself.
const FAINT: Style = QUIET.add_modifier(Modifier::DIM);

impl Places {
    /// What was drawn last lies on top.
    pub fn at(&self, place: Position) -> Target {
        let hit = |(area, _): &&(Rect, Target)| area.contains(place);
        let target = self.targets.iter().rev().find(hit);
        target.map_or(Target::Nothing, |(_, target)| *target)
    }

    fn put(&mut self, area: Rect, target: Target) {
        self.targets.push((area, target));
    }
}

/// Where questions and texts are to lie: the bar of tabs stays free.
fn below_the_bar(screen: Rect) -> Rect {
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
    let page = below_the_bar(buffer.area);
    let frame = desk.frame();
    places.targets.clear();
    draw_bar(desk, mode, buffer, frame.bar, places);
    let cursor = draw_panes(desk, buffer, places);
    if let Some(area) = frame.agent {
        places.put(area, Target::Agent);
        draw_agent(desk, buffer, area);
    }
    draw_borders(desk, frame, buffer, places);
    draw_notice(desk, buffer, page);
    match &desk.over {
        Some(Over::Menu(line)) => draw_menu(desk, *line, buffer, page, places),
        Some(Over::Question(question)) => draw_question(question, buffer, page, places),
        Some(Over::Line(line)) => return draw_line(line, buffer, page),
        Some(Over::Sizes) => {
            let text = "Стрелки двигают границу панели, Enter — готово";
            draw_foot(buffer, page, text);
        }
        None => return cursor,
    }
    None
}

fn draw_panes(desk: &mut Desk, buffer: &mut Buffer, places: &mut Places) -> Option<Cursor> {
    let areas = desk.areas();
    let active = desk.tab().map_or(0, |tab| tab.active());
    let is_alone = areas.len() == 1;
    for (pane, area) in areas.iter().enumerate() {
        places.put(*area, Target::Pane(pane));
    }
    if let (Some(Page::Sessions), Some(area)) =
        (desk.tab().and_then(|tab| tab.get(0)), areas.first())
    {
        let has_keys = !desk.is_in_agent();
        draw_sessions(desk, has_keys, buffer, *area, places);
    }
    let mut cursor = None;
    let mut before = std::mem::take(&mut places.pictures);
    for (pane, page) in desk.visible() {
        let area = areas[pane];
        let last = before.iter().position(|last| last.session == page.number);
        let last = last.map(|index| before.swap_remove(index));
        // a program that is in the middle of its picture is shown with the last
        // one: what is beside it does not wait
        let last = last.filter(|last| last.cells.area == area && page.is_held().is_some());
        let seen = match &last {
            Some(last) => {
                paste(&last.cells, buffer, area);
                last.cursor
            }
            None => page.show(|terminal, viewer, reversed| {
                widgets::terminal(terminal, viewer, reversed, buffer, area)
            }),
        };
        // one that is alone is not drawn at all until its picture is whole
        if !is_alone {
            places.pictures.push(last.unwrap_or_else(|| {
                let mut cells = Buffer::empty(area);
                paste(buffer, &mut cells, area);
                Picture {
                    session: page.number,
                    cells,
                    cursor: seen,
                }
            }));
        }
        if pane == active {
            cursor = seen;
        }
    }
    cursor.filter(|_| !desk.is_in_agent())
}

fn draw_borders(desk: &Desk, frame: Frame, buffer: &mut Buffer, places: &mut Places) {
    let borders = desk.borders();
    let agents = frame.line.map(|area| crate::panes::Line {
        area,
        way: Way::Across,
    });
    let all = || borders.iter().chain(&agents);
    let line = |line: &crate::panes::Line| Line {
        area: line.area,
        is_upright: line.way == Way::Across,
    };
    let lines: Vec<Line> = all().map(line).collect();
    // the place of who has the keys, and whether it is before the line when
    // there is one line only
    let active = desk.tab().map_or(0, |tab| tab.active());
    let (own, is_first) = match frame.agent.filter(|_| desk.is_in_agent()) {
        Some(area) => (area, true),
        None => {
            let own = desk.areas().get(active).copied();
            (own.unwrap_or_default(), active == 0 && agents.is_none())
        }
    };
    widgets::lines(buffer, &lines, |place| {
        let is_next = |place: u16, from: u16, to: u16| place + 1 >= from && place <= to;
        let is_near = is_next(place.x, own.x, own.right()) && is_next(place.y, own.y, own.bottom());
        // the line between two is next to both: each has its half of it
        let half = match lines.as_slice() {
            [Line { area, is_upright }] => {
                let is_first_half = if *is_upright {
                    place.y < area.y + area.height.div_ceil(2)
                } else {
                    place.x < area.x + area.width.div_ceil(2)
                };
                is_first_half == is_first
            }
            _ => true,
        };
        if is_near && half { LIT } else { FAINT }
    });
    for (line, border) in borders.iter().enumerate() {
        places.put(border.area, Target::Border(line));
    }
    if let Some(line) = agents {
        places.put(line.area, Target::AgentBorder);
    }
}

fn paste(from: &Buffer, to: &mut Buffer, area: Rect) {
    for place in area.positions() {
        to[place] = from[place].clone();
    }
}

fn draw_agent(desk: &Desk, buffer: &mut Buffer, area: Rect) {
    let area = inset(area);
    let menu = desk.settings.menu.name();
    let hint = Command::Agent.hint();
    let way = match desk.swap_hint() {
        Some(_) => format!("Вкладки с терминалами открывает {hint}, обратно тоже {hint}."),
        None => format!("Перейти сюда и обратно: {hint}."),
    };
    let version = desk.agent_version();
    let version = version.map_or(String::new(), |version| format!("{version} "));
    let texts = [
        (AGENT.into(), TITLE),
        (
            format!("{AGENT} {version}установлен, но этот omni ещё не умеет его запускать."),
            PLAIN,
        ),
        (way, QUIET),
        (
            format!("Терминалы рядом: {menu}, затем T — один или V — два."),
            QUIET,
        ),
        (format!("Скрыть: {menu}, затем A."), QUIET),
    ];
    let lines = texts.into_iter().flat_map(|(text, style)| {
        let lines = widgets::wrap(&text, usize::from(area.width));
        lines.into_iter().map(move |line| (line, style))
    });
    for (y, (line, style)) in (area.y..area.bottom()).zip(lines) {
        widgets::text(buffer, area.x, y, area.width, &line, style);
    }
}

fn draw_notice(desk: &Desk, buffer: &mut Buffer, page: Rect) {
    // the list has a place of its own for it
    let has_place = matches!(desk.active(), Some(Page::Sessions));
    let Some(notice) = desk.notice.as_ref().filter(|_| !has_place) else {
        return;
    };
    let lines = widgets::wrap(notice, usize::from(page.width.saturating_sub(4)));
    let within = widgets::field(buffer, page, page.width, lines.len() as u16);
    for (y, line) in (within.y..within.bottom()).zip(&lines) {
        widgets::text(buffer, within.x, y, within.width, line, RAISED);
    }
}

/// A line at the bottom, over what is there.
fn draw_foot(buffer: &mut Buffer, page: Rect, text: &str) -> Rect {
    let y = page.bottom().saturating_sub(1);
    let line = Rect::new(page.x, y, page.width, 1).intersection(page);
    for place in line.positions() {
        buffer[place].reset();
    }
    buffer.set_style(line, RAISED);
    let room = line.width.saturating_sub(2);
    widgets::text(buffer, line.x + 1, line.y, room, text, RAISED);
    line
}

/// The command as it is typed. Gives the cursor.
fn draw_line(line: &str, buffer: &mut Buffer, page: Rect) -> Option<Cursor> {
    let room = usize::from(page.width.saturating_sub(4));
    let count = line.chars().count();
    let end: String = line.chars().skip(count.saturating_sub(room)).collect();
    let hint = "term, term --vdouble, term --hdouble";
    let text = match line {
        "" => format!(":  {hint}"),
        _ => format!(":{end}"),
    };
    let area = draw_foot(buffer, page, &text);
    let x = area.x + 2 + count.min(room) as u16;
    let place = Position::new(x, area.y);
    area.contains(place).then_some((place, CursorShape::Beam))
}

fn inset(area: Rect) -> Rect {
    Rect::new(
        area.x + 2.min(area.width),
        area.y + 1.min(area.height),
        area.width.saturating_sub(4),
        area.height.saturating_sub(2),
    )
}

fn draw_bar(desk: &Desk, mode: &str, buffer: &mut Buffer, bar: Rect, places: &mut Places) {
    let menu = format!(" {} меню ", desk.settings.menu.name());
    let mode = if mode.is_empty() {
        String::new()
    } else {
        format!(" {mode} ")
    };
    let width = |text: &str| text.chars().count() as u16;
    buffer.set_style(bar, RAISED);
    let items: Vec<Item> = desk
        .strip
        .iter()
        .enumerate()
        .map(|(index, panes)| {
            // drawn by omni and not a part of the title: a program cannot give
            // itself this mark
            let is_agents = panes.iter().any(|page| match page {
                Page::Sessions => false,
                Page::Terminal(page) => desk.is_agents(page.number),
            });
            let calls = |page: &Page| matches!(page, Page::Terminal(page) if page.calls);
            let title = panes.get(panes.active()).map_or(String::new(), Page::title);
            Item {
                // the menu shows a tab by its number
                title: match index {
                    0..9 => format!("{} {title}", index + 1),
                    _ => title,
                },
                mark: if panes.iter().any(calls) {
                    Some(('●', Color::Yellow))
                } else {
                    is_agents.then_some(('◆', Color::Magenta))
                },
                has_cross: !desk.strip.is_pinned(index),
            }
        })
        .collect();
    let swap = desk
        .swap_hint()
        .map_or(String::new(), |hint| format!(" {hint} "));
    // the tabs matter more than what is after them, but not more than how the
    // terminals are found in a small window
    let mut right = bar.right();
    for (text, target, least) in [
        (swap.as_str(), Target::Swap, width(&swap)),
        (menu.as_str(), Target::Menu, 40),
        (mode.as_str(), Target::Nothing, 55),
    ] {
        if right - bar.x >= least && !text.is_empty() {
            right -= width(text);
            let style = match target {
                Target::Swap => RAISED.add_modifier(Modifier::BOLD),
                _ => RAISED,
            };
            widgets::text(buffer, right, bar.y, width(text), text, style);
            places.put(Rect::new(right, bar.y, width(text), 1), target);
        }
    }
    let plus = 3;
    let room = Rect {
        width: right.saturating_sub(bar.x + plus),
        ..bar
    };
    let (tabs, end) = widgets::bar(buffer, room, &items, desk.strip.active());
    for tab in &tabs {
        // the agent lies over this one
        if desk.frame().is_covered() {
            buffer.set_style(tab.area, RAISED.remove_modifier(Modifier::BOLD));
        }
        places.put(tab.area, Target::Tab(tab.index));
        if let Some(cross) = tab.cross {
            places.put(Rect::new(cross, bar.y, 1, 1), Target::Cross(tab.index));
        }
    }
    if end + plus <= right {
        widgets::text(buffer, end, bar.y, plus, " + ", RAISED);
        places.put(Rect::new(end, bar.y, plus, 1), Target::Open);
    }
}

fn draw_sessions(
    desk: &Desk,
    has_keys: bool,
    buffer: &mut Buffer,
    page: Rect,
    places: &mut Places,
) {
    let area = inset(page);
    let help = format!(
        "Enter — открыть, N — новая сессия, X — завершить, Q — выйти, {} — всё остальное",
        desk.settings.menu.name()
    );
    let mut foot = widgets::wrap(&help, usize::from(area.width));
    let help_lines = foot.len();
    if let Some(notice) = desk.notice.as_ref().filter(|_| has_keys) {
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
        let is_chosen = chosen == Some(index);
        let style = match (is_chosen, has_keys) {
            (true, true) => CHOSEN,
            // Enter would not open it now
            (true, false) => TITLE,
            _ => PLAIN,
        };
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
        let quiet = if is_chosen { style } else { QUIET };
        widgets::text(buffer, from, y, note_width, &note, quiet);
    }
    let start = area.bottom().saturating_sub(foot.len() as u16);
    for (y, (index, line)) in (start..area.bottom()).zip(foot.iter().enumerate()) {
        let style = if index < help_lines { QUIET } else { PLAIN };
        widgets::text(buffer, area.x, y, area.width, line, style);
    }
}

fn draw_menu(desk: &Desk, chosen: usize, buffer: &mut Buffer, page: Rect, places: &mut Places) {
    let commands = desk.commands();
    let width = |text: &str| text.chars().count() as u16;
    let names = commands.iter().map(|c| width(&desk.name(*c))).max();
    let names = names.unwrap_or(0);
    let hints = Command::ALL.map(|c| width(c.hint())).into_iter().max();
    let menu = desk.settings.menu.name();
    let foot = format!("1–9 — вкладка по номеру, ещё раз {menu} — отдать её программе");
    let wanted = (4 + names + 3 + hints.unwrap_or(0)).max(width(&foot));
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
        let name = desk.name(*command);
        widgets::text(buffer, line.x + 4, y, room, &name, style);
        let key = command.hint();
        let from = line.right().saturating_sub(width(key) + 1);
        if from > line.x + 4 + width(&name) {
            widgets::text(buffer, from, y, width(key), key, style);
        }
    }
    if usize::from(within.height) > rows + 1 {
        let y = within.bottom() - 1;
        widgets::text(buffer, within.x, y, within.width, &foot, RAISED);
    }
}

fn draw_question(question: &Question, buffer: &mut Buffer, page: Rect, places: &mut Places) {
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
