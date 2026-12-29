//! What a person has set once and for all.

use serde::{Deserialize, Serialize};
use std::io;
use std::path::PathBuf;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// The tab of the agent is shown.
    pub videops: bool,
}

impl Default for Settings {
    fn default() -> Settings {
        Settings { videops: true }
    }
}

impl Settings {
    fn path() -> io::Result<PathBuf> {
        let config = match std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from) {
            Some(path) if path.is_absolute() => path,
            _ => std::env::home_dir()
                .ok_or_else(|| io::Error::other("there is no home directory"))?
                .join(".config"),
        };
        Ok(config.join("omni/settings.json"))
    }

    /// Those of the file; what cannot be read is as it is without one.
    pub fn load() -> Settings {
        let text = Settings::path().and_then(std::fs::read_to_string);
        let parsed = text.ok().and_then(|text| serde_json::from_str(&text).ok());
        parsed.unwrap_or_default()
    }

    pub fn save(&self) -> io::Result<()> {
        let path = Settings::path()?;
        if let Some(directory) = path.parent() {
            std::fs::create_dir_all(directory)?;
        }
        // a full disk must not leave half a file
        let new = path.with_extension("new");
        std::fs::write(&new, serde_json::to_string_pretty(self)? + "\n")?;
        std::fs::rename(new, path)
    }
}
