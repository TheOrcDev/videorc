//! Chat in Studio (`studio-chat.tsx`, plan 204; P188–P199): while on air
//! and switched on, the livestream's chat under Session. Each row is a small
//! avatar, the name and the words, its chips and the platform mark; a click
//! puts the message on stream and a click on the live row takes it off. A
//! right-click on a link opens the Stream Manager's menu for it. The full
//! chat (filters, search, the composer, removals, Sidekick) is the Stream
//! Manager's, and the header is its door.
//!
//! The words, the gate, each row and the keys are `videorc_app_core::chat`'s
//! (`view`, `highlight`, `highlight_driver`); this file draws them. The list
//! is GPUI's variable-height `list`, newest at the bottom and following it
//! (owner call, 2026-10-21): only the streamer's own scroll stops it, and the
//! jump chip goes back.

use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui::{
    AnyElement, App, ClipboardItem, Context, FocusHandle, FollowMode, FontStyle, FontWeight,
    HighlightStyle, KeyDownEvent, ListAlignment, ListState, Role, SharedString, StrikethroughStyle,
    StyledText, Toggled, Window, div, list, prelude::*, px,
};
use serde_json::{Value, json};
use tokio::sync::watch;
use videorc_app_core::chat::LiveChat;
use videorc_app_core::chat::arrival::ArrivalChipKind;
use videorc_app_core::chat::highlight::{FAILURE_SHOWN_FOR, StatusChip};
use videorc_app_core::chat::highlight_driver::{self as driver, ChatHighlight};
use videorc_app_core::chat::images;
use videorc_app_core::chat::model::CommentHighlightState;
use videorc_app_core::chat::store::DeliveryCursor;
use videorc_app_core::chat::view::{
    self, ChatRowView, LIST_HEIGHT_PX, RowKey, RowTint, RunStyle, StudioChatBody, StudioChatView,
    copy,
};
use videorc_app_core::stream_manager::links::openable_chat_link;
use videorc_app_core::stream_manager::pane::copy as link_copy;
use videorc_app_core::studio::screen_views::talk_show_room_in;
use videorc_app_core::studio::session::session_is_live;
use videorc_app_core::{BackendEvent, StudioSnapshot};
use videorc_kit::chrome::focus_ring;
use videorc_kit::icon::{IconName, icon};
use videorc_kit::label::static_text_with_id;
use videorc_kit::theme::{self, TypeScale, hsla, with_alpha};
use videorc_kit::toast::{ToastData, ToastKind};
use videorc_kit::tokens::{Theme, radius, text};
use videorc_kit::tooltip::{tooltip, tooltip_with_action};
use videorc_kit::{
    Avatar, Badge, BadgeVariant, Button, ButtonSize, ButtonVariant, ChatPlatform, Empty,
    PanelSection,
};

use super::transport::AppStudio;
use crate::screens::chat_media::{self, BodyExtras, Picture};
use crate::screens::notifications::{Delivery, Shared as Notices};
use crate::screens::stream_manager::person_card::PersonCardTarget;
use crate::screens::stream_manager::rows::{LinkMenuCallbacks, with_link_menu};
use crate::screens::stream_manager::{bot, window as stream_manager};

#[cfg(test)]
mod follow_tests;

/// `overlays.layout`: the streamer's placement of the card (plan 164).
const OVERLAY_LAYOUT_EVENT: &str = "overlays.layout";

/// The events the section follows; `main.rs` adds them to the client's
/// filter.
pub const EVENTS: [&str; 2] = [driver::STATUS_EVENT, OVERLAY_LAYOUT_EVENT];

/// The row's words: `text-sm leading-snug`.
const ROW_TEXT_PX: f32 = 14.;
const ROW_LINE_PX: f32 = 19.;
/// The platform mark: one 20 px height for every platform (plan 165,
/// YouTube's minimum).
const MARK_PX: f32 = 20.;
/// The jump chip's ArrowDown (`data-icon="inline-end"`).
const JUMP_ICON_PX: f32 = 12.;
/// The arrival chip's icon (`badge.tsx`'s `[&>svg]:size-3`).
const ARRIVAL_ICON_PX: f32 = 12.;

/// `CHIP_ICON` (`arrival-chip.tsx:9-13`): SparkleIcon, ResetIcon and
/// AccountIcon.
fn arrival_icon(kind: ArrivalChipKind) -> IconName {
    match kind {
        ArrivalChipKind::Milestone => IconName::Sparkle,
        ArrivalChipKind::Back => IconName::ArrowCounterClockwise,
        ArrivalChipKind::Regular => IconName::UserCircle,
    }
}
/// How many rows the list measures beyond its edges.
const OVERDRAW_PX: f32 = 256.;
/// Avatars kept beyond the rows on screen before the cache is trimmed.
const AVATAR_CACHE: usize = 512;
/// After a scroll, the list takes up following again in its own layout:
/// the section looks once more this much later.
const SCROLL_SETTLE: Duration = Duration::from_millis(100);

/// What the section follows from the snapshot (`studioChatShows`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Gate {
    shows: bool,
    hydrated: bool,
}

impl Gate {
    fn of(snapshot: &StudioSnapshot) -> Self {
        Self {
            shows: view::studio_chat_shows(
                snapshot.settings.studio.studio_chat(),
                session_is_live(&snapshot.session.status),
            ),
            hydrated: snapshot.settings.hydrated,
        }
    }
}

/// `ChatPlatformIcon`'s platform: the backend's id, anything else custom.
fn chat_platform(platform: &str) -> ChatPlatform {
    match platform {
        "youtube" => ChatPlatform::Youtube,
        "twitch" => ChatPlatform::Twitch,
        "kick" => ChatPlatform::Kick,
        "x" => ChatPlatform::X,
        "facebook" => ChatPlatform::Facebook,
        "tiktok" => ChatPlatform::Tiktok,
        "instagram" => ChatPlatform::Instagram,
        _ => ChatPlatform::Custom,
    }
}

