//! A program and the main copy of its terminal. The copy answers what the
//! program asks, whether a window looks at it or not.

use crate::outbox::{Item, Outbox};
use crate::pty::{self, Pty};
use omni_proto::{Open, Opener, SessionInfo, Size, Theme};
use omni_term::style::Rgb;
use omni_term::terminal::{self, Colors, Event, Terminal};
use parking_lot::Mutex;
use std::io::{self, Read, Write};
use std::path::Path;
use std::process::Command;
use std::sync::Arc;
use std::sync::mpsc::{SyncSender, sync_channel};
use std::thread;
use std::time::{Duration, Instant};

pub struct Session {
    pub number: u64,
    by: Opener,
    app: String,
    program: String,
    /// It is not just the shell of the person.
    is_own: bool,
    pty: Pty,
    input: SyncSender<Vec<u8>>,
    /// Locked before `windows`: they get output while it is held, so that a
    /// snapshot has all that came before it and nothing after.
    pub(crate) terminal: Mutex<Terminal>,
    windows: Mutex<Windows>,
}

#[derive(Default)]
struct Windows {
    all: Vec<Arc<Outbox>>,
    ended: bool,
}

/// A program that does not read gets no more than this many writes.
const PENDING_WRITES: usize = 1024;
const PENDING_READS: usize = 4;
/// How long a program waits for a window that does not take its output.
const PATIENCE: Duration = Duration::from_millis(100);

impl Session {
    /// `renamed` is called when the program has given itself another title,
    /// and `ended` once, after the last output.
    pub fn open(
        number: u64,
        by: Opener,
        open: Open,
        renamed: impl Fn() + Send + 'static,
        ended: impl FnOnce(&Session) + Send + 'static,
    ) -> io::Result<Arc<Session>> {
        let words = open.program.clone().filter(|words| !words.is_empty());
        let is_own = words.is_some();
        let words = words.unwrap_or_else(|| vec![shell(open.environment.as_deref())]);
        let mut command = Command::new(&words[0]);
        command.args(&words[1..]);
        if let Some(all) = &open.environment {
            command.env_clear();
            command.envs(all.iter().map(|(name, value)| (name, value)));
        }
        let home = std::env::home_dir().filter(|home| home.is_dir());
        let there = open.directory.as_deref().map(Path::new);
        match there.filter(|d| d.is_dir()).or(home.as_deref()) {
            Some(directory) => command.current_dir(directory),
            None => command.current_dir("/"),
        };

        let size = terminal_size(open.size);
        let pty = Pty::open(command, pty_size(size))?;
        let (mut reader, mut writer) = (pty.reader()?, pty.writer()?);
        let (input, writes) = sync_channel::<Vec<u8>>(PENDING_WRITES);
        let terminal = Terminal::new(size, open.history as usize, colors(&open.theme));
        let session = Arc::new(Session {
            number,
            by,
            app: open.app,
            program: Path::new(&words[0])
                .file_name()
                .map_or(String::new(), |name| name.to_string_lossy().into_owned()),
            is_own,
            pty,
            input,
            terminal: Mutex::new(terminal),
            windows: Mutex::default(),
        });

        // answers must not be written by the thread that reads: a program that
        // writes and does not read would stop both
        thread::spawn(move || {
            for bytes in writes {
                if writer.write_all(&bytes).is_err() {
                    return;
                }
            }
        });
        // half of the time of a flood goes to the kernel: it is read on one
        // thread while the piece before is understood on another
        let (read, pieces) = sync_channel::<Vec<u8>>(PENDING_READS);
        thread::spawn(move || {
            loop {
                let mut piece = vec![0; 1 << 16];
                match reader.read(&mut piece) {
                    Ok(n @ 1..) => piece.truncate(n),
                    _ => return,
                }
                if read.send(piece).is_err() {
                    return;
                }
            }
        });
        let this = session.clone();
        thread::spawn(move || {
            for piece in pieces {
                if this.output(&piece) {
                    renamed();
                }
            }
            let mut windows = this.windows.lock();
            windows.ended = true;
            windows.all.iter().for_each(|w| w.push(Item::End));
            drop(windows);
            ended(&this);
        });
        Ok(session)
    }

