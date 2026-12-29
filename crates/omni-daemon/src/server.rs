//! The daemon: it holds the sessions and serves whoever connects.

use crate::outbox::{Item, Next, Outbox, Signal};
use crate::place::{self, Place};
use crate::pty::terminal_of;
use crate::session::Session;
use omni_proto::frame::{self, CONTROL, MAX_PAYLOAD};
use omni_proto::{Action, Arrangement, Frame, Kind, Message, Opener, Reach, VERSION};
use parking_lot::Mutex;
use serde_json::{Value, json};
use std::collections::{BTreeMap, VecDeque};
use std::io::{self, BufReader, ErrorKind, Read, Write};
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::thread;
use std::time::Duration;

/// The whole life of the daemon, away from the terminal and the directory it
/// was started in.
pub fn main() -> ExitCode {
    // fails when it is so already
    _ = rustix::process::setsid();
    _ = std::env::set_current_dir("/");
    match place::directory().and_then(|directory| run(&directory)) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => {
            eprintln!("omnid: it runs already");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("omnid: {e}");
            ExitCode::FAILURE
        }
    }
}

/// Runs until there is neither a session nor a client. False: there is a
/// daemon already.
fn run(directory: &Path) -> io::Result<bool> {
    let Some(place) = Place::take(directory)? else {
        return Ok(false);
    };
    let place = Arc::new(place);
    let leaving = place.clone();
    let daemon = Daemon::new(move || {
        leaving.leave();
        std::process::exit(0);
    });
    for stream in place.listener.incoming() {
        match stream.and_then(|s| place::check_peer(&s).map(|()| s)) {
            Ok(stream) => daemon.serve(stream),
            Err(e) => eprintln!("omnid: a connection was refused: {e}"),
        }
    }
    Ok(true)
}

pub struct Daemon {
    state: Mutex<State>,
    /// Counts what is typed, in any session.
    typed: AtomicU64,
    idle: Box<dyn Fn() + Send + Sync>,
}

#[derive(Default)]
struct State {
    sessions: BTreeMap<u64, Arc<Session>>,
    /// Numbers are never given twice.
    last: u64,
    clients: Vec<Arc<Client>>,
    /// Of windows that have gone: the app and what it wants to find again.
    layouts: VecDeque<(String, Value)>,
}

/// Nobody comes for more.
const MAX_LAYOUTS: usize = 64;
/// Wishes for panes that omni has not heard yet. A program can have many.
const MAX_WISHES: usize = 16;

impl Daemon {
    /// `idle` is called when the last session has ended and the last client
    /// has gone.
    pub fn new(idle: impl Fn() + Send + Sync + 'static) -> Arc<Daemon> {
        Arc::new(Daemon {
            state: Mutex::default(),
            typed: AtomicU64::new(0),
            idle: Box::new(idle),
        })
    }

    /// Speaks with a client on threads of its own.
    pub fn serve(self: &Arc<Self>, stream: UnixStream) {
        let terminal = terminal_of_peer(&stream);
        self.serve_from(stream, terminal);
    }

    /// `terminal`: the one the client runs in.
    pub(crate) fn serve_from(self: &Arc<Self>, stream: UnixStream, terminal: Option<u64>) {
        let daemon = self.clone();
        // Everyone who comes through this socket is the person: the agent
        // will be a part of the daemon and will not need one.
        let client = Arc::new(Client::new(Opener::Person, terminal));
        daemon.state.lock().clients.push(client.clone());
        thread::spawn(move || {
            match client.speak(&daemon, stream) {
                // it has gone with something still on its way to it
                Err(e) if e.kind() != ErrorKind::ConnectionReset => eprintln!("omnid: {e}"),
                _ => {}
            }
            daemon.change(|state| {
                state.clients.retain(|c| !Arc::ptr_eq(c, &client));
                if let Some(layout) = client.layout.lock().take() {
                    state.layouts.push_back(layout);
                }
                if state.layouts.len() > MAX_LAYOUTS {
                    state.layouts.pop_front();
                }
            });
        });
    }

    /// Those who watch are told that the list of sessions is another one.
    fn tell(&self) {
        for client in &self.state.lock().clients {
            if client.watches.load(Ordering::Relaxed) {
                client.changed.store(true, Ordering::Relaxed);
                client.wake.raise();
            }
        }
    }

