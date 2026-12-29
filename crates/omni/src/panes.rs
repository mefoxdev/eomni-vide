//! How the panes of a tab share its place. What is in a pane is not known
//! here, nor how the lines between them look.

use omni_tui::{Position, Rect};
use serde::{Deserialize, Serialize};
use std::cmp::Reverse;

/// How the parts of a group follow each other.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Way {
    /// One beside another.
    Across,
    /// One under another.
    Down,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Left,
    Right,
    Up,
    Down,
}

/// The panes of a tab, in the order they are read: from the left to the right
/// and from the top to the bottom.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Panes<T> {
    root: Option<Node<T>>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
enum Node<T> {
    Group {
        way: Way,
        /// At least two, each with its weight: the place is shared by them.
        parts: Vec<(u32, Node<T>)>,
    },
    Pane {
        page: T,
        /// The pane with the greatest has the keys, the one with the next had
        /// them before it.
        used: u64,
    },
}

/// A line between two parts of a group.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Line {
    pub area: Rect,
    pub way: Way,
}

/// Nobody can make a pane smaller than this.
const LEAST: (u16, u16) = (4, 1);
/// A shell with less than this is of no use, and none is opened.
const ROOM: (u16, u16) = (20, 3);
/// What programs are made for. With less across, new panes go under.
pub const WIDE: u16 = 80;
/// How far a key moves a line.
const STEP: (u16, u16) = (2, 1);

impl<T> Default for Panes<T> {
    fn default() -> Panes<T> {
        Panes { root: None }
    }
}

impl<T> Panes<T> {
    pub fn one(page: T) -> Panes<T> {
        Panes {
            root: Some(Node::Pane { page, used: 0 }),
        }
    }

    pub fn iter(&self) -> impl Iterator<Item = &T> {
        self.all().into_iter().map(|(page, _)| page)
    }

    pub fn iter_mut(&mut self) -> impl Iterator<Item = &mut T> {
        self.all_mut().into_iter().map(|(page, _)| page)
    }

    fn all(&self) -> Vec<(&T, u64)> {
        let mut all = vec![];
        self.root.iter().for_each(|root| root.collect(&mut all));
        all
    }

    fn all_mut(&mut self) -> Vec<(&mut T, &mut u64)> {
        let mut all = vec![];
        let root = self.root.iter_mut();
        root.for_each(|root| root.collect_mut(&mut all));
        all
    }

    pub fn len(&self) -> usize {
        self.all().len()
    }

    pub fn is_empty(&self) -> bool {
        self.root.is_none()
    }

    pub fn get(&self, index: usize) -> Option<&T> {
        self.iter().nth(index)
    }

    // ---- which one has the keys ----

    /// When a pane goes, the one that was used before it has them again.
    pub fn active(&self) -> usize {
        let all = self.all().into_iter().enumerate();
        all.max_by_key(|&(index, (_, used))| (used, Reverse(index)))
            .map_or(0, |(index, _)| index)
    }

    pub fn choose(&mut self, index: usize) {
        let mut all = self.all_mut();
        let last = all.iter().map(|(_, used)| **used).max().unwrap_or(0);
        if let Some((_, used)) = all.get_mut(index) {
            **used = last.saturating_add(1);
        }
    }

    /// The pane that is met on this side. Of several it is the one that was
    /// used last.
    pub fn neighbour(&self, index: usize, side: Side, area: Rect) -> Option<usize> {
        let areas = self.areas(area);
        let own = areas.get(index)?;
        let beside = |a: &Rect, b: &Rect| a.y < b.bottom() && b.y < a.bottom();
        let over = |a: &Rect, b: &Rect| a.x < b.right() && b.x < a.right();
        let is_met = |other: &Rect| match side {
            Side::Left => other.right() + 1 == own.x && beside(own, other),
            Side::Right => own.right() + 1 == other.x && beside(own, other),
            Side::Up => other.bottom() + 1 == own.y && over(own, other),
            Side::Down => own.bottom() + 1 == other.y && over(own, other),
        };
        let used = self.all().into_iter().map(|(_, used)| used);
        let met = areas.iter().zip(used).enumerate();
        met.filter(|(_, (other, _))| is_met(other))
            .max_by_key(|&(index, (_, used))| (used, Reverse(index)))
            .map(|(index, _)| index)
    }

