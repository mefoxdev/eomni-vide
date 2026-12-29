//! What the daemon can be asked to do. The app, the agent and later scripts
//! all come through here; the full list is in docs/architecture.md.
//!
//! Who asks is not part of an action: the daemon knows it from the connection
//! and never believes a message about it.

use serde::{Deserialize, Serialize};
use serde_json::Value;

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
    /// Gives `sessions`: a list of [`SessionInfo`].
    #[serde(rename = "session.list")]
    SessionList,
    /// Starts a program in a new terminal on the machine of the daemon. Gives
    /// `session`: its number.
    #[serde(rename = "session.open")]
    SessionOpen(Open),
    /// The terminal comes in the stream of this number, which the client has
    /// chosen: first a snapshot, then all that changes.
    #[serde(rename = "session.attach")]
    SessionAttach {
        session: u64,
        stream: u32,
        theme: Theme,
        /// What the client sends in the stream is typed in the terminal.
        input: bool,
        /// The client draws in a terminal itself. If it runs in this very
        /// session, or in one that shows it, there would be no end to it.
        nested: bool,
    },
    #[serde(rename = "session.resize")]
    SessionResize { session: u64, size: Size },
    /// Ends the session and what runs in it.
    #[serde(rename = "session.close")]
    SessionClose { session: u64 },
    /// From now on the client is told when the list of sessions has changed.
    #[serde(rename = "session.watch")]
    SessionWatch,
    /// Asks the omni that shows the terminal of the one who asks to open more
    /// of them beside it. Gives `reach`: a [`Reach`]. There is no place for a
    /// program or for text on purpose: it is always the shell of the person.
    #[serde(rename = "pane.open")]
    PaneOpen { arrangement: Arrangement },
    /// Gives `reach`: how far such a wish would come from here. Nothing is
    /// opened.
    #[serde(rename = "pane.reach")]
    PaneReach,
    /// The client can open panes: from now on it is told when one is wanted
    /// beside a terminal it shows.
    #[serde(rename = "pane.serve")]
    PaneServe,
    /// Keeps the order of the tabs of a window. What a tab is, a terminal or
    /// something else, is the business of the app: the daemon only keeps it.
    #[serde(rename = "layout.save")]
    LayoutSave { app: String, layout: Value },
    /// Gives `layouts`: those of the windows of this app that have gone. They
    /// are given once.
    #[serde(rename = "layout.take")]
    LayoutTake { app: String },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Open {
    /// The app that opens it: each finds its own sessions again.
    pub app: String,
    pub size: Size,
    /// How many lines to keep above the screen.
    pub history: u32,
    pub theme: Theme,
    /// The program and its arguments. None: the shell of the person.
    #[serde(default)]
    pub program: Option<Vec<String>>,
    /// All of its variables. None: those of the daemon.
    #[serde(default)]
    pub environment: Option<Vec<(String, String)>>,
    /// Where it starts. None: at home.
    #[serde(default)]
    pub directory: Option<String>,
}

/// The terminals that `pane.open` asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Arrangement {
    One,
    /// Two, one over the other.
    VDouble,
    /// Two, one beside the other.
    HDouble,
}

/// How far the wish of `pane.open` has come.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reach {
    /// An omni that shows this terminal was told of it.
    Told,
    /// It is a session of the daemon, but no omni shows it now.
    Unseen,
    /// Whoever asks runs in no session of this daemon.
    Outside,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Size {
    pub columns: u16,
    pub rows: u16,
    /// In pixels, for programs that draw pictures.
    pub cell_width: u16,
    pub cell_height: u16,
}

/// The colours of the window: a program may ask for them. Each is `0xRRGGBB`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Theme {
    pub palette: [u32; 16],
    pub foreground: u32,
    pub background: u32,
    pub cursor: u32,
}

/// Who has opened a session. Only the daemon says so.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Opener {
    Person,
    Agent,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionInfo {
    pub session: u64,
    pub by: Opener,
    pub app: String,
    /// How many windows show it now.
    pub windows: usize,
    /// The client that asks runs in this session.
    pub is_here: bool,
    /// What the program calls itself.
    pub title: String,
    /// The program it was opened with.
    pub program: String,
    /// What would be lost with the session. None: a shell that waits.
    pub running: Option<String>,
    /// Where its program is now, if that can be told.
    #[serde(default)]
    pub directory: Option<String>,
}

impl Action {
    /// No wildcard: a new action does not compile until someone has decided.
    pub fn risk(&self) -> Risk {
        match self {
            Action::SessionList => Risk::Look,
            Action::SessionAttach { input: false, .. } => Risk::Look,
            // whoever types in a shell can do anything
            Action::SessionAttach { input: true, .. } => Risk::Danger,
            Action::SessionOpen(open) => match (&open.program, &open.environment) {
                (None, None) => Risk::Change,
                // a program can be any command, and so can a variable
                _ => Risk::Danger,
            },
            Action::SessionResize { .. } => Risk::Change,
            // what runs in it is lost
            Action::SessionClose { .. } => Risk::Danger,
            Action::SessionWatch | Action::PaneReach | Action::PaneServe => Risk::Look,
            Action::PaneOpen { .. } => Risk::Change,
            Action::LayoutSave { .. } | Action::LayoutTake { .. } => Risk::Change,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_json_of_an_action_is_fixed() {
        let theme = Theme {
            palette: [1; 16],
            foreground: 0xcdd6f4,
            background: 2,
            cursor: 3,
        };
        let action = Action::SessionOpen(Open {
            app: "omni".into(),
            size: Size {
                columns: 80,
                rows: 24,
                cell_width: 9,
                cell_height: 18,
            },
            history: 10_000,
            theme,
            program: None,
            environment: None,
            directory: None,
        });
        let value = json!({
            "name": "session.open",
            "app": "omni",
            "size": {"columns": 80, "rows": 24, "cell_width": 9, "cell_height": 18},
            "history": 10_000,
            "theme": {
                "palette": vec![1; 16], "foreground": 0xcdd6f4, "background": 2, "cursor": 3,
            },
        });
        assert_eq!(serde_json::from_value::<Action>(value).unwrap(), action);
        let there = serde_json::to_value(&action).unwrap();
        assert_eq!(serde_json::from_value::<Action>(there).unwrap(), action);
        assert_eq!(action.risk(), Risk::Change);
        assert_eq!(
            serde_json::to_value(Action::SessionList).unwrap(),
            json!({"name": "session.list"})
        );
        let two = json!({"name": "pane.open", "arrangement": "vdouble"});
        let arrangement = Arrangement::VDouble;
        assert_eq!(
            serde_json::to_value(Action::PaneOpen { arrangement }).unwrap(),
            two
        );
    }
}
