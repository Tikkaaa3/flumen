use std::time::Duration;

use global_hotkey::{
    GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState,
    hotkey::{Code, HotKey, Modifiers},
};
use gpui::{
    App, AsyncApp, Bounds, Context, Entity, FocusHandle, Focusable, KeyDownEvent, MouseButton,
    MouseDownEvent, MouseMoveEvent, Pixels, Point, Window, WindowBackgroundAppearance,
    WindowBounds, WindowHandle, WindowKind, WindowOptions, div, point, prelude::*, px, rgb, rgba,
    size,
};
use gpui_platform::application;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use tray_icon::{
    Icon, MouseButtonState, TrayIconBuilder, TrayIconEvent,
    menu::{Menu, MenuEvent, MenuItem},
};

#[link(name = "dwmapi")]
unsafe extern "system" {
    fn DwmSetWindowAttribute(h: isize, attr: u32, value: *const u32, size: u32) -> i32;
}

fn remove_dwm_frame(h: isize) -> (i32, i32) {
    let none = 0xFFFF_FFFEu32;
    let square = 1u32;
    unsafe {
        (
            DwmSetWindowAttribute(h, 34, &none, 4),
            DwmSetWindowAttribute(h, 33, &square, 4),
        )
    }
}

#[link(name = "user32")]
unsafe extern "system" {
    fn GetForegroundWindow() -> isize;
    fn SetForegroundWindow(h: isize) -> i32;
    fn ShowWindow(h: isize, cmd: i32) -> i32;
    fn IsWindowVisible(h: isize) -> i32;
    fn GetWindowLongPtrW(h: isize, index: i32) -> isize;
    fn GetDpiForWindow(h: isize) -> u32;
    fn ReleaseCapture() -> i32;
    fn PostMessageW(h: isize, msg: u32, wparam: usize, lparam: isize) -> i32;
}

const COLLAPSED: f32 = 56.;
const EXPANDED: (f32, f32) = (300., 150.);

enum Event {
    Hotkey,
    TrayClick,
    Menu(String),
}

struct Hub {
    remaining: u32,
    running: bool,
    captures: Vec<String>,
}

struct Companion {
    hub: Entity<Hub>,
    focus: FocusHandle,
    expanded: bool,
    draft: String,
    press: Option<Point<Pixels>>,
    dragged: bool,
    previous_foreground: isize,
}

fn hwnd(window: &Window) -> isize {
    match HasWindowHandle::window_handle(window).unwrap().as_raw() {
        RawWindowHandle::Win32(h) => h.hwnd.get(),
        _ => 0,
    }
}

fn clock(s: u32) -> String {
    format!("{:02}:{:02}", s / 60, s % 60)
}

impl Companion {
    fn expand(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.expanded = true;
        window.resize(size(px(EXPANDED.0), px(EXPANDED.1)));
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn collapse(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let draft = std::mem::take(&mut self.draft);
        if !draft.is_empty() {
            println!("captured={draft:?}");
            self.hub.update(cx, |h, cx| {
                h.captures.push(draft);
                cx.notify();
            });
        }
        self.expanded = false;
        window.resize(size(px(COLLAPSED), px(COLLAPSED)));
        if self.previous_foreground != 0 {
            let ok = unsafe { SetForegroundWindow(self.previous_foreground) };
            println!(
                "returned-focus ok={} foreground-is-previous={}",
                ok != 0,
                unsafe { GetForegroundWindow() } == self.previous_foreground
            );
            self.previous_foreground = 0;
        }
        cx.notify();
    }

    fn on_down(&mut self, e: &MouseDownEvent, _: &mut Window, _: &mut Context<Self>) {
        println!("mouse-down at={:?}", e.position);
        self.press = Some(e.position);
        self.dragged = false;
    }

    fn on_move(&mut self, e: &MouseMoveEvent, window: &mut Window, _: &mut Context<Self>) {
        if let Some(start) = self.press
            && e.pressed_button == Some(MouseButton::Left)
            && !self.dragged
        {
            let d = e.position - start;
            if d.x.abs() + d.y.abs() > px(4.) {
                self.dragged = true;
                self.press = None;
                println!("start-window-move");
                let h = hwnd(window);
                unsafe {
                    ReleaseCapture();
                    PostMessageW(h, 0x00A1, 2, 0);
                }
            }
        }
    }

    fn on_up(&mut self, _: &gpui::MouseUpEvent, window: &mut Window, cx: &mut Context<Self>) {
        println!("mouse-up dragged={}", self.dragged);
        if self.press.take().is_some() && !self.dragged && !self.expanded {
            self.previous_foreground = unsafe { GetForegroundWindow() };
            window.activate_window();
            self.expand(window, cx);
        }
    }

    fn on_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        println!("key={:?} char={:?}", e.keystroke.key, e.keystroke.key_char);
        match e.keystroke.key.as_str() {
            "escape" => self.collapse(window, cx),
            "backspace" => {
                self.draft.pop();
                cx.notify();
            }
            "enter" if e.keystroke.modifiers.control => self.hub.update(cx, |h, cx| {
                h.running = !h.running;
                cx.notify();
            }),
            _ => {
                if let Some(ch) = &e.keystroke.key_char {
                    self.draft.push_str(ch);
                    cx.notify();
                }
            }
        }
    }
}

