//! The terminal the program runs in: taken over at the start and given back
//! as it was.

use crate::features::Features;
use crate::input::{Decoder, Event};
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::io::Errno;
use rustix::termios::{OptionalActions, Termios, isatty, tcgetattr, tcgetwinsize, tcsetattr};
use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM, SIGWINCH};
use signal_hook::low_level::pipe;
use std::fs::File;
use std::io::{self, ErrorKind, Read, Write};
use std::os::unix::net::UnixStream;
use std::thread;
use std::time::{Duration, Instant};

/// In cells; the cell in pixels, 0 when the terminal does not tell.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Size {
    pub columns: u16,
    pub rows: u16,
    pub cell_width: u16,
    pub cell_height: u16,
}

pub struct Tty {
    file: File,
    before: Termios,
    decoder: Decoder,
}

/// A terminal far away answers late, one that knows nothing never does.
const TIME_TO_ANSWER: Duration = Duration::from_secs(1);
/// After this long Escape was a key and not the beginning of something.
const TIME_OF_ESCAPE: Duration = Duration::from_millis(40);

/// All that `enter` has begun, in the opposite order. What the terminal does
/// not know it leaves alone.
const LEAVE: &str = "\x1b[<u\x1b[?2004l\x1b[?1004l\x1b[?1003l\x1b[?1002l\x1b[?1006l\
    \x1b[0 q\x1b[m\x1b[?25h\x1b[?1049l\x1b[23;2t";

impl Tty {
    pub fn open() -> io::Result<Tty> {
        let file = File::options().read(true).write(true).open("/dev/tty");
        let file = file.map_err(|_| io::Error::other("there is no terminal to draw in"))?;
        if !isatty(&file) {
            return Err(io::Error::other("there is no terminal to draw in"));
        }
        let before = tcgetattr(&file)?;
        let mut raw = before.clone();
        raw.make_raw();
        tcsetattr(&file, OptionalActions::Now, &raw)?;
        Ok(Tty {
            file,
            before,
            decoder: Decoder::default(),
        })
    }

    pub fn size(&self) -> io::Result<Size> {
        let size = tcgetwinsize(&self.file)?;
        let (columns, rows) = (size.ws_col.max(1), size.ws_row.max(1));
        Ok(Size {
            columns,
            rows,
            cell_width: size.ws_xpixel / columns,
            cell_height: size.ws_ypixel / rows,
        })
    }

    /// Asks the terminal what it can do. What was typed meanwhile is lost: it
    /// was meant for the program before.
    pub fn ask(&mut self) -> io::Result<Features> {
        self.write(Features::questions().as_bytes())?;
        let mut features = Features::default();
        let end = Instant::now() + TIME_TO_ANSWER;
        let mut buffer = [0; 4096];
        loop {
            let left = end.saturating_duration_since(Instant::now());
            if !wait(&mut [PollFd::new(&self.file, PollFlags::IN)], Some(left))? {
                return Ok(features);
            }
            let count = self.file.read(&mut buffer)?;
            if count == 0 {
                return Err(ErrorKind::UnexpectedEof.into());
            }
            for event in self.decoder.feed(&buffer[..count]) {
                if let Event::Answer(answer) = event
                    && !features.hear(answer)
                {
                    return Ok(features);
                }
            }
        }
    }

    /// Takes over the whole screen, the keys and the mouse.
    pub fn enter(&mut self, features: &Features) -> io::Result<()> {
        // a message must not be lost on a screen that is about to go
        let print = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            _ = File::options()
                .write(true)
                .open("/dev/tty")
                .and_then(|mut tty| tty.write_all(LEAVE.as_bytes()));
            print(info);
        }));
        self.write(b"\x1b[22;2t\x1b[?1049h\x1b[?1006h\x1b[?1002h\x1b[?1004h\x1b[?2004h")?;
        if features.keyboard {
            self.decoder.is_exact = true;
            self.write(b"\x1b[>31u")?;
        }
        Ok(())
    }

    /// Hears the terminal on a thread of its own until `tell` says no.
    pub fn listen(&mut self, tell: impl Fn(Event) -> bool + Send + 'static) -> io::Result<()> {
        let mut file = self.file.try_clone()?;
        let mut decoder = std::mem::take(&mut self.decoder);
        let (mut resized, resize) = UnixStream::pair()?;
        let (left, leave) = UnixStream::pair()?;
        pipe::register(SIGWINCH, resize)?;
        for signal in [SIGTERM, SIGHUP, SIGINT] {
            pipe::register(signal, leave.try_clone()?)?;
        }
        resized.set_nonblocking(true)?;
        thread::spawn(move || {
            let mut buffer = vec![0; 1 << 16];
            loop {
                let mut all = [&file as &dyn std::os::fd::AsFd, &resized, &left]
                    .map(|fd| PollFd::from_borrowed_fd(fd.as_fd(), PollFlags::IN));
                let time = decoder.is_waiting().then_some(TIME_OF_ESCAPE);
                let events = match wait(&mut all, time) {
                    Ok(false) => decoder.settle(),
                    Err(_) => vec![Event::Leave],
                    Ok(true) => {
                        let [typed, resize, leave] = all.map(|fd| !fd.revents().is_empty());
                        let mut events = vec![];
                        if typed {
                            match file.read(&mut buffer) {
                                Ok(n @ 1..) => events = decoder.feed(&buffer[..n]),
                                _ => events.push(Event::Leave),
                            }
                        }
                        if resize {
                            _ = resized.read(&mut buffer);
                            events.push(Event::Resize);
                        }
                        if leave {
                            events.push(Event::Leave);
                        }
                        events
                    }
                };
                for event in events {
                    let is_last = event == Event::Leave;
                    if !tell(event) || is_last {
                        return;
                    }
                }
            }
        });
        Ok(())
    }

    pub fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.file.write_all(bytes)
    }
}

impl Drop for Tty {
    fn drop(&mut self) {
        _ = self.write(LEAVE.as_bytes());
        _ = tcsetattr(&self.file, OptionalActions::Flush, &self.before);
    }
}

/// False: the time is over.
fn wait(fds: &mut [PollFd], time: Option<Duration>) -> io::Result<bool> {
    let time = time.map(|time| Timespec {
        tv_sec: time.as_secs() as i64,
        tv_nsec: time.subsec_nanos().into(),
    });
    loop {
        match poll(fds, time.as_ref()) {
            Ok(count) => return Ok(count > 0),
            Err(Errno::INTR) => {}
            Err(e) => return Err(e.into()),
        }
    }
}