    // ---- panes come and go ----

    /// Puts new panes after another one. `way`: how they follow it; those that
    /// stand so already make room together. `inner`: how the new ones follow
    /// each other. Gives the place of the first new one.
    pub fn add(
        &mut self,
        after: usize,
        way: Way,
        inner: Way,
        pages: impl IntoIterator<Item = T>,
    ) -> usize {
        let pane = |page| (1, Node::Pane { page, used: 0 });
        let mut parts: Vec<_> = pages.into_iter().map(pane).collect();
        let new = match parts.pop() {
            None => return after,
            Some((_, only)) if parts.is_empty() => only,
            Some(last) => {
                parts.push(last);
                Node::Group { way: inner, parts }
            }
        };
        match self.root.take() {
            None => {
                self.root = Some(new);
                0
            }
            Some(root) => {
                self.root = Some(root.beside(after, way, new));
                after + 1
            }
        }
    }

    /// Which way new panes are to follow this one, and the places they would
    /// have. None: there is no room for them.
    pub fn plan(
        &self,
        after: usize,
        inner: Way,
        count: usize,
        area: Rect,
    ) -> Option<(Way, Vec<Rect>)> {
        let ways = [
            (Way::Across, WIDE),
            (Way::Down, ROOM.0),
            (Way::Across, ROOM.0),
        ];
        let before = self.areas(area);
        ways.into_iter().find_map(|(way, width)| {
            let mut all = self.as_ref().keep(|_| Some(()));
            let first = all.add(after, way, inner, std::iter::repeat_n((), count));
            let mut areas = all.areas(area);
            let new: Vec<Rect> = areas.drain(first..first + count).collect();
            // whoever gives of its room must have enough left
            let gives = |(now, before): &(&Rect, &Rect)| {
                now.width < before.width || now.height < before.height
            };
            let givers = areas.iter().zip(&before).filter(gives).map(|(now, _)| now);
            let fits = |area: &Rect| area.width >= width && area.height >= ROOM.1;
            let is_enough = new.iter().chain(givers).all(fits);
            is_enough.then_some((way, new))
        })
    }

    /// The place of a pane that goes is taken by those next to it.
    pub fn take(&mut self, index: usize) -> Option<T> {
        let (page, rest) = self.root.take()?.without(index);
        self.root = rest;
        page
    }

    /// The same panes with something else in them. Those that give nothing are
    /// left out.
    pub fn keep<U>(self, mut keep: impl FnMut(T) -> Option<U>) -> Panes<U> {
        Panes {
            root: self.root.and_then(|root| root.keep(&mut keep)),
        }
    }

    pub fn as_ref(&self) -> Panes<&T> {
        Panes {
            root: self.root.as_ref().map(Node::as_ref),
        }
    }

    // ---- the place ----

    pub fn areas(&self, area: Rect) -> Vec<Rect> {
        self.walk(area).0
    }

    pub fn lines(&self, area: Rect) -> Vec<Line> {
        self.walk(area).1
    }

    fn walk(&self, area: Rect) -> (Vec<Rect>, Vec<Line>) {
        let mut found = (vec![], vec![]);
        let root = self.root.iter();
        root.for_each(|root| root.walk(area, &mut found.0, &mut found.1));
        found
    }

    /// Moves a line, as far as there is room.
    pub fn drag(&mut self, mut line: usize, to: Position, area: Rect) {
        let root = self.root.iter_mut();
        root.for_each(|root| _ = root.drag(&mut line, to, area));
    }

