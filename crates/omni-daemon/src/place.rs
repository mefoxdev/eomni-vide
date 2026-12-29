//! Where the daemon is found: a socket in a directory nobody else can enter.

use rustix::process::{Uid, getuid};
use std::fs::{DirBuilder, File, TryLockError};
use std::io::{self, ErrorKind};
use std::os::unix::fs::{DirBuilderExt, MetadataExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};

/// The directory of the present user, made if there is none.
pub fn directory() -> io::Result<PathBuf> {
    let path = match std::env::var_os("XDG_RUNTIME_DIR") {
        Some(runtime) if Path::new(&runtime).is_absolute() => PathBuf::from(runtime).join("omni"),
        _ => std::env::temp_dir().join(format!("omni-{}", getuid().as_raw())),
    };
    match DirBuilder::new().mode(0o700).create(&path) {
        Err(e) if e.kind() != ErrorKind::AlreadyExists => return Err(e),
        _ => {}
    }
    check(&path)?;
    Ok(path)
}

/// Somebody else could have made it first, or a link to elsewhere.
fn check(directory: &Path) -> io::Result<()> {
    let found = std::fs::symlink_metadata(directory)?;
    let is_ours = found.uid() == getuid().as_raw() && found.mode() & 0o077 == 0;
    if found.is_dir() && is_ours {
        return Ok(());
    }
    let what = format!(
        "{} must be a directory only you can enter",
        directory.display()
    );
    Err(io::Error::new(ErrorKind::PermissionDenied, what))
}

fn socket(directory: &Path) -> PathBuf {
    directory.join("socket")
}

/// The place of a running daemon, which it holds until it ends.
pub struct Place {
    pub listener: UnixListener,
    socket: PathBuf,
    /// Locked: there is one daemon for a user.
    _lock: File,
}

impl Place {
    /// None: there is a daemon already.
    pub fn take(directory: &Path) -> io::Result<Option<Place>> {
        let lock = File::create(directory.join("lock"))?;
        match lock.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => return Ok(None),
            Err(TryLockError::Error(e)) => return Err(e),
        }
        let socket = socket(directory);
        // left by a daemon that was killed: the lock says that none is alive
        match std::fs::remove_file(&socket) {
            Err(e) if e.kind() != ErrorKind::NotFound => return Err(e),
            _ => {}
        }
        Ok(Some(Place {
            listener: UnixListener::bind(&socket)?,
            socket,
            _lock: lock,
        }))
    }

    /// Nobody can come any more.
    pub fn leave(&self) {
        _ = std::fs::remove_file(&self.socket);
    }
}

pub fn connect(directory: &Path) -> io::Result<UnixStream> {
    let stream = UnixStream::connect(socket(directory))?;
    check_peer(&stream)?;
    Ok(stream)
}

/// The process that answers at the socket.
pub fn holder(directory: &Path) -> io::Result<i32> {
    let stream = UnixStream::connect(socket(directory))?;
    let peer = rustix::net::sockopt::socket_peercred(&stream)?;
    Ok(peer.pid.as_raw_nonzero().get())
}

/// The directory should be enough; the kernel is asked too.
pub fn check_peer(stream: &UnixStream) -> io::Result<()> {
    let peer = rustix::net::sockopt::socket_peercred(stream)?;
    if same(peer.uid) {
        return Ok(());
    }
    let what = "the other side of the socket is another user";
    Err(io::Error::new(ErrorKind::PermissionDenied, what))
}

fn same(user: Uid) -> bool {
    user == getuid()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::os::unix::fs::{PermissionsExt, symlink};
    use std::sync::atomic::{AtomicU32, Ordering};

    /// A directory for one test, gone with it.
    pub struct Scratch(pub PathBuf);

    impl Scratch {
        pub fn new() -> Scratch {
            static NUMBER: AtomicU32 = AtomicU32::new(0);
            let number = NUMBER.fetch_add(1, Ordering::Relaxed);
            let name = format!("omni-test-{}-{number}", std::process::id());
            let path = std::env::temp_dir().join(name);
            DirBuilder::new().mode(0o700).create(&path).unwrap();
            Scratch(path)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            for name in ["socket", "lock", "link"] {
                _ = std::fs::remove_file(self.0.join(name));
            }
            _ = std::fs::remove_dir(&self.0);
        }
    }

    #[test]
    fn there_is_one_daemon_and_a_dead_one_leaves_the_place() {
        let scratch = Scratch::new();
        let first = Place::take(&scratch.0).unwrap().unwrap();
        assert!(Place::take(&scratch.0).unwrap().is_none());
        connect(&scratch.0).unwrap();
        // killed: the socket stays, the lock does not
        drop(first);
        assert!(socket(&scratch.0).exists());
        // a program another test starts at this moment holds the lock too,
        // until it has become itself
        let second = std::iter::repeat_with(|| Place::take(&scratch.0).unwrap())
            .inspect(|place| {
                if place.is_none() {
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
            })
            .take(400)
            .find_map(|place| place)
            .unwrap();
        connect(&scratch.0).unwrap();
        second.leave();
        assert!(connect(&scratch.0).is_err());
    }

    #[test]
    fn a_directory_others_can_enter_is_refused() {
        let scratch = Scratch::new();
        check(&scratch.0).unwrap();
        let link = scratch.0.join("link");
        symlink(&scratch.0, &link).unwrap();
        assert!(check(&link).is_err());
        let open = std::fs::Permissions::from_mode(0o755);
        std::fs::set_permissions(&scratch.0, open).unwrap();
        assert!(check(&scratch.0).is_err());
    }
}
