//! Tab and Shift-Tab move the focus in every window (parity issue #2649; in
//! Electron Tab works everywhere).
//!
//! GPUI moves focus along tab stops (`Window::focus_next` / `focus_prev`) but
//! binds no key to them. gpui-base ships the binding in its `Root` view, which
//! this app does not use: its windows' root views are typed (`WindowHandle`
//! of `Shell`, `Notes`, …), so each root view carries the same two actions
//! instead:
//!
//! - [`TabRoot::tab_root`] on the root element: the `TabRoot` key context and
//!   the two actions, so a Tab from any focused control reaches them;
//! - [`install`] in the root view's constructor: Tab while *nothing* has focus
//!   (GPUI dispatches such a key from above every key context, so the
//!   bindings above match nothing there), as gpui-base's `Root` does.
//!
//! A modal (a Dialog's focus trap) keeps the focus inside, by the same walk
//! gpui-base's `Root` makes: advance until the focus is inside the trap.
//! Text fields and the strips' own arrow keys are untouched: a key a focused
//! control binds is taken by it before it bubbles here.

use gpui::{Action, App, Context, InteractiveElement, KeyBinding, Subscription, Window, actions};

actions!(videorc_tab_focus, [FocusNextControl, FocusPrevControl]);

const CONTEXT: &str = "TabRoot";
/// gpui-base's key context for its text inputs.
const INPUT_CONTEXT: &str = "Input";

/// The keys, in the order they are bound.
pub(crate) fn bindings() -> Vec<KeyBinding> {
    vec![
        KeyBinding::new("tab", FocusNextControl, Some(CONTEXT)),
        KeyBinding::new("shift-tab", FocusPrevControl, Some(CONTEXT)),
        // A text field is a Tab stop, not a trap (WCAG 2.1.2): gpui-base binds
        // Tab to indent inside a multiline input, which would keep the focus
        // (and insert a tab) where Electron's textarea lets it leave. Bound
        // after the kit's own keys, so this one wins in the same context.
        KeyBinding::new("tab", FocusNextControl, Some(INPUT_CONTEXT)),
        KeyBinding::new("shift-tab", FocusPrevControl, Some(INPUT_CONTEXT)),
    ]
}

/// Binds the keys; once, before a window opens, after the kit's `init`.
pub fn init(cx: &mut App) {
    cx.bind_keys(bindings());
}

/// Moves the focus one tab stop, keeping it inside an open focus trap.
fn advance(window: &mut Window, cx: &mut App, forward: bool) {
    let step: fn(&mut Window, &mut App) = if forward {
        Window::focus_next
    } else {
        Window::focus_prev
    };
    let Some(trap) = gpui_base::active_focus_trap(window, cx) else {
        step(window, cx);
        return;
    };
    step(window, cx);
    // GPUI's tab order can cycle short of the whole window, so the walk ends
    // at the first repeated stop, not only on a return to where it began.
    let mut seen = Vec::new();
    while !trap.contains_focused(window, cx) {
        let focused = window.focused(cx);
        if seen.contains(&focused) {
            trap.focus(window, cx);
            break;
        }
        seen.push(focused);
        step(window, cx);
    }
}

/// Tab and Shift-Tab with nothing focused. Keep the subscription for the
/// life of the root view.
pub fn install<V: 'static>(window: &Window, cx: &mut Context<V>) -> Subscription {
    let handle = window.window_handle();
    cx.observe_keystrokes(move |_, event, window, cx| {
        // Only a key no binding took, in this window, with nothing focused.
        if event.action.is_some()
            || window.window_handle() != handle
            || window.focused(cx).is_some()
        {
            return;
        }
        let bound_to = |action: &dyn Action, cx: &App| {
            cx.key_bindings()
                .borrow()
                .bindings_for_action(action)
                .any(|binding| {
                    binding.match_keystrokes(std::slice::from_ref(&event.keystroke)) == Some(false)
                })
        };
        if bound_to(&FocusNextControl, cx) {
            advance(window, cx, true);
        } else if bound_to(&FocusPrevControl, cx) {
            advance(window, cx, false);
        }
    })
}

/// A window's root element takes Tab and Shift-Tab.
pub trait TabRoot: InteractiveElement + Sized {
    fn tab_root<V: 'static>(self, cx: &mut Context<V>) -> Self {
        self.key_context(CONTEXT)
            .on_action(cx.listener(|_, _: &FocusNextControl, window, cx| {
                advance(window, cx, true);
            }))
            .on_action(cx.listener(|_, _: &FocusPrevControl, window, cx| {
                advance(window, cx, false);
            }))
    }
}

impl<E: InteractiveElement + Sized> TabRoot for E {}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{KeyContext, Keymap, Keystroke};

    // Stand-in for gpui-base's Tab and Shift-Tab in a text input (indent).
    actions!(tab_focus_test, [Indent, Outdent]);

    fn first_action(keymap: &Keymap, key: &'static str, contexts: &str) -> String {
        let (found, _) = keymap.bindings_for_input(
            &[Keystroke::parse(key).unwrap()],
            &[KeyContext::parse(contexts).unwrap()],
        );
        found
            .first()
            .expect("a binding")
            .action()
            .name()
            .to_string()
    }

    fn keymap_with_input_indent() -> Keymap {
        let mut keymap = Keymap::default();
        keymap.add_bindings([
            KeyBinding::new("tab", Indent, Some(INPUT_CONTEXT)),
            KeyBinding::new("shift-tab", Outdent, Some(INPUT_CONTEXT)),
        ]);
        keymap.add_bindings(bindings());
        keymap
    }

    #[test]
    fn tab_leaves_a_multiline_input_and_shift_tab_goes_back() {
        let keymap = keymap_with_input_indent();
        // A focused text input under the window's root.
        assert_eq!(
            first_action(&keymap, "tab", "TabRoot Input"),
            FocusNextControl.name()
        );
        assert_eq!(
            first_action(&keymap, "shift-tab", "TabRoot Input"),
            FocusPrevControl.name()
        );
    }

    #[test]
    fn tab_still_moves_the_focus_outside_a_text_input() {
        let keymap = keymap_with_input_indent();
        assert_eq!(
            first_action(&keymap, "tab", "TabRoot"),
            FocusNextControl.name()
        );
        assert_eq!(
            first_action(&keymap, "shift-tab", "TabRoot"),
            FocusPrevControl.name()
        );
    }
}
