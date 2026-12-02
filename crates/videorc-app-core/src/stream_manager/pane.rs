//! The chat pane's read side beyond the rows (`chat-pane.tsx`,
//! `lib/stream-manager-chat.ts`, `platform-filter.tsx`,
//! `chat-sign-in-rows.tsx`, the row's ⋯ menu in `comment-row.tsx`):
//!
//! - the filters (plan 055, D3): the platform, mentions of the streamer and
//!   search; Sidekick's Questions join with the Sidekick pane (S3.2d);
//! - the one platform filter for Chat (plan 174 S3.16a, H-19): an All chip
//!   and one icon chip per platform from 640 px, the same choice as a radio
//!   group in the Filters menu below it, and nothing with one platform;
//! - the rows that say a chat needs a sign-in (plan 213 J1, plan 215 A3);
//! - each row's ⋯ menu: Show on stream (or Take off stream), Reply, a link's
//!   Open and Copy, Copy, and Remove from chat last, destructive.

use std::sync::Arc;

use super::copy::START_A_LIVESTREAM;
use super::links::{MAX_MENU_LINKS, chat_links_in};
use super::removal::REMOVE_FROM_CHAT;
use super::rows::comment_mentions;
use crate::buddy::community::about_item;
use crate::chat::model::{LiveChatMessage, LiveChatProviderState};
use crate::chat::view::{self, notice_viewer_words, platform_label};

/// The pane's words.
pub mod copy {
    /// S3.2f (plan 226 D12): the failure rows over the chat.
    pub const FAILURES_LABEL: &str = "Chat command replies that couldn't go out";
    pub fn dismiss_label(line: &str) -> String {
        format!("Dismiss: {line}")
    }
    pub const SHOW_CHAT_FROM: &str = "Show chat from";
    pub const CHAT_FILTERS: &str = "Chat filters";
    pub const FILTERS: &str = "Filters";
    pub const ALL: &str = "All";
    pub const EVERY_PLATFORM: &str = "Every platform";
    pub const MENTIONS: &str = "Mentions";
    pub const MENTIONS_HINT: &str = "Messages that @mention your channel";
    /// S3.2d: Sidekick's Questions filter.
    pub const QUESTIONS: &str = "Questions";
    pub const QUESTIONS_HINT: &str = "Messages behind Sidekick's open questions";
    pub const SEARCH_LABEL: &str = "Search chat";
    pub const SEARCH_PLACEHOLDER: &str = "Search chat…";
    pub const NO_MATCH: &str = "No messages match these filters.";
    pub const SIGN_IN_ROWS: &str = "Chat that needs a sign-in";
    pub const SIGN_IN_TO_VIDEORC: &str = "Sign in to Videorc";
    pub const USE_SIGN_IN: &str = "Use Sign in";
    pub const SHOW_ON_STREAM: &str = "Show on stream";
    pub const TAKE_OFF_STREAM: &str = "Take off stream";
    pub const REPLY: &str = "Reply";
    pub const COPY: &str = "Copy";
    pub const OPEN_LINK: &str = "Open link";
    pub const COPY_LINK: &str = "Copy link";
    pub const OPEN_FAILED: &str = "Couldn't open that link";
    pub const OPEN_FAILED_NEXT: &str = "Copy it and open it in your browser.";
    pub const COPY_LINK_FAILED: &str = "Couldn't copy that link";
    pub const COPY_LINK_FAILED_NEXT: &str = "Select the text and copy it from there.";
    /// `copyChatText`'s default failure (a row's Copy and C).
    pub const COPY_FAILED: &str = "Couldn't copy that.";
}

/// `ChatPaneFilter`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ChatFilter {
    /// `None` is every platform.
    pub platform: Option<String>,
    pub mentions: bool,
    /// S3.2d: the messages behind Sidekick's open questions only, and those
    /// messages as Buddy has them now.
    pub questions: bool,
    pub question_messages: Vec<String>,
    pub search: String,
}

impl ChatFilter {
    /// The chips that are on (the Filters button's count).
    pub fn active_count(&self) -> usize {
        usize::from(self.platform.is_some())
            + usize::from(self.mentions)
            + usize::from(self.questions)
    }

    /// A filter or a search hides some messages.
    pub fn filtering(&self) -> bool {
        self.active_count() > 0 || !self.search.trim().is_empty()
    }

