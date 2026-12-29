//! omni: the platform of an administrator, in a terminal. It is made for
//! omniterm and works in others too: there it may look plainer, but it can do
//! the same.

mod desk;
mod frame;
mod install;
mod page;
mod panes;
mod settings;
mod term;
mod view;

use desk::{Around, Desk, Out, Signal, Tools};
use install::{FIND, Store};
use omni_daemon::client;
use omni_proto::Theme;
use omni_term::style::Rgb;
use omni_tui::features::Features;
use omni_tui::input::Event;
use omni_tui::screen::Screen;
use omni_tui::tty::{self, Tty};
use omni_tui::{Position, Rect};
use settings::Settings;
use std::error::Error;
use std::io::{self, Write};
use std::path::Path;
use std::process::ExitCode;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};
use view::Places;

const USAGE: &str = "omni — платформа администратора в терминале

  omni                открыть; сессии живут и после выхода
  omni -c             простой вид, понятный любому терминалу
  omni term           терминал рядом; подробности: omni term --help
  omni install find   поставить агента Find
  omni update find    обновить его
  omni remove find    удалить его
  omni --version

В другом терминале, чем omniterm, простой вид включается сам.
Полное имя ключа -c: --compatibility.";

/// Pictures come no closer together than this.
const FRAME: Duration = Duration::from_millis(16);

fn main() -> ExitCode {
    // a word may be the name of a file, and that is not always UTF-8
    let mut args = std::env::args_os();
    let name = args.next().unwrap_or_default();
    // a link by this name, in the shells of omni or beside it
    if Path::new(&name)
        .file_name()
        .is_some_and(|n| n == term::NAME)
    {
        return term::main(args);
    }
    let mut is_plain = false;
    while let Some(arg) = args.next() {
        let arg = arg.to_string_lossy();
        match arg.as_ref() {
            term::NAME => return term::main(args),
            verb if install::is_verb(verb) => return install::main(verb, args),
            // see `omni_daemon::client::join`
            "--daemon" => return omni_daemon::server::main(),
            "-c" | "--compatibility" => is_plain = true,
            "--version" => {
                tell(concat!("omni ", env!("CARGO_PKG_VERSION")));
                return ExitCode::SUCCESS;
            }
            "-h" | "--help" => {
                tell(USAGE);
                return ExitCode::SUCCESS;
            }
            _ => {
                eprintln!("omni: нет такого ключа или команды: {arg}\n\n{USAGE}");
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

/// Says it to whoever listens. That may be `head`, which leaves before the end:
/// what is being done goes on.
fn tell(text: &str) {
    _ = writeln!(io::stdout(), "{text}");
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
    let around = Around {
        theme,
        window: window(size),
        cell: (size.cell_width, size.cell_height),
    };
    let (settings, wrong) = Settings::load();
    let term = term::install();
    let trouble = term
        .as_ref()
        .err()
        .map(|e| format!("Команды term в оболочках не будет: {e}. Меню работает."));
    let store = Store::of_person();
    let tools = Tools {
        term: term.ok(),
        agent: Box::new(move || store.as_ref()?.installed(&FIND)),
    };
    let mut desk = Desk::new(link, around, settings, tools, tell.clone())?;
    let said = notice.into_iter().chain(wrong).chain(trouble);
    said.for_each(|text| desk.say(&text));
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
        let (is_new, mut next) = desk.tick();
        is_old |= is_new;
        let mut soon = |then: Option<Instant>| next = next.into_iter().chain(then).min();
        if is_old {
            let held = desk.is_held();
            let then = drawn
                .map(|at| at + FRAME)
                .filter(|then| Instant::now() < *then);
            if held.or(then).is_some() {
                soon(held.or(then));
            } else {
                desk.resize(window(size), (size.cell_width, size.cell_height));
                let bytes = screen.draw(|buffer| view::draw(&mut desk, mode, buffer, &mut places));
                tty.write(&bytes)?;
                drawn = Some(Instant::now());
                let unfinished = desk.is_unfinished();
                is_old = unfinished.is_some();
                soon(unfinished);
            }
        }
        // a program in a pane may want to hear of every movement
        let wants = desk.visible().any(|(_, page)| page.follows_mouse());
        if wants != follows {
            follows = wants;
            tty.write(if wants {
                b"\x1b[?1003h"
            } else {
                b"\x1b[?1003l\x1b[?1002h"
            })?;
        }
        let now = desk.active().map_or("omni".into(), |page| match page {
            page if page.is_terminal() => format!("{} — omni", page.title()),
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
                Signal::Wish(session, arrangement) => {
                    desk.wished(session, arrangement);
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
            let at = Position::new(x, y);
            desk.mouse(action, places.at(at), at, held);
        }
        Event::Answer(_) | Event::Resize | Event::Leave => {}
    }
}

fn window(size: tty::Size) -> Rect {
    Rect::new(0, 0, size.columns, size.rows)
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