/// `setSettings({...current, studioChat: on})`.
fn write_studio_chat(studio: Arc<AppStudio>, runtime: &tokio::runtime::Handle, on: bool) {
    // Detach the Tokio task; the settings write continues on the runtime.
    drop(runtime.spawn(async move {
        if let Err(error) = studio
            .update_studio_settings(|settings| settings.set("studioChat", json!(on)))
            .await
        {
            eprintln!("[videorc-app] Chat in Studio: {}", error.message);
        }
    }));
}

/// The main window's toast for something the streamer just did.
fn press_toast(id: &str, toast: ToastData, cx: &mut App) {
    let Some(notices) = cx.try_global::<Notices>().map(|shared| shared.0.clone()) else {
        return;
    };
    notices.update(cx, |hub, cx| hub.press_toast(id.to_string(), toast, cx));
}

fn dismiss_toast(id: &str, cx: &mut App) {
    let Some(notices) = cx.try_global::<Notices>().map(|shared| shared.0.clone()) else {
        return;
    };
    notices.update(cx, |_, cx| cx.emit(Delivery::Dismiss(id.to_string())));
}

/// Open link: the same check and words as the Stream Manager's.
fn open_chat_link(href: &str, cx: &mut App) {
    match openable_chat_link(href) {
        Some(safe) => crate::app::menus::open_url_or_capture(&safe, cx),
        None => press_toast(
            "chat-open-link-failed",
            ToastData::new(ToastKind::Error, link_copy::OPEN_FAILED)
                .description(link_copy::OPEN_FAILED_NEXT),
            cx,
        ),
    }
}

pub struct ChatSection {
    studio: Arc<AppStudio>,
    runtime: tokio::runtime::Handle,
    gate: Gate,
    /// The chat while the section shows; an empty one while it doesn't, so
    /// that a message costs a closed section nothing ([`Self::set_gate`]
    /// reads it again).
    chat: LiveChat,
    highlight: ChatHighlight,
    /// `overlays.layout.get`, then its pushes.
    overlay_layout: Option<Value>,
    notice: Option<String>,
    body: StudioChatBody,
    /// The rows the list holds, oldest first.
    rows: Rc<Vec<ChatRowView>>,
    list: ListState,
    delivery: DeliveryCursor,
    unread: usize,
    incomplete: bool,
    /// The streamer's own scroll brought the newest row into view (the list
    /// follows it again from its next layout).
    at_end: bool,
    /// A look after the scroll is on its way.
    recheck: bool,
    /// The list's one tab stop: ↑ ↓ Home End move, C copies, Enter and
    /// Space press the active row.
    focus: FocusHandle,
    active: Option<String>,
    avatars: Rc<HashMap<String, Picture>>,
}