    /// `chatPaneMessages` for one message.
    pub fn shows(&self, message: &LiveChatMessage, mention_names: &[String]) -> bool {
        if message.is_activity_only() {
            return false;
        }
        if self
            .platform
            .as_deref()
            .is_some_and(|platform| message.platform != platform)
        {
            return false;
        }
        if self.questions && !self.question_messages.contains(&message.id) {
            return false;
        }
        if self.mentions && !comment_mentions(message, mention_names) {
            return false;
        }
        let query = self.search.trim().to_lowercase();
        query.is_empty()
            || message.message_text.to_lowercase().contains(&query)
            || message.author_name.to_lowercase().contains(&query)
    }
}

/// `chatPaneMessages`.
pub fn chat_pane_messages<'a>(
    messages: &'a [Arc<LiveChatMessage>],
    filter: &ChatFilter,
    mention_names: &[String],
) -> Vec<&'a Arc<LiveChatMessage>> {
    messages
        .iter()
        .filter(|message| filter.shows(message, mention_names))
        .collect()
}

/// The platforms the filter offers: the destinations', then any a message
/// came from, each once.
pub fn filter_platforms(
    providers: &[LiveChatProviderState],
    messages: &[Arc<LiveChatMessage>],
) -> Vec<String> {
    let mut platforms: Vec<String> = Vec::new();
    for platform in providers
        .iter()
        .map(|provider| &provider.platform)
        .chain(messages.iter().map(|message| &message.platform))
    {
        if !platforms.contains(platform) {
            platforms.push(platform.clone());
        }
    }
    platforms
}

/// `Only YouTube`: a platform chip's tooltip.
pub fn only_platform(platform: &str) -> String {
    format!("Only {}", platform_label(platform))
}

/// One "needs a sign-in" row (`ChatSignInRow`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignInRow {
    pub id: String,
    pub target_id: Option<String>,
    pub platform: String,
    pub message: String,
    /// The Videorc sign-in (true) or the platform's (Use Sign in).
    pub videorc: bool,
}

impl SignInRow {
    /// The button's name: "X: Sign in to Videorc", "X: Use Sign in".
    pub fn button_label(&self) -> String {
        let label = platform_label(&self.platform);
        if self.videorc {
            format!("{label}: Sign in to Videorc")
        } else {
            format!("{label}: Use Sign in")
        }
    }
}

/// `chatSignInRows`: the destinations whose chat only a sign-in brings.
pub fn chat_sign_in_rows(providers: &[LiveChatProviderState]) -> Vec<SignInRow> {
    providers
        .iter()
        .filter_map(|provider| {
            let videorc = provider.read == "needs-videorc-sign-in";
            let platform = provider.read == "needs-sign-in" && provider.target_id.is_some();
            (videorc || platform).then(|| SignInRow {
                id: provider.id.clone(),
                target_id: provider.target_id.clone(),
                platform: provider.platform.clone(),
                message: provider.message.clone(),
                videorc,
            })
        })
        .collect()
}

/// `commentLinkText`: the viewer-written text whose links a row offers.
pub fn comment_link_text(message: &LiveChatMessage) -> Option<String> {
    if message.is_deleted {
        return None;
    }
    if let Some(words) = notice_viewer_words(message) {
        return Some(words);
    }
    matches!(message.event_type.as_str(), "message" | "paid").then(|| message.message_text.clone())
}

/// One item of a row's ⋯ menu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RowAction {
    Highlight,
    Reply,
    About,
    OpenLink(String),
    CopyLink(String),
    Copy,
    Remove,
}

/// One entry: its words, its glyph, and its state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RowMenuItem {
    pub action: RowAction,
    pub label: String,
    /// `livestream`, `send`, `user`, `external-link`, `copy` or `delete`.
    pub icon: &'static str,
    pub destructive: bool,
    pub disabled: bool,
    /// Why it is off (Remove from chat without the permission).
    pub reason: Option<String>,
    /// A hairline above it (the destructive group).
    pub separated: bool,
}

fn item(action: RowAction, label: impl Into<String>, icon: &'static str) -> RowMenuItem {
    RowMenuItem {
        action,
        label: label.into(),
        icon,
        destructive: false,
        disabled: false,
        reason: None,
        separated: false,
    }
}