    /// Moves the line at the right or at the bottom of a pane, or the one on
    /// the other side when there is none. False: there is neither.
    pub fn nudge(&mut self, index: usize, side: Side, area: Rect) -> bool {
        let (areas, lines) = self.walk(area);
        let Some(own) = areas.get(index) else {
            return false;
        };
        let way = match side {
            Side::Left | Side::Right => Way::Across,
            Side::Up | Side::Down => Way::Down,
        };
        let at = |x: u16, y: u16| {
            let mut lines = lines.iter();
            lines.position(|line| line.way == way && line.area.contains(Position { x, y }))
        };
        let (before_x, before_y) = (own.x.wrapping_sub(1), own.y.wrapping_sub(1));
        let line = match way {
            Way::Across => at(own.right(), own.y).or_else(|| at(before_x, own.y)),
            Way::Down => at(own.x, own.bottom()).or_else(|| at(own.x, before_y)),
        };
        let Some(line) = line else { return false };
        let Rect { x, y, .. } = lines[line].area;
        let to = match side {
            Side::Left => Position::new(x.saturating_sub(STEP.0), y),
            Side::Right => Position::new(x.saturating_add(STEP.0), y),
            Side::Up => Position::new(x, y.saturating_sub(STEP.1)),
            Side::Down => Position::new(x, y.saturating_add(STEP.1)),
        };
        self.drag(line, to, area);
        true
    }
}

impl<T> Node<T> {
    fn count(&self) -> usize {
        match self {
            Node::Pane { .. } => 1,
            Node::Group { parts, .. } => parts.iter().map(|(_, part)| part.count()).sum(),
        }
    }

    fn collect<'a>(&'a self, all: &mut Vec<(&'a T, u64)>) {
        match self {
            Node::Pane { page, used } => all.push((page, *used)),
            Node::Group { parts, .. } => parts.iter().for_each(|(_, part)| part.collect(all)),
        }
    }

    fn collect_mut<'a>(&'a mut self, all: &mut Vec<(&'a mut T, &'a mut u64)>) {
        match self {
            Node::Pane { page, used } => all.push((page, used)),
            Node::Group { parts, .. } => {
                parts.iter_mut().for_each(|(_, part)| part.collect_mut(all));
            }
        }
    }

    fn as_ref(&self) -> Node<&T> {
        match self {
            Node::Pane { page, used } => Node::Pane { page, used: *used },
            Node::Group { way, parts } => Node::Group {
                way: *way,
                parts: parts.iter().map(|(w, part)| (*w, part.as_ref())).collect(),
            },
        }
    }

    fn keep<U>(self, keep: &mut dyn FnMut(T) -> Option<U>) -> Option<Node<U>> {
        match self {
            Node::Pane { page, used } => keep(page).map(|page| Node::Pane { page, used }),
            Node::Group { way, parts } => {
                let parts = parts.into_iter();
                let kept = parts.filter_map(|(weight, part)| Some((weight, part.keep(keep)?)));
                group(way, kept.collect())
            }
        }
    }

    /// Puts a node after the whole of this one.
    fn then(self, way: Way, new: Node<T>) -> Node<T> {
        let mut parts = match self {
            Node::Group { way: own, parts } if own == way => parts,
            node => vec![(1, node)],
        };
        put(&mut parts, usize::MAX, way, new);
        Node::Group { way, parts }
    }

    /// Puts a node after one of the panes.
    fn beside(self, pane: usize, way: Way, new: Node<T>) -> Node<T> {
        let Node::Group {
            way: own,
            mut parts,
        } = self
        else {
            return self.then(way, new);
        };
        if let Some((at, pane)) = find(&parts, pane) {
            if own == way && matches!(parts[at].1, Node::Pane { .. }) {
                put(&mut parts, at + 1, way, new);
            } else {
                let (weight, part) = parts.remove(at);
                parts.insert(at, (weight, part.beside(pane, way, new)));
            }
        }
        Node::Group { way: own, parts }
    }

    fn without(self, pane: usize) -> (Option<T>, Option<Node<T>>) {
        match self {
            Node::Pane { page, .. } if pane == 0 => (Some(page), None),
            Node::Pane { .. } => (None, Some(self)),
            Node::Group { way, mut parts } => {
                let Some((at, pane)) = find(&parts, pane) else {
                    return (None, Some(Node::Group { way, parts }));
                };
                let (weight, part) = parts.remove(at);
                let (page, rest) = part.without(pane);
                if let Some(rest) = rest {
                    parts.insert(at, (weight, rest));
                }
                (page, group(way, parts))
            }
        }
    }

    fn walk(&self, area: Rect, panes: &mut Vec<Rect>, lines: &mut Vec<Line>) {
        match self {
            Node::Pane { .. } => panes.push(area),
            Node::Group { way, parts } => {
                for ((_, part), (place, line)) in parts.iter().zip(share(*way, parts, area)) {
                    lines.extend(line.map(|area| Line { area, way: *way }));
                    part.walk(place, panes, lines);
                }
            }
        }
    }

    /// `line` counts them as `walk` does. True: this was the one.
    fn drag(&mut self, line: &mut usize, to: Position, area: Rect) -> bool {
        let Node::Group { way, parts } = self else {
            return false;
        };
        let places = share(*way, parts, area);
        for at in 0..parts.len() {
            if at > 0 {
                if *line == 0 {
                    shift(*way, parts, &places, at, to);
                    return true;
                }
                *line -= 1;
            }
            if parts[at].1.drag(line, to, places[at].0) {
                return true;
            }
        }
        false
    }

    /// The least room it can do with.
    fn least(&self, way: Way) -> u16 {
        match self {
            Node::Pane { .. } => match way {
                Way::Across => LEAST.0,
                Way::Down => LEAST.1,
            },
            Node::Group { way: own, parts } => {
                let each = parts.iter().map(|(_, part)| part.least(way));
                if *own == way {
                    each.sum::<u16>() + parts.len() as u16 - 1
                } else {
                    each.max().unwrap_or(0)
                }
            }
        }
    }
}

