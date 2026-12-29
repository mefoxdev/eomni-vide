//! The other side of the daemon: what the app needs to show a session.

use crate::place;
use crate::server::{invalid, receive, send};
use crate::session::{colors, terminal_size};
use omni_proto::frame::{self, MAX_PAYLOAD};
use omni_proto::{Action, Frame, Kind, Message, Open, SessionInfo, Size, Theme, VERSION};
use omni_term::terminal::{Event, Terminal};
use parking_lot::{Mutex, MutexGuard};
use serde_json::Value;
use std::collections::HashMap;
use std::fs::File;
use std::io::{self, BufReader, ErrorKind};
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

/// Bytes of output that may be on their way to one terminal. More would make
/// what is seen late, fewer would make the daemon wait.
const WINDOW: u32 = 512 << 10;
/// The history of a terminal has a limit, and so has the sum of its parts.
const MAX_SNAPSHOT: usize = 1 << 30;
const TIME_TO_START: Duration = Duration::from_secs(5);

/// Connects to the daemon and begins to talk; starts it if there is none.
pub fn reach<T>(
    directory: &Path,
    mut command: Command,
    talk: impl Fn(UnixStream) -> io::Result<T>,
) -> io::Result<T> {
    let begun = Instant::now();
    let mut started: Option<Child> = None;
    loop {
        let error = match place::connect(directory).and_then(&talk) {
            Ok(talk) => return Ok(talk),
            Err(e) if e.kind() == ErrorKind::InvalidData => return Err(e),
            // there is none, or it was just about to leave
            Err(e) => e,
        };
        if begun.elapsed() > TIME_TO_START {
            return Err(error);
        }
        let runs = started
            .as_mut()
            .is_some_and(|child| matches!(child.try_wait(), Ok(None)));
        if !runs {
            let mut log = File::options();
            let log = log.create(true).append(true).open(directory.join("log"))?;
            let silent = command.stdin(Stdio::null()).stdout(Stdio::null());
            started = Some(silent.stderr(log).spawn()?);
        }
        thread::sleep(Duration::from_millis(5));
    }
}

/// A connection to the daemon.
pub struct Link {
    to: Mutex<UnixStream>,
    waiting: Mutex<Waiting>,
    last_request: AtomicU64,
    last_stream: AtomicU32,
}

type Answer = Result<Value, String>;

/// Whom to give what comes. Nobody waits any more after the end.
#[derive(Default)]
struct Waiting {
    answers: HashMap<u64, async_channel::Sender<Answer>>,
    streams: HashMap<u32, mpsc::Sender<Frame>>,
    is_over: bool,
}

impl Link {
    /// Connects, and starts the daemon with `command` if there is none.
    pub fn open(directory: &Path, command: Command) -> io::Result<Arc<Link>> {
        reach(directory, command, Link::new)
    }

    pub fn new(stream: UnixStream) -> io::Result<Arc<Link>> {
        let mut to = stream.try_clone()?;
        let mut from = BufReader::with_capacity(1 << 17, stream);
        send(&mut to, &Message::Hello { version: VERSION })?;
        match receive(&mut from)? {
            Some(Message::Hello { version: VERSION }) => {}
            Some(Message::Hello { version }) => {
                return Err(invalid(format!(
                    "the daemon speaks protocol {version}, this is {VERSION}"
                )));
            }
            None => return Err(ErrorKind::ConnectionReset.into()),
            Some(_) => return Err(invalid("the daemon did not say hello")),
        }
        let link = Arc::new(Link {
            to: Mutex::new(to),
            waiting: Mutex::default(),
            last_request: AtomicU64::new(0),
            last_stream: AtomicU32::new(0),
        });
        let reading = Arc::downgrade(&link);
        thread::spawn(move || {
            loop {
                let frame = Frame::read(&mut from);
                let Some(link) = reading.upgrade() else {
                    return;
                };
                let taken = match frame {
                    Ok(Some(frame)) => link.take(frame).is_ok(),
                    _ => false,
                };
                if !taken {
                    // whoever waits learns of the end by its channel
                    *link.waiting.lock() = Waiting {
                        is_over: true,
                        ..Waiting::default()
                    };
                    return;
                }
            }
        });
        Ok(link)
    }

