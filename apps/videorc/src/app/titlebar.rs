//! Titlebar / navbar double-click zoom behavior across GPUI windows.
//!
//! GPUI's `NSView` intercepts `mouseDown:` directly, so AppKit does not run
//! the native titlebar double-click action on custom transparent-titlebar
//! headers unless GPUI calls `Window::titlebar_double_click()`. On macOS that
//! honors `AppleActionOnDoubleClick` (Fill / Maximize / Minimize / None,
//! defaulting to zoom); on Windows and Linux it falls back to
//! `Window::zoom_window()`.

use gpui::{Div, IntoElement, MouseButton, MouseDownEvent, Window, div, prelude::*};

/// Platform action to invoke when a titlebar drag region is double-clicked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TitlebarDoubleClickAction {
    /// macOS: honor `NSGlobalDomain AppleActionOnDoubleClick` (Fill / Zoom /
    /// Minimize / None).
    NativeTitlebarAction,
    /// Windows / Linux: toggle window zoom/maximize.
    Zoom,
}

/// True when `event` is an unmodified primary-button double-click.
pub fn should_zoom_on_mouse_down(event: &MouseDownEvent) -> bool {
    event.button == MouseButton::Left && event.click_count == 2 && !event.modifiers.modified()
}

/// Chooses the platform window action for a titlebar double-click.
pub fn double_click_action(is_macos: bool) -> TitlebarDoubleClickAction {
    if is_macos {
        TitlebarDoubleClickAction::NativeTitlebarAction
    } else {
        TitlebarDoubleClickAction::Zoom
    }
}

/// Invokes the platform titlebar double-click action when `event` is an
/// unmodified left double-click.
pub fn handle_double_click(event: &MouseDownEvent, window: &mut Window) {
    if !should_zoom_on_mouse_down(event) {
        return;
    }
    match double_click_action(cfg!(target_os = "macos")) {
        TitlebarDoubleClickAction::NativeTitlebarAction => window.titlebar_double_click(),
        TitlebarDoubleClickAction::Zoom => window.zoom_window(),
    }
}

/// Wraps a window header (such as `videorc_kit::window_frame::WindowHeader`)
/// so double-clicking its drag surface expands/zooms the window without
/// mutating `videorc-kit`.
pub fn wrap_header(header: impl IntoElement) -> Div {
    div()
        .flex_none()
        .w_full()
        .on_mouse_down(MouseButton::Left, |event, window, _| {
            handle_double_click(event, window);
        })
        .child(header)
}

/// Wraps an interactive control placed inside a double-click-zoomable header
/// so rapid clicks on the control never bubble up and zoom the window.
pub fn stop_double_click(control: impl IntoElement) -> Div {
    div()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(control)
}

#[cfg(test)]
mod tests {
    use gpui::{Modifiers, MouseButton, MouseDownEvent, point, px};

    use super::{TitlebarDoubleClickAction, double_click_action, should_zoom_on_mouse_down};

    fn mouse_down(button: MouseButton, click_count: usize, modifiers: Modifiers) -> MouseDownEvent {
        MouseDownEvent {
            button,
            position: point(px(120.), px(20.)),
            modifiers,
            click_count,
            first_mouse: false,
        }
    }

    #[test]
    fn only_unmodified_left_double_click_triggers_zoom() {
        assert!(should_zoom_on_mouse_down(&mouse_down(
            MouseButton::Left,
            2,
            Modifiers::none()
        )));
        assert!(!should_zoom_on_mouse_down(&mouse_down(
            MouseButton::Left,
            1,
            Modifiers::none()
        )));
        assert!(!should_zoom_on_mouse_down(&mouse_down(
            MouseButton::Left,
            3,
            Modifiers::none()
        )));
        assert!(!should_zoom_on_mouse_down(&mouse_down(
            MouseButton::Right,
            2,
            Modifiers::none()
        )));
        assert!(!should_zoom_on_mouse_down(&mouse_down(
            MouseButton::Middle,
            2,
            Modifiers::none()
        )));
        for modifiers in [
            Modifiers::control(),
            Modifiers::alt(),
            Modifiers::shift(),
            Modifiers::command(),
            Modifiers::function(),
        ] {
            assert!(!should_zoom_on_mouse_down(&mouse_down(
                MouseButton::Left,
                2,
                modifiers
            )));
        }
    }

    #[test]
    fn macos_uses_native_titlebar_double_click_and_other_platforms_zoom() {
        assert_eq!(
            double_click_action(true),
            TitlebarDoubleClickAction::NativeTitlebarAction
        );
        assert_eq!(double_click_action(false), TitlebarDoubleClickAction::Zoom);
    }
}