/// What a row's ⋯ menu offers.
#[derive(Debug, Clone, Copy, Default)]
pub struct RowMenuInputs<'a> {
    pub highlightable: bool,
    pub on_stream: bool,
    pub can_reply: bool,
    /// When the row belongs to a remembered viewer (`chat_row_person`), offer
    /// "About {name}" to open the person card.
    pub about_name: Option<&'a str>,
    /// Remove from chat can run (`rowRemoval`'s `onRemove`).
    pub removable: bool,
    /// Why Remove from chat is off; the item stays, disabled.
    pub remove_reason: Option<&'a str>,
}

/// `commentRowMenu`: the stream toggle says "Take off stream", never
/// "Remove": only the irreversible item may say remove. Copy and the links
/// stay in History too.
pub fn row_menu(message: &LiveChatMessage, inputs: RowMenuInputs<'_>) -> Vec<RowMenuItem> {
    let mut items = Vec::new();
    if inputs.highlightable {
        items.push(item(
            RowAction::Highlight,
            if inputs.on_stream {
                copy::TAKE_OFF_STREAM
            } else {
                copy::SHOW_ON_STREAM
            },
            "livestream",
        ));
    }
    if inputs.can_reply && can_reply_to(message) {
        items.push(item(RowAction::Reply, copy::REPLY, "send"));
    }
    if let Some(name) = inputs.about_name {
        items.push(item(RowAction::About, about_item(name), "user"));
    }
    let links = comment_link_text(message)
        .map(|text| chat_links_in(&text))
        .unwrap_or_default();
    let named = links.len() > 1;
    for link in links.into_iter().take(MAX_MENU_LINKS) {
        items.push(item(
            RowAction::OpenLink(link.href.clone()),
            if named {
                format!("Open {}", link.host)
            } else {
                copy::OPEN_LINK.to_string()
            },
            "external-link",
        ));
        items.push(item(
            RowAction::CopyLink(link.href.clone()),
            if named {
                format!("Copy {} link", link.host)
            } else {
                copy::COPY_LINK.to_string()
            },
            "copy",
        ));
    }
    items.push(item(RowAction::Copy, copy::COPY, "copy"));
    if inputs.removable || inputs.remove_reason.is_some() {
        items.push(RowMenuItem {
            destructive: true,
            disabled: !inputs.removable,
            reason: inputs.remove_reason.map(str::to_string),
            separated: true,
            ..item(RowAction::Remove, REMOVE_FROM_CHAT, "delete")
        });
    }
    items
}

/// The ⋯ trigger's name: "Actions for Ada's message".
pub fn row_menu_label(author: &str) -> String {
    format!("Actions for {author}'s message")
}

/// "name: words" for Copy and C.
pub fn copy_text(message: &LiveChatMessage) -> String {
    format!("{}: {}", message.author_name, message.message_text)
}

/// Electron's `CHAT_BOTTOM_THRESHOLD_PX`: within 64 px of the bottom counts as
/// pinned to the newest message.
pub const CHAT_BOTTOM_THRESHOLD_PX: f32 = 64.0;

/// Whether the chat overlay is shown on stream in `overlays.layout`.
pub fn chat_show_on_stream(layout: &serde_json::Value) -> bool {
    layout
        .pointer("/chat/showOnStream")
        .and_then(serde_json::Value::as_bool)
        == Some(true)
}

/// Providers shown under the empty chat body: live providers that do not
/// already have their own sign-in row above the list (`remainingProviders`).
pub fn remaining_empty_providers(
    providers: &[LiveChatProviderState],
    sign_in_rows: &[SignInRow],
) -> Vec<LiveChatProviderState> {
    providers
        .iter()
        .filter(|provider| !sign_in_rows.iter().any(|row| row.id == provider.id))
        .cloned()
        .collect()
}

/// The empty chat body's description (`chat-pane.tsx`, P965):
/// - off-air: "Start a livestream to see chat here."
/// - live with no remaining chat providers: "No destination on this livestream has chat."
/// - live with a provider notice (failed/missing-scope/unavailable/unsupported): that notice
/// - otherwise: "Chat is connected. New messages appear here."
pub fn empty_chat_message(live: bool, remaining: &[LiveChatProviderState]) -> String {
    if !live {
        return START_A_LIVESTREAM.to_string();
    }
    if remaining.is_empty() {
        return view::copy::NO_CHAT.to_string();
    }
    if let Some(notice) = view::provider_notice(remaining) {
        let trimmed = notice.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    view::copy::CONNECTED.to_string()
}

/// Keyboard navigation move inside the focused chat list (`Up`/`Down`/`Home`/`End`, P966).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChatRowMove {
    Previous,
    Next,
    First,
    Last,
}

