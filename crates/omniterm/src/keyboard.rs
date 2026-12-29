//! The keyboard, heard directly.
//!
//! GPUI tells what a key has typed, but not which key it was, nor its side,
//! nor what it is in another layout. So the app listens to the keyboard of
//! the compositor too. GPUI stays in charge of when: it knows which element
//! has the focus and what the input method has taken. An event of GPUI is a
//! signal to look up the same event here, where all is known of it.

mod layout;

use gpui::{Global, KeyDownEvent, KeyUpEvent, Keystroke, Window};
use layout::{Layout, Stroke};
use omni_term::keys::{Key, KeyEvent, Kind, Modifiers};
use raw_window_handle::{HasDisplayHandle, RawDisplayHandle};
use std::collections::VecDeque;
use std::fs::File;
use std::mem::ManuallyDrop;
use std::os::unix::fs::FileExt;
use wayland_client::backend::Backend;
use wayland_client::protocol::wl_keyboard::{self, KeyState, KeymapFormat, WlKeyboard};
use wayland_client::protocol::wl_registry::{self, WlRegistry};
use wayland_client::protocol::wl_seat::{self, Capability, WlSeat};
use wayland_client::{Connection, Dispatch, EventQueue, QueueHandle, WEnum};

/// A key for the element with the focus.
pub struct Heard {
    /// The number of the key itself; 0 when it is not known.
    pub code: u32,
    pub event: KeyEvent,
}

/// One for the whole app: the compositor tells each program, not each window.
#[derive(Default)]
pub struct Keyboard {
    listener: Option<Listener>,
    /// The last key pressed, which is the one GPUI repeats.
    last: Option<Stroke>,
}

impl Global for Keyboard {}

struct Listener {
    /// The connection belongs to GPUI and may end before this does. So it is
    /// never taken apart: the keyboard is listened to until the program ends.
    queue: ManuallyDrop<EventQueue<Inbox>>,
    inbox: Inbox,
}

/// What the keyboard has sent and GPUI has not told of yet.
#[derive(Default)]
struct Inbox {
    keyboard: Option<WlKeyboard>,
    layout: Option<Layout>,
    items: VecDeque<Item>,
}

enum Item {
    Stroke(Stroke),
    /// The modifiers have changed.
    Modifiers,
}

impl Keyboard {
    /// Without Wayland there is only what GPUI tells.
    pub fn new(window: &Window) -> Keyboard {
        let listener = Listener::new(window);
        if listener.is_none() {
            eprintln!("omniterm: no direct access to the keyboard, some keys will be alike");
        }
        Keyboard {
            listener,
            last: None,
        }
    }

    /// The keys behind an event of GPUI: Shift and the like come before the
    /// key they were pressed for.
    pub fn down(&mut self, event: &KeyDownEvent) -> Vec<Heard> {
        let pressed = &event.keystroke;
        if event.is_held {
            let last = self.last.as_ref().filter(|s| is_same(pressed, s));
            let heard = match last {
                Some(stroke) => Some(heard(stroke.clone())),
                None => guess(pressed),
            };
            let repeat = heard.map(|mut heard| {
                heard.event.kind = Kind::Repeat;
                heard
            });
            return repeat.into_iter().collect();
        }
        let strokes = self.find(pressed, Kind::Press);
        self.last = strokes.last().cloned();
        if strokes.is_empty() {
            // an input method has typed it: there was no such key
            return guess(pressed).into_iter().collect();
        }
        let whole = strokes.into_iter().filter(|s| !s.is_composing);
        whole.map(heard).collect()
    }

    pub fn up(&mut self, event: &KeyUpEvent) -> Vec<Heard> {
        let strokes = self.find(&event.keystroke, Kind::Release);
        strokes.into_iter().map(heard).collect()
    }

    /// GPUI tells that the modifiers have changed: the keys that did it.
    pub fn modifiers(&mut self) -> Vec<Heard> {
        let Some(listener) = &mut self.listener else {
            return vec![];
        };
        listener.listen(|item| matches!(item, Item::Modifiers));
        let strokes = listener.inbox.take(|item| matches!(item, Item::Modifiers));
        strokes.into_iter().map(heard).collect()
    }

    /// The focus has moved: what was pressed before is none of the business of
    /// who has it now.
    pub fn forget(&mut self) {
        if let Some(listener) = &mut self.listener {
            listener.listen(|_| true);
            listener.inbox.items.clear();
        }
        self.last = None;
    }

