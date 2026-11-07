use gpui::{
    App, Bounds, Context, FocusHandle, Focusable, KeyBinding, PathBuilder, Pixels, Point, TextRun,
    Window, WindowBounds, WindowOptions, WrappedLine, actions, canvas, div, fill, point,
    prelude::*, px, rgb, size,
};
use gpui_platform::application;

actions!(
    anchor,
    [
        InsertParagraph,
        InsertWords,
        DeleteParagraph,
        Variant1,
        Variant2,
        Variant3,
        Reset
    ]
);

const PAGE: Size = Size { w: 420., h: 560. };
const MARGIN: f32 = 44.;
const GAP: f32 = 24.;
const LINE: f32 = 20.;
const PARA_GAP: f32 = 10.;

struct Size {
    w: f32,
    h: f32,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Variant {
    PageFixed,
    Paragraph,
    Character,
}

#[derive(Clone, Copy, Debug)]
enum Anchor {
    Page {
        page: usize,
        origin: Point<Pixels>,
    },
    Paragraph {
        id: u32,
        offset: Point<Pixels>,
    },
    Character {
        id: u32,
        ix: usize,
        offset: Point<Pixels>,
    },
}

struct Stroke {
    points: Vec<Point<Pixels>>,
    anchors: [Anchor; 3],
}

struct Para {
    id: u32,
    text: String,
}

struct Placed {
    id: u32,
    page: usize,
    origin: Point<Pixels>,
    line: WrappedLine,
}

struct Doc {
    focus: FocusHandle,
    paras: Vec<Para>,
    next_id: u32,
    strokes: Vec<Stroke>,
    variant: Variant,
    placed: Vec<Placed>,
}

fn page_origin(page: usize) -> Point<Pixels> {
    point(px(GAP + page as f32 * (PAGE.w + GAP)), px(56.))
}

const FILLER: [&str; 5] = [
    "Pages should feel like paper. Text flows from one page to the next as you write, and drawings live on the page with it.",
    "This paragraph is long enough to wrap across several lines so that inserting text above it pushes it down the page and eventually onto the next page, which is the case we care about.",
    "Short paragraph.",
    "A medium paragraph that wraps onto a second line and maybe a third one too.",
    "The circled word below is the one the drawing refers to.",
];

impl Doc {
    fn initial() -> Vec<Para> {
        let mut paras: Vec<Para> = (0..6)
            .map(|i| Para {
                id: i,
                text: FILLER[i as usize % FILLER.len()].into(),
            })
            .collect();
        paras[4].text =
            "Remember this: the IMPORTANT detail is that ink must stay with the text it marks, even after edits."
                .into();
        paras
    }

