//! omnid: one program for the admin's machine and for a server.

use omni_daemon::client::reach;
use omni_daemon::{place, server};
use omni_proto::VERSION;
use std::io::{self, Read, Write};
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::process::{Command, ExitCode};
use std::thread;

const USAGE: &str = "usage: omnid command
  daemon     hold the sessions of this user, until there are none
  stdio      speak with the daemon through stdin and stdout; start it if needed
  --version";

fn main() -> ExitCode {
    match std::env::args().nth(1).as_deref() {
        Some("daemon") => server::main(),
        Some("stdio") => match join() {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("omnid: {e}");
                ExitCode::FAILURE
            }
        },
        Some("--version") => {
            println!("omnid {} (protocol {VERSION})", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        _ => {
            eprintln!("{USAGE}");
            ExitCode::from(2)
        }
    }
}

/// Joins stdin and stdout to the socket: this end of `ssh host omnid stdio`.
fn join() -> io::Result<()> {
    let mut command = Command::new(std::env::current_exe()?);
    command.arg("daemon");
    let daemon = reach(&place::directory()?, command, Ok)?;
    let (from, to) = (daemon.try_clone()?, daemon);
    thread::spawn(move || {
        _ = pass(&mut io::stdin().lock(), &mut &to);
        _ = UnixStream::shutdown(&to, Shutdown::Write);
    });
    pass(&mut &from, &mut io::stdout().lock())
}

fn pass(from: &mut impl Read, to: &mut impl Write) -> io::Result<()> {
    let mut buffer = vec![0; 1 << 16];
    loop {
        match from.read(&mut buffer)? {
            0 => return Ok(()),
            n => to.write_all(&buffer[..n])?,
        }
        to.flush()?;
    }
}
