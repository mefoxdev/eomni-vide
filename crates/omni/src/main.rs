//! omni: the platform of an administrator, in a terminal. It is made for
//! omniterm and works in others too: there it may look plainer, but it can do
//! the same.

mod desk;
mod page;
mod settings;
mod view;

use desk::{Desk, Out, Signal};
use omni_daemon::client;
use omni_proto::{Size, Theme};
use omni_term::style::Rgb;
use omni_tui::Rect;
use omni_tui::features::Features;
use omni_tui::input::Event;
use omni_tui::screen::Screen;
use omni_tui::tty::{self, Tty};
use page::Page;
use settings::Settings;
use std::error::Error;
use std::process::ExitCode;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};
use view::Places;

const USAGE: &str = "usage: omni [options]
  -c, --compatibility  use only what any terminal knows
  --version

omni asks the terminal what it can do. In another one than omniterm it turns
to compatibility by itself. Sessions live on when omni is closed.";

/// Pictures come no closer together than this.
const FRAME: Duration = Duration::from_millis(16);

fn main() -> ExitCode {
    let mut is_plain = false;
    for arg in std::env::args().skip(1) {
        match arg.as_str() {
            // see `omni_daemon::client::join`
            "--daemon" => return omni_daemon::server::main(),
            "-c" | "--compatibility" => is_plain = true,
            "--version" => {
                println!("omni {}", env!("CARGO_PKG_VERSION"));
                return ExitCode::SUCCESS;
            }
            "-h" | "--help" => {
                println!("{USAGE}");
                return ExitCode::SUCCESS;
            }
            _ => {
                eprintln!("omni: unknown option {arg}\n{USAGE}");
                return ExitCode::from(2);
            }
        }
    }
    match run(is_plain) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("omni: {e}");
            ExitCode::FAILURE
        }
    }
}

fn run(is_plain: bool) -> Result<(), Box<dyn Error>> {
    // what goes wrong here can still be said in the usual way
    let link = client::join()?;
    let mut tty = Tty::open()?;
    let mut features = tty.ask()?;
    if is_plain {
        features = features.plain();
    }
    let is_full = features.is_omniterm() && !is_plain;
    let mode = if is_full {
        ""
    } else {
        "совместимость"
    };
    let notice = (!is_full).then(|| match (&features.name, is_plain) {
        (_, true) => "Режим совместимости включён ключом -c. Вид проще, функции те же.".into(),
        (Some(name), false) => {
            format!("Режим совместимости: это {name}, а не omniterm. Вид проще, функции те же.")
        }
        (None, false) => {
            "Режим совместимости: это не omniterm. Вид проще, функции те же.".to_string()
        }
    });

    let (tell, signals) = mpsc::channel();
    let mut size = tty.size()?;
    let theme = theme(&features);
    let settings = Settings::load();
    let mut desk = Desk::new(link, theme, page_size(size), settings, notice, tell.clone())?;
    let mut screen = Screen::new(size.columns, size.rows, features.clone());
    tty.enter(&features)?;
    tty.listen(move |event| tell.send(Signal::Input(event)).is_ok())?;
    // it may have changed before anybody listened
    size = tty.size()?;
    screen.resize(size.columns, size.rows);

    let mut places = Places::default();
    let (mut title, mut follows) = (String::new(), false);
    let mut is_old = true;
    let mut drawn: Option<Instant> = None;
    loop {
        // what is put off, and the time to look again
        let mut next = desk.tick();
        let mut soon = |then: Option<Instant>| next = next.into_iter().chain(then).min();
        if is_old {
            let held = desk.active_terminal().and_then(|page| page.is_held());
            let then = drawn
                .map(|at| at + FRAME)
                .filter(|then| Instant::now() < *then);
            if held.or(then).is_some() {
                soon(held.or(then));
            } else {
                desk.resize(page_size(size));
                let bytes = screen.draw(|buffer| view::draw(&mut desk, mode, buffer, &mut places));
                tty.write(&bytes)?;
                drawn = Some(Instant::now());
                let turns = desk.active_terminal().and_then(|page| page.turns());
                is_old = turns.is_some();
                soon(turns);
            }
        }
        // a program in a tab may want to hear of every movement
        let wants = desk
            .active_terminal()
            .is_some_and(|page| page.follows_mouse());
        if wants != follows {
            follows = wants;
            tty.write(if wants {
                b"\x1b[?1003h"
            } else {
                b"\x1b[?1003l\x1b[?1002h"
            })?;
        }
        let now = desk.active().map_or("omni".into(), |page| match page {
            Page::Terminal(_) => format!("{} — omni", page.title()),
            _ => "omni".into(),
        });
        if now != title {
            title = now;
            tty.write(format!("\x1b]2;{title}\x1b\\").as_bytes())?;
        }

        let signal = match next {
            None => signals.recv().map_err(|_| RecvTimeoutError::Disconnected),
            Some(then) => signals.recv_timeout(then.saturating_duration_since(Instant::now())),
        };
        let mut signal = match signal {
            Ok(signal) => Some(signal),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => return Ok(()),
        };
        while let Some(now) = signal {
            match now {
                Signal::Input(Event::Leave) => return Ok(()),
                Signal::Input(Event::Resize) => {
                    size = tty.size()?;
                    screen.resize(size.columns, size.rows);
                    is_old = true;
                }
                Signal::Input(event) => {
                    hear(&mut desk, event, &places);
                    is_old = true;
                }
                Signal::Changed(session) => is_old |= desk.changed(session),
                Signal::Ended(session) => {
                    desk.ended(session);
                    is_old = true;
                }
                Signal::Listed => {
                    desk.listed();
                    is_old = true;
                }
            }
            for out in desk.take_out() {
                match out {
                    Out::Quit => return Ok(()),
                    Out::Bell => tty.write(b"\x07")?,
                    Out::Copy { text, primary } => {
                        let place = if primary { 'p' } else { 'c' };
                        let data = base64(text.as_bytes());
                        tty.write(format!("\x1b]52;{place};{data}\x1b\\").as_bytes())?;
                    }
                }
            }
            signal = signals.try_recv().ok();
        }
    }
}