    fn find(&mut self, keystroke: &Keystroke, kind: Kind) -> Vec<Stroke> {
        let Some(listener) = &mut self.listener else {
            return vec![];
        };
        let wanted = |item: &Item| match item {
            Item::Stroke(s) => !s.is_modifier && s.event.kind == kind && is_same(keystroke, s),
            Item::Modifiers => false,
        };
        listener.listen(wanted);
        listener.inbox.take(wanted)
    }
}

fn heard(stroke: Stroke) -> Heard {
    Heard {
        code: stroke.code,
        event: stroke.event,
    }
}

/// Whether GPUI and the listener speak of one key.
fn is_same(keystroke: &Keystroke, stroke: &Stroke) -> bool {
    let (gpui, own) = (keystroke.modifiers, stroke.event.modifiers);
    let main = match stroke.event.key {
        Key::Char(_) => None,
        Key::Other(other) => other.main(),
        key => Some(key),
    };
    gpui.control == own.control
        && gpui.alt == own.alt
        && gpui.platform == own.logo
        && named(&keystroke.key) == main
        && keystroke.key_char.as_deref().unwrap_or_default() == stroke.event.text
}

/// The best that can be made of an event of GPUI alone.
fn guess(keystroke: &Keystroke) -> Option<Heard> {
    let held = keystroke.modifiers;
    let modifiers = Modifiers {
        shift: held.shift,
        alt: held.alt,
        control: held.control,
        logo: held.platform,
        ..Modifiers::NONE
    };
    let text = keystroke.key_char.clone().unwrap_or_default();
    let key = named(&keystroke.key).or_else(|| {
        let mut chars = match keystroke.key.as_str() {
            "space" => " ",
            name => name,
        }
        .chars();
        match (chars.next(), chars.next()) {
            (Some(c), None) => Some(Key::Char(c)),
            _ => text.chars().next().map(Key::Char),
        }
    })?;
    let event = KeyEvent {
        text,
        ..KeyEvent::new(key, modifiers)
    };
    Some(Heard { code: 0, event })
}

/// GPUI has no difference between the keypad and the main keys.
fn named(key: &str) -> Option<Key> {
    Some(match key {
        "enter" => Key::Enter,
        "tab" => Key::Tab,
        "backspace" => Key::Backspace,
        "escape" => Key::Escape,
        "insert" => Key::Insert,
        "delete" => Key::Delete,
        "home" => Key::Home,
        "end" => Key::End,
        "pageup" => Key::PageUp,
        "pagedown" => Key::PageDown,
        "up" => Key::Up,
        "down" => Key::Down,
        "left" => Key::Left,
        "right" => Key::Right,
        name => {
            let number = name.strip_prefix('f')?.parse().ok()?;
            (1..=35).contains(&number).then_some(Key::F(number))?
        }
    })
}

impl Listener {
    fn new(window: &Window) -> Option<Listener> {
        let handle = HasDisplayHandle::display_handle(window).ok()?;
        let RawDisplayHandle::Wayland(display) = handle.as_raw() else {
            return None;
        };
        let display = display.display.as_ptr().cast();
        // SAFETY: GPUI keeps the display open while it runs, and nothing here
        // touches it after that: only events of GPUI lead here, and the queue
        // is never dropped.
        #[expect(unsafe_code)]
        let backend = unsafe { Backend::from_foreign_display(display) };
        let connection = Connection::from_backend(backend);
        let mut queue = ManuallyDrop::new(connection.new_event_queue());
        connection.display().get_registry(&queue.handle(), ());
        let mut inbox = Inbox::default();
        // the seat, then its keyboard, then its keymap
        for _ in 0..3 {
            queue.roundtrip(&mut inbox).ok()?;
        }
        Some(Listener { queue, inbox })
    }

    /// Takes in what has come, until there is what is wanted. As a rule it is
    /// there: the compositor sends an event to all listeners at once.
    fn listen(&mut self, wanted: impl Fn(&Item) -> bool) {
        let mut read = self.queue.dispatch_pending(&mut self.inbox);
        if read.is_ok() && !self.inbox.items.iter().any(wanted) {
            read = self.queue.roundtrip(&mut self.inbox);
        }
        if let Err(e) = read {
            eprintln!("omniterm: the keyboard is not heard: {e}");
        }
        self.inbox.settle();
    }
}

