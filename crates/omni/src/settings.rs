//! What a person has set once and for all: `~/.config/omni/settings.json`.
//!
//! ```json
//! { "agent": true, "agent_width": 37, "menu": "ctrl+space" }
//! ```

use crate::frame::USUAL_WIDTH;
use omni_term::keys::{Key, KeyEvent, Modifiers, encode};
use omni_term::terminal::Modes;
use omni_tui::input::{Decoder, Event};
use serde_json::{Map, Value};
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    /// The agent is shown.
    pub agent: bool,
    /// Its share of the window, of a thousand. In the file it is of a hundred.
    pub agent_width: u16,
    /// The key of the menu.
    pub menu: Shortcut,
    /// Where they are kept. None: nowhere.
    path: Option<PathBuf>,
}

impl Default for Settings {
    fn default() -> Settings {
        Settings {
            agent: true,
            agent_width: USUAL_WIDTH,
            menu: Shortcut {
                held: Modifiers::CONTROL,
                key: Key::Char(' '),
            },
            path: None,
        }
    }
}

/// The name the setting of the agent had once.
const OLD_AGENT: &str = "videops";

impl Settings {
    /// Those of the file, and what is wrong in it. Whatever is wrong is as if
    /// it was not there: nobody is left without a menu.
    pub fn load() -> (Settings, Vec<String>) {
        let config = match std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from) {
            Some(path) if path.is_absolute() => Some(path),
            _ => std::env::home_dir().map(|home| home.join(".config")),
        };
        match config {
            Some(config) => Settings::load_from(config.join("omni/settings.json")),
            None => (Settings::default(), vec![]),
        }
    }

    pub fn load_from(path: PathBuf) -> (Settings, Vec<String>) {
        let mut wrong = vec![];
        let mut settings = Settings::default();
        match read(&path) {
            Ok(all) => settings.take(&all, &mut wrong),
            Err(e) => wrong.push(format!(
                "Файл {} не прочитан, настройки обычные: {e}.",
                path.display()
            )),
        }
        settings.path = Some(path);
        (settings, wrong)
    }

    fn take(&mut self, all: &Map<String, Value>, wrong: &mut Vec<String>) {
        match all.get("agent").or_else(|| all.get(OLD_AGENT)) {
            None => {}
            Some(Value::Bool(agent)) => self.agent = *agent,
            Some(other) => wrong.push(format!(
                "В settings.json agent может быть true или false, а не {other}."
            )),
        }
        match all.get("agent_width").map(|width| (width, width.as_f64())) {
            None => {}
            Some((_, Some(width @ 1.0..=99.0))) => self.agent_width = (width * 10.).round() as u16,
            Some((other, _)) => wrong.push(format!(
                "В settings.json agent_width — это ширина в процентах от 1 до 99, а не {other}."
            )),
        }
        let menu = match all.get("menu") {
            None => return,
            Some(Value::String(text)) => Shortcut::parse(text),
            Some(_) => Err("нужна строка в кавычках"),
        };
        match menu {
            Ok(menu) => self.menu = menu,
            Err(why) => wrong.push(format!(
                "В settings.json клавиша меню {} не подходит: {why}. Меню открывает {}.",
                all["menu"],
                self.menu.name()
            )),
        }
    }

    pub fn save_agent(&self) -> io::Result<()> {
        self.save("agent", self.agent.into())
    }

    pub fn save_agent_width(&self) -> io::Result<()> {
        let width = f64::from(self.agent_width) / 10.;
        self.save("agent_width", width.into())
    }

    /// Only this one is written: the rest of the file stays as the person, or
    /// another omni, has left it. A file with a mistake is not touched at all.
    fn save(&self, name: &str, value: Value) -> io::Result<()> {
        let Some(path) = &self.path else {
            return Ok(());
        };
        let mut all = read(path)?;
        if name == "agent" {
            all.remove(OLD_AGENT);
        }
        all.insert(name.into(), value);
        if let Some(directory) = path.parent() {
            std::fs::create_dir_all(directory)?;
        }
        // a full disk must not leave half a file
        let new = path.with_extension("new");
        std::fs::write(&new, serde_json::to_string_pretty(&all)? + "\n")?;
        std::fs::rename(new, path)
    }
}

