//! A program in a terminal of its own.

use rustix::process::{Pid, Signal};
use rustix::pty::{OpenptFlags, grantpt, ioctl_tiocgptpeer, openpt, unlockpt};
use rustix::termios::{InputModes, OptionalActions, Winsize, tcgetattr, tcsetattr, tcsetwinsize};
use std::fs::File;
use std::io::{self, ErrorKind, Read};
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, ExitStatus};

pub struct Pty {
    master: File,
    child: Child,
}

#[derive(Clone, Copy, Debug)]
pub struct Size {
    pub columns: u16,
    pub rows: u16,
    /// Of the whole terminal, in pixels.
    pub width: u16,
    pub height: u16,
}

impl Pty {
    /// Starts the program. `TERM` is one that every server knows.
    pub fn open(mut command: Command, size: Size) -> io::Result<Pty> {
        let flags = OpenptFlags::RDWR | OpenptFlags::NOCTTY | OpenptFlags::CLOEXEC;
        let master = openpt(flags)?;
        grantpt(&master)?;
        unlockpt(&master)?;
        let slave = ioctl_tiocgptpeer(&master, flags)?;
        tcsetwinsize(&slave, winsize(size))?;
        // else Backspace takes half of a letter that is not English
        let mut modes = tcgetattr(&slave)?;
        modes.input_modes |= InputModes::IUTF8;
        tcsetattr(&slave, OptionalActions::Now, &modes)?;
        command
            .stdin(slave.try_clone()?)
            .stdout(slave.try_clone()?)
            .stderr(slave)
            .env("TERM", "xterm-256color")
            .env("COLORTERM", "truecolor")
            .env_remove("COLUMNS")
            .env_remove("LINES");
        // SAFETY: between fork and exec only two system calls are made, and
        // neither allocates nor takes a lock.
        #[expect(unsafe_code, reason = "a session can only be begun after the fork")]
        unsafe {
            command.pre_exec(|| {
                rustix::process::setsid()?;
                rustix::process::ioctl_tiocsctty(rustix::stdio::stdin())?;
                Ok(())
            });
        }
        let child = command.spawn()?;
        Ok(Pty {
            master: master.into(),
            child,
        })
    }

    /// Reads end when the last program in the terminal has left.
    pub fn reader(&self) -> io::Result<impl Read + Send + 'static> {
        Ok(Reader(self.master.try_clone()?))
    }

    pub fn writer(&self) -> io::Result<File> {
        self.master.try_clone()
    }

    pub fn resize(&self, size: Size) -> io::Result<()> {
        Ok(tcsetwinsize(&self.master, winsize(size))?)
    }

    pub fn wait(&mut self) -> io::Result<ExitStatus> {
        self.child.wait()
    }
}

impl Drop for Pty {
    /// A closed terminal hangs up, as a modem did.
    fn drop(&mut self) {
        if let Ok(None) = self.child.try_wait()
            && let Some(pid) = Pid::from_raw(self.child.id() as i32)
        {
            // it may have left by itself a moment ago
            _ = rustix::process::kill_process_group(pid, Signal::HUP);
        }
    }
}

fn winsize(size: Size) -> Winsize {
    Winsize {
        ws_row: size.rows,
        ws_col: size.columns,
        ws_xpixel: size.width,
        ws_ypixel: size.height,
    }
}

struct Reader(File);

impl Read for Reader {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        const EIO: i32 = 5;
        loop {
            return match self.0.read(buffer) {
                // Linux says so when nobody has the other side open
                Err(e) if e.raw_os_error() == Some(EIO) => Ok(0),
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                other => other,
            };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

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
        let mut out = vec![];
        pty.reader().unwrap().read_to_end(&mut out).unwrap();
        String::from_utf8(out).unwrap()
    }

    #[test]
    fn a_program_sees_a_terminal_of_the_right_size() {
        let mut pty = shell("stty size; tty; echo $TERM; exit 3");
        let out = all(&pty);
        assert!(out.starts_with("33 91\r\n/dev/pts/"), "{out:?}");
        assert!(out.ends_with("xterm-256color\r\n"), "{out:?}");
        assert_eq!(pty.wait().unwrap().code(), Some(3));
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
        let mut pty =
            shell("trap 'echo caught; exit 0' INT; echo ready; while :; do sleep 0.05; done");
        let mut reader = pty.reader().unwrap();
        let mut buffer = [0; 64];
        let n = reader.read(&mut buffer).unwrap();
        assert_eq!(&buffer[..n], b"ready\r\n");
        pty.writer().unwrap().write_all(b"\x03").unwrap();
        assert!(all(&pty).contains("caught"));
        assert!(pty.wait().unwrap().success());
    }

    #[test]
    fn a_closed_terminal_ends_its_programs() {
        let pty = shell("echo ready; exec sleep 100");
        let mut reader = pty.reader().unwrap();
        let mut buffer = [0; 64];
        assert_eq!(reader.read(&mut buffer).unwrap(), b"ready\r\n".len());
        drop(pty);
        assert_eq!(reader.read(&mut buffer).unwrap(), 0);
    }
}
