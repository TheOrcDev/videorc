//! How the list follows the live chat: what a message costs, and that the
//! newest one stands at the bottom whatever happens to the rows.

use gpui::{Pixels, Render, TestAppContext, VisualTestContext};
use videorc_app_core::BackendState;

use super::*;
use crate::test_backend;

/// The pane as the window draws it, or behind a tab.
struct Rig {
    pane: Entity<ChatPane>,
    behind_a_tab: bool,
    draws: usize,
}

impl Render for Rig {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        self.draws += 1;
        div()
            .size_full()
            .flex()
            .flex_col()
            .when(!self.behind_a_tab, |rig| rig.child(self.pane.clone()))
    }
}

struct Mounted<'a> {
    studio: SharedStudio,
    rig: Entity<Rig>,
    pane: Entity<ChatPane>,
    window: &'a mut VisualTestContext,
    /// From the newest row's bottom to the list's, once the pane has opened.
    gap: Pixels,
    _backend: watch::Sender<BackendState>,
}

fn message(id: usize) -> Value {
    json!({
        "id": format!("m{id}"),
        "platform": if id.is_multiple_of(5) { "youtube" } else { "twitch" },
        "sessionId": "s",
        "authorName": "Ada",
        "messageText": format!("hello {id}"),
        "eventType": "message",
        "receivedAt": format!("2026-12-25T1{}:{:02}:{:02}Z", id / 3_600, id / 60 % 60, id % 60),
    })
}

fn with(id: usize, extra: Value) -> Value {
    let mut message = message(id);
    for (key, value) in extra.as_object().unwrap() {
        message[key] = value.clone();
    }
    message
}

/// Opens the pane onto `kept` messages and lets it settle.
fn mount<'a>(
    cx: &'a mut TestAppContext,
    runtime: &tokio::runtime::Runtime,
    kept: usize,
) -> Mounted<'a> {
    cx.update(videorc_kit::init);
    let (_backend, studio) = test_backend::studio_alone();
    land(
        &studio,
        "liveChat.snapshot",
        json!({
            "sessionId": "s",
            "providers": [],
            "messages": (0..kept).map(message).collect::<Vec<_>>(),
        }),
    );
    let made = studio.clone();
    let handle = runtime.handle().clone();
    let (rig, window) = cx.add_window_view(move |window, cx| {
        let toaster = cx.new(Toaster::new);
        let (chat, moderation) = (made.live_chat(), made.moderation_operations());
        let pane = cx.new(|cx| {
            let person: OnPerson = Rc::new(|_, _, _, _| {});
            ChatPane::new(
                made, handle, chat, moderation, toaster, true, person, window, cx,
            )
        });
        Rig {
            pane,
            behind_a_tab: false,
            draws: 0,
        }
    });
    let pane = rig.read_with(window, |rig, _| rig.pane.clone());
    let mut mounted = Mounted {
        studio,
        rig,
        pane,
        window,
        gap: px(0.),
        _backend,
    };
    mounted.frames();
    mounted
}

fn land(studio: &SharedStudio, event: &str, payload: Value) {
    let event = BackendEvent::Untyped {
        event: event.into(),
        payload,
    };
    test_backend::land(studio, event);
}

