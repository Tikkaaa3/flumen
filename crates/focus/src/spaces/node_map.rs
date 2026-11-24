//! Clean dot-grid tag node canvas for the Notes bar.
//!
//! Displays each active tag as a draggable colored pill-node over Focus's
//! dot-grid surface, connected by subtle quadratic bezier co-occurrence curves
//! whenever notes share both tags. No persistent halo boxes or name cards:
//! only selected nodes, hovered nodes/notes, and their connecting edges light
//! up when active.

use std::collections::{BTreeSet, HashMap};

use focus_model::{Layout, NoteFilter, Space, TagColor, TagId, TagMatch};
use gpui::{
    AnyElement, Bounds, Context, Hsla, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    PathBuilder, Pixels, Point, Role, SharedString, Window, canvas, div, fill, point, prelude::*,
    px, size,
};

use super::SpacesPage;
use super::tags::Carried;
use crate::replay::probe;
use crate::shell::AppLibrary;
use crate::theme::Theme;

/// Height of the dot-grid node canvas inside the Notes bar.
pub(super) const MAP_HEIGHT: f32 = 216.;
/// Dot spacing on the canvas background, matching Focus's dot grid.
const GRID_STEP: f32 = 14.;
/// Height reserved at the bottom of the canvas for the HUD controls.
const HUD_RESERVE: f32 = 34.;
/// Segments used to sample each quadratic bezier edge smoothly.
const CURVE_STEPS: usize = 16;

/// Live drag state while dragging a tag pill-node on the canvas.
#[derive(Clone, Copy, Debug)]
pub(super) struct NodeDrag {
    pub tag: TagId,
    pub start_pos: Point<Pixels>,
    pub start_norm: (f32, f32),
    pub current_norm: (f32, f32),
    pub moved: bool,
}

#[derive(Clone)]
struct NodeItem {
    id: TagId,
    name: SharedString,
    color: TagColor,
    norm: (f32, f32),
    est_width: f32,
    count: usize,
    picked: bool,
    lit: bool,
    dim: bool,
}

#[derive(Clone, Copy)]
struct EdgeItem {
    a: usize,
    b: usize,
    color: Hsla,
    width: f32,
}

/// Deterministic organic default layout for tags that haven't been dragged yet,
/// distributing pills smoothly inside `[0.16..0.84, 0.16..0.72]` with generous
/// horizontal and vertical spacing so default pills never overlap.
pub(super) fn default_position(ix: usize, total: usize) -> (f32, f32) {
    match total {
        0 | 1 => (0.50, 0.42),
        2 => if ix == 0 { (0.30, 0.40) } else { (0.70, 0.46) },
        3 => match ix {
            0 => (0.28, 0.28),
            1 => (0.72, 0.30),
            _ => (0.50, 0.62),
        },
        4 => match ix {
            0 => (0.27, 0.24),
            1 => (0.73, 0.28),
            2 => (0.29, 0.62),
            _ => (0.71, 0.58),
        },
        5 => match ix {
            0 => (0.25, 0.21),
            1 => (0.75, 0.22),
            2 => (0.50, 0.44),
            3 => (0.26, 0.66),
            _ => (0.74, 0.65),
        },
        _ => {
            let cols = if total <= 6 { 2 } else { 3 };
            let rows = total.div_ceil(cols).max(1);
            let row = ix / cols;
            let col = ix % cols;
            let in_row = if row + 1 == rows && !total.is_multiple_of(cols) {
                total % cols
            } else {
                cols
            };
            let x_step = 0.72 / (in_row as f32);
            let x_base = 0.14 + x_step * (col as f32 + 0.5);
            let stagger = if row % 2 == 1 && in_row == cols { 0.03 } else { -0.02 };
            let y_base = if rows == 1 {
                0.44
            } else {
                0.18 + (0.50 * (row as f32) / ((rows - 1) as f32))
            };
            let y_wave = if col % 2 == 1 { 0.03 } else { -0.02 };
            ((x_base + stagger).clamp(0.16, 0.84), (y_base + y_wave).clamp(0.15, 0.71))
        }
    }
}

