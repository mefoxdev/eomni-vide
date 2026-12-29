//! The daemon and a window, talking through a real socket.

use crate::client::{Link, Session};
use crate::server::{Daemon, receive, send};
use omni_proto::{Action, Arrangement, Message, Open, Reach, Size, Theme, VERSION};
use serde_json::json;
use std::io::ErrorKind;
use std::os::unix::net::UnixStream;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::task::{Context, Poll, Waker};
use std::time::{Duration, Instant};

const NO_LAYOUTS: [serde_json::Value; 0] = [];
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

/// The two ends of a connection. A read from this one gives up in time.
fn pair() -> (UnixStream, UnixStream) {
    let (here, there) = UnixStream::pair().unwrap();
    here.set_read_timeout(Some(TIME)).unwrap();
    (here, there)
}

fn link(daemon: &Arc<Daemon>) -> Arc<Link> {
    let (here, there) = UnixStream::pair().unwrap();
    daemon.serve(there);
    Link::new(here).unwrap()
}

fn start(link: &Link, script: &str) -> u64 {
    let open = Open {
        app: "test".into(),
        size: SIZE,
        history: 1000,
        theme: theme(),
        program: Some(["/bin/sh", "-c", script].map(String::from).into()),
        environment: None,
        directory: Some("/".into()),
    };
    finish(link.start(open)).unwrap().unwrap().session
}

/// Nothing here takes so long, even on a busy machine.
const TIME: Duration = Duration::from_secs(20);

/// Does it on another thread, and does not wait for ever: a mistake must be
/// seen as one and not as a test that hangs.
pub fn within<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> T {
    let (tell, done) = channel();
    let thread = std::thread::spawn(move || _ = tell.send(work()));
    match done.recv_timeout(TIME) {
        Ok(result) => result,
        Err(RecvTimeoutError::Timeout) => panic!("it took longer than {TIME:?}"),
        // it has failed by itself: so does the test
        Err(RecvTimeoutError::Disconnected) => match thread.join() {
            Err(panic) => std::panic::resume_unwind(panic),
            Ok(()) => unreachable!("it has said nothing"),
        },
    }
}

