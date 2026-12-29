//! A program in a terminal of its own.

use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::process::{Pid, PidfdFlags, Signal, pidfd_open};
use rustix::pty::{OpenptFlags, grantpt, ioctl_tiocgptpeer, openpt, unlockpt};
use rustix::termios::{
    InputModes, OptionalActions, Winsize, tcgetattr, tcgetpgrp, tcsetattr, tcsetwinsize,
};
use std::fs::File;
use std::io::{self, ErrorKind, Read, Write};
use std::os::fd::OwnedFd;
use std::os::unix::fs::MetadataExt;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, Command};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::Duration;

pub struct Pty {
    master: File,
    child: Arc<Mutex<Child>>,
    pid: Pid,
    /// The number of the device the program has.
    number: u64,
}

#[derive(Clone, Copy, Debug)]
pub struct Size {
    pub columns: u16,
    pub rows: u16,
    /// Of the whole terminal, in pixels.
    pub width: u16,
    pub height: u16,
}

/// A program that is asked to leave gets this long to save its work.
const TIME_TO_LEAVE: Duration = Duration::from_millis(if cfg!(test) { 300 } else { 3000 });
/// What a program has written before it left comes at once, or not at all:
/// others it has left behind may go on writing for ever.
const LAST_WORDS: usize = 1 << 20;

impl Pty {
    /// Starts the program. `TERM` is one that every server knows.
    pub fn open(mut command: Command, size: Size) -> io::Result<Pty> {
        let flags = OpenptFlags::RDWR | OpenptFlags::NOCTTY | OpenptFlags::CLOEXEC;
        let master = openpt(flags)?;
        grantpt(&master)?;
        unlockpt(&master)?;
        let slave = ioctl_tiocgptpeer(&master, flags)?;
        rustix::io::ioctl_fionbio(&master, true)?;
        tcsetwinsize(&slave, winsize(size))?;
        // else Backspace takes half of a letter that is not English
        let mut modes = tcgetattr(&slave)?;
        modes.input_modes |= InputModes::IUTF8;
        tcsetattr(&slave, OptionalActions::Now, &modes)?;
        let number = File::from(slave.try_clone()?).metadata()?.rdev();
        command
            .stdin(slave.try_clone()?)
            .stdout(slave.try_clone()?)
            .stderr(slave)
            .env("TERM", "xterm-256color")
            .env("COLORTERM", "truecolor")
            .env("TERM_PROGRAM", "omniterm")
            .env_remove("COLUMNS")
            .env_remove("LINES");
        // SAFETY: between fork and exec only calls are made that POSIX allows
        // there, and none allocates or takes a lock.
        #[expect(unsafe_code, reason = "a session can only be begun after the fork")]
        unsafe {
            command.pre_exec(|| {
                usual_signals()?;
                rustix::process::setsid()?;
                rustix::process::ioctl_tiocsctty(rustix::stdio::stdin())?;
                Ok(())
            });
        }
        let child = command.spawn()?;
        Ok(Pty {
            master: master.into(),
            number,
            pid: Pid::from_child(&child),
            child: Arc::new(Mutex::new(child)),
        })
    }

