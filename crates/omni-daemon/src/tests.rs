//! The daemon and a window, talking through a real socket.

use crate::client::{Link, Session};
use crate::server::{Daemon, receive, send};
use omni_proto::{Action, Message, Open, Size, Theme, VERSION};
use serde_json::json;
use std::io::ErrorKind;
use std::os::unix::net::UnixStream;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

const SIZE: Size = Size {
    columns: 60,
    rows: 12,
    cell_width: 9,
    cell_height: 18,
};

fn theme() -> Theme {
    Theme {
        palette: [0x102030; 16],
        foreground: 0xffffff,
        background: 0x1e1e2e,
        cursor: 0xff0000,
    }
}

fn daemon() -> Arc<Daemon> {
    Daemon::new(|| {})
}

fn link(daemon: &Arc<Daemon>) -> Arc<Link> {
    let (here, there) = UnixStream::pair().unwrap();
    daemon.serve(there);
    Link::new(here).unwrap()
}

fn start(link: &Link, script: &str) -> u64 {
    let open = Open {
        size: SIZE,
        history: 1000,
        theme: theme(),
        program: Some(["/bin/sh", "-c", script].map(String::from).into()),
        environment: None,
        directory: Some("/".into()),
    };
    async_io(link.start(open)).unwrap()
}

/// Runs a future to its end.
fn async_io<T>(future: impl Future<Output = T>) -> T {
    use std::task::{Context, Poll, Waker};
    let mut future = std::pin::pin!(future);
    loop {
        match future
            .as_mut()
            .poll(&mut Context::from_waker(Waker::noop()))
        {
            Poll::Ready(done) => return done,
            Poll::Pending => std::thread::sleep(Duration::from_millis(1)),
        }
    }
}

