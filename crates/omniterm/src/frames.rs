//! When frames were drawn and how long it took, to judge GPUI by numbers.

use std::fmt::Write;
use std::path::PathBuf;
use std::time::Instant;

pub struct FrameLog {
    path: PathBuf,
    begun: Instant,
    /// When a frame was begun and when all of it was handed to GPUI.
    frames: Vec<(Instant, Instant)>,
}

impl FrameLog {
    pub fn new(path: PathBuf) -> FrameLog {
        FrameLog {
            path,
            begun: Instant::now(),
            frames: vec![],
        }
    }

    pub fn add(&mut self, started: Instant) {
        self.frames.push((started, Instant::now()));
    }

    /// Lines of `start work`, in microseconds.
    pub fn save(&self) {
        let mut out = String::new();
        for (start, end) in &self.frames {
            let at = start.duration_since(self.begun).as_micros();
            _ = writeln!(out, "{at} {}", end.duration_since(*start).as_micros());
        }
        if let Err(e) = std::fs::write(&self.path, out) {
            eprintln!("omniterm: the frames were not saved: {e}");
        }
    }
}