/// Estimates a pill-node's rendered width so its center lines up cleanly with
/// bezier edges and stays clamped inside the canvas box.
fn estimate_pill_width(name: &str, count: usize) -> f32 {
    let digits = if count >= 100 {
        3.
    } else if count >= 10 {
        2.
    } else {
        1.
    };
    let chars = name.chars().count().min(14) as f32;
    (38. + chars * 6.4 + digits * 6.).clamp(60., 148.)
}

/// Computes the pixel center of a node inside a canvas of size `(w, h)`.
fn node_center(norm: (f32, f32), est_w: f32, canvas_w: f32, canvas_h: f32) -> (f32, f32) {
    let half_w = est_w * 0.5;
    let min_x = (half_w + 8.).min(canvas_w * 0.5);
    let max_x = (canvas_w - half_w - 8.).max(min_x);
    let min_y = 20.;
    let max_y = (canvas_h - HUD_RESERVE - 14.).max(min_y);
    let cx = (norm.0 * canvas_w).clamp(min_x, max_x);
    let cy = (norm.1 * canvas_h).clamp(min_y, max_y);
    (cx, cy)
}

/// Evaluates a quadratic bezier curve at parameter `t`.
fn quad_point(a: (f32, f32), ctrl: (f32, f32), b: (f32, f32), t: f32) -> (f32, f32) {
    let u = 1. - t;
    let x = u * u * a.0 + 2. * u * t * ctrl.0 + t * t * b.0;
    let y = u * u * a.1 + 2. * u * t * ctrl.1 + t * t * b.1;
    (x, y)
}

/// Crisp 3-node connected graph icon for the Notes bar's node-map toggle button.
pub(super) fn map_icon(color: Hsla) -> AnyElement {
    canvas(
        |_, _, _| {},
        move |bounds: Bounds<Pixels>, _, window: &mut Window, _| {
            let ox = f32::from(bounds.origin.x);
            let oy = f32::from(bounds.origin.y);
            let s = f32::from(bounds.size.width).min(f32::from(bounds.size.height));
            let p = |x: f32, y: f32| point(px(ox + x * s), px(oy + y * s));

            let nodes = [(0.24, 0.28), (0.76, 0.28), (0.50, 0.76)];
            // Connecting edges
            let mut stroke = PathBuilder::stroke(px(1.25));
            for &(i, j) in &[(0, 1), (0, 2), (1, 2)] {
                stroke.move_to(p(nodes[i].0, nodes[i].1));
                stroke.line_to(p(nodes[j].0, nodes[j].1));
            }
            if let Ok(path) = stroke.build() {
                window.paint_path(path, color.opacity(0.75));
            }
            // Nodes (3 crisp circles)
            let r = (s * 0.14).max(1.8);
            for &(nx, ny) in &nodes {
                let rect = Bounds::new(
                    point(px(ox + nx * s - r), px(oy + ny * s - r)),
                    size(px(r * 2.), px(r * 2.)),
                );
                window.paint_quad(fill(rect, color).corner_radii(px(r)));
            }
        },
    )
    .size(px(14.))
    .into_any_element()
}

/// Live per-tag counts under the current filter (excluding picked tags under OR,
/// or intersecting with picked tags under AND).
pub(super) fn live_tag_counts(
    library: &AppLibrary,
    filter: &NoteFilter,
) -> (Vec<focus_model::SpaceId>, HashMap<TagId, usize>) {
    let base_filter = NoteFilter {
        tags: BTreeSet::new(),
        ..filter.clone()
    };
    let base = library.notes(&base_filter);
    let matched = library.notes(filter);
    let source: &[&Space] = match filter.tag_match {
        TagMatch::All => &matched,
        TagMatch::Any => &base,
    };
    let mut counts: HashMap<TagId, usize> = HashMap::new();
    for space in source {
        for &tag in space.tags() {
            *counts.entry(tag).or_insert(0) += 1;
        }
    }
    let matched_ids = matched.into_iter().map(Space::id).collect();
    (matched_ids, counts)
}