fn finish<T>(work: impl Future<Output = T>) -> T {
    let mut work = std::pin::pin!(work);
    let begun = Instant::now();
    loop {
        let mut context = Context::from_waker(Waker::noop());
        match work.as_mut().poll(&mut context) {
            Poll::Ready(done) => return done,
            Poll::Pending => assert!(begun.elapsed() < TIME, "there was no answer"),
        }
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn wait(what: &str, mut done: impl FnMut() -> bool) {
    let begun = Instant::now();
    while !done() {
        assert!(begun.elapsed() < TIME, "waited for: {what}");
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
    let window = Session::attach(&first, number, theme(), false);
    wait_for(&window, "50\n");
    window.write(b"one\r");
    wait_for(&window, "got one");
    // the window dies without a word
    here.shutdown(std::net::Shutdown::Both).unwrap();
    wait("the window to notice", || window.changed.is_closed());
    assert!(first.is_over());
    let second = link(&daemon);
    wait("the first window to be forgotten", || {
        finish(second.sessions()).unwrap()[0].windows == 0
    });
    let window = Session::attach(&second, number, theme(), false);
    wait_for(&window, "got one");
    // with the history that was above the screen
    assert!(text(&window).starts_with("1\n2\n3\n"), "{}", text(&window));
    window.write(b"two\r");
    wait_for(&window, "then two");
    // the program has ended, and the window hears of it
    wait("the end", || window.changed.is_closed());
    assert_eq!(finish(second.sessions()).unwrap(), []);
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
    let windows = [(); 2].map(|()| Session::attach(&link, number, theme(), false));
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
        Session::attach(&link, number, theme(), false),
        Session::attach(&link, number, theme(), false),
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
    let windows = [(); 2].map(|()| Session::attach(&link, number, theme(), false));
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
    let (mut to, there) = pair();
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
        nested: false,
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
    let window = Session::attach(&link, number, theme(), false);
    wait_for(&window, "ready");
    let info = finish(link.sessions()).unwrap().remove(0);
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
        let (mut to, there) = pair();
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
    let (mut to, there) = pair();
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
    assert!(finish(number.recv()).unwrap().is_err());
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
    assert_eq!((VERSION, bytes.len(), sum), (4, 1872, 651770963));
}

#[test]
fn the_order_of_tabs_waits_for_the_next_window() {
    let daemon = daemon();
    let link_of = || link(&daemon);
    let keeper = link_of();
    // a tab need not be a terminal
    let mine = json!({"tabs": [{"kind": "editor", "path": "/etc/hosts"}], "shown": 0});
    for app in ["omni", "omniterm"] {
        let window = link_of();
        window.save_layout(app, json!("an old one"));
        window.save_layout(
            app,
            if app == "omni" {
                mine.clone()
            } else {
                json!(7)
            },
        );
        // the answer to this shows that the ones before have arrived
        finish(window.sessions()).unwrap();
        assert_eq!(finish(keeper.take_layouts(app)).unwrap(), NO_LAYOUTS);
    }
    let mut found = vec![];
    wait("the window to be gone", || {
        found.extend(finish(keeper.take_layouts("omni")).unwrap());
        !found.is_empty()
    });
    assert_eq!(found, [mine]);
    assert_eq!(finish(keeper.take_layouts("omni")).unwrap(), NO_LAYOUTS);
    wait("the other app", || {
        finish(keeper.take_layouts("omniterm")).unwrap() == [json!(7)]
    });
}

#[test]
fn who_watches_hears_of_every_change() {
    let daemon = daemon();
    let link = link(&daemon);
    let changed = link.watch();
    let heard = |what: &str| wait(what, || changed.try_recv().is_ok());
    let number = start(&link, "read x; printf '\\033]0;new name\\007'; read x");
    heard("a new session");
    let window = Session::attach(&link, number, theme(), false);
    wait("one window", || {
        finish(link.sessions()).unwrap()[0].windows == 1
    });
    window.write(b"\r");
    wait("the title", || {
        _ = changed.try_recv();
        finish(link.sessions()).unwrap()[0].title == "new name"
    });
    while changed.try_recv().is_ok() {}
    window.write(b"\r");
    heard("the end");
    wait("no sessions", || {
        finish(link.sessions()).unwrap().is_empty()
    });
}

/// A client that runs in this session.
fn inside(daemon: &Arc<Daemon>, number: u64) -> Arc<Link> {
    let (here, there) = UnixStream::pair().unwrap();
    let terminal = daemon.session(number).unwrap().terminal_number();
    daemon.serve_from(there, Some(terminal));
    Link::new(here).unwrap()
}

/// Who asks for panes says only which, and the daemon finds out the rest.
#[test]
fn panes_are_wanted_from_the_omni_that_shows_the_terminal() {
    let daemon = daemon();
    let want = |link: &Link, arrangement| -> Reach {
        let asked = link.ask(&Action::PaneOpen { arrangement });
        let mut answer = finish(asked.recv()).unwrap().unwrap();
        serde_json::from_value(answer["reach"].take()).unwrap()
    };
    let reach = |link: &Link| -> Reach {
        let mut answer = finish(link.ask(&Action::PaneReach).recv())
            .unwrap()
            .unwrap();
        serde_json::from_value(answer["reach"].take()).unwrap()
    };
    let (first, second) = (link(&daemon), link(&daemon));
    let numbers = [(); 2].map(|()| start(&first, "read x; exec sleep 20"));
    let shell = inside(&daemon, numbers[0]);
    // nobody shows it, a window without panes shows it, and at last omni does
    assert_eq!(want(&shell, Arrangement::One), Reach::Unseen);
    let plain = link(&daemon);
    let _window = Session::attach(&plain, numbers[0], theme(), false);
    let shown = [&first, &second].map(|link| Session::attach(link, numbers[0], theme(), true));
    finish(second.sessions()).unwrap();
    assert_eq!(want(&shell, Arrangement::One), Reach::Unseen);
    assert_eq!(reach(&shell), Reach::Unseen);
    let wishes = [&first, &second].map(|link| finish(link.serve_panes()).unwrap());
    // to ask is not to wish
    assert_eq!(
        (reach(&shell), reach(&first)),
        (Reach::Told, Reach::Outside)
    );
    assert!(finish(second.sessions()).is_ok());
    assert!(wishes.iter().all(|wishes| wishes.is_empty()));

    // of two it is the one a person has typed in
    for (typed, wishes) in shown.iter().zip(&wishes) {
        typed.write(b"x");
        wait("what was typed", || {
            want(&shell, Arrangement::VDouble) == Reach::Told && wishes.try_recv().is_ok()
        });
    }
    assert_eq!(want(&shell, Arrangement::HDouble), Reach::Told);
    wait("the last wish", || {
        wishes[1].try_recv() == Ok((numbers[0], Arrangement::HDouble))
    });

    // elsewhere the wish means nothing
    assert_eq!(want(&first, Arrangement::One), Reach::Outside);
    let other = inside(&daemon, numbers[1]);
    assert_eq!(want(&other, Arrangement::One), Reach::Unseen);
    // a program that asks without end is refused, and omni is not drowned
    let many = (0..5000).map(|_| {
        shell.ask(&Action::PaneOpen {
            arrangement: Arrangement::One,
        })
    });
    let answers: Vec<_> = many.collect();
    assert!(answers.iter().all(|answer| finish(answer.recv()).is_ok()));
    assert!(finish(second.sessions()).is_ok());
}

#[test]
fn a_session_never_shows_itself() {
    let daemon = daemon();
    let outside = link(&daemon);
    let numbers = [(); 3].map(|()| start(&outside, "exec sleep 20"));
    let inside = |number| inside(&daemon, number);
    let [a, b, c] = numbers;
    let (in_a, in_b, in_c) = (inside(a), inside(b), inside(c));
    let shows = |link: &Arc<Link>, number, nested| {
        let window = Session::attach(link, number, theme(), nested);
        let begun = Instant::now();
        while begun.elapsed() < Duration::from_millis(400) {
            if window.changed.is_closed() {
                return None;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        Some(window)
    };
    assert!(shows(&in_a, a, true).is_none(), "itself");
    let _first = shows(&in_a, b, true).expect("another one");
    let _second = shows(&in_b, c, true).expect("one more");
    assert!(shows(&in_c, a, true).is_none(), "itself through two others");
    // a window with a screen of its own can show anything
    assert!(shows(&in_c, a, false).is_some());
    let here = finish(in_b.sessions()).unwrap();
    let here: Vec<_> = here.iter().filter(|s| s.is_here).collect();
    assert_eq!((here.len(), here[0].session), (1, b));
    for number in numbers {
        finish(
            outside
                .ask(&Action::SessionClose { session: number })
                .recv(),
        )
        .unwrap()
        .unwrap();
    }
}