impl Inbox {
    /// Nobody asks for keys while something without a use for them has the
    /// focus.
    const MAX: usize = 4096;

    fn push(&mut self, item: Item) {
        if self.items.len() == Self::MAX {
            self.items.pop_front();
        }
        self.items.push_back(item);
    }

    /// The wanted item with the modifier keys before it. Other keys before it
    /// went to somebody else.
    fn take(&mut self, wanted: impl Fn(&Item) -> bool) -> Vec<Stroke> {
        let Some(at) = self.items.iter().position(wanted) else {
            return vec![];
        };
        let taken = self.items.drain(..=at).enumerate();
        taken
            .filter_map(|(i, item)| match item {
                Item::Stroke(s) if s.is_modifier || i == at => Some(s),
                _ => None,
            })
            .collect()
    }

    /// A modifier key is sent before what it does. The event must tell what
    /// is held after it.
    fn settle(&mut self) {
        let Some(layout) = &self.layout else { return };
        let modifiers = layout.modifiers();
        for item in self.items.iter_mut().rev() {
            match item {
                Item::Stroke(s) if s.is_modifier => s.event.modifiers = modifiers,
                _ => break,
            }
        }
    }
}

impl Dispatch<WlRegistry, ()> for Inbox {
    fn event(
        _: &mut Self,
        registry: &WlRegistry,
        event: wl_registry::Event,
        (): &(),
        _: &Connection,
        queue: &QueueHandle<Self>,
    ) {
        if let wl_registry::Event::Global {
            name, interface, ..
        } = event
            && interface == "wl_seat"
        {
            registry.bind::<WlSeat, _, _>(name, 1, queue, ());
        }
    }
}

impl Dispatch<WlSeat, ()> for Inbox {
    fn event(
        inbox: &mut Self,
        seat: &WlSeat,
        event: wl_seat::Event,
        (): &(),
        _: &Connection,
        queue: &QueueHandle<Self>,
    ) {
        if let wl_seat::Event::Capabilities {
            capabilities: WEnum::Value(has),
        } = event
        {
            // a keyboard can be unplugged and come back
            if !has.contains(Capability::Keyboard) {
                inbox.keyboard = None;
            } else if inbox.keyboard.is_none() {
                inbox.keyboard = Some(seat.get_keyboard(queue, ()));
            }
        }
    }
}

impl Dispatch<WlKeyboard, ()> for Inbox {
    fn event(
        inbox: &mut Self,
        _: &WlKeyboard,
        event: wl_keyboard::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wl_keyboard::Event::Keymap {
                format: WEnum::Value(KeymapFormat::XkbV1),
                fd,
                size,
            } => {
                let mut text = vec![0; size as usize];
                // the file is shared: reading must not move its position
                let read = File::from(fd).read_exact_at(&mut text, 0);
                let text = text.split(|&b| b == 0).next().unwrap_or_default();
                let text = String::from_utf8_lossy(text).into_owned();
                inbox.layout = read.ok().and_then(|()| Layout::new(text));
                if inbox.layout.is_none() {
                    eprintln!("omniterm: the layout of the keyboard cannot be read");
                }
            }
            wl_keyboard::Event::Enter { .. } | wl_keyboard::Event::Leave { .. } => {
                inbox.items.clear();
                if let Some(layout) = &mut inbox.layout {
                    layout.forget_composed();
                }
            }
            wl_keyboard::Event::Modifiers {
                mods_depressed,
                mods_latched,
                mods_locked,
                group,
                ..
            } => {
                if let Some(layout) = &mut inbox.layout {
                    layout.set_modifiers(mods_depressed, mods_latched, mods_locked, group);
                    inbox.settle();
                    inbox.push(Item::Modifiers);
                }
            }
            wl_keyboard::Event::Key {
                key,
                state: WEnum::Value(state),
                ..
            } => {
                let kind = match state {
                    KeyState::Released => Kind::Release,
                    _ => Kind::Press,
                };
                inbox.settle();
                if let Some(stroke) = inbox.layout.as_mut().and_then(|l| l.stroke(key, kind)) {
                    inbox.push(Item::Stroke(stroke));
                }
            }
            _ => {}
        }
    }
}
