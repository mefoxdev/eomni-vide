//! Messages of the control stream, one JSON object in a frame.

use crate::action::{Action, Arrangement};
use crate::frame::{CONTROL, Frame, Kind};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Both sides must speak the same version. A snapshot of a terminal is a part
/// of the protocol too: when its layout changes, this number does.
pub const VERSION: u32 = 4;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Message {
    /// The first message of each side.
    Hello {
        version: u32,
    },
    /// The action stays raw: an unknown one gets an error, and the connection
    /// lives on.
    Request {
        id: u64,
        action: Value,
    },
    Done {
        id: u64,
        result: Value,
    },
    Failed {
        id: u64,
        error: String,
    },
    /// To those who watch: the list of sessions has changed. Many changes make
    /// one message.
    Changed,
    /// To the omni that serves panes: somebody in this session, which it shows,
    /// wants more terminals beside it.
    Pane {
        session: u64,
        arrangement: Arrangement,
    },
}

impl Message {
    pub fn request(id: u64, action: &Action) -> serde_json::Result<Message> {
        Ok(Message::Request {
            id,
            action: serde_json::to_value(action)?,
        })
    }

    pub fn to_frame(&self) -> serde_json::Result<Frame> {
        Ok(Frame {
            stream: CONTROL,
            kind: Kind::Message,
            payload: serde_json::to_vec(self)?,
        })
    }

    pub fn from_frame(frame: &Frame) -> serde_json::Result<Message> {
        serde_json::from_slice(&frame.payload)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_survive_a_frame() {
        let request = Message::request(5, &Action::SessionList).unwrap();
        for message in [Message::Hello { version: VERSION }, request] {
            let frame = message.to_frame().unwrap();
            assert_eq!(Message::from_frame(&frame).unwrap(), message);
        }
    }
}
