//! The bell shows every message to its last word (W235): "restart your
//! computer first." was cut off after the second line on Windows, and the
//! same code draws it on macOS and Linux.

use gpui::{AppContext as _, Bounds, Entity, Pixels, TestAppContext, VisualTestContext, px, size};
use videorc_app_core::notices::sources::app::{earlier_settings_held, update_not_installed};
use videorc_app_core::notices::types::Input;
use videorc_app_core::updater::rules::flow::UpdatePlatform;
use videorc_app_core::updater::rules::kept::{FailedUpdate, KeptBecause};
use videorc_kit::tokens::text;

use super::{Centre, Hub, now};

/// The bell's real list with `inputs` in it, open in a window of this height.
fn open_bell(
    inputs: Vec<Input>,
    height: f32,
    cx: &mut TestAppContext,
) -> (
    tokio::runtime::Runtime,
    Entity<Centre>,
    &mut VisualTestContext,
) {
    let runtime = crate::test_backend::runtime();
    let hub = {
        let _entered = runtime.enter();
        let (state, studio) = crate::test_backend::studio_alone();
        let handle = runtime.handle().clone();
        cx.new(|cx| Hub::new(studio, handle, state.subscribe(), None, cx))
    };
    hub.update(cx, |hub, _| {
        for input in inputs {
            hub.store.publish(input, now());
        }
    });
    let (centre, window) = cx.add_window_view(|window, cx| {
        // Not "main": it posts no system notifications.
        Centre::new(hub, "stream-manager", window, cx)
    });
    window.simulate_resize(size(px(1180.), px(height)));
    centre.update(window, |centre, cx| centre.toggle(cx));
    window.run_until_parked();
    // The popup places itself once it knows its trigger: one more frame.
    centre.update(window, |_, cx| cx.notify());
    window.run_until_parked();
    (runtime, centre, window)
}

fn drawn(window: &mut VisualTestContext, name: &'static str) -> Bounds<Pixels> {
    window
        .debug_bounds(name)
        .unwrap_or_else(|| panic!("{name} was drawn"))
}

fn failed(platform: UpdatePlatform, because: KeptBecause) -> Input {
    update_not_installed(&FailedUpdate {
        version: "0.40.2".into(),
        current: "0.40.1".into(),
        because,
        platform,
    })
}

fn held() -> Input {
    earlier_settings_held(
        "Your earlier settings aren't here yet",
        Some(
            "Videorc couldn't bring over your scenes and settings from the previous version this time. They're kept safe, and it tries again each time it starts; the app log says why. Until then, changes to scenes and settings here aren't saved.",
        ),
    )
}

/// The lines `detail` needs at the width it was drawn in.
fn lines(detail: &str, width: Pixels, window: &mut VisualTestContext) -> usize {
    window.update(|window, _| {
        let style = window.text_style();
        let run = style.to_run(detail.len());
        window
            .text_system()
            .shape_text(
                detail.to_string().into(),
                px(text::META.size),
                &[run],
                Some(width),
                None,
            )
            .unwrap()
            .iter()
            .map(|line| line.wrap_boundaries().len() + 1)
            .sum()
    })
}

#[gpui::test]
fn the_longest_messages_are_shown_to_the_last_word(cx: &mut TestAppContext) {
    cx.update(videorc_kit::init);
    for input in [
        failed(UpdatePlatform::Windows, KeptBecause::NotReplaced),
        failed(UpdatePlatform::Windows, KeptBecause::NotCopied),
        failed(UpdatePlatform::Windows, KeptBecause::NotPutBack),
        failed(UpdatePlatform::MacOs, KeptBecause::NotCopied),
        held(),
    ] {
        let detail = input.detail.clone().unwrap();
        let (_runtime, _centre, window) = open_bell(vec![input], 744., cx);
        let shown = drawn(window, "notification-detail");
        let needed = lines(&detail, shown.size.width, window);
        assert!(needed > 2, "long enough to matter: {detail}");
        let line = f32::from(shown.size.height) / needed as f32;
        assert!(
            (line - text::META.line_height).abs() < 0.5,
            "{needed} lines need {} px each, the bell gave {:?}: {detail}",
            text::META.line_height,
            shown.size.height,
        );
        // One message is there at once: the list needs no scrolling.
        let (pane, list) = (
            drawn(window, "notification-pane"),
            drawn(window, "notification-list"),
        );
        assert!(
            (f32::from(pane.size.height) - f32::from(list.size.height)).abs() < 0.5,
            "the pane {pane:?} is as tall as its list {list:?}"
        );
        assert!(shown.bottom() <= pane.bottom());
    }
}

#[gpui::test]
fn many_messages_still_stop_at_the_same_height_and_scroll(cx: &mut TestAppContext) {
    cx.update(videorc_kit::init);
    let many = || -> Vec<Input> {
        (0..12)
            .map(|index| Input {
                key: format!("held-{index}"),
                ..held()
            })
            .collect()
    };
    for (window_height, pane_height) in [(744., 448.), (400., 224.)] {
        let (_runtime, _centre, window) = open_bell(many(), window_height, cx);
        let pane = drawn(window, "notification-pane");
        let list = drawn(window, "notification-list");
        assert!(
            (f32::from(pane.size.height) - pane_height).abs() < 0.5,
            "{pane:?}"
        );
        assert!(list.size.height > pane.size.height, "{list:?}");
    }
}
