//! EoMNI ViDE, the desktop app. So far a prototype: one window with a
//! terminal, to find out whether GPUI is fit for it.

mod demo;
mod frames;
mod keyboard;
mod paint;
mod strip;
mod tabs;
mod theme;
mod view;

use frames::FrameLog;
use gpui::{
    App, Bounds, Context, TitlebarOptions, Window, WindowBounds, WindowOptions, prelude::*, px,
    size,
};
use keyboard::Keyboard;
use omni_daemon::client::Session;
use omni_proto::{Opener, Size};
use omni_term::terminal::Terminal;
use paint::Painter;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Instant;
use tabs::Tabs;

const USAGE: &str = "usage: omni [options] [-e program arguments...]
  --font NAME       the font, monospaced
  --font-size PX    its size in pixels
  --history LINES   how many lines to keep
  --frames FILE     write down when each frame was drawn
  --demo scroll     scroll a long text for 10 seconds and leave
  --demo layers     show pictures under and over the text
  --demo tabs       show what tabs can look like
  --agent-tab       show the place of the agent, who is not there yet

Sessions live on when the window is closed: the next window without -e shows
those that nobody looks at.";

#[derive(Clone, Copy, PartialEq)]
enum Demo {
    Scroll,
    Layers,
    Tabs,
}

struct Options {
    font: String,
    font_size: f32,
    history: u32,
    frames: Option<PathBuf>,
    demo: Option<Demo>,
    agent_tab: bool,
    program: Vec<String>,
}

fn main() -> ExitCode {
    // see `tabs::join`
    if std::env::args().nth(1).as_deref() == Some("--daemon") {
        return omni_daemon::server::main();
    }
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
        agent_tab: false,
        program: vec![],
    };
    while let Some(arg) = args.next() {
        if arg == "-e" {
            options.program = args.collect();
            break;
        }
        if arg == "--agent-tab" {
            options.agent_tab = true;
            continue;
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
                    "tabs" => Demo::Tabs,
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
    let painter = Painter::new(options.font.into(), px(options.font_size));
    let program = Some(options.program).filter(|words| !words.is_empty());
    let (demo, frames) = (options.demo, options.frames);
    let opened = cx.open_window(window, move |window, cx| {
        cx.set_global(Keyboard::new(window));
        let frames = frames.map(FrameLog::new);
        let agent = options.agent_tab || demo == Some(Demo::Tabs);
        let history = options.history;
        let tabs = cx.new(|cx| Tabs::new(painter, history, program, agent, frames, window, cx));
        if let Some(demo) = demo {
            tabs.update(cx, |tabs, cx| show(demo, tabs, history, window, cx));
        }
        let ending = tabs.downgrade();
        cx.on_app_quit(move |cx| {
            _ = ending.update(cx, |tabs, cx| tabs.save_frames(cx));
            async {}
        })
        .detach();
        tabs
    });
    cx.spawn(async move |cx| {
        if let Err(e) = opened.await {
            eprintln!("omni: no window: {e:#}");
            cx.update(|cx| cx.quit());
        }
    })
    .detach();
}

/// Terminals without a program.
fn show(demo: Demo, tabs: &mut Tabs, history: u32, window: &mut Window, cx: &mut Context<Tabs>) {
    // the window tells the true size with its first frame
    let size = Size {
        columns: 80,
        rows: 24,
        cell_width: 8,
        cell_height: 16,
    };
    let mut add =
        |by, fill: &dyn Fn(&mut Terminal), window: &mut Window, cx: &mut Context<Tabs>| {
            let session = Session::still(size, history, &theme::theme(), fill);
            tabs.add(session, by, "zsh".into(), window, cx);
            tabs.active().cloned()
        };
    match demo {
        Demo::Scroll => {
            if let Some(view) = add(Opener::Person, &demo::fill, window, cx) {
                view.update(cx, |view, cx| {
                    demo::scroll(view, Instant::now(), window, cx)
                });
            }
        }
        Demo::Layers => {
            let text = |t: &mut Terminal| t.feed(demo::LAYERS_TEXT.as_bytes());
            if let Some(view) = add(Opener::Person, &text, window, cx) {
                view.update(cx, |view, _| view.pictures = demo::pictures());
            }
        }
        Demo::Tabs => {
            for (by, title) in demo::TITLES {
                let text = format!("\x1b]0;{title}\x07This is \u{ab}{title}\u{bb}.\r\n");
                add(by, &|t: &mut Terminal| t.feed(text.as_bytes()), window, cx);
            }
        }
    }
}
