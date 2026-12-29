//! The command `term`. Inside omni it opens more terminals beside this one, the
//! same as in the line of the menu. Elsewhere it opens a window of omniterm.
//!
//! It is omni by another name, and it finds out where it was called: a person
//! may have two of them in `PATH`, that of the shells of omni and the installed
//! one, in any order, and either does the same.
//!
//! Inside omni it only says to the daemon which terminals are wanted: from
//! which one it was asked the daemon finds out itself. Nothing goes through
//! codes of the terminal, and there is no way to name a program or a text to be
//! typed.

use crate::desk::APP;
use crate::tell;
use omni_daemon::client::{Link, meet, wait};
use omni_daemon::place;
use omni_proto::{Action, Arrangement, Reach};
use std::ffi::OsString;
use std::fs::DirBuilder;
use std::io::{self, ErrorKind};
use std::os::unix::fs::{DirBuilderExt, symlink};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::sync::Arc;

pub const NAME: &str = "term";
const WINDOW: &str = "omniterm";

const HELP: &str = "term — открыть терминал рядом, в этой же вкладке omni

  term             один терминал
  term --vdouble   два, один над другим
  term --hdouble   два, бок о бок

Новые терминалы встают справа, если каждому хватит
80 колонок, а если нет, то снизу.

Оболочка начинает в той же папке. Других программ term
не запускает и ничего в новый терминал не вводит.

То же есть в меню omni: команда «Набрать команду».

Так term работает внутри omni. Снаружи он открывает окно
omniterm. Внутри для окна есть команда omniterm.";

/// What comes before the help of omniterm itself.
const HELP_ELSEWHERE: &str = "term — открыть окно omniterm, то же, что команда omniterm

Внутри omni term открывает терминал рядом, в той же вкладке,
а term --vdouble и term --hdouble — сразу два.
";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wanted {
    Panes(Arrangement),
    Help,
}

/// What follows the name of the command.
pub fn parse<'a>(words: impl IntoIterator<Item = &'a str>) -> Result<Wanted, String> {
    let words: Vec<&str> = words.into_iter().collect();
    match words[..] {
        [] => Ok(Wanted::Panes(Arrangement::One)),
        ["--vdouble"] => Ok(Wanted::Panes(Arrangement::VDouble)),
        ["--hdouble"] => Ok(Wanted::Panes(Arrangement::HDouble)),
        ["-h" | "--help"] => Ok(Wanted::Help),
        ["--vdouble" | "--hdouble", ..] => Err("нужен только один ключ".into()),
        [word, ..] if word.starts_with('-') => Err(format!("нет такого ключа: {word}")),
        [word, ..] => Err(format!(
            "лишнее слово: {word}. Программ term не запускает, он только открывает оболочку"
        )),
    }
}

/// The help for the menu, where there is little room.
pub fn short_help() -> &'static str {
    "term — один терминал рядом, term --vdouble — два один над другим, \
     term --hdouble — два бок о бок."
}

/// Where the command was called.
enum Here {
    Inside(Arc<Link>),
    /// The daemon is there, or not.
    Outside {
        alone: bool,
    },
}

/// The program `term`.
pub fn main(words: impl Iterator<Item = OsString>) -> ExitCode {
    let words: Vec<OsString> = words.collect();
    let plain = || words.iter().map(|word| word.to_str().unwrap_or("?"));
    let is_help = matches!(parse(plain()), Ok(Wanted::Help));
    let said = match (here(), parse(plain())) {
        (Ok(Here::Outside { alone }), _) => return open_window(&words, alone),
        (_, _) if is_help => {
            tell(HELP);
            return ExitCode::SUCCESS;
        }
        (Err(e), _) => Err(e),
        (Ok(Here::Inside(_)), Err(e)) => {
            eprintln!("term: {e}. Подробности: term --help");
            return ExitCode::from(2);
        }
        (Ok(Here::Inside(link)), Ok(Wanted::Panes(arrangement))) => wish(&link, arrangement),
        (Ok(Here::Inside(_)), Ok(Wanted::Help)) => Ok(()),
    };
    match said {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("term: {e}");
            ExitCode::FAILURE
        }
    }
}

