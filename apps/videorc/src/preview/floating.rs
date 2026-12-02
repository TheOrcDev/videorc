//! The floating Preview window (plan 260 S2.3a, macOS): its own
//! `NativeView` (a native view shows in one window only), square-cornered.
//! As Electron's (P1548), it stays visible to screen capture: the core's
//! rule for the Preview role, applied through Hide from stream like every
//! window's. It sits above other apps only with Keep on top (P132), and
//! remembers its frame (P1549, `super::frame`). The element's layer
//! moves into it without restarting the backend's surface (plan 220
//! S2.3b's dock and undock), and closing it docks the preview again. Over
//! the video it says what the Studio slot would: "Opening preview…" until
//! the first frame, "Preview failed" once the contracts give up. It redraws
//! when the Preview notifies (its phase or mode changed), never per frame.

use gpui::{
    App, Bounds, Context, Entity, FontWeight, Pixels, Role, Size, WeakEntity, Window,
    WindowControlArea, canvas, div, point, prelude::*, px, size,
};
use objc2::rc::Retained;
use objc2_app_kit::NSView;
use videorc_kit::label::static_text;
use videorc_kit::theme::{FONT, TypeScale, hsla};
use videorc_kit::tokens::{DARK, text};
use videorc_preview::words;

use videorc_app_core::desktop::capture_protection::WindowRole;

use super::frame::PreviewFrame;
use super::macos::{self, HostView};
use super::{Host, Preview, words_card};
use crate::app::hide::HideFromStream;

/// Compact top drag bar above the floating Preview video (Electron's
/// `WINDOW_HEADER_HEIGHT.preview` / `PREVIEW_WINDOW_BAR_HEIGHT` in
/// `apps/desktop/src/main/window-glass.ts:179`). Keeps an outer 960x568
/// window at an exact 960x540 16:9 video surface on every macOS version.
pub const TITLE_BAR_HEIGHT: f32 = 28.;
/// Traffic light origin centered on the 28pt bar (`window-glass.ts:182-189`).
pub const TRAFFIC_LIGHT_X: f32 = 14.;
pub const TRAFFIC_LIGHT_Y: f32 = 7.;
/// Accessible title shown in the floating Preview drag strip.
pub const TITLE_TEXT: &str = "Preview";
/// Accessible element id and label for the floating Preview video surface
/// (matching `preview/linux.rs` so the window always exposes named child nodes
/// while presenting live video).
pub const VIDEO_SLOT_ID: &str = "preview-window-video";
pub const VIDEO_SLOT_LABEL: &str = "Preview";

/// Accessible identity of the floating Preview video slot container.
pub fn video_slot_accessibility() -> (&'static str, Role, &'static str) {
    (VIDEO_SLOT_ID, Role::Group, VIDEO_SLOT_LABEL)
}

/// Video slot rect inside a floating Preview window of size `viewport`,
/// sitting directly below the 28pt drag bar.
pub fn video_slot_bounds(viewport: Size<Pixels>) -> Bounds<Pixels> {
    let top = px(TITLE_BAR_HEIGHT).min(viewport.height);
    Bounds {
        origin: point(px(0.), top),
        size: size(viewport.width, (viewport.height - top).max(px(0.))),
    }
}

pub struct FloatingPreview {
    /// The view the layer goes into, or why GPUI could not host one.
    host: Result<HostView, String>,
    preview: WeakEntity<Preview>,
}

impl FloatingPreview {
    /// The window's root view (`open_window`'s builder): hosts the view,
    /// applies the capture rule and Keep on top, follows the frame, and
    /// docks the preview when the user closes it. The preview attaches its
    /// layer once the window is open (`Preview::float`), never from inside
    /// this builder.
    pub fn build(
        preview: WeakEntity<Preview>,
        frame: Option<PreviewFrame>,
        window: &mut Window,
        cx: &mut App,
    ) -> Entity<Self> {
        let host = HostView::new(window, cx);
        // The Preview role is never hidden (P1548); this keeps it on the
        // same path as the other windows.
        if cx.has_global::<HideFromStream>() {
            let _ = HideFromStream::apply(window, WindowRole::Preview, false, cx);
        }
        let on_top = frame.as_ref().is_some_and(PreviewFrame::always_on_top);
        if let Err(error) = crate::platform::current().set_keep_on_top(window, on_top) {
            eprintln!("[videorc-app] preview: Keep on top didn't apply: {error}");
        }
        // The floating Preview stays dark in both light and dark app themes
        // (Electron's `DARK_ALWAYS_ROLES` in `apps/desktop/src/main/window-glass.ts:199`
        // and `finishGlassWindow` in `apps/desktop/src/main/index.ts:2657`).
        if let Err(error) = crate::platform::current().pin_window_dark_appearance(window) {
            eprintln!("[videorc-app] preview: dark appearance pin didn't apply: {error}");
        }
        let closing = preview.clone();
        window.on_window_should_close(cx, move |_, cx| {
            let _ = closing.update(cx, |preview, cx| preview.floating_closed(cx));
            true
        });
        cx.new(|cx: &mut Context<Self>| {
            if let Some(entity) = preview.upgrade() {
                cx.observe(&entity, |_, _, cx| cx.notify()).detach();
            }
            if let Some(frame) = frame {
                frame.moved(window);
                cx.observe_window_bounds(window, move |_, window, _| frame.moved(window))
                    .detach();
            }
            Self { host, preview }
        })
    }

