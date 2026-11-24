//! The Place rows of the settings panel: where the pick sits and how big it
//! is, as numbers to read and to type. A lone shape also shows its angle. A
//! number takes effect on `Enter`, as one undo step, and `Esc` puts the
//! field back.

use focus_model::TextBox;
use gpui::{
    AnyElement, App, Context, Entity, Focusable, Subscription, Window, div, prelude::*, px,
};

use super::DocumentEditor;
use super::picks::{Xform, placed_shape};
use super::pointer::Picked;
use crate::replay::probe;
use crate::text_field::{Cancelled, Submitted, TextField};
use crate::theme::Theme;

/// One number of the Place rows.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Field {
    X,
    Y,
    W,
    H,
    Angle,
}

impl Field {
    const ALL: [Field; 5] = [Field::X, Field::Y, Field::W, Field::H, Field::Angle];

    fn label(self) -> &'static str {
        match self {
            Field::X => "X",
            Field::Y => "Y",
            Field::W => "W",
            Field::H => "H",
            Field::Angle => "\u{2220}",
        }
    }

    fn name(self) -> &'static str {
        match self {
            Field::X => "X position",
            Field::Y => "Y position",
            Field::W => "Width",
            Field::H => "Height",
            Field::Angle => "Angle in degrees",
        }
    }

    fn probe(self) -> &'static str {
        match self {
            Field::X => "panel-x",
            Field::Y => "panel-y",
            Field::W => "panel-w",
            Field::H => "panel-h",
            Field::Angle => "panel-angle",
        }
    }
}

/// The Place fields, made the first time a pick shows them.
pub struct Place {
    fields: Vec<(Field, Entity<TextField>)>,
    _events: Vec<Subscription>,
}

/// Where the pick sits, as the fields show it, in page units.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Spot {
    /// The top-left corner: of a lone shape's box before it is turned, of a
    /// lone box, or of the frame around the pick.
    at: [f32; 2],
    size: [f32; 2],
    /// A lone shape's angle, in degrees from 0 up to 360.
    angle: Option<f32>,
    /// A box's height follows its text, so it can't be typed.
    height_fixed: bool,
    /// The widths a lone box may take.
    widths: Option<(f32, f32)>,
}

impl Spot {
    fn value(&self, field: Field) -> Option<f32> {
        Some(match field {
            Field::X => self.at[0],
            Field::Y => self.at[1],
            Field::W => self.size[0],
            Field::H => self.size[1],
            Field::Angle => self.angle?,
        })
    }
}

/// A number as a field shows it: whole page units, or whole degrees.
fn shown(field: Field, value: f32) -> String {
    let rounded = value.round();
    let rounded = if rounded == 0. { 0. } else { rounded };
    match field {
        Field::Angle => format!("{rounded}\u{B0}"),
        _ => format!("{rounded}"),
    }
}

/// A typed number, with or without a degree sign.
fn parse(text: &str) -> Option<f32> {
    let text = text.trim().trim_end_matches('\u{B0}').trim();
    let value: f32 = text.parse().ok()?;
    value.is_finite().then_some(value)
}

/// An angle in degrees from 0 up to 360.
fn degrees(radians: f32) -> f32 {
    radians.to_degrees().rem_euclid(360.)
}

/// What typing `value` into `field` does to a pick at `spot`, or `None`
/// when it changes nothing or can't be taken.
fn xform_for(spot: &Spot, field: Field, value: f32) -> Option<Xform> {
    let now = spot.value(field)?;
    if (value - now).abs() < 0.5 {
        return None;
    }
    let scale = |along: usize, to: f32| {
        let from = spot.size[along];
        (from > 0. && to >= 1.).then(|| {
            let ratio = to / from;
            Xform::Scale {
                pivot: spot.at,
                sx: if along == 0 { ratio } else { 1. },
                sy: if along == 1 { ratio } else { 1. },
            }
        })
    };
    match field {
        Field::X => Some(Xform::Move([value - now, 0.])),
        Field::Y => Some(Xform::Move([0., value - now])),
        Field::W => {
            let to = match spot.widths {
                Some((low, high)) => value.clamp(low, high),
                None => value,
            };
            scale(0, to)
        }
        Field::H if spot.height_fixed => None,
        Field::H => scale(1, value),
        Field::Angle => Some(Xform::Turn {
            pivot: [
                spot.at[0] + spot.size[0] / 2.,
                spot.at[1] + spot.size[1] / 2.,
            ],
            angle: (value - now).to_radians(),
        }),
    }
}