fn here() -> Result<Here, String> {
    let link = match meet() {
        Ok(link) => link,
        Err(e) if e.kind() == ErrorKind::InvalidData => {
            return Err(format!("работает демон omnid другой версии ({e})"));
        }
        Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::ConnectionRefused) => {
            return Ok(Here::Outside { alone: true });
        }
        Err(e) => return Err(format!("нет связи с демоном omnid: {e}")),
    };
    let outside = Ok(Here::Outside { alone: false });
    match reach(&link, &Action::PaneReach) {
        Ok(Reach::Told) => Ok(Here::Inside(link)),
        Ok(Reach::Outside) => outside,
        // the windows of omniterm have their sessions in the same daemon
        Ok(Reach::Unseen) if !is_of_omni(&link)? => outside,
        Ok(Reach::Unseen) => Err(UNSEEN.into()),
        // the wish itself will tell what this daemon can do
        Err(e) if is_old(&e) && is_of_omni(&link)? => Ok(Here::Inside(link)),
        Err(e) if is_old(&e) => outside,
        Err(e) => Err(e),
    }
}

/// Whether omni has opened the session of this shell.
fn is_of_omni(link: &Link) -> Result<bool, String> {
    let sessions = wait(link.sessions())?;
    Ok(sessions.iter().any(|info| info.is_here && info.app == APP))
}

fn reach(link: &Link, action: &Action) -> Result<Reach, String> {
    let mut answer = match wait(link.ask(action).recv()) {
        Ok(Ok(answer)) => answer,
        Ok(Err(e)) if is_old(&e) => return Err(e),
        Ok(Err(e)) => return Err(format!("демон отказал: {e}")),
        Err(_) => return Err("демон omnid завершился".into()),
    };
    serde_json::from_value(answer["reach"].take())
        .map_err(|e| format!("непонятный ответ демона: {e}"))
}

fn wish(link: &Link, arrangement: Arrangement) -> Result<(), String> {
    match reach(link, &Action::PaneOpen { arrangement }) {
        Ok(Reach::Told) => Ok(()),
        // it has gone at this very moment
        Ok(Reach::Unseen | Reach::Outside) => Err(UNSEEN.into()),
        Err(e) if is_old(&e) => Err(OLD_DAEMON.into()),
        Err(e) => Err(e),
    }
}

/// Becomes omniterm, which is installed beside omni. What it is told it
/// understands by itself.
fn open_window(words: &[OsString], alone: bool) -> ExitCode {
    let first = words.first().and_then(|word| word.to_str());
    if let Some(word @ ("--vdouble" | "--hdouble")) = first {
        let why = elsewhere(alone, |name| std::env::var_os(name).is_some());
        eprintln!(
            "term: {word} ставит терминалы рядом внутри omni, а {why}. Окно omniterm открывает \
             term без этого ключа"
        );
        return ExitCode::from(2);
    }
    if matches!(first, Some("-h" | "--help")) {
        tell(HELP_ELSEWHERE);
    }
    let program = std::env::current_exe().map(|omni| omni.with_file_name(WINDOW));
    let program = program.unwrap_or_else(|_| WINDOW.into());
    let error = Command::new(&program).args(words).exec();
    match error.kind() {
        ErrorKind::NotFound => eprintln!(
            "term: окно открывает omniterm, а рядом с omni его нет: {}",
            program.display()
        ),
        _ => eprintln!("term: {} не запустился: {error}", program.display()),
    }
    ExitCode::FAILURE
}

const UNSEEN: &str = "эту оболочку открыл omni, но сейчас ни один omni её не показывает";

pub const OLD_DAEMON: &str = "демон omnid остался от прошлой сборки и команды term не знает. \
     Он завершится сам, когда закроются все его сессии и окна";

/// A daemon from before there were panes says so.
pub fn is_old(error: &str) -> bool {
    error.contains("no such action")
}

/// Why this shell is not inside omni. It is a guess by its variables, and
/// nothing is decided by it.
fn elsewhere(alone: bool, has: impl Fn(&str) -> bool) -> &'static str {
    if has("SSH_CONNECTION") || has("SSH_TTY") {
        "эта оболочка на сервере: если omni работает там, откуда вы подключились, отсюда его не \
         достать, но в нём есть меню"
    } else if has("TMUX") || has("STY") {
        "эта оболочка внутри tmux или screen: если они запущены в omni, он её своей не узнаёт, но \
         в нём есть меню"
    } else if alone {
        "omni сейчас не запущен"
    } else {
        "эту оболочку открыл не omni"
    }
}