    /// Whether a client in this session would see itself in that one: the one
    /// may show the other through any number of clients between them.
    fn shows_itself(&self, terminal: Option<u64>, session: &Arc<Session>) -> bool {
        let clients = self.state.lock().clients.clone();
        let mut seen: Vec<Arc<Session>> = vec![];
        let mut next = vec![session.clone()];
        while let Some(session) = next.pop() {
            if session.is_terminal(terminal) {
                return true;
            }
            if seen.iter().any(|s| s.number == session.number) {
                continue;
            }
            for client in clients.iter().filter(|c| session.is_terminal(c.terminal)) {
                let streams = client.streams.lock();
                let nested = streams.values().filter(|stream| stream.nested);
                next.extend(nested.map(|stream| stream.session.clone()));
            }
            seen.push(session);
        }
        false
    }

    /// The session of this terminal, and the omni that shows it. Several may:
    /// then it is the one typed in last. An error: there is none.
    fn omni_at(&self, terminal: Option<u64>) -> Result<(u64, Arc<Client>), Reach> {
        let (session, clients) = {
            let state = self.state.lock();
            let mut sessions = state.sessions.values();
            let is_it = |session: &&Arc<Session>| session.is_terminal(terminal);
            let session = sessions.find(is_it).ok_or(Reach::Outside)?;
            (session.number, state.clients.clone())
        };
        let shown = clients.iter().filter_map(|client| {
            let streams = client.streams.lock();
            let own = streams.values().filter(|s| s.session.number == session);
            let typed = own
                .map(|stream| stream.typed.load(Ordering::Relaxed))
                .max()?;
            let serves = client.serves.load(Ordering::Relaxed);
            serves.then_some((typed, client))
        });
        let last = shown.max_by_key(|(typed, _)| *typed);
        let (_, client) = last.ok_or(Reach::Unseen)?;
        Ok((session, client.clone()))
    }

    /// Tells the omni that shows this terminal that more of them are wanted
    /// beside it.
    fn want_panes(&self, terminal: Option<u64>, arrangement: Arrangement) -> Result<Reach, String> {
        let (session, client) = match self.omni_at(terminal) {
            Ok(there) => there,
            Err(reach) => return Ok(reach),
        };
        let mut messages = client.messages.lock();
        let is_wish = |message: &&Message| matches!(message, Message::Pane { .. });
        if messages.iter().filter(is_wish).count() >= MAX_WISHES {
            return Err("omni does not answer".into());
        }
        messages.push_back(Message::Pane {
            session,
            arrangement,
        });
        drop(messages);
        client.wake.raise();
        Ok(Reach::Told)
    }

    fn change<T>(&self, change: impl FnOnce(&mut State) -> T) -> T {
        let mut state = self.state.lock();
        let result = change(&mut state);
        let is_idle = state.clients.is_empty() && state.sessions.is_empty();
        drop(state);
        if is_idle {
            (self.idle)();
        }
        self.tell();
        result
    }

    pub(crate) fn session(&self, number: u64) -> Result<Arc<Session>, String> {
        let found = self.state.lock().sessions.get(&number).cloned();
        found.ok_or_else(|| format!("there is no session {number}"))
    }

    fn act(self: &Arc<Self>, client: &Client, action: Action) -> Result<Value, String> {
        let said = |e: io::Error| e.to_string();
        match action {
            Action::SessionList => {
                let all: Vec<_> = self.state.lock().sessions.values().cloned().collect();
                let infos: Vec<_> = all.iter().map(|s| s.info(client.terminal)).collect();
                Ok(json!({ "sessions": infos }))
            }
            Action::SessionOpen(open) => {
                // the lock is held: the session cannot end before it is known
                let mut state = self.state.lock();
                let number = state.last + 1;
                let daemon = self.clone();
                let ended = move |session: &Session| {
                    daemon.change(|state| state.sessions.remove(&session.number));
                };
                let teller = Arc::downgrade(self);
                let renamed = move || {
                    if let Some(daemon) = teller.upgrade() {
                        daemon.tell();
                    }
                };
                let session = Session::open(number, client.who, open, renamed, ended);
                let session = session.map_err(said)?;
                state.last = number;
                state.sessions.insert(number, session);
                drop(state);
                self.tell();
                Ok(json!({ "session": number }))
            }
            Action::SessionAttach {
                session,
                stream,
                theme,
                input,
                nested,
            } => {
                let session = self.session(session)?;
                if nested && self.shows_itself(client.terminal, &session) {
                    return Err("this session shows the one that asks for it".into());
                }
                let mut streams = client.streams.lock();
                if stream == CONTROL || streams.contains_key(&stream) {
                    return Err(format!("stream {stream} is taken"));
                }
                let outbox = Arc::new(Outbox::new(client.wake.clone()));
                session.attach(outbox.clone(), &theme);
                let stream_of = Stream {
                    session,
                    outbox,
                    input,
                    nested,
                    credit: AtomicI64::new(0),
                    typed: AtomicU64::new(0),
                };
                streams.insert(stream, Arc::new(stream_of));
                drop(streams);
                self.tell();
                Ok(Value::Null)
            }
            Action::SessionResize { session, size } => {
                self.session(session)?.resize(size).map_err(said)?;
                Ok(Value::Null)
            }
            Action::SessionClose { session } => {
                self.session(session)?.close();
                Ok(Value::Null)
            }
            Action::SessionWatch => {
                client.watches.store(true, Ordering::Relaxed);
                Ok(Value::Null)
            }
            Action::PaneOpen { arrangement } => {
                let reach = self.want_panes(client.terminal, arrangement)?;
                Ok(json!({ "reach": reach }))
            }
            Action::PaneReach => {
                let reach = self.omni_at(client.terminal).err();
                Ok(json!({ "reach": reach.unwrap_or(Reach::Told) }))
            }
            Action::PaneServe => {
                client.serves.store(true, Ordering::Relaxed);
                Ok(Value::Null)
            }
            Action::LayoutSave { app, layout } => {
                *client.layout.lock() = Some((app, layout));
                Ok(Value::Null)
            }
            Action::LayoutTake { app } => {
                let mut state = self.state.lock();
                let all = std::mem::take(&mut state.layouts);
                let (own, others): (Vec<_>, Vec<_>) = all.into_iter().partition(|(a, _)| *a == app);
                state.layouts = others.into();
                let own: Vec<_> = own.into_iter().map(|(_, layout)| layout).collect();
                Ok(json!({ "layouts": own }))
            }
        }
    }
}

