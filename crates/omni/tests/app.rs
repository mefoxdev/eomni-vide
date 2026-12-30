//! omni and omniterm as one application: how `install.sh` puts them in their
//! place and takes them away, and what the command `term` does then.
//!
//! omniterm is a script here that tells how it was called: no window opens. And
//! curl and wget are scripts that take the files of a release from a directory:
//! nothing goes to the network.

use flate2::Compression;
use flate2::write::GzEncoder;
use omni_daemon::client::{Link, Session, wait};
use omni_proto::{Arrangement, Open, Size, Theme};
use std::fs;
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, PermissionsExt, symlink};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

const SCRIPT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../install.sh");
const WINDOW: &str = "#!/bin/sh\necho \"window: $*\"\n";
/// All that the script needs besides a shell.
const TOOLS: &str = "cat chmod cp dirname grep gzip head ln mkdir mktemp mv readlink rm rmdir sed \
                     sha256sum sleep tail tar uname";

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
        for name in ["tools", "home", "built/release", "other", "prefix", "tmp"] {
            fs::create_dir_all(root.join(name)).unwrap();
        }
        // where the socket would be
        let mut private = fs::DirBuilder::new();
        private.mode(0o700).create(root.join("run")).unwrap();
        for tool in TOOLS.split_whitespace() {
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
            ("TMPDIR".into(), of("tmp")),
            ("SHELL".into(), "/usr/bin/zsh".into()),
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
        let prefix = self.root.join("prefix");
        let own = [SCRIPT, "--no-build", "--prefix", prefix.to_str().unwrap()];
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
fn omniterm_is_in_the_menu_of_programs() {
    const ENTRY: &str = "prefix/share/applications/omniterm.desktop";
    let machine = Machine::new();
    let (said, code) = machine.script(&[]);
    assert!(code == 0 && said.contains("В меню программ"), "{said}");
    let program = machine.root.join("prefix/bin/omniterm");
    let line = format!("\nExec=\"{}\"\n", program.to_str().unwrap());
    assert!(machine.read(ENTRY).contains(&line));

    // without omniterm there is nothing to show
    assert_eq!(machine.script(&["--only-omni"]).1, 0);
    assert!(machine.names("prefix/share/applications").is_empty());

    // a person may add a font to it, and then it is not ours any more
    assert_eq!(machine.script(&[]).1, 0);
    fs::write(machine.root.join(ENTRY), "changed").unwrap();
    let (said, code) = machine.script(&[]);
    assert!(code == 0 && !said.contains("В меню программ"), "{said}");
    let (said, code) = machine.script(&["--remove"]);
    assert!(code == 0 && said.contains("Не тронуто"), "{said}");
    assert_eq!(machine.read(ENTRY), "changed");
    assert!(machine.names("prefix/bin").is_empty());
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

/// Both of them give what is in `site`, as GitHub would: `latest` is a link to
/// the last release there. Anything that is not HTTPS is a mistake.
const CURL: &str = r#"#!/bin/sh
case " $* " in *" --proto =https "*) ;; *) exit 99 ;; esac
while [ $# -gt 1 ]; do [ "$1" != -o ] || out=$2; shift; done
[ ! -e "$TMPDIR/../offline" ] || { echo "curl: (6) Could not resolve host" >&2; printf 000; exit 6; }
file=${1#https://github.com/mefoxdev/eomni-vide/releases/}
[ "$file" != "$1" ] || exit 98
if cat "$TMPDIR/../site/$file" >"$out" 2>/dev/null; then printf 200; else printf 404; fi
"#;
const WGET: &str = r#"#!/bin/sh
[ "$1" != --version ] || { echo "GNU Wget 1.25.0"; exit; }
[ "$2" = -O ] || exit 99
[ ! -e "$TMPDIR/../offline" ] || { echo "wget: unable to resolve host" >&2; exit 4; }
file=${1#https://github.com/mefoxdev/eomni-vide/releases/}
[ "$file" != "$1" ] || exit 98
cat "$TMPDIR/../site/$file" >"$3" 2>/dev/null || { echo "ERROR 404: Not Found." >&2; exit 8; }
[ ! -e "$TMPDIR/../unsafe" ] || echo "  Location: http://example.org/" >&2
"#;

impl Machine {
    /// One without a build of its own, and with these programs to download with.
    fn with(tools: &[(&str, &str)]) -> Machine {
        let machine = Machine::new();
        fs::remove_dir_all(machine.root.join("built")).unwrap();
        fs::remove_dir(machine.root.join("prefix")).unwrap();
        for (name, text) in tools {
            machine.program(&format!("tools/{name}"), text);
        }
        machine
    }

    /// Makes a release. Each program in it tells its version.
    fn release(&self, version: &str) {
        let mut sums = String::new();
        for name in ["omni", "omniterm"] {
            let text = format!("#!/bin/sh\necho {name} {version} $*\n");
            let files = [("LICENSE", 0o644, "words"), (name, 0o755, &text)];
            sums += &self.archive(name, version, &files);
        }
        self.sums(version, &sums);
        let latest = self.root.join("site/latest");
        _ = fs::remove_dir_all(&latest);
        fs::create_dir_all(&latest).unwrap();
        let to = format!("../download/v{version}");
        symlink(to, latest.join("download")).unwrap();
    }

    fn sums(&self, version: &str, text: &str) {
        let path = format!("site/download/v{version}/SHA256SUMS");
        fs::write(self.root.join(path), text).unwrap();
    }

    /// Gives its line for the checksums.
    fn archive(&self, name: &str, version: &str, files: &[(&str, u32, &str)]) -> String {
        let mut archive = tar::Builder::new(GzEncoder::new(vec![], Compression::fast()));
        for (name, mode, text) in files {
            let mut header = tar::Header::new_ustar();
            header.set_mode(*mode);
            // a link has no text of its own
            if let Some(to) = text.strip_prefix("->") {
                header.set_entry_type(tar::EntryType::Symlink);
                header.set_size(0);
                archive.append_link(&mut header, name, to).unwrap();
            } else {
                header.set_size(text.len() as u64);
                archive
                    .append_data(&mut header, name, text.as_bytes())
                    .unwrap();
            }
        }
        let bytes = archive.into_inner().unwrap().finish().unwrap();
        let directory = self.root.join(format!("site/download/v{version}"));
        fs::create_dir_all(&directory).unwrap();
        let path = directory.join(format!("{name}-{version}-x86_64-linux.tar.gz"));
        fs::write(&path, bytes).unwrap();
        self.sum(&path)
    }

    fn sum(&self, path: &Path) -> String {
        let mut sum = Command::new("sha256sum");
        sum.arg(path.file_name().unwrap())
            .current_dir(path.parent().unwrap());
        String::from_utf8(sum.output().unwrap().stdout).unwrap()
    }

    /// `curl … | sh -s -- words`, in this shell.
    fn piped(&self, shell: &str, words: &[&str]) -> (String, i32) {
        self.fed(shell, &fs::read(SCRIPT).unwrap(), words)
    }

    fn fed(&self, shell: &str, script: &[u8], words: &[&str]) -> (String, i32) {
        let mut command = Command::new(shell);
        command
            .args(["-s", "--"])
            .args(words)
            .current_dir(&self.root);
        command.env_clear().envs(self.variables());
        command.stdin(Stdio::piped());
        let output = command.stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut child = output.spawn().unwrap();
        // one that has given up does not read to the end
        _ = child.stdin.take().unwrap().write_all(script);
        let done = child.wait_with_output().unwrap();
        let said = String::from_utf8([done.stdout, done.stderr].concat()).unwrap();
        (said, done.status.code().unwrap())
    }

    /// Nothing was installed, and nothing is left of the attempt.
    fn is_clean(&self) -> bool {
        self.names("home").is_empty() && self.names("tmp").is_empty()
    }

    fn home(&self, name: &str, words: &[&str]) -> (String, i32) {
        self.run(&self.root.join("home/.local/bin").join(name), words)
    }
}

/// Those of this machine that a person may have as `sh`.
fn shells() -> impl Iterator<Item = &'static str> {
    let known = ["/bin/sh", "/bin/bash", "/bin/dash"].into_iter();
    known.filter(|path| Path::new(path).exists())
}

#[test]
fn a_release_is_installed_with_one_line() {
    for shell in shells() {
        for tools in [&[("curl", CURL)][..], &[("wget", WGET)]] {
            let machine = Machine::with(tools);
            machine.release("0.9.0");
            let (said, code) = machine.piped(shell, &[]);
            assert_eq!(code, 0, "{shell}: {said}");
            assert_eq!(machine.home("omni", &["x"]).0, "omni 0.9.0 x\n");
            assert_eq!(machine.home("term", &["x"]).0, "omni 0.9.0 x\n");
            assert_eq!(machine.home("omniterm", &[]).0, "omniterm 0.9.0\n");
            assert_eq!(
                machine.names("home/.local/bin"),
                ["omni", "omniterm", "term"]
            );
            // the line for the file of the shell is shown, and not written
            let line = "    export PATH=\"$HOME/.local/bin:$PATH\"\n";
            assert!(said.contains("~/.zshrc") && said.ends_with(line), "{said}");
            assert_eq!(machine.names("home"), [".local"]);

            // once more is an update, and an old release can be had by its name
            machine.release("0.10.0");
            assert_eq!(machine.piped(shell, &[]).1, 0);
            assert_eq!(machine.home("omniterm", &[]).0, "omniterm 0.10.0\n");
            assert_eq!(machine.piped(shell, &["--version", "v0.9.0"]).1, 0);
            assert_eq!(machine.home("omni", &[]).0, "omni 0.9.0\n");

            // a server has no use for a window
            let (said, code) = machine.piped(shell, &["--only-omni"]);
            assert_eq!(code, 0, "{said}");
            assert_eq!(machine.names("home/.local/bin"), ["omni"]);
            assert_eq!(machine.home("omni", &[]).0, "omni 0.10.0\n");
            assert!(!said.contains("omniterm"), "{said}");

            assert_eq!(machine.piped(shell, &["--remove"]).1, 0);
            assert!(machine.names("home/.local/bin").is_empty());
            assert!(machine.names("home/.local/share").is_empty());
            assert!(machine.names("tmp").is_empty());
        }
    }
}

#[test]
fn what_is_wrong_with_a_release_is_told_and_leaves_nothing() {
    let machine = Machine::with(&[("curl", CURL)]);
    let refuse = |words: &[&str], why: &str| {
        let (said, code) = machine.piped("/bin/sh", words);
        assert_eq!(code, 1, "{said}");
        assert!(said.contains(why), "{said}\nand not {why}");
        assert!(machine.is_clean(), "{said}");
    };
    refuse(&[], "готовых сборок Omni ещё нет");
    machine.release("0.1.0");
    refuse(&["--version", "0.2.0"], "выпуска 0.2.0 нет");
    refuse(&["--version", "../../x"], "версия пишется так");
    refuse(&["--prefix"], "нужно значение");
    fs::write(machine.root.join("offline"), "").unwrap();
    refuse(&[], "Could not resolve host");
    fs::remove_file(machine.root.join("offline")).unwrap();

    // the archive is not the one that was meant
    let good = [("omni", 0o755, "#!/bin/sh\n")];
    let sum = machine.archive("omni", "0.1.0", &good);
    refuse(&["--only-omni"], "не сходится");
    let archive = machine
        .root
        .join("site/download/v0.1.0/omni-0.1.0-x86_64-linux.tar.gz");
    let bytes = fs::read(&archive).unwrap();
    fs::write(&archive, &bytes[..bytes.len() - 9]).unwrap();
    machine.sums("0.1.0", &sum);
    refuse(&["--only-omni"], "не сходится");
    fs::remove_file(&archive).unwrap();
    refuse(&["--only-omni"], "нет файла omni-0.1.0");
    // it is, and there is no program in it
    for (files, why) in [
        ([("bin/omni", 0o755, "#!/bin/sh\n")], "не распаковался"),
        ([("omni", 0o777, "->/bin/sh")], "не программа"),
    ] {
        machine.sums("0.1.0", &machine.archive("omni", "0.1.0", &files));
        refuse(&["--only-omni"], why);
    }
    // it is, and it was cut before it was summed: half a program may run
    let long = format!("#!/bin/sh\nexit\n{}", "#".repeat(9000));
    machine.archive("omni", "0.1.0", &[("omni", 0o755, &long)]);
    let bytes = fs::read(&archive).unwrap();
    fs::write(&archive, &bytes[..bytes.len() - 20]).unwrap();
    machine.sums("0.1.0", &machine.sum(&archive));
    refuse(&["--only-omni"], "не распаковался");
    // it does not run here
    let foreign = [("omni", 0o755, "#!/no/such/loader\n")];
    machine.sums("0.1.0", &machine.archive("omni", "0.1.0", &foreign));
    refuse(&["--only-omni"], "omni здесь не запускается");
    // the list is not what it should be
    let sum = machine.archive("omni", "0.1.0", &good);
    machine.sums("0.1.0", &sum);
    refuse(&[], "нет omniterm для x86_64-linux");
    for wrong in ["", "<html>", &sum[1..], &sum.replace("0.1.0", "0.1.0-rc")] {
        machine.sums("0.1.0", wrong);
        refuse(&[], "нет omni для x86_64-linux");
    }
    machine.sums("0.1.0", &sum.replace("0.1.0", "0.3.0"));
    refuse(&["--version=0.1.0"], "лежит версия 0.3.0");

    // another machine
    machine.release("0.1.0");
    for (system, kind, why) in [
        ("Linux", "aarch64", "для aarch64 нет"),
        ("Darwin", "x86_64", "только в Linux"),
    ] {
        let uname = machine.root.join("tools/uname");
        fs::remove_file(&uname).unwrap();
        let text = format!("#!/bin/sh\n[ $1 = -s ] && echo {system} || echo {kind}\n");
        machine.program("tools/uname", &text);
        refuse(&[], why);
    }
    fs::remove_file(machine.root.join("tools/curl")).unwrap();
    machine.program(
        "tools/uname",
        "#!/bin/sh\n[ $1 = -s ] && echo Linux || echo x86_64\n",
    );
    refuse(&[], "нужен curl или wget");
    // wget cannot be told to stay with HTTPS, but what it did can be seen
    machine.program("tools/wget", WGET);
    fs::write(machine.root.join("unsafe"), "").unwrap();
    refuse(&[], "без шифрования");
}

/// omniterm may lack a library that comes later. Files of others stay as with
/// a build from the sources.
#[test]
fn a_release_is_as_careful_as_a_build() {
    let mut machine = Machine::with(&[("curl", CURL)]);
    machine.release("0.1.0");
    let of = |name: &str, text: &str| machine.archive(name, "0.1.0", &[(name, 0o755, text)]);
    let sums =
        of("omni", "#!/bin/sh\n") + &of("omniterm", "#!/bin/sh\necho no lib >&2; exit 127\n");
    machine.sums("0.1.0", &sums);
    machine.program("other/term", "other");
    machine.path.push(machine.root.join("other"));
    let (said, code) = machine.piped("/bin/sh", &[]);
    assert_eq!(code, 0, "{said}");
    assert!(
        said.contains("не запускается: no lib") && said.contains("занято"),
        "{said}"
    );
    assert_eq!(machine.names("home/.local/bin"), ["omni", "omniterm"]);

    let before = machine.read("home/.local/share/omni/installed");
    machine.program("home/.local/bin/omniterm", "mine");
    let (said, code) = machine.piped("/bin/sh", &[]);
    assert!(code == 1 && said.contains("Ничего не изменено"), "{said}");
    assert_eq!(machine.read("home/.local/bin/omniterm"), "mine");
    assert_eq!(machine.read("home/.local/share/omni/installed"), before);
    assert!(machine.names("tmp").is_empty());
}

/// The connection may break at any byte.
#[test]
fn a_part_of_the_script_does_nothing() {
    let machine = Machine::with(&[("curl", CURL)]);
    machine.release("0.1.0");
    let script = fs::read(SCRIPT).unwrap();
    let whole = script.len();
    // up to the call of `main`, which is the last line
    let last = whole - "main \"$@\"\n".len();
    assert_eq!(&script[last..last + 4], b"main");
    for end in (0..last).step_by(311).chain(last - 40..last + 4) {
        machine.fed("/bin/sh", &script[..end], &[]);
        assert!(machine.is_clean(), "after {end} bytes of {whole}");
    }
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