    /// The view the element's layer goes into, or why there is none.
    pub fn host_view(&self) -> Result<Retained<NSView>, String> {
        match &self.host {
            Ok(host) => Ok(host.view.clone()),
            Err(error) => Err(error.clone()),
        }
    }
}

impl Render for FloatingPreview {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // The floating Preview stays pinned dark in both themes with a compact
        // 28pt drag strip above the video surface (matching Electron's
        // `hiddenInset` + `PREVIEW_WINDOW_BAR_HEIGHT = 28` window layout).
        let strip = div()
            .h(px(TITLE_BAR_HEIGHT))
            .w_full()
            .flex_none()
            .flex()
            .items_center()
            .pl(px(76.))
            .pr(px(12.))
            .bg(hsla(DARK.background))
            .border_b_1()
            .border_color(hsla(DARK.border))
            .font_family(FONT)
            .window_control_area(WindowControlArea::Drag)
            .on_mouse_down(gpui::MouseButton::Left, |event, window, _| {
                crate::app::titlebar::handle_double_click(event, window);
            })
            .child(
                div()
                    .type_scale(text::META)
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(hsla(DARK.muted_foreground))
                    .child(static_text(TITLE_TEXT)),
            );
        let (slot_id, slot_role, slot_label) = video_slot_accessibility();
        let slot = div()
            .id(slot_id)
            .role(slot_role)
            .aria_label(slot_label)
            .flex_1()
            .w_full()
            .min_h(px(0.))
            .relative()
            .bg(hsla(DARK.video_ground));
        let root = div()
            .size_full()
            .flex()
            .flex_col()
            .bg(hsla(DARK.video_ground))
            .child(strip);
        let Ok(host) = &self.host else {
            // No native view: the honest card, as the docked slot says it.
            return root.child(slot.child(words_card(words::FAILED)));
        };
        let words = self
            .preview
            .upgrade()
            .and_then(|preview| preview.read(cx).floating_words());
        let preview = self.preview.clone();
        let slot = slot.child(host.native.clone()).child(
            canvas(
                move |bounds, window, cx| {
                    let geometry = macos::geometry_of(window, bounds, cx);
                    let _ = preview.update(cx, |preview, _| {
                        preview.place(Host::Floating, bounds, geometry)
                    });
                },
                |_, _, _, _| {},
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full(),
        );
        let slot = match words {
            Some(words) => slot.child(words_card(words)),
            None => slot,
        };
        root.child(slot)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use videorc_app_core::desktop::window_frames::{
        conform_content_to_aspect, preview_min_content_size,
    };

    #[test]
    fn video_slot_bounds_sits_below_28pt_title_bar() {
        let slot = video_slot_bounds(size(px(960.), px(568.)));
        assert_eq!(slot.origin, point(px(0.), px(28.)));
        assert_eq!(slot.size, size(px(960.), px(540.)));

        let collapsed = video_slot_bounds(size(px(320.), px(10.)));
        assert_eq!(collapsed.origin, point(px(0.), px(10.)));
        assert_eq!(collapsed.size, size(px(320.), px(0.)));
    }

    #[test]
    fn landscape_and_portrait_conform_reserve_28pt_strip() {
        let bar = f64::from(TITLE_BAR_HEIGHT);
        assert_eq!(preview_min_content_size(16.0 / 9.0, bar), (320.0, 208.0));
        assert_eq!(
            conform_content_to_aspect((960.0, 568.0), 16.0 / 9.0, bar, 900.0),
            None
        );

        let portrait = conform_content_to_aspect((960.0, 568.0), 9.0 / 16.0, bar, 880.0)
            .expect("portrait conform should resize from landscape");
        assert_eq!(portrait, (479.0, 880.0));
        let slot = video_slot_bounds(size(px(portrait.0 as f32), px(portrait.1 as f32)));
        assert_eq!(slot.origin, point(px(0.), px(28.)));
        assert_eq!(slot.size, size(px(479.), px(852.)));
    }

    #[test]
    fn floating_preview_exposes_named_title_and_video_slot_nodes() {
        assert_eq!(TITLE_TEXT, "Preview");
        let _title = static_text(TITLE_TEXT);
        assert_eq!(
            video_slot_accessibility(),
            ("preview-window-video", Role::Group, "Preview")
        );
    }
}