fn wait(what: &str, mut done: impl FnMut() -> bool) {
    let begun = Instant::now();
    while !done() {
        assert!(
            begun.elapsed() < Duration::from_secs(20),
            "waited for: {what}"
        );
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn text(session: &Session) -> String {
    let terminal = session.terminal.lock();
    let last = terminal.grid().screen_line() + terminal.size().rows as u64;
    terminal.text((terminal.grid().first_line(), 0), (last, 0))
}

fn wait_for(session: &Session, what: &str) {
    wait(what, || text(session).contains(what));
}

/// The copy of a window and the main one are the same to the last mode.
fn wait_until_same(daemon: &Daemon, number: u64, window: &Session) {
    let main = daemon.session(number).unwrap();
    wait("the copies to be the same", || {
        let main = main.terminal.lock().snapshot();
        main == window.terminal.lock().snapshot()
    });
}

#[test]
fn a_session_outlives_its_window() {
    let daemon = daemon();
    let (here, there) = UnixStream::pair().unwrap();
    daemon.serve(there);
    let first = Link::new(here.try_clone().unwrap()).unwrap();
    let number = start(
        &first,
        "seq 1 50; read x; echo got $x; read y; echo then $y",
    );
    let window = Session::attach(&first, number, theme());
    wait_for(&window, "50\n");
    window.write(b"one\r");
    wait_for(&window, "got one");
    // the window dies without a word
    here.shutdown(std::net::Shutdown::Both).unwrap();
    wait("the window to notice", || window.changed.is_closed());
    assert!(first.is_over());
    let second = link(&daemon);
    wait("the first window to be forgotten", || {
        async_io(second.sessions()).unwrap()[0].windows == 0
    });
    let window = Session::attach(&second, number, theme());
    wait_for(&window, "got one");
    // with the history that was above the screen
    assert!(text(&window).starts_with("1\n2\n3\n"), "{}", text(&window));
    window.write(b"two\r");
    wait_for(&window, "then two");
    // the program has ended, and the window hears of it
    wait("the end", || window.changed.is_closed());
    assert_eq!(async_io(second.sessions()).unwrap(), []);
    assert!(!second.is_over());
}

#[test]
fn two_windows_and_the_daemon_see_the_same() {
    let daemon = daemon();
    let link = link(&daemon);
    // a flood with colours, and the size changes in the middle of it
    let number = start(
        &link,
        "seq -f '\u{1b}[3%gm слово %g' 1 200000; printf '\u{1b}[?1000h\u{1b}]0;name\\7end'; read x",
    );
    let windows = [(); 2].map(|()| Session::attach(&link, number, theme()));
    for columns in [40, 90, 33, 70] {
        std::thread::sleep(Duration::from_millis(5));
        windows[0].resize(Size { columns, ..SIZE });
    }
    for window in &windows {
        wait_for(window, "end");
        wait("the last size", || {
            window.terminal.lock().size().columns == 70
        });
        wait_until_same(&daemon, number, window);
        assert_eq!(window.terminal.lock().title(), "name");
    }
}

#[test]
fn a_frozen_window_does_not_stop_the_program() {
    let daemon = daemon();
    let link = link(&daemon);
    let number = start(&link, "read x; seq 1 1500000; echo end; read x");
    let (frozen, other) = (
        Session::attach(&link, number, theme()),
        Session::attach(&link, number, theme()),
    );
    other.write(b"\r");
    wait_for(&other, "100\n");
    let terminal = frozen.terminal.clone();
    let held = terminal.lock();
    wait_for(&other, "end");
    drop(held);
    wait_until_same(&daemon, number, &frozen);
}

#[test]
fn a_question_is_answered_once() {
    let daemon = daemon();
    let link = link(&daemon);
    let number = start(
        &link,
        "read x; stty raw -echo; printf '\\033[c\\033]11;?\\033\\\\'; sleep 0.3; \
         dd bs=1000 count=1 2>/dev/null | od -An -c",
    );
    let windows = [(); 2].map(|()| Session::attach(&link, number, theme()));
    windows[0].write(b"\r");
    wait("the end", || windows[1].changed.is_closed());
    let answer = text(&windows[1]);
    assert_eq!(answer.matches('?').count(), 1, "{answer}");
    // the colour of the window, not one of the daemon
    let spelled: String = answer.split_whitespace().collect();
    assert!(spelled.contains("rgb:1e1e/"), "{answer}");
}

#[test]
fn who_may_only_look_cannot_type() {
    let daemon = daemon();
    let (mut to, there) = UnixStream::pair().unwrap();
    daemon.serve(there);
    let number = start(&link(&daemon), "read x; echo got $x; read x");
    let mut from = to.try_clone().unwrap();
    assert!(matches!(
        receive(&mut from).unwrap(),
        Some(Message::Hello { .. })
    ));
    send(&mut to, &Message::Hello { version: VERSION }).unwrap();
    let attach = Action::SessionAttach {
        session: number,
        stream: 1,
        theme: theme(),
        input: false,
    };
    send(&mut to, &Message::request(1, &attach).unwrap()).unwrap();
    omni_proto::frame::write(&mut to, 1, omni_proto::Kind::Data, b"evil\r").unwrap();
    // whoever tries is not spoken with any more
    while let Ok(Some(_)) = receive(&mut from) {}
    std::thread::sleep(Duration::from_millis(50));
    let main = daemon.session(number).unwrap();
    assert_eq!(main.terminal.lock().text((0, 0), (5, 0)).trim(), "");
}

#[test]
fn closing_ends_what_runs_and_the_last_one_out_is_noticed() {
    let left = Arc::new(AtomicUsize::new(0));
    let count = left.clone();
    let daemon = Daemon::new(move || {
        count.fetch_add(1, Ordering::Relaxed);
    });
    let link = link(&daemon);
    let number = start(&link, "echo ready; exec sleep 100");
    let window = Session::attach(&link, number, theme());
    wait_for(&window, "ready");
    let info = async_io(link.sessions()).unwrap().remove(0);
    assert_eq!((info.session, info.windows), (number, 1));
    assert_eq!(info.running.as_deref(), Some("sh"));
    window.close();
    wait("the end", || window.changed.is_closed());
    drop(window);
    assert_eq!(left.load(Ordering::Relaxed), 0);
    drop(link);
    wait("the daemon to be idle", || {
        left.load(Ordering::Relaxed) == 1
    });
}

#[test]
fn a_wrong_word_does_not_end_the_connection_and_a_wrong_version_does() {
    let daemon = daemon();
    let talk = |version| {
        let (mut to, there) = UnixStream::pair().unwrap();
        daemon.serve(there);
        let mut from = to.try_clone().unwrap();
        receive(&mut from).unwrap();
        send(&mut to, &Message::Hello { version }).unwrap();
        for (id, name) in [(1, "moon.land"), (2, "session.list")] {
            let action = json!({ "name": name });
            _ = send(&mut to, &Message::Request { id, action });
        }
        let answers: Vec<_> = std::iter::from_fn(|| receive(&mut from).ok().flatten())
            .take(2)
            .collect();
        answers
    };
    // it asks, says that this was all, and waits
    let (mut to, there) = UnixStream::pair().unwrap();
    daemon.serve(there);
    send(&mut to, &Message::Hello { version: VERSION }).unwrap();
    send(&mut to, &Message::request(7, &Action::SessionList).unwrap()).unwrap();
    to.shutdown(std::net::Shutdown::Write).unwrap();
    assert!(matches!(
        receive(&mut to).unwrap(),
        Some(Message::Hello { .. })
    ));
    assert!(matches!(
        receive(&mut to).unwrap(),
        Some(Message::Done { id: 7, .. })
    ));
    assert_eq!(receive(&mut to).unwrap(), None);

    let answers = talk(VERSION);
    assert!(
        matches!(&answers[0], Message::Failed { id: 1, error } if error.contains("no such action"))
    );
    assert!(matches!(&answers[1], Message::Done { id: 2, .. }));
    assert_eq!(talk(VERSION + 1), []);

    let (here, mut there) = UnixStream::pair().unwrap();
    send(&mut there, &Message::Hello { version: 1 }).unwrap();
    let refused = Link::new(here).err().unwrap();
    assert_eq!(refused.kind(), ErrorKind::InvalidData);
    let gone = link(&daemon);
    let number = gone.ask(&Action::SessionClose { session: 77 });
    assert!(async_io(number.recv()).unwrap().is_err());
}

/// The layout of a snapshot follows from the fields of the terminal, and the
/// two sides may be of different builds. When this fails, raise `VERSION` and
/// put the new numbers here.
#[test]
fn a_new_layout_of_the_snapshot_needs_a_new_version() {
    let mut terminal = omni_term::terminal::Terminal::new(
        crate::session::terminal_size(SIZE),
        100,
        crate::session::colors(&theme()),
    );
    terminal.feed("\x1b[1;31mодин\x1b[m 漢 e\u{301}\r\n\x1b7\x1b[?1049h\x1b[>5u\x1b[4".as_bytes());
    let bytes = terminal.snapshot();
    let sum = bytes
        .iter()
        .fold(0u32, |sum, &b| sum.wrapping_mul(31).wrapping_add(b.into()));
    assert_eq!((VERSION, bytes.len(), sum), (2, 1871, 3484708173));
}
