//! What things look like. Colours come from the palette of the terminal, so
//! they suit any theme. Nothing here knows what it shows.

use crate::screen::{CURLY, Cursor, DASHED, DOTTED, DOUBLE};
use crate::{Buffer, Color, Modifier, Position, Rect, Style};
use omni_term::cell::Glyph;
use omni_term::style::{self, Underline};
use omni_term::terminal::Terminal;
use omni_term::viewer::Viewer;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

pub const PLAIN: Style = Style::new();
pub const QUIET: Style = Style::new().fg(Color::Gray);
pub const TITLE: Style = Style::new().add_modifier(Modifier::BOLD);
/// The bar of tabs, and what lies over a page.
pub const RAISED: Style = Style::new().bg(Color::Black).fg(Color::Gray);
/// What Enter would take.
pub const CHOSEN: Style = Style::new().add_modifier(Modifier::REVERSED);

/// Writes a line that is no longer than it may be. Gives its width.
pub fn text(buffer: &mut Buffer, x: u16, y: u16, width: u16, text: &str, style: Style) -> u16 {
    if width == 0 || y >= buffer.area.bottom() {
        return 0;
    }
    let (end, _) = buffer.set_stringn(x, y, text, usize::from(width), style);
    end - x
}

/// The text, with its middle left out if it is too long: titles differ at
/// both ends.
pub fn fit(text: &str, width: usize) -> String {
    if text.width() <= width {
        return text.into();
    }
    let room = width.saturating_sub(1);
    let take = |chars: &mut dyn Iterator<Item = char>, room: usize| {
        let mut left = room;
        let mut taken = vec![];
        for c in chars {
            let Some(rest) = left.checked_sub(c.width().unwrap_or(0)) else {
                break;
            };
            left = rest;
            taken.push(c);
        }
        taken
    };
    let start: String = take(&mut text.chars(), room.div_ceil(2))
        .into_iter()
        .collect();
    let end = take(&mut text.chars().rev(), room - start.width());
    let end: String = end.into_iter().rev().collect();
    if width == 0 {
        String::new()
    } else {
        format!("{start}…{end}")
    }
}

/// Lines of at most this width, broken between words.
pub fn wrap(text: &str, width: usize) -> Vec<String> {
    let mut lines = vec![String::new()];
    for word in text.split_whitespace() {
        let last = lines.last_mut().expect("there is always one");
        if !last.is_empty() && last.width() + 1 + word.width() > width {
            lines.push(fit(word, width));
        } else {
            if !last.is_empty() {
                last.push(' ');
            }
            let room = width.saturating_sub(last.width());
            *last += &fit(word, room);
        }
    }
    lines
}

// ---- tabs ----

pub struct Item {
    pub title: String,
    pub mark: Option<(char, Color)>,
    pub has_cross: bool,
}

/// Where a tab is in the bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Place {
    pub index: usize,
    pub area: Rect,
    /// The column of the cross.
    pub cross: Option<u16>,
}

/// How long a title may be: as much as there is room for, within these.
const LONGEST: usize = 24;
const SHORTEST: usize = 8;

impl Item {
    fn width(&self, longest: usize) -> u16 {
        let title = self.title.width().min(longest) as u16;
        2 + title + 2 * u16::from(self.mark.is_some()) + 2 * u16::from(self.has_cross)
    }
}

/// Which tabs are seen and where. The one that is shown is always among them.
pub fn places(items: &[Item], active: usize, area: Rect) -> Vec<Place> {
    let all = |longest| items.iter().map(move |item| item.width(longest) + 1);
    let mut lengths = (SHORTEST..=LONGEST).rev();
    let longest = lengths.find(|longest| all(*longest).sum::<u16>() <= area.width);
    let longest = longest.unwrap_or(SHORTEST);
    let width = |range: &[Item]| range.iter().map(|i| i.width(longest) + 1).sum::<u16>();
    // no room for a mark that something is left out
    let mark = u16::from(area.width > 8);
    let active = active.min(items.len().saturating_sub(1));
    let first = (0..=active).find(|&first| {
        // one more column says that something is left out
        let more = mark * u16::from(first > 0);
        items
            .get(first..=active)
            .is_some_and(|r| width(r) + more <= area.width)
    });
    let first = first.unwrap_or(active);
    let mut x = area.x + mark * u16::from(first > 0);
    let mut places = vec![];
    for (index, item) in items.iter().enumerate().skip(first) {
        let left = area.right().saturating_sub(x);
        if left == 0 || item.width(longest) > left && index != active {
            break;
        }
        let width = item.width(longest).min(left);
        places.push(Place {
            index,
            area: Rect::new(x, area.y, width, 1),
            cross: item.has_cross.then_some(x + width.saturating_sub(2)),
        });
        x += width + 1;
    }
    places
}