    /// Reads end when the program has left. What it has left behind in the
    /// background does not hold the terminal open.
    pub fn reader(&self) -> io::Result<impl Read + Send + 'static> {
        Ok(Reader {
            master: self.master.try_clone()?,
            process: pidfd_open(self.pid, PidfdFlags::empty())?,
            last_words: LAST_WORDS,
        })
    }

    pub fn writer(&self) -> io::Result<impl Write + Send + 'static> {
        Ok(Writer(self.master.try_clone()?))
    }

    pub fn resize(&self, size: Size) -> io::Result<()> {
        Ok(tcsetwinsize(&self.master, winsize(size))?)
    }

    /// The process that has the terminal now, if it is not the one that was
    /// started here: what a shell runs.
    pub fn foreground(&self) -> Option<i32> {
        let group = tcgetpgrp(&self.master).ok()?;
        (group != self.pid).then(|| group.as_raw_nonzero().get())
    }

    pub fn number(&self) -> u64 {
        self.number
    }

    /// Where the program is now.
    pub fn directory(&self) -> Option<PathBuf> {
        let process = self.pid.as_raw_nonzero();
        std::fs::read_link(format!("/proc/{process}/cwd")).ok()
    }

    /// Asks the program to leave, and makes it if it does not.
    pub fn hang_up(&self) {
        if !self.signal(Signal::HUP) {
            return;
        }
        // one that is stopped could not hear it
        self.signal(Signal::CONT);
        let Ok(process) = pidfd_open(self.pid, PidfdFlags::empty()) else {
            return;
        };
        let (process_of, pid) = (self.child.clone(), self.pid);
        thread::spawn(move || {
            let time = Timespec {
                tv_sec: TIME_TO_LEAVE.as_secs() as i64,
                tv_nsec: TIME_TO_LEAVE.subsec_nanos().into(),
            };
            _ = poll(&mut [PollFd::new(&process, PollFlags::IN)], Some(&time));
            signal(&process_of, pid, Signal::KILL);
            // nobody else would take its last word, and it would stay a zombie
            _ = lock(&process_of).wait();
        });
    }

    fn signal(&self, what: Signal) -> bool {
        signal(&self.child, self.pid, what)
    }
}

impl Drop for Pty {
    /// A closed terminal hangs up, as a modem did.
    fn drop(&mut self) {
        self.hang_up();
    }
}

fn lock(child: &Mutex<Child>) -> MutexGuard<'_, Child> {
    child.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Gives every signal its usual effect. One that is ignored or blocked stays