    fn take(&self, frame: Frame) -> io::Result<()> {
        let mut waiting = self.waiting.lock();
        if frame.stream != frame::CONTROL {
            if frame.kind == Kind::Close {
                waiting.streams.remove(&frame.stream);
            } else if let Some(stream) = waiting.streams.get(&frame.stream) {
                _ = stream.send(frame);
            }
            return Ok(());
        }
        let (id, answer) = match Message::from_frame(&frame)? {
            Message::Done { id, result } => (id, Ok(result)),
            Message::Failed { id, error } => (id, Err(error)),
            _ => return Err(invalid("the daemon may only answer")),
        };
        if let Some(asked) = waiting.answers.remove(&id) {
            _ = asked.try_send(answer);
        }
        Ok(())
    }

    /// Whether the daemon is still there.
    pub fn is_over(&self) -> bool {
        self.waiting.lock().is_over
    }

    /// Asks for an action. The channel closes without an answer when the
    /// daemon is gone.
    pub fn ask(&self, action: &Action) -> async_channel::Receiver<Answer> {
        let (tell, answer) = async_channel::bounded(1);
        let id = self.last_request.fetch_add(1, Ordering::Relaxed);
        {
            let mut waiting = self.waiting.lock();
            if waiting.is_over {
                return answer;
            }
            waiting.answers.insert(id, tell);
        }
        let sent = Message::request(id, action)
            .map_err(io::Error::from)
            .and_then(|message| send(&mut *self.to.lock(), &message));
        if sent.is_err() {
            self.waiting.lock().answers.remove(&id);
        }
        answer
    }

    pub async fn sessions(&self) -> Result<Vec<SessionInfo>, String> {
        let mut answer = said(self.ask(&Action::SessionList).recv().await)?;
        serde_json::from_value(answer["sessions"].take()).map_err(|e| e.to_string())
    }

    /// Starts a program in a new session: its number.
    pub async fn start(&self, open: Open) -> Result<u64, String> {
        let answer = said(self.ask(&Action::SessionOpen(open)).recv().await)?;
        let number = answer["session"].as_u64();
        number.ok_or_else(|| "the daemon gave no number".into())
    }

    fn write(&self, stream: u32, kind: Kind, payload: &[u8]) {
        // when the daemon is gone the thread that reads tells of it
        _ = frame::write(&mut *self.to.lock(), stream, kind, payload);
    }
}

fn said(answer: Result<Answer, async_channel::RecvError>) -> Answer {
    answer.unwrap_or_else(|_| Err("the daemon is gone".into()))
}

/// The thread that reads would wait for ever.
impl Drop for Link {
    fn drop(&mut self) {
        _ = self.to.lock().shutdown(Shutdown::Both);
    }
}

/// A session as a window sees it: a copy of its terminal, kept up to date on a
/// thread of its own. A flood never waits for the window, nor the window for it.
pub struct Session {
    pub terminal: Arc<Mutex<Terminal>>,
    /// Has a word when there is something new, and closes with the program.
    /// Many changes make one word.
    pub changed: async_channel::Receiver<()>,
    pub events: async_channel::Receiver<Event>,
    /// None: there is no program, only a picture.
    remote: Option<Remote>,
}

struct Remote {
    link: Arc<Link>,
    number: u64,
    stream: u32,
}

const PENDING_EVENTS: usize = 256;
/// The window waits while so many bytes are understood: well under a tenth of
/// a millisecond.
const PART: usize = 8 << 10;

impl Session {
    pub fn attach(link: &Arc<Link>, number: u64, theme: Theme) -> Session {
        // nobody sees it: a snapshot takes its place
        let size = Size {
            columns: 80,
            rows: 24,
            cell_width: 8,
            cell_height: 16,
        };
        let empty = Terminal::new(terminal_size(size), 0, colors(&theme));
        let terminal = Arc::new(Mutex::new(empty));
        let (wake, changed) = async_channel::bounded(1);
        let (tell, events) = async_channel::bounded(PENDING_EVENTS);
        let (sender, frames) = mpsc::channel();
        let stream = 1 + link.last_stream.fetch_add(1, Ordering::Relaxed);
        {
            let mut waiting = link.waiting.lock();
            if !waiting.is_over {
                waiting.streams.insert(stream, sender);
            }
        }
        let copy = Copy {
            terminal: terminal.clone(),
            theme: theme.clone(),
            link: Arc::downgrade(link),
            stream,
            parts: vec![],
            used: 0,
            wake,
            tell,
        };
        thread::spawn(move || copy.keep(frames));
        // an error means there is no such session: the stream never begins,
        // and the one who asked for it hears of the end
        let answer = link.ask(&Action::SessionAttach {
            session: number,
            stream,
            theme,
            input: true,
        });
        let asked = Arc::downgrade(link);
        thread::spawn(move || {
            if !matches!(answer.recv_blocking(), Ok(Ok(_)))
                && let Some(link) = asked.upgrade()
            {
                link.waiting.lock().streams.remove(&stream);
            }
        });
        link.write(stream, Kind::Credit, &WINDOW.to_le_bytes());
        Session {
            terminal,
            changed,
            events,
            remote: Some(Remote {
                link: link.clone(),
                number,
                stream,
            }),
        }
    }

