//! The keys every window shares: `Tab` and `Shift+Tab` walk the tab
//! stops in the order they paint, and `tab_stop` makes a control one of
//! them, with the focus ring and the role and name a screen reader
//! announces. GPUI clicks a focused control when `Enter` or `Space` comes
//! up, so a tab stop's `on_click` is its keyboard way too.

use std::collections::HashMap;

use gpui::{
    App, ElementId, FocusHandle, Global, InteractiveElement, KeyDownEvent, MouseButton,
    ParentElement, Role, SharedString, Stateful, StatefulInteractiveElement, Styled, Window,
    actions, canvas,
};

use crate::platform::KeyBinding;
use crate::theme::Theme;

actions!(keys, [FocusNext, FocusPrev]);

/// Around a popup menu or a list, where `Up` and `Down` walk its items as
/// `Tab` and `Shift+Tab` do, except in a text field or a number box,
/// which keep them.
pub const ITEMS: &str = "Items";

/// Around a number box, whose `Up` and `Down` step its value.
pub const SPIN: &str = "Spin";

/// Where key bindings go: the app's keymap, or a keymap of their own for a
/// test that reads what the keys sheet and the tooltips would show.
pub trait Bind {
    fn bind_keys(&mut self, bindings: impl IntoIterator<Item = KeyBinding>);
}

impl Bind for App {
    fn bind_keys(&mut self, bindings: impl IntoIterator<Item = KeyBinding>) {
        App::bind_keys(
            self,
            bindings.into_iter().flat_map(crate::platform::bindings),
        )
    }
}

impl Bind for gpui::Keymap {
    fn bind_keys(&mut self, bindings: impl IntoIterator<Item = KeyBinding>) {
        self.add_bindings(bindings.into_iter().flat_map(crate::platform::bindings))
    }
}

/// Every key binding the app has, in the order they bind, which is the
/// order a later binding wins in.
pub fn bind_all(cx: &mut impl Bind) {
    bind_keys(cx);
    crate::text_field::bind_keys(cx);
    crate::tasks::bind_keys(cx);
    crate::picker::bind_keys(cx);
    crate::search::bind_keys(cx);
    crate::palette::bind_keys(cx);
    crate::key_sheet::bind_keys(cx);
    crate::spaces::bind_keys(cx);
    crate::focus_page::bind_keys(cx);
    crate::editor::bind_keys(cx);
    crate::tabs::bind_keys(cx);
    crate::pdf::bind_keys(cx);
    crate::shell::bind_navigation_keys(cx);
    crate::platform::bind_own_keys(cx);
}

pub fn bind_keys(cx: &mut impl crate::keys::Bind) {
    cx.bind_keys([
        // The editor keeps `Tab` for the text, and `Shift+Tab` leaves it. Bound
        // at the window's root, so a page's own `Tab`, such as the search's,
        // wins.
        KeyBinding::new("tab", FocusNext, Some("Window && !Editor")),
        KeyBinding::new("shift-tab", FocusPrev, Some(WINDOW)),
        KeyBinding::new("down", FocusNext, Some("Items && !TextField && !Spin")),
        KeyBinding::new("up", FocusPrev, Some("Items && !TextField && !Spin")),
    ]);
}

/// The key context of each window's root.
const WINDOW: &str = "Window";

/// For the root of each window, so the walk works wherever the keys are.
pub fn walk<E: InteractiveElement>(element: E) -> E {
    element
        .key_context(WINDOW)
        .on_action(|_: &FocusNext, window: &mut Window, cx: &mut App| window.focus_next(cx))
        .on_action(|_: &FocusPrev, window: &mut Window, cx: &mut App| window.focus_prev(cx))
}

/// The menus, popovers and dialogs that hold the keys, by their ids.
#[derive(Default)]
struct Held(HashMap<ElementId, Area>);

impl Global for Held {}

struct Area {
    keys: FocusHandle,
    /// What had the keys when it opened, if it took them.
    from: Option<FocusHandle>,
    /// What had the keys inside it when it last painted.
    last: Option<FocusHandle>,
}

