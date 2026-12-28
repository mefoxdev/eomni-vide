//! EoMNI ViDE, the desktop app. So far an empty window: the terminal comes
//! with the prototype that decides whether GPUI stays.

use gpui::{
    App, Bounds, Context, TitlebarOptions, Window, WindowBounds, WindowOptions, div, prelude::*,
    px, rgb, size,
};

struct Omni;

impl Render for Omni {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .size_full()
            .justify_center()
            .items_center()
            .bg(rgb(0x16181d))
            .text_color(rgb(0xd8dee9))
            .child("Omni")
    }
}

fn main() {
    gpui_platform::application().run(|cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(1000.), px(640.)), cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions {
                title: Some("EoMNI ViDE".into()),
                ..Default::default()
            }),
            app_id: Some("omni".into()),
            ..Default::default()
        };
        let window = cx.open_window(options, |_, cx| cx.new(|_| Omni));
        cx.spawn(async move |cx| {
            if let Err(e) = window.await {
                eprintln!("omni: no window: {e:#}");
                cx.update(|cx| cx.quit());
            }
        })
        .detach();
    });
}
