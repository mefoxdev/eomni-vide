//! What the prototype shows by itself: smooth scrolling and pictures between
//! the layers of the text.

use crate::paint::Picture;
use crate::view::TerminalView;
use gpui::{Bounds, Context, RenderImage, Window, point, size};
use image::{Frame, RgbaImage};
use omni_proto::Opener;
use omni_term::terminal::Terminal;
use std::sync::Arc;
use std::time::Instant;

const LINES: usize = 10_000;
const SCROLL_SECONDS: f64 = 10.;
/// Lines in a second: as fast as a quick flick of a touchpad.
const SCROLL_SPEED: f64 = 120.;

/// A long coloured listing.
pub fn fill(terminal: &mut Terminal) {
    for i in 0..LINES {
        let mut line = format!("\x1b[90m{i:>6}\x1b[0m ");
        for n in 0..12 {
            let color = 31 + (i + n) % 6;
            let words = ["nginx", "служба", "10.0.0.7", "GET", "перезапуск", "200"];
            let word = words[(i * 7 + n) % words.len()];
            line += &format!("\x1b[{color}m{word:<11}\x1b[0m");
        }
        terminal.feed((line + "\r\n").as_bytes());
    }
}

/// Scrolls up and down for a while and leaves.
pub fn scroll(
    view: &mut TerminalView,
    started: Instant,
    window: &Window,
    cx: &Context<TerminalView>,
) {
    let mut last = started;
    let mut direction = -1.;
    step(view, started, &mut last, &mut direction);
    next(started, last, direction, window, cx);
}

fn step(view: &mut TerminalView, started: Instant, last: &mut Instant, direction: &mut f64) {
    let now = Instant::now();
    let lines = now.duration_since(*last).as_secs_f64() * SCROLL_SPEED;
    // half of the time up, half down
    if now.duration_since(started).as_secs_f64() > SCROLL_SECONDS / 2. {
        *direction = 1.;
    }
    view.scroll_by(lines * *direction);
    *last = now;
}

fn next(
    started: Instant,
    mut last: Instant,
    mut direction: f64,
    window: &Window,
    cx: &Context<TerminalView>,
) {
    let view = cx.entity();
    window.on_next_frame(move |window, cx| {
        view.update(cx, |view, cx| {
            if started.elapsed().as_secs_f64() > SCROLL_SECONDS {
                return cx.quit();
            }
            step(view, started, &mut last, &mut direction);
            cx.notify();
            next(started, last, direction, window, cx);
        });
    });
}

/// Who has opened a tab and what the program in it calls itself.
pub const TITLES: [(Opener, &str); 4] = [
    (Opener::Person, "fox@web-1: /var/log/nginx"),
    (Opener::Agent, "journalctl -u nginx"),
    (Opener::Person, ""),
    (
        Opener::Person,
        "a title that is much longer than a tab and has to end somewhere",
    ),
];

pub const LAYERS_TEXT: &str = "\x1b[2J\x1b[H\
    \r\n  A picture under coloured cells, one under the text, one over it.\r\n\r\n\
    \x1b[1m  plain text plain text plain text plain text plain text\x1b[0m\r\n\
    \x1b[44m  blue cells blue cells blue cells blue cells blue cells \x1b[0m\r\n\
    \x1b[1m  plain text plain text plain text plain text plain text\x1b[0m\r\n\
    \x1b[44m  blue cells blue cells blue cells blue cells blue cells \x1b[0m\r\n\
    \x1b[1m  plain text plain text plain text plain text plain text\x1b[0m\r\n\r\n\
    \x1b[4m  single\x1b[0m \x1b[4:2mdouble\x1b[0m \x1b[4:3;58;5;1mcurly\x1b[0m \
    \x1b[4:4mdotted\x1b[0m \x1b[4:5mdashed\x1b[0m \x1b[9mstrike\x1b[0m \x1b[3mitalic\x1b[0m \
    \x1b[2mfaint\x1b[0m \x1b[7minverse\x1b[0m\r\n\
    \x20 漢字 кириллица 👩\u{200d}💻 🇩🇪 👍🏽 ❤\u{fe0f} e\u{301} ┌──┬──┐ ░▒▓█\r\n";

/// Half transparent squares: red under the cells, green under the text, white
/// over it.
pub fn pictures() -> Vec<Picture> {
    let square = |color, z, x| Picture {
        image: plain(color),
        z,
        place: Bounds::new(point(x, 2.5), size(12., 6.)),
    };
    vec![
        square([255, 40, 40, 255], i32::MIN, 3.),
        square([40, 200, 80, 200], -1, 20.),
        square([255, 255, 255, 140], 1, 37.),
    ]
}

fn plain([r, g, b, a]: [u8; 4]) -> Arc<RenderImage> {
    // GPUI wants blue first
    let pixels = RgbaImage::from_pixel(64, 64, image::Rgba([b, g, r, a]));
    Arc::new(RenderImage::new([Frame::new(pixels)]))
}