/// Holds the keys inside `frame`, a menu, a popover or a dialog, while they
/// are in it: `Tab` past its last control goes on from its first, and
/// `Shift+Tab` the other way, so the page behind takes none of them. When
/// it goes while it has the keys, they go back to what had them.
///
/// With `take` it takes the keys as it opens, unless something in it has
/// them, so one the mouse opened answers `Tab`, the arrows and `Escape`
/// too.
pub fn hold<E>(frame: E, id: impl Into<ElementId>, take: bool, cx: &mut App) -> E
where
    E: InteractiveElement + ParentElement,
{
    let id = id.into();
    let fresh = cx.focus_handle().tab_index(0).tab_stop(false);
    let keys = cx
        .default_global::<Held>()
        .0
        .entry(id.clone())
        .or_insert(Area {
            keys: fresh,
            from: None,
            last: None,
        })
        .keys
        .clone();
    let (next, prev, seen) = (keys.clone(), keys.clone(), keys.clone());
    let (pressed, area) = (keys.clone(), id.clone());
    // A press on its bare parts leaves the keys where they are.
    keep_keys_on_click(frame)
        .track_focus(&keys)
        // A press can close the area before it paints again, as a step of the
        // Zoom dialog does, so what the press gave the keys is noted at once.
        .capture_any_mouse_down(move |_, window, cx| {
            let (pressed, area) = (pressed.clone(), area.clone());
            window.defer(cx, move |window, cx| note_last(&area, &pressed, window, cx));
        })
        .on_action(move |_: &FocusNext, window: &mut Window, cx: &mut App| {
            walk_inside(&next, true, window, cx)
        })
        .on_action(move |_: &FocusPrev, window: &mut Window, cx: &mut App| {
            walk_inside(&prev, false, window, cx)
        })
        .child(
            canvas(
                move |_, window, cx| watch(id, &seen, take, window, cx),
                |_, _, _, _| {},
            )
            .absolute()
            .size_0(),
        )
}

/// Marks the area on screen: the first time it notes what has the keys and
/// takes them, and once it no longer paints it gives them back.
fn watch(id: ElementId, keys: &FocusHandle, take: bool, window: &mut Window, cx: &mut App) {
    let mut opened = false;
    let shown = window.use_keyed_state(id.clone(), cx, |_, _| {
        opened = true;
    });
    if opened {
        let (gone, keys) = (id.clone(), keys.clone());
        window
            .observe_release(&shown, cx, move |_, window, cx| {
                give_back(&gone, window, cx);
            })
            .detach();
        window.defer(cx, move |window, cx| {
            let inside = keys.contains_focused(window, cx);
            let from = window.focused(cx).filter(|_| !inside);
            if take && !inside {
                window.focus(&keys, cx);
            }
            if let Some(area) = cx.default_global::<Held>().0.get_mut(&id) {
                area.from = from;
                area.last = None;
            }
        });
        return;
    }
    note_last(&id, keys, window, cx);
}

/// Notes what has the keys inside the area, if something does.
fn note_last(id: &ElementId, keys: &FocusHandle, window: &Window, cx: &mut App) {
    if keys.contains_focused(window, cx) {
        let last = window.focused(cx);
        if let Some(area) = cx.default_global::<Held>().0.get_mut(id) {
            area.last = last;
        }
    }
}

/// Gives the keys back to what had them before the area `id` opened, if
/// the area has them now. Whether it did.
pub fn give_back(id: &ElementId, window: &mut Window, cx: &mut App) -> bool {
    let now = window.focused(cx);
    let Some(area) = cx.default_global::<Held>().0.get_mut(id) else {
        return false;
    };
    let (keys, last) = (area.keys.clone(), area.last.take());
    let held = now.is_some_and(|now| now == keys || Some(now) == last)
        || keys.contains_focused(window, cx);
    if !held {
        return false;
    }
    let from = cx
        .default_global::<Held>()
        .0
        .get_mut(id)
        .and_then(|area| area.from.take());
    match from {
        Some(from) => {
            window.focus(&from, cx);
            true
        }
        None => false,
    }
}

/// For when what had the keys is gone from the window. If it went with the
/// menu, popover or dialog around it, as a step of the Zoom dialog does when
/// it is pressed, the keys go back to what had them before that opened.
/// Whether they did.
pub fn give_back_lost(window: &mut Window, cx: &mut App) -> bool {
    let Some(lost) = window.focused(cx) else {
        return false;
    };
    let kept = window.focus_lost_restore_target(cx);
    let areas = &cx.default_global::<Held>().0;
    let closed = areas.iter().find(|(_, area)| {
        (area.keys == lost || area.last.as_ref() == Some(&lost))
            && !(kept.as_ref()).is_some_and(|kept| area.keys.contains(kept, window))
    });
    let Some(id) = closed.map(|(id, _)| id.clone()) else {
        return false;
    };
    give_back(&id, window, cx)
}