/// A group of one is this one.
fn group<T>(way: Way, mut parts: Vec<(u32, Node<T>)>) -> Option<Node<T>> {
    if parts.len() > 1 {
        return Some(Node::Group { way, parts });
    }
    parts.pop().map(|(_, only)| only)
}

/// The part that has this pane, and the number of the pane in it.
fn find<T>(parts: &[(u32, Node<T>)], mut pane: usize) -> Option<(usize, usize)> {
    for (at, (_, part)) in parts.iter().enumerate() {
        match pane.checked_sub(part.count()) {
            None => return Some((at, pane)),
            Some(rest) => pane = rest,
        }
    }
    None
}

/// Each new part gets as much as the others have on average.
fn put<T>(parts: &mut Vec<(u32, Node<T>)>, at: usize, way: Way, new: Node<T>) {
    let sum: u64 = parts.iter().map(|(weight, _)| u64::from(*weight)).sum();
    let average = sum.checked_div(parts.len() as u64).unwrap_or(1).max(1);
    let average = u32::try_from(average).unwrap_or(u32::MAX);
    let new = match new {
        Node::Group { way: own, parts } if own == way => {
            parts.into_iter().map(|(_, part)| part).collect()
        }
        node => vec![node],
    };
    let at = at.min(parts.len());
    parts.splice(at..at, new.into_iter().map(|part| (average, part)));
}

/// The places of the parts, each with the line before it.
fn share<T>(way: Way, parts: &[(u32, Node<T>)], area: Rect) -> Vec<(Rect, Option<Rect>)> {
    let whole = match way {
        Way::Across => area.width,
        Way::Down => area.height,
    };
    let room = whole.saturating_sub(parts.len().saturating_sub(1) as u16);
    let weight = |part: &(u32, Node<T>)| u64::from(part.0.max(1));
    let sum: u64 = parts.iter().map(weight).sum();
    // rounded where they end, so that nothing is lost
    let (mut before, mut start) = (0, 0);
    let mut sizes: Vec<u16> = vec![];
    for part in parts {
        before += weight(part);
        let end = ((u64::from(room) * before + sum / 2) / sum) as u16;
        sizes.push(end - start);
        start = end;
    }
    // nobody goes without a place while another has more than it needs
    while let Some(none) = sizes.iter().position(|size| *size == 0)
        && let Some(most) = sizes.iter_mut().max().filter(|size| **size > 1)
    {
        *most -= 1;
        sizes[none] = 1;
    }
    let mut at = 0u16;
    let part = |from: u16, size: u16| {
        let part = match way {
            Way::Across => Rect {
                x: area.x.saturating_add(from),
                width: size,
                ..area
            },
            Way::Down => Rect {
                y: area.y.saturating_add(from),
                height: size,
                ..area
            },
        };
        part.intersection(area)
    };
    let mut places = vec![];
    for size in sizes {
        let line = (!places.is_empty()).then(|| {
            at += 1;
            part(at - 1, 1)
        });
        places.push((part(at, size), line));
        at += size;
    }
    places
}

