//! omni and omniterm as one application: how `install.sh` puts them in their
//! place and takes them away, and what the command `term` does then.
//!
//! omniterm is a script here that tells how it was called: no window opens.

use omni_daemon::client::{Link, Session, wait};
use omni_proto::{Arrangement, Open, Size, Theme};
use std::fs;
use std::io;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt, symlink};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

const WINDOW: &str = "#!/bin/sh\necho \"window: $*\"\n";
/// All that the script needs besides a shell.
const TOOLS: [&str; 11] = [
    "cat",
    "chmod",
    "cp",
    "dirname",
    "ln",
    "mkdir",
    "mv",
    "readlink",
    "rm",
    "rmdir",
    "sha256sum",
];

/// A machine with nothing but this application, gone with the test.
struct Machine {
    root: PathBuf,
    /// The directories of `PATH`.
    path: Vec<PathBuf>,
}

impl Machine {
    fn new() -> Machine {
        static NUMBER: AtomicU32 = AtomicU32::new(0);
        let number = NUMBER.fetch_add(1, Ordering::Relaxed);
        let name = format!("omni-app-test-{}-{number}", std::process::id());
        let root = std::env::temp_dir().join(name);
        for name in ["tools", "home", "built/release", "other", "prefix"] {
            fs::create_dir_all(root.join(name)).unwrap();
        }
        // where the socket would be
        let mut private = fs::DirBuilder::new();
        private.mode(0o700).create(root.join("run")).unwrap();
        for tool in TOOLS {
            let mut places = ["/usr/bin", "/bin"].iter().map(|p| Path::new(p).join(tool));
            let real = places.find(|path| path.exists()).expect(tool);
            symlink(real, root.join("tools").join(tool)).unwrap();
        }
        let machine = Machine {
            path: ["tools", "prefix/bin"].map(|name| root.join(name)).into(),
            root,
        };
        let omni = env!("CARGO_BIN_EXE_omni");
        fs::copy(omni, machine.root.join("built/release/omni")).unwrap();
        machine.program("built/release/omniterm", WINDOW);
        machine
    }

    fn program(&self, name: &str, text: &str) {
        let path = self.root.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, text).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn variables(&self) -> Vec<(String, String)> {
        let of = |name: &str| self.root.join(name).to_str().unwrap().to_owned();
        let path: Vec<_> = self.path.iter().map(|p| p.to_str().unwrap()).collect();
        vec![
            ("PATH".into(), path.join(":")),
            ("HOME".into(), of("home")),
            ("XDG_RUNTIME_DIR".into(), of("run")),
            ("CARGO_TARGET_DIR".into(), of("built")),
        ]
    }

    /// What a program says, and its code.
    fn run(&self, program: &Path, words: &[&str]) -> (String, i32) {
        let mut command = Command::new(program);
        command.args(words).current_dir(&self.root);
        command.env_clear().envs(self.variables());
        let done = command.output().unwrap();
        let said = [done.stdout, done.stderr].concat();
        let said = String::from_utf8(said).unwrap();
        (said, done.status.code().unwrap())
    }

    fn script(&self, words: &[&str]) -> (String, i32) {
        let script = concat!(env!("CARGO_MANIFEST_DIR"), "/../../install.sh");
        let prefix = self.root.join("prefix");
        let own = [script, "--no-build", "--prefix", prefix.to_str().unwrap()];
        self.run(Path::new("/bin/sh"), &[&own, words].concat())
    }

    fn call(&self, name: &str, words: &[&str]) -> (String, i32) {
        self.run(&self.root.join("prefix/bin").join(name), words)
    }

