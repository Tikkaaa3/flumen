use std::time::Instant;

use gpui::{
    App, Bounds, Context, MouseButton, MouseDownEvent, MouseMoveEvent, Path, PathBuilder, Pixels,
    Point, ScrollEvent, Window, WindowBounds, WindowOptions, canvas, div, point, prelude::*, px,
    rgb, size,
};
use gpui_platform::application;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Mode {
    Retessellate,
    Cached,
    Culled,
    Batched,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Layout {
    Spread,
    Dense,
}

struct Stroke {
    points: Vec<Point<Pixels>>,
    bounds: Bounds<Pixels>,
    path: Path<Pixels>,
}

fn tessellate(points: &[Point<Pixels>], offset: Point<Pixels>) -> Path<Pixels> {
    let mut b = PathBuilder::stroke(px(2.));
    b.move_to(points[0] + offset);
    for p in &points[1..] {
        b.line_to(*p + offset);
    }
    if points.len() == 1 {
        b.line_to(points[0] + offset + point(px(0.5), px(0.5)));
    }
    b.build().unwrap()
}

impl Stroke {
    fn new(points: Vec<Point<Pixels>>) -> Self {
        let path = tessellate(&points, Point::default());
        Stroke {
            bounds: path.bounds,
            points,
            path,
        }
    }
}

fn batch(strokes: &[Stroke]) -> Vec<Path<Pixels>> {
    strokes
        .chunks(64)
        .map(|chunk| {
            let mut b = PathBuilder::stroke(px(2.));
            for s in chunk {
                b.move_to(s.points[0]);
                for p in &s.points[1..] {
                    b.line_to(*p);
                }
            }
            b.build().unwrap()
        })
        .collect()
}

fn shifted(path: &Path<Pixels>, by: Point<Pixels>) -> Path<Pixels> {
    let mut p = path.clone();
    for v in &mut p.vertices {
        v.xy_position += by;
    }
    p.bounds.origin += by;
    p
}

struct Bench {
    frames_left: usize,
    last_frame: Option<Instant>,
    intervals: Vec<f64>,
    paint_ms: Vec<f64>,
}

struct Ink {
    strokes: Vec<Stroke>,
    batches: Vec<Path<Pixels>>,
    current: Option<Vec<Point<Pixels>>>,
    scroll: Point<Pixels>,
    mode: Mode,
    layout: Layout,
    bench: Option<Bench>,
    label: String,
}

fn generate(n: usize, layout: Layout, points: Option<usize>) -> Vec<Stroke> {
    let mut rng = fastrand::Rng::with_seed(3);
    (0..n)
        .map(|_| {
            let height = if layout == Layout::Spread {
                20_000.
            } else {
                600.
            };
            let (mut x, mut y) = (40. + rng.f32() * 880., 40. + rng.f32() * height);
            let pts = (0..points.unwrap_or_else(|| rng.usize(20..80)))
                .map(|_| {
                    x += rng.f32() * 8. - 4.;
                    y += rng.f32() * 8. - 4.;
                    point(px(x), px(y))
                })
                .collect();
            Stroke::new(pts)
        })
        .collect()
}

fn pct(xs: &mut [f64], p: f64) -> f64 {
    xs.sort_by(f64::total_cmp);
    xs[((xs.len() - 1) as f64 * p).round() as usize]
}

impl Ink {
    fn on_down(&mut self, e: &MouseDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.current = Some(vec![e.position - self.scroll]);
        cx.notify();
    }

    fn on_move(&mut self, e: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(pts) = &mut self.current
            && e.pressed_button == Some(MouseButton::Left)
        {
            pts.push(e.position - self.scroll);
            cx.notify();
        }
    }

    fn on_up(&mut self, _: &gpui::MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(pts) = self.current.take() {
            self.strokes.push(Stroke::new(pts));
            cx.notify();
        }
    }

    fn on_scroll(&mut self, e: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.scroll.y += e.delta.pixel_delta(px(20.)).y;
        cx.notify();
    }
}

impl Render for Ink {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(bench) = &mut self.bench {
            let now = Instant::now();
            if let Some(last) = bench.last_frame {
                bench.intervals.push((now - last).as_secs_f64() * 1000.0);
            }
            bench.last_frame = Some(now);
            if bench.frames_left == 0 {
                let mut i = std::mem::take(&mut bench.intervals);
                let mut p = std::mem::take(&mut bench.paint_ms);
                println!(
                    "{} frame-interval-ms p50={:.2} p95={:.2} max={:.2} | paint-cpu-ms p50={:.2} p95={:.2} max={:.2} | frames={}",
                    self.label,
                    pct(&mut i, 0.5),
                    pct(&mut i, 0.95),
                    pct(&mut i, 1.0),
                    pct(&mut p, 0.5),
                    pct(&mut p, 0.95),
                    pct(&mut p, 1.0),
                    p.len()
                );
                cx.quit();
            } else {
                bench.frames_left -= 1;
                self.scroll.y = if self.layout == Layout::Spread {
                    px(-(bench.frames_left as f32 * 60.) % 19_000.)
                } else {
                    px((bench.frames_left % 2) as f32)
                };
                window.request_animation_frame();
            }
        }

        let entity = cx.entity();
        let scroll = self.scroll;
        let mode = self.mode;
        div()
            .size_full()
            .bg(rgb(0xfafaf9))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_down))
            .on_mouse_move(cx.listener(Self::on_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_up))
            .on_scroll(cx.listener(Self::on_scroll))
            .child(
                canvas(
                    |_, _, _| {},
                    move |bounds, _, window, cx| {
                        let t = Instant::now();
                        let origin = bounds.origin + scroll;
                        let viewport = Bounds::new(-scroll, bounds.size);
                        let ink = entity.read(cx);
                        let color = rgb(0x1c1917);
                        for s in &ink.strokes {
                            match mode {
                                Mode::Retessellate => {
                                    window.paint_path(tessellate(&s.points, origin), color)
                                }
                                Mode::Cached => window.paint_path(shifted(&s.path, origin), color),
                                Mode::Batched => {}
                                Mode::Culled => {
                                    if s.bounds.intersects(&viewport) {
                                        window.paint_path(shifted(&s.path, origin), color)
                                    }
                                }
                            }
                        }
                        if mode == Mode::Batched {
                            for b in &ink.batches {
                                if b.bounds.intersects(&viewport) {
                                    window.paint_path(shifted(b, origin), color);
                                }
                            }
                        }
                        if let Some(pts) = &ink.current
                            && !pts.is_empty()
                        {
                            window.paint_path(tessellate(pts, origin), color);
                        }
                        let ms = t.elapsed().as_secs_f64() * 1000.0;
                        entity.update(cx, |ink, _| {
                            if let Some(b) = &mut ink.bench {
                                b.paint_ms.push(ms);
                            }
                        });
                    },
                )
                .size_full(),
            )
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let arg = |name: &str| {
        args.iter()
            .position(|a| a == name)
            .and_then(|i| args.get(i + 1).cloned())
    };
    let n: usize = arg("--bench").map_or(0, |v| v.parse().unwrap());
    let mode = match arg("--mode").as_deref() {
        Some("retess") => Mode::Retessellate,
        Some("cached") => Mode::Cached,
        Some("batched") => Mode::Batched,
        _ => Mode::Culled,
    };
    let layout = match arg("--layout").as_deref() {
        Some("dense") => Layout::Dense,
        _ => Layout::Spread,
    };
    let points: Option<usize> = arg("--points").map(|v| v.parse().unwrap());
    let frames: usize = arg("--frames").map_or(240, |v| v.parse().unwrap());

    application().run(move |cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(960.), px(640.)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            },
            |_, cx| {
                let t = Instant::now();
                let strokes = generate(n, layout, points);
                let batches = batch(&strokes);
                if n > 0 {
                    println!(
                        "tessellate-{n}-strokes-ms={:.1}",
                        t.elapsed().as_secs_f64() * 1000.0
                    );
                }
                cx.new(|_| Ink {
                    strokes,
                    batches,
                    current: None,
                    scroll: Point::default(),
                    mode,
                    layout,
                    bench: (n > 0).then(|| Bench {
                        frames_left: frames,
                        last_frame: None,
                        intervals: vec![],
                        paint_ms: vec![],
                    }),
                    label: format!("n={n} points={points:?} layout={layout:?} mode={mode:?}"),
                })
            },
        )
        .unwrap();
        cx.activate(true);
    });
}