/// Resolves the active row index from the visible row ids, defaulting to the
/// newest (last) row when nothing is selected or the previous active id left
/// the filtered view.
pub fn resolve_active_index(ids: &[&str], active_id: Option<&str>) -> Option<usize> {
    if ids.is_empty() {
        return None;
    }
    active_id
        .and_then(|id| ids.iter().position(|candidate| *candidate == id))
        .or_else(|| Some(ids.len() - 1))
}

/// Next active message id for `Up`/`Down`/`Home`/`End` navigation (clamped at ends).
pub fn chat_row_after_move(
    ids: &[&str],
    active_id: Option<&str>,
    mv: ChatRowMove,
) -> Option<String> {
    let current = resolve_active_index(ids, active_id)?;
    let next = match mv {
        ChatRowMove::Previous => current.saturating_sub(1),
        ChatRowMove::Next => (current + 1).min(ids.len() - 1),
        ChatRowMove::First => 0,
        ChatRowMove::Last => ids.len() - 1,
    };
    ids.get(next).map(|id| (*id).to_string())
}

/// Whether `Reply` (menu or `R`) applies to a row: viewer message or paid row.
pub fn can_reply_to(message: &LiveChatMessage) -> bool {
    matches!(message.event_type.as_str(), "message" | "paid")
}

