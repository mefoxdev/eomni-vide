//! The terminal core of Omni.
//!
//! It turns the bytes of a program into a grid and tells what to write back.
//! It knows nothing of windows, fonts, PTYs, threads or the clipboard: whoever
//! drives it owns those. Bytes come from machines nobody has to trust, so
//! everything here has a limit and nothing here panics on input.

pub mod cell;
pub mod grid;
pub mod input;
pub mod keys;
pub mod layer;
pub mod mouse;
pub mod parser;
pub mod reply;
pub mod snapshot;
pub mod style;
pub mod terminal;
pub mod viewer;