/// One connection.
struct Client {
    who: Opener,
    /// The terminal it runs in.
    terminal: Option<u64>,
    watches: AtomicBool,
    /// It can open panes.
    serves: AtomicBool,
    /// The list has changed, and it was not told of it yet.
    changed: AtomicBool,
    layout: Mutex<Option<(String, Value)>>,
    messages: Mutex<VecDeque<Message>>,
    streams: Mutex<BTreeMap<u32, Arc<Stream>>>,
    gone: AtomicBool,
    wake: Arc<Signal>,
}

struct Stream {
    session: Arc<Session>,
    outbox: Arc<Outbox>,
    input: bool,
    nested: bool,
    /// Bytes the client is ready for.
    credit: AtomicI64,
    /// When something was typed in it last, by the count of the daemon.
    typed: AtomicU64,
}

const LAST_WORDS: Duration = Duration::from_secs(1);

impl Client {
    fn new(who: Opener, terminal: Option<u64>) -> Client {
        Client {
            who,
            terminal,
            watches: AtomicBool::new(false),
            serves: AtomicBool::new(false),
            changed: AtomicBool::new(false),
            layout: Mutex::default(),
            messages: Mutex::default(),
            streams: Mutex::default(),
            gone: AtomicBool::new(false),
            wake: Arc::default(),
        }
    }

    fn speak(self: &Arc<Self>, daemon: &Arc<Daemon>, stream: UnixStream) -> io::Result<()> {
        let mut from = BufReader::new(stream.try_clone()?);
        let mut to = stream.try_clone()?;
        send(&mut to, &Message::Hello { version: VERSION })?;
        match receive(&mut from)? {
            None => return Ok(()),
            Some(Message::Hello { version: VERSION }) => {}
            Some(Message::Hello { version }) => {
                return Err(invalid(format!(
                    "the client speaks protocol {version}, this is {VERSION}"
                )));
            }
            Some(_) => return Err(invalid("the client did not say hello")),
        }
        let writer = self.clone();
        let writes = thread::spawn(move || {
            if writer.write(&mut to).is_err() {
                // the thread that reads must learn of it
                _ = to.shutdown(Shutdown::Both);
            }
        });
        let result = self.read(daemon, &mut from);

        for (_, stream) in std::mem::take(&mut *self.streams.lock()) {
            stream.session.detach(&stream.outbox);
        }
        // it may have said all it had to say and still wait for the answers,
        // but it is not waited for if it does not take them
        _ = stream.set_write_timeout(Some(LAST_WORDS));
        self.gone.store(true, Ordering::Relaxed);
        self.wake.raise();
        _ = writes.join();
        _ = stream.shutdown(Shutdown::Both);
        result
    }

