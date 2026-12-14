//! Tooltip (`components/ui/tooltip.tsx`): the tooltip tier of the float
//! glass, 12 px words, an optional key chip. It rides GPUI's own tooltip
//! (hover delay, placement): `.tooltip(tooltip("Record"))` on any stateful
//! element, or `Button::tooltip`.

use gpui::{
    Action, AnyView, App, Context, Entity, IntoElement, Render, Role, SharedString, Window, div,
    prelude::*, px,
};

use crate::{
    motion::{Glass, floating, presence},
    shortcut_keys::ShortcutKeys,
    theme::{FONT, current, hsla},
    tokens::radius,
};

enum ShortcutSource {
    /// Binding looked up from the live keymap for this action.
    Action(Box<dyn Action>),
    /// GPUI keystroke syntax (`cmd-shift-j`).
    Keystrokes(SharedString),
    /// Electron accelerator (`CmdOrCtrl+Shift+J`).
    Accelerator(SharedString),
}

/// What a tooltip says: words fixed when it was built, or its owner's
/// current words. GPUI keeps a shown tooltip's view until the pointer
/// leaves, so fixed words go stale when a press changes them under the
/// pointer (the theme button's "Switch to light theme").
enum Words {
    Fixed(SharedString),
    Live(Entity<SharedString>),
}

pub struct Tooltip {
    text: Words,
    shortcut: Option<ShortcutSource>,
}

// Tooltip views alive on this thread (GPUI's), in a debug build: GPUI drops
// each one when it hides, and a test holds that across shows.
#[cfg(debug_assertions)]
thread_local! {
    static LIVE_VIEWS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// How many tooltip views are alive on this thread (debug builds; tests).
#[cfg(debug_assertions)]
pub fn live_views() -> usize {
    LIVE_VIEWS.with(std::cell::Cell::get)
}

impl Tooltip {
    fn new(text: Words, shortcut: Option<ShortcutSource>) -> Self {
        #[cfg(debug_assertions)]
        LIVE_VIEWS.with(|live| live.set(live.get() + 1));
        Self { text, shortcut }
    }
}

#[cfg(debug_assertions)]
impl Drop for Tooltip {
    fn drop(&mut self) {
        LIVE_VIEWS.with(|live| live.set(live.get().saturating_sub(1)));
    }
}

impl Render for Tooltip {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = current(window, cx).theme();
        let text = match &self.text {
            Words::Fixed(text) => text.clone(),
            Words::Live(words) => words.read(cx).clone(),
        };
        // Each tooltip is a new view, so it fades and grows in from the
        // start. GPUI drops a tooltip the moment the pointer leaves, so it
        // has no fade out.
        let progress = presence("kit-tooltip", true, window, cx).progress;
        let glass = Glass {
            fill: t.glass_float_tooltip,
            rim: t.glass_float_rim,
            drop: t.glass_float_drop,
            radius: radius::ROW,
        };
        let chip = self.shortcut.as_ref().map(|source| match source {
            ShortcutSource::Action(action) => ShortcutKeys::for_action(action.as_ref()),
            ShortcutSource::Keystrokes(keys) => ShortcutKeys::keystrokes_owned(keys.clone()),
            ShortcutSource::Accelerator(accel) => ShortcutKeys::accelerator(accel.clone()),
        });
        div()
            .id("tooltip")
            .role(Role::Tooltip)
            .aria_label(text.clone())
            .child(
                floating(
                    glass,
                    progress,
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        // The words take what the chip leaves and may shrink
                        // below their one-line width, so a long tooltip wraps
                        // inside the 320 px box (`max-w-xs`) instead of
                        // running past it.
                        .child(div().flex_1().min_w(px(0.0)).child(text))
                        .children(chip),
                )
                .max_w(px(320.0))
                .px(px(8.0))
                .py(px(4.0))
                .when(self.shortcut.is_some(), |tip| tip.pr(px(4.0)))
                .font_family(FONT)
                .text_size(px(12.0))
                .line_height(px(16.0))
                .text_color(hsla(t.popover_foreground)),
            )
    }
}

/// A tooltip builder for GPUI's `.tooltip(...)`.
pub fn tooltip(
    text: impl Into<SharedString>,
) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let text = text.into();
    move |_, cx| {
        cx.new(|_| Tooltip::new(Words::Fixed(text.clone()), None))
            .into()
    }
}

/// A tooltip whose key chip reads the live keymap for `action` (P189). Prefer
/// this over a fixed string so the chip cannot drift from the binding that runs.
pub fn tooltip_with_action(
    text: impl Into<SharedString>,
    action: &dyn Action,
) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let text = text.into();
    let action = action.boxed_clone();
    move |_, cx| {
        cx.new(|_| {
            Tooltip::new(
                Words::Fixed(text.clone()),
                Some(ShortcutSource::Action(action.boxed_clone())),
            )
        })
        .into()
    }
}

/// A tooltip that says `words` as they are whenever it draws, with the key
/// chip for `action` if any. The owner updates `words` while it renders
/// (`Button` does), and GPUI prepaints a shown tooltip after the window's
/// views in the same frame, so the tooltip follows at once. It holds no
/// subscription: nothing outlives the view when the tooltip hides.
pub fn live_tooltip(
    words: Entity<SharedString>,
    action: Option<Box<dyn Action>>,
) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    move |_, cx| {
        let shortcut = action
            .as_ref()
            .map(|action| ShortcutSource::Action(action.boxed_clone()));
        cx.new(|_| Tooltip::new(Words::Live(words.clone()), shortcut))
            .into()
    }
}

/// A tooltip with a GPUI keystroke chip (`cmd-shift-j`). Accepts a runtime
/// string so screens need not `Box::leak` a live keymap binding.
pub fn tooltip_with_shortcut(
    text: impl Into<SharedString>,
    shortcut: impl Into<SharedString>,
) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let text = text.into();
    let shortcut = shortcut.into();
    move |_, cx| {
        cx.new(|_| {
            Tooltip::new(
                Words::Fixed(text.clone()),
                Some(ShortcutSource::Keystrokes(shortcut.clone())),
            )
        })
        .into()
    }
}

/// A tooltip with an Electron accelerator chip (`CmdOrCtrl+Shift+J`), for
/// bindings that still arrive in accelerator form from the live keymap.
pub fn tooltip_with_accelerator(
    text: impl Into<SharedString>,
    accelerator: impl Into<SharedString>,
) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let text = text.into();
    let accelerator = accelerator.into();
    move |_, cx| {
        cx.new(|_| {
            Tooltip::new(
                Words::Fixed(text.clone()),
                Some(ShortcutSource::Accelerator(accelerator.clone())),
            )
        })
        .into()
    }
}
