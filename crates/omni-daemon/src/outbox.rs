//! What one window has yet to get from a session.
//!
//! A window that is slow, or has frozen, must not stop the program for long:
//! it is waited for a little, and then it loses its place and gets a snapshot
//! when it comes back.

use omni_proto::Size;
use parking_lot::{Condvar, Mutex};
use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Instant;

/// A flag that wakes a thread: many raises before it looks are one.
#[derive(Default)]
pub struct Signal {
    raised: Mutex<bool>,
    changed: Condvar,
}

impl Signal {
    pub fn raise(&self) {
        *self.raised.lock() = true;
        self.changed.notify_one();
    }

    pub fn wait(&self) {
        let mut raised = self.raised.lock();
        while !std::mem::take(&mut *raised) {
            self.changed.wait(&mut raised);
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Item {
    Output(Vec<u8>),
    Resize(Size),
    /// The session has ended.
    End,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Next {
    Item(Item),
    /// Too much was missed: only a snapshot helps.
    Lost,
    Nothing,
}

pub struct Outbox {
    state: Mutex<State>,
    /// Something was taken.
    taken: Condvar,
    wake: Arc<Signal>,
}

struct State {
    items: VecDeque<Item>,
    /// Bytes in `items`.
    waiting: usize,
    lost: bool,
}

/// Bytes that wait for a window before the program has to wait too.
const MOST: usize = 2 << 20;
/// Small writes go together up to this size.
const PIECE: usize = 1 << 16;

impl Outbox {
    /// A new window has seen nothing: it begins with a snapshot.
    pub fn new(wake: Arc<Signal>) -> Outbox {
        Outbox {
            state: Mutex::new(State {
                items: VecDeque::new(),
                waiting: 0,
                lost: true,
            }),
            taken: Condvar::new(),
            wake,
        }
    }

    /// Waits until the window has taken enough. After the time is over it has
    /// lost its place.
    pub fn wait_for_room(&self, until: Instant) {
        let mut state = self.state.lock();
        while !state.lost && state.waiting > MOST {
            if self.taken.wait_until(&mut state, until).timed_out() {
                state.lose();
            }
        }
    }

    pub fn output(&self, bytes: &[u8]) {
        let mut state = self.state.lock();
        if state.lost {
            return;
        }
        state.waiting += bytes.len();
        match state.items.back_mut() {
            Some(Item::Output(last)) if last.len() + bytes.len() <= PIECE => {
                last.extend_from_slice(bytes);
            }
            _ => state.items.push_back(Item::Output(bytes.into())),
        }
        drop(state);
        self.wake.raise();
    }

    pub fn push(&self, item: Item) {
        let mut state = self.state.lock();
        // the end is told in any case
        if !state.lost || item == Item::End {
            state.items.push_back(item);
        }
        drop(state);
        self.wake.raise();
    }

    pub fn take(&self) -> Next {
        let mut state = self.state.lock();
        if state.lost {
            return Next::Lost;
        }
        let Some(item) = state.items.pop_front() else {
            return Next::Nothing;
        };
        if let Item::Output(bytes) = &item {
            state.waiting -= bytes.len();
            self.taken.notify_one();
        }
        Next::Item(item)
    }

    /// The window gets a snapshot of this moment and has missed nothing.
    pub fn found(&self) {
        self.state.lock().lost = false;
    }

    /// The window has gone: nobody is to wait for it.
    pub fn close(&self) {
        self.state.lock().lose();
        self.taken.notify_one();
    }
}

impl State {
    fn lose(&mut self) {
        self.lost = true;
        self.waiting = 0;
        self.items.retain(|item| *item == Item::End);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn a_window_that_does_not_read_loses_its_place_and_finds_it_again() {
        let outbox = Outbox::new(Arc::default());
        assert_eq!(outbox.take(), Next::Lost);
        outbox.found();
        outbox.output(b"a");
        outbox.output(b"b");
        assert_eq!(outbox.take(), Next::Item(Item::Output(b"ab".into())));
        assert_eq!(outbox.take(), Next::Nothing);

        let begun = Instant::now();
        for _ in 0..40 {
            outbox.wait_for_room(begun + Duration::from_millis(50));
            outbox.output(&[0; 1 << 16]);
        }
        assert!(begun.elapsed() >= Duration::from_millis(50));
        assert_eq!(outbox.take(), Next::Lost);
        assert_eq!(outbox.state.lock().items.len(), 0);

        // it is not waited for any more
        let begun = Instant::now();
        outbox.wait_for_room(begun + Duration::from_secs(9));
        assert!(begun.elapsed() < Duration::from_secs(1));
        outbox.push(Item::End);
        outbox.found();
        assert_eq!(outbox.take(), Next::Item(Item::End));
    }
}