impl DocumentEditor {
    /// Where `picked` sits, as the Place rows show it.
    fn place_spot(&self, picked: &Picked, cx: &App) -> Option<Spot> {
        let frame = self.frame.clone()?;
        let doc = self.document(cx);
        if picked.count() == 1
            && let Some(id) = picked.shapes().first()
        {
            let shape = doc.shape(*id)?;
            let placed = placed_shape(&frame, shape)?;
            return Some(Spot {
                at: placed.at,
                size: placed.size,
                // A frame stays square to the page.
                angle: (!shape.kind().is_frame()).then(|| degrees(placed.angle)),
                height_fixed: false,
                widths: None,
            });
        }
        if picked.count() == 1
            && let Some(id) = picked.boxes().first()
        {
            let textbox = doc.textbox(*id)?;
            let column = frame.boxes().iter().find(|column| column.id == *id)?;
            let range = TextBox::widths(self.picked_image_block(cx).is_some());
            return Some(Spot {
                at: textbox.origin(),
                size: [textbox.width(), f32::from(column.bounds.size.height)],
                angle: None,
                height_fixed: true,
                widths: Some((*range.start(), *range.end())),
            });
        }
        let rect = self.pick_rect(&frame, picked, None, cx)?;
        Some(Spot {
            at: rect.origin().coords(),
            size: [f32::from(rect.width()), f32::from(rect.height())],
            angle: None,
            height_fixed: !picked.boxes().is_empty(),
            widths: None,
        })
    }

    /// Makes the fields the first time they show.
    fn place_fields(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.panel.place.is_some() {
            return;
        }
        let mut fields = vec![];
        let mut events = vec![];
        for field in Field::ALL {
            let entity = cx.new(|cx| TextField::new("", cx).named(field.name()).compact());
            events.push(cx.subscribe_in(
                &entity,
                window,
                move |editor, _, _: &Submitted, window, cx| editor.take_place(field, window, cx),
            ));
            events.push(cx.subscribe_in(
                &entity,
                window,
                move |editor, _, _: &Cancelled, window, cx| {
                    editor.refresh_place(true, window, cx);
                    window.focus(&editor.focus.clone(), cx);
                    cx.notify();
                },
            ));
            fields.push((field, entity));
        }
        self.panel.place = Some(Place {
            fields,
            _events: events,
        });
    }

    /// Whether a Place field has the keys.
    pub(super) fn typing_place(&self, window: &Window, cx: &App) -> bool {
        self.panel.place.as_ref().is_some_and(|place| {
            place
                .fields
                .iter()
                .any(|(_, field)| field.focus_handle(cx).is_focused(window))
        })
    }

    /// Shows the pick's numbers in the fields: in each one, or with
    /// `all` false only in those not being typed in.
    fn refresh_place(&mut self, all: bool, window: &Window, cx: &mut Context<Self>) {
        let Some(picked) = self.pick_now() else {
            return;
        };
        let spot = self.place_spot(&picked, cx);
        let Some(place) = &self.panel.place else {
            return;
        };
        for (field, entity) in &place.fields {
            if !all && entity.focus_handle(cx).is_focused(window) {
                continue;
            }
            let text = spot
                .and_then(|spot| spot.value(*field))
                .map(|value| shown(*field, value))
                .unwrap_or_default();
            if entity.read(cx).text() != text {
                entity.update(cx, |entity, cx| entity.set_text(&text, cx));
            }
        }
    }

    /// The number typed in `field` takes effect on the pick.
    fn take_place(&mut self, field: Field, window: &mut Window, cx: &mut Context<Self>) {
        let Some(picked) = self.pick_now() else {
            return;
        };
        let typed = self.panel.place.as_ref().and_then(|place| {
            let (_, entity) = place.fields.iter().find(|(each, _)| *each == field)?;
            parse(entity.read(cx).text())
        });
        let xform = self
            .place_spot(&picked, cx)
            .zip(typed)
            .and_then(|(spot, value)| xform_for(&spot, field, value));
        if let Some(xform) = xform {
            self.begin_input();
            self.commit_xform(&picked, xform, window, cx);
        }
        self.refresh_place(true, window, cx);
        cx.notify();
    }

