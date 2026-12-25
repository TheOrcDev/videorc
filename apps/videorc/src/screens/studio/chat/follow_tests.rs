//! How the section follows the live chat, shown and not.

use std::cell::Cell;

use gpui::{Entity, TestAppContext, VisualTestContext};
use videorc_protocol::RecordingState;

use super::*;
use crate::test_backend;

/// The section in a window, on air, with Chat in Studio as `on` says.
struct Mounted<'a> {
    studio: Arc<AppStudio>,
    gate: watch::Sender<StudioSnapshot>,
    section: Entity<ChatSection>,
    /// How often the section asked for a redraw.
    redraws: Rc<Cell<usize>>,
    window: &'a mut VisualTestContext,
    _backend: watch::Sender<videorc_app_core::BackendState>,
}

fn mount<'a>(
    cx: &'a mut TestAppContext,
    runtime: &tokio::runtime::Runtime,
    on: bool,
) -> Mounted<'a> {
    cx.update(videorc_kit::init);
    let (_backend, studio) = test_backend::studio_alone();
    let mut snapshot = studio.snapshot();
    snapshot.session.status.state = RecordingState::Streaming;
    snapshot.settings.studio.set("studioChat", json!(on));
    let (gate, snapshots) = watch::channel(snapshot);
    let made = studio.clone();
    let handle = runtime.handle().clone();
    let (section, window) = cx.add_window_view(move |_, cx| {
        let chat = made.live_chat();
        ChatSection::new(made, handle, snapshots, chat, cx)
    });
    let redraws = Rc::new(Cell::new(0));
    window.update(|_, cx| {
        let redraws = redraws.clone();
        cx.observe(&section, move |_, _| redraws.set(redraws.get() + 1))
            .detach();
    });
    let mut mounted = Mounted {
        studio,
        gate,
        section,
        redraws,
        window,
        _backend,
    };
    mounted.event(
        "liveChat.snapshot",
        json!({ "sessionId": "s", "providers": [], "messages": [] }),
    );
    mounted.redraws.set(0);
    mounted
}

impl Mounted<'_> {
    fn event(&mut self, event: &str, payload: Value) {
        let event = BackendEvent::Untyped {
            event: event.into(),
            payload,
        };
        test_backend::land(&self.studio, event);
        self.window.run_until_parked();
    }

    fn messages(&mut self, ids: std::ops::Range<usize>) {
        for id in ids {
            self.event(
                "liveChat.message",
                json!({
                    "id": format!("m{id}"),
                    "platform": "twitch",
                    "sessionId": "s",
                    "authorName": "Ada",
                    "messageText": "hello",
                    "eventType": "message",
                    "receivedAt": format!("2026-12-25T10:{:02}:{:02}Z", id / 60, id % 60),
                }),
            );
        }
    }

    fn chat_in_studio(&mut self, on: bool) {
        self.gate
            .send_modify(|snapshot| snapshot.settings.studio.set("studioChat", json!(on)));
        self.window.run_until_parked();
    }

    /// The ids it lists, and what it says is unread.
    fn shows(&mut self) -> (Vec<String>, usize) {
        self.section.read_with(self.window, |section, _| {
            let ids = section.rows.iter().map(|row| row.id.clone()).collect();
            (ids, section.unread)
        })
    }
}

fn ids(range: std::ops::Range<usize>) -> Vec<String> {
    range.map(|id| format!("m{id}")).collect()
}

/// Most streamers keep Chat in Studio off: every message redrew the
/// whole window for a section that draws nothing, and the chat it kept
/// made each message copy the list.
#[gpui::test]
fn a_message_costs_a_closed_section_nothing(cx: &mut TestAppContext) {
    let runtime = test_backend::runtime();
    let _entered = runtime.enter();
    let mut it = mount(cx, &runtime, false);
    it.messages(0..5);
    assert_eq!(it.redraws.get(), 0);
    let live = it.studio.live_chat();
    assert_eq!(Arc::strong_count(&live.borrow().messages), 1);

    // Switched on, it is up to date and nothing is unread.
    it.chat_in_studio(true);
    assert_eq!(it.shows(), (ids(0..5), 0));
    it.redraws.set(0);
    it.messages(5..6);
    assert_eq!(it.redraws.get(), 1);
    assert_eq!(it.shows(), (ids(0..6), 0));

    // Off and on again: what came meanwhile is there, in order.
    it.chat_in_studio(false);
    it.redraws.set(0);
    it.messages(6..9);
    assert_eq!(it.redraws.get(), 0);
    it.chat_in_studio(true);
    assert_eq!(it.shows(), (ids(0..9), 0));
}

#[gpui::test]
fn a_new_livestream_while_closed_starts_from_its_own_chat(cx: &mut TestAppContext) {
    let runtime = test_backend::runtime();
    let _entered = runtime.enter();
    let mut it = mount(cx, &runtime, true);
    it.messages(0..3);
    it.chat_in_studio(false);
    it.event(
        "liveChat.cleared",
        json!({ "sessionId": "t", "providers": [], "messages": [] }),
    );
    it.messages(7..8);
    it.chat_in_studio(true);
    assert_eq!(it.shows(), (ids(7..8), 0));
    it.messages(8..9);
    assert_eq!(it.shows(), (ids(7..9), 0));
}

/// A list the streamer scrolled up stays where it is and counts.
#[gpui::test]
fn a_list_scrolled_up_counts_what_it_does_not_show(cx: &mut TestAppContext) {
    let runtime = test_backend::runtime();
    let _entered = runtime.enter();
    let mut it = mount(cx, &runtime, true);
    it.messages(0..60);
    it.section.update(it.window, |section, cx| {
        section.list.pause_following_tail();
        section.list.scroll_to_reveal_item(0);
        section.at_end = false;
        cx.notify();
    });
    it.window.run_until_parked();
    it.messages(60..62);
    assert_eq!(it.shows(), (ids(0..62), 2));
    let top = |it: &mut Mounted| {
        it.section.read_with(it.window, |section, _| {
            section.list.logical_scroll_top().item_ix
        })
    };
    assert_eq!(top(&mut it), 0);

    // Closed and opened, it is on the newest message again.
    it.chat_in_studio(false);
    it.messages(62..63);
    it.chat_in_studio(true);
    assert_eq!(it.shows(), (ids(0..63), 0));
    assert!(
        it.section
            .read_with(it.window, |section, _| section.following())
    );
}