impl Mounted<'_> {
    /// Runs the frames the window asked for until it asks for none.
    fn frames(&mut self) {
        self.window.run_until_parked();
        for _ in 0..10 {
            if self
                .window
                .update(|window, cx| window.simulate_next_frame(cx))
                == 0
            {
                return;
            }
            self.window.run_until_parked();
        }
        panic!("the window never comes to rest");
    }

    fn event(&mut self, event: &str, payload: Value) {
        land(&self.studio, event, payload);
        self.frames();
    }

    fn say(&mut self, message: Value) {
        self.event("liveChat.message", message);
    }

    fn change(&mut self, change: impl FnOnce(&mut ChatPane, &mut Context<ChatPane>)) {
        self.pane.update(self.window, change);
        self.frames();
    }

    /// The draws `doing` takes.
    fn draws(&mut self, doing: impl FnOnce(&mut Self)) -> usize {
        let count = |it: &mut Self| it.rig.read_with(it.window, |rig, _| rig.draws);
        let before = count(self);
        doing(self);
        count(self) - before
    }

    fn list(&mut self) -> ListState {
        self.pane
            .read_with(self.window, |pane, _| pane.list.clone())
    }

    /// The ids the pane shows, which are the ones the list counts.
    fn ids(&mut self) -> Vec<String> {
        let ids: Vec<String> = self.pane.read_with(self.window, |pane, _| {
            chat_pane_messages(&pane.messages, &pane.filter, &pane.mention_names)
                .iter()
                .map(|message| message.id.clone())
                .collect()
        });
        assert_eq!(self.list().item_count(), ids.len());
        ids
    }

    fn unread(&mut self) -> (usize, bool) {
        self.pane
            .read_with(self.window, |pane, _| (pane.unread, pane.following))
    }

    fn height(&mut self, row: usize) -> Pixels {
        self.list().bounds_for_item(row).unwrap().size.height
    }

    fn measured_gap(&mut self) -> Pixels {
        let list = self.list();
        let newest = list.bounds_for_item(list.item_count() - 1);
        list.viewport_bounds().bottom() - newest.expect("the newest row is laid out").bottom()
    }

    /// The newest row ends where it did when the pane opened: just above
    /// the list's edge.
    #[track_caller]
    fn at_the_newest(&mut self) {
        let gap = self.measured_gap();
        assert!(gap >= px(0.) && gap <= px(16.), "{gap:?} below the newest");
        if self.gap == px(0.) {
            self.gap = gap;
        }
        assert!(
            (gap - self.gap).abs() < px(0.5),
            "{gap:?}, not {:?}",
            self.gap
        );
    }

    /// The message at the list's top edge, and how far it is scrolled off.
    fn top(&mut self) -> (String, Pixels) {
        let top = self.list().logical_scroll_top();
        (self.ids()[top.item_ix].clone(), top.offset_in_item)
    }
}

fn ids(range: std::ops::Range<usize>) -> Vec<String> {
    range.map(|id| format!("m{id}")).collect()
}

/// Three whole-window draws a message before W207: its own and two more to
/// settle a list that already stood right.
#[gpui::test]
fn a_followed_message_is_one_draw_and_stands_at_the_bottom(cx: &mut TestAppContext) {
    let runtime = test_backend::runtime();
    let _entered = runtime.enter();
    let mut it = mount(cx, &runtime, 80);
    it.at_the_newest();
    let one_line = it.height(79);
    let mut draws = Vec::new();
    for id in 80..90 {
        // Every third wraps to several lines.
        let words = if id % 3 == 0 {
            "many more words ".repeat(60)
        } else {
            "hello".into()
        };
        draws.push(it.draws(|it| it.say(with(id, json!({ "messageText": words })))));
        it.at_the_newest();
        assert_eq!(it.height(id) > one_line, id % 3 == 0);
    }
    assert_eq!(it.ids(), ids(0..90));
    assert_eq!(it.unread(), (0, true));
    assert_eq!(draws, [1; 10]);
}

#[gpui::test]
fn it_opens_on_the_newest_of_a_chat_already_there(cx: &mut TestAppContext) {
    let runtime = test_backend::runtime();
    let _entered = runtime.enter();
    let mut it = mount(cx, &runtime, 50);
    it.at_the_newest();
    assert_eq!(it.ids(), ids(0..50));
    // The first message of a chat, and the rows that fill the list up.
    it.event(
        "liveChat.cleared",
        json!({ "sessionId": "t", "providers": [], "messages": [] }),
    );
    assert!(it.ids().is_empty());
    for id in 0..60 {
        it.say(with(id, json!({ "sessionId": "t" })));
    }
    assert_eq!(it.ids(), ids(0..60));
    it.at_the_newest();
}

/// An emote's row has another height once its picture stands where its name
/// was: eighty names take several lines, their pictures fewer.
#[gpui::test]
fn a_picture_that_loads_late_leaves_the_newest_at_the_bottom(cx: &mut TestAppContext) {
    let runtime = test_backend::runtime();
    let _entered = runtime.enter();
    let mut it = mount(cx, &runtime, 80);
    it.at_the_newest();
    let url = "https://cdn.example/emote.png";
    let emote = json!({ "type": "emote", "text": "aVeryLongEmoteName", "imageUrl": url });
    let emotes = json!({
        "messageText": "aVeryLongEmoteName ".repeat(80),
        "fragments": vec![emote; 80],
    });
    it.say(with(80, emotes));
    it.at_the_newest();
    let loading = it.height(80);
    // One more above it, so that the picture's row isn't the last.
    it.say(message(81));
    it.change(|pane, cx| {
        assert!(matches!(pane.pictures.get(url), Some(Picture::Loading)));
        let picture = chat_media::picture_from_bytes(chat_media::test_png());
        Rc::make_mut(&mut pane.pictures).insert(url.into(), picture);
        cx.notify();
    });
    assert!(it.height(80) < loading);
    it.at_the_newest();
    it.say(message(82));
    it.at_the_newest();
}