impl Render for Companion {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let hub = self.hub.read(cx);
        let (remaining, running) = (hub.remaining, hub.running);
        let root = div()
            .key_context("Companion")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_down))
            .on_mouse_move(cx.listener(Self::on_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_up))
            .size_full()
            .font_family("Segoe UI")
            .text_color(rgb(0xfafaf9));
        if !self.expanded {
            return root.flex().items_center().justify_center().child(
                div()
                    .size(px(46.))
                    .rounded_full()
                    .bg(rgba(0x292524f0))
                    .border_2()
                    .border_color(if running {
                        rgb(0xf97316)
                    } else {
                        rgb(0x57534e)
                    })
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(12.))
                    .child(if running {
                        clock(remaining)
                    } else {
                        "+".into()
                    }),
            );
        }
        root.child(
            div()
                .m(px(4.))
                .p(px(12.))
                .rounded(px(12.))
                .bg(rgba(0x292524f5))
                .flex()
                .flex_col()
                .gap(px(8.))
                .text_size(px(13.))
                .child(
                    div()
                        .text_color(rgb(0xa8a29e))
                        .child("Quick capture   Esc to save"),
                )
                .child(
                    div()
                        .min_h(px(48.))
                        .p(px(6.))
                        .rounded(px(6.))
                        .bg(rgba(0xffffff14))
                        .child(if self.draft.is_empty() {
                            "Write something...".to_string()
                        } else {
                            format!("{}|", self.draft)
                        }),
                )
                .child(div().text_color(rgb(0xa8a29e)).child(format!(
                    "Timer {}  {}   Ctrl+Enter start or pause",
                    clock(remaining),
                    if running { "running" } else { "paused" }
                ))),
        )
    }
}

impl Focusable for Companion {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

struct Workspace {
    hub: Entity<Hub>,
}

impl Render for Workspace {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let hub = self.hub.read(cx);
        div()
            .size_full()
            .p(px(32.))
            .bg(rgb(0xfafaf9))
            .text_color(rgb(0x292524))
            .font_family("Segoe UI")
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(div().text_size(px(28.)).child(format!(
                "Focus {}  {}",
                clock(hub.remaining),
                if hub.running { "running" } else { "paused" }
            )))
            .child(format!("Inbox ({})", hub.captures.len()))
            .children(hub.captures.iter().map(|c| format!("- {c}")))
    }
}

fn tray_icon_image() -> Icon {
    let n = 32u32;
    let mut rgba = vec![0u8; (n * n * 4) as usize];
    for y in 0..n {
        for x in 0..n {
            let (dx, dy) = (x as f32 - 15.5, y as f32 - 15.5);
            let d = (dx * dx + dy * dy).sqrt();
            let i = ((y * n + x) * 4) as usize;
            if d < 14. {
                let ring = d > 10.;
                rgba[i..i + 4].copy_from_slice(if ring {
                    &[249, 115, 22, 255]
                } else {
                    &[41, 37, 36, 255]
                });
            }
        }
    }
    Icon::from_rgba(rgba, n, n).unwrap()
}

fn open_companion(hub: Entity<Hub>, cx: &mut App) -> WindowHandle<Companion> {
    let display = cx.primary_display().unwrap().bounds();
    let origin = point(
        display.right() - px(COLLAPSED + 40.),
        display.center().y - px(COLLAPSED / 2.),
    );
    let handle = cx
        .open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                    origin,
                    size(px(COLLAPSED), px(COLLAPSED)),
                ))),
                titlebar: None,
                focus: false,
                kind: WindowKind::PopUp,
                is_resizable: false,
                is_minimizable: false,
                window_background: WindowBackgroundAppearance::Transparent,
                ..Default::default()
            },
            |_, cx| {
                cx.new(|cx| Companion {
                    hub: hub.clone(),
                    focus: cx.focus_handle(),
                    expanded: false,
                    draft: String::new(),
                    press: None,
                    dragged: false,
                    previous_foreground: 0,
                })
            },
        )
        .unwrap();
    handle
        .update(cx, |_, window, cx| {
            let h = hwnd(window);
            let ex = unsafe { GetWindowLongPtrW(h, -20) };
            if !std::env::args().any(|a| a == "--keep-dwm-frame") {
                println!("dwm-frame-removed hresults={:?}", remove_dwm_frame(h));
            }
            println!(
                "companion hwnd={h} topmost={} toolwindow={} noactivate={} dpi={} foreground-is-companion={}",
                ex & 0x8 != 0,
                ex & 0x80 != 0,
                ex & 0x0800_0000 != 0,
                unsafe { GetDpiForWindow(h) },
                unsafe { GetForegroundWindow() } == h
            );
            let hub = hub.clone();
            cx.observe(&hub, |_, _, cx| cx.notify()).detach();
        })
        .unwrap();
    handle
}