/// Gives the tabs that are seen, and the column after them.
pub fn bar(buffer: &mut Buffer, area: Rect, items: &[Item], active: usize) -> (Vec<Place>, u16) {
    buffer.set_style(area, RAISED);
    let places = places(items, active, area);
    if places
        .first()
        .is_some_and(|place| place.index > 0 && place.area.x > area.x)
    {
        text(buffer, area.x, area.y, 1, "‹", RAISED);
    }
    for place in &places {
        let item = &items[place.index];
        let style = match place.index == active {
            true => TITLE.bg(Color::Reset).fg(Color::Reset),
            false => RAISED,
        };
        let Rect { x, y, width, .. } = place.area;
        buffer.set_style(place.area, style);
        let (mut from, mut room) = (x + 1, width.saturating_sub(2));
        if let Some((mark, color)) = item.mark {
            text(buffer, from, y, room, &mark.to_string(), style.fg(color));
            (from, room) = (from + 2, room.saturating_sub(2));
        }
        if let Some(cross) = place.cross {
            text(buffer, cross, y, 1, "×", style);
            room = room.saturating_sub(2);
        }
        let title = fit(&item.title, usize::from(room));
        text(buffer, from, y, room, &title, style);
    }
    let end = places.last().map_or(area.x, |place| place.area.right());
    let is_all = places
        .last()
        .is_none_or(|last| last.index + 1 == items.len());
    if is_all || end >= area.right() {
        return (places, end);
    }
    text(buffer, end, area.y, 1, "›", RAISED);
    (places, end + 1)
}

// ---- lines ----

/// A thin line between two parts of the screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Line {
    pub area: Rect,
    pub is_upright: bool,
}

/// Draws lines and joins them where they meet. `style` is asked for each cell.
pub fn lines(buffer: &mut Buffer, lines: &[Line], style: impl Fn(Position) -> Style) {
    let is_line = |x: Option<u16>, y: Option<u16>, is_upright: bool| {
        let place = x.zip(y).map(|(x, y)| Position::new(x, y));
        let has = |line: &Line, place| line.is_upright == is_upright && line.area.contains(place);
        place.is_some_and(|place| lines.iter().any(|line| has(line, place)))
    };
    for line in lines {
        for place in line.area.intersection(buffer.area).positions() {
            let Position { x, y } = place;
            // what another line that ends here adds to this one
            let sides = if line.is_upright {
                let left = is_line(x.checked_sub(1), Some(y), false);
                (left, is_line(x.checked_add(1), Some(y), false))
            } else {
                let up = is_line(Some(x), y.checked_sub(1), true);
                (up, is_line(Some(x), y.checked_add(1), true))
            };
            let symbol = match (line.is_upright, sides) {
                (_, (true, true)) => "┼",
                (true, (false, false)) => "│",
                (true, (true, false)) => "┤",
                (true, (false, true)) => "├",
                (false, (false, false)) => "─",
                (false, (true, false)) => "┴",
                (false, (false, true)) => "┬",
            };
            buffer.set_string(x, y, symbol, style(place));
        }
    }
}

// ---- lists and questions ----

/// The first line of a list to be seen, so that the chosen one is.
pub fn first_seen(chosen: usize, count: usize, rows: usize) -> usize {
    let last = count.saturating_sub(rows);
    chosen.saturating_sub(rows / 2).min(last)
}