/// Gives the keys back as the menu or popover that has them closes, for a
/// page that closes it on `Escape` itself. Whether one had them.
pub fn give_back_open(window: &mut Window, cx: &mut App) -> bool {
    let open: Vec<ElementId> = cx.default_global::<Held>().0.keys().cloned().collect();
    open.iter().any(|id| give_back(id, window, cx))
}

/// Whether an open menu, popover or dialog has the keys, so `Escape` is
/// its own and closes nothing under it.
pub fn held(window: &Window, cx: &App) -> bool {
    cx.try_global::<Held>().is_some_and(|held| {
        let mut areas = held.0.values();
        areas.any(|area| area.keys.contains_focused(window, cx))
    })
}

/// `Escape` pressed alone.
pub fn is_escape(event: &KeyDownEvent) -> bool {
    event.keystroke.key == "escape" && !event.keystroke.modifiers.modified()
}

/// Moves the keys to the next stop inside `area`, round its end.
pub fn walk_inside(area: &FocusHandle, forward: bool, window: &mut Window, cx: &mut App) {
    let inside =
        |window: &Window, cx: &App| area.contains_focused(window, cx) && !area.is_focused(window);
    let was = window.focused(cx);
    match forward {
        true => window.focus_next(cx),
        false => window.focus_prev(cx),
    }
    if inside(window, cx) {
        return;
    }
    // The area itself comes just before its first stop.
    window.focus(area, cx);
    window.focus_next(cx);
    if !inside(window, cx) {
        if let Some(was) = was {
            window.focus(&was, cx);
        }
        return;
    }
    if forward {
        return;
    }
    let first = window.focused(cx);
    let mut end = first.clone();
    loop {
        window.focus_next(cx);
        if !inside(window, cx) || window.focused(cx) == first {
            break;
        }
        end = window.focused(cx);
    }
    if let Some(end) = end {
        window.focus(&end, cx);
    }
}

/// Puts a control `tab_stop` made before the window's other stops. For one
/// in the title bar, which is drawn between a note's tools and its text:
/// there, `Shift+Tab` from the text would meet it before the tools.
pub fn first_stop<E: InteractiveElement>(control: E) -> E {
    control.tab_index(-1)
}

/// The keys of such a control, for one the app gives the focus itself.
pub fn first_keys(cx: &App) -> FocusHandle {
    cx.focus_handle().tab_index(-1).tab_stop(true)
}

/// Makes a clickable control a tab stop that shows the focus ring while
/// the keys reach it, and that a screen reader announces as `name`, a
/// `role`. The ring is a shadow, so it moves nothing.
pub fn tab_stop<E>(
    control: Stateful<E>,
    role: Role,
    name: impl Into<SharedString>,
    theme: &Theme,
) -> Stateful<E>
where
    Stateful<E>: StatefulInteractiveElement + Styled,
    E: InteractiveElement,
{
    let ring = theme.focus_ring();
    // Anything pressed shows the hand, as a link does.
    let pressed = matches!(
        role,
        Role::Button
            | Role::Tab
            | Role::MenuItem
            | Role::MenuItemRadio
            | Role::MenuItemCheckBox
            | Role::RadioButton
            | Role::Switch
            | Role::CheckBox
            | Role::Link
            | Role::ListBoxOption
    );
    // Callers may hand the English of a const table: a screen reader says
    // it in the language in use.
    let control = control
        .role(role)
        .aria_label(crate::i18n::tr_shared(name.into()));
    let control = if pressed {
        control.cursor_pointer()
    } else {
        control
    };
    // The ring is drawn inside the control's edge: a shadow outside it is
    // painted under the whole control, which shows as a filled block on a
    // control with no background of its own.
    control
        .tab_index(0)
        .focus_visible(move |s| s.shadow(ring.clone()))
}

/// Tells a screen reader `control` can't be used now. GPUI has no setter
/// for this state, so it goes on the node GPUI built for `control`, which
/// needs an id and a role.
pub fn disabled<E: StatefulInteractiveElement>(control: E, disabled: bool) -> E {
    match disabled {
        true => control.a11y_synthetic_children(|tree| tree.parent_node().set_disabled()),
        false => control,
    }
}

/// Stops GPUI from giving a focusable element the keys when it is pressed,
/// for a control whose press must leave them with an editor.
pub fn keep_keys_on_click<E: InteractiveElement>(element: E) -> E {
    element.on_mouse_down(MouseButton::Left, |_, window: &mut Window, _| {
        window.prevent_default()
    })
}
