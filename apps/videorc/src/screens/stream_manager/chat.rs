//! The chat pane (P957–P982): filters, empty states, live rows and send.
//! A row's click (and its ⋯ Highlight) puts the message on stream or takes
//! it off through `chat::highlight_driver`, as the Studio's chat does; the
//! corner pick writes the highlight's place into the overlay layout
//! (Electron's `snapHighlightToAnchor`).

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    AnyElement, App, AppContext, ClipboardItem, Context, Entity, FocusHandle, Focusable,
    FollowMode, IntoElement, KeyBinding, ListAlignment, ListState, ScrollHandle, SharedString,
    Subscription, Task, Window, actions, div, list, prelude::*, px,
};
use serde_json::{Value, json};
use tokio::sync::watch;
use videorc_app_core::chat::LiveChat;
use videorc_app_core::chat::highlight::FAILURE_SHOWN_FOR;
use videorc_app_core::chat::highlight_driver::{self as driver, ChatHighlight};
use videorc_app_core::chat::images;
use videorc_app_core::chat::model::CommentHighlightState;
use videorc_app_core::chat::model::{LiveChatMessage, LiveChatProviderState};
use videorc_app_core::chat::store::DeliveryCursor;
use videorc_app_core::chat::view::{self, platform_label};
use videorc_app_core::client::BackendEvent;
use videorc_app_core::editor::inspector::{
    overlay_snap_rect, with_overlay_rect, with_overlay_switches,
};
use videorc_app_core::livestream::chat_commands::{
    ChatCommandReplyFailed, ChatCommandsSummary, failure_key, reply_failed_line,
};
use videorc_app_core::stream_manager::buddy::{CommentMarks, row_mark};
use videorc_app_core::stream_manager::completions::{
    BannerCommandAction, BannerRef, CompletionRow, ComposerCommand, DEFAULT_CLIP_SECONDS,
    EDIT_CHAT_COMMANDS, MARKER_LABEL_MAX_CHARS, SoundCommandAction, SoundRef,
    chat_command_post_notice, classify_composer_draft, clip_duration_words,
    composer_completions_for, marker_time, mode_tag,
};
use videorc_app_core::stream_manager::copy::{CHAT_MESSAGES, CHAT_ON_STREAM, CHAT_PANE};
use videorc_app_core::stream_manager::links::openable_chat_link;
use videorc_app_core::stream_manager::pane::{
    self, ChatFilter, ChatRowMove, chat_pane_messages, filter_platforms,
};
use videorc_app_core::stream_manager::removal::{
    self, ModerationOperation, OutcomeKind, latest_by_message, removal_outcome_toast,
    remove_from_chat_available,
};
use videorc_app_core::stream_manager::send::{
    CommentsSendOperation, chat_draft_max_chars, destination_badges, destination_notes,
    draft_length, pending_send_operation, pick_label, picked_send_providers,
    reconcile_send_operation, retry_plan, send_failures, target_platforms, validate_chat_draft,
    writable_providers,
};
use videorc_app_core::studio::StudioBackend;
use videorc_app_core::studio::families;
use videorc_app_core::studio::screen_privacy_press::ScreenPrivacyPress;
use videorc_app_core::studio::screen_views::talk_show_room_in;
use videorc_app_core::user_error::{Failure, REMOVE_THE_MESSAGE, toast_user_error};
use videorc_kit::tabular_nums::TabularNums;
use videorc_kit::theme::TypeScale as _;
use videorc_kit::{
    badge::{Badge, BadgeVariant},
    button::{Button, ButtonSize, ButtonVariant},
    command::{CommandItem, CommandList, InputEvent},
    dropdown_menu::{DropdownMenu, Menu, MenuItem},
    empty::Empty,
    icon::{IconName, icon},
    input::{Input, InputState},
    label::static_text_with_id,
    platform_glyph::PlatformMark,
    popover::popup_surface,
    shortcut_keys::ShortcutKeys,
    switch::Switch,
    theme::{self, hsla},
    toast::{ToastData, ToastKind, Toaster},
    toggle_group::{ToggleGroup, ToggleItem},
    tooltip::tooltip,
};

use super::SharedStudio;
use super::layout::{Tier, Unseen, full_labels};
use super::person_card::PersonCardTarget;
use super::rows::{
    OnCopy, OnHighlight, OnMarkAsBot, OnOpenLink, OnPerson, OnRemove, OnReply, OnSelectRow,
    RowCallbacks, chat_row,
};
use crate::screens::chat_media::{self, Picture};

/// How many emote/GIF pictures to keep for the visible chat.
const MEDIA_CACHE: usize = 512;

const UNDO: &str = "Undo";

/// `overlays.layout`: the backend's placement as it changes.
const OVERLAY_LAYOUT_EVENT: &str = "overlays.layout";
/// The untyped events `ChatPane::on_event` reads (with the connection's
/// news): the loop hops to the UI thread for these only. `main.rs` adds
/// them to the client's filter too, or the backend never sends them.
pub const ON_EVENT_NAMES: [&str; 6] = [
    driver::STATUS_EVENT,
    OVERLAY_LAYOUT_EVENT,
    "session.marker.created",
    "cloud.marker.created",
    "session.marker.changed",
    "session.marker.voice.status",
];

/// The highlight card's corner (`CommentHighlightAnchor`), bottom left by
/// default (the backend's and Electron's default).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HighlightAnchor {
    TopLeft,
    TopRight,
    #[default]
    BottomLeft,
    BottomRight,
}

impl HighlightAnchor {
    pub const ALL: [Self; 4] = [
        Self::TopLeft,
        Self::TopRight,
        Self::BottomLeft,
        Self::BottomRight,
    ];

    /// The wire's word, which is also the overlay snap's.
    pub fn id(self) -> &'static str {
        match self {
            Self::TopLeft => "top-left",
            Self::TopRight => "top-right",
            Self::BottomLeft => "bottom-left",
            Self::BottomRight => "bottom-right",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::TopLeft => "Top left",
            Self::TopRight => "Top right",
            Self::BottomLeft => "Bottom left",
            Self::BottomRight => "Bottom right",
        }
    }

    /// `normalizeCommentHighlightAnchor`: an unknown word is the default.
    pub fn parse(value: Option<&str>) -> Self {
        Self::ALL
            .into_iter()
            .find(|anchor| Some(anchor.id()) == value)
            .unwrap_or_default()
    }
}

/// `chat-pane.tsx`'s composer placeholders.
const COMPOSER_PLACEHOLDER: &str = "Message, /marker [title] or /clip…";
const COMPOSER_PLACEHOLDER_LOCAL: &str = "/marker [title], /clip · Local commands";

actions!(
    videorc_chat_composer,
    [
        AcceptComposerCompletion,
        ComposerCompletionPrev,
        ComposerCompletionNext
    ]
);
actions!(
    chat_list,
    [
        ChatSelectPrev,
        ChatSelectNext,
        ChatSelectFirst,
        ChatSelectLast,
        ChatHighlightRow,
        ChatReplyRow,
        ChatCopyRow,
        ChatRemoveRow,
        ChatFocusComposer
    ]
);

/// Key context set on the chat message list while focused (P966).
pub const CHAT_LIST_CONTEXT: &str = "ChatList";

/// Binds keyboard shortcuts for the focused chat message list (P966).
pub fn bind_list_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("up", ChatSelectPrev, Some(CHAT_LIST_CONTEXT)),
        KeyBinding::new("down", ChatSelectNext, Some(CHAT_LIST_CONTEXT)),
        KeyBinding::new("home", ChatSelectFirst, Some(CHAT_LIST_CONTEXT)),
        KeyBinding::new("end", ChatSelectLast, Some(CHAT_LIST_CONTEXT)),
        KeyBinding::new("enter", ChatHighlightRow, Some(CHAT_LIST_CONTEXT)),
        KeyBinding::new("space", ChatHighlightRow, Some(CHAT_LIST_CONTEXT)),
        KeyBinding::new("h", ChatHighlightRow, Some(CHAT_LIST_CONTEXT)),
        KeyBinding::new("r", ChatReplyRow, Some(CHAT_LIST_CONTEXT)),
        KeyBinding::new("c", ChatCopyRow, Some(CHAT_LIST_CONTEXT)),
        KeyBinding::new("backspace", ChatRemoveRow, Some(CHAT_LIST_CONTEXT)),
        KeyBinding::new("delete", ChatRemoveRow, Some(CHAT_LIST_CONTEXT)),
        KeyBinding::new("/", ChatFocusComposer, Some(CHAT_LIST_CONTEXT)),
    ]);
}

/// Key context set on the composer wrapper only while the completion popup is
/// open. Paired with `Input` and bound after `app::tab_focus::init`, so `Tab`
/// accepts the selected completion instead of leaving the composer (#2725).
const COMPOSER_COMPLETIONS_CONTEXT: &str = "ChatComposerCompletions";
const COMPOSER_COMPLETIONS_INPUT_PREDICATE: &str = "ChatComposerCompletions > Input";

/// Tab accepts; Up and Down move the selection. Up/Down are bound rather
/// than read from the raw key: a key binding runs before any key listener,
/// so a field that claims Up/Down for itself would otherwise swallow them.
fn composer_bindings() -> Vec<KeyBinding> {
    vec![
        KeyBinding::new(
            "tab",
            AcceptComposerCompletion,
            Some(COMPOSER_COMPLETIONS_INPUT_PREDICATE),
        ),
        KeyBinding::new(
            "up",
            ComposerCompletionPrev,
            Some(COMPOSER_COMPLETIONS_INPUT_PREDICATE),
        ),
        KeyBinding::new(
            "down",
            ComposerCompletionNext,
            Some(COMPOSER_COMPLETIONS_INPUT_PREDICATE),
        ),
    ]
}

/// The completion row Up (`forward: false`) or Down moves to, wrapping
/// at both ends.
fn step_completion(index: usize, count: usize, forward: bool) -> usize {
    if count == 0 {
        return 0;
    }
    let index = index.min(count - 1);
    if forward {
        (index + 1) % count
    } else {
        (index + count - 1) % count
    }
}

/// The floating completion list's height cap: the room above the composer
/// (its top, less the 4 px gap and an 8 px window margin), at most the
/// list's own 384 px. The list floats over the chat rather than pushing it
/// out of a short window.
fn completion_popup_max_height(composer_top: gpui::Pixels) -> f32 {
    (f32::from(composer_top) - 12.).clamp(96., 384.)
}

/// Binds composer completion keys. Call once after `app::tab_focus::init`.
pub fn init_composer_keys(cx: &mut App) {
    cx.bind_keys(composer_bindings());
}

/// Electron `chat-pane.tsx`: with completions showing, Enter accepts the
/// selected completion only when the trimmed draft is not already that
/// completion (case-insensitive); otherwise Enter submits the draft.
fn should_accept_completion_on_enter(draft: &str, selected: &CompletionRow) -> bool {
    !draft.trim().eq_ignore_ascii_case(&selected.value)
}

fn completion_draft_value(row: &CompletionRow) -> Option<String> {
    if row.value == EDIT_CHAT_COMMANDS {
        return None;
    }
    if matches!(
        row.value.as_str(),
        "/marker" | "/banner" | "/sound" | "/sidekick" | "/buddy"
    ) {
        Some(format!("{} ", row.value))
    } else {
        Some(row.value.clone())
    }
}

/// Sidekick voice-marker listening status shown under the composer (P977).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MarkerVoiceStatus {
    pub state: String,
    pub message: Option<String>,
}

/// Offline and live marker / clip availability fed into the composer (P973, P977).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MarkerContextState {
    pub session_id: Option<String>,
    pub cloud_show_id: Option<String>,
    pub available: bool,
    pub clip_available: bool,
    pub clip_seconds: u32,
    pub voice: Option<MarkerVoiceStatus>,
}

impl Default for MarkerContextState {
    fn default() -> Self {
        Self {
            session_id: None,
            cloud_show_id: None,
            available: false,
            clip_available: false,
            clip_seconds: DEFAULT_CLIP_SECONDS,
            voice: None,
        }
    }
}

/// The most recently saved marker, offered for one-click "Undo" (P978).
#[derive(Debug, Clone, PartialEq, Eq)]
struct SavedMarker {
    id: String,
    session_id: Option<String>,
    cloud_show_id: Option<String>,
}

/// The chat pane: filter bar, rows, empty body and composer.
pub struct ChatPane {
    studio: SharedStudio,
    runtime: tokio::runtime::Handle,
    filter: ChatFilter,
    /// Destinations + message platforms (≥2 draws the platform chips).
    platforms: Vec<String>,
    /// Live chat providers (Remove from chat's scope check).
    providers: Vec<LiveChatProviderState>,
    messages: Vec<Arc<LiveChatMessage>>,
    mention_names: Vec<String>,
    live: bool,
    can_send: bool,
    /// Session removals (`liveChat.moderationOperation`).
    operations: Vec<ModerationOperation>,
    /// Message ids with Remove in flight (Undo toast or the RPC).
    requesting: Vec<String>,
    toaster: Entity<Toaster>,
    /// P962: the destinations whose chat only a sign-in brings.
    sign_in_rows: Vec<pane::SignInRow>,
    /// P958: live open question message ids fed from Sidekick (restored after History).
    live_question_messages: Vec<String>,
    /// The flags the rows mark (`CohostMarks`), from the Sidekick pane:
    /// Sidekick's, and Videorc's own spam check's with Sidekick off.
    flag_marks: Rc<CommentMarks>,
    /// P963: chat command replies that couldn't go out in this session.
    command_failures: Vec<ChatCommandReplyFailed>,
    /// P963: failure keys dismissed by the streamer in this session.
    dismissed_failures: HashSet<String>,
    /// P966: roving keyboard focus handle + active message id for `#chat-messages`.
    list_focus: FocusHandle,
    active_id: Option<String>,
    search: Entity<InputState>,
    draft: Entity<InputState>,
    chat_on_stream: bool,
    /// Show the composer chrome whenever not in history (live or local commands, P973).
    composer: bool,
    sending: bool,
    /// Local command (/marker, /clip, /banner, /sound, /sidekick, !cmd) in flight.
    local_pending: bool,
    /// Clear the draft on the next render (after a successful send).
    clear_draft: bool,
    /// Replace the draft on the next render (after picking a completion).
    pending_draft: Option<String>,
    /// Selected row in the composer completion list.
    completion_index: usize,
    /// Esc dismissed the completion list until the next edit.
    completion_dismissed: bool,
    /// The completion list's scroll, kept across renders so a redraw does
    /// not snap it back to the top.
    completion_scroll: ScrollHandle,
    /// Where the composer was last painted: the floating completion list
    /// stands on its top edge.
    composer_bounds: Rc<Cell<Option<gpui::Bounds<gpui::Pixels>>>>,
    /// Marker and clip availability + voice-marker status (P973, P977).
    marker_context: MarkerContextState,
    /// Banners known to the window for `/banner` commands and completions.
    banners: Vec<BannerRef>,
    /// Sounds known to the window for `/sound` commands and completions.
    sounds: Vec<SoundRef>,
    /// Configured chat commands (`!go`, …) from Studio's store (P976).
    chat_commands: Option<ChatCommandsSummary>,
    /// Result or error notice below the composer (P978).
    notice: Option<String>,
    /// Most recent marker available for "Undo" (P978).
    saved_marker: Option<SavedMarker>,
    /// True while the composer holds a Sidekick draft prefill (P979).
    is_sidekick_draft: bool,
    /// Latest outbound chat send operation for "Sending…" (P982) and Retry (P980).
    send_operation: Option<CommentsSendOperation>,
    /// Last submitted chat message and destination pick for Retry (P980).
    last_send: Option<(String, Option<Vec<String>>)>,
    /// Monotonic client send id for `pending_send_operation`.
    send_seq: u64,
    /// Follow the newest message (Electron's pinned follow).
    following: bool,
    /// The composer's `To:` pick (provider ids); `None` = every writable
    /// destination.
    picked: Option<Vec<String>>,
    /// Whether the composer's placeholder is the writable one (`Message,
    /// /marker [title] or /clip…`) or the local-commands one.
    placeholder_writable: Option<bool>,
    /// Frames left to keep a following list at its newest message while the
    /// rows lay out (a window opened onto chat that is already there).
    settle_scroll: u8,
    /// A past session's transcript is on screen (Library ⋯ → Open in Stream
    /// Manager): the live chat waits until Back to live.
    history: bool,
    /// An isolated smoke owns this window until explicitly leaving its view.
    smoke_snapshot_override: bool,
    unread: usize,
    incomplete: bool,
    /// Whether the Chat pane is visible in the current tier (for tab unseen badge, P954).
    pane_visible: bool,
    pane_unseen: Unseen,
    delivery_cursor: DeliveryCursor,
    /// The rows, in GPUI's variable-height `list`: only the rows on screen
    /// are laid out and painted, as Electron's virtualized pane is
    /// (`@tanstack/react-virtual`). A plain scroll laid out every row each
    /// frame: 2,000 messages took about 210 ms a frame (#2786 item 4).
    list: ListState,
    /// The rows the list was last told about, in order.
    list_rows: Vec<Arc<LiveChatMessage>>,
    /// The click in flight, the backend's card and a failure's reason.
    highlight: ChatHighlight,
    /// Clicks sent and not answered yet (`comments-window-command-trace`).
    pending: usize,
    session_id: Option<String>,
    /// `overlays.layout`, once read: the card's rects.
    overlay_layout: Option<Value>,
    anchor: HighlightAnchor,
    /// Avatars, affiliation badges, emotes and GIFs, keyed by remote URL.
    pictures: Rc<HashMap<String, Picture>>,
    painted_images: super::image_proof::PaintedImages,
    /// Person card opener hosted by the Stream Manager window (P1006).
    on_person: OnPerson,
    _search: Subscription,
    _draft: Subscription,
    /// What the pane listens to. It ends with the pane: detached, each
    /// opening of the window left its listeners behind, reading every
    /// backend event until one they wanted came.
    _follows: [Task<()>; 4],
}