/// Moves the line before a part. The others stay as they are to a cell.
fn shift<T>(
    way: Way,
    parts: &mut [(u32, Node<T>)],
    places: &[(Rect, Option<Rect>)],
    at: usize,
    to: Position,
) {
    let size = |index: usize| match way {
        Way::Across => places[index].0.width,
        Way::Down => places[index].0.height,
    };
    let wanted = match way {
        Way::Across => to.x.saturating_sub(places[at - 1].0.x),
        Way::Down => to.y.saturating_sub(places[at - 1].0.y),
    };
    let both = size(at - 1) + size(at);
    let least = parts[at - 1].1.least(way);
    let most = both.saturating_sub(parts[at].1.least(way));
    if least > most {
        return;
    }
    for (index, (weight, _)) in parts.iter_mut().enumerate() {
        *weight = size(index).max(1).into();
    }
    let new = wanted.clamp(least, most);
    parts[at - 1].0 = new.into();
    parts[at].0 = (both - new).into();
}

#[cfg(test)]
mod tests {
    use super::*;

    const AREA: Rect = Rect {
        x: 59,
        y: 1,
        width: 126,
        height: 50,
    };
    const WINDOW: Rect = Rect { width: 201, ..AREA };

    fn rect(x: u16, y: u16, width: u16, height: u16) -> Rect {
        Rect::new(x, y, width, height)
    }

    /// One at the left, and two at the right, one over the other.
    fn sample() -> Panes<char> {
        let mut panes = Panes::one('a');
        assert_eq!(panes.add(0, Way::Across, Way::Down, ['1', '2']), 1);
        panes
    }

    fn row(panes: &Panes<char>) -> String {
        panes.iter().collect()
    }

    /// Every cell is in one pane or in one line.
    fn check(panes: &Panes<char>, area: Rect) {
        let (areas, lines) = panes.walk(area);
        assert_eq!(areas.len(), panes.len());
        let lines = lines.iter().map(|line| line.area);
        let all: Vec<Rect> = areas.into_iter().chain(lines).collect();
        for place in area.positions() {
            let count = all.iter().filter(|a| a.contains(place)).count();
            assert_eq!(count, 1, "{place:?} of {area:?}: {panes:?}");
        }
        assert!(all.iter().all(|a| a.intersection(area) == *a));
    }

    #[test]
    fn new_panes_go_where_there_is_room() {
        let one = Panes::one('1');
        let plan = |panes: &Panes<char>, after, inner, count, width, height| {
            let plan = panes.plan(after, inner, count, rect(0, 1, width, height));
            plan.map(|(way, areas)| {
                let sizes = areas.iter().map(|a| (a.width, a.height));
                (way, sizes.collect::<Vec<_>>())
            })
        };
        // beside, while both have 80 columns
        let wide = plan(&one, 0, Way::Down, 1, 161, 50);
        assert_eq!(wide, Some((Way::Across, vec![(80, 50)])));
        // else under it: twice, and there are two one over the other
        let narrow = plan(&one, 0, Way::Down, 1, 160, 50);
        assert_eq!(narrow, Some((Way::Down, vec![(160, 24)])));
        let two = plan(&one, 0, Way::Down, 2, 200, 50);
        assert_eq!(two, Some((Way::Across, vec![(99, 25), (99, 24)])));
        // three in a row would be too narrow: the two go under
        let two = plan(&one, 0, Way::Across, 2, 200, 50);
        assert_eq!(two, Some((Way::Down, vec![(100, 24), (99, 24)])));
        // too low for another one under it
        let low = plan(&one, 0, Way::Down, 1, 100, 6);
        assert_eq!(low, Some((Way::Across, vec![(49, 6)])));
        assert_eq!(plan(&one, 0, Way::Down, 1, 30, 6), None);
        // in a new tab they have all of it
        let two = plan(&Panes::default(), 0, Way::Down, 2, 98, 50);
        assert_eq!(two.unwrap().1, [(98, 25), (98, 24)]);
        // and there is an end to it
        let mut panes = Panes::one('1');
        let count = std::iter::from_fn(|| {
            let (way, _) = panes.plan(0, Way::Down, 1, AREA)?;
            Some(panes.add(0, way, Way::Down, ['n']))
        });
        assert!(count.take(100).count() > 10);
        let areas = panes.areas(AREA);
        assert!(
            areas.iter().all(|a| a.width >= 20 && a.height >= 3),
            "{areas:?}"
        );
    }

