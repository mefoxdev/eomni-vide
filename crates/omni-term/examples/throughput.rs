//! How fast the core takes the output of a program, with no window and no PTY.
//!
//! cargo run --release -p omni-term --example throughput [file]

use omni_term::style::Rgb;
use omni_term::terminal::{Colors, Size, Terminal};
use std::time::Instant;

/// The kernel gives a PTY's output in pieces of about this size.
const PIECE: usize = 1 << 16;
const BYTES: usize = 24 << 20;
const RUNS: usize = 5;

fn main() {
    if let Some(path) = std::env::args().nth(1) {
        let data = std::fs::read(&path).expect("cannot read the file");
        measure(&path, &data);
        return;
    }
    for (name, line) in samples() {
        let data = line.repeat(BYTES / line.len() + 1);
        measure(name, data.as_bytes());
    }
}

fn samples() -> Vec<(&'static str, String)> {
    let log = "2026-12-28T16:07:24 web-1 nginx: 10.0.0.7 GET /api/v1/hosts 200 1532 0.004\r\n";
    let colored: String = (0..12)
        .map(|i| format!("\x1b[{}m{:<5}\x1b[0m ", 31 + i % 6, "word"))
        .collect();
    let unique: String = (0..60)
        .map(|i| format!("\x1b[38;2;{};{};{}m#", i * 4, 255 - i * 4, i))
        .collect();
    vec![
        ("ascii log", log.into()),
        ("short lines", "y\r\n".into()),
        ("16 colours", colored + "\r\n"),
        ("24-bit colour per cell", unique + "\r\n"),
        (
            "cyrillic",
            "Служба остановлена, перезапуск через пять секунд\r\n".into(),
        ),
        ("cjk", "服务已停止,五秒后重新启动。服务已停止。\r\n".into()),
        ("emoji", "👩\u{200d}💻 🇩🇪 👍🏽 ok ❤\u{fe0f}\r\n".into()),
        (
            "full screen redraw",
            (1..=50)
                .map(|y| format!("\x1b[{y};1H\x1b[K{y} {}", "=".repeat(150)))
                .collect(),
        ),
    ]
}

fn measure(name: &str, data: &[u8]) {
    let mut speeds: Vec<f64> = (0..RUNS)
        .map(|_| {
            let mut terminal = terminal();
            let start = Instant::now();
            for piece in data.chunks(PIECE) {
                terminal.feed(piece);
            }
            data.len() as f64 / start.elapsed().as_secs_f64() / 1e6
        })
        .collect();
    speeds.sort_by(f64::total_cmp);
    let (low, middle, high) = (speeds[0], speeds[RUNS / 2], speeds[RUNS - 1]);
    println!("{name:<24} {middle:>6.0} MB/s  ({low:.0} to {high:.0})");
}

fn terminal() -> Terminal {
    let grey = Rgb(200, 200, 200);
    let colors = Colors::new([grey; 16], grey, Rgb(0, 0, 0), grey);
    let size = Size {
        columns: 200,
        rows: 50,
        cell_width: 9,
        cell_height: 18,
    };
    Terminal::new(size, 10_000, colors)
}