fn hear(desk: &mut Desk, event: Event, places: &Places) {
    match event {
        Event::Key(key) => desk.key(&key),
        Event::Paste(text) => desk.paste(&text),
        Event::Focus(has) => desk.focused(has),
        Event::Mouse { action, x, y, held } => {
            let (target, at) = places.at(x, y);
            desk.mouse(action, target, at, held);
        }
        Event::Answer(_) | Event::Resize | Event::Leave => {}
    }
}

fn page_size(size: tty::Size) -> Size {
    let area = view::page_area(Rect::new(0, 0, size.columns, size.rows));
    Size {
        columns: area.width.max(2),
        rows: area.height.max(1),
        cell_width: size.cell_width,
        cell_height: size.cell_height,
    }
}

/// The colours of this terminal, for programs in it that ask.
fn theme(features: &Features) -> Theme {
    let number = |c: Rgb| u32::from_be_bytes([0, c.0, c.1, c.2]);
    // those of an old terminal, when this one keeps them to itself
    let usual = |i: usize| {
        let on = if i < 8 { 0xaa } else { 0xff };
        let part = |bit: usize| if i & bit != 0 { on } else { 0 };
        part(1) << 16 | part(2) << 8 | part(4)
    };
    let [text, window, cursor] = features.colors.map(|c| c.map(number));
    let text = text.unwrap_or(0xcccccc);
    Theme {
        palette: std::array::from_fn(|i| features.palette[i].map_or(usual(i), number)),
        foreground: text,
        background: window.unwrap_or(0),
        cursor: cursor.unwrap_or(text),
    }
}

fn base64(bytes: &[u8]) -> String {
    const LETTERS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for part in bytes.chunks(3) {
        let bits = part.iter().fold(0u32, |all, &b| all << 8 | u32::from(b));
        let bits = bits << (8 * (3 - part.len()));
        for i in 0..4 {
            if i <= part.len() {
                let letter = LETTERS[(bits >> (18 - 6 * i) & 63) as usize];
                out.push(char::from(letter));
            } else {
                out.push('=');
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_as_everyone_writes_it() {
        for (text, code) in [("", ""), ("f", "Zg=="), ("fo", "Zm8="), ("foo", "Zm9v")] {
            assert_eq!(base64(text.as_bytes()), code);
        }
        assert_eq!(base64("Ж?>".as_bytes()), "0JY/Pg==");
    }
}
