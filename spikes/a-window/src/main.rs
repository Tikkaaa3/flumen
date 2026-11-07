use std::time::Instant;

use gpui::{
    App, Bounds, Context, Window, WindowBounds, WindowOptions, div, prelude::*, px, rgb, size,
};
use gpui_platform::application;

struct Empty {
    started: Instant,
    reported: bool,
    exit_after_first_frame: bool,
}

impl Render for Empty {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.reported {
            self.reported = true;
            let render_ms = self.started.elapsed().as_secs_f64() * 1000.0;
            let started = self.started;
            let exit = self.exit_after_first_frame;
            window.on_next_frame(move |_, cx| {
                let frame_ms = started.elapsed().as_secs_f64() * 1000.0;
                println!("first-render-ms={render_ms:.1} first-frame-ms={frame_ms:.1}");
                if exit {
                    cx.quit();
                }
            });
        }
        let _ = cx;
        div()
            .size_full()
            .bg(rgb(0xfafaf9))
            .text_color(rgb(0x44403c))
            .flex()
            .items_center()
            .justify_center()
            .child("Focus")
    }
}

fn main() {
    let started = Instant::now();
    let exit_after_first_frame = std::env::args().any(|a| a == "--exit-after-first-frame");
    let app = application();
    let platform_ms = started.elapsed().as_secs_f64() * 1000.0;
    app.run(move |cx: &mut App| {
        let app_ready_ms = started.elapsed().as_secs_f64() * 1000.0;
        let bounds = Bounds::centered(None, size(px(960.), px(640.)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            },
            |_, cx| {
                cx.new(|_| Empty {
                    started,
                    reported: false,
                    exit_after_first_frame,
                })
            },
        )
        .unwrap();
        let window_open_ms = started.elapsed().as_secs_f64() * 1000.0;
        println!("platform-ms={platform_ms:.1} app-ready-ms={app_ready_ms:.1} window-open-ms={window_open_ms:.1}");
        cx.activate(true);
    });
}
