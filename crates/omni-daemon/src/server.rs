//! The daemon: it holds the sessions and serves whoever connects.

use crate::outbox::{Item, Next, Outbox, Signal};
use crate::place::{self, Place};
use crate::session::Session;
use omni_proto::frame::{self, CONTROL, MAX_PAYLOAD};
use omni_proto::{Action, Frame, Kind, Message, Opener, VERSION};
use parking_lot::Mutex;
use serde_json::{Value, json};
use std::collections::{BTreeMap, VecDeque};
use std::io::{self, BufReader, ErrorKind, Read, Write};
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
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
    idle: Box<dyn Fn() + Send + Sync>,
}

#[derive(Default)]
struct State {
    sessions: BTreeMap<u64, Arc<Session>>,
    /// Numbers are never given twice.
    last: u64,
    clients: usize,
}

impl Daemon {
    /// `idle` is called when the last session has ended and the last client
    /// has gone.
    pub fn new(idle: impl Fn() + Send + Sync + 'static) -> Arc<Daemon> {
        Arc::new(Daemon {
            state: Mutex::default(),
            idle: Box::new(idle),
        })
    }

    /// Speaks with a client on threads of its own.
    pub fn serve(self: &Arc<Self>, stream: UnixStream) {
        let daemon = self.clone();
        daemon.state.lock().clients += 1;
        thread::spawn(move || {
            // Everyone who comes through this socket is the person: the agent
            // will be a part of the daemon and will not need one.
            if let Err(e) = Client::speak(&daemon, stream, Opener::Person) {
                eprintln!("omnid: {e}");
            }
            daemon.change(|state| state.clients -= 1);
        });
    }

    fn change<T>(&self, change: impl FnOnce(&mut State) -> T) -> T {
        let mut state = self.state.lock();
        let result = change(&mut state);
        let is_idle = state.clients == 0 && state.sessions.is_empty();
        drop(state);
        if is_idle {
            (self.idle)();
        }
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
                let infos: Vec<_> = all.iter().map(|session| session.info()).collect();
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
                let session = Session::open(number, client.who, open, ended).map_err(said)?;
                state.last = number;
                state.sessions.insert(number, session);
                Ok(json!({ "session": number }))
            }
            Action::SessionAttach {
                session,
                stream,
                theme,
                input,
            } => {
                let session = self.session(session)?;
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
                    credit: AtomicI64::new(0),
                };
                streams.insert(stream, Arc::new(stream_of));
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
        }
    }
}

/// One connection.
struct Client {
    who: Opener,
    messages: Mutex<VecDeque<Message>>,
    streams: Mutex<BTreeMap<u32, Arc<Stream>>>,
    gone: AtomicBool,
    wake: Arc<Signal>,
}

struct Stream {
    session: Arc<Session>,
    outbox: Arc<Outbox>,
    input: bool,
    /// Bytes the client is ready for.
    credit: AtomicI64,
}

const LAST_WORDS: Duration = Duration::from_secs(1);

impl Client {
    fn speak(daemon: &Arc<Daemon>, stream: UnixStream, who: Opener) -> io::Result<()> {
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
        let client = Arc::new(Client {
            who,
            messages: Mutex::default(),
            streams: Mutex::default(),
            gone: AtomicBool::new(false),
            wake: Arc::default(),
        });
        let writer = client.clone();
        let writes = thread::spawn(move || {
            if writer.write(&mut to).is_err() {
                // the thread that reads must learn of it
                _ = to.shutdown(Shutdown::Both);
            }
        });
        let result = client.read(daemon, &mut from);

        for (_, stream) in std::mem::take(&mut *client.streams.lock()) {
            stream.session.detach(&stream.outbox);
        }
        // it may have said all it had to say and still wait for the answers,
        // but it is not waited for if it does not take them
        _ = stream.set_write_timeout(Some(LAST_WORDS));
        client.gone.store(true, Ordering::Relaxed);
        client.wake.raise();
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
                Kind::Data if stream.input => stream.session.type_in(frame.payload),
                Kind::Credit => {
                    let more = frame.payload.try_into().map(u32::from_le_bytes);
                    let more = more.map_err(|_| invalid("a credit is a number"))?;
                    stream.credit.fetch_add(more.into(), Ordering::Relaxed);
                    self.wake.raise();
                }
                Kind::Close => {
                    self.streams.lock().remove(&frame.stream);
                    stream.session.detach(&stream.outbox);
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
        self.messages.lock().pop_front()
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
