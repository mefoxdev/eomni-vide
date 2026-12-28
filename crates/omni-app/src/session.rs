//! A program and its terminal. Its output is read and understood on a thread
//! of its own, so a flood never waits for the window, nor the window for it.

use omni_daemon::pty::{self, Pty};
use omni_term::terminal::{Colors, Event, Size, Terminal};
use parking_lot::{Mutex, MutexGuard};
use std::io::{self, Read, Write};
use std::process::Command;
use std::sync::Arc;
use std::sync::mpsc::{SyncSender, sync_channel};
use std::thread;

pub struct Session {
    pub terminal: Arc<Mutex<Terminal>>,
    /// Has a word when there is something new, and closes with the program.
    /// Many changes make one word.
    pub changed: async_channel::Receiver<()>,
    pub events: async_channel::Receiver<Event>,
    input: SyncSender<Vec<u8>>,
    pty: Option<Pty>,
}

/// A program that does not read gets no more than this many writes.
const PENDING_WRITES: usize = 1024;
const PENDING_EVENTS: usize = 256;

impl Session {
    pub fn start(command: Command, size: Size, history: usize, colors: Colors) -> io::Result<Self> {
        let pty = Pty::open(command, pty_size(size))?;
        let terminal = Arc::new(Mutex::new(Terminal::new(size, history, colors)));
        let (input, writes) = sync_channel::<Vec<u8>>(PENDING_WRITES);
        let (wake, changed) = async_channel::bounded(1);
        let (tell, events) = async_channel::bounded(PENDING_EVENTS);

        // answers must not be written by the thread that reads: a program that
        // writes and does not read would stop both
        let mut writer = pty.writer()?;
        thread::spawn(move || {
            for bytes in writes {
                if writer.write_all(&bytes).is_err() {
                    return;
                }
            }
        });
        let mut reader = pty.reader()?;
        let (shared, replies) = (terminal.clone(), input.clone());
        thread::spawn(move || {
            let mut buffer = vec![0; 1 << 16];
            while let Ok(n @ 1..) = reader.read(&mut buffer) {
                let mut terminal = shared.lock();
                terminal.feed(&buffer[..n]);
                let (reply, news) = (terminal.take_replies(), terminal.take_events());
                // the window waits for the lock: let it have its turn
                MutexGuard::unlock_fair(terminal);
                if !reply.is_empty() {
                    _ = replies.try_send(reply);
                }
                for event in news {
                    _ = tell.try_send(event);
                }
                _ = wake.try_send(());
            }
        });
        Ok(Session {
            terminal,
            changed,
            events,
            input,
            pty: Some(pty),
        })
    }

    /// A terminal with nothing behind it, for a demonstration.
    pub fn still(terminal: Terminal) -> Self {
        let (input, _) = sync_channel(1);
        let (wake, changed) = async_channel::bounded(1);
        let (tell, events) = async_channel::bounded(1);
        // nobody will ever say anything
        std::mem::forget((wake, tell));
        Session {
            terminal: Arc::new(Mutex::new(terminal)),
            changed,
            events,
            input,
            pty: None,
        }
    }

    pub fn write(&self, bytes: Vec<u8>) {
        if !bytes.is_empty() {
            _ = self.input.try_send(bytes);
        }
    }

    pub fn resize(&self, size: Size) {
        self.terminal.lock().resize(size);
        if let Some(pty) = &self.pty
            && let Err(e) = pty.resize(pty_size(size))
        {
            eprintln!("omni: the program did not learn its new size: {e}");
        }
    }
}

fn pty_size(size: Size) -> pty::Size {
    let small = |n: usize| u16::try_from(n).unwrap_or(u16::MAX);
    pty::Size {
        columns: small(size.columns),
        rows: small(size.rows),
        width: small(size.columns * size.cell_width as usize),
        height: small(size.rows * size.cell_height as usize),
    }
}