/// A field in the middle for something that waits for an answer. Gives the
/// place within.
pub fn field(buffer: &mut Buffer, over: Rect, width: u16, height: u16) -> Rect {
    let width = (width + 4).min(over.width);
    let height = (height + 2).min(over.height);
    let area = Rect::new(
        over.x + (over.width - width) / 2,
        over.y + (over.height - height) / 3,
        width,
        height,
    );
    for y in area.top()..area.bottom() {
        for x in area.left()..area.right() {
            buffer[(x, y)].reset();
        }
    }
    buffer.set_style(area, RAISED);
    Rect::new(
        area.x + 2.min(width),
        area.y + 1.min(height),
        width.saturating_sub(4),
        height.saturating_sub(2),
    )
}

// ---- a terminal ----

/// A terminal in a part of the screen. Gives its cursor.
pub fn terminal(
    terminal: &Terminal,
    viewer: &Viewer,
    reversed: bool,
    buffer: &mut Buffer,
    area: Rect,
) -> Option<Cursor> {
    let grid = terminal.grid();
    let top = viewer.top(terminal) as u64;
    let selection = viewer.selection();
    let columns = area.width.min(terminal.size().columns as u16);
    for y in 0..area.height {
        let number = top + u64::from(y);
        let Some(row) = grid.line(number) else { break };
        for x in 0..columns {
            let cell = row.get(usize::from(x));
            let mut look = look(terminal, terminal.style(cell.style), reversed);
            let place = (number, usize::from(x));
            if selection.is_some_and(|(from, to)| (from..=to).contains(&place)) {
                look = look.bg(Color::DarkGray);
            }
            let to = &mut buffer[(area.x + x, area.y + y)];
            to.set_style(look);
            // a wide character covers the cells after it by itself; one that
            // does not fit is left out
            let fits = x + u16::from(cell.part.width()) <= columns;
            if !cell.part.is_first() || !fits {
                continue;
            }
            match cell.glyph {
                Glyph::Empty => {}
                Glyph::Char(c) => _ = to.set_char(c),
                Glyph::Cluster(id) => _ = to.set_symbol(terminal.cluster(id)),
            }
        }
    }
    let at = terminal.cursor();
    let line = (grid.screen_line() + at.y as u64).checked_sub(top)?;
    let is_seen = line < u64::from(area.height) && at.x < usize::from(columns);
    (terminal.modes().show_cursor && is_seen).then(|| {
        let place = Position::new(area.x + at.x as u16, area.y + line as u16);
        (place, terminal.cursor_shape().0)
    })
}

fn look(terminal: &Terminal, style: &style::Style, reversed: bool) -> Style {
    let (now, theme) = (terminal.colors(), terminal.theme());
    let rgb = |c: style::Rgb| Color::Rgb(c.0, c.1, c.2);
    // a colour the program has not changed is that of the terminal around
    let color = |color, now: style::Rgb, usual: style::Rgb| match color {
        style::Color::Rgb(c) => rgb(c),
        style::Color::Indexed(n) => {
            let (now, usual) = (now_of(terminal, n), theme.palette[usize::from(n)]);
            if now == usual {
                Color::Indexed(n)
            } else {
                rgb(now)
            }
        }
        style::Color::Default if now == usual => Color::Reset,
        style::Color::Default => rgb(now),
    };
    let mut modifier = Modifier::empty();
    for (has, this) in [
        (style.bold, Modifier::BOLD),
        (style.faint, Modifier::DIM),
        (style.italic, Modifier::ITALIC),
        (style.blink, Modifier::SLOW_BLINK),
        (style.inverse != reversed, Modifier::REVERSED),
        (style.hidden, Modifier::HIDDEN),
        (style.strike, Modifier::CROSSED_OUT),
    ] {
        modifier.set(this, has);
    }
    modifier |= match style.underline {
        Underline::None => Modifier::empty(),
        Underline::Single => Modifier::UNDERLINED,
        Underline::Double => Modifier::UNDERLINED | DOUBLE,
        Underline::Curly => Modifier::UNDERLINED | CURLY,
        Underline::Dotted => Modifier::UNDERLINED | DOTTED,
        Underline::Dashed => Modifier::UNDERLINED | DASHED,
    };
    let line = match style.underline_color {
        style::Color::Default => Color::Reset,
        other => color(other, now.foreground, theme.foreground),
    };
    Style::new()
        .fg(color(style.foreground, now.foreground, theme.foreground))
        .bg(color(style.background, now.background, theme.background))
        .underline_color(line)
        .add_modifier(modifier)
}