    #[test]
    fn those_in_a_row_make_room_together() {
        let mut panes = Panes::one('1');
        assert_eq!(panes.add(0, Way::Across, Way::Down, ['2']), 1);
        assert_eq!(panes.add(0, Way::Across, Way::Across, ['3', '4']), 1);
        assert_eq!(row(&panes), "1342");
        let widths: Vec<_> = panes.areas(WINDOW).iter().map(|a| a.width).collect();
        assert_eq!(widths, [50, 49, 50, 49]);
        // two of them, one over the other, stay together
        assert_eq!(panes.add(3, Way::Across, Way::Down, ['5', '6']), 4);
        let areas = panes.areas(WINDOW);
        assert_eq!(
            (areas[4].x, areas[4].bottom() + 1),
            (areas[5].x, areas[5].y)
        );
        check(&panes, WINDOW);
    }

    #[test]
    fn the_pane_that_was_used_before_gets_the_keys_back() {
        let mut panes = sample();
        assert_eq!(panes.active(), 0);
        panes.choose(2);
        panes.choose(1);
        assert_eq!(panes.active(), 1);
        assert_eq!(panes.take(1), Some('1'));
        assert_eq!((panes.active(), panes.get(1)), (1, Some(&'2')));
        assert_eq!(panes.take(1), Some('2'));
        assert_eq!((panes.active(), panes.len()), (0, 1));
        assert_eq!((panes.take(3), panes.take(0)), (None, Some('a')));
        assert!(panes.is_empty());
        assert_eq!((panes.active(), panes.take(0)), (0, None));
        assert_eq!(panes.add(5, Way::Down, Way::Down, ['z']), 0);
        assert_eq!(row(&panes), "z");
    }

    #[test]
    fn arrows_go_to_the_neighbour_that_was_used_last() {
        let mut panes = sample();
        let go = |panes: &Panes<char>, from, side| panes.neighbour(from, side, AREA);
        assert_eq!(go(&panes, 0, Side::Right), Some(1));
        panes.choose(2);
        panes.choose(0);
        assert_eq!(go(&panes, 0, Side::Right), Some(2));
        assert_eq!(go(&panes, 1, Side::Left), Some(0));
        assert_eq!(go(&panes, 1, Side::Down), Some(2));
        assert_eq!(go(&panes, 2, Side::Up), Some(1));
        for (from, side) in [
            (0, Side::Left),
            (0, Side::Up),
            (1, Side::Up),
            (2, Side::Right),
        ] {
            assert_eq!(go(&panes, from, side), None, "{from} {side:?}");
        }
    }

