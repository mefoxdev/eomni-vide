//! What omni draws with in a terminal: a layer of our own over the buffers and
//! the layouts of `ratatui-core`. Its input knows every key omniterm can tell,
//! its output every kind of a line, and both fall back to what an old terminal
//! understands.

pub mod features;
pub mod input;
pub mod screen;
pub mod tty;
pub mod widgets;

pub use ratatui_core::buffer::Buffer;
pub use ratatui_core::layout::{Position, Rect};
pub use ratatui_core::style::{Color, Modifier, Style};