    /// The names in a directory.
    fn names(&self, directory: &str) -> Vec<String> {
        let entries = fs::read_dir(self.root.join(directory));
        let entries = entries.into_iter().flatten().flatten();
        let mut names: Vec<_> = entries
            .map(|entry| entry.file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    fn read(&self, name: &str) -> String {
        fs::read_to_string(self.root.join(name)).unwrap()
    }
}

impl Drop for Machine {
    fn drop(&mut self) {
        _ = fs::remove_dir_all(&self.root);
    }
}

#[test]
fn it_is_installed_replaced_and_removed() {
    let machine = Machine::new();
    let (said, code) = machine.script(&[]);
    assert_eq!(code, 0, "{said}");
    assert!(!said.contains("занято") && !said.contains("нет в PATH"));
    assert_eq!(machine.names("prefix/bin"), ["omni", "omniterm", "term"]);
    let version = format!("omni {}\n", env!("CARGO_PKG_VERSION"));
    assert_eq!(machine.call("omni", &["--version"]), (version, 0));

    // a new build takes the place of the old one, and what is not ours stays
    machine.program("prefix/bin/mine", "");
    machine.program("built/release/omniterm", "#!/bin/sh\necho new\n");
    let (said, code) = machine.script(&[]);
    assert_eq!(code, 0, "{said}");
    assert_eq!(machine.call("omniterm", &[]), ("new\n".into(), 0));

    fs::create_dir_all(machine.root.join("home/.config/omni")).unwrap();
    let (said, code) = machine.script(&["--remove"]);
    assert_eq!(code, 0, "{said}");
    assert!(said.contains(".config/omni"), "{said}");
    assert_eq!(machine.names("prefix/bin"), ["mine"]);
    assert!(machine.names("prefix/share").is_empty());
    let (said, code) = machine.script(&["--remove"]);
    assert!(code == 0 && said.contains("ничего не установлено"));
    let (said, code) = machine.script(&["--delete"]);
    assert!(code == 1 && said.contains("--delete"), "{said}");
}

#[test]
fn a_file_of_somebody_else_is_not_touched() {
    let machine = Machine::new();
    machine.program("prefix/bin/omniterm", "mine");
    let (said, code) = machine.script(&[]);
    assert!(code == 1 && said.contains("Ничего не изменено"), "{said}");
    assert_eq!(machine.names("prefix"), ["bin"]);
    assert_eq!(machine.names("prefix/bin"), ["omniterm"]);
    fs::remove_file(machine.root.join("prefix/bin/omniterm")).unwrap();

    // one that was changed after it was installed is somebody else's too
    assert_eq!(machine.script(&[]).1, 0);
    machine.program("prefix/bin/omniterm", "mine");
    let (said, code) = machine.script(&[]);
    assert!(code == 1 && said.contains("omniterm уже есть"), "{said}");
    let (said, code) = machine.script(&["--remove"]);
    assert!(code == 0 && said.contains("Не тронуто"), "{said}");
    assert_eq!(machine.names("prefix/bin"), ["omniterm"]);
    assert_eq!(machine.read("prefix/bin/omniterm"), "mine");
}

#[test]
fn the_name_term_is_taken_only_when_it_is_free() {
    let mut machine = Machine::new();
    // the shells of omni have a term of their own: it is not another one
    fs::create_dir(machine.root.join("run/bin")).unwrap();
    let built = machine.root.join("built/release/omni");
    symlink(built, machine.root.join("run/bin/term")).unwrap();
    machine.program("prefix/bin/omni-too", "");
    machine.path.insert(0, machine.root.join("run/bin"));
    assert_eq!(machine.script(&[]).1, 0);
    let link = machine.root.join("prefix/bin/term");
    assert_eq!(fs::read_link(&link).unwrap(), Path::new("omni"));

    // somebody has installed another one since then
    machine.program("other/term", "other");
    machine.path.push(machine.root.join("other"));
    let (said, code) = machine.script(&[]);
    assert_eq!(code, 0, "{said}");
    let other = machine.root.join("other/term");
    assert!(said.contains("занято") && said.contains(other.to_str().unwrap()));
    assert_eq!(
        machine.names("prefix/bin"),
        ["omni", "omni-too", "omniterm"]
    );
    assert_eq!(machine.call("omniterm", &["-e", "x"]).0, "window: -e x\n");

    // and one in the very place
    machine.program("prefix/bin/term", "mine");
    fs::remove_file(&other).unwrap();
    let (said, code) = machine.script(&[]);
    assert!(code == 0 && said.contains("занято"), "{said}");
    assert!(
        !machine
            .read("prefix/share/omni/installed")
            .contains(" bin/term")
    );
    assert_eq!(machine.script(&["--remove"]).1, 0);
    assert_eq!(machine.names("prefix/bin"), ["omni-too", "term"]);
    assert_eq!(machine.read("prefix/bin/term"), "mine");
}

#[test]
fn elsewhere_term_opens_a_window() {
    let machine = Machine::new();
    assert_eq!(machine.script(&[]).1, 0);
    let term = |words: &[&str]| {
        let done = machine.call("term", words);
        assert_eq!(machine.call("omni", &[&["term"], words].concat()), done);
        done
    };
    assert_eq!(term(&[]), ("window: \n".into(), 0));
    let words = ["--font", "Two Words", "-e", "vi", "--hdouble"];
    let window = "window: --font Two Words -e vi --hdouble\n";
    assert_eq!(term(&words), (window.into(), 0));
    for word in ["--vdouble", "--hdouble"] {
        let (said, code) = term(&[word]);
        assert_eq!(code, 2);
        assert!(said.contains(word) && said.contains("внутри omni, а omni сейчас не запущен"));
        assert!(said.contains("term без этого ключа") && !said.contains("window:"));
    }
    let (said, code) = term(&["--help"]);
    assert!(code == 0 && said.starts_with("term — открыть окно omniterm"));
    assert!(said.ends_with("window: --help\n"), "{said}");

    // omni alone, as on a server
    fs::remove_file(machine.root.join("prefix/bin/omniterm")).unwrap();
    let (said, code) = term(&[]);
    assert!(code == 1 && said.contains("рядом с omni его нет"), "{said}");
}

/// The daemon of a machine. It ends with the test at the latest.
struct Daemon(Child);

impl Drop for Daemon {
    fn drop(&mut self) {
        _ = self.0.kill();
        _ = self.0.wait();
    }
}

fn soon<T>(what: &str, mut done: impl FnMut() -> Option<T>) -> T {
    let begun = Instant::now();
    loop {
        if let Some(done) = done() {
            return done;
        }
        assert!(
            begun.elapsed() < Duration::from_secs(20),
            "waited for {what}"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn inside_omni_term_opens_a_pane_whichever_of_them_is_called() {
    let machine = Machine::new();
    assert_eq!(machine.script(&[]).1, 0);
    let mut command = Command::new(machine.root.join("prefix/bin/omni"));
    command
        .arg("--daemon")
        .env_clear()
        .envs(machine.variables());
    let silent = command.stdin(Stdio::null()).stdout(Stdio::null());
    let _daemon = Daemon(silent.stderr(Stdio::null()).spawn().unwrap());
    let socket = machine.root.join("run/omni/socket");
    let connect =
        || -> Option<io::Result<_>> { Some(Link::new(UnixStream::connect(&socket).ok()?)) };
    let omni = soon("the daemon", connect).unwrap();
    let wishes = wait(omni.serve_panes()).unwrap();

    let theme = Theme {
        palette: [0; 16],
        foreground: 0,
        background: 0,
        cursor: 0,
    };
    // Runs `term` in a session of its own, and gives what it says, its code and
    // the number of the session.
    let term = |app: &str, is_shown: bool, words: &str| {
        let [go, out, done] = ["go", "out", "done"].map(|name| machine.root.join(name));
        for file in [&go, &done] {
            _ = fs::remove_file(file);
        }
        let line = format!(
            "while [ ! -e {go} ]; do /bin/sleep 0.02; done
             term {words} >{out} 2>&1; echo $? >>{out}; mv {out} {done}",
            go = go.display(),
            out = out.display(),
            done = done.display(),
        );
        let open = Open {
            app: app.into(),
            size: Size {
                columns: 80,
                rows: 24,
                cell_width: 0,
                cell_height: 0,
            },
            history: 0,
            theme: theme.clone(),
            program: Some(vec!["/bin/sh".into(), "-c".into(), line]),
            environment: Some(machine.variables()),
            directory: None,
        };
        let info = wait(omni.start(open)).unwrap().unwrap();
        let shown = is_shown.then(|| Session::attach(&omni, info.session, theme.clone(), true));
        // it is shown once this has an answer
        wait(omni.sessions()).unwrap();
        fs::write(go, "").unwrap();
        let said = soon("term", || fs::read_to_string(&done).ok());
        drop(shown);
        (said, info.session)
    };

    let (said, session) = term("omni", true, "--vdouble");
    assert_eq!(said, "0\n");
    let wish = soon("the wish", || wishes.try_recv().ok());
    assert_eq!(wish, (session, Arrangement::VDouble));
    let (said, _) = term("omni", true, "--help");
    assert!(said.starts_with("term — открыть терминал рядом"), "{said}");
    let (said, _) = term("omni", true, "-e vi");
    assert!(said.contains("нет такого ключа: -e") && said.ends_with("\n2\n"));
    // a session of omniterm is inside only while omni shows it
    let (said, session) = term("omniterm", true, "");
    assert_eq!(said, "0\n");
    let wish = soon("the wish", || wishes.try_recv().ok());
    assert_eq!(wish, (session, Arrangement::One));
    assert_eq!(term("omniterm", false, "-e x").0, "window: -e x\n0\n");
    let (said, _) = term("omniterm", false, "--hdouble");
    assert!(said.contains("эту оболочку открыл не omni"), "{said}");
    // one of omni that nobody shows has no place for a pane
    let (said, _) = term("omni", false, "");
    assert!(said.contains("ни один omni её не показывает") && said.ends_with("\n1\n"));
    assert!(wishes.try_recv().is_err());
}
