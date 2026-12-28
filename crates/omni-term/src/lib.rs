//! The terminal core of Omni.
//!
//! It turns the bytes of a program into a grid and tells what to write back.
//! It knows nothing of windows, fonts, PTYs, threads or the clipboard: whoever
//! drives it owns those. Bytes come from machines nobody has to trust, so
//! everything here has a limit and nothing here panics on input.
//!
//! What is here so far are the types that cannot be changed later without
//! rewriting the grid or the renderer. The parser and the grid come next.

pub mod cell;
pub mod layer;
pub mod reply;