/// Nothing when there is no file.
fn read(path: &Path) -> io::Result<Map<String, Value>> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(serde_json::from_str(&text)?),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(Map::new()),
        Err(e) => Err(e),
    }
}

/// A key with what is held with it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shortcut {
    held: Modifiers,
    key: Key,
}

impl Shortcut {
    /// `ctrl+space`, `alt+m`, `f12`. An error says why it cannot be used.
    pub fn parse(text: &str) -> Result<Shortcut, &'static str> {
        let text = text.to_lowercase();
        let mut words: Vec<&str> = text.split('+').map(str::trim).collect();
        let key = match words.pop().unwrap_or_default() {
            "space" => Key::Char(' '),
            word => match (word.strip_prefix('f').map(str::parse), word.as_bytes()) {
                (Some(Ok(number @ 1..=12)), _) => Key::F(number),
                (_, [letter]) if letter.is_ascii_alphanumeric() => Key::Char((*letter).into()),
                _ => return Err("такой клавиши omni не знает"),
            },
        };
        let mut held = Modifiers::NONE;
        for word in words {
            match word {
                "ctrl" | "control" => held.control = true,
                "alt" => held.alt = true,
                "shift" => held.shift = true,
                _ => return Err("вместе с клавишей бывают ctrl, alt и shift"),
            }
        }
        if matches!(key, Key::Char(_)) && !held.control && !held.alt {
            return Err("без ctrl или alt она нужна, чтобы печатать");
        }
        let shortcut = Shortcut { held, key };
        if !shortcut.can_be_told() {
            return Err("простой терминал не отличит её от другой");
        }
        Ok(shortcut)
    }

    /// Whether every terminal can tell it: it must come back from the old
    /// encoding as it was.
    fn can_be_told(&self) -> bool {
        let bytes = encode(&self.event(), Modes::default());
        // Escape for Alt and one byte: a letter with more is of the new one
        if matches!(self.key, Key::Char(_)) && bytes.len() > 2 {
            return false;
        }
        let mut decoder = Decoder::default();
        let mut told = decoder.feed(&bytes);
        told.extend(decoder.settle());
        matches!(told.as_slice(), [Event::Key(key)] if self.is(key))
    }

    fn event(&self) -> KeyEvent {
        KeyEvent::new(self.key, self.held)
    }

    pub fn is(&self, key: &KeyEvent) -> bool {
        key.is(self.held, self.key)
    }

    /// As it is written on the keys.
    pub fn name(&self) -> String {
        let mut name = String::new();
        for (is_held, word) in [
            (self.held.control, "Ctrl+"),
            (self.held.alt, "Alt+"),
            (self.held.shift, "Shift+"),
        ] {
            if is_held {
                name += word;
            }
        }
        match self.key {
            Key::Char(' ') => name + "Space",
            Key::Char(c) => name + &c.to_uppercase().to_string(),
            Key::F(number) => format!("{name}F{number}"),
            _ => name,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read_all(text: &str) -> (Settings, Vec<String>) {
        let (mut settings, mut wrong) = (Settings::default(), vec![]);
        settings.take(&serde_json::from_str(text).unwrap(), &mut wrong);
        (settings, wrong)
    }

    #[test]
    fn a_key_is_read_as_people_write_it() {
        for (text, name) in [
            ("ctrl+space", "Ctrl+Space"),
            ("Ctrl + Space", "Ctrl+Space"),
            ("CONTROL+G", "Ctrl+G"),
            ("alt+m", "Alt+M"),
            ("alt+space", "Alt+Space"),
            ("alt+1", "Alt+1"),
            ("f12", "F12"),
            ("Shift+F5", "Shift+F5"),
            ("ctrl+alt+g", "Ctrl+Alt+G"),
        ] {
            assert_eq!(Shortcut::parse(text).unwrap().name(), name);
        }
    }

    #[test]
    fn a_key_that_would_take_something_away_is_refused() {
        for text in [
            "",
            "+",
            "g",
            "space",
            "shift+g",
            "f0",
            "f13",
            "f+5",
            "escape",
            "ctrl",
            "ctrl+",
            "ctrl++",
            "super+g",
            "ctrl+ж",
            "ctrl+pageup",
            // Tab, Enter and Backspace in an old terminal
            "ctrl+i",
            "ctrl+m",
            "ctrl+h",
            // the same as Ctrl+Space, as 1 and as Ctrl+P
            "ctrl+2",
            "ctrl+1",
            "ctrl+shift+p",
        ] {
            assert!(Shortcut::parse(text).is_err(), "{text:?}");
        }
    }

    #[test]
    fn the_menu_opens_whatever_is_in_the_file() {
        let usual = Settings::default();
        assert_eq!(usual.menu, Shortcut::parse("ctrl+space").unwrap());
        for text in [
            r#"{"menu": 5}"#,
            r#"{"menu": "ctrl+i"}"#,
            r#"{"menu": null}"#,
        ] {
            let (settings, wrong) = read_all(text);
            assert_eq!(settings, usual, "{text}");
            assert!(
                wrong.len() == 1 && wrong[0].contains("Ctrl+Space"),
                "{wrong:?}"
            );
        }
        let (settings, wrong) = read_all(r#"{"menu": "f12", "agent": "no", "other": []}"#);
        assert_eq!((settings.menu.name(), settings.agent), ("F12".into(), true));
        assert_eq!(wrong.len(), 1);
        let (settings, wrong) = read_all(r#"{"agent_width": 41.5}"#);
        assert_eq!((settings.agent_width, wrong.len()), (415, 0));
        for text in ["0", "100", "\"40\"", "-1e300"] {
            let (settings, wrong) = read_all(&format!("{{\"agent_width\": {text}}}"));
            assert_eq!((settings, wrong.len()), (usual.clone(), 1), "{text}");
        }
        // the name before
        assert!(!read_all(r#"{"videops": false}"#).0.agent);
    }

    #[test]
    fn saving_leaves_the_rest_of_the_file() {
        let name = format!("omni-settings-test-{}.json", std::process::id());
        let path = std::env::temp_dir().join(name);
        let of = |text: &str| {
            std::fs::write(&path, text).unwrap();
            Settings::load_from(path.clone())
        };
        let (mut settings, wrong) = of(r#"{"videops": true, "menu": "alt+m", "mine": [1]}"#);
        assert_eq!((settings.menu.name(), wrong.len()), ("Alt+M".into(), 0));
        settings.agent = false;
        settings.save_agent().unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        let there: Value = serde_json::from_str(&text).unwrap();
        let wanted = serde_json::json!({"agent": false, "menu": "alt+m", "mine": [1]});
        assert_eq!(there, wanted);
        // another omni has not turned the agent off, and does not turn it on
        settings.agent = true;
        settings.agent_width = 412;
        settings.save_agent_width().unwrap();
        let (again, _) = Settings::load_from(path.clone());
        assert_eq!((again.agent, again.agent_width), (false, 412));
        // a comma is missing: the menu opens, and the file is not lost
        let broken = "{\"menu\": \"f12\" \"mine\": 1}";
        let (settings, wrong) = of(broken);
        assert_eq!(
            (settings.menu.name(), wrong.len()),
            ("Ctrl+Space".into(), 1)
        );
        assert!(settings.save_agent().is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), broken);
        std::fs::remove_file(&path).unwrap();
        let (settings, wrong) = Settings::load_from(path.clone());
        assert!(wrong.is_empty());
        settings.save_agent().unwrap();
        std::fs::remove_file(&path).unwrap();
    }
}
