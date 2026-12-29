//! omniterm: a terminal. Its sessions live in the daemon and outlive the
//! window. It knows nothing of omni, the platform, which is a program like
//! any other in it.

mod boxes;
mod demo;
mod frames;
mod keyboard;
mod paint;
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
use omni_proto::Size;
use paint::Painter;
use std::io::{self, Write};
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Instant;
use tabs::Tabs;

const USAGE: &str = "omniterm [ключи] [-e программа аргументы...]

  --font ИМЯ         шрифт, моноширинный
  --font-size ЧИСЛО  его размер в пикселях
  --history СТРОК    сколько строк хранить
  -e ПРОГРАММА ...   открыть её вместо оболочки; ключи перед -e
  --version

  --frames ФАЙЛ      записать, когда нарисован каждый кадр
  --demo scroll      10 секунд прокручивать текст и выйти
  --demo layers      картинки под текстом и над ним

Сессии живут и после закрытия окна: следующее окно без -e
покажет те, на которые никто не смотрит.";

#[derive(Clone, Copy, PartialEq)]
enum Demo {
    Scroll,
    Layers,
}

struct Options {
    font: String,
    font_size: f32,
    history: u32,
    frames: Option<PathBuf>,
    demo: Option<Demo>,
    program: Vec<String>,
}

fn main() -> ExitCode {
    // see `omni_daemon::client::join`
    if std::env::args().nth(1).as_deref() == Some("--daemon") {
        return omni_daemon::server::main();
    }
    let options = match options(std::env::args().skip(1)) {
        Ok(options) => options,
        Err(e) => {
            eprintln!("omniterm: {e}\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    // GPUI would run without a window, and nobody would see why
    if std::env::var_os("WAYLAND_DISPLAY").is_none_or(|name| name.is_empty()) {
        eprintln!(
            "omniterm: здесь нет сеанса Wayland (нет переменной WAYLAND_DISPLAY), и окно открыть \
             негде"
        );
        return ExitCode::FAILURE;
    }
    gpui_platform::application().run(move |cx: &mut App| open(options, cx));
    ExitCode::SUCCESS
}

/// Says it and ends, also when nobody listens to the end.
fn leave(text: &str) -> ! {
    _ = writeln!(io::stdout(), "{text}");
    std::process::exit(0);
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
        let mut value = || args.next().ok_or(format!("после {arg} нужно значение"));
        let wrong = |value: String| format!("{arg} не может быть {value}");
        match arg.as_str() {
            "--font" => options.font = value()?,
            "--font-size" => {
                let size = value()?;
                let number = size.parse().ok().filter(|s| (4. ..=200.).contains(s));
                options.font_size = number.ok_or_else(|| wrong(size))?;
            }
            "--history" => {
                let lines = value()?;
                options.history = lines.parse().map_err(|_| wrong(lines))?;
            }
            "--frames" => options.frames = Some(value()?.into()),
            "--demo" => {
                options.demo = Some(match value()? {
                    demo if demo == "scroll" => Demo::Scroll,
                    demo if demo == "layers" => Demo::Layers,
                    demo => return Err(wrong(demo)),
                });
            }
            "-h" | "--help" => {
                leave(USAGE);
            }
            "--version" => {
                leave(concat!("omniterm ", env!("CARGO_PKG_VERSION")));
            }
            _ if arg.starts_with('-') => return Err(format!("нет такого ключа: {arg}")),
            _ => return Err(format!("лишнее слово: {arg}. Программу открывает ключ -e")),
        }
    }
    Ok(options)
}

fn open(options: Options, cx: &mut App) {
    let bounds = Bounds::centered(None, size(px(1000.), px(640.)), cx);
    let window = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(TitlebarOptions {
            title: Some("omniterm".into()),
            ..Default::default()
        }),
        app_id: Some("omniterm".into()),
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
        let history = options.history;
        let tabs = cx.new(|cx| Tabs::new(painter, history, program, frames, window, cx));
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
            eprintln!("omniterm: окно не открылось: {e:#}");
            cx.update(|cx| cx.quit());
        }
    })
    .detach();
}

/// A terminal without a program.
fn show(demo: Demo, tabs: &mut Tabs, history: u32, window: &mut Window, cx: &mut Context<Tabs>) {
    // the window tells the true size with its first frame
    let size = Size {
        columns: 80,
        rows: 24,
        cell_width: 8,
        cell_height: 16,
    };
    let session = Session::still(size, history, &theme::theme(), |terminal| match demo {
        Demo::Scroll => demo::fill(terminal),
        Demo::Layers => terminal.feed(demo::LAYERS_TEXT.as_bytes()),
    });
    tabs.add(session, "demo".into(), window, cx);
    if let Some(view) = tabs.active().cloned() {
        view.update(cx, |view, cx| match demo {
            Demo::Scroll => demo::scroll(view, Instant::now(), window, cx),
            Demo::Layers => view.pictures = demo::pictures(),
        });
    }
}