    fn read(&self, daemon: &Arc<Daemon>, from: &mut impl Read) -> io::Result<()> {
        while let Some(frame) = Frame::read(from)? {
            if frame.stream == CONTROL {
                let message = match frame.kind {
                    Kind::Message => Message::from_frame(&frame)?,
                    _ => return Err(invalid("the first stream is for messages")),
                };
                let Message::Request { id, action } = message else {
                    return Err(invalid("a client may only send requests"));
                };
                let done = match serde_json::from_value::<Action>(action) {
                    Ok(action) => daemon.act(self, action),
                    Err(e) => Err(format!("no such action: {e}")),
                };
                self.messages.lock().push_back(match done {
                    Ok(result) => Message::Done { id, result },
                    Err(error) => Message::Failed { id, error },
                });
                self.wake.raise();
                continue;
            }
            // one that has ended here may not be known to have there
            let Some(stream) = self.streams.lock().get(&frame.stream).cloned() else {
                continue;
            };
            match frame.kind {
                Kind::Data if stream.input => {
                    let count = daemon.typed.fetch_add(1, Ordering::Relaxed) + 1;
                    stream.typed.store(count, Ordering::Relaxed);
                    stream.session.type_in(frame.payload);
                }
                Kind::Credit => {
                    let more = frame.payload.try_into().map(u32::from_le_bytes);
                    let more = more.map_err(|_| invalid("a credit is a number"))?;
                    stream.credit.fetch_add(more.into(), Ordering::Relaxed);
                    self.wake.raise();
                }
                Kind::Close => {
                    self.streams.lock().remove(&frame.stream);
                    stream.session.detach(&stream.outbox);
                    daemon.tell();
                }
                _ => return Err(invalid("a client may not send this in a stream")),
            }
        }
        Ok(())
    }

    /// Sends what there is to send, a little of each stream in turn.
    fn write(&self, to: &mut impl Write) -> io::Result<()> {
        loop {
            self.wake.wait();
            let gone = self.gone.load(Ordering::Relaxed);
            loop {
                let mut idle = true;
                while let Some(message) = self.next_message() {
                    send(to, &message)?;
                    idle = false;
                }
                let streams: Vec<_> = {
                    let streams = self.streams.lock();
                    streams.iter().map(|(n, s)| (*n, s.clone())).collect()
                };
                for (number, stream) in streams {
                    if self.write_stream(number, &stream, to)? {
                        idle = false;
                    }
                }
                if idle {
                    break;
                }
            }
            if gone {
                return Ok(());
            }
        }
    }

    fn next_message(&self) -> Option<Message> {
        let message = self.messages.lock().pop_front();
        message.or_else(|| {
            let changed = self.changed.swap(false, Ordering::Relaxed);
            changed.then_some(Message::Changed)
        })
    }

    /// False: there is nothing to send, or the client is not ready.
    fn write_stream(&self, number: u32, stream: &Stream, to: &mut impl Write) -> io::Result<bool> {
        if stream.credit.load(Ordering::Relaxed) <= 0 {
            return Ok(false);
        }
        match stream.outbox.take() {
            Next::Nothing => return Ok(false),
            Next::Lost => {
                let snapshot = stream.session.snapshot(&stream.outbox);
                for part in snapshot.chunks(MAX_PAYLOAD) {
                    frame::write(to, number, Kind::Snapshot, part)?;
                }
                frame::write(to, number, Kind::Restore, &[])?;
            }
            Next::Item(Item::Output(bytes)) => {
                // a piece may be larger than what is left: it is small
                let sent = bytes.len() as i64;
                stream.credit.fetch_sub(sent, Ordering::Relaxed);
                frame::write(to, number, Kind::Data, &bytes)?;
            }
            Next::Item(Item::Resize(size)) => {
                frame::write(to, number, Kind::Resize, &size.to_bytes())?;
            }
            Next::Item(Item::End) => {
                self.streams.lock().remove(&number);
                frame::write(to, number, Kind::Close, &[])?;
            }
        }
        Ok(true)
    }
}

fn terminal_of_peer(stream: &UnixStream) -> Option<u64> {
    let peer = rustix::net::sockopt::socket_peercred(stream).ok()?;
    terminal_of(peer.pid.as_raw_nonzero().get())
}

pub(crate) fn send(to: &mut impl Write, message: &Message) -> io::Result<()> {
    message.to_frame()?.write(to)
}

pub(crate) fn receive(from: &mut impl Read) -> io::Result<Option<Message>> {
    let Some(frame) = Frame::read(from)? else {
        return Ok(None);
    };
    if frame.kind != Kind::Message || frame.stream != CONTROL {
        return Err(invalid("there are no open streams"));
    }
    Ok(Some(Message::from_frame(&frame)?))
}

pub(crate) fn invalid(what: impl Into<String>) -> io::Error {
    io::Error::new(ErrorKind::InvalidData, what.into())
}