impl ChatSection {
    pub fn new(
        studio: Arc<AppStudio>,
        runtime: tokio::runtime::Handle,
        mut snapshot: watch::Receiver<StudioSnapshot>,
        mut live_chat: watch::Receiver<LiveChat>,
        cx: &mut Context<Self>,
    ) -> Self {
        let gate = Gate::of(&snapshot.borrow());
        let chat = if gate.shows {
            live_chat.borrow_and_update().clone()
        } else {
            LiveChat::default()
        };
        cx.spawn(async move |this, cx| {
            while snapshot.changed().await.is_ok() {
                let gate = Gate::of(&snapshot.borrow_and_update());
                if this
                    .update(cx, |section, cx| section.set_gate(gate, cx))
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        cx.spawn(async move |this, cx| {
            while live_chat.changed().await.is_ok() {
                let alive = this.update(cx, |section, cx| {
                    if section.gate.shows {
                        let chat = live_chat.borrow_and_update().clone();
                        section.apply_chat(chat, cx);
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        })
        .detach();
        #[cfg(debug_assertions)]
        {
            let mut smoke_highlight = studio.smoke_chat_highlight();
            cx.spawn(async move |this, cx| {
                while smoke_highlight.changed().await.is_ok() {
                    let seed = smoke_highlight.borrow_and_update().clone();
                    if this
                        .update(cx, |section, cx| section.apply_smoke_highlight(seed, cx))
                        .is_err()
                    {
                        break;
                    }
                }
            })
            .detach();
        }
        let mut events = studio.backend().subscribe();
        cx.spawn(async move |this, cx| {
            loop {
                let event = match events.recv().await {
                    Ok(event) => event,
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(skipped)) => {
                        BackendEvent::ClientLagged { skipped }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                };
                // Only what `on_event` reads hops to the UI thread.
                if !crate::app::backend_events::wants(&event, &EVENTS) {
                    continue;
                }
                if this
                    .update(cx, |section, cx| section.on_event(event, cx))
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        let list = ListState::new(0, ListAlignment::Top, px(OVERDRAW_PX));
        list.set_follow_mode(FollowMode::Tail);
        // The list holds its own state while it calls this: only the
        // section's flags change here.
        let scrolled = cx.weak_entity();
        list.set_scroll_handler(move |event, _, cx| {
            let at_end = event.is_following_tail || event.visible_range.end >= event.count;
            let _ = scrolled.update(cx, |section, cx| section.scrolled(at_end, cx));
        });
        let delivery = chat.delivery.cursor();
        let mut section = Self {
            studio,
            runtime,
            gate,
            chat,
            highlight: ChatHighlight::default(),
            overlay_layout: None,
            notice: None,
            body: StudioChatBody::NoChat(copy::NO_CHAT),
            rows: Rc::new(Vec::new()),
            list,
            delivery,
            unread: 0,
            incomplete: false,
            at_end: true,
            recheck: false,
            focus: cx.focus_handle().tab_stop(true),
            active: None,
            avatars: Rc::new(HashMap::new()),
        };
        section.read_backend(cx);
        if section.gate.shows {
            section.rebuild(cx);
        }
        section
    }

    fn set_gate(&mut self, gate: Gate, cx: &mut Context<Self>) {
        if gate == self.gate {
            return;
        }
        let opens = gate.shows && !self.gate.shows;
        self.gate = gate;
        if opens {
            // It appears following the newest message, with nothing unread.
            self.list.set_follow_mode(FollowMode::Tail);
            self.unread = 0;
            self.incomplete = false;
            self.at_end = true;
            self.chat = self.studio.live_chat_now();
            self.delivery = self.chat.delivery.cursor();
            self.rebuild(cx);
        } else if !gate.shows {
            self.active = None;
            self.chat = LiveChat::default();
        }
        cx.notify();
    }

    /// The list is on the newest message: following it, or scrolled back to
    /// its end (it follows again from the next layout).
    fn following(&self) -> bool {
        self.at_end || self.list.is_following_tail() || self.list.is_scrolled_to_end() == Some(true)
    }

    /// The streamer's own scroll (wheel, touch, the scrollbar). The list is
    /// mid-event: nothing here may touch it.
    fn scrolled(&mut self, at_end: bool, cx: &mut Context<Self>) {
        if self.at_end != at_end {
            self.at_end = at_end;
            if at_end {
                self.unread = 0;
                self.incomplete = false;
            }
            cx.notify();
        }
        if !at_end && !self.recheck {
            self.recheck = true;
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(SCROLL_SETTLE).await;
                let _ = this.update(cx, |section, cx| {
                    section.recheck = false;
                    cx.notify();
                });
            })
            .detach();
        }
    }

    /// The chat changed while the section shows.
    fn apply_chat(&mut self, chat: LiveChat, cx: &mut Context<Self>) {
        let progress = chat.delivery.progress(Some(self.delivery));
        self.delivery = chat.delivery.cursor();
        self.chat = chat;
        if progress.reset {
            // A new livestream (or a clear): it follows from the start.
            self.list.set_follow_mode(FollowMode::Tail);
            self.active = None;
        }
        let following = progress.reset || self.following();
        if following && !self.list.is_following_tail() {
            // Scrolled back to the end: the new row is followed too.
            self.list.set_follow_mode(FollowMode::Tail);
        }
        self.at_end = following;
        if following {
            self.unread = 0;
            self.incomplete = false;
        } else {
            self.unread = self.unread.saturating_add(progress.count);
            self.incomplete |= progress.incomplete;
        }
        self.rebuild(cx);
        cx.notify();
    }

    fn on_event(&mut self, event: BackendEvent, cx: &mut Context<Self>) {
        match event {
            BackendEvent::Untyped { event, payload } => match event.as_str() {
                driver::STATUS_EVENT => {
                    if let Ok(state) = serde_json::from_value::<CommentHighlightState>(payload) {
                        self.highlight.status(state);
                        self.refresh_rows(cx);
                    }
                }
                OVERLAY_LAYOUT_EVENT => self.overlay_layout = Some(payload),
                _ => {}
            },
            // A new connection, or events it missed: read the card and the
            // placement again.
            BackendEvent::Ready(_)
            | BackendEvent::EventsLagged(_)
            | BackendEvent::ClientLagged { .. } => self.read_backend(cx),
            _ => {}
        }
    }

    /// `comments.highlight.status` and `overlays.layout.get`.
    fn read_backend(&mut self, cx: &mut Context<Self>) {
        let studio = self.studio.clone();
        let job = self.runtime.spawn(async move {
            let status = driver::read_status(&**studio.backend()).await;
            let layout = studio.overlay_layout().await.ok();
            (status, layout)
        });
        cx.spawn(async move |this, cx| {
            let Ok((status, layout)) = job.await else {
                return;
            };
            let _ = this.update(cx, |section, cx| {
                if layout.is_some() {
                    section.overlay_layout = layout;
                }
                if let Some(state) = status {
                    section.highlight.authoritative(state);
                    section.refresh_rows(cx);
                }
            });
        })
        .detach();
    }

    fn refresh_rows(&mut self, cx: &mut Context<Self>) {
        if self.gate.shows {
            self.rebuild(cx);
        }
        cx.notify();
    }

    #[cfg(debug_assertions)]
    fn apply_smoke_highlight(
        &mut self,
        seed: Option<videorc_app_core::studio::live_chat::SmokeChatHighlightSeed>,
        cx: &mut Context<Self>,
    ) {
        match seed {
            None => self.highlight = ChatHighlight::default(),
            Some(seed) => {
                self.highlight.state = seed.state.unwrap_or_default();
                self.highlight.applying_id = None;
                self.highlight.failure =
                    seed.failure
                        .map(|failure| videorc_app_core::chat::HighlightFailure {
                            message_id: failure.message_id,
                            reason: failure.reason,
                        });
            }
        }
        self.refresh_rows(cx);
    }

    /// The rows from the chat and the highlight. The list keeps every row
    /// it already measured: only the rows that came, went or changed move.
    fn rebuild(&mut self, cx: &mut Context<Self>) {
        let StudioChatView { notice, body, rows } =
            StudioChatView::new(&self.chat, self.highlight.input());
        {
            let old_ids: Vec<&str> = self.rows.iter().map(|row| row.id.as_str()).collect();
            let new_ids: Vec<&str> = rows.iter().map(|row| row.id.as_str()).collect();
            for splice in view::row_splices(&old_ids, &new_ids) {
                self.list.splice(splice.range, splice.count);
            }
            let before: HashMap<&str, &ChatRowView> =
                self.rows.iter().map(|row| (row.id.as_str(), row)).collect();
            for (index, row) in rows.iter().enumerate() {
                if before.get(row.id.as_str()).is_some_and(|old| *old != row) {
                    self.list.remeasure_items(index..index + 1);
                }
            }
        }
        if self
            .active
            .as_deref()
            .is_some_and(|id| !rows.iter().any(|row| row.id == id))
        {
            self.active = None;
        }
        let mut wanted: Vec<(String, bool)> = rows
            .iter()
            .filter_map(|row| row.avatar_url.clone())
            .filter(|url| !self.avatars.contains_key(url))
            .map(|url| (url, false))
            .collect();
        for row in &rows {
            for (url, as_gif) in chat_media::media_urls(&row.pieces, &row.gifs) {
                if !self.avatars.contains_key(&url)
                    && !wanted.iter().any(|(existing, _)| existing == &url)
                {
                    wanted.push((url, as_gif));
                }
            }
        }
        if self.avatars.len() + wanted.len() > AVATAR_CACHE {
            let keep: std::collections::HashSet<String> = rows
                .iter()
                .flat_map(|row| {
                    row.avatar_url.iter().cloned().chain(
                        chat_media::media_urls(&row.pieces, &row.gifs)
                            .into_iter()
                            .map(|(url, _)| url),
                    )
                })
                .collect();
            // Evicted pictures leave GPUI's image cache too: dropped from
            // the map alone, each stayed decoded for the life of the app.
            let avatars = Rc::make_mut(&mut self.avatars);
            let evicted: Vec<String> = avatars
                .keys()
                .filter(|url| !keep.contains(*url))
                .cloned()
                .collect();
            for url in evicted {
                if let Some(picture) = avatars.remove(&url) {
                    picture.release(cx);
                }
            }
        }
        self.notice = notice;
        self.body = body;
        self.rows = Rc::new(rows);
        for (url, as_gif) in wanted {
            self.load_picture(url, as_gif, cx);
        }
    }

    /// `useCachedAvatar` / emote / GIF: the backend caches the picture, the
    /// route serves its bytes; the monogram or emote name stays when either
    /// refuses.
    fn load_picture(&mut self, url: String, as_gif: bool, cx: &mut Context<Self>) {
        if self.avatars.contains_key(&url) {
            return;
        }
        Rc::make_mut(&mut self.avatars).insert(url.clone(), Picture::Loading);
        let backend = self.studio.backend().clone();
        let remote = url.clone();
        let kind = chat_media::cache_kind_for_url(&remote, as_gif);
        let job = self.runtime.spawn(async move {
            let local = driver::cache_image_as(&*backend, &remote, kind).await?;
            let bytes = images::read_route(&local).await.ok()?;
            Some(chat_media::picture_from_bytes(bytes))
        });
        cx.spawn(async move |this, cx| {
            let picture = job.await.ok().flatten().unwrap_or(Picture::Failed);
            let _ = this.update(cx, |section, cx| {
                Rc::make_mut(&mut section.avatars).insert(url, picture);
                cx.notify();
            });
        })
        .detach();
    }

    /// The jump chip: back to the newest message, following it again.
    fn follow(&mut self, cx: &mut Context<Self>) {
        self.list.set_follow_mode(FollowMode::Tail);
        self.at_end = true;
        self.unread = 0;
        self.incomplete = false;
        cx.notify();
    }

    /// Hiding is cheap to undo, so it never asks: the section goes, and one
    /// toast says where it went, with Undo.
    fn hide(&mut self, cx: &mut Context<Self>) {
        if !self.gate.hydrated {
            return;
        }
        write_studio_chat(self.studio.clone(), &self.runtime, false);
        let studio = self.studio.clone();
        let runtime = self.runtime.clone();
        let mut toast = ToastData::new(ToastKind::Info, copy::HIDDEN)
            .description(copy::HIDDEN_WHERE)
            .action(copy::UNDO, move |_, cx| {
                write_studio_chat(studio.clone(), &runtime, true);
                dismiss_toast(copy::HIDDEN_TOAST_ID, cx);
            });
        // Undo is a moment's offer, not a state still true: it goes on its
        // own (`TOAST_WITH_DESCRIPTION_MS`).
        toast.timeout = Some(Some(videorc_app_core::notices::WITH_DESCRIPTION));
        press_toast(copy::HIDDEN_TOAST_ID, toast, cx);
    }

    /// What a link's right-click menu runs here. The viewer's card is the
    /// Stream Manager's, so About and Same person open it there.
    fn link_callbacks(cx: &Context<Self>) -> LinkMenuCallbacks {
        let marks = cx.weak_entity();
        LinkMenuCallbacks {
            on_open_link: Rc::new(|href, _, cx| open_chat_link(&href, cx)),
            on_copy: Rc::new(|text, _, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(text));
            }),
            on_person: Rc::new(|target, start_in_link, _, cx| {
                stream_manager::show_person(target, start_in_link, cx);
            }),
            on_mark_as_bot: Rc::new(move |target, _, cx| {
                let _ = marks.update(cx, |section, cx| section.mark_as_bot(target, cx));
            }),
        }
    }

    fn mark_as_bot(&mut self, target: PersonCardTarget, cx: &mut Context<Self>) {
        let backend = self.studio.backend().clone();
        let runtime = self.runtime.clone();
        let name = target.name.clone();
        let job = runtime.spawn({
            let backend = backend.clone();
            async move { bot::mark(&backend, &target).await }
        });
        cx.spawn(async move |this, cx| {
            let Ok(result) = job.await else {
                return;
            };
            let _ = this.update(cx, |section, cx| match result {
                Ok(None) => press_toast(bot::TOAST_ID, bot::not_remembered_toast(&name), cx),
                Ok(Some(person_id)) => {
                    let id = bot::marked_toast_id(&person_id);
                    let undo_id = id.to_string();
                    let toast = bot::marked_toast(&name, move |_, cx| {
                        let backend = backend.clone();
                        let person_id = person_id.clone();
                        runtime.spawn(async move { bot::unmark(&backend, &person_id).await });
                        dismiss_toast(&undo_id, cx);
                    });
                    press_toast(&id, toast, cx);
                }
                Err(error) => {
                    if let Some(command) = bot::failed(&error) {
                        section.studio.post_press_answers(vec![command]);
                    }
                }
            });
        })
        .detach();
    }

    /// A click on a row: it becomes the active one, and a row that can go
    /// on stream goes on (or comes off).
    fn click_row(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.active = Some(id.to_string());
        window.focus(&self.focus, cx);
        self.press(id, cx);
        cx.notify();
    }

    /// `toggleCommentHighlight` for the row `id`.
    fn press(&mut self, id: &str, cx: &mut Context<Self>) {
        if !self.rows.iter().any(|row| row.id == id && row.pressable()) {
            return;
        }
        let Some(message) = self.chat.message(id).cloned() else {
            return;
        };
        let snapshot = self.studio.snapshot();
        let room_open = talk_show_room_in(&self.studio.cloud_now()).open;
        let canvas = driver::highlight_canvas(
            &snapshot.settings.capture_doc,
            room_open,
            self.overlay_layout.as_ref(),
        );
        let click = match self.highlight.click(
            &message,
            self.chat.session_id.as_deref(),
            &canvas,
            // Studio has no corner pick; the Stream Manager's snap writes
            // the rects. Anchor is the backend fallback (P195).
            "bottom-left",
        ) {
            Ok(click) => click,
            Err(mark) => {
                self.expire_later(mark, cx);
                self.read_backend(cx);
                self.refresh_rows(cx);
                return;
            }
        };
        self.refresh_rows(cx);
        let backend = self.studio.backend().clone();
        let sent = click.clone();
        let job = self.runtime.spawn(async move {
            let outcome = driver::send(&*backend, &sent).await;
            // A failure reads the card again: it stays where the backend
            // says it is.
            let status = if outcome.is_err() {
                driver::read_status(&*backend).await
            } else {
                None
            };
            (outcome, status)
        });
        cx.spawn(async move |this, cx| {
            let Ok((outcome, status)) = job.await else {
                return;
            };
            let _ = this.update(cx, |section, cx| {
                if let Some(mark) =
                    section
                        .highlight
                        .settle(click.intent, &click.message_id, outcome)
                {
                    section.expire_later(mark, cx);
                }
                if let Some(state) = status {
                    section.highlight.authoritative(state);
                }
                section.refresh_rows(cx);
            });
        })
        .detach();
    }

    /// A failure's reason leaves its row after five seconds.
    fn expire_later(&self, mark: u64, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(FAILURE_SHOWN_FOR).await;
            let _ = this.update(cx, |section, cx| {
                if section.highlight.expire_failure(mark) {
                    section.refresh_rows(cx);
                }
            });
        })
        .detach();
    }

    /// One tab stop for the list (`chatRowKeyCommand`): ↑ ↓ Home End move
    /// the active row, C copies "Name: message", Enter and Space are the
    /// row's own click.
    fn keys(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if !self.focus.is_focused(window) {
            return;
        }
        let modifiers = event.keystroke.modifiers;
        let Some(key) = view::row_key(
            &event.keystroke.key,
            modifiers.shift,
            modifiers.platform || modifiers.control,
            modifiers.alt,
        ) else {
            return;
        };
        let rows = self.rows.clone();
        let index = self
            .active
            .as_deref()
            .and_then(|id| rows.iter().position(|row| row.id == id));
        match key {
            RowKey::Move(step) => {
                let Some(next) = view::row_after_move(rows.len(), index, step) else {
                    return;
                };
                self.active = Some(rows[next].id.clone());
                // The streamer's own move: it stops following unless it
                // lands on the newest row.
                let newest = next + 1 == rows.len();
                if !newest {
                    self.list.pause_following_tail();
                }
                self.at_end = newest;
                self.list.scroll_to_reveal_item(next);
            }
            RowKey::Copy => {
                let Some(row) = index.and_then(|index| rows.get(index)) else {
                    return;
                };
                cx.write_to_clipboard(ClipboardItem::new_string(row.copy.clone()));
            }
            RowKey::Press => {
                let Some(row) = index.and_then(|index| rows.get(index)) else {
                    return;
                };
                let id = row.id.clone();
                self.press(&id, cx);
            }
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn messages(
        &mut self,
        empty_text: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let following = self.following();
        if following {
            // Back on the newest message (the streamer's own scroll, or the
            // keys): nothing is unread any more.
            self.unread = 0;
            self.incomplete = false;
        }
        let show_jump = !following && !self.rows.is_empty();
        let jump_ink = hsla(theme::resolve(None, window, cx).secondary_foreground);
        let (jump_label, jump_name) = view::jump_chip(self.unread, self.incomplete);
        let body: AnyElement = if self.rows.is_empty() {
            div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .child(Empty::new().description(empty_text))
                .into_any_element()
        } else {
            let rows = self.rows.clone();
            let avatars = self.avatars.clone();
            let section = cx.entity().downgrade();
            let on_click: OnRowClick = Rc::new(move |id, window, cx| {
                let _ = section.update(cx, |section, cx| section.click_row(id, window, cx));
            });
            let links = Self::link_callbacks(cx);
            // The keyboard's ring only: a click selects without one.
            let active = view::row_focus_ring(
                self.focus.is_focused(window),
                window.last_input_was_keyboard(),
                true,
            )
            .then(|| self.active.clone())
            .flatten();
            list(self.list.clone(), move |index, window, cx| {
                let t = theme::resolve(None, window, cx);
                match rows.get(index) {
                    Some(row) => chat_row(
                        row,
                        index,
                        active.as_deref(),
                        &avatars,
                        &on_click,
                        &links,
                        t,
                    ),
                    None => div().into_any_element(),
                }
            })
            .size_full()
            .into_any_element()
        };
        div()
            .id("studio-chat-list")
            .relative()
            .flex()
            .flex_col()
            .child(
                div()
                    .id("studio-chat-messages")
                    .role(Role::List)
                    .h(px(LIST_HEIGHT_PX))
                    .w_full()
                    .track_focus(&self.focus)
                    .tab_index(0)
                    .on_key_down(cx.listener(Self::keys))
                    .aria_label(copy::LIST)
                    .child(body),
            )
            .children(show_jump.then(|| {
                div()
                    .absolute()
                    .bottom(px(8.))
                    .left_0()
                    .right_0()
                    .flex()
                    .justify_center()
                    .child(
                        Button::new("studio-chat-jump")
                            .label(jump_label)
                            .variant(ButtonVariant::Secondary)
                            .size(ButtonSize::Xs)
                            .accessibility_label(jump_name)
                            .child(icon(IconName::ArrowDown, JUMP_ICON_PX, jump_ink))
                            .on_click(cx.listener(|section, _, _, cx| section.follow(cx))),
                    )
            }))
            .into_any_element()
    }
}

impl Render for ChatSection {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.gate.shows {
            return div().id("studio-chat").into_any_element();
        }
        let t = theme::resolve(None, window, cx);
        let muted = hsla(t.muted_foreground);
        let ghost_ink = hsla(t.foreground);
        // The full chat is the Stream Manager's; this is its door.
        let open = Button::new("studio-chat-open-stream-manager")
            .variant(ButtonVariant::Outline)
            .label(copy::OPEN_STREAM_MANAGER)
            .accessibility_label(copy::OPEN_STREAM_MANAGER)
            .on_click(|_, _, cx| crate::screens::stream_manager::window::show(cx));
        // P189: the chip reads the live keymap for the action the
        // `comments-window` chord runs (`studio-chat.tsx:111`,
        // `shortcutAccelerator('comments-window')`), so it cannot drift from
        // the binding.
        let open = div()
            .id("studio-chat-open-stream-manager-tip")
            .tooltip(tooltip_with_action(
                copy::OPEN_STREAM_MANAGER,
                &crate::app::menus::ToggleStreamManager,
            ))
            .child(open);
        let hide = Button::new("studio-chat-hide")
            .variant(ButtonVariant::Ghost)
            .size(ButtonSize::IconXs)
            .accessibility_label(copy::HIDE)
            .tooltip(copy::HIDE)
            .child(icon(IconName::X, 16., ghost_ink))
            .on_click(cx.listener(|section, _, _, cx| section.hide(cx)));
        // No "Chat" title (plan 235 D3): the rows are plainly chat, and the
        // list names itself.
        let notice = self.notice.clone().map(|notice| {
            div()
                .type_scale(text::META)
                .text_color(muted)
                .child(static_text_with_id("studio-chat-notice", notice))
        });
        let body = match self.body.clone() {
            StudioChatBody::NoChat(words) => div()
                .type_scale(text::META)
                .text_color(muted)
                .child(static_text_with_id("studio-chat-no-chat", words))
                .into_any_element(),
            StudioChatBody::List { empty_text } => self.messages(empty_text, window, cx),
        };
        PanelSection::new("studio-chat")
            .action(open)
            .action(hide)
            .children(notice)
            .child(body)
            .into_any_element()
    }
}

/// A click on the row with this message id.
type OnRowClick = Rc<dyn Fn(&str, &mut Window, &mut App)>;

/// `StudioChatRow`: one message, a button when it can go on stream.
fn chat_row(
    row: &ChatRowView,
    index: usize,
    active: Option<&str>,
    avatars: &HashMap<String, Picture>,
    on_click: &OnRowClick,
    links: &LinkMenuCallbacks,
    t: &'static Theme,
) -> AnyElement {
    let foreground = hsla(t.foreground);
    let muted = hsla(t.muted_foreground);
    let live = row.phase == videorc_app_core::chat::RowPhase::Live;
    let tint = row.tint;
    let (line, runs) = view::row_line(row);
    let highlights: Vec<_> = runs
        .into_iter()
        .map(|(range, style)| (range, run_style(style, t)))
        .collect();

    let picture = row
        .avatar_url
        .as_ref()
        .and_then(|url| avatars.get(url).and_then(Picture::ready));
    // `Avatar size="sm"` with the monogram behind the picture.
    let avatar = match picture {
        Some(image) => Avatar::new(row.initials.clone()).sm().image(image),
        None => Avatar::new(row.initials.clone()).sm(),
    }
    .mt(px(1.));

    let person = row.person.as_ref().map(PersonCardTarget::of);
    let link_menu = with_link_menu(&row.id, person.as_ref(), links.clone());

    // Author + notice as styled text; emotes/GIFs as pictures (P198).
    let body = if row.pieces.iter().any(|piece| {
        matches!(
            piece,
            videorc_app_core::stream_manager::rows::Piece::Emote { .. }
        )
    }) || !row.gifs.is_empty()
    {
        let mut header = row.author.clone();
        let mut header_runs = vec![(0..header.len(), RunStyle::Author)];
        if let Some(sentence) = &row.notice_sentence {
            header.push(' ');
            let start = header.len();
            header.push_str(sentence);
            header_runs.push((start..header.len(), RunStyle::Notice));
        }
        header_runs.retain(|(range, _)| !range.is_empty());
        let header_highlights: Vec<_> = header_runs
            .into_iter()
            .map(|(range, style)| (range, run_style(style, t)))
            .collect();
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .gap(px(2.))
            .child(
                div()
                    .text_size(px(ROW_TEXT_PX))
                    .line_height(px(ROW_LINE_PX))
                    .text_color(foreground)
                    .child(StyledText::new(header).with_highlights(header_highlights)),
            )
            .child(
                div()
                    .text_color(foreground)
                    .child(chat_media::message_body_observed(
                        &row.pieces,
                        &row.gifs,
                        avatars,
                        ROW_TEXT_PX,
                        64.,
                        BodyExtras {
                            link_menu: Some(&link_menu),
                            ..BodyExtras::default()
                        },
                    )),
            )
            .children(problem_line(row, index, muted))
    } else if row.has_link() {
        // The same line as below, word by word, so each link is its own
        // element with its menu and its address.
        let mut lead = chat_media::lead_words(&format!("{} ", row.author), ROW_TEXT_PX, |word| {
            word.font_weight(FontWeight::SEMIBOLD)
        });
        if let Some(sentence) = &row.notice_sentence {
            lead.extend(chat_media::lead_words(
                &format!("{sentence} "),
                ROW_TEXT_PX,
                |word| word.italic().text_color(muted),
            ));
        }
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .gap(px(2.))
            .child(
                div()
                    .text_color(foreground)
                    .child(chat_media::message_body_observed(
                        &row.pieces,
                        &row.gifs,
                        avatars,
                        ROW_TEXT_PX,
                        64.,
                        BodyExtras {
                            lead,
                            link_menu: Some(&link_menu),
                            ..BodyExtras::default()
                        },
                    )),
            )
            .children(problem_line(row, index, muted))
    } else {
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .gap(px(2.))
            .child(
                div()
                    .text_size(px(ROW_TEXT_PX))
                    .line_height(px(ROW_LINE_PX))
                    .text_color(foreground)
                    .child(StyledText::new(line).with_highlights(highlights)),
            )
            .children(problem_line(row, index, muted))
    };
    let words = body;

    // `ArrivalChip` (`arrival-chip.tsx:39-48`): an outline tag led by its
    // kind's monochrome icon at the badge's `svg:size-3`.
    let arrival = row.arrival.as_ref().map(|chip| {
        div()
            .id(("studio-chat-arrival", index))
            .flex_none()
            .tooltip(tooltip(chip.hint.clone()))
            .child(
                Badge::new(chip.label.clone())
                    .variant(BadgeVariant::Outline)
                    .icon(icon(arrival_icon(chip.kind), ARRIVAL_ICON_PX, muted)),
            )
    });
    let chips = row.chips.iter().map(|(label, chip)| {
        Badge::new(*label).variant(match chip {
            StatusChip::Neutral => BadgeVariant::Default,
            StatusChip::OnStream => BadgeVariant::Success,
            StatusChip::Destructive => BadgeVariant::Destructive,
        })
    });
    let trailing = div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(4.))
        .children(
            row.amount
                .clone()
                .map(|amount| Badge::new(amount).variant(BadgeVariant::Warning)),
        )
        .children(arrival)
        .children(chips)
        // The platform mark closes the row (plan 165): decorative, its words
        // are in the row's name.
        .child({
            let platform = chat_platform(&row.platform);
            // `ChatPlatformIcon weight="fill"`: the filled mark.
            icon(platform.icon().filled(), MARK_PX, platform.tint_hsla(t))
        });

    let focused = active == Some(row.id.as_str());
    let pressable = row.pressable();
    let id = row.id.clone();
    let on_click = on_click.clone();
    let mut plate = div()
        // By message, not by place: once the list is full every new message
        // moves the places, and an open link menu would lose its row.
        .id(SharedString::from(format!("studio-chat-row-{}", row.id)))
        .debug_selector(|| "studio-chat-row".into())
        .role(if pressable {
            Role::Button
        } else {
            Role::ListItem
        })
        .w_full()
        .min_w_0()
        .flex()
        .items_start()
        .gap(px(8.))
        .px(px(8.))
        .py(px(4.))
        .rounded(px(radius::ROW))
        .border_1()
        .border_color(gpui::transparent_black())
        .aria_label(row.name.clone())
        .when(pressable, |plate| {
            plate
                .aria_description(row.description.clone())
                .aria_toggled(if live { Toggled::True } else { Toggled::False })
        })
        .child(avatar)
        .child(words)
        .child(trailing);
    // One background per row: on stream, then paid, then member. On stream
    // is the kit's muted fill with no edge (owner fix list, 2026-12-17).
    plate = if live {
        plate.bg(hsla(t.muted))
    } else {
        match tint {
            Some(RowTint::Paid) => plate
                .bg(hsla(with_alpha(t.warning, 0.10)))
                .border_color(hsla(with_alpha(t.warning, 0.30))),
            // A member's plate, with the member hue only as its 2px edge.
            Some(RowTint::Member) => plate.relative().bg(hsla(t.chrome_row_member_top)).child(
                div()
                    .absolute()
                    .left_0()
                    .top_0()
                    .bottom_0()
                    .w(px(2.))
                    .rounded_full()
                    .bg(hsla(t.member)),
            ),
            None => plate,
        }
    };
    if pressable {
        let accent = hsla(t.accent);
        plate = plate
            .cursor_pointer()
            .when(!live && tint.is_none(), |plate| {
                plate.hover(move |style| style.bg(accent))
            });
    }
    if focused {
        plate = plate.shadow(vec![focus_ring(t)]);
    }
    let plate = plate.on_click(move |_, window, cx| {
        on_click(&id, window, cx);
    });
    div().w_full().pb(px(2.)).child(plate).into_any_element()
}

/// P199: why the highlight failed, under the row.
fn problem_line(row: &ChatRowView, index: usize, muted: gpui::Hsla) -> Option<AnyElement> {
    row.problem.clone().map(|problem| {
        div()
            .type_scale(text::META)
            .text_color(muted)
            .child(static_text_with_id(
                ("studio-chat-row-problem", index),
                problem,
            ))
            .into_any_element()
    })
}

/// How a run of the row's line reads.
fn run_style(style: RunStyle, t: &Theme) -> HighlightStyle {
    let muted = hsla(t.muted_foreground);
    match style {
        RunStyle::Author => HighlightStyle {
            font_weight: Some(FontWeight::SEMIBOLD),
            ..HighlightStyle::default()
        },
        RunStyle::Notice => HighlightStyle {
            color: Some(muted),
            font_style: Some(FontStyle::Italic),
            ..HighlightStyle::default()
        },
        RunStyle::Deleted => HighlightStyle {
            color: Some(muted),
            strikethrough: Some(StrikethroughStyle {
                thickness: px(1.),
                color: Some(muted),
            }),
            ..HighlightStyle::default()
        },
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use gpui::{Modifiers, MouseButton, Render, TestAppContext, VisualTestContext, point};
    use videorc_app_core::chat::highlight::RowHighlight;
    use videorc_app_core::chat::model::LiveChatMessage;

    use super::*;

    type Calls = Rc<RefCell<Vec<String>>>;

    /// One live row at the inspector's width, what it runs written down.
    struct OneRow {
        row: ChatRowView,
        on_click: OnRowClick,
        links: LinkMenuCallbacks,
    }

    impl Render for OneRow {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let t = theme::resolve(None, window, cx);
            div().w(px(288.)).h(px(300.)).child(chat_row(
                &self.row,
                0,
                None,
                &HashMap::new(),
                &self.on_click,
                &self.links,
                t,
            ))
        }
    }

    fn mount<'a>(
        cx: &'a mut TestAppContext,
        author_id: Option<&str>,
        words: &str,
    ) -> (Calls, &'a mut VisualTestContext) {
        cx.update(videorc_kit::init);
        let calls = Calls::default();
        let note = |name: &'static str| {
            let calls = calls.clone();
            move |what: &str| calls.borrow_mut().push(format!("{name} {what}"))
        };
        let (click, open, copy) = (note("click"), note("open"), note("copy"));
        let (person, bot) = (note("person"), note("bot"));
        let message = LiveChatMessage {
            id: "m1".into(),
            platform: "twitch".into(),
            author_id: author_id.map(str::to_string),
            author_name: "Ada".into(),
            message_text: words.into(),
            event_type: "message".into(),
            ..LiveChatMessage::default()
        };
        let page = OneRow {
            row: ChatRowView::new(&message, RowHighlight::default(), true),
            on_click: Rc::new(move |id, _, _| click(id)),
            links: LinkMenuCallbacks {
                on_open_link: Rc::new(move |href, _, _| open(&href)),
                on_copy: Rc::new(move |text, _, _, _| copy(&text)),
                on_person: Rc::new(move |target, same, _, _| {
                    let what = if same { "same as" } else { "about" };
                    person(&format!("{what} {}", target.name));
                }),
                on_mark_as_bot: Rc::new(move |target, _, _| bot(&target.name)),
            },
        };
        let (_, window) = cx.add_window_view(|_, _| page);
        window.run_until_parked();
        (calls, window)
    }

    fn right_click(window: &mut VisualTestContext, at: gpui::Point<gpui::Pixels>) {
        window.simulate_mouse_down(at, MouseButton::Right, Modifiers::none());
        window.run_until_parked();
    }

    /// What each row of the link's menu does, from the top by keyboard, and
    /// that one more step down is the first row again.
    fn keyboard_walk(calls: &Calls, window: &mut VisualTestContext, rows: usize) -> Vec<String> {
        let link = window.debug_bounds("chat-link-1").expect("the link");
        (1..=rows + 1)
            .map(|downs| {
                right_click(window, link.center());
                window.simulate_keystrokes(&format!("{}enter", "down ".repeat(downs)));
                window.run_until_parked();
                let done = calls.borrow_mut().split_off(0);
                assert_eq!(done.len(), 1, "one row, one action: {done:?}");
                done[0].clone()
            })
            .collect()
    }

    #[gpui::test]
    fn a_links_menu_is_the_stream_managers(cx: &mut TestAppContext) {
        let (calls, window) = mount(cx, Some("ada-1"), "see videorc.com");
        assert_eq!(
            keyboard_walk(&calls, window, 5),
            [
                "open https://videorc.com",
                "copy https://videorc.com",
                "person about Ada",
                "person same as Ada",
                "bot Ada",
                "open https://videorc.com",
            ]
        );
    }

    #[gpui::test]
    fn a_link_with_no_viewer_behind_it_has_the_links_part_alone(cx: &mut TestAppContext) {
        let (calls, window) = mount(cx, None, "see videorc.com");
        assert_eq!(
            keyboard_walk(&calls, window, 2),
            [
                "open https://videorc.com",
                "copy https://videorc.com",
                "open https://videorc.com",
            ]
        );
    }

    #[gpui::test]
    fn a_click_on_a_link_is_the_rows_and_its_menus_is_not(cx: &mut TestAppContext) {
        let (calls, window) = mount(cx, Some("ada-1"), "see videorc.com");
        let link = window.debug_bounds("chat-link-1").expect("the link");
        window.simulate_click(link.center(), Modifiers::none());
        assert_eq!(calls.borrow_mut().split_off(0), ["click m1"]);
        right_click(window, link.center());
        let menu = window.debug_bounds("menu-scroll").expect("the menu");
        window.simulate_click(
            point(menu.center().x, menu.bottom() - px(16.)),
            Modifiers::none(),
        );
        window.run_until_parked();
        assert_eq!(calls.borrow_mut().split_off(0), ["bot Ada"]);
        // Beside the link there is no menu, as before.
        right_click(window, point(link.left() - px(10.), link.center().y));
        window.simulate_keystrokes("down enter");
        window.run_until_parked();
        assert!(calls.borrow().is_empty());
    }

    /// The name and the words stay one line that wraps, as without a link.
    #[gpui::test]
    fn a_row_with_a_link_is_as_tall_as_one_without(cx: &mut TestAppContext) {
        let plain = {
            let (_, window) = mount(cx, None, "see videorc-com");
            window.debug_bounds("studio-chat-row").expect("the row")
        };
        let (_, window) = mount(cx, None, "see videorc.com");
        let linked = window.debug_bounds("studio-chat-row").expect("the row");
        assert_eq!(linked.size, plain.size);
    }

    #[gpui::test]
    fn a_long_link_wraps_inside_the_row(cx: &mut TestAppContext) {
        let words = "see https://example.com/a/very/long/path/without/any/spaces/at/all/to/break";
        let (_, window) = mount(cx, None, words);
        let link = window.debug_bounds("chat-link-1").expect("the link");
        assert!(link.right() <= px(288.), "{link:?}");
        assert!(link.size.height >= px(2. * ROW_LINE_PX), "{link:?}");
    }
}