impl SpacesPage {
    /// Active filter summary chips shown cleanly under the top bar when the
    /// node map is folded and filters are active, so every filter stays one
    /// click away from removal.
    pub(super) fn active_filter_strip(
        &mut self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let map_open = self.workspace.read(cx).node_map_open();
        let has_any = self.filter.kind.is_some()
            || self.filter.favorites
            || self.filter.scratch
            || !self.filter.tags.is_empty();
        if map_open || self.filter.trash || !has_any {
            return None;
        }
        let mut chips: Vec<AnyElement> = Vec::new();
        if let Some(kind) = self.filter.kind {
            let label = match kind {
                Layout::Pages => "Pages",
                Layout::Canvas => "Spaces",
                Layout::Pdf => "PDFs",
            };
            chips.push(
                div()
                    .id("active-chip-kind")
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .h(px(20.))
                    .px(px(7.))
                    .rounded(px(10.))
                    .bg(theme.selected)
                    .text_size(px(10.5))
                    .text_color(theme.text)
                    .cursor_pointer()
                    .child(format!("{label} \u{00d7}"))
                    .on_click(cx.listener(|page, _, _, cx| {
                        page.filter.kind = None;
                        cx.notify();
                    }))
                    .into_any_element(),
            );
        }
        if self.filter.favorites {
            chips.push(
                div()
                    .id("active-chip-fav")
                    .flex()
                    .items_center()
                    .h(px(20.))
                    .px(px(7.))
                    .rounded(px(10.))
                    .bg(theme.accent_soft)
                    .text_size(px(10.5))
                    .text_color(theme.accent)
                    .cursor_pointer()
                    .child("\u{2605} Favorites \u{00d7}")
                    .on_click(cx.listener(|page, _, _, cx| {
                        page.filter.favorites = false;
                        cx.notify();
                    }))
                    .into_any_element(),
            );
        }
        if self.filter.scratch {
            chips.push(
                div()
                    .id("active-chip-scratch")
                    .flex()
                    .items_center()
                    .h(px(20.))
                    .px(px(7.))
                    .rounded(px(10.))
                    .bg(theme.selected)
                    .text_size(px(10.5))
                    .text_color(theme.text)
                    .cursor_pointer()
                    .child("Scratch \u{00d7}")
                    .on_click(cx.listener(|page, _, _, cx| {
                        page.filter.scratch = false;
                        cx.notify();
                    }))
                    .into_any_element(),
            );
        }
        let picked_tags: Vec<(TagId, SharedString, TagColor)> = {
            let library = self.library.read(cx);
            self.filter
                .tags
                .iter()
                .filter_map(|id| library.tag(*id))
                .map(|tag| (tag.id(), tag.name().as_str().to_owned().into(), tag.color()))
                .collect()
        };
        for (id, name, color) in picked_tags {
            let (fill, text) = theme.tag(color);
            chips.push(
                div()
                    .id(SharedString::from(format!("active-chip-{id}")))
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .h(px(20.))
                    .px(px(7.))
                    .rounded(px(10.))
                    .bg(fill)
                    .text_size(px(10.5))
                    .text_color(text)
                    .cursor_pointer()
                    .child(format!("#{name} \u{00d7}"))
                    .on_click(cx.listener(move |page, _, _, cx| {
                        page.filter.tags.remove(&id);
                        cx.notify();
                    }))
                    .into_any_element(),
            );
        }
        if self.filter.tags.len() >= 2 {
            let logic_label = match self.filter.tag_match {
                TagMatch::All => "AND \u{2229}",
                TagMatch::Any => "OR \u{222a}",
            };
            chips.push(
                div()
                    .id("active-chip-logic")
                    .flex()
                    .items_center()
                    .h(px(20.))
                    .px(px(7.))
                    .rounded(px(10.))
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.surface)
                    .text_size(px(10.))
                    .text_color(theme.muted)
                    .cursor_pointer()
                    .child(logic_label)
                    .on_click(cx.listener(|page, _, _, cx| {
                        page.filter.tag_match = match page.filter.tag_match {
                            TagMatch::All => TagMatch::Any,
                            TagMatch::Any => TagMatch::All,
                        };
                        cx.notify();
                    }))
                    .into_any_element(),
            );
        }
        Some(
            div()
                .id("active-filter-strip")
                .flex()
                .flex_none()
                .flex_wrap()
                .items_center()
                .gap(px(4.))
                .px(px(9.))
                .pb(px(6.))
                .children(chips)
                .into_any_element(),
        )
    }

    /// Clean dot-grid tag node map: draggable tag pill-nodes connected by live
    /// co-occurrence bezier curves, with no persistent halo boxes or halo cards.
    pub(super) fn node_map(
        &mut self,
        carried: &Carried,
        bar_width: f32,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if self.filter.trash || !self.workspace.read(cx).node_map_open() {
            return None;
        }
        let saved_positions = self.workspace.read(cx).tag_positions().clone();
        let active_saved = self.active_saved_filter(cx);
        let canvas_w = (bar_width - 18.).max(160.);

        let (nodes, edges) = {
            let library = self.library.read(cx);
            let visible_tags: Vec<(TagId, SharedString, TagColor)> = self
                .chip_tags(library, carried)
                .map(|tag| (tag.id(), tag.name().as_str().to_owned().into(), tag.color()))
                .collect();
            if visible_tags.is_empty() {
                return None;
            }
            let (matched_ids, counts) = live_tag_counts(library, &self.filter);
            let matched_set: BTreeSet<focus_model::SpaceId> = matched_ids.into_iter().collect();
            let hover_note_tags: Option<&BTreeSet<TagId>> = self
                .hover_note
                .and_then(|id| library.space(id))
                .map(Space::tags);

            let total = visible_tags.len();
            let mut nodes: Vec<NodeItem> = Vec::with_capacity(total);
            for (ix, (id, name, color)) in visible_tags.into_iter().enumerate() {
                let norm = if let Some(drag) = self.node_drag
                    && drag.tag == id
                {
                    drag.current_norm
                } else {
                    saved_positions
                        .get(&id)
                        .copied()
                        .unwrap_or_else(|| default_position(ix, total))
                };
                let count = counts.get(&id).copied().unwrap_or(0);
                let picked = self.filter.tags.contains(&id);
                let lit = hover_note_tags.is_some_and(|tags| tags.contains(&id));
                let dim = (self.filter.tag_match == TagMatch::All
                    && !self.filter.tags.is_empty()
                    && !picked
                    && count == 0)
                    || (hover_note_tags.is_some() && !lit);
                let est_width = estimate_pill_width(name.as_ref(), count);
                nodes.push(NodeItem {
                    id,
                    name,
                    color,
                    norm,
                    est_width,
                    count,
                    picked,
                    lit,
                    dim,
                });
            }

            // Compute co-occurrence edges between visible tag nodes.
            let mut edges: Vec<EdgeItem> = Vec::new();
            let hover_tag_color = self
                .hover_tag
                .and_then(|id| library.tag(id))
                .map(|tag| theme.tag_dot(tag.color()));
            for i in 0..nodes.len() {
                for j in (i + 1)..nodes.len() {
                    let ta = nodes[i].id;
                    let tb = nodes[j].id;
                    let mut total_shared = 0usize;
                    let mut matched_shared = 0usize;
                    for space in library.active() {
                        if !space.is_inbox()
                            && space.tags().contains(&ta)
                            && space.tags().contains(&tb)
                        {
                            total_shared += 1;
                            if matched_set.contains(&space.id()) {
                                matched_shared += 1;
                            }
                        }
                    }
                    if total_shared == 0 {
                        continue;
                    }
                    let both_picked = nodes[i].picked && nodes[j].picked;
                    let in_hover_note =
                        hover_note_tags.is_some_and(|t| t.contains(&ta) && t.contains(&tb));
                    let touches_hover_tag =
                        self.hover_tag.is_some_and(|ht| ht == ta || ht == tb);

                    let (color, width) = if both_picked {
                        (theme.accent.opacity(0.92), 2.3)
                    } else if in_hover_note {
                        (theme.tag_dot(nodes[i].color).opacity(0.9), 2.1)
                    } else if touches_hover_tag {
                        let c = hover_tag_color.unwrap_or(theme.accent);
                        (c.opacity(0.85), 1.9)
                    } else {
                        let op = if matched_shared > 0 { 0.44 } else { 0.12 };
                        (
                            theme.border.opacity(op),
                            (0.85 + (total_shared.min(4) as f32) * 0.45),
                        )
                    };
                    edges.push(EdgeItem {
                        a: i,
                        b: j,
                        color,
                        width,
                    });
                }
            }
            (nodes, edges)
        };

        // Paint dot-grid + curved co-occurrence bezier edges on a GPUI canvas.
        let canvas_bounds_cell = self.node_canvas_bounds.clone();
        let dot_color = if theme.dark {
            theme.text.opacity(0.085)
        } else {
            theme.text.opacity(0.095)
        };
        let node_coords: Vec<((f32, f32), f32)> =
            nodes.iter().map(|n| (n.norm, n.est_width)).collect();

        let bg_canvas = canvas(
            move |bounds, _, _| {
                canvas_bounds_cell.set(bounds);
                bounds
            },
            move |bounds: Bounds<Pixels>, _, window: &mut Window, _| {
                let ox = f32::from(bounds.origin.x);
                let oy = f32::from(bounds.origin.y);
                let bw = f32::from(bounds.size.width).max(1.);
                let bh = f32::from(bounds.size.height).max(1.);

                // 1. Subtle 14px dot-grid matching Focus's dot-grid canvas.
                let mut y = 8.;
                while y < bh - 4. {
                    let mut x = 8.;
                    while x < bw - 4. {
                        let rect = Bounds::new(
                            point(px(ox + x - 1.), px(oy + y - 1.)),
                            size(px(2.), px(2.)),
                        );
                        window.paint_quad(fill(rect, dot_color).corner_radii(px(1.)));
                        x += GRID_STEP;
                    }
                    y += GRID_STEP;
                }

                // 2. Smooth quadratic bezier co-occurrence edges.
                let centers: Vec<(f32, f32)> = node_coords
                    .iter()
                    .map(|&(norm, est_w)| node_center(norm, est_w, bw, bh))
                    .collect();
                for edge in &edges {
                    let a = centers[edge.a];
                    let b = centers[edge.b];
                    let ctrl = ((a.0 + b.0) * 0.5, (a.1 + b.1) * 0.5 - 11.);
                    let mut path = PathBuilder::stroke(px(edge.width));
                    path.move_to(point(px(ox + a.0), px(oy + a.1)));
                    for step in 1..=CURVE_STEPS {
                        let t = step as f32 / CURVE_STEPS as f32;
                        let (qx, qy) = quad_point(a, ctrl, b, t);
                        path.line_to(point(px(ox + qx), px(oy + qy)));
                    }
                    if let Ok(built) = path.build() {
                        window.paint_path(built, edge.color);
                    }
                }
            },
        )
        .absolute()
        .inset_0();

        // Interactive draggable pill-nodes positioned cleanly over the canvas.
        let pills: Vec<AnyElement> = nodes
            .iter()
            .enumerate()
            .map(|(ix, node)| {
                let id = node.id;
                let (cx_px, cy_px) = node_center(node.norm, node.est_width, canvas_w, MAP_HEIGHT);
                let left = (cx_px - node.est_width * 0.5).max(4.);
                let top = (cy_px - 12.).max(4.);
                let (fill_bg, fg) = theme.tag(node.color);
                let dot = theme.tag_dot(node.color);
                let norm = node.norm;
                let dragging = self.node_drag.is_some_and(|d| d.tag == id);
                let border_color = if node.picked || node.lit || dragging {
                    dot
                } else {
                    fill_bg
                };

                div()
                    .id(SharedString::from(format!("node-pill-{id}")))
                    .role(Role::CheckBox)
                    .aria_label(SharedString::from(format!(
                        "#{} ({})",
                        node.name, node.count
                    )))
                    .absolute()
                    .left(px(left))
                    .top(px(top))
                    .h(px(24.))
                    .px(px(8.))
                    .rounded(px(12.))
                    .flex()
                    .items_center()
                    .gap(px(4.5))
                    .bg(fill_bg)
                    .border(px(if node.picked || node.lit { 2. } else { 1.5 }))
                    .border_color(border_color)
                    .text_size(px(11.))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(fg)
                    .shadow_sm()
                    .when(node.dim, |el| el.opacity(0.28))
                    .cursor_pointer()
                    .child(div().flex_none().size(px(6.5)).rounded(px(4.)).bg(dot))
                    .child(
                        div()
                            .max_w(px(96.))
                            .truncate()
                            .child(format!("#{}", node.name)),
                    )
                    .child(
                        div()
                            .flex_none()
                            .px(px(4.))
                            .rounded(px(6.))
                            .bg(gpui::black().opacity(if theme.dark { 0.22 } else { 0.08 }))
                            .text_size(px(9.5))
                            .child(node.count.to_string()),
                    )
                    .child(probe("node-pill", ix))
                    .on_hover(cx.listener(move |page, hovered: &bool, _, cx| {
                        let next = hovered.then_some(id);
                        if page.hover_tag != next && (*hovered || page.hover_tag == Some(id)) {
                            page.hover_tag = next;
                            cx.notify();
                        }
                    }))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |page, event: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            page.node_drag = Some(NodeDrag {
                                tag: id,
                                start_pos: event.position,
                                start_norm: norm,
                                current_norm: norm,
                                moved: false,
                            });
                            cx.notify();
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |page, _, window, cx| {
                            cx.stop_propagation();
                            window.prevent_default();
                            page.filter_open = true;
                            page.open_menu(id, window, cx);
                        }),
                    )
                    .into_any_element()
            })
            .collect();

        // Bottom HUD controls: AND ∩ / OR ∪ toggle, active saved filter badge, + Save filter, Clear.
        let picked_any = !self.filter.tags.is_empty();
        let can_save = picked_any
            && active_saved.is_none()
            && !self.filter.favorites
            && !self.filter.scratch
            && !self.filter.trash;
        let logic_label = match self.filter.tag_match {
            TagMatch::All => "AND \u{2229}",
            TagMatch::Any => "OR \u{222a}",
        };
        let accent = theme.accent;
        let hud = div()
            .absolute()
            .bottom(px(7.))
            .left(px(7.))
            .right(px(7.))
            .flex()
            .items_center()
            .gap(px(5.))
            .child(
                div()
                    .id("map-logic-toggle")
                    .role(Role::Button)
                    .aria_label("Toggle AND or OR tag matching")
                    .px(px(8.))
                    .py(px(2.5))
                    .rounded(px(7.))
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.surface)
                    .text_size(px(10.))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(theme.text)
                    .cursor_pointer()
                    .hover(move |s| s.border_color(accent).text_color(accent))
                    .child(logic_label)
                    .child(probe("map-logic-toggle", 0))
                    .on_click(cx.listener(|page, _, _, cx| {
                        page.filter.tag_match = match page.filter.tag_match {
                            TagMatch::All => TagMatch::Any,
                            TagMatch::Any => TagMatch::All,
                        };
                        cx.notify();
                    })),
            )
            .children(active_saved.map(|sv| {
                div()
                    .px(px(7.))
                    .py(px(2.))
                    .rounded(px(7.))
                    .border_1()
                    .border_color(theme.edge)
                    .bg(theme.background)
                    .text_size(px(10.))
                    .text_color(theme.text)
                    .max_w(px(120.))
                    .truncate()
                    .child(format!("\u{2605} {}", sv.name))
            }))
            .when(can_save, |hud| {
                hud.child(
                    div()
                        .id("map-save-filter")
                        .role(Role::Button)
                        .aria_label("Save current tag filter")
                        .px(px(8.))
                        .py(px(2.5))
                        .rounded(px(7.))
                        .border_1()
                        .border_color(accent)
                        .bg(theme.surface)
                        .text_size(px(10.))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(accent)
                        .cursor_pointer()
                        .hover(move |s| s.bg(theme.accent_soft))
                        .child("+ Save filter")
                        .child(probe("map-save-filter", 0))
                        .on_click(cx.listener(|page, _, window, cx| {
                            page.filter_open = true;
                            page.start_saved_name(None, window, cx);
                        })),
                )
            })
            .when(picked_any, |hud| {
                hud.child(
                    div()
                        .id("map-clear-tags")
                        .ml_auto()
                        .role(Role::Button)
                        .aria_label("Clear tag filter")
                        .px(px(8.))
                        .py(px(2.5))
                        .rounded(px(7.))
                        .border_1()
                        .border_color(theme.border)
                        .bg(theme.surface)
                        .text_size(px(10.))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(theme.text)
                        .cursor_pointer()
                        .hover(move |s| s.border_color(accent).text_color(accent))
                        .child("Clear")
                        .child(probe("map-clear-tags", 0))
                        .on_click(cx.listener(|page, _, _, cx| {
                            page.filter.tags.clear();
                            page.notice = None;
                            cx.notify();
                        })),
                )
            });

        Some(
            div()
                .id("notes-node-map")
                .relative()
                .flex_none()
                .mx(px(8.))
                .mb(px(6.))
                .h(px(MAP_HEIGHT))
                .rounded(px(10.))
                .bg(theme.desk)
                .border_1()
                .border_color(theme.edge)
                .overflow_hidden()
                .child(bg_canvas)
                .children(pills)
                .child(hud)
                .child(probe("notes-node-map", nodes.len()))
                .on_mouse_move(cx.listener(|page, event: &MouseMoveEvent, _, cx| {
                    let Some(mut drag) = page.node_drag else {
                        return;
                    };
                    if event.pressed_button != Some(MouseButton::Left) {
                        page.finish_node_drag(cx);
                        return;
                    }
                    let bounds = page.node_canvas_bounds.get();
                    let bw = f32::from(bounds.size.width).max(1.);
                    let bh = f32::from(bounds.size.height).max(1.);
                    let dx = f32::from(event.position.x - drag.start_pos.x);
                    let dy = f32::from(event.position.y - drag.start_pos.y);
                    if dx.hypot(dy) > 4. {
                        drag.moved = true;
                    }
                    let nx = (drag.start_norm.0 + dx / bw).clamp(0.10, 0.90);
                    let ny = (drag.start_norm.1 + dy / bh).clamp(0.10, 0.78);
                    drag.current_norm = (nx, ny);
                    page.node_drag = Some(drag);
                    cx.notify();
                }))
                .on_mouse_up(
                    MouseButton::Left,
                    cx.listener(|page, _: &MouseUpEvent, _, cx| {
                        page.finish_node_drag(cx);
                    }),
                )
                .on_mouse_up_out(
                    MouseButton::Left,
                    cx.listener(|page, _: &MouseUpEvent, _, cx| {
                        page.finish_node_drag(cx);
                    }),
                )
                .into_any_element(),
        )
    }

    /// Commits a node drag (saving the dragged coordinates) or toggles the
    /// clicked tag if the pointer barely moved.
    fn finish_node_drag(&mut self, cx: &mut Context<Self>) {
        let Some(drag) = self.node_drag.take() else {
            return;
        };
        if drag.moved {
            self.workspace.update(cx, |workspace, cx| {
                workspace.set_tag_position(drag.tag, drag.current_norm, cx);
            });
        } else {
            if !self.filter.tags.remove(&drag.tag) {
                self.filter.tags.insert(drag.tag);
            }
            self.notice = None;
        }
        cx.notify();
    }
}
