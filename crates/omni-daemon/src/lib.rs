//! The daemon, and how to reach it. It holds the terminals with the programs
//! in them, so they live on when a window closes or crashes.

pub mod client;
mod outbox;
pub mod place;
mod pty;
pub mod server;
mod session;
pub mod strip;
#[cfg(test)]
mod tests;