fn open_workspace(hub: Entity<Hub>, cx: &mut App) {
    let bounds = Bounds::centered(None, size(px(640.), px(420.)), cx);
    cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            ..Default::default()
        },
        |_, cx| {
            cx.new(|cx| {
                cx.observe(&hub, |_, _, cx| cx.notify()).detach();
                Workspace { hub }
            })
        },
    )
    .unwrap();
}

fn toggle_companion(companion: &WindowHandle<Companion>, cx: &mut AsyncApp) {
    let _ = companion.update(cx, |_, window, _| {
        let h = hwnd(window);
        let visible = unsafe { IsWindowVisible(h) } != 0;
        unsafe { ShowWindow(h, if visible { 0 } else { 8 }) };
        println!("tray toggled companion visible={}", !visible);
    });
}

fn main() {
    let with_workspace = std::env::args().any(|a| a == "--workspace");
    application().run(move |cx: &mut App| {
        let (tx, rx) = async_channel::unbounded::<Event>();

        let manager = GlobalHotKeyManager::new().unwrap();
        let hotkey = HotKey::new(Some(Modifiers::CONTROL | Modifiers::ALT), Code::KeyN);
        println!(
            "hotkey-registered={:?}",
            manager.register(hotkey).map_err(|e| e.to_string())
        );
        let t = tx.clone();
        GlobalHotKeyEvent::set_event_handler(Some(move |e: GlobalHotKeyEvent| {
            if e.state == HotKeyState::Pressed {
                let _ = t.try_send(Event::Hotkey);
            }
        }));

        let toggle = MenuItem::new("Show or hide companion", true, None);
        let workspace = MenuItem::new("Open workspace", true, None);
        let quit = MenuItem::new("Quit", true, None);
        let menu = Menu::with_items(&[&toggle, &workspace, &quit]).unwrap();
        let ids = [
            (toggle.id().clone(), "toggle"),
            (workspace.id().clone(), "workspace"),
            (quit.id().clone(), "quit"),
        ];
        let tray = TrayIconBuilder::new()
            .with_tooltip("Flumen")
            .with_icon(tray_icon_image())
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false)
            .build()
            .unwrap();
        if let Some(r) = tray.rect() {
            println!(
                "tray-rect x={} y={} w={} h={}",
                r.position.x, r.position.y, r.size.width, r.size.height
            );
        }
        let t = tx.clone();
        TrayIconEvent::set_event_handler(Some(move |e: TrayIconEvent| {
            if let TrayIconEvent::Click {
                button: tray_icon::MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = e
            {
                let _ = t.try_send(Event::TrayClick);
            }
        }));
        let t = tx.clone();
        MenuEvent::set_event_handler(Some(move |e: MenuEvent| {
            let name = ids
                .iter()
                .find(|(id, _)| *id == e.id)
                .map_or("?", |(_, n)| n);
            let _ = t.try_send(Event::Menu(name.to_string()));
        }));

        let hub = cx.new(|_| Hub {
            remaining: 25 * 60,
            running: false,
            captures: vec![],
        });
        let companion = open_companion(hub.clone(), cx);
        if with_workspace {
            open_workspace(hub.clone(), cx);
        }

        let tick_hub = hub.clone();
        cx.spawn(async move |cx: &mut AsyncApp| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                tick_hub.update(cx, |h, cx| {
                    if h.running && h.remaining > 0 {
                        h.remaining -= 1;
                        cx.notify();
                    }
                });
            }
        })
        .detach();

        let event_hub = hub.clone();
        cx.spawn(async move |cx: &mut AsyncApp| {
            let _keep = (manager, tray);
            while let Ok(event) = rx.recv().await {
                match event {
                    Event::Hotkey => {
                        let fg = unsafe { GetForegroundWindow() };
                        let _ = companion.update(cx, |c, window, cx| {
                            let h = hwnd(window);
                            unsafe { ShowWindow(h, 5) };
                            c.previous_foreground = fg;
                            window.activate_window();
                            c.expand(window, cx);
                            println!(
                                "hotkey foreground-is-companion={}",
                                unsafe { GetForegroundWindow() } == h
                            );
                        });
                    }
                    Event::TrayClick => toggle_companion(&companion, cx),
                    Event::Menu(name) => match name.as_str() {
                        "toggle" => toggle_companion(&companion, cx),
                        "workspace" => {
                            let hub = event_hub.clone();
                            cx.update(|cx| open_workspace(hub, cx));
                        }
                        "quit" => cx.update(|cx| cx.quit()),
                        _ => {}
                    },
                }
            }
        })
        .detach();
    });
}
