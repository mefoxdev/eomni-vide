//! What the daemon can be asked to do. The app, the agent and later scripts
//! all come through here; the full list is in docs/architecture.md.
//!
//! Who asks is not part of an action: the daemon knows it from the connection
//! and never believes a message about it.

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Risk {
    /// Changes nothing.
    Look,
    /// Changes something, within bounds that are known beforehand.
    Change,
    /// Can do anything, or cannot be undone.
    Danger,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "name")]
pub enum Action {
    #[serde(rename = "session.list")]
    SessionList,
    /// Opens a shell in a new terminal on the machine of the daemon.
    #[serde(rename = "session.open")]
    SessionOpen { columns: u16, rows: u16 },
    #[serde(rename = "session.resize")]
    SessionResize {
        session: u64,
        columns: u16,
        rows: u16,
    },
    #[serde(rename = "session.close")]
    SessionClose { session: u64 },
}

impl Action {
    /// No wildcard: a new action does not compile until someone has decided.
    pub fn risk(&self) -> Risk {
        match self {
            Action::SessionList => Risk::Look,
            Action::SessionOpen { .. } | Action::SessionResize { .. } => Risk::Change,
            // what runs in it is lost
            Action::SessionClose { .. } => Risk::Danger,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_json_of_an_action_is_fixed() {
        let action = Action::SessionOpen {
            columns: 80,
            rows: 24,
        };
        let value = json!({"name": "session.open", "columns": 80, "rows": 24});
        assert_eq!(serde_json::to_value(&action).unwrap(), value);
        assert_eq!(serde_json::from_value::<Action>(value).unwrap(), action);
        assert_eq!(
            serde_json::to_value(Action::SessionList).unwrap(),
            json!({"name": "session.list"})
        );
    }
}
