//! The command `term`: more terminals beside this one. It is the same in a
//! shell inside omni and in the line of the menu.
//!
//! In a shell it is a program of its own, a link to omni by this name. It only
//! says to the daemon which terminals are wanted: from which one it was asked
//! the daemon finds out itself. Nothing goes through codes of the terminal,
//! and there is no way to name a program or a text to be typed.

use omni_daemon::client::{meet, wait};
use omni_daemon::place;
use omni_proto::{Action, Arrangement, Reach};
use std::fs::DirBuilder;
use std::io::{self, ErrorKind};
use std::os::unix::fs::{DirBuilderExt, symlink};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

pub const NAME: &str = "term";

const HELP: &str = "term — открыть терминал рядом, в этой же вкладке omni

  term             один терминал
  term --vdouble   два, один над другим
  term --hdouble   два, бок о бок

Новые терминалы встают справа, если каждому хватит
80 колонок, а если нет, то снизу. Рядом с агентом и списком
сессий они всегда справа, следующие добавляются под ними.

Оболочка начинает в той же папке. Других программ term
не запускает и ничего в новый терминал не вводит.

Работает в терминалах, которые открыл omni, и в его меню:
команда «Набрать команду».";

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

/// The program `term`.
pub fn main(words: impl Iterator<Item = String>) -> ExitCode {
    let words: Vec<String> = words.collect();
    let said = match parse(words.iter().map(String::as_str)) {
        Ok(Wanted::Help) => {
            println!("{HELP}");
            return ExitCode::SUCCESS;
        }
        Ok(Wanted::Panes(arrangement)) => ask(arrangement),
        Err(e) => {
            eprintln!("term: {e}. Подробности: term --help");
            return ExitCode::from(2);
        }
    };
    match said {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("term: {e}");
            ExitCode::FAILURE
        }
    }
}

fn ask(arrangement: Arrangement) -> Result<(), String> {
    let link = match meet() {
        Ok(link) => link,
        Err(e) if e.kind() == ErrorKind::InvalidData => {
            return Err(format!("работает демон omnid другой версии ({e})"));
        }
        Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::ConnectionRefused) => {
            return Err(elsewhere(true, |name| std::env::var_os(name).is_some()));
        }
        Err(e) => return Err(format!("нет связи с демоном omnid: {e}")),
    };
    let answer = wait(link.ask(&Action::PaneOpen { arrangement }).recv());
    let mut answer = match answer {
        Ok(Ok(answer)) => answer,
        Ok(Err(e)) if is_old(&e) => return Err(OLD_DAEMON.into()),
        Ok(Err(e)) => return Err(format!("демон отказал: {e}")),
        Err(_) => return Err("демон omnid завершился".into()),
    };
    match serde_json::from_value(answer["reach"].take()) {
        Ok(Reach::Told) => Ok(()),
        Ok(Reach::Unseen) => Err("сейчас эту сессию не показывает ни один omni".into()),
        Ok(Reach::Outside) => Err(elsewhere(false, |name| std::env::var_os(name).is_some())),
        Err(e) => Err(format!("непонятный ответ демона: {e}")),
    }
}

pub const OLD_DAEMON: &str = "демон omnid остался от прошлой сборки и команды term не знает. \
     Он завершится сам, когда закроются все его сессии и окна";

/// A daemon from before there were panes says so.
pub fn is_old(error: &str) -> bool {
    error.contains("no such action")
}

/// Why nothing can be opened from this shell. What is said of the place is a
/// guess by its variables, and nothing is decided by it.
fn elsewhere(alone: bool, has: impl Fn(&str) -> bool) -> String {
    let menu = "Терминал можно открыть из меню omni";
    if has("SSH_CONNECTION") || has("SSH_TTY") {
        format!(
            "эта оболочка на сервере, а omni работает там, откуда вы подключились: отсюда его \
             не достать. {menu}"
        )
    } else if has("TMUX") || has("STY") {
        format!("эта оболочка внутри tmux или screen, и omni её своей не узнаёт. {menu}")
    } else if alone {
        "omni сейчас не запущен. Команда работает только внутри него".into()
    } else {
        format!("эту оболочку открыл не omni. {menu}")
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
        assert!(HELP.lines().all(|line| line.chars().count() < 60));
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
