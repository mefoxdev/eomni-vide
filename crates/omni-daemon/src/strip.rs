//! The order of tabs and which of them is shown, for omniterm and for omni.
//! What is in a tab is not its business.

/// Tabs in a row. Those at the beginning can be pinned: they are neither
/// moved nor closed.
pub struct Strip<T> {
    tabs: Vec<T>,
    pinned: usize,
    active: usize,
}

impl<T> Strip<T> {
    pub fn new(pinned: Vec<T>) -> Strip<T> {
        Strip {
            pinned: pinned.len(),
            tabs: pinned,
            active: 0,
        }
    }

    pub fn len(&self) -> usize {
        self.tabs.len()
    }

    pub fn is_empty(&self) -> bool {
        self.tabs.is_empty()
    }

    /// Only the pinned tabs stay.
    pub fn clear(&mut self) {
        self.tabs.truncate(self.pinned);
        self.active = 0;
    }

    pub fn iter(&self) -> impl Iterator<Item = &T> {
        self.tabs.iter()
    }

    pub fn iter_mut(&mut self) -> impl Iterator<Item = &mut T> {
        self.tabs.iter_mut()
    }

    pub fn get(&self, index: usize) -> Option<&T> {
        self.tabs.get(index)
    }

    pub fn active(&self) -> usize {
        self.active
    }

    pub fn is_pinned(&self, index: usize) -> bool {
        index < self.pinned
    }

    pub fn add(&mut self, tab: T) {
        self.tabs.push(tab);
    }

    /// One more pinned tab, before all others. The one shown stays shown.
    pub fn pin(&mut self, tab: T) {
        self.tabs.insert(0, tab);
        self.pinned += 1;
        self.active += 1;
    }

    /// Takes the first pinned tab away.
    pub fn unpin(&mut self) -> Option<T> {
        self.pinned = self.pinned.checked_sub(1)?;
        self.active = self.active.saturating_sub(1);
        Some(self.tabs.remove(0))
    }

    pub fn show(&mut self, index: usize) {
        if index < self.tabs.len() {
            self.active = index;
        }
    }

    /// The tab so many places away, around the ends.
    pub fn neighbour(&self, step: isize) -> usize {
        let count = self.tabs.len().max(1) as isize;
        (self.active as isize + step).rem_euclid(count) as usize
    }

    /// Takes a tab away. The one shown stays; if it is this one, the next is
    /// shown.
    pub fn remove(&mut self, index: usize) -> Option<T> {
        if index >= self.tabs.len() || self.is_pinned(index) {
            return None;
        }
        let tab = self.tabs.remove(index);
        if index < self.active || self.active == self.tabs.len() {
            self.active = self.active.saturating_sub(1);
        }
        Some(tab)
    }

    /// Puts a tab at the place of another. The one shown stays shown.
    pub fn put(&mut self, from: usize, to: usize) {
        let to = to.max(self.pinned);
        if self.is_pinned(from) || from >= self.tabs.len() || to >= self.tabs.len() {
            return;
        }
        let tab = self.tabs.remove(from);
        self.tabs.insert(to, tab);
        self.active = match self.active {
            active if active == from => to,
            active if from < active && active <= to => active - 1,
            active if to <= active && active < from => active + 1,
            active => active,
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strip(pinned: usize, count: usize, active: usize) -> Strip<usize> {
        let mut strip = Strip::new((0..pinned).collect());
        (pinned..count).for_each(|tab| strip.add(tab));
        strip.show(active);
        strip
    }

    fn row(strip: &Strip<usize>) -> Vec<usize> {
        strip.iter().copied().collect()
    }

    #[test]
    fn moving_a_tab_never_changes_what_is_shown() {
        for (from, to, active) in
            (0..5).flat_map(|f| (0..5).flat_map(move |t| (0..5).map(move |a| (f, t, a))))
        {
            let mut strip = strip(1, 5, active);
            strip.put(from, to);
            assert_eq!(strip.tabs[strip.active()], active, "{from} to {to}");
            assert_eq!(strip.tabs[0], 0, "the pinned tab has moved");
            if from > 0 {
                assert_eq!(strip.tabs[to.max(1)], from);
            }
        }
    }

    #[test]
    fn closing_shows_the_next_tab_and_at_the_end_the_last() {
        let mut strip = strip(0, 4, 1);
        assert_eq!(strip.remove(1), Some(1));
        assert_eq!((row(&strip), strip.active()), (vec![0, 2, 3], 1));
        assert_eq!(strip.remove(0), Some(0));
        assert_eq!((row(&strip), strip.active()), (vec![2, 3], 0));
        strip.show(1);
        assert_eq!(strip.remove(1), Some(3));
        assert_eq!((row(&strip), strip.active()), (vec![2], 0));
        assert_eq!(strip.remove(0), Some(2));
        assert_eq!((strip.active(), strip.remove(0)), (0, None));
    }

    #[test]
    fn a_pinned_tab_cannot_be_closed_and_takes_part_in_the_round() {
        let mut strip = strip(1, 3, 2);
        assert_eq!(strip.remove(0), None);
        assert_eq!(strip.neighbour(1), 0);
        strip.show(0);
        assert_eq!((strip.neighbour(-1), strip.neighbour(1)), (2, 1));
        strip.show(9);
        assert_eq!(strip.active(), 0);
        // one more before it, and away again
        strip.show(1);
        strip.pin(7);
        assert_eq!((row(&strip), strip.active()), (vec![7, 0, 1, 2], 2));
        assert_eq!((strip.unpin(), strip.active()), (Some(7), 1));
        assert_eq!((strip.unpin(), strip.unpin()), (Some(0), None));
        assert_eq!((row(&strip), strip.active()), (vec![1, 2], 0));
    }
}
