//! EoMNI ViDE, the desktop app. So far a prototype: one window with a
//! terminal, to find out whether GPUI is fit for it.

mod demo;
mod frames;
mod keyboard;
mod paint;
mod session;
mod view;

use frames::FrameLog;
use gpui::{App, Bounds, TitlebarOptions, WindowBounds, WindowOptions, prelude::*, px, size};
use keyboard::Keyboard;
use omni_term::style::Rgb;
use omni_term::terminal::{Colors, Size, Terminal};
use paint::Painter;
use session::Session;
use std::path::PathBuf;
use std::process::{Command, ExitCode};
use std::time::Instant;
use view::TerminalView;

const USAGE: &str = "usage: omni [options] [-e program arguments...]
  --font NAME       the font, monospaced
  --font-size PX    its size in pixels
  --history LINES   how many lines to keep
  --frames FILE     write down when each frame was drawn
  --demo scroll     scroll a long text for 10 seconds and leave
  --demo layers     show pictures under and over the text";

#[derive(Clone, Copy, PartialEq)]
enum Demo {
    Scroll,
    Layers,
}

struct Options {
    font: String,
    font_size: f32,
    history: usize,
    frames: Option<PathBuf>,
    demo: Option<Demo>,
    program: Vec<String>,
}

fn main() -> ExitCode {
    let options = match options(std::env::args().skip(1)) {
        Ok(options) => options,
        Err(e) => {
            eprintln!("omni: {e}\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    gpui_platform::application().run(move |cx: &mut App| open(options, cx));
    ExitCode::SUCCESS
}

fn options(mut args: impl Iterator<Item = String>) -> Result<Options, String> {
    let mut options = Options {
        font: "DejaVu Sans Mono".into(),
        font_size: 15.,
        history: 10_000,
        frames: None,
        demo: None,
        program: vec![],
    };
    while let Some(arg) = args.next() {
        if arg == "-e" {
            options.program = args.collect();
            break;
        }
        if arg == "--help" {
            println!("{USAGE}");
            std::process::exit(0);
        }
        let value = args.next().ok_or(format!("{arg} needs a value"))?;
        let wrong = || format!("{arg} cannot be {value}");
        match arg.as_str() {
            "--font" => options.font = value,
            "--font-size" => {
                options.font_size = value
                    .parse()
                    .ok()
                    .filter(|s| (4. ..=200.).contains(s))
                    .ok_or_else(wrong)?;
            }
            "--history" => options.history = value.parse().map_err(|_| wrong())?,
            "--frames" => options.frames = Some(value.into()),
            "--demo" => {
                options.demo = Some(match value.as_str() {
                    "scroll" => Demo::Scroll,
                    "layers" => Demo::Layers,
                    _ => return Err(wrong()),
                });
            }
            _ => return Err(format!("unknown option {arg}")),
        }
    }
    Ok(options)
}

fn open(options: Options, cx: &mut App) {
    let bounds = Bounds::centered(None, size(px(1000.), px(640.)), cx);
    let window = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(TitlebarOptions {
            title: Some("EoMNI ViDE".into()),
            ..Default::default()
        }),
        app_id: Some("omni".into()),
        // a terminal is often watched from another window: GPUI would show
        // only every second frame of it
        inactive_frame_interval: None,
        ..Default::default()
    };
    // the window tells the true size with its first frame
    let first = Size {
        columns: 80,
        rows: 24,
        cell_width: 8,
        cell_height: 16,
    };
    let session = match options.demo {
        Some(demo) => {
            let mut terminal = Terminal::new(first, options.history, colors());
            match demo {
                Demo::Scroll => demo::fill(&mut terminal),
                Demo::Layers => terminal.feed(demo::LAYERS_TEXT.as_bytes()),
            }
            Ok(Session::still(terminal))
        }
        None => Session::start(program(&options.program), first, options.history, colors()),
    };
    let session = match session {
        Ok(session) => session,
        Err(e) => {
            eprintln!("omni: the program did not start: {e}");
            return cx.quit();
        }
    };
    let painter = Painter::new(options.font.into(), px(options.font_size));
    let (demo, frames) = (options.demo, options.frames);
    let opened = cx.open_window(window, move |window, cx| {
        cx.set_global(Keyboard::new(window));
        let view = cx.new(|cx| TerminalView::new(session, painter, window, cx));
        view.update(cx, |view, cx| {
            view.focus(window, cx);
            view.frames = frames.map(FrameLog::new);
            match demo {
                Some(Demo::Layers) => view.pictures = demo::pictures(),
                Some(Demo::Scroll) => demo::scroll(view, Instant::now(), window, cx),
                None => {}
            }
        });
        let ending = view.downgrade();
        cx.on_app_quit(move |cx| {
            _ = ending.update(cx, |view, _| {
                if let Some(frames) = &view.frames {
                    frames.save();
                }
            });
            async {}
        })
        .detach();
        view
    });
    cx.spawn(async move |cx| {
        if let Err(e) = opened.await {
            eprintln!("omni: no window: {e:#}");
            cx.update(|cx| cx.quit());
        }
    })
    .detach();
}

/// The program after `-e`, or the shell of the person.
fn program(words: &[String]) -> Command {
    let mut command = match words {
        [program, arguments @ ..] => {
            let mut command = Command::new(program);
            command.args(arguments);
            command
        }
        [] => Command::new(std::env::var_os("SHELL").unwrap_or_else(|| "/bin/sh".into())),
    };
    command.env("TERM_PROGRAM", "omni");
    command
}

/// Catppuccin Mocha.
fn colors() -> Colors {
    let rgb = |v: u32| {
        let [_, r, g, b] = v.to_be_bytes();
        Rgb(r, g, b)
    };
    let base = [
        0x45475a, 0xf38ba8, 0xa6e3a1, 0xf9e2af, 0x89b4fa, 0xf5c2e7, 0x94e2d5, 0xbac2de, 0x585b70,
        0xf38ba8, 0xa6e3a1, 0xf9e2af, 0x89b4fa, 0xf5c2e7, 0x94e2d5, 0xa6adc8,
    ];
    Colors::new(base.map(rgb), rgb(0xcdd6f4), rgb(0x1e1e2e), rgb(0xf5e0dc))
}