    /// True: there is another title.
    fn output(&self, bytes: &[u8]) -> bool {
        let windows = self.windows.lock().all.clone();
        let until = Instant::now() + PATIENCE;
        for window in &windows {
            window.wait_for_room(until);
        }
        let mut terminal = self.terminal.lock();
        terminal.feed(bytes);
        for window in &self.windows.lock().all {
            window.output(bytes);
        }
        let reply = terminal.take_replies();
        // what is to be seen or copied is the business of the windows
        let renamed = terminal.take_events().contains(&Event::Title);
        drop(terminal);
        if !reply.is_empty() {
            self.type_in(reply);
        }
        renamed
    }

    pub fn type_in(&self, bytes: Vec<u8>) {
        _ = self.input.try_send(bytes);
    }

    /// The window has the terminal from now on. It begins with a snapshot.
    pub fn attach(&self, window: Arc<Outbox>, theme: &Theme) {
        // with the lock no output can go by unseen
        let mut terminal = self.terminal.lock();
        terminal.set_theme(colors(theme));
        let mut windows = self.windows.lock();
        if windows.ended {
            window.push(Item::End);
        }
        windows.all.push(window);
    }

    pub fn detach(&self, window: &Arc<Outbox>) {
        window.close();
        self.windows.lock().all.retain(|w| !Arc::ptr_eq(w, window));
    }

    /// The terminal as it is, for a window that has lost its place.
    pub fn snapshot(&self, window: &Outbox) -> Vec<u8> {
        let terminal = self.terminal.lock();
        window.found();
        terminal.snapshot()
    }

    pub fn resize(&self, size: Size) -> io::Result<()> {
        let mut terminal = self.terminal.lock();
        let old = terminal.size();
        terminal.resize(terminal_size(size));
        let new = terminal.size();
        if new == old {
            return Ok(());
        }
        for window in &self.windows.lock().all {
            window.push(Item::Resize(size));
        }
        self.pty.resize(pty_size(new))
    }

    pub fn close(&self) {
        self.pty.hang_up();
    }

    #[cfg(test)]
    pub fn terminal_number(&self) -> u64 {
        self.pty.number()
    }

    /// Whether this is the terminal with that number.
    pub fn is_terminal(&self, number: Option<u64>) -> bool {
        number == Some(self.pty.number())
    }

    /// `client`: the terminal of the one who asks.
    pub fn info(&self, client: Option<u64>) -> SessionInfo {
        let shell_runs = || {
            let process = self.pty.foreground()?;
            let name = std::fs::read_to_string(format!("/proc/{process}/comm"));
            Some(name.map_or("?".into(), |name| name.trim_end().into()))
        };
        SessionInfo {
            session: self.number,
            by: self.by,
            app: self.app.clone(),
            is_here: self.is_terminal(client),
            title: self.terminal.lock().title().to_owned(),
            windows: self.windows.lock().all.len(),
            program: self.program.clone(),
            running: if self.is_own {
                Some(self.program.clone())
            } else {
                shell_runs()
            },
            // what is not UTF-8 cannot go through JSON
            directory: self.pty.directory().and_then(|d| Some(d.to_str()?.into())),
        }
    }
}

fn shell(environment: Option<&[(String, String)]>) -> String {
    let given = environment.and_then(|all| {
        let (_, value) = all.iter().find(|(name, _)| name == "SHELL")?;
        Some(value.clone())
    });
    given
        .or_else(|| std::env::var("SHELL").ok())
        .unwrap_or_else(|| "/bin/sh".into())
}

pub(crate) fn colors(theme: &Theme) -> Colors {
    let rgb = |v: u32| {
        let [_, r, g, b] = v.to_be_bytes();
        Rgb(r, g, b)
    };
    Colors::new(
        theme.palette.map(rgb),
        rgb(theme.foreground),
        rgb(theme.background),
        rgb(theme.cursor),
    )
}

pub(crate) fn terminal_size(size: Size) -> terminal::Size {
    terminal::Size {
        columns: size.columns.into(),
        rows: size.rows.into(),
        cell_width: size.cell_width.into(),
        cell_height: size.cell_height.into(),
    }
}

fn pty_size(size: terminal::Size) -> pty::Size {
    let small = |n: usize| u16::try_from(n).unwrap_or(u16::MAX);
    pty::Size {
        columns: small(size.columns),
        rows: small(size.rows),
        width: small(size.columns * size.cell_width as usize),
        height: small(size.rows * size.cell_height as usize),
    }
}