impl ChatPane {
    #[allow(
        clippy::too_many_arguments,
        reason = "Explicit screen assembly inputs keep independent view state and callbacks visible"
    )]
    pub fn new(
        studio: SharedStudio,
        runtime: tokio::runtime::Handle,
        mut live_chat: watch::Receiver<LiveChat>,
        mut moderation: watch::Receiver<Vec<ModerationOperation>>,
        toaster: Entity<Toaster>,
        live: bool,
        on_person: OnPerson,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let search =
            cx.new(|cx| InputState::new(window, cx).placeholder(pane::copy::SEARCH_PLACEHOLDER));
        let draft =
            cx.new(|cx| InputState::new(window, cx).placeholder(COMPOSER_PLACEHOLDER_LOCAL));
        let search_sub = cx.subscribe(&search, |this, state, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                this.filter.search = state.read(cx).value().to_string();
                cx.notify();
            }
        });
        let draft_sub = cx.subscribe(&draft, |this, state, event: &InputEvent, cx| match event {
            InputEvent::Change => {
                this.completion_index = 0;
                this.completion_dismissed = false;
                this.completion_scroll.scroll_to_item(0);
                if state.read(cx).value().trim().is_empty() {
                    this.is_sidekick_draft = false;
                }
                cx.notify();
            }
            InputEvent::PressEnter { .. } => {
                let draft = state.read(cx).value().to_string();
                let completions = this.current_completions(&draft);
                if let Some(row) = completions
                    .get(this.completion_index)
                    .filter(|row| should_accept_completion_on_enter(&draft, row))
                {
                    this.apply_completion(row, cx);
                } else {
                    this.submit_draft(cx);
                }
            }
            _ => {}
        });
        let seed = live_chat.borrow().clone();
        let (messages, platforms, mention_names, can_send) = view_from_chat(&seed);
        let sign_in_rows = pane::chat_sign_in_rows(&seed.providers);
        let delivery_cursor = seed.delivery.cursor();
        let session_id = seed.session_id.clone();
        // Electron's pane: a chat with a session is live, on air or not.
        let live = live || session_id.is_some();
        // A window opened onto chat that's already there opens on its newest
        // message, once the rows have laid out (`apply_live_chat` settles the
        // same way for later updates).
        let settle_scroll = if messages.is_empty() { 0 } else { 3 };
        let operations = moderation.borrow().clone();
        let mut chat_commands_rx = studio.chat_commands();
        let initial_commands = chat_commands_rx.borrow().clone();
        let chat_commands = initial_commands.summary();
        let command_failures = initial_commands.failures;
        let list_focus = cx.focus_handle().tab_stop(true);
        let mut events = studio.backend().subscribe();
        let follow_events = cx.spawn(async move |this, cx| {
            loop {
                let event = match events.recv().await {
                    Ok(event) => event,
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(skipped)) => {
                        BackendEvent::ClientLagged { skipped }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                };
                // Only what `on_event` reads hops to the UI thread.
                if !crate::app::backend_events::wants(&event, &ON_EVENT_NAMES) {
                    continue;
                }
                if this
                    .update(cx, |pane, cx| pane.on_event(event, cx))
                    .is_err()
                {
                    break;
                }
            }
        });
        let follow_commands = cx.spawn(async move |this, cx| {
            while chat_commands_rx.changed().await.is_ok() {
                let store = chat_commands_rx.borrow().clone();
                let summary = store.summary();
                let failures = store.failures;
                let alive = this.update(cx, |pane, cx| {
                    pane.chat_commands = summary;
                    pane.command_failures = failures;
                    cx.notify();
                });
                if alive.is_err() {
                    break;
                }
            }
        });
        let follow_chat = cx.spawn(async move |this, cx| {
            loop {
                if live_chat.changed().await.is_err() {
                    break;
                }
                let chat = live_chat.borrow().clone();
                let alive = this.update(cx, |pane, cx| {
                    if !pane.history && !pane.smoke_snapshot_override {
                        pane.apply_live_chat(&chat, cx);
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        });
        let follow_operations = cx.spawn(async move |this, cx| {
            loop {
                if moderation.changed().await.is_err() {
                    break;
                }
                let operations = moderation.borrow().clone();
                let alive = this.update(cx, |pane, cx| {
                    pane.operations = operations;
                    cx.notify();
                });
                if alive.is_err() {
                    break;
                }
            }
        });
        cx.on_release(|pane, cx| pane.drop_all_pictures(cx))
            .detach();
        let mut pane = Self {
            studio,
            runtime,
            filter: ChatFilter::default(),
            platforms,
            providers: seed.providers.clone(),
            messages,
            mention_names,
            live,
            can_send,
            operations,
            requesting: Vec::new(),
            toaster,
            sign_in_rows,
            live_question_messages: Vec::new(),
            flag_marks: Rc::new(CommentMarks::default()),
            command_failures,
            dismissed_failures: HashSet::new(),
            list_focus,
            active_id: None,
            search,
            draft,
            chat_on_stream: false,
            // P973: mount composer whenever not in history (live or local commands).
            composer: true,
            sending: false,
            local_pending: false,
            clear_draft: false,
            pending_draft: None,
            completion_index: 0,
            completion_dismissed: false,
            completion_scroll: ScrollHandle::new(),
            composer_bounds: Rc::new(Cell::new(None)),
            marker_context: MarkerContextState::default(),
            banners: Vec::new(),
            sounds: Vec::new(),
            chat_commands,
            notice: None,
            saved_marker: None,
            is_sidekick_draft: false,
            send_operation: None,
            last_send: None,
            send_seq: 0,
            following: true,
            picked: None,
            placeholder_writable: None,
            history: false,
            smoke_snapshot_override: false,
            settle_scroll,
            unread: 0,
            incomplete: false,
            pane_visible: true,
            pane_unseen: Unseen::default(),
            delivery_cursor,
            list: chat_list(cx),
            list_rows: Vec::new(),
            highlight: ChatHighlight::default(),
            pending: 0,
            session_id,
            overlay_layout: None,
            anchor: HighlightAnchor::default(),
            pictures: Rc::new(HashMap::new()),
            painted_images: super::image_proof::PaintedImages::for_smoke(),
            on_person,
            _search: search_sub,
            _draft: draft_sub,
            _follows: [
                follow_events,
                follow_commands,
                follow_chat,
                follow_operations,
            ],
        };
        pane.read_backend(cx);
        pane
    }

    fn on_event(&mut self, event: BackendEvent, cx: &mut Context<Self>) {
        match event {
            BackendEvent::Untyped { event, payload } => match event.as_str() {
                driver::STATUS_EVENT => {
                    if let Ok(state) = serde_json::from_value::<CommentHighlightState>(payload) {
                        self.highlight.status(state);
                        cx.notify();
                    }
                }
                OVERLAY_LAYOUT_EVENT => {
                    self.chat_on_stream = pane::chat_show_on_stream(&payload);
                    self.overlay_layout = Some(payload);
                    cx.notify();
                }
                "session.marker.created" | "cloud.marker.created" => {
                    if payload.get("source").and_then(Value::as_str) == Some("voice") {
                        self.note_created_marker(&payload);
                        cx.notify();
                    }
                }
                "session.marker.changed" => {
                    if payload.get("deleted").and_then(Value::as_bool) == Some(true)
                        && let Some(id) = payload.get("markerId").and_then(Value::as_str)
                        && self.saved_marker.as_ref().is_some_and(|m| m.id == id)
                    {
                        self.saved_marker = None;
                        cx.notify();
                    }
                }
                "session.marker.voice.status" => {
                    if let Some(state) = payload.get("state").and_then(Value::as_str) {
                        let message = payload
                            .get("message")
                            .and_then(Value::as_str)
                            .filter(|s| !s.is_empty())
                            .map(str::to_owned);
                        self.marker_context.voice = Some(MarkerVoiceStatus {
                            state: state.to_string(),
                            message,
                        });
                        cx.notify();
                    }
                }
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
            let _ = this.update(cx, |pane, cx| {
                if let Some(layout) = layout {
                    pane.chat_on_stream = pane::chat_show_on_stream(&layout);
                    pane.overlay_layout = Some(layout);
                }
                if let Some(state) = status {
                    pane.highlight.authoritative(state);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// `toggleCommentHighlight` for the message `id`: on stream, or off
    /// when it is the one on stream. False when no shown row is `id` or it
    /// can't go on stream.
    pub fn press_highlight(&mut self, id: &str, cx: &mut Context<Self>) -> bool {
        self.highlight_row(id, None, cx)
    }

    /// A milestone welcome's card on stream (plan 225 B6): the person's
    /// milestone card for its arrival row, never the message text. It only
    /// ever sets. False when that row isn't shown or can't go on stream.
    pub fn press_milestone(
        &mut self,
        milestone: videorc_app_core::stream_manager::buddy::CohostUtteranceMilestone,
        cx: &mut Context<Self>,
    ) -> bool {
        let id = milestone.message_id.clone();
        self.highlight_row(&id, Some(milestone), cx)
    }

    fn highlight_row(
        &mut self,
        id: &str,
        milestone: Option<videorc_app_core::stream_manager::buddy::CohostUtteranceMilestone>,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(message) = self
            .messages
            .iter()
            .find(|message| message.id == id)
            .cloned()
        else {
            return false;
        };
        let presentation = videorc_app_core::chat::highlight::presentation(
            id,
            &self.highlight.state,
            self.highlight.applying_id.as_deref(),
            self.highlight.failure.as_ref(),
        );
        if !videorc_app_core::stream_manager::rows::ManagerRow::new(
            &message,
            presentation,
            self.live,
            &self.mention_names,
        )
        .row
        .highlightable
        {
            return false;
        }
        let snapshot = self.studio.snapshot();
        let room_open = talk_show_room_in(&self.studio.cloud_now()).open;
        let canvas = driver::highlight_canvas(
            &snapshot.settings.capture_doc,
            room_open,
            self.overlay_layout.as_ref(),
        );
        let clicked = match milestone {
            Some(milestone) => {
                let mut card = serde_json::json!({
                    "name": milestone.name,
                    "label": milestone.label,
                    "platform": milestone.platform,
                });
                if let Some(url) = milestone.avatar_url.filter(|url| !url.is_empty()) {
                    card["avatarUrl"] = serde_json::Value::String(url);
                }
                self.highlight.click_milestone(
                    &message,
                    self.session_id.as_deref(),
                    &canvas,
                    self.anchor.id(),
                    card,
                )
            }
            None => self.highlight.click(
                &message,
                self.session_id.as_deref(),
                &canvas,
                self.anchor.id(),
            ),
        };
        let click = match clicked {
            Ok(click) => click,
            Err(mark) => {
                self.expire_later(mark, cx);
                self.read_backend(cx);
                cx.notify();
                return true;
            }
        };
        self.pending += 1;
        cx.notify();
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
            let answer = job.await;
            let _ = this.update(cx, |pane, cx| {
                pane.pending = pane.pending.saturating_sub(1);
                if let Ok((outcome, status)) = answer {
                    if let Some(mark) =
                        pane.highlight
                            .settle(click.intent, &click.message_id, outcome)
                    {
                        pane.expire_later(mark, cx);
                    }
                    if let Some(state) = status {
                        pane.highlight.authoritative(state);
                    }
                }
                cx.notify();
            });
        })
        .detach();
        true
    }

    /// A failure's reason leaves its row after five seconds.
    fn expire_later(&self, mark: u64, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(FAILURE_SHOWN_FOR).await;
            let _ = this.update(cx, |pane, cx| {
                if pane.highlight.expire_failure(mark) {
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn anchor(&self) -> HighlightAnchor {
        self.anchor
    }

    /// The status bar's corner pick: the card's rects at that corner, on
    /// both orientations, written to the overlay layout (a live card moves
    /// with it, as the backend redraws from the layout).
    pub fn pick_anchor(&mut self, anchor: HighlightAnchor, cx: &mut Context<Self>) {
        self.anchor = anchor;
        let mut layout = self.overlay_layout.clone().unwrap_or_else(|| json!({}));
        for vertical in [false, true] {
            let rect = overlay_snap_rect("highlight", vertical, anchor.id());
            layout = with_overlay_rect(&layout, "highlight", vertical, rect);
        }
        self.overlay_layout = Some(layout.clone());
        cx.notify();
        let studio = self.studio.clone();
        let job = self
            .runtime
            .spawn(async move { studio.set_overlay_layout(layout).await });
        cx.spawn(async move |this, cx| {
            if let Ok(Some(saved)) = job.await {
                let _ = this.update(cx, |pane, _| pane.overlay_layout = Some(saved));
            }
        })
        .detach();
    }

    /// Same rendering path as a published chat, with isolated fixture ownership.
    pub fn smoke_push_snapshot(
        &mut self,
        fixture: &videorc_app_core::smoke::comments::SnapshotFixture,
        cx: &mut Context<Self>,
    ) {
        self.smoke_snapshot_override = true;
        self.history = fixture.history;
        self.following = true;
        self.apply_live_chat(&fixture.chat(), cx);
        self.unread = fixture.unread;
        cx.notify();
    }

    /// `comments-window-reader-state`: the rows' words and each shown row's
    /// highlight phase and reason, as Electron's reader reads its window.
    pub fn smoke_reader_state(&self) -> Value {
        let shown = chat_pane_messages(&self.messages, &self.filter, &self.mention_names);
        let mut text = String::new();
        let mut phases = serde_json::Map::new();
        let mut reasons = serde_json::Map::new();
        let mut row_images = Vec::new();
        for message in shown {
            row_images.push(self.painted_images.row(&message.id));
            let presentation = videorc_app_core::chat::highlight::presentation(
                &message.id,
                &self.highlight.state,
                self.highlight.applying_id.as_deref(),
                self.highlight.failure.as_ref(),
            );
            let row = videorc_app_core::stream_manager::rows::ManagerRow::new(
                message,
                presentation.clone(),
                self.live,
                &self.mention_names,
            );
            // Electron's reader reads the window's innerText, where an emote
            // is a picture: the name, then the words without the emotes.
            text.push_str(&row.row.author);
            text.push('\n');
            for piece in &row.pieces {
                match piece {
                    videorc_app_core::stream_manager::rows::Piece::Text(words) => {
                        text.push_str(words)
                    }
                    videorc_app_core::stream_manager::rows::Piece::Link(link) => {
                        text.push_str(&link.text)
                    }
                    videorc_app_core::stream_manager::rows::Piece::Emote { .. } => {}
                }
            }
            text.push('\n');
            phases.insert(message.id.clone(), json!(presentation.phase.as_str()));
            if let Some(reason) = presentation.reason {
                reasons.insert(message.id.clone(), json!(reason));
            }
        }
        if let Some(notice) = self.notice.as_deref() {
            text.push_str(notice);
            text.push('\n');
        }
        if let Some(voice) = self.marker_context.voice.as_ref()
            && self.marker_context.available
        {
            if voice.state == "starting" {
                text.push_str("Sidekick is connecting to hear marker commands…\n");
            } else if let Some(msg) = voice.message.as_deref() {
                text.push_str(msg);
                text.push('\n');
            }
        }
        json!({
            "text": text,
            "rowImages": row_images,
            "highlightPhases": phases,
            "highlightReasons": reasons,
            "highlightAnchor": self.anchor.id(),
            "composerCount": u8::from(self.composer),
        })
    }

    /// `comments-window-submit-message`: submits text through the composer's
    /// real command/chat path (`smoke:buddy-act`, `smoke:session-markers`).
    pub fn smoke_submit_message(&mut self, text: &str, cx: &mut Context<Self>) -> bool {
        if !self.composer {
            return false;
        }
        self.submit_text(text.to_string(), cx)
    }

    /// Currently highlighted message id, for Activity's "On stream" tab dot (P954).
    pub fn highlighted_message_id(&self) -> Option<&str> {
        (self.highlight.state.phase == videorc_app_core::chat::model::CommentHighlightPhase::Live)
            .then_some(self.highlight.state.message_id.as_deref())
            .flatten()
    }

    /// Tracks Chat's visibility for its below-Wide tab unseen badge (P954).
    pub fn set_pane_visible(&mut self, visible: bool) {
        self.pane_visible = visible;
        if visible {
            self.pane_unseen = Unseen::default();
        }
    }

    pub fn pane_unseen(&self) -> Unseen {
        self.pane_unseen
    }

    pub fn set_marker_context(&mut self, next: MarkerContextState, cx: &mut Context<Self>) {
        #[cfg(debug_assertions)]
        if self.smoke_snapshot_override {
            return;
        }
        // Preserve voice status updated via backend events if caller didn't override it.
        let merged = MarkerContextState {
            voice: next.voice.or_else(|| self.marker_context.voice.clone()),
            ..next
        };
        if self.marker_context != merged {
            self.marker_context = merged;
            cx.notify();
        }
    }

    pub fn set_banners_and_sounds(
        &mut self,
        banners: Vec<BannerRef>,
        sounds: Vec<SoundRef>,
        cx: &mut Context<Self>,
    ) {
        if self.banners != banners || self.sounds != sounds {
            self.banners = banners;
            self.sounds = sounds;
            cx.notify();
        }
    }

    #[cfg(debug_assertions)]
    pub(super) fn parity_seed(
        &mut self,
        clear: bool,
        composer: Option<&serde_json::Map<String, Value>>,
        tab_unseen: Option<&serde_json::Map<String, Value>>,
        cx: &mut Context<Self>,
    ) {
        if clear {
            self.smoke_snapshot_override = false;
            self.clear_draft = true;
            self.pending_draft = None;
            self.is_sidekick_draft = false;
            self.notice = None;
            self.saved_marker = None;
            self.send_operation = None;
            self.last_send = None;
            self.sending = false;
            self.local_pending = false;
            self.completion_dismissed = false;
            self.completion_index = 0;
            self.marker_context.voice = None;
            self.pane_unseen = Unseen::default();
            self.providers = self.studio.live_chat_now().providers;
            self.chat_commands = self.studio.chat_commands_now().summary();
        }
        if let Some(unseen) = tab_unseen
            .and_then(|u| u.get("chat"))
            .and_then(Value::as_object)
        {
            self.pane_unseen = Unseen {
                count: unseen.get("count").and_then(Value::as_u64).unwrap_or(0) as usize,
                incomplete: unseen
                    .get("incomplete")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
            };
        }
        if let Some(cfg) = composer {
            self.smoke_snapshot_override = true;
            self.composer = true;
            if let Some(list) = cfg.get("writableProviders").and_then(Value::as_array) {
                self.providers = list
                    .iter()
                    .filter_map(Value::as_str)
                    .enumerate()
                    .map(|(i, platform)| LiveChatProviderState {
                        id: format!("seed-dest-{i}-{platform}"),
                        platform: platform.to_string(),
                        account_label: Some(format!("{platform}_streamer")),
                        state: "connected".to_string(),
                        write: "ready".to_string(),
                        ..LiveChatProviderState::default()
                    })
                    .collect();
                self.can_send = !self.providers.is_empty();
            }
            if let Some(avail) = cfg.get("markerAvailable").and_then(Value::as_bool) {
                self.marker_context.available = avail;
                self.marker_context.session_id = avail.then(|| "seed-session-1".to_string());
            }
            if let Some(draft) = cfg.get("draft").and_then(Value::as_str) {
                self.clear_draft = false;
                self.pending_draft = Some(draft.to_string());
                self.completion_dismissed = false;
            }
            if let Some(is_draft) = cfg.get("sidekickDraft").and_then(Value::as_bool) {
                self.is_sidekick_draft = is_draft;
            }
            if let Some(voice) = cfg.get("voiceStatus").and_then(Value::as_object) {
                self.marker_context.voice = Some(MarkerVoiceStatus {
                    state: voice
                        .get("state")
                        .and_then(Value::as_str)
                        .unwrap_or("starting")
                        .to_string(),
                    message: voice
                        .get("message")
                        .and_then(Value::as_str)
                        .map(str::to_owned),
                });
            }
            if let Some(notice) = cfg.get("notice").and_then(Value::as_str) {
                self.notice = Some(notice.to_string());
            }
            if cfg.get("savedMarker").and_then(Value::as_bool) == Some(true) {
                self.saved_marker = Some(SavedMarker {
                    id: "seed-marker-1".to_string(),
                    session_id: Some("seed-session-1".to_string()),
                    cloud_show_id: None,
                });
            }
            if let Some(cmds) = cfg.get("chatCommands").and_then(Value::as_array) {
                use videorc_app_core::livestream::chat_commands::{
                    ChatCommandSummary, ChatCommandsSummary,
                };
                self.chat_commands = Some(ChatCommandsSummary {
                    commands: cmds
                        .iter()
                        .filter_map(|row| {
                            Some(ChatCommandSummary {
                                name: row.get("name")?.as_str()?.to_string(),
                                description: row
                                    .get("description")
                                    .and_then(Value::as_str)
                                    .unwrap_or("")
                                    .to_string(),
                            })
                        })
                        .collect(),
                    list_enabled: true,
                });
            }
            let sending_text = cfg.get("sendingText").and_then(Value::as_str);
            let failed = cfg.get("failedSend").and_then(Value::as_object);
            if sending_text.is_some() || failed.is_some() {
                use videorc_app_core::stream_manager::send::DestinationDelivery;
                let mut destinations = Vec::new();
                if let Some(f) = failed {
                    let platform = f
                        .get("platform")
                        .and_then(Value::as_str)
                        .unwrap_or("youtube");
                    let reason = f
                        .get("reason")
                        .and_then(Value::as_str)
                        .unwrap_or("Chat disconnected");
                    let restore = f
                        .get("restoreDraft")
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                    destinations.push(DestinationDelivery {
                        destination_id: format!("seed-dest-failed-{platform}"),
                        platform: platform.to_string(),
                        phase: "failed".to_string(),
                        provider_message_id: None,
                        reason: Some(reason.to_string()),
                    });
                    if !restore {
                        destinations.push(DestinationDelivery {
                            destination_id: "seed-dest-ok-twitch".to_string(),
                            platform: "twitch".to_string(),
                            phase: "sent".to_string(),
                            provider_message_id: Some("msg-ok".to_string()),
                            reason: None,
                        });
                    }
                    self.last_send = Some(("Hello stream!".to_string(), None));
                }
                self.send_operation = Some(CommentsSendOperation {
                    id: "seed-send-1".to_string(),
                    session_id: "seed-session-1".to_string(),
                    text: sending_text.unwrap_or("Hello stream!").to_string(),
                    phase: if sending_text.is_some() {
                        "sending".to_string()
                    } else {
                        "partial".to_string()
                    },
                    destinations,
                    created_at: "2026-11-30T16:00:00Z".to_string(),
                    updated_at: "2026-11-30T16:00:00Z".to_string(),
                });
            }
        }
        cx.notify();
    }

    /// `comments-window-command-trace`: the clicks still in flight.
    pub fn smoke_command_trace(&self) -> Value {
        json!({ "pendingCount": self.pending })
    }

    fn apply_live_chat(&mut self, chat: &LiveChat, cx: &mut Context<Self>) {
        let (messages, platforms, mention_names, can_send) = view_from_chat(chat);
        let session_changed = self.session_id != chat.session_id;
        self.messages = messages;
        self.platforms = platforms;
        self.providers = chat.providers.clone();
        self.mention_names = mention_names;
        self.can_send = can_send;
        self.sign_in_rows = pane::chat_sign_in_rows(&chat.providers);
        self.session_id = chat.session_id.clone();
        // Electron's chat pane: `live = !inHistory && Boolean(snapshot.sessionId)`:
        // a chat with a session is live (composer, highlights, row actions,
        // times on hover), whether or not the stream is on air.
        self.live = !self.history && self.session_id.is_some();
        // P973: composer mounts whenever not in history (live or local commands).
        self.composer = !self.history;
        if session_changed {
            self.requesting.clear();
            self.dismissed_failures.clear();
            self.send_operation = None;
            self.last_send = None;
        }
        let tab_progress = chat.delivery.progress(Some(self.delivery_cursor));
        let filter = &self.filter;
        let mention_names = &self.mention_names;
        let current_messages = &self.messages;
        let list_progress = chat
            .delivery
            .progress_where(Some(self.delivery_cursor), |id| {
                current_messages
                    .iter()
                    .rev()
                    .find(|m| m.id == id)
                    .is_some_and(|m| filter.shows(m, mention_names))
            });
        self.delivery_cursor = chat.delivery.cursor();
        if tab_progress.reset {
            self.pane_unseen = Unseen::default();
        } else if !self.pane_visible {
            self.pane_unseen.count = self.pane_unseen.count.saturating_add(tab_progress.count);
            if tab_progress.incomplete {
                self.pane_unseen.incomplete = true;
            }
        }
        if list_progress.reset || self.following {
            self.unread = 0;
            self.incomplete = false;
            if self.following {
                self.list.set_follow_mode(FollowMode::Tail);
                // Before the list's first layout the rows have no heights
                // yet: hold the newest again on the next frames, once they
                // are laid out (Electron opens on the newest message).
                self.settle_scroll = 2;
            }
        } else {
            self.unread = self.unread.saturating_add(list_progress.count);
            if list_progress.incomplete {
                self.incomplete = true;
            }
        }
        self.warm_media(cx);
        cx.notify();
    }

    /// Release every cached picture when the Stream Manager chat pane drops so
    /// decoded `RenderImage` textures leave the GPU atlas.
    fn drop_all_pictures(&mut self, cx: &mut App) {
        for (_, picture) in Rc::make_mut(&mut self.pictures).drain() {
            picture.release(cx);
        }
    }

    /// Cache images drawn by the chat rows, newest first, strictly capped at
    /// `MEDIA_CACHE`. Evicted entries release their GPU textures through
    /// `Picture::release` (`chat_media::release_render_image` for decoded
    /// pictures, `release_image` for cached ones; both deferred).
    fn warm_media(&mut self, cx: &mut Context<Self>) {
        let mut wanted: Vec<(String, bool)> = Vec::new();
        for message in self.messages.iter().rev() {
            let row = videorc_app_core::stream_manager::rows::ManagerRow::new(
                message,
                videorc_app_core::chat::highlight::RowHighlight::default(),
                self.live,
                &self.mention_names,
            );
            wanted.extend(row.image_requests());
        }
        let (to_load, evicted) =
            plan_media_cache(Rc::make_mut(&mut self.pictures), wanted, MEDIA_CACHE);
        for picture in evicted {
            picture.release(cx);
        }
        for (url, as_gif) in to_load {
            self.load_picture(url, as_gif, cx);
        }
    }

    fn load_picture(&mut self, url: String, as_gif: bool, cx: &mut Context<Self>) {
        let backend = self.studio.backend().clone();
        let remote = url.clone();
        let kind = chat_media::cache_kind_for_url(&remote, as_gif);
        let renderer = cx.svg_renderer();
        let job = self.runtime.spawn(async move {
            let local = driver::cache_image_as(&*backend, &remote, kind).await?;
            let bytes = images::read_route(&local).await.ok()?;
            Some(chat_media::decoded_picture(bytes, local, renderer))
        });
        cx.spawn(async move |this, cx| {
            let mut picture = Some(job.await.ok().flatten().unwrap_or(Picture::Failed));
            let _ = this.update(cx, |pane, cx| {
                if let Some(loaded) = picture.take() {
                    let dropped = finish_media_load(
                        Rc::make_mut(&mut pane.pictures),
                        url,
                        loaded,
                        MEDIA_CACHE,
                    );
                    if let Some(dropped) = dropped {
                        dropped.release(cx);
                    }
                    cx.notify();
                }
            });
            if let Some(orphaned) = picture.take() {
                cx.update(|cx| orphaned.release(cx));
            }
        })
        .detach();
    }

    /// Whether a flagged message can still be removed (P1268).
    pub fn can_remove(&self, message_id: &str) -> bool {
        if !self.live {
            return false;
        }
        let Some(message) = self.messages.iter().find(|m| m.id == message_id) else {
            return false;
        };
        let latest = latest_by_message(&self.operations);
        let operation = latest.get(message_id).copied();
        let requesting = self.requesting.iter().any(|id| id == message_id);
        remove_from_chat_available(message, operation, requesting)
            && removal::remove_from_chat_blocked_reason(message, &self.providers).is_none()
    }

    /// Manual Remove from chat (⋯ menu or Co-host Shift+Backspace): 3 s Undo
    /// toast, then `liveChat.moderation.request`.
    pub fn remove_from_chat(
        &mut self,
        message_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.can_remove(message_id) || self.requesting.iter().any(|id| id == message_id) {
            return;
        }
        let Some(message) = self.messages.iter().find(|m| m.id == message_id).cloned() else {
            return;
        };
        self.requesting.push(message.id.clone());
        let toast_id = SharedString::from(removal::undo_toast_id(&message.id));
        let title = removal::undo_toast_title(&message.author_name);
        let message_id = message.id.clone();
        let toaster = self.toaster.clone();
        let entity = cx.entity();
        let mut toast = ToastData::new(ToastKind::Plain, title);
        toast.timeout = Some(Some(removal::REMOVE_UNDO));
        toast = toast.action(UNDO, {
            let message_id = message_id.clone();
            let toast_id = toast_id.clone();
            let toaster = toaster.clone();
            let entity = entity.clone();
            move |window, cx| {
                entity.update(cx, |pane, cx| {
                    pane.requesting.retain(|id| id != &message_id);
                    cx.notify();
                });
                toaster.update(cx, |toaster, cx| toaster.dismiss(&toast_id, window, cx));
            }
        });
        let flush = Rc::new({
            let message_id = message_id.clone();
            let entity = entity.clone();
            move |_: &mut Window, cx: &mut App| {
                entity.update(cx, |pane, cx| {
                    pane.flush_removal(&message_id, cx);
                });
            }
        });
        toast.on_auto_close = Some(flush.clone());
        toast.on_close = Some(flush);
        self.toaster.update(cx, |toaster, cx| {
            toaster.show(toast_id, toast, window, cx);
        });
        cx.notify();
    }

    fn flush_removal(&mut self, message_id: &str, cx: &mut Context<Self>) {
        if !self.requesting.iter().any(|id| id == message_id) {
            return;
        }
        let studio = self.studio.clone();
        let runtime = self.runtime.clone();
        let message_id = message_id.to_string();
        let job = {
            let message_id = message_id.clone();
            runtime.spawn(async move { studio.request_chat_removal(&message_id).await })
        };
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |pane, cx| {
                pane.requesting.retain(|id| id != &message_id);
                match result {
                    Ok(Ok(operation)) => {
                        if let Some((kind, text)) = removal_outcome_toast(&operation, false) {
                            let toast_kind = match kind {
                                OutcomeKind::Success => ToastKind::Success,
                                OutcomeKind::Warning => ToastKind::Warning,
                                OutcomeKind::Error => ToastKind::Error,
                                OutcomeKind::Message => ToastKind::Plain,
                            };
                            let id = format!("chat-removal:{}", operation.operation_id);
                            // Outcome toasts go through the notice store on
                            // the main window; the Stream Manager only needs
                            // the row chip from the ledger.
                            let _ = (toast_kind, text, id);
                        }
                    }
                    Ok(Err(error)) => {
                        let toast_id = format!("chat-removal:{message_id}");
                        if let Some(command) = toast_user_error(
                            Failure::Sentence {
                                text: &error.message,
                                warning: false,
                            },
                            REMOVE_THE_MESSAGE,
                            &toast_id,
                        ) {
                            pane.studio.post_press_answers(vec![command]);
                        }
                    }
                    Err(_) => {}
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Tells the list which rows came, went or changed since the last
    /// frame, so it keeps the heights it already measured for the rest.
    fn sync_list_rows(&mut self, shown: &[Arc<LiveChatMessage>]) {
        let unchanged = self.list_rows.len() == shown.len()
            && self
                .list_rows
                .iter()
                .zip(shown)
                .all(|(a, b)| Arc::ptr_eq(a, b));
        if unchanged {
            return;
        }
        {
            let old_ids: Vec<&str> = self.list_rows.iter().map(|m| m.id.as_str()).collect();
            let new_ids: Vec<&str> = shown.iter().map(|m| m.id.as_str()).collect();
            for splice in view::row_splices(&old_ids, &new_ids) {
                self.list.splice(splice.range, splice.count);
            }
            // A row that stayed but changed (an edit, a removal's state)
            // is measured again; the rows on screen always are.
            let before: HashMap<&str, &Arc<LiveChatMessage>> =
                self.list_rows.iter().map(|m| (m.id.as_str(), m)).collect();
            for (index, message) in shown.iter().enumerate() {
                if before
                    .get(message.id.as_str())
                    .is_some_and(|old| !Arc::ptr_eq(old, message))
                {
                    self.list.remeasure_items(index..index + 1);
                }
            }
        }
        self.list_rows = shown.to_vec();
    }

    fn follow_newest(&mut self, cx: &mut Context<Self>) {
        self.following = true;
        self.unread = 0;
        self.incomplete = false;
        self.list.set_follow_mode(FollowMode::Tail);
        cx.notify();
    }

    /// After the streamer's own scroll (the list's scroll handler, deferred
    /// until the list has let go of its state).
    fn note_scroll(&mut self, cx: &mut Context<Self>) {
        let offset = self.list.scroll_px_offset_for_scrollbar();
        let max = self.list.max_offset_for_scrollbar();
        // GPUI scrolls with a negative Y; within 64 px of bottom means following
        // (Electron's CHAT_BOTTOM_THRESHOLD_PX, P970).
        let at_bottom =
            max.y <= px(1.) || (-offset.y) >= max.y - px(pane::CHAT_BOTTOM_THRESHOLD_PX);
        if at_bottom {
            if !self.following || self.unread > 0 || self.incomplete {
                self.following = true;
                self.unread = 0;
                self.incomplete = false;
                cx.notify();
            }
        } else if self.following {
            self.following = false;
            cx.notify();
        }
    }

    /// A past session's chat (`sessions.comments.history`), read-only: the
    /// renderer's `applyLiveChatSnapshot` over the transcript, in History
    /// mode (`openSessionCommentsWindow`).
    pub fn show_history(
        &mut self,
        session_id: String,
        messages: Vec<LiveChatMessage>,
        cx: &mut Context<Self>,
    ) {
        let mut chat = LiveChat::default();
        chat.apply_snapshot(
            videorc_app_core::chat::model::LiveChatSnapshotWire {
                session_id: Some(session_id),
                providers: Vec::new(),
                messages,
                updated_at: String::new(),
            },
            true,
        );
        self.history = true;
        self.following = true;
        self.filter.questions = false;
        self.filter.question_messages.clear();
        self.apply_live_chat(&chat, cx);
        self.composer = false;
        cx.notify();
    }

    /// Back to live: the Studio's live chat again.
    pub fn leave_history(&mut self, cx: &mut Context<Self>) {
        if !self.history {
            return;
        }
        self.history = false;
        self.smoke_snapshot_override = false;
        self.filter.question_messages = self.live_question_messages.clone();
        let chat = self.studio.live_chat_now();
        self.apply_live_chat(&chat, cx);
    }

    /// The window's on-air state. The pane's own `live` follows its chat's
    /// session (Electron's chat pane), so this only covers a pane that
    /// has no chat yet.
    pub fn set_live(&mut self, live: bool, cx: &mut Context<Self>) {
        if self.smoke_snapshot_override {
            return;
        }
        let live = live || (!self.history && self.session_id.is_some());
        if self.live == live {
            return;
        }
        self.live = live;
        self.composer = !self.history;
        cx.notify();
    }

    /// Whether a send can go out (writable destinations + a session).
    pub fn can_send(&self) -> bool {
        self.can_send
    }

    /// Up/Down in the composer while completions show: moves the selection
    /// and scrolls it into view. `false` (the key goes on to the field) while
    /// an IME composes, or with no list.
    fn move_completion(
        &mut self,
        forward: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.draft.update(cx, |input, cx| {
            gpui::EntityInputHandler::marked_text_range(input, window, cx).is_some()
        }) {
            return false;
        }
        let draft = self.draft.read(cx).value().to_string();
        let count = self.current_completions(&draft).len();
        if count == 0 {
            return false;
        }
        self.completion_index = step_completion(self.completion_index, count, forward);
        self.completion_scroll.scroll_to_item(self.completion_index);
        cx.notify();
        true
    }

    fn current_completions(&self, draft: &str) -> Vec<CompletionRow> {
        if self.completion_dismissed {
            return Vec::new();
        }
        composer_completions_for(
            draft,
            &self.banners,
            &self.sounds,
            self.chat_commands.as_ref(),
            self.marker_context.clip_seconds,
        )
    }

    fn apply_completion(&mut self, row: &CompletionRow, cx: &mut Context<Self>) {
        if row.value == EDIT_CHAT_COMMANDS {
            self.clear_draft = true;
            self.completion_dismissed = true;
            self.completion_index = 0;
            crate::app::shell::open_chat_commands_in_main(cx);
            cx.notify();
            return;
        }
        if let Some(value) = completion_draft_value(row) {
            self.pending_draft = Some(value);
            self.completion_dismissed = !matches!(row.value.as_str(), "/banner" | "/sound");
        }
        self.completion_index = 0;
        cx.notify();
    }

    fn accept_selected_completion(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let draft = self.draft.read(cx).value().to_string();
        let completions = self.current_completions(&draft);
        let Some(row) = completions.get(self.completion_index) else {
            return;
        };
        if row.value == EDIT_CHAT_COMMANDS {
            self.pending_draft = None;
            self.draft
                .update(cx, |state, cx| state.set_value("", window, cx));
            self.completion_dismissed = true;
            self.completion_index = 0;
            crate::app::shell::open_chat_commands_in_main(cx);
            cx.notify();
            return;
        }
        if let Some(value) = completion_draft_value(row) {
            self.pending_draft = None;
            self.draft
                .update(cx, |state, cx| state.set_value(&value, window, cx));
            self.completion_dismissed = !matches!(row.value.as_str(), "/banner" | "/sound");
        }
        self.completion_index = 0;
        cx.notify();
    }

    fn note_created_marker(&mut self, payload: &Value) {
        let Some(id) = payload.get("id").and_then(Value::as_str) else {
            return;
        };
        let show_id = payload
            .get("showId")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let session_id = payload
            .get("sessionId")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let at_seconds = payload
            .get("atSeconds")
            .and_then(Value::as_f64)
            .unwrap_or(0.0);
        let label = payload
            .get("label")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .unwrap_or("Untitled marker");
        self.saved_marker = Some(SavedMarker {
            id: id.to_string(),
            session_id,
            cloud_show_id: show_id.clone(),
        });
        self.notice = Some(if show_id.is_some() {
            "Marker saved on the show timeline; no media to extract.".to_string()
        } else {
            format!("Marker saved at {} · {label}", marker_time(at_seconds))
        });
    }

    fn undo_saved_marker(&mut self, cx: &mut Context<Self>) {
        if self.local_pending {
            return;
        }
        let Some(marker) = self.saved_marker.clone() else {
            return;
        };
        self.local_pending = true;
        cx.notify();
        let backend = self.studio.backend().clone();
        let job = self.runtime.spawn(async move {
            if let Some(show_id) = marker.cloud_show_id {
                backend
                    .request(
                        "cloud.marker.delete",
                        json!({ "showId": show_id, "markerId": marker.id }),
                    )
                    .await
            } else if let Some(session_id) = marker.session_id {
                backend
                    .request(
                        "session.marker.delete",
                        json!({ "sessionId": session_id, "markerId": marker.id }),
                    )
                    .await
            } else {
                Err(videorc_app_core::client::RpcError {
                    method: "session.marker.delete".into(),
                    code: "missing_session".into(),
                    message: "Couldn't remove marker.".into(),
                })
            }
        });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |pane, cx| {
                pane.local_pending = false;
                match result {
                    Ok(Ok(_)) => {
                        pane.saved_marker = None;
                        pane.notice = Some("Marker removed.".to_string());
                    }
                    Ok(Err(error)) => {
                        pane.notice = Some(if error.message.is_empty() {
                            "Couldn't remove marker.".to_string()
                        } else {
                            error.message
                        });
                    }
                    Err(_) => {
                        pane.notice = Some("Couldn't remove marker.".to_string());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn submit_draft(&mut self, cx: &mut Context<Self>) {
        let draft = self.draft.read(cx).value().to_string();
        self.submit_text(draft, cx);
    }

    fn submit_text(&mut self, draft: String, cx: &mut Context<Self>) -> bool {
        if self.local_pending {
            return false;
        }
        let command = classify_composer_draft(
            &draft,
            &self.banners,
            &self.sounds,
            self.chat_commands.as_ref(),
        );
        match command {
            ComposerCommand::Error { message } => {
                self.notice = Some(message);
                self.saved_marker = None;
                cx.notify();
                true
            }
            ComposerCommand::Help => {
                let short = clip_duration_words(self.marker_context.clip_seconds);
                let long = clip_duration_words(60);
                let mut help = format!(
                    "/hide hides your screen and /show shows it again. /marker [title] saves a point on this recording or livestream. /clip saves the last {short} as a clip, and /clip 60 the last {long}. /banner [name] shows or hides a banner, and /banner off hides them all. /sound [name] plays a sound, and /sound stop stops them all. /sidekick [words] asks Sidekick to do something, like /sidekick switch to BRB."
                );
                if self
                    .chat_commands
                    .as_ref()
                    .is_some_and(|c| !c.commands.is_empty())
                {
                    help.push_str(" !name posts that chat command's reply to every chat, and !!name sends it as typed.");
                }
                help.push_str(
                    " // sends a literal slash to chat. Markers are in Library → Session actions → Markers.",
                );
                self.notice = Some(help);
                self.saved_marker = None;
                cx.notify();
                true
            }
            ComposerCommand::Privacy { hidden } => {
                let studio = self.studio.clone();
                let turn = studio.screen_privacy_turn();
                let press = ScreenPrivacyPress::hidden(hidden);
                let job = self
                    .runtime
                    .spawn(async move { studio.press_screen_privacy(turn, press).await });
                cx.spawn(async move |this, cx| {
                    let result = job.await;
                    let _ = this.update(cx, |pane, cx| {
                        if matches!(result, Ok(Ok(_))) {
                            pane.clear_draft = true;
                            pane.notice = None;
                        } else {
                            pane.notice =
                                Some("Couldn't change screen visibility. Try again.".to_string());
                        }
                        cx.notify();
                    });
                })
                .detach();
                true
            }
            ComposerCommand::Marker { label } => {
                if !self.marker_context.available {
                    self.notice =
                        Some("Start a recording or livestream to make a marker.".to_string());
                    cx.notify();
                    return true;
                }
                self.saved_marker = None;
                self.local_pending = true;
                self.notice = Some("Saving marker…".to_string());
                cx.notify();
                let backend = self.studio.backend().clone();
                let cloud_show_id = self.marker_context.cloud_show_id.clone();
                let session_id = self.marker_context.session_id.clone();
                let op_id = uuid::Uuid::new_v4().to_string();
                let job = self.runtime.spawn(async move {
                    if let Some(show_id) = cloud_show_id {
                        let mut params = json!({
                            "showId": show_id,
                            "operationId": op_id,
                        });
                        if let Some(label) = label {
                            params["label"] = Value::String(label);
                        }
                        backend.request("cloud.marker.create", params).await
                    } else if let Some(session_id) = session_id {
                        let mut params = json!({
                            "operationId": op_id,
                            "sessionId": session_id,
                        });
                        if let Some(label) = label {
                            params["label"] = Value::String(label);
                        }
                        backend.request("session.marker.create", params).await
                    } else {
                        Err(videorc_app_core::client::RpcError {
                            method: "session.marker.create".into(),
                            code: "no_session".into(),
                            message: "Start a recording or livestream to make a marker.".into(),
                        })
                    }
                });
                cx.spawn(async move |this, cx| {
                    let result = job.await;
                    let _ = this.update(cx, |pane, cx| {
                        pane.local_pending = false;
                        match result {
                            Ok(Ok(value)) => {
                                pane.note_created_marker(&value);
                                pane.clear_draft = true;
                            }
                            Ok(Err(error)) => {
                                pane.notice = Some(if error.message.is_empty() {
                                    "Couldn't save marker. Retry this command.".to_string()
                                } else {
                                    error.message
                                });
                            }
                            Err(_) => {
                                pane.notice =
                                    Some("Couldn't save marker. Retry this command.".to_string());
                            }
                        }
                        cx.notify();
                    });
                })
                .detach();
                true
            }
            ComposerCommand::Clip { seconds } => {
                if !self.marker_context.clip_available {
                    self.notice =
                        Some("Turn on Clips or start a recording to save a clip.".to_string());
                    cx.notify();
                    return true;
                }
                self.local_pending = true;
                self.saved_marker = None;
                self.notice = Some(format!(
                    "Saving the last {} as a clip…",
                    clip_duration_words(seconds)
                ));
                cx.notify();
                let studio = self.studio.clone();
                let job = self
                    .runtime
                    .spawn(async move { studio.mark_clip(Some(seconds)).await });
                cx.spawn(async move |this, cx| {
                    let result = job.await;
                    let _ = this.update(cx, |pane, cx| {
                        pane.local_pending = false;
                        if matches!(result, Ok(Some(_))) {
                            pane.notice = Some(format!(
                                "Saved the last {} as a clip.",
                                clip_duration_words(seconds)
                            ));
                            pane.clear_draft = true;
                        } else {
                            pane.notice = Some("Couldn't save the clip.".to_string());
                        }
                        cx.notify();
                    });
                })
                .detach();
                true
            }
            ComposerCommand::Banner { action } => {
                self.local_pending = true;
                self.notice = None;
                cx.notify();
                let studio = self.studio.clone();
                let banners = self.banners.clone();
                let job = self.runtime.spawn(async move {
                    match action {
                        BannerCommandAction::Toggle { id, show } => {
                            if show {
                                studio.show_banner(&id).await
                            } else {
                                studio.hide_banner(&id).await
                            }
                        }
                        BannerCommandAction::HideAll => {
                            for banner in banners.into_iter().filter(|b| b.shown) {
                                let _ = studio.hide_banner(&banner.id).await;
                            }
                            true
                        }
                    }
                });
                cx.spawn(async move |this, cx| {
                    let done = job.await.unwrap_or(false);
                    let _ = this.update(cx, |pane, cx| {
                        pane.local_pending = false;
                        if done {
                            pane.clear_draft = true;
                        }
                        cx.notify();
                    });
                })
                .detach();
                true
            }
            ComposerCommand::Sound { action } => {
                self.local_pending = true;
                self.notice = None;
                cx.notify();
                let studio = self.studio.clone();
                let job = self.runtime.spawn(async move {
                    match action {
                        SoundCommandAction::Play { id } => studio
                            .backend()
                            .sounds_request("sounds.play", json!({ "id": id }))
                            .await
                            .is_ok(),
                        SoundCommandAction::StopAll => studio
                            .backend()
                            .sounds_request("sounds.stop", json!({}))
                            .await
                            .is_ok(),
                    }
                });
                cx.spawn(async move |this, cx| {
                    let done = job.await.unwrap_or(false);
                    let _ = this.update(cx, |pane, cx| {
                        pane.local_pending = false;
                        if done {
                            pane.clear_draft = true;
                        }
                        cx.notify();
                    });
                })
                .detach();
                true
            }
            ComposerCommand::Buddy { sentence } => {
                self.local_pending = true;
                self.saved_marker = None;
                self.notice = Some("Asking Sidekick…".to_string());
                cx.notify();
                let consent = self.studio.read_ui_settings(families::ai_consent);
                let backend = self.studio.backend().clone();
                let act_id = format!("act-{}", uuid::Uuid::new_v4());
                let job = self.runtime.spawn(async move {
                    let mut events = backend.subscribe();
                    let accepted = backend
                        .request(
                            "cohost.act",
                            json!({
                                "actId": act_id,
                                "sentence": sentence,
                                "consentToProcessChat": consent,
                            }),
                        )
                        .await;
                    match accepted {
                        Ok(value) => {
                            let status = value.get("status").and_then(Value::as_str).unwrap_or("");
                            if !cohost_act_awaits_result(status) {
                                Ok(value)
                            } else {
                                let deadline = std::time::Duration::from_secs(20);
                                let awaited = tokio::time::timeout(deadline, async {
                                    loop {
                                        match events.recv().await {
                                            Ok(BackendEvent::Untyped { event, payload })
                                                if event == "cohost.act.result"
                                                    && payload
                                                        .get("actId")
                                                        .and_then(Value::as_str)
                                                        == Some(act_id.as_str()) =>
                                            {
                                                return Some(payload);
                                            }
                                            Ok(_) => {}
                                            Err(
                                                tokio::sync::broadcast::error::RecvError::Lagged(_),
                                            ) => {}
                                            Err(_) => return None,
                                        }
                                    }
                                })
                                .await;
                                match awaited {
                                    Ok(Some(payload)) => Ok(payload),
                                    _ => Ok(json!({
                                        "status": "not-found",
                                        "message": "Sidekick didn't answer in time."
                                    })),
                                }
                            }
                        }
                        Err(error) => Err(error.message),
                    }
                });
                cx.spawn(async move |this, cx| {
                    let result = job.await;
                    let _ = this.update(cx, |pane, cx| {
                        pane.local_pending = false;
                        match result {
                            Ok(Ok(value)) => {
                                let status =
                                    value.get("status").and_then(Value::as_str).unwrap_or("");
                                let message = value
                                    .get("message")
                                    .and_then(Value::as_str)
                                    .filter(|s| !s.is_empty())
                                    .unwrap_or("Sidekick couldn't do that.")
                                    .to_string();
                                pane.notice = Some(message);
                                if status == "done" {
                                    pane.clear_draft = true;
                                }
                            }
                            Ok(Err(error)) => {
                                pane.notice = Some(if error.is_empty() {
                                    "Couldn't ask Sidekick.".to_string()
                                } else {
                                    error
                                });
                            }
                            Err(_) => {
                                pane.notice = Some("Couldn't ask Sidekick.".to_string());
                            }
                        }
                        cx.notify();
                    });
                })
                .detach();
                true
            }
            ComposerCommand::ChatCommand { name } => {
                let Some(session_id) = self.session_id.clone() else {
                    self.notice = Some("Start a livestream to post chat commands.".to_string());
                    cx.notify();
                    return true;
                };
                self.local_pending = true;
                self.saved_marker = None;
                self.notice = Some(format!("Posting the !{name} reply…"));
                cx.notify();
                let studio = self.studio.clone();
                let cmd_name = name.clone();
                let job = self
                    .runtime
                    .spawn(async move { studio.post_chat_command(&session_id, &cmd_name).await });
                cx.spawn(async move |this, cx| {
                    let result = job.await;
                    let _ = this.update(cx, |pane, cx| {
                        pane.local_pending = false;
                        match result {
                            Ok(Ok(outcome)) => {
                                pane.notice = Some(chat_command_post_notice(
                                    &name,
                                    outcome.sent,
                                    outcome.failed,
                                ));
                                if outcome.sent > 0 {
                                    pane.clear_draft = true;
                                }
                            }
                            Ok(Err(error)) => {
                                pane.notice = Some(if error.is_empty() {
                                    format!("Couldn't post the !{name} reply.")
                                } else {
                                    error
                                });
                            }
                            Err(_) => {
                                pane.notice = Some(format!("Couldn't post the !{name} reply."));
                            }
                        }
                        cx.notify();
                    });
                })
                .detach();
                true
            }
            ComposerCommand::Chat { text } => {
                let targets = picked_send_providers(&self.providers, self.picked.as_deref());
                let platforms = target_platforms(&targets);
                let max_chars = chat_draft_max_chars(&platforms);
                let Some(validated) = validate_chat_draft(&text, max_chars) else {
                    return false;
                };
                if self.sending || !self.can_send || targets.is_empty() {
                    return false;
                }
                let destination_ids = self.picked.as_ref().map(|_| {
                    targets
                        .iter()
                        .map(|provider| provider.id.clone())
                        .collect::<Vec<_>>()
                });
                self.send_chat_message(validated, destination_ids, cx);
                true
            }
        }
    }

    fn send_chat_message(
        &mut self,
        text: String,
        destination_ids: Option<Vec<String>>,
        cx: &mut Context<Self>,
    ) {
        self.sending = true;
        self.is_sidekick_draft = false;
        self.clear_draft = true;
        self.send_seq = self.send_seq.wrapping_add(1);
        let client_id = format!("send-{}", self.send_seq);
        let session_id = self.session_id.clone().unwrap_or_default();
        let now = chrono::Utc::now().to_rfc3339();
        let target_providers = picked_send_providers(&self.providers, destination_ids.as_deref());
        let pending_op =
            pending_send_operation(&client_id, &session_id, &text, &target_providers, &now);
        self.send_operation = Some(pending_op);
        self.last_send = Some((text.clone(), destination_ids.clone()));
        cx.notify();
        let studio = self.studio.clone();
        let runtime = self.runtime.clone();
        cx.spawn(async move |this, cx| {
            let sent = runtime
                .spawn(async move { studio.send_chat_to(&text, destination_ids).await })
                .await;
            let _ = this.update(cx, |pane, cx| {
                pane.sending = false;
                match sent {
                    Ok(Ok(Some(op))) => {
                        let settled = reconcile_send_operation(pane.send_operation.as_ref(), op);
                        pane.send_operation = Some(settled);
                        let failures = send_failures(pane.send_operation.as_ref());
                        if let Some(plan) = retry_plan(pane.send_operation.as_ref(), &failures)
                            && plan.restore_draft
                            && let Some((ref last_text, _)) = pane.last_send
                        {
                            pane.pending_draft = Some(last_text.clone());
                        }
                    }
                    Ok(Ok(None)) => {
                        pane.send_operation = None;
                    }
                    Ok(Err(error)) => {
                        if let Some(op) = pane.send_operation.as_mut() {
                            op.phase = "failed".to_string();
                            for dest in &mut op.destinations {
                                if dest.phase == "pending" {
                                    dest.phase = "failed".to_string();
                                    dest.reason = Some(error.message.clone());
                                }
                            }
                        }
                        if let Some((ref last_text, _)) = pane.last_send {
                            pane.pending_draft = Some(last_text.clone());
                        }
                    }
                    Err(_) => {
                        if let Some(op) = pane.send_operation.as_mut() {
                            op.phase = "failed".to_string();
                            for dest in &mut op.destinations {
                                if dest.phase == "pending" {
                                    dest.phase = "failed".to_string();
                                    dest.reason = Some("Couldn't send the message.".to_string());
                                }
                            }
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn retry_last_send(&mut self, cx: &mut Context<Self>) {
        if self.sending {
            return;
        }
        let failures = send_failures(self.send_operation.as_ref());
        let Some(plan) = retry_plan(self.send_operation.as_ref(), &failures) else {
            return;
        };
        let Some((text, original_ids)) = self.last_send.clone() else {
            return;
        };
        let ids = plan.destination_ids.or(original_ids);
        self.send_chat_message(text, ids, cx);
    }

    /// ⌘F: focus the search field.
    pub fn focus_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search.read(cx).focus_handle(cx).focus(window, cx);
    }

    /// ⌘L: focus the composer.
    pub fn focus_composer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.composer {
            self.draft.read(cx).focus_handle(cx).focus(window, cx);
        }
    }

    /// A Sidekick reply or recap lands in the composer (`setPrefill`); the
    /// draft is replaced on the next render.
    pub fn prefill(&mut self, text: String, cx: &mut Context<Self>) {
        self.pending_draft = Some(text);
        self.is_sidekick_draft = true;
        cx.notify();
    }

    /// A non-Sidekick prefill (Activity's "Thank in chat" or row Reply) lands
    /// in the composer without the Sidekick-draft caption (P966, P967, P988).
    pub fn prefill_draft(&mut self, text: String, cx: &mut Context<Self>) {
        self.pending_draft = Some(text);
        self.is_sidekick_draft = false;
        cx.notify();
    }

    /// Reply to a viewer's row (`R` or ⋯ Reply): prefill `@author ` and focus
    /// the composer (P966, P967).
    pub fn reply_to(&mut self, author: &str, window: &mut Window, cx: &mut Context<Self>) {
        if !self.composer {
            return;
        }
        let draft = pane::reply_prefill(author);
        if !draft.is_empty() {
            self.prefill_draft(draft, cx);
        }
        self.focus_composer(window, cx);
    }

    /// The flags the chat rows mark, as the Sidekick pane last saw them.
    pub fn set_flag_marks(&mut self, marks: CommentMarks, cx: &mut Context<Self>) {
        if *self.flag_marks != marks {
            self.flag_marks = Rc::new(marks);
            cx.notify();
        }
    }

    /// Sidekick's open question message ids (P958): enables the `Questions`
    /// filter chip + menu checkbox while live.
    pub fn set_question_messages(&mut self, ids: Vec<String>, cx: &mut Context<Self>) {
        self.live_question_messages = ids;
        if !self.history {
            self.filter.question_messages = self.live_question_messages.clone();
            cx.notify();
        }
    }

    /// Esc in `#chat-search`: clears the search query and blurs (P960).
    fn clear_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search
            .update(cx, |state, cx| state.set_value("", window, cx));
        self.filter.search.clear();
        window.blur(cx);
        cx.stop_propagation();
        cx.notify();
    }

    fn dismiss_command_failure(&mut self, key: String, cx: &mut Context<Self>) {
        self.dismissed_failures.insert(key);
        cx.notify();
    }

    fn copy_text_to_clipboard(
        &mut self,
        text: String,
        _is_link: bool,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.write_to_clipboard(ClipboardItem::new_string(text));
    }

    fn open_chat_link(&mut self, href: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(safe) = openable_chat_link(&href) else {
            let toast = ToastData::new(ToastKind::Error, pane::copy::OPEN_FAILED)
                .description(pane::copy::OPEN_FAILED_NEXT);
            self.toaster.update(cx, |toaster, cx| {
                toaster.show("chat-open-link-failed", toast, window, cx);
            });
            return;
        };
        crate::app::menus::open_url_or_capture(&safe, cx);
    }

    /// Right-click "Mark as bot" (P969): resolves the person via
    /// `cohost.community.person`, warns if Videorc hasn't remembered them yet,
    /// otherwise calls `cohost.community.update { personId, status: "bot" }`
    /// and shows the confirmation toast with `"Undo"`.
    fn mark_as_bot(
        &mut self,
        target: PersonCardTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let backend = self.studio.backend().clone();
        let runtime = self.runtime.clone();
        let toaster = self.toaster.clone();
        let name = target.name.clone();
        let params = json!({
            "platform": target.platform,
            "authorId": target.author_id,
            "name": target.name,
        });
        let job = runtime.spawn({
            let backend = backend.clone();
            async move {
                let person = backend.request("cohost.community.person", params).await?;
                let id = person
                    .get("id")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .trim()
                    .to_string();
                if id.is_empty() {
                    return Ok::<Option<String>, _>(None);
                }
                backend
                    .request(
                        "cohost.community.update",
                        json!({ "personId": id, "status": "bot" }),
                    )
                    .await?;
                Ok(Some(id))
            }
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = job.await;
            let _ = cx.update(|window, cx| match result {
                Ok(Ok(None)) => {
                    let toast = ToastData::new(
                        ToastKind::Warning,
                        format!("Videorc starts remembering {name} from their next message."),
                    );
                    toaster.update(cx, |t, cx| t.show("community-bot", toast, window, cx));
                }
                Ok(Ok(Some(person_id))) => {
                    let toast_id = SharedString::from(format!("community-bot:{person_id}"));
                    let undo_backend = backend.clone();
                    let undo_runtime = runtime.clone();
                    let undo_toaster = toaster.clone();
                    let undo_toast_id = toast_id.clone();
                    let undo_person_id = person_id.clone();
                    let toast =
                        ToastData::new(ToastKind::Success, format!("{name} is marked as a bot"))
                            .description("Bots get no welcome and never count as regulars.")
                            .action(UNDO, move |window, app| {
                                let backend = undo_backend.clone();
                                let person_id = undo_person_id.clone();
                                undo_runtime.spawn(async move {
                                    let _ = backend
                                        .request(
                                            "cohost.community.update",
                                            json!({ "personId": person_id, "status": "normal" }),
                                        )
                                        .await;
                                });
                                undo_toaster
                                    .update(app, |t, cx| t.dismiss(&undo_toast_id, window, cx));
                            });
                    toaster.update(cx, |t, cx| t.show(toast_id, toast, window, cx));
                }
                Ok(Err(error)) => {
                    if let Some(pane) = this.upgrade() {
                        pane.update(cx, |pane, _| {
                            if let Some(cmd) = toast_user_error(
                                Failure::Rpc(&error),
                                videorc_app_core::user_error::UserErrorContext {
                                    action: "mark",
                                    object: "this viewer as a bot",
                                },
                                "community-bot",
                            ) {
                                pane.studio.post_press_answers(vec![cmd]);
                            }
                        });
                    }
                }
                Err(_) => {}
            });
        })
        .detach();
    }

    fn select_row(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.active_id = Some(id.to_string());
        self.list_focus.focus(window, cx);
        cx.notify();
    }

    fn active_message(&self) -> Option<Arc<LiveChatMessage>> {
        let shown = chat_pane_messages(&self.messages, &self.filter, &self.mention_names);
        let ids: Vec<&str> = shown.iter().map(|m| m.id.as_str()).collect();
        let index = pane::resolve_active_index(&ids, self.active_id.as_deref())?;
        shown.get(index).map(|m| (*m).clone())
    }

    fn move_active_row(&mut self, mv: ChatRowMove, cx: &mut Context<Self>) {
        let shown = chat_pane_messages(&self.messages, &self.filter, &self.mention_names);
        let ids: Vec<&str> = shown.iter().map(|m| m.id.as_str()).collect();
        let Some(next) = pane::chat_row_after_move(&ids, self.active_id.as_deref(), mv) else {
            return;
        };
        if let Some(index) = shown.iter().position(|m| m.id == next) {
            // The list holds the newest row while it follows: a move to an
            // older row lets it go there (the next message brings it back
            // while the pane still follows, as before).
            if index + 1 < shown.len() {
                self.list.pause_following_tail();
            }
            self.list.scroll_to_reveal_item(index);
        }
        self.active_id = Some(next);
        cx.stop_propagation();
        cx.notify();
    }

    fn highlight_active_row(&mut self, cx: &mut Context<Self>) {
        let Some(message) = self.active_message() else {
            return;
        };
        self.active_id = Some(message.id.clone());
        let _ = self.press_highlight(&message.id, cx);
        cx.stop_propagation();
    }

    fn reply_active_row(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(message) = self.active_message() else {
            return;
        };
        if !pane::can_reply_to(&message) {
            return;
        }
        self.active_id = Some(message.id.clone());
        self.reply_to(&message.author_name, window, cx);
        cx.stop_propagation();
    }

    fn copy_active_row(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(message) = self.active_message() else {
            return;
        };
        self.active_id = Some(message.id.clone());
        self.copy_text_to_clipboard(pane::copy_text(&message), false, window, cx);
        cx.stop_propagation();
    }

    fn remove_active_row(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(message) = self.active_message() else {
            return;
        };
        self.active_id = Some(message.id.clone());
        self.remove_from_chat(&message.id, window, cx);
        cx.stop_propagation();
    }

    fn focus_composer_from_list(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.composer {
            self.focus_composer(window, cx);
            cx.stop_propagation();
        }
    }

    /// Sidekick's Jump to message: the row comes into view and the list
    /// stops following the newest. Nothing when no shown row is `id`.
    pub fn jump_to(&mut self, id: &str, cx: &mut Context<Self>) {
        let shown = chat_pane_messages(&self.messages, &self.filter, &self.mention_names);
        let Some(index) = shown.iter().position(|message| message.id == id) else {
            return;
        };
        self.following = false;
        self.list.pause_following_tail();
        self.list.scroll_to_reveal_item(index);
        cx.notify();
    }

    /// Clear view: empty the chat list in this window (Library keeps history).
    pub fn clear_view(&mut self, cx: &mut Context<Self>) {
        self.messages.clear();
        self.filter = ChatFilter::default();
        cx.notify();
    }

    fn set_platform(&mut self, platform: Option<String>, cx: &mut Context<Self>) {
        self.filter.platform = platform;
        cx.notify();
    }

    fn set_mentions(&mut self, on: bool, cx: &mut Context<Self>) {
        self.filter.mentions = on;
        cx.notify();
    }

    fn set_questions(&mut self, on: bool, cx: &mut Context<Self>) {
        self.filter.questions = on;
        cx.notify();
    }

    fn set_chat_on_stream(&mut self, on: bool, cx: &mut Context<Self>) {
        let Some(layout) = self.overlay_layout.as_ref() else {
            return;
        };
        let next = with_overlay_switches(layout, "chat", "showOnStream", on);
        self.chat_on_stream = on;
        self.overlay_layout = Some(next.clone());
        cx.notify();
        let studio = self.studio.clone();
        let job = self
            .runtime
            .spawn(async move { studio.set_overlay_layout(next).await });
        cx.spawn(async move |this, cx| {
            let saved = job.await.ok().flatten();
            let _ = this.update(cx, |pane, cx| {
                if let Some(saved) = saved {
                    pane.chat_on_stream = pane::chat_show_on_stream(&saved);
                    pane.overlay_layout = Some(saved);
                    cx.notify();
                } else {
                    pane.read_backend(cx);
                }
            });
        })
        .detach();
    }

    fn build_filters_menu(&self, this: gpui::WeakEntity<Self>) -> Menu {
        let platforms = self.platforms.clone();
        let platform = self.filter.platform.clone();
        let questions = self.filter.questions;
        let show_questions = !self.filter.question_messages.is_empty() || questions;
        let mentions = self.filter.mentions;
        let mut menu = Menu::new().width(208.);
        if platforms.len() >= 2 {
            menu = menu.label(pane::copy::SHOW_CHAT_FROM);
            menu = menu.radio(pane::copy::EVERY_PLATFORM, platform.is_none(), {
                let this = this.clone();
                move |_, app| {
                    let _ = this.update(app, |this, cx| this.set_platform(None, cx));
                }
            });
            for p in &platforms {
                let selected = platform.as_deref() == Some(p.as_str());
                let value = p.clone();
                menu = menu.radio(platform_label(p), selected, {
                    let this = this.clone();
                    move |_, app| {
                        let _ =
                            this.update(app, |this, cx| this.set_platform(Some(value.clone()), cx));
                    }
                });
            }
            menu = menu.separator();
        }
        if show_questions {
            menu = menu.checkbox(pane::copy::QUESTIONS, questions, {
                let this = this.clone();
                move |on, _, app| {
                    let _ = this.update(app, |this, cx| this.set_questions(on, cx));
                }
            });
        }
        menu.checkbox(pane::copy::MENTIONS, mentions, {
            let this = this;
            move |on, _, app| {
                let _ = this.update(app, |this, cx| this.set_mentions(on, cx));
            }
        })
    }

    fn filters_bar(
        &self,
        tier: Tier,
        labels: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = theme::resolve(None, window, cx);
        let muted = hsla(t.muted_foreground);
        let border = hsla(t.border);
        let this = cx.entity().downgrade();
        let platforms = self.platforms.clone();
        let platform = self.filter.platform.clone();
        let questions = self.filter.questions;
        let show_questions = !self.filter.question_messages.is_empty() || questions;
        let mentions = self.filter.mentions;
        let chat_on_stream = self.chat_on_stream;
        let show_on_stream_switch = !self.history && self.overlay_layout.is_some();
        let active = self.filter.active_count();

        let mut kind_values: Vec<SharedString> = Vec::new();
        if questions {
            kind_values.push("questions".into());
        }
        if mentions {
            kind_values.push("mentions".into());
        }
        let kind_filters = ToggleGroup::new("chat-kind-filters")
            .xs(true)
            .multiple(true)
            .accessibility_label(pane::copy::CHAT_FILTERS)
            .when(show_questions, |group| {
                group.item(
                    ToggleItem::new("questions", pane::copy::QUESTIONS)
                        .tooltip(pane::copy::QUESTIONS_HINT),
                )
            })
            .item(
                ToggleItem::new("mentions", pane::copy::MENTIONS)
                    .tooltip(pane::copy::MENTIONS_HINT),
            )
            .value(kind_values)
            .on_change({
                let this = this.clone();
                move |values, _, app| {
                    let questions = values.iter().any(|v| v.as_ref() == "questions");
                    let mentions = values.iter().any(|v| v.as_ref() == "mentions");
                    let _ = this.update(app, |this, cx| {
                        this.filter.questions = questions;
                        this.filter.mentions = mentions;
                        cx.notify();
                    });
                }
            });

        let platform_filters = if platforms.len() >= 2 {
            let mut values: Vec<SharedString> = Vec::new();
            if let Some(ref p) = platform {
                values.push(p.clone().into());
            } else {
                values.push("all".into());
            }
            let mut group = ToggleGroup::new("chat-platform-filter")
                .xs(true)
                .accessibility_label(pane::copy::SHOW_CHAT_FROM)
                .item(ToggleItem::new("all", pane::copy::ALL))
                .value(values)
                .on_change({
                    let this = this.clone();
                    move |values, _, app| {
                        let next = values.first().map(|v| v.to_string()).filter(|v| v != "all");
                        let _ = this.update(app, |this, cx| this.set_platform(next, cx));
                    }
                });
            // `PlatformFilter`: each platform is its mark (`ChatPlatformIcon`),
            // named by its label, with "Only {Platform}" tooltip (P957).
            for p in &platforms {
                group = group.item(
                    ToggleItem::new(p.clone(), platform_label(p))
                        .child(
                            PlatformMark::new(super::rows::chat_platform(p))
                                .id(SharedString::from(format!("chat-filter-mark-{p}")))
                                .size(20.),
                        )
                        .tooltip(pane::only_platform(p))
                        .chip(true),
                );
            }
            Some(group)
        } else {
            None
        };

        let filters_menu = DropdownMenu::new("chat-filters-menu")
            .trigger(
                Button::new("chat-filters")
                    .label(pane::copy::FILTERS)
                    .icon_end(IconName::CaretDown)
                    .variant(ButtonVariant::Ghost)
                    .size(ButtonSize::Xs)
                    .accessibility_label(pane::copy::CHAT_FILTERS)
                    .when(active > 0, |btn| {
                        btn.child(Badge::new(format!("{active}")).variant(BadgeVariant::Outline))
                    }),
            )
            .menu({
                let this = this.clone();
                move |_, app: &mut App| {
                    this.upgrade()
                        .map(|entity| {
                            let pane = entity.read(app);
                            pane.build_filters_menu(this.clone())
                        })
                        .unwrap_or_default()
                }
            });

        let search = div()
            .id("chat-search")
            .flex()
            .flex_1()
            .min_w(px(112.))
            .items_center()
            .gap(px(4.))
            .on_action(
                cx.listener(|this, _: &gpui_base::input::Escape, window, cx| {
                    this.clear_search(window, cx);
                }),
            )
            .child(icon(IconName::MagnifyingGlass, 14., muted))
            .child(
                div().flex_1().min_w(px(0.)).child(
                    Input::new("chat-search-input", &self.search)
                        .accessibility_label(pane::copy::SEARCH_LABEL),
                ),
            )
            .child(ShortcutKeys::keystrokes("secondary-f"));

        let on_stream = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(6.))
            .child(
                Switch::new("chat-on-stream")
                    .small(true)
                    .checked(chat_on_stream)
                    .accessibility_label(CHAT_ON_STREAM)
                    .on_change({
                        let this = this;
                        move |on, _, app| {
                            let _ = this.update(app, |this, cx| this.set_chat_on_stream(on, cx));
                        }
                    }),
            )
            .when(labels, |row| {
                row.child(
                    div()
                        .text_size(px(11.))
                        .text_color(muted)
                        .child(CHAT_ON_STREAM),
                )
            });

        div()
            .id("chat-filters")
            .flex_none()
            .w_full()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(6.))
            .px(px(8.))
            .py(px(6.))
            .border_b_1()
            .border_color(border)
            .when(tier != Tier::Narrow, |row| {
                row.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(6.))
                        .children(platform_filters.map(IntoElement::into_any_element))
                        .child(kind_filters),
                )
            })
            .when(tier == Tier::Narrow, |row| row.child(filters_menu))
            .child(search)
            .when(show_on_stream_switch, |row| row.child(on_stream))
            .into_any_element()
    }
}

/// The chat's row list: newest at the bottom and following it, and the
/// streamer's own scroll told to the pane once the list lets go of its
/// state (the pane reads the list's offsets then).
fn chat_list(cx: &mut Context<ChatPane>) -> ListState {
    let list = ListState::new(0, ListAlignment::Top, px(LIST_OVERDRAW_PX));
    list.set_follow_mode(FollowMode::Tail);
    let pane = cx.weak_entity();
    list.set_scroll_handler(move |_, _, cx| {
        let pane = pane.clone();
        cx.defer(move |cx| {
            let _ = pane.update(cx, |pane, cx| pane.note_scroll(cx));
        });
    });
    list
}

/// How far beyond its edges the chat list measures rows.
const LIST_OVERDRAW_PX: f32 = 256.;

impl Render for ChatPane {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.painted_images.begin_frame();
        if self.clear_draft {
            self.clear_draft = false;
            self.draft
                .update(cx, |draft, cx| draft.set_value("", window, cx));
        }
        if let Some(value) = self.pending_draft.take() {
            self.draft
                .update(cx, |draft, cx| draft.set_value(&value, window, cx));
        }
        if self.settle_scroll > 0 {
            self.settle_scroll -= 1;
            if self.following {
                self.list.set_follow_mode(FollowMode::Tail);
            }
            cx.on_next_frame(window, |_, _, cx| cx.notify());
        }
        // The composer's placeholder (`chat-pane.tsx`): a message while a
        // destination is writable, else only the local commands.
        let writable = !writable_providers(&self.providers).is_empty();
        if self.placeholder_writable != Some(writable) {
            self.placeholder_writable = Some(writable);
            let words = if writable {
                COMPOSER_PLACEHOLDER
            } else {
                COMPOSER_PLACEHOLDER_LOCAL
            };
            self.draft
                .update(cx, |draft, cx| draft.set_placeholder(words, window, cx));
        }
        let width = f32::from(window.viewport_size().width);
        let tier = Tier::of(width);
        let labels = full_labels(width);
        let t = theme::resolve(None, window, cx);
        let border = hsla(t.border);
        let muted = hsla(t.muted_foreground);
        let shown: Rc<Vec<Arc<LiveChatMessage>>> = Rc::new(
            chat_pane_messages(&self.messages, &self.filter, &self.mention_names)
                .into_iter()
                .cloned()
                .collect(),
        );
        self.sync_list_rows(&shown);
        let filtering = self.filter.filtering();
        let draft = self.draft.read(cx).value().to_string();
        let draft_len = draft_length(draft.trim());
        // `To:` (`chat-pane.tsx`): with more than one writable destination,
        // the picker names where a message goes; ticking one off narrows
        // the send (`destinationIds`).
        let writable: Vec<_> = writable_providers(&self.providers)
            .into_iter()
            .cloned()
            .collect();
        let targets = picked_send_providers(&self.providers, self.picked.as_deref());
        let platforms = target_platforms(&targets);
        let max_chars = chat_draft_max_chars(&platforms);
        let command = classify_composer_draft(
            &draft,
            &self.banners,
            &self.sounds,
            self.chat_commands.as_ref(),
        );
        let local = command.is_local();
        let mode_tag_words = mode_tag(&command);
        let names: Vec<&str> = platforms.iter().map(|p| platform_label(p)).collect();
        let to_label = pick_label(
            self.picked.as_deref(),
            targets.len(),
            writable.len(),
            &names,
        );
        // Send's name (`chat-pane.tsx`, P975): the button is the icon alone.
        let send_name = match &command {
            ComposerCommand::ChatCommand { name } => {
                format!("Post the !{name} reply to every chat")
            }
            _ if local => "Run local command".to_string(),
            _ if self.sending => "Sending message".to_string(),
            _ if targets.is_empty() => "Send message: no destination picked".to_string(),
            _ if self.picked.is_none() || targets.len() == writable.len() => {
                "Send message to all writable destinations".to_string()
            }
            _ => format!("Send message to {to_label}"),
        };
        let leading_addon: Option<AnyElement> = if let Some(tag) = mode_tag_words {
            Some(composer_mode_tag(tag, muted))
        } else if writable.len() > 1 {
            let this = cx.entity().downgrade();
            let picked = self.picked.clone();
            Some(
                DropdownMenu::new("chat-send-to")
                    .trigger(
                        Button::new("chat-send-to-trigger")
                            .label(format!("To: {to_label}"))
                            .icon_end(IconName::CaretDown)
                            .variant(ButtonVariant::Ghost)
                            .size(ButtonSize::Xs)
                            .accessibility_label(format!("Send to: {to_label}")),
                    )
                    .menu(move |_, _| {
                        let mut menu = Menu::new().label("Send to");
                        for provider in &writable {
                            let id = provider.id.clone();
                            let all: Vec<String> = writable.iter().map(|p| p.id.clone()).collect();
                            let checked = picked.as_ref().is_none_or(|picked| picked.contains(&id));
                            let label = match provider.account_label.as_deref() {
                                Some(account) => {
                                    format!("{} · {account}", platform_label(&provider.platform))
                                }
                                None => platform_label(&provider.platform).to_string(),
                            };
                            let this = this.clone();
                            menu = menu.checkbox(label, checked, move |on, _, app| {
                                let id = id.clone();
                                let all = all.clone();
                                let _ = this.update(app, |pane, cx| {
                                    let mut next =
                                        pane.picked.clone().unwrap_or_else(|| all.clone());
                                    next.retain(|candidate| candidate != &id);
                                    if on {
                                        next.push(id);
                                    }
                                    pane.picked = (next.len() != all.len()).then_some(next);
                                    cx.notify();
                                });
                            });
                        }
                        let this = this.clone();
                        menu.separator().item(
                            MenuItem::new("Every writable destination").on_select(move |_, app| {
                                let _ = this.update(app, |pane, cx| {
                                    pane.picked = None;
                                    cx.notify();
                                });
                            }),
                        )
                    })
                    .into_any_element(),
            )
        } else {
            None
        };
        // Character counter (P974): `n/max` for chat (+ over-limit warning icon),
        // `n/120` for `/marker`, `"Local"` for other local commands, none for `!cmd`.
        let show_counter =
            !draft.is_empty() && !matches!(command, ComposerCommand::ChatCommand { .. });
        let (counter_text, counter_over) = match &command {
            ComposerCommand::Marker { label } => {
                let len = label.as_deref().map(draft_length).unwrap_or(0);
                (
                    format!("{len}/{MARKER_LABEL_MAX_CHARS}"),
                    len > MARKER_LABEL_MAX_CHARS,
                )
            }
            _ if local => ("Local".to_string(), false),
            _ => (format!("{draft_len}/{max_chars}"), draft_len > max_chars),
        };
        // `CommentsDestinationStatus` (composer, P980): exception notes,
        // failed destination badges, and "Retry".
        let failures = send_failures(self.send_operation.as_ref());
        let retry = if self.sending || self.last_send.is_none() {
            None
        } else {
            retry_plan(self.send_operation.as_ref(), &failures)
        };
        let failure_badges: Vec<String> = failures.iter().map(|f| f.badge()).collect();
        let notes = destination_notes(&self.providers, &platforms);
        let sending_badge_text = self
            .send_operation
            .as_ref()
            .filter(|op| op.phase == "sending")
            .map(|op| op.text.clone());
        let completions = self.current_completions(&draft);
        if !completions.is_empty() {
            self.completion_index = self.completion_index.min(completions.len() - 1);
        } else {
            self.completion_index = 0;
        }
        let selected = self.completion_index;
        let can_send = if self.local_pending {
            false
        } else if local {
            match &command {
                ComposerCommand::Marker { .. } => self.marker_context.available,
                ComposerCommand::Clip { .. } => self.marker_context.clip_available,
                _ => true,
            }
        } else {
            self.can_send
                && !self.sending
                && !targets.is_empty()
                && validate_chat_draft(&draft, max_chars).is_some()
        };
        let filters = self.filters_bar(tier, labels, window, cx);
        let live = self.live;
        let this = cx.entity().downgrade();
        let on_highlight: OnHighlight = {
            let this = this.clone();
            Rc::new(move |id: &str, _: &mut Window, app: &mut App| {
                let id = id.to_string();
                let _ = this.update(app, |pane, cx| pane.press_highlight(&id, cx));
            })
        };
        let on_reply: OnReply = {
            let this = this.clone();
            Rc::new(move |author: &str, window: &mut Window, app: &mut App| {
                let author = author.to_string();
                let _ = this.update(app, |pane, cx| pane.reply_to(&author, window, cx));
            })
        };
        let on_copy: OnCopy = {
            let this = this.clone();
            Rc::new(
                move |text: String, is_link: bool, window: &mut Window, app: &mut App| {
                    let _ = this.update(app, |pane, cx| {
                        pane.copy_text_to_clipboard(text, is_link, window, cx);
                    });
                },
            )
        };
        let on_open_link: OnOpenLink = {
            let this = this.clone();
            Rc::new(move |href: String, window: &mut Window, app: &mut App| {
                let _ = this.update(app, |pane, cx| pane.open_chat_link(href, window, cx));
            })
        };
        let on_remove: OnRemove = {
            let this = this.clone();
            Rc::new(move |id: &str, window: &mut Window, app: &mut App| {
                let id = id.to_string();
                let _ = this.update(app, |pane, cx| pane.remove_from_chat(&id, window, cx));
            })
        };
        let on_select: OnSelectRow = {
            let this = this.clone();
            Rc::new(move |id: &str, window: &mut Window, app: &mut App| {
                let id = id.to_string();
                let _ = this.update(app, |pane, cx| pane.select_row(&id, window, cx));
            })
        };
        let on_mark_as_bot: OnMarkAsBot = {
            let this = this.clone();
            Rc::new(
                move |target: PersonCardTarget, window: &mut Window, app: &mut App| {
                    let _ = this.update(app, |pane, cx| pane.mark_as_bot(target, window, cx));
                },
            )
        };
        let row_callbacks = RowCallbacks {
            on_highlight,
            on_reply,
            on_copy,
            on_open_link,
            on_remove,
            on_select,
            on_person: self.on_person.clone(),
            on_mark_as_bot,
        };
        let highlight = self.highlight.clone();
        let mention_names = self.mention_names.clone();
        let providers = self.providers.clone();
        let latest = latest_by_message(&self.operations);
        let requesting = self.requesting.clone();
        let pictures = self.pictures.clone();
        let completion_scroll = self.completion_scroll.clone();
        let composer_bounds = self.composer_bounds.get();
        let show_jump = !self.following && !shown.is_empty();
        let (jump_label, jump_name) = view::jump_chip(self.unread, self.incomplete);
        let list_focused = self.list_focus.is_focused(window);
        let shown_ids: Vec<&str> = shown.iter().map(|m| m.id.as_str()).collect();
        let active_id = pane::resolve_active_index(&shown_ids, self.active_id.as_deref())
            .and_then(|idx| shown_ids.get(idx).copied());
        let list: AnyElement = if shown.is_empty() {
            let remaining = pane::remaining_empty_providers(&self.providers, &self.sign_in_rows);
            let empty_text = if filtering {
                pane::copy::NO_MATCH.to_string()
            } else {
                pane::empty_chat_message(self.live, &remaining)
            };
            let mut empty = Empty::new().description(empty_text);
            if self.live && !filtering && !remaining.is_empty() {
                let (badges, details) = destination_badges(&remaining);
                empty =
                    empty.child(
                        div()
                            .id("chat-empty-destinations")
                            .mt(px(12.))
                            .flex()
                            .flex_col()
                            .items_center()
                            .gap(px(6.))
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .justify_center()
                                    .gap(px(6.))
                                    .children(badges.into_iter().map(|badge| {
                                        let variant = match badge.tone {
                                            "success" => BadgeVariant::Success,
                                            "warning" => BadgeVariant::Warning,
                                            "destructive" => BadgeVariant::Destructive,
                                            _ => BadgeVariant::Outline,
                                        };
                                        Badge::new(badge.text).variant(variant)
                                    })),
                            )
                            .children(details.into_iter().map(|line| {
                                div().text_size(px(11.)).text_color(muted).child(line)
                            })),
                    );
            }
            div()
                .flex_1()
                .min_h(px(0.))
                .flex()
                .items_center()
                .justify_center()
                .px(px(16.))
                .child(empty)
                .into_any_element()
        } else {
            let can_reply = self.composer;
            let rows = shown.clone();
            let active_id = active_id.map(str::to_string);
            let mention_names = Rc::new(mention_names);
            let providers = Rc::new(providers);
            let latest: Rc<HashMap<String, ModerationOperation>> = Rc::new(
                latest
                    .into_iter()
                    .map(|(id, operation)| (id.to_string(), operation.clone()))
                    .collect(),
            );
            let requesting = Rc::new(requesting);
            let painted_images = self.painted_images.clone();
            let row_callbacks = Rc::new(row_callbacks);
            let flag_marks = self.flag_marks.clone();
            div()
                .id("chat-messages-host")
                .flex_1()
                .min_h(px(0.))
                .w_full()
                .relative()
                .child(
                    div()
                        .id("chat-messages")
                        .key_context(CHAT_LIST_CONTEXT)
                        .track_focus(&self.list_focus)
                        .on_action(cx.listener(|this, _: &ChatSelectPrev, _, cx| {
                            this.move_active_row(ChatRowMove::Previous, cx);
                        }))
                        .on_action(cx.listener(|this, _: &ChatSelectNext, _, cx| {
                            this.move_active_row(ChatRowMove::Next, cx);
                        }))
                        .on_action(cx.listener(|this, _: &ChatSelectFirst, _, cx| {
                            this.move_active_row(ChatRowMove::First, cx);
                        }))
                        .on_action(cx.listener(|this, _: &ChatSelectLast, _, cx| {
                            this.move_active_row(ChatRowMove::Last, cx);
                        }))
                        .on_action(cx.listener(|this, _: &ChatHighlightRow, _, cx| {
                            this.highlight_active_row(cx);
                        }))
                        .on_action(cx.listener(|this, _: &ChatReplyRow, window, cx| {
                            this.reply_active_row(window, cx);
                        }))
                        .on_action(cx.listener(|this, _: &ChatCopyRow, window, cx| {
                            this.copy_active_row(window, cx);
                        }))
                        .on_action(cx.listener(|this, _: &ChatRemoveRow, window, cx| {
                            this.remove_active_row(window, cx);
                        }))
                        .on_action(cx.listener(|this, _: &ChatFocusComposer, window, cx| {
                            this.focus_composer_from_list(window, cx);
                        }))
                        .size_full()
                        .role(gpui::Role::List)
                        .aria_label(CHAT_MESSAGES)
                        .child(
                            list(self.list.clone(), move |index, window, cx| {
                                let Some(message) = rows.get(index) else {
                                    return div().into_any_element();
                                };
                                let t = theme::resolve(None, window, cx);
                                let presentation = videorc_app_core::chat::highlight::presentation(
                                    &message.id,
                                    &highlight.state,
                                    highlight.applying_id.as_deref(),
                                    highlight.failure.as_ref(),
                                );
                                let operation = latest.get(message.id.as_str());
                                let in_flight = requesting.iter().any(|id| id == &message.id);
                                let active_focused = videorc_app_core::chat::view::row_focus_ring(
                                    list_focused,
                                    window.last_input_was_keyboard(),
                                    active_id.as_deref() == Some(message.id.as_str()),
                                );
                                // The old column's 2 px gap, above every row but the first.
                                div()
                                    .w_full()
                                    .when(index > 0, |row| row.pt(px(2.)))
                                    .child(chat_row(
                                        t,
                                        message,
                                        presentation,
                                        live,
                                        can_reply,
                                        active_focused,
                                        &mention_names,
                                        &providers,
                                        operation,
                                        in_flight,
                                        &pictures,
                                        &painted_images,
                                        &row_callbacks,
                                        row_mark(&flag_marks, &message.id),
                                    ))
                                    .into_any_element()
                            })
                            .size_full()
                            .px(px(4.))
                            .py(px(4.)),
                        ),
                )
                .when(show_jump, |host| {
                    let this = this.clone();
                    host.child(
                        div()
                            .id("chat-jump-chip")
                            .absolute()
                            .bottom(px(8.))
                            .left_0()
                            .right_0()
                            .flex()
                            .justify_center()
                            .child(
                                Button::new("chat-jump")
                                    .label(jump_label)
                                    .icon_end(IconName::ArrowDown)
                                    .variant(ButtonVariant::Secondary)
                                    .size(ButtonSize::Xs)
                                    .accessibility_label(jump_name)
                                    .on_click(move |_, _, app| {
                                        let _ = this.update(app, |pane, cx| pane.follow_newest(cx));
                                    }),
                            ),
                    )
                })
                .into_any_element()
        };

        let voice_status_line = self
            .marker_context
            .available
            .then_some(self.marker_context.voice.as_ref())
            .flatten()
            .and_then(|voice| {
                if voice.state == "starting" {
                    Some("Sidekick is connecting to hear marker commands…".to_string())
                } else {
                    voice.message.clone()
                }
            })
            .map(|text| marker_voice_status(text, muted));
        let notice_line = self.notice.clone().map(|notice| {
            let has_undo = self.saved_marker.is_some();
            let pending = self.local_pending;
            let this_undo = this.clone();
            div()
                .id("chat-composer-notice")
                // `role="status"` in `chat-pane.tsx`; its words a node.
                .role(gpui::Role::Status)
                .flex()
                .items_center()
                .gap(px(6.))
                .text_size(px(12.))
                .text_color(muted)
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .child(static_text_with_id("chat-composer-notice-text", notice)),
                )
                .when(has_undo, |row| {
                    row.child(
                        Button::new("chat-marker-undo")
                            .label(UNDO)
                            .variant(ButtonVariant::Ghost)
                            .size(ButtonSize::Xs)
                            .disabled(pending)
                            .on_click(move |_, _, app| {
                                let _ = this_undo.update(app, |pane, cx| {
                                    pane.undo_saved_marker(cx);
                                });
                            }),
                    )
                })
        });
        let sidekick_draft_hint = self.is_sidekick_draft.then(|| sidekick_draft_hint(muted));
        let destructive = hsla(t.destructive);
        let foreground = hsla(t.foreground);
        let status_block = (!notes.is_empty()
            || !failure_badges.is_empty()
            || retry.is_some()
            || sending_badge_text.is_some())
        .then(|| {
            let retry_btn = retry.map(|plan| {
                let this_retry = this.clone();
                let label = if plan.restore_draft {
                    "Retry sending the message"
                } else {
                    "Retry where the send failed"
                };
                Button::new("chat-send-retry")
                    .label("Retry")
                    .variant(ButtonVariant::Outline)
                    .size(ButtonSize::Xs)
                    .accessibility_label(label)
                    .on_click(move |_, _, app| {
                        let _ = this_retry.update(app, |pane, cx| pane.retry_last_send(cx));
                    })
            });
            let sending_badge = sending_badge_text.map(|sent_text| {
                div()
                    .id("chat-delivery-status")
                    .flex()
                    .items_center()
                    .aria_label("Latest message delivery")
                    .child(
                        div()
                            .id("chat-delivery-sending")
                            .tooltip(tooltip(sent_text))
                            .child(Badge::new("Sending…").variant(BadgeVariant::Default)),
                    )
            });
            div()
                .flex()
                .flex_col()
                .gap(px(4.))
                .when(!notes.is_empty(), |col| {
                    col.child(
                        div()
                            .text_size(px(11.))
                            .text_color(muted)
                            .truncate()
                            .child(notes),
                    )
                })
                .when(
                    !failure_badges.is_empty() || retry_btn.is_some() || sending_badge.is_some(),
                    |col| {
                        col.child(
                            div()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap(px(6.))
                                .children(
                                    failure_badges
                                        .into_iter()
                                        .map(|b| Badge::new(b).variant(BadgeVariant::Destructive)),
                                )
                                .children(retry_btn)
                                .children(sending_badge),
                        )
                    },
                )
        });
        let completion_count = completions.len();

        let visible_command_failures: Vec<ChatCommandReplyFailed> = if self.live && !self.history {
            self.command_failures
                .iter()
                .filter(|f| {
                    self.session_id.as_deref() == Some(f.session_id.as_str())
                        && !self.dismissed_failures.contains(&failure_key(f))
                })
                .cloned()
                .collect()
        } else {
            Vec::new()
        };
        let warning = hsla(t.warning);
        let failure_rows = command_failure_rows(
            &visible_command_failures,
            border,
            muted,
            warning,
            this.clone(),
        );
        let sign_ins = (!self.history)
            .then(|| sign_in_rows(&self.sign_in_rows, border, muted))
            .flatten();

        div()
            .id("chat-pane")
            .size_full()
            .flex_1()
            .min_h(px(0.))
            .flex()
            .flex_col()
            .aria_label(CHAT_PANE)
            .child(filters)
            .children(sign_ins)
            .children(failure_rows)
            .child(list)
            .when(self.composer, |pane| {
                pane.child(
                    div()
                        .id("chat-composer")
                        .relative()
                        .flex_none()
                        .w_full()
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .border_t_1()
                        .border_color(border)
                        .px(px(8.))
                        .py(px(8.))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .children(leading_addon)
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w(px(0.))
                                        .on_key_down(cx.listener(
                                            move |this, event: &gpui::KeyDownEvent, _, cx| {
                                                let key = event.keystroke.key.as_str();
                                                if key == "escape" && completion_count > 0 {
                                                    this.completion_dismissed = true;
                                                    cx.notify();
                                                    cx.stop_propagation();
                                                }
                                            },
                                        ))
                                        .when(!completions.is_empty(), |wrap| {
                                            wrap.key_context(COMPOSER_COMPLETIONS_CONTEXT)
                                                .on_action(cx.listener(
                                                |this, _: &AcceptComposerCompletion, window, cx| {
                                                    this.accept_selected_completion(window, cx);
                                                    cx.stop_propagation();
                                                },
                                            ))
                                            .on_action(cx.listener(
                                                |this, _: &ComposerCompletionPrev, window, cx| {
                                                    if !this.move_completion(false, window, cx) {
                                                        cx.propagate();
                                                    }
                                                },
                                            ))
                                            .on_action(cx.listener(
                                                |this, _: &ComposerCompletionNext, window, cx| {
                                                    if !this.move_completion(true, window, cx) {
                                                        cx.propagate();
                                                    }
                                                },
                                            ))
                                        })
                                        .child(
                                            Input::new("chat-draft", &self.draft)
                                                .accessibility_label("Message or local command"),
                                        ),
                                )
                                .when(show_counter, |row| {
                                    row.child(composer_counter(
                                        counter_text,
                                        counter_over,
                                        foreground,
                                        muted,
                                        destructive,
                                    ))
                                })
                                .child(ShortcutKeys::keystrokes("enter"))
                                .child(
                                    Button::new("chat-send")
                                        .icon(IconName::PaperPlaneRightFill)
                                        .variant(ButtonVariant::Ghost)
                                        .size(ButtonSize::IconXs)
                                        .disabled(!can_send)
                                        .accessibility_label(send_name)
                                        .on_click({
                                            let this = this.clone();
                                            move |_, _, app| {
                                                let _ = this.update(app, |pane, cx| {
                                                    pane.submit_draft(cx);
                                                });
                                            }
                                        }),
                                ),
                        )
                        // Measures the composer for the floating list.
                        .child({
                            let cell = self.composer_bounds.clone();
                            gpui::canvas(
                                move |bounds, _, _| cell.set(Some(bounds)),
                                |_, _, _, _| {},
                            )
                            .absolute()
                            .top_0()
                            .left_0()
                            .size_full()
                        })
                        .when_some(
                            composer_bounds.filter(|_| !completions.is_empty()),
                            |composer, bounds| {
                                let this = this.clone();
                                let rows = completions.clone();
                                // Floats above the composer, over the chat: in the
                                // flow it grew the composer and squeezed the list
                                // to nothing in a short window.
                                let list = CommandList::new("chat-completions", &completion_scroll)
                                    .children(rows.into_iter().enumerate().map(|(index, row)| {
                                        let this = this.clone();
                                        let picked = row.clone();
                                        let title = if row.value == EDIT_CHAT_COMMANDS {
                                            "Edit chat commands…".into()
                                        } else {
                                            format!("{}{}", row.value, row.hint)
                                        };
                                        CommandItem::new(
                                            SharedString::from(format!("completion-{index}")),
                                            title,
                                        )
                                        .selected(index == selected)
                                        .on_click(
                                            move |_, _, app| {
                                                let _ = this.update(app, |pane, cx| {
                                                    pane.apply_completion(&picked, cx);
                                                });
                                            },
                                        )
                                    }));
                                composer.child(gpui::deferred(
                                    gpui::anchored()
                                        .position(gpui::point(
                                            bounds.left() + px(8.),
                                            bounds.top() - px(4.),
                                        ))
                                        .anchor(gpui::Anchor::BottomLeft)
                                        .snap_to_window_with_margin(px(8.))
                                        .child(
                                            popup_surface(t)
                                                .id("chat-completions-float")
                                                .occlude()
                                                .w(bounds.size.width - px(16.))
                                                .max_h(px(completion_popup_max_height(
                                                    bounds.top(),
                                                )))
                                                .flex()
                                                .flex_col()
                                                .overflow_hidden()
                                                .child(list),
                                        ),
                                ))
                            },
                        )
                        .children(voice_status_line)
                        .children(notice_line)
                        .children(sidekick_draft_hint)
                        .children(status_block),
                )
            })
    }
}

// The composer's words (`chat-pane.tsx`). Plain GPUI text has no
// accessibility node, so each line a screen reader reads in Electron is a
// static text node here: the mode tag (P972), the counter (P974), the
// marker voice line (P977) and Sidekick's draft hint (P979).

/// "Local · current session", "Sidekick", "All chats" or "Local".
fn composer_mode_tag(tag: &'static str, muted: gpui::Hsla) -> AnyElement {
    div()
        .id("chat-composer-mode-tag")
        .flex_none()
        .text_size(px(11.))
        .text_color(muted)
        .child(static_text_with_id("chat-composer-mode-tag-text", tag))
        .into_any_element()
}

/// `n/max` (or `n/120` for `/marker`, "Local" for a local command), with the
/// warning icon once a chat draft is over the limit.
fn composer_counter(
    text: String,
    over: bool,
    foreground: gpui::Hsla,
    muted: gpui::Hsla,
    destructive: gpui::Hsla,
) -> AnyElement {
    div()
        .id("chat-composer-counter")
        .flex_none()
        .flex()
        .items_center()
        .gap(px(3.))
        .text_size(px(11.))
        .tabular_nums()
        .text_color(if over { foreground } else { muted })
        .when(over, |badge| {
            badge.child(icon(IconName::WarningCircle, 12., destructive))
        })
        .child(static_text_with_id("chat-composer-counter-text", text))
        .into_any_element()
}

/// Sidekick still connecting to hear markers, or why it cannot.
fn marker_voice_status(text: String, muted: gpui::Hsla) -> AnyElement {
    div()
        .id("marker-voice-status")
        .text_size(px(11.))
        .text_color(muted)
        .child(static_text_with_id("marker-voice-status-text", text))
        .into_any_element()
}

/// "Sidekick's draft. ↵ sends it." under a question's reply draft.
fn sidekick_draft_hint(muted: gpui::Hsla) -> AnyElement {
    div()
        .id("sidekick-draft-hint")
        .flex()
        .items_center()
        .gap(px(4.))
        .text_size(px(11.))
        .text_color(muted)
        .child(static_text_with_id(
            "sidekick-draft-hint-lead",
            "Sidekick's draft.",
        ))
        .child(ShortcutKeys::keystrokes("enter"))
        .child(static_text_with_id("sidekick-draft-hint-tail", "sends it."))
        .into_any_element()
}

fn view_from_chat(chat: &LiveChat) -> (Vec<Arc<LiveChatMessage>>, Vec<String>, Vec<String>, bool) {
    let messages: Vec<Arc<LiveChatMessage>> = chat.messages.iter().cloned().collect();
    let platforms = filter_platforms(&chat.providers, &messages);
    let mention_names: Vec<String> = chat
        .providers
        .iter()
        .filter_map(|p| p.account_label.clone())
        .collect();
    let can_send = chat.session_id.is_some() && !writable_providers(&chat.providers).is_empty();
    (messages, platforms, mention_names, can_send)
}

/// "X chat needs Sign in" and "Sign in to Videorc to read X chat." (P962,
/// `ChatSignInRows`): one quiet row per destination over the chat, never a
/// failure, each with the one button that brings its chat. Sign in to
/// Videorc starts the account sign-in and brings the main window up; Use
/// Sign in opens the destination in Destinations → Setup there.
fn sign_in_rows(
    rows: &[pane::SignInRow],
    border: gpui::Hsla,
    muted: gpui::Hsla,
) -> Option<AnyElement> {
    if rows.is_empty() {
        return None;
    }
    let mut list = div()
        .id("chat-sign-in")
        .flex_none()
        .flex()
        .flex_col()
        .border_b_1()
        .border_color(border)
        .aria_label(pane::copy::SIGN_IN_ROWS);
    for (index, row) in rows.iter().enumerate() {
        let mut line = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .px(px(12.))
            .py(px(6.))
            .when(index > 0, |line| line.border_t_1().border_color(border))
            .child(
                div()
                    .flex_none()
                    .child(PlatformMark::new(super::rows::chat_platform(&row.platform)).size(16.)),
            )
            .child(
                div()
                    .min_w(px(0.))
                    .flex_1()
                    .type_scale(videorc_kit::tokens::text::META)
                    .text_color(muted)
                    .child(row.message.clone()),
            );
        let button = Button::new(SharedString::from(format!("chat-sign-in-{}", row.id)))
            .size(ButtonSize::Xs)
            .variant(ButtonVariant::Outline)
            .accessibility_label(row.button_label());
        if row.videorc {
            line = line.child(button.label(pane::copy::SIGN_IN_TO_VIDEORC).on_click(
                |_, _, app| {
                    crate::app::exit::ExitGuard::show_main_window(app);
                    crate::app::accounts::sign_in(app);
                },
            ));
        } else if let Some(target) = row.target_id.clone() {
            line = line.child(
                button
                    .label(pane::copy::USE_SIGN_IN)
                    .on_click(move |_, _, app| {
                        crate::app::shell::open_destination_in_main(target.clone(), app);
                    }),
            );
        }
        list = list.child(line);
    }
    Some(list.into_any_element())
}

/// `!go couldn't answer on YouTube: Chat is off.` (P963, plan 226 D12):
/// one quiet dismissible row per chat + reason over the live chat list.
fn command_failure_rows(
    rows: &[ChatCommandReplyFailed],
    border: gpui::Hsla,
    muted: gpui::Hsla,
    warning: gpui::Hsla,
    this: gpui::WeakEntity<ChatPane>,
) -> Option<AnyElement> {
    if rows.is_empty() {
        return None;
    }
    let mut list = div()
        .id("chat-command-failures")
        .flex_none()
        .flex()
        .flex_col()
        .border_b_1()
        .border_color(border)
        .aria_label(pane::copy::FAILURES_LABEL);
    for (index, failure) in rows.iter().enumerate() {
        let line_text = reply_failed_line(failure);
        let dismiss_label = pane::copy::dismiss_label(&line_text);
        let key = failure_key(failure);
        let this = this.clone();
        let row =
            div()
                .id(SharedString::from(format!("chat-command-failure-{index}")))
                .flex()
                .items_center()
                .gap(px(8.))
                .px(px(12.))
                .py(px(6.))
                .when(index > 0, |row| row.border_t_1().border_color(border))
                .child(div().flex_none().child(
                    PlatformMark::new(super::rows::chat_platform(&failure.platform)).size(16.),
                ))
                .child(icon(IconName::WarningFill, 14., warning))
                .child(
                    div()
                        .min_w(px(0.))
                        .flex_1()
                        .type_scale(videorc_kit::tokens::text::META)
                        .text_color(muted)
                        .child(line_text),
                )
                .child(
                    Button::new(SharedString::from(format!(
                        "chat-command-failure-dismiss-{index}"
                    )))
                    .icon(IconName::X)
                    .variant(ButtonVariant::Ghost)
                    .size(ButtonSize::IconXs)
                    .accessibility_label(dismiss_label)
                    .on_click(move |_, _, app| {
                        let key = key.clone();
                        let _ = this.update(app, |pane, cx| pane.dismiss_command_failure(key, cx));
                    }),
                );
        list = list.child(row);
    }
    Some(list.into_any_element())
}

/// Reconcile `pictures` against `wanted_newest_first` under a hard `cap`:
/// - keeps at most `cap` unique URLs (prioritizing newest messages first),
/// - extracts every evicted entry so the caller can release its GPU texture
///   with `Picture::release` (the deferred `chat_media` release helpers),
/// - reserves `Picture::Loading` for each missing URL in the kept set and
///   returns the list of URLs to fetch.
fn plan_media_cache(
    pictures: &mut HashMap<String, Picture>,
    wanted_newest_first: Vec<(String, bool)>,
    cap: usize,
) -> (Vec<(String, bool)>, Vec<Picture>) {
    let mut keep = std::collections::HashSet::new();
    let mut unique_wanted = Vec::new();
    for (url, as_gif) in wanted_newest_first {
        if keep.len() >= cap {
            break;
        }
        if keep.insert(url.clone()) {
            unique_wanted.push((url, as_gif));
        }
    }

    let stale_keys: Vec<String> = pictures
        .keys()
        .filter(|url| !keep.contains(*url))
        .cloned()
        .collect();
    let mut evicted = Vec::with_capacity(stale_keys.len());
    for key in stale_keys {
        if let Some(picture) = pictures.remove(&key) {
            evicted.push(picture);
        }
    }

    let mut to_load = Vec::new();
    for (url, as_gif) in unique_wanted {
        if pictures.len() >= cap {
            break;
        }
        if !pictures.contains_key(&url) {
            pictures.insert(url.clone(), Picture::Loading);
            to_load.push((url, as_gif));
        }
    }
    (to_load, evicted)
}

/// Complete an in-flight media fetch. If the URL was evicted while the fetch
/// ran (no longer `Picture::Loading`), refuses insertion so the cache cannot
/// creep past `cap` and returns the loaded [`Picture`] so the caller can
/// release its GPU texture immediately.
fn finish_media_load(
    pictures: &mut HashMap<String, Picture>,
    url: String,
    picture: Picture,
    cap: usize,
) -> Option<Picture> {
    if !matches!(pictures.get(&url), Some(Picture::Loading)) || pictures.len() > cap {
        return Some(picture);
    }
    pictures.insert(url, picture)
}

fn cohost_act_awaits_result(status: &str) -> bool {
    matches!(status, "" | "working" | "accepted")
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Render, TestAppContext};
    use videorc_app_core::smoke::{gpui_tree::parse_gpui_tree, ui_tree::UiSelector};

    /// The composer's words as the render draws them: a marker draft's tag
    /// and counter, an X draft over its limit, the voice line and the hint.
    struct ComposerWords;

    impl Render for ComposerWords {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let ink = gpui::black();
            div()
                .child(
                    div()
                        .id("marker-draft")
                        .child(composer_mode_tag("Local · current session", ink))
                        .child(composer_counter("10/120".into(), false, ink, ink, ink)),
                )
                .child(div().id("x-draft").child(composer_counter(
                    "171/140".into(),
                    true,
                    ink,
                    ink,
                    ink,
                )))
                .child(marker_voice_status(
                    "Sidekick is connecting to hear marker commands…".into(),
                    ink,
                ))
                .child(sidekick_draft_hint(ink))
        }
    }

    /// P972, P974, P977, P979: words GPUI draws were in no accessibility
    /// node, so a screen reader (and the parity proof) never found them.
    #[gpui::test]
    fn the_composer_words_are_text_nodes(cx: &mut TestAppContext) {
        cx.update(videorc_kit::init);
        let (_, window) = cx.add_window_view(|_, _| ComposerWords);
        window.update(|window, _| window.activate_a11y_in_process());
        window.run_until_parked();
        let dump = window.update(|window, _| window.debug_a11y_tree_json().unwrap());
        let tree = parse_gpui_tree(&dump).unwrap();
        for words in [
            "Local · current session",
            "10/120",
            "171/140",
            "Sidekick is connecting to hear marker commands…",
            "Sidekick's draft.",
            "sends it.",
        ] {
            let node = UiSelector::label(words)
                .find(&tree)
                .unwrap_or_else(|| panic!("no node carries {words:?}"));
            assert_eq!(node.role, "label", "{words:?}");
        }
    }

    fn fake_ready(route: &str) -> Picture {
        Picture::Ready {
            image: Arc::new(gpui::Image::from_bytes(gpui::ImageFormat::Png, vec![1])),
            route: Some(route.to_string()),
        }
    }

    #[test]
    fn media_cache_eviction_collects_dropped_entries_and_holds_cap() {
        let mut cache = HashMap::new();
        let initial = vec![
            ("https://cdn.example/3.png".into(), false),
            ("https://cdn.example/2.png".into(), false),
            ("https://cdn.example/1.png".into(), false),
        ];
        let (to_load, evicted) = plan_media_cache(&mut cache, initial, 2);
        assert!(evicted.is_empty());
        assert_eq!(to_load.len(), 2);
        assert_eq!(cache.len(), 2);
        assert!(cache.contains_key("https://cdn.example/3.png"));
        assert!(cache.contains_key("https://cdn.example/2.png"));
        assert!(!cache.contains_key("https://cdn.example/1.png"));

        assert!(
            finish_media_load(
                &mut cache,
                "https://cdn.example/3.png".into(),
                fake_ready("http://127.0.0.1:1/3"),
                2,
            )
            .is_some_and(|prev| matches!(prev, Picture::Loading))
        );
        assert!(
            finish_media_load(
                &mut cache,
                "https://cdn.example/2.png".into(),
                fake_ready("http://127.0.0.1:1/2"),
                2,
            )
            .is_some_and(|prev| matches!(prev, Picture::Loading))
        );

        // Newer URL 4 pushes out URL 2; evicted entry must be returned for release/drop_image.
        let next = vec![
            ("https://cdn.example/4.png".into(), false),
            ("https://cdn.example/3.png".into(), false),
            ("https://cdn.example/2.png".into(), false),
        ];
        let (to_load, evicted) = plan_media_cache(&mut cache, next, 2);
        assert_eq!(cache.len(), 2);
        assert_eq!(to_load, vec![("https://cdn.example/4.png".into(), false)]);
        assert_eq!(evicted.len(), 1);
        assert!(matches!(
            &evicted[0],
            Picture::Ready {
                route: Some(route),
                ..
            } if route == "http://127.0.0.1:1/2"
        ));
    }

    #[test]
    fn media_cache_stale_load_after_eviction_never_reinserts_and_returns_for_drop() {
        let mut cache = HashMap::new();
        let (to_load, _) = plan_media_cache(
            &mut cache,
            vec![
                ("https://cdn.example/a.png".into(), false),
                ("https://cdn.example/b.png".into(), false),
            ],
            2,
        );
        assert_eq!(to_load.len(), 2);

        // Evict `b` before its async fetch finishes.
        let (_, evicted) = plan_media_cache(
            &mut cache,
            vec![
                ("https://cdn.example/c.png".into(), false),
                ("https://cdn.example/a.png".into(), false),
            ],
            2,
        );
        assert_eq!(evicted.len(), 1);
        assert_eq!(cache.len(), 2);
        assert!(!cache.contains_key("https://cdn.example/b.png"));

        // Late completion for `b` must be refused and returned so the caller drops it.
        let dropped = finish_media_load(
            &mut cache,
            "https://cdn.example/b.png".into(),
            fake_ready("http://127.0.0.1:1/b"),
            2,
        );
        assert_eq!(cache.len(), 2);
        assert!(!cache.contains_key("https://cdn.example/b.png"));
        assert!(matches!(
            dropped,
            Some(Picture::Ready {
                route: Some(route),
                ..
            }) if route == "http://127.0.0.1:1/b"
        ));
    }

    #[test]
    fn media_cache_clear_evicts_every_entry_for_drop() {
        let mut cache = HashMap::new();
        cache.insert(
            "https://cdn.example/a.png".into(),
            fake_ready("http://127.0.0.1:1/a"),
        );
        cache.insert(
            "https://cdn.example/b.png".into(),
            fake_ready("http://127.0.0.1:1/b"),
        );
        let (to_load, evicted) = plan_media_cache(&mut cache, Vec::new(), 2);
        assert!(to_load.is_empty());
        assert!(cache.is_empty());
        assert_eq!(evicted.len(), 2);
    }

    /// Bug hunt 2026-12-19 #11: Up and Down move the completion selection
    /// through bindings in the completions context, bound after the field's
    /// own Up/Down so they come first whatever the field does with them.
    #[test]
    fn up_and_down_move_the_completion_only_while_completions_show() {
        use gpui::{Action, KeyContext, Keymap, Keystroke};

        actions!(chat_arrow_test, [FieldUp, FieldDown]);

        let mut keymap = Keymap::default();
        // The field's own (gpui-base binds `up`/`down` in `Input`), first,
        // as `videorc_kit::init` runs before `init_composer_keys`.
        keymap.add_bindings([
            KeyBinding::new("up", FieldUp, Some("Input")),
            KeyBinding::new("down", FieldDown, Some("Input")),
        ]);
        keymap.add_bindings(composer_bindings());
        let first = |key: &'static str, stack: &[&str]| -> String {
            let contexts: Vec<KeyContext> = stack
                .iter()
                .map(|ctx| KeyContext::parse(ctx).unwrap())
                .collect();
            let (found, _) =
                keymap.bindings_for_input(&[Keystroke::parse(key).unwrap()], &contexts);
            found.first().unwrap().action().name().to_string()
        };
        let open = ["TabRoot", COMPOSER_COMPLETIONS_CONTEXT, "Input"];
        assert_eq!(first("up", &open), ComposerCompletionPrev.name());
        assert_eq!(first("down", &open), ComposerCompletionNext.name());
        let closed = ["TabRoot", "Input"];
        assert_eq!(first("up", &closed), FieldUp.name());
        assert_eq!(first("down", &closed), FieldDown.name());
    }

    #[test]
    fn completion_steps_wrap_at_both_ends() {
        assert_eq!(step_completion(0, 3, true), 1);
        assert_eq!(step_completion(2, 3, true), 0);
        assert_eq!(step_completion(0, 3, false), 2);
        assert_eq!(step_completion(1, 3, false), 0);
        assert_eq!(step_completion(9, 3, true), 0, "a stale index clamps first");
        assert_eq!(step_completion(0, 0, true), 0);
    }

    /// Bug hunt 2026-12-19 #11: the list floats above the composer, no
    /// taller than the room above it.
    #[test]
    fn the_floating_completions_fit_above_the_composer() {
        assert_eq!(completion_popup_max_height(px(900.)), 384.);
        assert_eq!(completion_popup_max_height(px(300.)), 288.);
        assert_eq!(completion_popup_max_height(px(40.)), 96.);
    }

    /// The composer's completion wrapper around the real kit field.
    struct ArrowRig {
        draft: Entity<InputState>,
        prev: usize,
        next: usize,
    }

    impl Render for ArrowRig {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            div()
                .key_context(COMPOSER_COMPLETIONS_CONTEXT)
                .on_action(cx.listener(|this, _: &ComposerCompletionPrev, _, _| this.prev += 1))
                .on_action(cx.listener(|this, _: &ComposerCompletionNext, _, _| this.next += 1))
                .child(Input::new("chat-draft", &self.draft))
        }
    }

    /// Bug hunt 2026-12-19 #11, end to end through GPUI's dispatch: with the
    /// focus in the single-line kit field, Up and Down reach the composer.
    #[gpui::test]
    fn arrows_in_the_draft_reach_the_completions(cx: &mut TestAppContext) {
        cx.update(|cx| {
            videorc_kit::init(cx);
            init_composer_keys(cx);
        });
        let (view, window) = cx.add_window_view(|window, cx| ArrowRig {
            draft: cx.new(|cx| InputState::new(window, cx)),
            prev: 0,
            next: 0,
        });
        window.run_until_parked();
        window.update(|window, cx| {
            let focus = view.read(cx).draft.read(cx).focus_handle(cx);
            focus.focus(window, cx);
        });
        window.run_until_parked();
        window.simulate_keystrokes("down down up");
        window.run_until_parked();
        let (prev, next) = view.read_with(window, |rig, _| (rig.prev, rig.next));
        assert_eq!((prev, next), (1, 2));
    }

    #[test]
    fn tab_accepts_completion_only_when_completions_context_is_active() {
        use crate::app::tab_focus::{FocusNextControl, FocusPrevControl};
        use gpui::{Action, KeyContext, Keymap, Keystroke};

        actions!(chat_tab_test, [Indent, Outdent]);

        let mut keymap = Keymap::default();
        keymap.add_bindings([
            KeyBinding::new("tab", Indent, Some("Input")),
            KeyBinding::new("shift-tab", Outdent, Some("Input")),
        ]);
        keymap.add_bindings(crate::app::tab_focus::bindings());
        keymap.add_bindings(composer_bindings());

        let first = |key: &'static str, stack: &[&str]| -> String {
            let contexts: Vec<KeyContext> = stack
                .iter()
                .map(|ctx| KeyContext::parse(ctx).unwrap())
                .collect();
            let (found, _) =
                keymap.bindings_for_input(&[Keystroke::parse(key).unwrap()], &contexts);
            found
                .first()
                .expect("a matching binding")
                .action()
                .name()
                .to_string()
        };

        // Completions open: Tab accepts the completion; Shift-Tab still leaves.
        let open_stack = ["TabRoot", COMPOSER_COMPLETIONS_CONTEXT, "Input"];
        assert_eq!(
            first("tab", &open_stack),
            AcceptComposerCompletion.name(),
            "Tab must accept completion over tab_focus when completions are open"
        );
        assert_eq!(
            first("shift-tab", &open_stack),
            FocusPrevControl.name(),
            "Shift-Tab must still move focus back"
        );

        // Completions closed: Tab and Shift-Tab both move focus via tab_focus.
        let closed_stack = ["TabRoot", "Input"];
        assert_eq!(first("tab", &closed_stack), FocusNextControl.name());
        assert_eq!(first("shift-tab", &closed_stack), FocusPrevControl.name());
    }

    #[test]
    fn enter_accepts_completion_only_until_draft_matches_and_completion_values_add_space_for_args()
    {
        let clip = CompletionRow {
            value: "/clip".into(),
            hint: " · Save the last seconds as a clip".into(),
        };
        assert!(should_accept_completion_on_enter("/cl", &clip));
        assert!(!should_accept_completion_on_enter("/clip", &clip));
        assert!(!should_accept_completion_on_enter("  /CLIP ", &clip));
        assert_eq!(completion_draft_value(&clip).as_deref(), Some("/clip"));

        let marker = CompletionRow {
            value: "/marker".into(),
            hint: " [title] · Save a timeline point".into(),
        };
        assert_eq!(completion_draft_value(&marker).as_deref(), Some("/marker "));

        let edit = CompletionRow {
            value: EDIT_CHAT_COMMANDS.into(),
            hint: String::new(),
        };
        assert_eq!(completion_draft_value(&edit), None);
    }

    #[test]
    fn cohost_act_awaits_result_for_working_accepted_and_empty_only() {
        assert!(cohost_act_awaits_result(""));
        assert!(cohost_act_awaits_result("working"));
        assert!(cohost_act_awaits_result("accepted"));
        assert!(!cohost_act_awaits_result("done"));
        assert!(!cohost_act_awaits_result("refused"));
        assert!(!cohost_act_awaits_result("unavailable"));
        assert!(!cohost_act_awaits_result("not-found"));
    }
}
