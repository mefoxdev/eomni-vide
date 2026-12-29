//! The protocol between the app and the daemon. The same one goes through
//! `ssh host omnid stdio` to the daemon of a server. See docs/architecture.md.

pub mod action;
pub mod frame;
pub mod message;

pub use action::{Action, Arrangement, Open, Opener, Reach, Risk, SessionInfo, Size, Theme};
pub use frame::{Frame, Kind};
pub use message::{Message, VERSION};