    fn layout(&mut self, window: &mut Window) {
        let style = window.text_style();
        let font_size = px(14.);
        let width = px(PAGE.w - 2. * MARGIN);
        let mut page = 0;
        let mut y = MARGIN;
        self.placed.clear();
        for p in &self.paras {
            let run = TextRun {
                len: p.text.len(),
                font: style.font(),
                color: rgb(0x292524).into(),
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            let line = window
                .text_system()
                .shape_text(p.text.clone().into(), font_size, &[run], Some(width), None)
                .unwrap()
                .into_iter()
                .next()
                .unwrap();
            let h = line.size(px(LINE)).height.as_f32();
            if y + h > PAGE.h - MARGIN && y > MARGIN {
                page += 1;
                y = MARGIN;
            }
            self.placed.push(Placed {
                id: p.id,
                page,
                origin: point(px(MARGIN), px(y)),
                line,
            });
            y += h + PARA_GAP;
        }
    }

    fn placed(&self, id: u32) -> Option<&Placed> {
        self.placed.iter().find(|p| p.id == id)
    }

    fn abs(&self, page: usize, local: Point<Pixels>) -> Point<Pixels> {
        page_origin(page) + local
    }

    fn create_strokes(&mut self) {
        let Some(p) = self.placed(4) else { return };
        let ix = self.paras[4].text.find("IMPORTANT").unwrap();
        let start = p.line.position_for_index(ix, px(LINE)).unwrap();
        let end = p.line.position_for_index(ix + 9, px(LINE)).unwrap();
        let center = p.origin + point((start.x + end.x) / 2., start.y + px(LINE / 2.));
        let rx = (end.x - start.x) / 2. + px(8.);
        let circle: Vec<_> = (0..=40)
            .map(|i| {
                let t = i as f32 / 40. * std::f32::consts::TAU;
                center + point(rx * t.cos(), px(14. * t.sin()))
            })
            .collect();
        let arrow_tip = p.origin + point(px(-6.), px(LINE / 2.));
        let arrow = vec![
            arrow_tip - point(px(34.), px(0.)),
            arrow_tip,
            arrow_tip + point(px(-8.), px(-6.)),
            arrow_tip,
            arrow_tip + point(px(-8.), px(6.)),
        ];
        let page = p.page;
        let mut made = vec![];
        for pts in [circle, arrow] {
            let local: Vec<_> = pts.clone();
            let bbox_center = {
                let (mut lo, mut hi) = (local[0], local[0]);
                for q in &local {
                    lo = point(lo.x.min(q.x), lo.y.min(q.y));
                    hi = point(hi.x.max(q.x), hi.y.max(q.y));
                }
                point((lo.x + hi.x) / 2., (lo.y + hi.y) / 2.)
            };
            let in_para = bbox_center - p.origin;
            let ix = p
                .line
                .closest_index_for_position(
                    point(in_para.x.max(px(0.)), in_para.y.max(px(0.))),
                    px(LINE),
                )
                .unwrap_or_else(|i| i);
            let char_pos = p.origin + p.line.position_for_index(ix, px(LINE)).unwrap();
            let anchors = [
                Anchor::Page {
                    page,
                    origin: Point::default(),
                },
                Anchor::Paragraph {
                    id: 4,
                    offset: p.origin,
                },
                Anchor::Character {
                    id: 4,
                    ix,
                    offset: char_pos,
                },
            ];
            made.push(Stroke {
                points: local,
                anchors,
            });
        }
        self.strokes = made;
    }

    fn resolve(&self, s: &Stroke) -> Option<Vec<Point<Pixels>>> {
        let anchor = s.anchors[self.variant as usize];
        let (page, shift) = match anchor {
            Anchor::Page { page, origin } => (page, origin),
            Anchor::Paragraph { id, offset } => {
                let p = self.placed(id)?;
                (p.page, p.origin - offset)
            }
            Anchor::Character { id, ix, offset } => {
                let p = self.placed(id)?;
                let len = self.paras.iter().find(|q| q.id == id)?.text.len();
                let pos = p.origin + p.line.position_for_index(ix.min(len), px(LINE))?;
                (p.page, pos - offset)
            }
        };
        Some(
            s.points
                .iter()
                .map(|q| self.abs(page, *q + shift))
                .collect(),
        )
    }

    fn shift_char_anchors(&mut self, id: u32, at: usize, by: isize) {
        for s in &mut self.strokes {
            if let Anchor::Character { id: aid, ix, .. } = &mut s.anchors[2]
                && *aid == id
                && *ix >= at
            {
                *ix = (*ix as isize + by).max(at as isize) as usize;
            }
        }
    }

    fn insert_paragraph(&mut self, _: &InsertParagraph, _: &mut Window, cx: &mut Context<Self>) {
        let id = self.next_id;
        self.next_id += 1;
        self.paras.insert(
            0,
            Para {
                id,
                text: FILLER[1].into(),
            },
        );
        cx.notify();
    }

    fn insert_words(&mut self, _: &InsertWords, _: &mut Window, cx: &mut Context<Self>) {
        let words =
            "These new words were typed before the circled word, so it moves along the line. ";
        if let Some(p) = self.paras.iter_mut().find(|p| p.id == 4) {
            p.text.insert_str(0, words);
        }
        self.shift_char_anchors(4, 0, words.len() as isize);
        cx.notify();
    }

    fn delete_paragraph(&mut self, _: &DeleteParagraph, _: &mut Window, cx: &mut Context<Self>) {
        if self.paras.first().is_some_and(|p| p.id != 4) {
            self.paras.remove(0);
        }
        cx.notify();
    }

    fn set_variant(&mut self, v: Variant, cx: &mut Context<Self>) {
        self.variant = v;
        cx.notify();
    }
}

impl Render for Doc {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.layout(window);
        if self.strokes.is_empty() {
            self.create_strokes();
        }
        let pages = self.placed.iter().map(|p| p.page).max().unwrap_or(0) + 1;
        let ink: Vec<Vec<Point<Pixels>>> = self
            .strokes
            .iter()
            .filter_map(|s| self.resolve(s))
            .collect();
        let placed = std::mem::take(&mut self.placed);
        let label = format!(
            "Variant {}: {:?}    keys: 1 2 3 switch, P insert paragraph at top, W insert words before circled word, D delete top paragraph, R reset",
            self.variant as usize + 1,
            self.variant
        );
        div()
            .key_context("Doc")
            .track_focus(&self.focus)
            .on_action(cx.listener(Self::insert_paragraph))
            .on_action(cx.listener(Self::insert_words))
            .on_action(cx.listener(Self::delete_paragraph))
            .on_action(cx.listener(|d, _: &Variant1, _, cx| d.set_variant(Variant::PageFixed, cx)))
            .on_action(cx.listener(|d, _: &Variant2, _, cx| d.set_variant(Variant::Paragraph, cx)))
            .on_action(cx.listener(|d, _: &Variant3, _, cx| d.set_variant(Variant::Character, cx)))
            .on_action(cx.listener(|d, _: &Reset, _, cx| {
                d.paras = Doc::initial();
                d.strokes.clear();
                cx.notify()
            }))
            .size_full()
            .bg(rgb(0xe7e5e4))
            .font_family("Segoe UI")
            .text_size(px(13.))
            .child(div().p(px(16.)).text_color(rgb(0x44403c)).child(label))
            .child(
                canvas(
                    |_, _, _| {},
                    move |_, _, window, cx| {
                        for page in 0..pages {
                            let o = page_origin(page);
                            window.paint_quad(fill(
                                Bounds::new(o, size(px(PAGE.w), px(PAGE.h))),
                                rgb(0xffffff),
                            ));
                        }
                        for p in &placed {
                            p.line
                                .paint(
                                    page_origin(p.page) + p.origin,
                                    px(LINE),
                                    gpui::TextAlign::Left,
                                    None,
                                    window,
                                    cx,
                                )
                                .unwrap();
                        }
                        for pts in &ink {
                            let mut b = PathBuilder::stroke(px(2.));
                            b.move_to(pts[0]);
                            for q in &pts[1..] {
                                b.line_to(*q);
                            }
                            window.paint_path(b.build().unwrap(), rgb(0xdc2626));
                        }
                    },
                )
                .absolute()
                .size_full(),
            )
    }
}

impl Focusable for Doc {
    fn focus_handle(&self, _: &App) -> gpui::FocusHandle {
        self.focus.clone()
    }
}

fn main() {
    application().run(|cx: &mut App| {
        cx.bind_keys([
            KeyBinding::new("p", InsertParagraph, None),
            KeyBinding::new("w", InsertWords, None),
            KeyBinding::new("d", DeleteParagraph, None),
            KeyBinding::new("1", Variant1, None),
            KeyBinding::new("2", Variant2, None),
            KeyBinding::new("3", Variant3, None),
            KeyBinding::new("r", Reset, None),
        ]);
        let bounds = Bounds::centered(None, size(px(1380.), px(680.)), cx);
        let window = cx
            .open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    ..Default::default()
                },
                |_, cx| {
                    cx.new(|cx| Doc {
                        focus: cx.focus_handle(),
                        paras: Doc::initial(),
                        next_id: 100,
                        strokes: vec![],
                        variant: Variant::PageFixed,
                        placed: vec![],
                    })
                },
            )
            .unwrap();
        window
            .update(cx, |d, w, cx| {
                w.focus(&d.focus, cx);
                cx.activate(true);
            })
            .unwrap();
    });
}