    /// A terminal with nothing behind it, for a demonstration.
    pub fn still(
        size: Size,
        history: u32,
        theme: &Theme,
        fill: impl FnOnce(&mut Terminal),
    ) -> Session {
        let mut terminal = Terminal::new(terminal_size(size), history as usize, colors(theme));
        fill(&mut terminal);
        let (wake, changed) = async_channel::bounded(1);
        let (tell, events) = async_channel::bounded(1);
        // nobody will ever say anything
        std::mem::forget((wake, tell));
        Session {
            terminal: Arc::new(Mutex::new(terminal)),
            changed,
            events,
            remote: None,
        }
    }

    /// Types it in the terminal.
    pub fn write(&self, bytes: &[u8]) {
        if let Some(remote) = &self.remote {
            for part in bytes.chunks(MAX_PAYLOAD) {
                remote.link.write(remote.stream, Kind::Data, part);
            }
        }
    }

    /// The copy here takes the new size when it comes back with the output.
    pub fn resize(&self, size: Size) {
        match &self.remote {
            Some(remote) => {
                let session = remote.number;
                remote.link.ask(&Action::SessionResize { session, size });
            }
            None => self.terminal.lock().resize(terminal_size(size)),
        }
    }

    /// Ends the program.
    pub fn close(&self) {
        if let Some(remote) = &self.remote {
            let session = remote.number;
            remote.link.ask(&Action::SessionClose { session });
        }
    }

    pub fn number(&self) -> Option<u64> {
        self.remote.as_ref().map(|remote| remote.number)
    }
}

/// The program goes on without the window.
impl Drop for Session {
    fn drop(&mut self) {
        if let Some(Remote { link, stream, .. }) = &self.remote {
            link.waiting.lock().streams.remove(stream);
            link.write(*stream, Kind::Close, &[]);
        }
    }
}

/// The thread that keeps the copy.
struct Copy {
    terminal: Arc<Mutex<Terminal>>,
    theme: Theme,
    link: std::sync::Weak<Link>,
    stream: u32,
    /// What has come of a snapshot.
    parts: Vec<u8>,
    /// Bytes taken since the last credit.
    used: u32,
    wake: async_channel::Sender<()>,
    tell: async_channel::Sender<Event>,
}

impl Copy {
    fn keep(mut self, frames: mpsc::Receiver<Frame>) {
        for frame in frames {
            if let Err(e) = self.take(frame) {
                eprintln!("omni: a session cannot be shown: {e}");
                return;
            }
        }
    }

    fn take(&mut self, frame: Frame) -> io::Result<()> {
        match frame.kind {
            Kind::Data => self.output(&frame.payload),
            Kind::Resize => {
                let size = Size::from_bytes(&frame.payload);
                let size = size.ok_or_else(|| invalid("a size is four numbers"))?;
                self.terminal.lock().resize(terminal_size(size));
            }
            Kind::Snapshot => {
                if self.parts.len() + frame.payload.len() > MAX_SNAPSHOT {
                    return Err(invalid("the snapshot is too long"));
                }
                self.parts.extend(frame.payload);
                return Ok(());
            }
            Kind::Restore => {
                let whole = Terminal::restore(&std::mem::take(&mut self.parts));
                let mut whole = whole.ok_or_else(|| invalid("the snapshot is broken"))?;
                whole.set_theme(colors(&self.theme));
                *self.terminal.lock() = whole;
            }
            _ => return Err(invalid("the daemon may not send this in a stream")),
        }
        _ = self.wake.try_send(());
        Ok(())
    }

    fn output(&mut self, bytes: &[u8]) {
        for part in bytes.chunks(PART) {
            let mut terminal = self.terminal.lock();
            terminal.feed(part);
            // the daemon has answered already
            terminal.take_replies();
            let news = terminal.take_events();
            // the window waits for the lock: let it have its turn
            MutexGuard::unlock_fair(terminal);
            for event in news {
                _ = self.tell.try_send(event);
            }
        }
        self.used += bytes.len() as u32;
        if self.used >= WINDOW / 4
            && let Some(link) = self.link.upgrade()
        {
            let used = std::mem::take(&mut self.used);
            link.write(self.stream, Kind::Credit, &used.to_le_bytes());
        }
    }
}