/// `@author ` prefill inserted when replying to a chat row (`R` or Reply menu item).
pub fn reply_prefill(author: &str) -> String {
    let trimmed = author.trim();
    if trimmed.is_empty() {
        String::new()
    } else if trimmed.starts_with('@') {
        format!("{trimmed} ")
    } else {
        format!("@{trimmed} ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(id: &str, platform: &str, author: &str, text: &str) -> Arc<LiveChatMessage> {
        Arc::new(LiveChatMessage {
            id: id.into(),
            session_id: "s".into(),
            platform: platform.into(),
            author_name: author.into(),
            message_text: text.into(),
            event_type: "message".into(),
            ..LiveChatMessage::default()
        })
    }

    // `stream-manager-chat.test.ts`.
    #[test]
    fn the_filters_narrow_by_platform_mention_and_search() {
        let messages = vec![
            message("1", "youtube", "Ada", "hello @orc"),
            message("2", "twitch", "Bo", "Ship it"),
            Arc::new(LiveChatMessage {
                event_type: "follow".into(),
                ..(*message("3", "twitch", "Cy", "")).clone()
            }),
        ];
        let names = ["orc".to_string()];
        let all = ChatFilter::default();
        assert_eq!(
            chat_pane_messages(&messages, &all, &names).len(),
            2,
            "no follows"
        );
        assert!(!all.filtering());
        let twitch = ChatFilter {
            platform: Some("twitch".into()),
            ..ChatFilter::default()
        };
        assert_eq!(chat_pane_messages(&messages, &twitch, &names)[0].id, "2");
        assert_eq!(twitch.active_count(), 1);
        let mentions = ChatFilter {
            mentions: true,
            ..ChatFilter::default()
        };
        assert_eq!(chat_pane_messages(&messages, &mentions, &names)[0].id, "1");
        let search = ChatFilter {
            search: " BO ".into(),
            ..ChatFilter::default()
        };
        assert_eq!(chat_pane_messages(&messages, &search, &names)[0].id, "2");
        assert!(search.filtering());
        assert_eq!(filter_platforms(&[], &messages), ["youtube", "twitch"]);
    }

    #[test]
    fn a_rows_menu_offers_its_links_and_removal_last() {
        let row = message("1", "twitch", "Ada", "see videorc.com and docs.videorc.com");
        let menu = row_menu(
            &row,
            RowMenuInputs {
                highlightable: true,
                on_stream: true,
                can_reply: true,
                about_name: Some("Ada"),
                removable: false,
                remove_reason: Some("Reconnect Twitch to remove messages"),
            },
        );
        let labels: Vec<&str> = menu.iter().map(|item| item.label.as_str()).collect();
        assert_eq!(
            labels,
            [
                "Take off stream",
                "Reply",
                "About Ada",
                "Open videorc.com",
                "Copy videorc.com link",
                "Open docs.videorc.com",
                "Copy docs.videorc.com link",
                "Copy",
                "Remove from chat"
            ]
        );
        let remove = menu.last().unwrap();
        assert!(remove.destructive && remove.disabled && remove.separated);
        let plain = row_menu(&message("2", "x", "Bo", "hi"), RowMenuInputs::default());
        assert_eq!(plain.len(), 1, "History: Copy alone");
        assert_eq!(row_menu_label("Ada"), "Actions for Ada's message");
    }

    #[test]
    fn a_sign_in_row_names_its_door() {
        let providers = [
            LiveChatProviderState {
                id: "x1".into(),
                platform: "x".into(),
                read: "needs-videorc-sign-in".into(),
                message: "Sign in to Videorc to read X chat.".into(),
                ..LiveChatProviderState::default()
            },
            LiveChatProviderState {
                id: "x2".into(),
                platform: "x".into(),
                read: "needs-sign-in".into(),
                target_id: Some("t".into()),
                ..LiveChatProviderState::default()
            },
            LiveChatProviderState {
                id: "x3".into(),
                platform: "x".into(),
                read: "needs-sign-in".into(),
                ..LiveChatProviderState::default()
            },
        ];
        let rows = chat_sign_in_rows(&providers);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].button_label(), "X: Sign in to Videorc");
        assert_eq!(rows[1].button_label(), "X: Use Sign in");
    }

    #[test]
    fn empty_chat_message_and_remaining_providers_match_live_states() {
        assert_eq!(
            empty_chat_message(false, &[]),
            "Start a livestream to see chat here."
        );
        assert_eq!(
            empty_chat_message(true, &[]),
            "No destination on this livestream has chat."
        );
        let providers = [
            LiveChatProviderState {
                id: "yt-1".into(),
                platform: "youtube".into(),
                state: "connected".into(),
                read: "ready".into(),
                write: "ready".into(),
                ..LiveChatProviderState::default()
            },
            LiveChatProviderState {
                id: "x-1".into(),
                platform: "x".into(),
                state: "waiting".into(),
                read: "needs-videorc-sign-in".into(),
                message: "Sign in to Videorc to read X chat.".into(),
                ..LiveChatProviderState::default()
            },
        ];
        let sign_ins = chat_sign_in_rows(&providers);
        let remaining = remaining_empty_providers(&providers, &sign_ins);
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].id, "yt-1");
        assert_eq!(
            empty_chat_message(true, &remaining),
            "Chat is connected. New messages appear here."
        );
        let failed = [LiveChatProviderState {
            id: "tw-1".into(),
            platform: "twitch".into(),
            state: "failed".into(),
            read: "failed".into(),
            message: "Twitch chat disconnected.".into(),
            ..LiveChatProviderState::default()
        }];
        assert_eq!(
            empty_chat_message(true, &failed),
            "Twitch chat disconnected."
        );
    }

    #[test]
    fn chat_row_navigation_and_reply_prefill_behave_cleanly() {
        let ids = ["m1", "m2", "m3"];
        assert_eq!(resolve_active_index(&ids, None), Some(2));
        assert_eq!(resolve_active_index(&ids, Some("missing")), Some(2));
        assert_eq!(
            chat_row_after_move(&ids, None, ChatRowMove::Previous).as_deref(),
            Some("m2")
        );
        assert_eq!(
            chat_row_after_move(&ids, Some("m1"), ChatRowMove::Previous).as_deref(),
            Some("m1")
        );
        assert_eq!(
            chat_row_after_move(&ids, Some("m1"), ChatRowMove::Last).as_deref(),
            Some("m3")
        );
        assert_eq!(
            chat_row_after_move(&ids, Some("m3"), ChatRowMove::First).as_deref(),
            Some("m1")
        );
        assert_eq!(reply_prefill("Ada"), "@Ada ");
        assert_eq!(reply_prefill("@Ada"), "@Ada ");
        assert_eq!(reply_prefill("  "), "");
        assert!(chat_show_on_stream(&serde_json::json!({
            "chat": { "showOnStream": true }
        })));
        assert!(!chat_show_on_stream(&serde_json::json!({
            "chat": { "showOnStream": false }
        })));
    }
}