fn now_of(terminal: &Terminal, n: u8) -> style::Rgb {
    terminal.colors().palette[usize::from(n)]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn items(titles: &[&str]) -> Vec<Item> {
        let item = |title: &&str| Item {
            title: title.to_string(),
            mark: None,
            has_cross: true,
        };
        titles.iter().map(item).collect()
    }

    #[test]
    fn a_long_title_keeps_both_ends() {
        assert_eq!(fit("fox@web-1: /var/log/nginx", 15), "fox@web…g/nginx");
        assert_eq!(fit("short", 5), "short");
        assert_eq!(fit("漢字漢字漢字", 6), "漢…字");
        assert_eq!((fit("abc", 1), fit("abc", 0)), ("…".into(), "".into()));
    }

    #[test]
    fn text_is_broken_between_words() {
        assert_eq!(wrap("one two three", 7), ["one two", "three"]);
        assert_eq!(wrap("", 7), [""]);
        assert!(wrap("a verylongword b", 6).iter().all(|l| l.width() <= 6));
    }

    #[test]
    fn the_shown_tab_is_always_seen_and_no_two_overlap() {
        let items = items(&["one", "a longer title", "three", "four four", "five", "six"]);
        for width in 1..90 {
            for active in 0..items.len() {
                let area = Rect::new(2, 0, width, 1);
                let places = places(&items, active, area);
                assert!(places.iter().any(|p| p.index == active), "{width} {active}");
                for pair in places.windows(2) {
                    assert!(pair[0].area.right() < pair[1].area.x);
                    assert_eq!(pair[0].index + 1, pair[1].index);
                }
                let last = places.last().unwrap();
                assert!(last.area.right() <= area.right(), "{width} {active}");
                let mut buffer = Buffer::empty(Rect::new(0, 0, width + 2, 1));
                let (_, end) = bar(&mut buffer, area, &items, active);
                assert!(end <= area.right());
                // what is left out is told on both sides
                let has = |mark| (2..width + 2).any(|x| buffer[(x, 0)].symbol() == mark);
                let is_marked = last.area.right() < area.right();
                assert_eq!(has("›"), last.index + 1 < items.len() && is_marked);
                assert_eq!(has("‹"), places[0].index > 0 && width > 8);
            }
        }
    }

    #[test]
    fn lines_are_joined_where_they_meet() {
        let line = |x, y, width, height, is_upright| Line {
            area: Rect::new(x, y, width, height),
            is_upright,
        };
        // the second is a line one cell long, and still goes down
        let all = [
            line(3, 0, 1, 5, true),
            line(5, 0, 1, 1, true),
            line(4, 1, 4, 1, false),
            line(0, 3, 3, 1, false),
            line(4, 3, 4, 1, false),
            line(6, 2, 1, 1, true),
            line(6, 4, 1, 9, true),
        ];
        let mut buffer = Buffer::empty(Rect::new(0, 0, 8, 5));
        lines(&mut buffer, &all, |_| PLAIN);
        let wanted = ["   │ │  ", "   ├─┴┬─", "   │  │ ", "───┼──┼─", "   │  │ "];
        assert_eq!(buffer, Buffer::with_lines(wanted));
    }

    #[test]
    fn titles_give_way_before_a_tab_does() {
        let items = items(&["fox@web-1: /var/log/nginx"; 4]);
        let seen = |width| {
            let places = places(&items, 0, Rect::new(0, 0, width, 1));
            (places.len(), places[0].area.width)
        };
        assert_eq!(seen(200), (4, 28));
        assert_eq!(seen(80), (4, 19));
        assert_eq!(seen(51), (4, 12));
        assert_eq!(seen(50), (3, 12));
    }

    #[test]
    fn the_chosen_line_is_always_seen() {
        for (count, rows) in [(3, 10), (100, 10), (10, 10), (0, 5)] {
            for chosen in 0..count {
                let first = first_seen(chosen, count, rows);
                assert!((first..first + rows).contains(&chosen));
                assert!(count <= rows || first + rows <= count);
            }
        }
    }
}