/// so for the program that is started, and a daemon started by a script with
/// `&` ignores Ctrl+C: bash would then start programs it cannot stop.
///
/// Called between fork and exec: only what POSIX allows there.
fn usual_signals() -> io::Result<()> {
    // SAFETY: the set is made by `sigemptyset` before it is read, and no
    // handler is put in place.
    #[expect(unsafe_code, reason = "no safe crate does this after a fork")]
    unsafe {
        for signal in 1..=libc::SIGRTMAX() {
            // KILL and STOP cannot be changed, and need not be
            libc::signal(signal, libc::SIG_DFL);
        }
        let mut none = std::mem::MaybeUninit::uninit();
        if libc::sigemptyset(none.as_mut_ptr()) != 0
            || libc::sigprocmask(libc::SIG_SETMASK, none.as_ptr(), std::ptr::null_mut()) != 0
        {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

/// To the program and what it has started in its group. False: it has left,
/// and its number may belong to another one.
fn signal(process: &Mutex<Child>, pid: Pid, what: Signal) -> bool {
    let mut process = lock(process);
    let runs = matches!(process.try_wait(), Ok(None));
    runs && rustix::process::kill_process_group(pid, what).is_ok()
}

/// The number of the terminal a process belongs to; None: it has none.
pub fn terminal_of(process: i32) -> Option<u64> {
    let stat = std::fs::read_to_string(format!("/proc/{process}/stat")).ok()?;
    // the name in brackets can have anything in it, brackets too
    let (_, rest) = stat.rsplit_once(')')?;
    // state, parent, group, session, terminal
    let number = rest.split_whitespace().nth(4)?.parse::<i32>().ok()?;
    (number != 0).then_some(u64::from(number as u32))
}

fn winsize(size: Size) -> Winsize {
    Winsize {
        ws_row: size.rows,
        ws_col: size.columns,
        ws_xpixel: size.width,
        ws_ypixel: size.height,
    }
}

struct Reader {
    master: File,
    process: OwnedFd,
    last_words: usize,
}

impl Reader {
    /// Waits for output or for the end of the program: which of them came.
    fn wait(&self) -> io::Result<(bool, bool)> {
        let look = |time: Option<&Timespec>| loop {
            let mut both = [
                PollFd::new(&self.master, PollFlags::IN),
                PollFd::new(&self.process, PollFlags::IN),
            ];
            match poll(&mut both, time) {
                Ok(_) => return Ok(both.map(|fd| !fd.revents().is_empty()).into()),
                Err(rustix::io::Errno::INTR) => {}
                Err(e) => return Err(io::Error::from(e)),
            }
        };
        match look(None)? {
            // it may have written between the two looks and left
            (false, true) => look(Some(&Timespec::default())),
            both => Ok(both),
        }
    }
}

impl Read for Reader {
    /// As much as there is: Linux gives 4 KiB at a time, and to take a flood
    /// in such small pieces costs more than to understand it.
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        const EIO: i32 = 5;
        let (mut have, mut closed) = (0, false);
        while have == 0 && !closed {
            let (output, left) = self.wait()?;
            if !output || left && self.last_words == 0 {
                return Ok(0);
            }
            while have < buffer.len() && !closed {
                match self.master.read(&mut buffer[have..]) {
                    Ok(0) => closed = true,
                    Ok(n) => have += n,
                    Err(e) if e.kind() == ErrorKind::Interrupted => {}
                    Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                    // Linux says so when nobody has the other side open
                    Err(e) if e.raw_os_error() == Some(EIO) => closed = true,
                    Err(e) => return Err(e),
                }
            }
            if left {
                self.last_words = self.last_words.saturating_sub(have);
            }
        }
        Ok(have)
    }
}

/// The two ends share one description, so writes do not wait by themselves.
struct Writer(File);

impl Write for Writer {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        loop {
            match self.0.write(bytes) {
                Err(e) if e.kind() == ErrorKind::WouldBlock => {
                    let room = PollFd::new(&self.0, PollFlags::OUT);
                    match poll(&mut [room], None) {
                        Ok(_) | Err(rustix::io::Errno::INTR) => {}
                        Err(e) => return Err(e.into()),
                    }
                }
                done => return done,
            }
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::within;
    use std::os::unix::process::ExitStatusExt;
    use std::process::ExitStatus;

    const SIZE: Size = Size {
        columns: 91,
        rows: 33,
        width: 910,
        height: 660,
    };

    fn shell(script: &str) -> Pty {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", script]);
        Pty::open(command, SIZE).unwrap()
    }

    fn all(pty: &Pty) -> String {
        rest(pty.reader().unwrap())
    }

    fn rest(mut reader: impl Read + Send + 'static) -> String {
        within(move || {
            let mut out = vec![];
            reader.read_to_end(&mut out).unwrap();
            String::from_utf8(out).unwrap()
        })
    }

    /// Reads up to the line `ready`, which may come in parts.
    fn until_ready<R: Read + Send + 'static>(mut reader: R) -> R {
        within(move || {
            let mut line = vec![];
            while !line.ends_with(b"\r\n") {
                let mut byte = [0];
                reader.read_exact(&mut byte).unwrap();
                line.extend(byte);
            }
            assert_eq!(line, b"ready\r\n");
            reader
        })
    }

    fn status(pty: &Pty) -> ExitStatus {
        let child = pty.child.clone();
        within(move || lock(&child).wait().unwrap())
    }

    #[test]
    fn a_program_sees_a_terminal_of_the_right_size() {
        let pty = shell("stty size; tty; echo $TERM; exit 3");
        let out = all(&pty);
        assert!(out.starts_with("33 91\r\n/dev/pts/"), "{out:?}");
        assert!(out.ends_with("xterm-256color\r\n"), "{out:?}");
        assert_eq!(status(&pty).code(), Some(3));
    }

    #[test]
    fn a_process_is_found_in_its_terminal() {
        let pty = shell("echo ready; exec sleep 5");
        until_ready(pty.reader().unwrap());
        let pid = pty.pid.as_raw_nonzero().get();
        assert_eq!(terminal_of(pid), Some(pty.number()));
        assert_eq!(terminal_of(1), None);
        assert_eq!(terminal_of(i32::MAX), None);
    }

    #[test]
    fn backspace_takes_a_whole_letter_of_any_language() {
        let pty = shell("read line; echo \"[$line]\"");
        pty.writer()
            .unwrap()
            .write_all("дa\u{7f}ё\u{7f}\n".as_bytes())
            .unwrap();
        assert!(all(&pty).ends_with("[д]\r\n"));
    }

    #[test]
    fn control_c_reaches_the_program() {
        let pty = shell("trap 'echo caught; exit 0' INT; echo ready; while :; do sleep 0.05; done");
        let reader = until_ready(pty.reader().unwrap());
        pty.writer().unwrap().write_all(b"\x03").unwrap();
        assert!(rest(reader).contains("caught"));
        assert!(status(&pty).success());
    }

    #[test]
    fn a_program_does_not_inherit_what_the_daemon_ignores() {
        let command = |script: &str| {
            let mut command = Command::new("/bin/sh");
            command.args(["-c", script]);
            // SAFETY: only calls that are allowed between fork and exec.
            #[expect(unsafe_code)]
            unsafe {
                // runs before what `Pty::open` adds, as if it had been so
                // since the daemon was started: `omniterm &` in a script
                command.pre_exec(|| {
                    let mut all = std::mem::zeroed();
                    libc::sigfillset(&mut all);
                    libc::sigprocmask(libc::SIG_BLOCK, &all, std::ptr::null_mut());
                    for signal in 1..=libc::SIGRTMAX() {
                        libc::signal(signal, libc::SIG_IGN);
                    }
                    Ok(())
                });
            }
            command
        };
        let script = "exec grep -E '^Sig(Ign|Blk)' /proc/self/status";
        let pty = Pty::open(command(script), SIZE).unwrap();
        // 32, 33 and with musl 34 are what libc keeps for its threads. It lets
        // nobody change them, so they stay as whoever started all this has
        // left them: GitHub Actions has them ignored.
        let of_libc = 0b111_u64 << 31;
        let told = all(&pty);
        let masks = told.lines().map(|line| {
            let mask = line.split_whitespace().next_back().unwrap();
            u64::from_str_radix(mask, 16).unwrap() & !of_libc
        });
        assert_eq!(masks.collect::<Vec<_>>(), [0, 0], "{told}");

        // Ctrl+C ends a program that does nothing about it. It must run
        // already: a shell that is just about to start it would put the signal
        // off until the program ends
        let pty = Pty::open(command("exec sleep 30"), SIZE).unwrap();
        let name = format!("/proc/{}/comm", pty.pid.as_raw_nonzero());
        let begun = std::time::Instant::now();
        while std::fs::read_to_string(&name).unwrap() != "sleep\n" {
            assert!(begun.elapsed() < Duration::from_secs(20));
            thread::sleep(Duration::from_millis(1));
        }
        pty.writer().unwrap().write_all(b"\x03").unwrap();
        assert_eq!(status(&pty).signal(), Some(libc::SIGINT));
    }

    #[test]
    fn a_closed_terminal_ends_its_programs() {
        let pty = shell("echo ready; exec sleep 100");
        let reader = until_ready(pty.reader().unwrap());
        drop(pty);
        assert_eq!(rest(reader), "");
    }

    #[test]
    fn a_program_that_will_not_leave_is_made_to() {
        let pty = shell("trap '' HUP; echo ready; while :; do sleep 0.05; done");
        let reader = until_ready(pty.reader().unwrap());
        pty.hang_up();
        assert_eq!(rest(reader), "");
    }

    #[test]
    fn what_is_left_in_the_background_does_not_hold_the_terminal() {
        let begun = std::time::Instant::now();
        assert_eq!(all(&shell("sleep 20 & echo bye")), "bye\r\n");
        // not even one that writes as long as there is anyone to read
        let out = all(&shell(
            "trap '' HUP; (while echo noise; do :; done) & echo bye",
        ));
        assert!(out.contains("bye"));
        assert!(begun.elapsed() < Duration::from_secs(10));
    }

    #[test]
    fn a_shell_is_told_from_what_it_runs() {
        let pty = shell("read x; set -m; sleep 20; echo done");
        assert_eq!(pty.foreground(), None);
        pty.writer().unwrap().write_all(b"\n").unwrap();
        let begun = std::time::Instant::now();
        while pty.foreground().is_none() {
            assert!(begun.elapsed() < Duration::from_secs(5));
            thread::sleep(Duration::from_millis(5));
        }
    }
}