/// A removed message says "removed" in its place: its row is another one.
#[gpui::test]
fn an_edit_a_removal_and_a_late_message_keep_their_places(cx: &mut TestAppContext) {
    let runtime = test_backend::runtime();
    let _entered = runtime.enter();
    let mut it = mount(cx, &runtime, 80);
    it.at_the_newest();
    it.say(with(80, json!({ "messageText": "word ".repeat(400) })));
    let tall = it.height(80);
    it.say(with(
        80,
        json!({ "isDeleted": true, "eventType": "deleted", "messageText": "" }),
    ));
    assert!(it.height(80) < tall);
    it.at_the_newest();
    // It came late: its time says it stands before the last two.
    let late = with(90, json!({ "receivedAt": message(78)["receivedAt"] }));
    it.say(late);
    let mut expected = ids(0..79);
    expected.extend(["m90", "m79", "m80"].map(String::from));
    assert_eq!(it.ids(), expected);
    it.at_the_newest();
}

/// Scrolled up, the list stays on its rows while messages come at the end
/// and the oldest go, and counts them exactly.
#[gpui::test]
fn a_list_scrolled_up_stays_and_counts(cx: &mut TestAppContext) {
    let runtime = test_backend::runtime();
    let _entered = runtime.enter();
    // As many as the app keeps: each new one pushes the oldest out.
    let mut it = mount(cx, &runtime, 2_000);
    it.at_the_newest();
    it.change(|pane, cx| pane.jump_to("m1900", cx));
    let top = it.top();
    for id in 2_000..2_005 {
        assert_eq!(it.draws(|it| it.say(message(id))), 1);
    }
    assert_eq!(it.top(), top);
    assert_eq!(it.unread(), (5, false));
    assert_eq!(it.ids(), ids(5..2_005));
    it.change(|pane, cx| pane.follow_newest(cx));
    assert_eq!(it.unread(), (0, true));
    it.at_the_newest();
    it.say(message(2_005));
    it.at_the_newest();
}

#[gpui::test]
fn messages_behind_a_tab_are_there_when_it_shows(cx: &mut TestAppContext) {
    let runtime = test_backend::runtime();
    let _entered = runtime.enter();
    let mut it = mount(cx, &runtime, 80);
    it.at_the_newest();
    let tab = |it: &mut Mounted, behind: bool| {
        it.rig.update(it.window, |rig, cx| {
            rig.behind_a_tab = behind;
            cx.notify();
        });
        it.frames();
    };
    tab(&mut it, true);
    for id in 80..140 {
        let words = "word ".repeat(if id % 4 == 3 { 300 } else { 1 });
        it.say(with(id, json!({ "messageText": words })));
    }
    tab(&mut it, false);
    assert_eq!(it.ids(), ids(0..140));
    it.at_the_newest();
}

/// A filter, then a search, while messages come; a past session and back.
#[gpui::test]
fn filters_and_a_past_session_show_their_own_rows(cx: &mut TestAppContext) {
    let runtime = test_backend::runtime();
    let _entered = runtime.enter();
    let mut it = mount(cx, &runtime, 300);
    it.at_the_newest();
    it.change(|pane, cx| pane.set_platform(Some("youtube".into()), cx));
    let fifth = |to: usize| {
        (0..to)
            .step_by(5)
            .map(|id| format!("m{id}"))
            .collect::<Vec<_>>()
    };
    assert_eq!(it.ids(), fifth(300));
    it.at_the_newest();
    it.say(message(300));
    it.say(message(301));
    assert_eq!(it.ids(), fifth(301));
    it.at_the_newest();
    it.change(|pane, cx| {
        pane.filter.search = "HELLO 30".into();
        cx.notify();
    });
    assert_eq!(it.ids(), ["m30", "m300"]);
    it.change(|pane, cx| {
        pane.filter.search.clear();
        pane.set_platform(None, cx);
    });
    assert_eq!(it.ids(), ids(0..302));
    it.at_the_newest();

    let past: Vec<LiveChatMessage> = (400..460)
        .map(|id| serde_json::from_value(message(id)).unwrap())
        .collect();
    it.change(|pane, cx| pane.show_history("past".into(), past, cx));
    assert_eq!(it.ids(), ids(400..460));
    it.at_the_newest();
    it.say(message(302));
    assert_eq!(it.ids(), ids(400..460), "the live chat waits");
    it.change(|pane, cx| pane.leave_history(cx));
    assert_eq!(it.ids(), ids(0..303));
    it.at_the_newest();
}