    #[test]
    fn a_line_goes_where_it_is_dragged_and_stops_at_the_end() {
        let mut panes = sample();
        panes.drag(0, Position::new(100, 9), WINDOW);
        assert_eq!(panes.areas(WINDOW)[0].width, 41);
        assert_eq!(panes.areas(WINDOW)[1].width, 159);
        panes.drag(1, Position::new(0, 11), WINDOW);
        assert_eq!(panes.areas(WINDOW)[1].height, 10);
        assert_eq!(panes.areas(WINDOW)[0].width, 41);
        // the size of the tab changes, and the shares stay
        let half = Rect {
            width: 101,
            ..WINDOW
        };
        assert_eq!(panes.areas(half)[0].width, 21);
        for x in [0, 500] {
            panes.drag(0, Position::new(x, 0), WINDOW);
            assert!(panes.areas(WINDOW).iter().all(|a| a.width >= LEAST.0));
            check(&panes, WINDOW);
        }
        // there is no such line
        let before = panes.clone();
        panes.drag(2, Position::new(9, 9), WINDOW);
        assert_eq!(panes, before);
    }

    #[test]
    fn keys_move_the_line_the_way_they_point() {
        let mut panes = sample();
        let line = |panes: &Panes<char>, index: usize| panes.lines(AREA)[index].area;
        let start = line(&panes, 0).x;
        // the same line from both sides
        for pane in [0, 1] {
            assert!(panes.nudge(pane, Side::Right, AREA));
        }
        assert_eq!(line(&panes, 0).x, start + 4);
        panes.nudge(2, Side::Left, AREA);
        assert_eq!(line(&panes, 0).x, start + 2);
        let start = line(&panes, 1).y;
        panes.nudge(1, Side::Down, AREA);
        panes.nudge(2, Side::Down, AREA);
        panes.nudge(2, Side::Up, AREA);
        assert_eq!(line(&panes, 1).y, start + 1);
        // nothing is over or under the first
        let before = panes.clone();
        assert!(!panes.nudge(0, Side::Down, AREA));
        assert_eq!(panes, before);
    }

    #[test]
    fn no_size_is_too_small() {
        let mut panes = sample();
        panes.add(1, Way::Across, Way::Across, ['3', '4']);
        panes.add(4, Way::Down, Way::Across, ['5', '6']);
        for (width, height) in (0..24).flat_map(|w| (0..12).map(move |h| (w, h))) {
            let area = rect(3, 1, width, height);
            check(&panes, area);
            let lines = panes.lines(area).len();
            for line in 0..lines {
                let mut moved = panes.clone();
                moved.drag(line, Position::new(5, 3), area);
                check(&moved, area);
            }
            for side in [Side::Left, Side::Right, Side::Up, Side::Down] {
                let mut moved = panes.clone();
                (0..panes.len()).for_each(|pane| _ = moved.nudge(pane, side, area));
                check(&moved, area);
            }
        }
    }

    #[test]
    fn panes_are_kept_and_found_again() {
        let mut panes = sample();
        panes.add(2, Way::Across, Way::Down, ['3']);
        panes.choose(2);
        panes.drag(0, Position::new(100, 9), AREA);
        let text = serde_json::to_string(&panes).unwrap();
        let again: Panes<char> = serde_json::from_str(&text).unwrap();
        assert_eq!(again, panes);
        // some have gone: the others have their place
        let less = again.clone().keep(|page| (page != '2').then_some(page));
        assert_eq!(row(&less), "a13");
        assert_eq!(less.areas(AREA)[0], panes.areas(AREA)[0]);
        check(&less, AREA);
        let rest = again.keep(|page| (page != 'a').then_some(page));
        assert_eq!(row(&rest), "123");
        assert_eq!(rest.areas(AREA)[0].x, AREA.x);
        assert!(rest.keep(|_| None::<char>).is_empty());
    }

    #[test]
    fn broken_panes_do_no_harm() {
        let pane = r#"{"page": "x", "used": 18446744073709551615}"#;
        let parts = [
            String::new(),
            format!("[0, {pane}]"),
            format!("[0, {pane}], [4294967295, {pane}], [7, {pane}]"),
        ];
        for parts in parts {
            let text = format!(r#"{{"root": {{"way": "down", "parts": [{parts}]}}}}"#);
            let panes: Panes<char> = serde_json::from_str(&text).unwrap();
            let mut panes = panes.keep(Some);
            panes.choose(0);
            panes.add(0, Way::Down, Way::Across, ['1', '2']);
            panes.areas(AREA);
            panes.take(1);
            check(&panes, AREA);
        }
    }
}
