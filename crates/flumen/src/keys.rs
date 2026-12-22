//! The keys every window shares: `Tab` and `Shift+Tab` walk the tab
//! stops in the order they paint, and `tab_stop` makes a control one of
//! them, with the focus ring and the role and name a screen reader
//! announces. GPUI clicks a focused control when `Enter` or `Space` comes
//! up, so a tab stop's `on_click` is its keyboard way too.

use gpui::{
    App, InteractiveElement, KeyBinding, MouseButton, Role, SharedString, Stateful,
    StatefulInteractiveElement, Styled, Window, actions,
};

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
        App::bind_keys(self, bindings)
    }
}

impl Bind for gpui::Keymap {
    fn bind_keys(&mut self, bindings: impl IntoIterator<Item = KeyBinding>) {
        self.add_bindings(bindings)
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

/// Puts a control `tab_stop` made before the window's other stops. For one
/// in the title bar, which is drawn between a note's tools and its text:
/// there, `Shift+Tab` from the text would meet it before the tools.
pub fn first_stop<E: InteractiveElement>(control: E) -> E {
    control.tab_index(-1)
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