/// Makes a directory with nothing but `term` in it, for the shells of omni.
/// The command is not put where the system keeps its own: the name is common.
pub fn install() -> io::Result<PathBuf> {
    install_in(&place::directory()?, &std::env::current_exe()?)
}

fn install_in(directory: &Path, program: &Path) -> io::Result<PathBuf> {
    let directory = directory.join("bin");
    match DirBuilder::new().mode(0o700).create(&directory) {
        Err(e) if e.kind() != ErrorKind::AlreadyExists => return Err(e),
        _ => {}
    }
    let link = directory.join(NAME);
    if std::fs::read_link(&link).is_ok_and(|now| now == program) {
        return Ok(directory);
    }
    // a shell may call it at this very moment
    let new = directory.join(format!("{NAME}.{}", std::process::id()));
    symlink(program, &new)?;
    std::fs::rename(new, link)?;
    Ok(directory)
}

/// Puts the directory before the others in `PATH`.
pub fn put_in_path(variables: &mut [(String, String)], directory: &Path) {
    let Some(directory) = directory.to_str() else {
        return;
    };
    let path = variables.iter_mut().find(|(name, _)| name == "PATH");
    let Some((_, path)) = path else {
        // a shell without PATH has one of its own, and would lose it
        return;
    };
    let others = path.split(':').filter(|other| *other != directory);
    *path = std::iter::once(directory)
        .chain(others)
        .collect::<Vec<_>>()
        .join(":");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_terminals_can_be_asked_for() {
        let parse = |line: &str| super::parse(line.split_whitespace());
        assert_eq!(parse(""), Ok(Wanted::Panes(Arrangement::One)));
        assert_eq!(parse("--vdouble"), Ok(Wanted::Panes(Arrangement::VDouble)));
        assert_eq!(parse("--hdouble"), Ok(Wanted::Panes(Arrangement::HDouble)));
        assert_eq!(
            (parse("-h"), parse("--help")),
            (Ok(Wanted::Help), Ok(Wanted::Help))
        );
        for wrong in [
            "vi",
            "--",
            "-e sh",
            "--vdouble --hdouble",
            "--vdouble ls",
            "-v",
        ] {
            assert!(parse(wrong).is_err(), "{wrong}");
        }
        assert!(parse("rm -rf x").unwrap_err().contains("не запускает"));
        for word in ["--vdouble", "--hdouble"] {
            assert!(HELP.contains(word) && short_help().contains(word));
        }
        for line in HELP.lines().chain(HELP_ELSEWHERE.lines()) {
            assert!(line.chars().count() <= 60, "{line}");
        }
        assert!(HELP.contains("Снаружи") && HELP_ELSEWHERE.contains("Внутри"));
    }

    #[test]
    fn who_calls_it_elsewhere_is_told_why() {
        let with = |name: &'static str| elsewhere(false, move |other| other == name);
        assert!(with("SSH_CONNECTION").contains("на сервере"));
        assert!(with("TMUX").contains("tmux"));
        assert!(with("").contains("открыл не omni"));
        assert!(elsewhere(true, |_| false).contains("не запущен"));
        assert!(elsewhere(true, |name| name == "SSH_TTY").contains("на сервере"));
    }

    #[test]
    fn the_shells_of_omni_find_the_command() {
        let name = format!("omni-term-test-{}", std::process::id());
        let directory = std::env::temp_dir().join(name);
        std::fs::create_dir(&directory).unwrap();
        let bin = install_in(&directory, Path::new("/old/omni")).unwrap();
        // a new build takes the place of the old one
        for _ in 0..2 {
            let again = install_in(&directory, Path::new("/new/omni")).unwrap();
            assert_eq!(again, bin);
        }
        let all: Vec<_> = std::fs::read_dir(&bin).unwrap().flatten().collect();
        assert_eq!(all.len(), 1);
        let target = std::fs::read_link(bin.join("term")).unwrap();
        assert_eq!(target, Path::new("/new/omni"));
        std::fs::remove_file(bin.join("term")).unwrap();
        std::fs::remove_dir(&bin).unwrap();
        std::fs::remove_dir(&directory).unwrap();

        let mut variables = vec![("PATH".to_string(), "/bin:/run/bin:/usr/bin".to_string())];
        // omni in omni has it already
        for _ in 0..2 {
            put_in_path(&mut variables, Path::new("/run/bin"));
            assert_eq!(variables[0].1, "/run/bin:/bin:/usr/bin");
        }
    }
}
