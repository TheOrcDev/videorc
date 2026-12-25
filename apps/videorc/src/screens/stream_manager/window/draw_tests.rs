//! What a chat message costs the whole window, and what still draws it.

use std::time::Duration;

use gpui::{TestAppContext, VisualTestContext};
use serde_json::json;
use videorc_app_core::{BackendEvent, Logger};

use super::*;
use crate::screens::notifications;
use crate::test_backend;

fn frames(cx: &mut VisualTestContext) {
    cx.run_until_parked();
    for _ in 0..10 {
        if cx.update(|window, cx| window.simulate_next_frame(cx)) == 0 {
            return;
        }
        cx.run_until_parked();
    }
    panic!("the window never comes to rest");
}

#[gpui::test]
fn a_message_draws_the_window_once_and_an_unseen_follow_shows(cx: &mut TestAppContext) {
    let runtime = test_backend::runtime();
    let _entered = runtime.enter();
    let (backend, studio) = test_backend::studio_alone();
    let (client, state) = (studio.backend().clone(), backend.subscribe());
    let handle = runtime.handle().clone();
    let accounts = crate::app::accounts::start(&handle, client, state.clone(), studio.clone());
    let dir = std::env::temp_dir().join(format!("videorc-w207-draws-{}", std::process::id()));
    cx.update(|cx| {
        videorc_kit::init(cx);
        crate::app::tab_focus::init(cx);
        let _ = HideFromStream::install(cx);
        crate::app::accounts::install(
            cx,
            crate::app::accounts::Shared {
                accounts,
                studio: studio.clone(),
                runtime: handle.clone(),
                web: crate::app::accounts::web_links(false),
                development: false,
            },
        );
        let hub =
            cx.new(|cx| notifications::Hub::new(studio.clone(), handle.clone(), state, None, cx));
        cx.set_global(notifications::Shared(hub));
        let frame = StreamManagerFrame::new(&dir, Logger::silent());
        let dashboard = studio.dashboard();
        install(
            cx,
            frame,
            "app.videorc.test",
            dashboard,
            studio.clone(),
            handle,
        );
        show(cx);
    });
    cx.run_until_parked();
    let window = cx.update(|cx| view(cx)).expect("the window opened");
    let cx = &mut VisualTestContext::from_window(window.into(), cx);
    // Activity out of sight, at any width.
    window
        .update(cx, |manager, _, cx| {
            manager.panes.pick(Pane::Chat);
            manager.panes.pick_right(RightPane::Sidekick);
            cx.notify();
        })
        .unwrap();
    let say = |id: usize, extra: Value, cx: &mut VisualTestContext| {
        let mut payload = json!({
            "id": format!("m{id}"),
            "platform": "twitch",
            "sessionId": "s",
            "authorName": "Ada",
            "messageText": "hello",
            "eventType": "message",
            "receivedAt": format!("2026-12-25T10:00:{id:02}Z"),
        });
        for (key, value) in extra.as_object().unwrap() {
            payload[key] = value.clone();
        }
        let event = "liveChat.message".into();
        test_backend::land(&studio, BackendEvent::Untyped { event, payload });
        frames(cx);
    };
    let event = "liveChat.snapshot".into();
    let payload = json!({ "sessionId": "s", "providers": [], "messages": [] });
    test_backend::land(&studio, BackendEvent::Untyped { event, payload });
    say(0, json!({}), cx);
    let drawn = |cx: &mut VisualTestContext| {
        window
            .read_with(cx, |manager, _| (manager.renders, manager.activity_unseen))
            .unwrap()
    };
    let (before, _) = drawn(cx);
    for id in 1..6 {
        say(id, json!({}), cx);
    }
    assert_eq!(drawn(cx), (before + 5, 0));

    // The window counts Activity's rows once a second. Nothing else changes
    // then, so the count itself has to draw the tab.
    say(
        6,
        json!({ "eventType": "follow", "details": { "kind": "follow" } }),
        cx,
    );
    let (before, _) = drawn(cx);
    cx.executor().advance_clock(Duration::from_millis(1_100));
    frames(cx);
    let (after, unseen) = drawn(cx);
    assert_eq!(unseen, 1);
    assert!(after > before, "the tab's count is drawn");

    // Narrow, with Activity in front: its pane has nothing to draw for a
    // message, but the Chat tab counts it at once.
    cx.simulate_resize(gpui::size(gpui::px(800.), gpui::px(700.)));
    window
        .update(cx, |manager, _, cx| {
            manager.panes.pick(Pane::Activity);
            cx.notify();
        })
        .unwrap();
    frames(cx);
    let (before, _) = drawn(cx);
    for id in 7..10 {
        say(id, json!({}), cx);
    }
    assert_eq!(drawn(cx).0, before + 3);
    let counted = window.read_with(cx, |manager, cx| manager.chat.read(cx).pane_unseen());
    assert_eq!(counted.unwrap().count, 3);
    let _ = std::fs::remove_dir_all(&dir);
}