    /// The Place rows for `picked`.
    pub(super) fn place_rows(
        &mut self,
        picked: &Picked,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let spot = self.place_spot(picked, cx)?;
        self.place_fields(window, cx);
        self.refresh_place(false, window, cx);
        let place = self.panel.place.as_ref()?;
        let cell = |field: Field| -> Option<AnyElement> {
            let (_, entity) = place.fields.iter().find(|(each, _)| *each == field)?;
            let fixed = field == Field::H && spot.height_fixed;
            Some(
                div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .items_center()
                    .gap(px(4.))
                    .child(
                        div()
                            .flex_none()
                            .w(px(12.))
                            .text_size(px(11.))
                            .text_color(theme.muted)
                            .child(field.label()),
                    )
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .min_w_0()
                            .when(fixed, |cell| cell.opacity(0.5))
                            .child(entity.clone())
                            .child(probe(field.probe(), 0)),
                    )
                    .into_any_element(),
            )
        };
        let pair =
            |a: Field, b: Field| div().flex().gap(px(6.)).children(cell(a)).children(cell(b));
        let mut rows = div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(
                div()
                    .text_size(px(11.))
                    .text_color(theme.muted)
                    .child("Place"),
            )
            .child(pair(Field::X, Field::Y))
            .child(pair(Field::W, Field::H));
        if spot.angle.is_some() {
            rows = rows.child(
                div()
                    .flex()
                    .gap(px(6.))
                    .children(cell(Field::Angle))
                    .child(div().flex_1()),
            );
        }
        Some(rows.into_any_element())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spot() -> Spot {
        Spot {
            at: [100., 50.],
            size: [200., 80.],
            angle: Some(0.),
            height_fixed: false,
            widths: None,
        }
    }

    #[test]
    fn a_typed_position_moves_the_pick_by_the_difference() {
        assert_eq!(
            xform_for(&spot(), Field::X, 130.),
            Some(Xform::Move([30., 0.]))
        );
        assert_eq!(
            xform_for(&spot(), Field::Y, 20.),
            Some(Xform::Move([0., -30.]))
        );
        assert_eq!(xform_for(&spot(), Field::X, 100.2), None, "no change");
    }

    #[test]
    fn a_typed_size_scales_from_the_top_left_corner() {
        assert_eq!(
            xform_for(&spot(), Field::W, 400.),
            Some(Xform::Scale {
                pivot: [100., 50.],
                sx: 2.,
                sy: 1.
            })
        );
        assert_eq!(xform_for(&spot(), Field::H, 0.), None, "too small");
        let boxed = Spot {
            height_fixed: true,
            widths: Some((80., 1600.)),
            ..spot()
        };
        assert_eq!(xform_for(&boxed, Field::H, 300.), None);
        assert_eq!(
            xform_for(&boxed, Field::W, 20.),
            Some(Xform::Scale {
                pivot: [100., 50.],
                sx: 0.4,
                sy: 1.
            }),
            "a box keeps to its widths"
        );
    }

    #[test]
    fn a_typed_angle_turns_about_the_centre() {
        let Some(Xform::Turn { pivot, angle }) = xform_for(&spot(), Field::Angle, 90.) else {
            panic!("a turn");
        };
        assert_eq!(pivot, [200., 90.]);
        assert!((angle - std::f32::consts::FRAC_PI_2).abs() < 1e-5);
    }

    #[test]
    fn numbers_show_whole_and_read_back() {
        assert_eq!(shown(Field::X, -0.3), "0");
        assert_eq!(shown(Field::Angle, 45.4), "45\u{B0}");
        assert_eq!(parse(" 45\u{B0} "), Some(45.));
        assert_eq!(parse("abc"), None);
        assert_eq!(degrees(-std::f32::consts::FRAC_PI_2), 270.);
    }
}
