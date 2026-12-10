//! Sidekick's cards in the Stream Manager's Sidekick pane (P992–P1000):
//! what Sidekick heard and did (the strip), the chooser or "show it
//! anyway?", the links viewers made, what it is about to remove, what it
//! wants to post as you, the milestone welcomes, and the permission rows.
//! Electron's `BuddyCardsArea`, `BuddyCard`, `CommandCards`,
//! `RemovalCards`, `BuddyUtteranceCards`, `LinkMadeCards` and
//! `RemoveMessagesReconnectRows`.
//!
//! Every card is one [`Card`]: built from the engine's state (a pure step,
//! [`build`], with its tests), drawn on one Alert, answered by one
//! [`CardAction`]. A card answers its own keys when it has the keyboard (↵
//! its primary, Esc ⌫ Delete its decline, 1 to 3 a pick); the window gives
//! the topmost card the keys while nothing else has the keyboard
//! ([`SidekickPane::window_key`]), a command first, then a removal, then a
//! proposed post.
//!
//! Nothing here posts to chat on its own: a proposed post goes only when
//! its card is answered with Send.

use std::collections::{HashMap, HashSet};

use chrono::{DateTime, Utc};
use gpui::{
    AnyElement, Context, FocusHandle, IntoElement, KeyDownEvent, SharedString, Window, div,
    prelude::*, px,
};
use serde_json::json;
use videorc_app_core::chat::model::LiveChatProviderState;
use videorc_app_core::livestream::accounts::{permission_reconnect_scopes, platform_label};
use videorc_app_core::stream_manager::buddy::{
    CohostCommandTarget, CohostLinkMade, CohostState, CohostUtterance, CohostUtteranceMilestone,
    cards_waiting, command_card_label, command_chooser, command_confirm, command_strip,
    removal_card_label, utterance_card_label,
};
use videorc_app_core::stream_manager::cards::{
    self as cards, CardAnswer, CardKey, CardKind, KeyFocus,
};
use videorc_app_core::stream_manager::removal::{
    ModerationOperation, RemovalCard, RemovalResult, removal_pane,
};
use videorc_app_core::user_error::{Failure, UserErrorContext, toast_user_error};
use videorc_kit::alert::Alert;
use videorc_kit::badge::{Badge, BadgeVariant};
use videorc_kit::button::{Button, ButtonSize, ButtonVariant};
use videorc_kit::icon::IconName;
use videorc_kit::label::static_text_with_id;
use videorc_kit::platform_glyph::PlatformMark;
use videorc_kit::shortcut_keys::ShortcutKeys;
use videorc_kit::tabular_nums::TabularNums;
use videorc_kit::theme::{self, TypeScale, hsla};
use videorc_kit::tokens::text;

use super::cohost::SidekickEvent;
use super::rows::chat_platform;
use super::sidekick::SidekickPane;

/// The capped region's height (`max-h-64`).
const AREA_MAX_H: f32 = 256.;
/// A platform's mark in a card (`ChatPlatformIcon`, `size-3.5`).
const MARK_PX: f32 = 14.;

const REMOVE_IT: UserErrorContext = UserErrorContext {
    action: "remove",
    object: "the message",
};
const KEEP_IT: UserErrorContext = UserErrorContext {
    action: "keep",
    object: "the message",
};
const ANSWER_SIDEKICK: UserErrorContext = UserErrorContext {
    action: "answer",
    object: "Sidekick",
};
const SEND_POST: UserErrorContext = UserErrorContext {
    action: "send",
    object: "that post",
};
const DISMISS_POST: UserErrorContext = UserErrorContext {
    action: "dismiss",
    object: "that post",
};
const UNDO_LINK: UserErrorContext = UserErrorContext {
    action: "undo",
    object: "the link",
};

/// What a card's button, or its key, does.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum CardAction {
    CommandChoose { command: String, index: usize },
    CommandConfirm { command: String },
    CommandCancel { command: String },
    RemovalConfirm { operation: String },
    RemovalCancel { operation: String },
    UtteranceSend { utterance: String },
    UtteranceDismiss { utterance: String },
    ShowMilestone { milestone: CohostUtteranceMilestone },
    LinkUndo { link: CohostLinkMade },
    LinkKeep { id: String },
    Reconnect { platform: &'static str },
}

/// A card's one button.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct CardButton {
    pub label: &'static str,
    pub variant: CardVariant,
    pub action: CardAction,
}

/// The button's weight, as the card's mode gives it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CardVariant {
    Secondary,
    Destructive,
    Ghost,
    Outline,
}

impl CardVariant {
    fn button(self) -> ButtonVariant {
        match self {
            Self::Secondary => ButtonVariant::Secondary,
            Self::Destructive => ButtonVariant::Destructive,
            Self::Ghost => ButtonVariant::Ghost,
            Self::Outline => ButtonVariant::Outline,
        }
    }
}

/// One comment a chooser offers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Candidate {
    pub key: String,
    pub platform: String,
    pub author: String,
    pub excerpt: String,
}

/// What a card says under its title.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Body {
    /// A comment: who, where, and what it said.
    Target {
        platform: String,
        author: String,
        reason: Option<String>,
        excerpt: String,
        note: Option<&'static str>,
    },
    Candidates(Vec<Candidate>),
    Text(String),
}

/// One card that waits on the streamer.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Card {
    /// The kind whose keys this card answers; `None` for a card with none.
    pub kind: Option<CardKind>,
    pub id: String,
    pub glyph: IconName,
    /// The card's accessible name.
    pub label: String,
    pub title: String,
    pub timer: Option<String>,
    pub busy: bool,
    /// Show the key chips: this is the card the window's keys answer.
    pub keys: bool,
    pub body: Body,
    pub primary: Option<CardButton>,
    pub decline: Option<CardButton>,
    /// The chooser's picks, 1 to 3.
    pub picks: Vec<CardAction>,
}

/// A line under the cards: a post Sidekick made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct RecentLine {
    pub id: String,
    pub trigger: &'static str,
    pub text: String,
    pub status: &'static str,
    pub failed: bool,
}

/// Everything the cards area shows.
#[derive(Debug, Clone, Default, PartialEq)]
pub(super) struct Built {
    pub strip: Option<videorc_app_core::stream_manager::buddy::CommandStrip>,
    pub cards: Vec<Card>,
    pub results: Vec<RemovalResult>,
    pub recent: Vec<RecentLine>,
    /// The cards waiting, for "N waiting" and the polite announcements
    /// (id, words).
    pub notices: Vec<(String, String)>,
    /// The milestone cards come first among the posts.
    pub milestones: usize,
}

impl Built {
    /// Something to show (`buddyCardsActive || recentUtterances`).
    pub fn active(&self) -> bool {
        self.strip.is_some()
            || !self.cards.is_empty()
            || !self.results.is_empty()
            || !self.recent.is_empty()
    }

    /// A card that waits, a result or the strip: what keeps Sidekick
    /// forward (`buddyCardsActive`, without the quiet recent lines and the
    /// milestone welcomes).
    pub fn cards_active(&self) -> bool {
        self.strip.is_some() || !self.notices.is_empty() || !self.results.is_empty()
    }

    /// The kinds with an open card, for the window's keys.
    pub fn open_kinds(&self) -> Vec<CardKind> {
        self.cards.iter().filter_map(|card| card.kind).collect()
    }

    /// The ids that bring Sidekick forward once each: a command, a removal
    /// or a proposed post (a link card never moves the panes).
    pub fn reveal_ids(&self) -> Vec<String> {
        self.notices
            .iter()
            .filter(|(id, _)| !id.starts_with("link:"))
            .map(|(id, _)| id.clone())
            .collect()
    }
}

/// What [`build`] reads.
pub(super) struct Input<'a> {
    pub state: &'a CohostState,
    pub operations: &'a [ModerationOperation],
    /// The live snapshot's chats, as (id, platform).
    pub destinations: &'a [(String, String)],
    pub command_answering: Option<&'a str>,
    pub removal_answering: &'a [String],
    pub kept_links: &'a HashSet<String>,
    pub utterance_pending: bool,
    pub name: Option<&'a str>,
    pub now: DateTime<Utc>,
    /// A livestream is on air: cards exist only then.
    pub live: bool,
}

fn target_body(target: &CohostCommandTarget) -> Body {
    Body::Target {
        platform: target.platform.clone(),
        author: target.author_name.clone(),
        reason: None,
        excerpt: target.excerpt.trim().to_string(),
        note: None,
    }
}

fn removal_card_view(card: &RemovalCard, topmost: bool) -> Card {
    let confirm_primary = card.primary == "confirm";
    Card {
        kind: Some(CardKind::Removal),
        id: card.operation_id.clone(),
        glyph: IconName::Trash,
        label: format!(
            "Remove {}'s message from {}?",
            card.author_name, card.platform_label
        ),
        title: card.title.clone(),
        timer: card.timer.clone(),
        busy: card.busy,
        keys: topmost && !card.busy,
        body: Body::Target {
            platform: card.platform.clone(),
            author: card.author_name.clone(),
            reason: card.reason.clone(),
            excerpt: card.excerpt.clone(),
            note: card.note,
        },
        primary: Some(CardButton {
            label: card.confirm_label,
            variant: if confirm_primary {
                CardVariant::Destructive
            } else {
                CardVariant::Ghost
            },
            action: CardAction::RemovalConfirm {
                operation: card.operation_id.clone(),
            },
        }),
        decline: Some(CardButton {
            label: cards::COMMAND_CANCEL,
            variant: if confirm_primary {
                CardVariant::Ghost
            } else {
                CardVariant::Secondary
            },
            action: CardAction::RemovalCancel {
                operation: card.operation_id.clone(),
            },
        }),
        picks: Vec::new(),
    }
}

/// The cards, in Electron's order: the strip, the viewers' links, a voice
/// command's chooser or card, the removals with their results, then the
/// posts (milestones first, then what waits, then the last few said).
pub(super) fn build(input: &Input<'_>) -> Built {
    let mut built = Built::default();
    if !input.live {
        return built;
    }
    let now_ms = input.now.timestamp_millis();
    let state = input.state;
    let command = state.command.as_ref();
    built.strip = command_strip(command, input.now);

    // The viewers' `!link`s, minus the ones kept here.
    for link in state
        .link_made
        .iter()
        .filter(|link| !input.kept_links.contains(&cards::link_made_id(link)))
    {
        let id = cards::link_made_id(link);
        let title = cards::link_made_title(link);
        built.notices.push((id.clone(), title.clone()));
        built.cards.push(Card {
            kind: None,
            id: id.clone(),
            glyph: IconName::LinkSimple,
            label: title.clone(),
            title,
            timer: None,
            busy: false,
            keys: false,
            body: Body::Text(cards::LINK_MADE_BODY.to_string()),
            primary: Some(CardButton {
                label: cards::LINK_UNDO,
                variant: CardVariant::Secondary,
                action: CardAction::LinkUndo { link: link.clone() },
            }),
            decline: Some(CardButton {
                label: cards::LINK_KEEP,
                variant: CardVariant::Ghost,
                action: CardAction::LinkKeep { id },
            }),
            picks: Vec::new(),
        });
    }

    // A voice command: a chooser, or the card for a comment Sidekick
    // flagged. Never both.
    if let Some(chooser) = command_chooser(command, input.now) {
        let candidates: Vec<Candidate> = chooser
            .candidates
            .iter()
            .map(|candidate| Candidate {
                key: candidate.key.clone(),
                platform: candidate.platform.clone(),
                author: candidate.author_name.clone(),
                excerpt: candidate.excerpt.clone(),
            })
            .collect();
        built.notices.push((
            chooser.command_id.clone(),
            command_card_label(true).to_string(),
        ));
        built.cards.push(Card {
            kind: Some(CardKind::Command),
            id: chooser.command_id.clone(),
            glyph: IconName::Sparkle,
            label: cards::COMMAND_CHOOSER_LABEL.to_string(),
            title: chooser.title.clone(),
            timer: chooser.timer.clone(),
            busy: false,
            keys: true,
            body: Body::Candidates(candidates),
            primary: None,
            decline: Some(CardButton {
                label: cards::COMMAND_CANCEL,
                variant: CardVariant::Ghost,
                action: CardAction::CommandCancel {
                    command: chooser.command_id.clone(),
                },
            }),
            picks: chooser
                .candidates
                .iter()
                .map(|candidate| CardAction::CommandChoose {
                    command: chooser.command_id.clone(),
                    index: candidate.index,
                })
                .collect(),
        });
    } else if let Some(confirm) = command_confirm(
        command,
        input.now,
        command.is_some_and(|command| Some(command.id.as_str()) == input.command_answering),
    ) {
        let (label, primary) = match confirm.kind.as_str() {
            "act" => ("Sidekick asks first", "Yes"),
            "remember" => ("Remember this?", "Save"),
            _ => ("Show this comment on stream?", "Show"),
        };
        built.notices.push((
            confirm.command_id.clone(),
            command_card_label(false).to_string(),
        ));
        built.cards.push(Card {
            kind: Some(CardKind::Command),
            id: confirm.command_id.clone(),
            glyph: IconName::Eye,
            label: label.to_string(),
            title: confirm.title.clone(),
            timer: confirm.timer.clone(),
            busy: confirm.busy,
            keys: !confirm.busy,
            body: confirm
                .target
                .as_ref()
                .map(target_body)
                .unwrap_or_else(|| Body::Text(String::new())),
            primary: Some(CardButton {
                label: primary,
                variant: CardVariant::Secondary,
                action: CardAction::CommandConfirm {
                    command: confirm.command_id.clone(),
                },
            }),
            decline: Some(CardButton {
                label: cards::COMMAND_CANCEL,
                variant: CardVariant::Ghost,
                action: CardAction::CommandCancel {
                    command: confirm.command_id.clone(),
                },
            }),
            picks: Vec::new(),
        });
    }

    // What Sidekick is about to remove because you asked.
    let removals = removal_pane(input.operations, now_ms, input.removal_answering);
    let topmost = removals
        .cards
        .iter()
        .find(|card| !card.busy)
        .map(|card| card.operation_id.clone());
    for card in &removals.cards {
        built.notices.push((
            card.operation_id.clone(),
            removal_card_label(&card.author_name, card.timer.as_deref()),
        ));
        built.cards.push(removal_card_view(
            card,
            topmost.as_deref() == Some(card.operation_id.as_str()),
        ));
    }
    built.results = removals.results;

    // What Sidekick wants to post as you: a milestone welcome is the
    // person's card, never the message text.
    for utterance in cards::open_milestone_utterances(&state.utterances, now_ms) {
        let Some(milestone) = utterance.milestone.clone() else {
            continue;
        };
        built.milestones += 1;
        built.cards.push(Card {
            kind: None,
            id: format!("milestone-{}", utterance.id),
            glyph: IconName::Sparkle,
            label: format!("{}'s milestone", milestone.name),
            title: format!("{} · {}", milestone.name, milestone.label),
            timer: None,
            busy: input.utterance_pending,
            keys: false,
            body: Body::Text(utterance.text.clone()),
            primary: Some(CardButton {
                label: cards::MILESTONE_SHOW,
                variant: CardVariant::Secondary,
                action: CardAction::ShowMilestone { milestone },
            }),
            decline: None,
            picks: Vec::new(),
        });
    }
    let proposed = cards::open_proposed_utterances(&state.utterances, now_ms);
    let newest = proposed.last().map(|utterance| utterance.id.clone());
    for utterance in &proposed {
        built
            .notices
            .push((utterance.id.clone(), utterance_card_label(input.name)));
        built
            .cards
            .push(utterance_card(utterance, newest.as_deref(), input, now_ms));
    }
    built.recent = cards::recent_utterances(&state.utterances)
        .into_iter()
        .map(|utterance| RecentLine {
            id: utterance.id.clone(),
            trigger: videorc_app_core::stream_manager::buddy::utterance_trigger_label(
                &utterance.trigger.kind,
            ),
            text: utterance.text.clone(),
            status: cards::utterance_status_label(&utterance.status),
            failed: utterance.status == "failed",
        })
        .collect();
    built
}

fn utterance_card(
    utterance: &CohostUtterance,
    newest: Option<&str>,
    input: &Input<'_>,
    now_ms: i64,
) -> Card {
    Card {
        kind: Some(CardKind::Utterance),
        id: utterance.id.clone(),
        glyph: IconName::Sparkle,
        label: format!(
            "{} wants to post",
            videorc_app_core::stream_manager::buddy::display_name(input.name)
        ),
        title: cards::utterance_title(utterance, input.destinations),
        timer: utterance
            .expires_at
            .as_deref()
            .and_then(|expires| cards::utterance_seconds_left(expires, now_ms)),
        busy: input.utterance_pending,
        keys: newest == Some(utterance.id.as_str()),
        body: Body::Text(utterance.text.clone()),
        primary: Some(CardButton {
            label: cards::UTTERANCE_SEND,
            variant: CardVariant::Secondary,
            action: CardAction::UtteranceSend {
                utterance: utterance.id.clone(),
            },
        }),
        decline: Some(CardButton {
            label: cards::UTTERANCE_DISMISS,
            variant: CardVariant::Ghost,
            action: CardAction::UtteranceDismiss {
                utterance: utterance.id.clone(),
            },
        }),
        picks: Vec::new(),
    }
}

/// The destinations a post can reach: the live snapshot's chats.
pub(super) fn destinations(providers: &[LiveChatProviderState]) -> Vec<(String, String)> {
    providers
        .iter()
        .map(|provider| (provider.id.clone(), provider.platform.clone()))
        .collect()
}

/// What a key on a card does: the answer, and the card's action for it.
pub(super) fn key_action(
    card: &Card,
    key: CardKey,
    focus: KeyFocus,
    modified: bool,
    repeat: bool,
) -> Option<CardAction> {
    if card.busy {
        return None;
    }
    match cards::card_key_answer(
        key,
        focus,
        modified,
        repeat,
        card.picks.len(),
        card.primary.is_some(),
    )? {
        CardAnswer::Primary => card.primary.as_ref().map(|button| button.action.clone()),
        CardAnswer::Decline => card.decline.as_ref().map(|button| button.action.clone()),
        CardAnswer::Pick(index) => card.picks.get(index).cloned(),
    }
}

/// A keystroke as a card key.
pub(super) fn card_key(key: &str) -> Option<CardKey> {
    match key {
        "enter" => Some(CardKey::Enter),
        "escape" => Some(CardKey::Escape),
        "backspace" => Some(CardKey::Backspace),
        "delete" => Some(CardKey::Delete),
        other => cards::pick_key(other),
    }
}

/// The topmost card of the kind that takes a window key.
pub(super) fn window_card(built: &Built, sidekick_visible: bool) -> Option<&Card> {
    let open: Vec<CardKind> = built
        .open_kinds()
        .into_iter()
        // A post behind a tab never takes ↵ from whatever the streamer is
        // doing.
        .filter(|kind| *kind != CardKind::Utterance || sidekick_visible)
        .collect();
    let kind = cards::key_taker(&open)?;
    let mut of_kind = built.cards.iter().filter(|card| card.kind == Some(kind));
    match kind {
        // The topmost removal is the first that is not already answering;
        // a post's keys go to the newest.
        CardKind::Removal => of_kind.find(|card| card.keys),
        CardKind::Utterance => of_kind.rev().find(|card| card.keys),
        CardKind::Command => of_kind.next(),
    }
}

/// Where the cards' own state lives beside the engine's.
#[derive(Default)]
pub(super) struct CardsState {
    pub operations: Vec<ModerationOperation>,
    pub command_answering: Option<String>,
    pub removal_answering: Vec<String>,
    pub kept_links: HashSet<String>,
    pub link_busy: Option<String>,
    pub utterance_pending: bool,
    pub focus: HashMap<String, FocusHandle>,
    /// Cards already announced, for the polite line.
    pub announced: HashSet<String>,
    pub announcement: String,
}

impl SidekickPane {
    /// The cards now, from the engine's state and the removal ledger.
    pub(super) fn built_cards(&self) -> Built {
        let chat = self.studio.live_chat_now();
        #[allow(unused_mut)]
        let mut destinations = destinations(&chat.providers);
        #[cfg(debug_assertions)]
        if destinations.is_empty() && self.state.session_id.as_deref() == Some("seed-session-1") {
            destinations.push(("dest-twitch".to_string(), "twitch".to_string()));
        }
        build(&Input {
            state: &self.state,
            operations: &self.cards.operations,
            destinations: &destinations,
            command_answering: self.cards.command_answering.as_deref(),
            removal_answering: &self.cards.removal_answering,
            kept_links: &self.cards.kept_links,
            utterance_pending: self.cards.utterance_pending,
            name: self.avatar_name.as_deref(),
            now: Utc::now(),
            live: self.chat_session().is_some(),
        })
    }

    /// What the window reads to bring Sidekick forward: the ids of the
    /// cards that wait, and whether any card or result is up.
    pub(super) fn reveal_state(&self) -> (Vec<String>, bool) {
        let built = self.built_cards();
        (built.reveal_ids(), built.cards_active())
    }

    /// The reconnect rows: a platform whose chat can't remove messages
    /// until its account is reconnected (live only).
    pub(super) fn reconnect_platforms(&self) -> Vec<&'static str> {
        #[cfg(debug_assertions)]
        if !self.seed_reconnect_platforms.is_empty() {
            return self
                .seed_reconnect_platforms
                .iter()
                .filter_map(|p| match p.as_str() {
                    "twitch" => Some("twitch"),
                    "youtube" => Some("youtube"),
                    _ => None,
                })
                .collect();
        }
        let chat = self.studio.live_chat_now();
        if chat.session_id.is_none() {
            return Vec::new();
        }
        cards::remove_messages_reconnect_platforms(&chat.providers)
    }

    /// A card's focus: one per card, kept while it lasts.
    fn card_focus(&mut self, id: &str, cx: &mut Context<Self>) -> FocusHandle {
        self.cards
            .focus
            .entry(id.to_string())
            .or_insert_with(|| cx.focus_handle())
            .clone()
    }

    /// Announce the cards not announced yet, once each (`aria-live`).
    pub(super) fn announce_cards(&mut self, built: &Built) {
        let fresh: Vec<&str> = built
            .notices
            .iter()
            .filter(|(id, _)| !self.cards.announced.contains(id))
            .map(|(_, label)| label.as_str())
            .collect();
        if !fresh.is_empty() {
            self.cards.announcement = fresh.join(". ");
        }
        for (id, _) in &built.notices {
            self.cards.announced.insert(id.clone());
        }
        // A card that is gone stops holding its focus.
        let alive: HashSet<&str> = built.cards.iter().map(|card| card.id.as_str()).collect();
        self.cards.focus.retain(|id, _| alive.contains(id.as_str()));
    }

    /// "N waiting" and the polite line, the strip, the cards and the lines
    /// under them, in one capped scroll region.
    pub(super) fn cards_area(
        &mut self,
        built: &Built,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !built.active() {
            return None;
        }
        let t = theme::resolve(None, window, cx);
        let muted = hsla(t.muted_foreground);
        let border = hsla(t.border);
        let mut stack = div().flex().flex_col().gap(px(8.)).p(px(8.));
        if let Some(strip) = built.strip.as_ref() {
            stack = stack.child(self.strip(strip, muted, window, cx));
        }
        let waiting = cards_waiting(built.notices.len());
        for card in &built.cards {
            let element = self.card(card, window, cx);
            stack = stack.child(element);
        }
        for result in &built.results {
            stack = stack.child(removal_result(result, muted));
        }
        let recent = (!built.recent.is_empty()).then(|| recent_lines(&built.recent, muted));
        Some(
            div()
                .id("buddy-cards")
                .flex()
                .flex_shrink(1.0)
                .min_h(px(0.))
                .overflow_hidden()
                .flex_col()
                .border_b_1()
                .border_color(border)
                .children(waiting.map(|waiting| waiting_line(waiting, muted)))
                .child(
                    div()
                        .id("buddy-cards-scroll")
                        .flex_1()
                        .min_h(px(0.))
                        .max_h(px(AREA_MAX_H))
                        .overflow_y_scroll()
                        .child(stack)
                        .children(recent),
                )
                .child(cards_announcement(self.cards.announcement.clone()))
                .into_any_element(),
        )
    }

    /// "Heard: “…”", then what Sidekick did (`CommandStrip`).
    fn strip(
        &self,
        strip: &videorc_app_core::stream_manager::buddy::CommandStrip,
        muted: gpui::Hsla,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = theme::resolve(None, window, cx);
        let ink = hsla(t.foreground);
        div()
            .id("command-strip")
            .flex()
            .flex_none()
            .items_center()
            .gap(px(6.))
            .min_w(px(0.))
            .type_scale(text::META)
            .when(strip.fading, |row| row.opacity(0.4))
            .child(videorc_kit::icon::icon(IconName::Microphone, 14.0, muted))
            .when(!strip.heard.is_empty(), |row| {
                row.child(
                    div()
                        .min_w(px(0.))
                        .truncate()
                        .text_color(muted)
                        .child(strip.heard.clone()),
                )
            })
            .when(
                !strip.heard.is_empty() && !strip.message.is_empty(),
                |row| row.child(div().flex_none().text_color(hsla(t.subtle)).child("·")),
            )
            .when(!strip.message.is_empty(), |row| {
                row.child(
                    div()
                        .min_w(px(0.))
                        .truncate()
                        .text_color(if strip.quiet { muted } else { ink })
                        .when(!strip.quiet, |message| {
                            message.font_weight(gpui::FontWeight::MEDIUM)
                        })
                        .child(strip.message.clone()),
                )
            })
            .into_any_element()
    }

    /// One card (`BuddyCard`): the title with its timer, what it is about,
    /// then the primary action and the decline.
    fn card(&mut self, card: &Card, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = theme::resolve(None, window, cx);
        let muted = hsla(t.muted_foreground);
        let ink = hsla(t.foreground);
        let focus = self.card_focus(&card.id, cx);
        let body = match &card.body {
            Body::Target {
                platform,
                author,
                reason,
                excerpt,
                note,
            } => {
                let mut column = div().flex().flex_col().gap(px(4.)).min_w(px(0.));
                column = column.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .min_w(px(0.))
                        .child(mark(platform))
                        .child(
                            div()
                                .min_w(px(0.))
                                .truncate()
                                .font_weight(gpui::FontWeight::MEDIUM)
                                .text_color(ink)
                                .child(author.clone()),
                        )
                        .children(
                            reason
                                .clone()
                                .map(|reason| Badge::new(reason).variant(BadgeVariant::Outline)),
                        ),
                );
                if !excerpt.is_empty() {
                    column = column.child(
                        div()
                            .text_color(ink)
                            .line_clamp(2)
                            .child(format!("“{excerpt}”")),
                    );
                }
                column.children(note.map(|note| div().text_color(muted).child(note)))
            }
            Body::Candidates(candidates) => {
                let mut list = div().flex().flex_col().gap(px(2.));
                for (index, candidate) in candidates.iter().enumerate() {
                    let action = card.picks.get(index).cloned();
                    list = list.child(
                        Button::new(format!("command-candidate-{}-{index}", card.id))
                            .variant(ButtonVariant::Ghost)
                            .size(ButtonSize::Xs)
                            .accessibility_label(format!(
                                "{}: {}",
                                candidate.author, candidate.excerpt
                            ))
                            .child(ShortcutKeys::keystrokes_owned(candidate.key.clone()))
                            .child(mark(&candidate.platform))
                            .child(
                                div()
                                    .flex_none()
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(ink)
                                    .child(candidate.author.clone()),
                            )
                            .child(div().min_w(px(0.)).truncate().text_color(muted).child(
                                if candidate.excerpt.is_empty() {
                                    String::new()
                                } else {
                                    format!("“{}”", candidate.excerpt)
                                },
                            ))
                            .on_click(cx.listener(move |pane, _, window, cx| {
                                if let Some(action) = action.clone() {
                                    pane.run_card_action(action, window, cx);
                                }
                            })),
                    );
                }
                list
            }
            Body::Text(text) => div().text_color(ink).child(text.clone()),
        };
        let button = |slot: &str, button: &CardButton, chip: &'static str| {
            let action = button.action.clone();
            let mut built = Button::new(format!("card-{slot}-{}", card.id))
                .label(button.label)
                .variant(button.variant.button())
                .size(ButtonSize::Xs)
                .disabled(card.busy)
                .on_click(cx.listener(move |pane, _, window, cx| {
                    pane.run_card_action(action.clone(), window, cx);
                }));
            if card.keys {
                built = built.child(ShortcutKeys::accelerator(chip));
            }
            built
        };
        let mut actions = div().flex().flex_wrap().gap(px(4.)).mt(px(6.));
        if let Some(primary) = card.primary.as_ref() {
            actions = actions.child(button("primary", primary, "Enter"));
        }
        if let Some(decline) = card.decline.as_ref() {
            actions = actions.child(button("decline", decline, "Escape"));
        }
        let description = div()
            .flex()
            .flex_col()
            .min_w(px(0.))
            .child(body)
            .when(card.primary.is_some() || card.decline.is_some(), |column| {
                column.child(actions)
            });
        let mut alert = Alert::new(format!("card-{}", card.id))
            .title(card.title.clone())
            .glyph(card.glyph)
            .description(description);
        if let Some(timer) = card.timer.clone() {
            alert = alert.inline_action(
                div()
                    .text_color(muted)
                    .type_scale(text::META)
                    .tabular_nums()
                    .child(timer),
            );
        }
        let id = card.id.clone();
        card_group(&card.id, &card.label)
            .track_focus(&focus)
            .on_key_down(cx.listener(move |pane, event: &KeyDownEvent, window, cx| {
                pane.card_key_down(&id, event, KeyFocus::Card, window, cx);
            }))
            .child(alert)
            .into_any_element()
    }

    /// A key on a focused card, or one the window forwards.
    pub(super) fn card_key_down(
        &mut self,
        id: &str,
        event: &KeyDownEvent,
        focus: KeyFocus,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(key) = card_key(event.keystroke.key.as_str()) else {
            return;
        };
        let built = self.built_cards();
        let Some(card) = built.cards.iter().find(|card| card.id == id) else {
            return;
        };
        let modified = event.keystroke.modifiers.modified();
        if let Some(action) = key_action(card, key, focus, modified, event.is_held) {
            cx.stop_propagation();
            self.run_card_action(action, window, cx);
        }
    }

    /// A key that reached the window (a text field or menu took its own
    /// first): the topmost card takes it, ↵ ⌫ Delete and the digits only
    /// while nothing else has the keyboard, Esc from a control too. True
    /// when a card answered.
    pub(super) fn window_key(
        &mut self,
        event: &KeyDownEvent,
        focus: KeyFocus,
        sidekick_visible: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(key) = card_key(event.keystroke.key.as_str()) else {
            return false;
        };
        let built = self.built_cards();
        let Some(card) = window_card(&built, sidekick_visible) else {
            return false;
        };
        let modified = event.keystroke.modifiers.modified();
        match key_action(card, key, focus, modified, event.is_held) {
            Some(action) => {
                self.run_card_action(action, window, cx);
                true
            }
            None => false,
        }
    }

    pub(super) fn run_card_action(
        &mut self,
        action: CardAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.window_focus.focus(window, cx);
        match action {
            CardAction::CommandChoose { command, index } => self.answer_command(
                &command,
                "cohost.command.choose",
                json!({ "commandId": command, "index": index }),
                cx,
            ),
            CardAction::CommandConfirm { command } => self.answer_command(
                &command,
                "cohost.command.confirm",
                json!({ "commandId": command }),
                cx,
            ),
            CardAction::CommandCancel { command } => self.answer_command(
                &command,
                "cohost.command.cancel",
                json!({ "commandId": command }),
                cx,
            ),
            CardAction::RemovalConfirm { operation } => self.answer_removal(operation, true, cx),
            CardAction::RemovalCancel { operation } => self.answer_removal(operation, false, cx),
            CardAction::UtteranceSend { utterance } => {
                self.answer_utterance(utterance, "cohost.utterance.approve", SEND_POST, cx)
            }
            CardAction::UtteranceDismiss { utterance } => {
                self.answer_utterance(utterance, "cohost.utterance.dismiss", DISMISS_POST, cx)
            }
            CardAction::ShowMilestone { milestone } => {
                cx.emit(SidekickEvent::ShowMilestone(milestone));
            }
            CardAction::LinkUndo { link } => self.undo_link(link, cx),
            CardAction::LinkKeep { id } => {
                self.cards.kept_links.insert(id);
                cx.notify();
            }
            CardAction::Reconnect { platform } => {
                // The reconnect grants the moderation scope
                // (`permissionReconnectOptions`).
                crate::app::accounts::connect_provider(
                    cx,
                    platform,
                    permission_reconnect_scopes(platform),
                    false,
                    |_, _| {},
                );
            }
        }
    }

    /// `cohost.command.choose` / `confirm` / `cancel`: the answer is the
    /// state, and a reply that crossed a newer one never rolls it back.
    fn answer_command(
        &mut self,
        command: &str,
        method: &'static str,
        params: serde_json::Value,
        cx: &mut Context<Self>,
    ) {
        if self.cards.command_answering.is_some() {
            return;
        }
        self.cards.command_answering = Some(command.to_string());
        cx.notify();
        let backend = self.studio.backend().clone();
        let job = self
            .runtime
            .spawn(async move { backend.request(method, params).await });
        cx.spawn(async move |this, cx| {
            let answer = job.await;
            let _ = this.update(cx, |pane, cx| {
                pane.cards.command_answering = None;
                match answer {
                    Ok(Ok(value)) => {
                        if let Ok(state) = serde_json::from_value::<CohostState>(value) {
                            pane.receive_state(state, cx);
                        }
                    }
                    Ok(Err(error)) => {
                        if let Some(notice) = toast_user_error(
                            Failure::Rpc(&error),
                            ANSWER_SIDEKICK,
                            "cohost-command",
                        ) {
                            pane.studio.post_press_answers(vec![notice]);
                        }
                    }
                    Err(_) => {}
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Remove or Cancel on a removal card (`liveChat.moderation.confirm` /
    /// `cancel`); the ledger answers for a reply that never came.
    fn answer_removal(&mut self, operation: String, confirm: bool, cx: &mut Context<Self>) {
        if self.cards.removal_answering.contains(&operation) {
            return;
        }
        self.cards.removal_answering.push(operation.clone());
        cx.notify();
        let studio = self.studio.clone();
        let id = operation.clone();
        let job = self.runtime.spawn(async move {
            if confirm {
                studio.confirm_chat_removal(&id).await
            } else {
                studio.cancel_chat_removal(&id).await
            }
        });
        cx.spawn(async move |this, cx| {
            let answer = job.await;
            let _ = this.update(cx, |pane, cx| {
                pane.cards.removal_answering.retain(|id| id != &operation);
                if let Ok(Err(error)) = answer
                    && let Some(notice) = toast_user_error(
                        Failure::Rpc(&error),
                        if confirm { REMOVE_IT } else { KEEP_IT },
                        "chat-removal-answer",
                    )
                {
                    pane.studio.post_press_answers(vec![notice]);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Send or Dismiss on a proposed post: the one place a post of
    /// Sidekick's reaches chat, and only on the streamer's answer.
    fn answer_utterance(
        &mut self,
        utterance: String,
        method: &'static str,
        context: UserErrorContext,
        cx: &mut Context<Self>,
    ) {
        let Some(session) = self.chat_session() else {
            return;
        };
        if self.cards.utterance_pending {
            return;
        }
        self.cards.utterance_pending = true;
        cx.notify();
        let backend = self.studio.backend().clone();
        let params = json!({ "sessionId": session, "utteranceId": utterance });
        let job = self
            .runtime
            .spawn(async move { backend.request(method, params).await });
        cx.spawn(async move |this, cx| {
            let answer = job.await;
            let _ = this.update(cx, |pane, cx| {
                pane.cards.utterance_pending = false;
                match answer {
                    Ok(Ok(value)) => {
                        if let Ok(state) = serde_json::from_value::<CohostState>(value) {
                            pane.receive_state(state, cx);
                        }
                    }
                    Ok(Err(error)) => {
                        if let Some(notice) =
                            toast_user_error(Failure::Rpc(&error), context, "cohost-utterance")
                        {
                            pane.studio.post_press_answers(vec![notice]);
                        }
                    }
                    Err(_) => {}
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Undo on a link card: the second account splits off again. Keep only
    /// hides the card here. Nothing goes to chat.
    fn undo_link(&mut self, link: CohostLinkMade, cx: &mut Context<Self>) {
        let id = cards::link_made_id(&link);
        if self.cards.link_busy.is_some() {
            return;
        }
        self.cards.link_busy = Some(id);
        cx.notify();
        let backend = self.studio.backend().clone();
        let params = json!({ "accountKey": link.account_key });
        let job = self
            .runtime
            .spawn(async move { backend.request("cohost.community.unlink", params).await });
        cx.spawn(async move |this, cx| {
            let answer = job.await;
            let _ = this.update(cx, |pane, cx| {
                pane.cards.link_busy = None;
                if let Ok(Err(error)) = answer
                    && let Some(notice) =
                        toast_user_error(Failure::Rpc(&error), UNDO_LINK, "community-link-undo")
                {
                    pane.studio.post_press_answers(vec![notice]);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// "Reconnect Twitch to let Sidekick remove messages." and its button,
    /// once per platform (`RemoveMessagesReconnectRows`).
    pub(super) fn reconnect_rows(
        &self,
        platforms: &[&'static str],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if platforms.is_empty() {
            return None;
        }
        let t = theme::resolve(None, window, cx);
        let border = hsla(t.border);
        let muted = hsla(t.muted_foreground);
        let mut list = div()
            .id("remove-messages-reconnect")
            .aria_label(cards::PERMISSIONS_LABEL)
            .flex()
            .flex_none()
            .flex_col()
            .border_b_1()
            .border_color(border);
        for platform in platforms {
            let platform = *platform;
            let sentence = videorc_app_core::livestream::copy::remove_messages_reconnect(
                platform_label(platform),
            );
            list = list.child(
                div()
                    .id(SharedString::from(format!("reconnect-row-{platform}")))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .px(px(12.))
                    .py(px(6.))
                    .border_b_1()
                    .border_color(border)
                    .child(mark(platform))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .type_scale(text::META)
                            .text_color(muted)
                            .child(sentence.clone()),
                    )
                    .child(
                        Button::new(format!("reconnect-{platform}"))
                            .label(cards::REMOVE_MESSAGES_RECONNECT)
                            .variant(ButtonVariant::Outline)
                            .size(ButtonSize::Xs)
                            .accessibility_label(sentence)
                            .on_click(cx.listener(move |pane, _, window, cx| {
                                pane.run_card_action(
                                    CardAction::Reconnect { platform },
                                    window,
                                    cx,
                                );
                            })),
                    ),
            );
        }
        Some(list.into_any_element())
    }
}

/// A card's frame (`BuddyCard`: `role="group"` with `aria-label`). GPUI
/// drops a name on an element with no role, so without the group a screen
/// reader never heard "Which comment did you mean?", "Remove quinn_x's
/// message from Twitch?", "Grum wants to post" or "Casey's milestone"
/// (P994, P996, P997, P998): only the Alert's shorter title.
fn card_group(id: &str, label: &str) -> gpui::Stateful<gpui::Div> {
    div()
        .id(SharedString::from(format!("buddy-card-{id}")))
        .role(gpui::Role::Group)
        .aria_label(SharedString::from(label.to_string()))
}

/// "N waiting" over the cards (`buddy-cards-waiting`, P992), a text node.
fn waiting_line(words: String, muted: gpui::Hsla) -> AnyElement {
    div()
        .flex_none()
        .px(px(12.))
        .pt(px(6.))
        .type_scale(text::META)
        .text_color(muted)
        .child(static_text_with_id("buddy-cards-waiting", words))
        .into_any_element()
}

/// The polite line for a screen reader, drawn nowhere (`role="status"`
/// `aria-live="polite"`): the new cards' names. The words are the value as
/// well as the name: VoiceOver speaks a live region's value only, while
/// AT-SPI and UIA read the name.
fn cards_announcement(words: String) -> AnyElement {
    let value = words.clone();
    div()
        .id("buddy-cards-announcement")
        .role(gpui::Role::Status)
        .aria_label(words)
        .a11y_synthetic_children(move |builder| {
            let node = builder.parent_node();
            node.set_live(gpui::accesskit::Live::Polite);
            if !value.is_empty() {
                node.set_value(value);
            }
        })
        .absolute()
        .w(px(1.))
        .h(px(1.))
        .overflow_hidden()
        .into_any_element()
}

/// A platform's mark in a card (`ChatPlatformIcon`): YouTube's keeps its
/// clear space.
fn mark(platform: &str) -> AnyElement {
    let kind = chat_platform(platform);
    let glyph = PlatformMark::new(kind).size(MARK_PX);
    if kind == videorc_kit::chat_platform::ChatPlatform::Youtube {
        div().flex_none().mr(px(4.)).child(glyph).into_any_element()
    } else {
        glyph.into_any_element()
    }
}

/// A finished removal's line, for six seconds (`RemovalResult`).
fn removal_result(result: &RemovalResult, muted: gpui::Hsla) -> AnyElement {
    div()
        .id(SharedString::from(format!(
            "removal-result-{}",
            result.operation_id
        )))
        .flex()
        .items_center()
        .gap(px(6.))
        .min_w(px(0.))
        .px(px(4.))
        .type_scale(text::META)
        .text_color(muted)
        .child(mark(&result.platform))
        .child(
            div()
                .flex_none()
                .font_weight(gpui::FontWeight::MEDIUM)
                .child(result.author_name.clone()),
        )
        .child(div().min_w(px(0.)).truncate().child(result.text.clone()))
        .into_any_element()
}

/// The last few lines Sidekick said, under the cards; a failed post reads
/// as failed in a word, never as faded struck text.
fn recent_lines(lines: &[RecentLine], muted: gpui::Hsla) -> AnyElement {
    let mut list = div()
        .id("buddy-utterance-recent")
        .flex()
        .flex_col()
        .px(px(12.))
        .py(px(4.));
    for line in lines {
        list = list.child(
            div()
                .id(SharedString::from(format!("recent-{}", line.id)))
                .flex()
                .items_center()
                .gap(px(6.))
                .h(px(24.))
                .min_w(px(0.))
                .child(Badge::new(line.trigger).variant(BadgeVariant::Outline))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .truncate()
                        .type_scale(text::META)
                        .text_color(muted)
                        .child(line.text.clone()),
                )
                .when(!line.status.is_empty(), |row| {
                    row.child(
                        div()
                            .flex_none()
                            .type_scale(text::META)
                            .text_color(muted)
                            .child(line.status),
                    )
                }),
        );
    }
    list.into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use videorc_app_core::stream_manager::buddy::{CohostCommand, CohostUtteranceTrigger};

    fn at(iso: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(iso)
            .unwrap()
            .with_timezone(&Utc)
    }

    fn now() -> DateTime<Utc> {
        at("2026-11-28T10:00:30Z")
    }

    struct Fixture {
        state: CohostState,
        operations: Vec<ModerationOperation>,
        kept: HashSet<String>,
        removal_answering: Vec<String>,
        destinations: Vec<(String, String)>,
        live: bool,
    }

    impl Fixture {
        fn new() -> Self {
            Self {
                state: CohostState::default(),
                operations: Vec::new(),
                kept: HashSet::new(),
                removal_answering: Vec::new(),
                destinations: vec![("d1".into(), "twitch".into())],
                live: true,
            }
        }

        fn build(&self) -> Built {
            build(&Input {
                state: &self.state,
                operations: &self.operations,
                destinations: &self.destinations,
                command_answering: None,
                removal_answering: &self.removal_answering,
                kept_links: &self.kept,
                utterance_pending: false,
                name: Some("Pip"),
                now: now(),
                live: self.live,
            })
        }
    }

    fn command(status: &str, kind: &str) -> CohostCommand {
        CohostCommand {
            id: "cmd-1".into(),
            heard: "show the comment from ada".into(),
            kind: kind.into(),
            status: status.into(),
            message: "Show Ada's comment?".into(),
            target: Some(CohostCommandTarget {
                message_id: "m1".into(),
                author_name: "Ada".into(),
                platform: "twitch".into(),
                excerpt: "hello there".into(),
            }),
            candidates: Vec::new(),
            operation_id: None,
            at: "2026-11-28T10:00:28Z".into(),
            expires_at: Some("2026-11-28T10:00:50Z".into()),
        }
    }

    fn proposed(id: &str, expires: &str) -> CohostUtterance {
        CohostUtterance {
            id: id.into(),
            text: format!("hi from {id}"),
            status: "proposed".into(),
            at: "2026-11-28T10:00:00Z".into(),
            expires_at: Some(expires.into()),
            trigger: CohostUtteranceTrigger {
                kind: "answer".into(),
            },
            ..CohostUtterance::default()
        }
    }

    fn operation(id: &str, created: &str) -> ModerationOperation {
        ModerationOperation {
            operation_id: id.into(),
            session_id: "s".into(),
            message_id: format!("m-{id}"),
            platform: "twitch".into(),
            author_name: "Bo".into(),
            excerpt: "spam spam".into(),
            source: "agent".into(),
            phase: "pending-confirm".into(),
            confirm_mode: "confirm".into(),
            confirm_by: Some("2026-11-28T10:00:48Z".into()),
            created_at: created.into(),
            ..ModerationOperation::default()
        }
    }

    #[test]
    fn nothing_is_drawn_off_air_or_with_nothing_waiting() {
        let mut fixture = Fixture::new();
        assert!(!fixture.build().active());
        fixture.state.command = Some(command("confirm", "highlight"));
        fixture.live = false;
        assert!(!fixture.build().active());
    }

    #[test]
    fn a_flagged_highlight_asks_with_show_and_cancel_and_its_keys() {
        let mut fixture = Fixture::new();
        fixture.state.command = Some(command("confirm", "highlight"));
        let built = fixture.build();
        let [card] = built.cards.as_slice() else {
            panic!("one card");
        };
        assert_eq!(card.label, "Show this comment on stream?");
        assert_eq!(card.title, "Show Ada's comment?");
        assert_eq!(card.timer.as_deref(), Some("Expires in 20s"));
        assert_eq!(card.primary.as_ref().unwrap().label, "Show");
        assert_eq!(card.decline.as_ref().unwrap().label, "Cancel");
        assert!(card.keys);
        assert_eq!(
            built.strip.as_ref().unwrap().heard,
            "Heard: “show the comment from ada”"
        );
        assert_eq!(built.notices.len(), 1);
        assert_eq!(
            built.notices[0].1,
            "Sidekick asks whether to show a flagged comment"
        );
    }

    #[test]
    fn a_remember_card_saves_and_an_act_card_asks_first() {
        let mut fixture = Fixture::new();
        fixture.state.command = Some(command("confirm", "remember"));
        let built = fixture.build();
        assert_eq!(built.cards[0].label, "Remember this?");
        assert_eq!(built.cards[0].primary.as_ref().unwrap().label, "Save");
        fixture.state.command = Some(command("confirm", "act"));
        let built = fixture.build();
        assert_eq!(built.cards[0].label, "Sidekick asks first");
        assert_eq!(built.cards[0].primary.as_ref().unwrap().label, "Yes");
    }

    #[test]
    fn a_command_still_opening_waits_without_buttons_answering() {
        let mut fixture = Fixture::new();
        let mut opening = command("confirm", "highlight");
        opening.expires_at = None;
        fixture.state.command = Some(opening);
        let card = &fixture.build().cards[0];
        assert!(card.busy);
        assert!(!card.keys);
        assert_eq!(
            key_action(card, CardKey::Enter, KeyFocus::Window, false, false),
            None
        );
    }

    #[test]
    fn the_chooser_picks_with_one_to_three_and_cancels_with_escape() {
        let mut fixture = Fixture::new();
        let mut ambiguous = command("ambiguous", "highlight");
        ambiguous.message = String::new();
        ambiguous.candidates = (0..4)
            .map(|index| CohostCommandTarget {
                message_id: format!("m{index}"),
                author_name: format!("Viewer {index}"),
                platform: "youtube".into(),
                excerpt: format!(" line {index} "),
            })
            .collect();
        fixture.state.command = Some(ambiguous);
        let built = fixture.build();
        let card = &built.cards[0];
        assert_eq!(card.label, "Which comment did you mean?");
        assert_eq!(card.title, "Which comment?");
        let Body::Candidates(candidates) = &card.body else {
            panic!("candidates");
        };
        assert_eq!(candidates.len(), 3);
        assert_eq!(candidates[0].key, "1");
        assert_eq!(candidates[0].excerpt, "line 0");
        assert_eq!(
            key_action(card, CardKey::Pick(1), KeyFocus::Window, false, false),
            Some(CardAction::CommandChoose {
                command: "cmd-1".into(),
                index: 1
            })
        );
        assert_eq!(
            key_action(card, CardKey::Pick(3), KeyFocus::Window, false, false),
            None
        );
        // ↵ has no primary on a chooser.
        assert_eq!(
            key_action(card, CardKey::Enter, KeyFocus::Window, false, false),
            None
        );
        assert_eq!(
            key_action(card, CardKey::Escape, KeyFocus::Window, false, false),
            Some(CardAction::CommandCancel {
                command: "cmd-1".into()
            })
        );
        assert_eq!(
            key_action(card, CardKey::Backspace, KeyFocus::Card, false, false),
            Some(CardAction::CommandCancel {
                command: "cmd-1".into()
            })
        );
        // A digit typed in the composer stays a digit.
        assert_eq!(
            key_action(card, CardKey::Pick(0), KeyFocus::Control, false, false),
            None
        );
    }

    #[test]
    fn a_removal_card_names_the_author_and_platform_and_counts_down() {
        let mut fixture = Fixture::new();
        fixture.operations = vec![operation("op1", "2026-11-28T10:00:10Z")];
        let built = fixture.build();
        let card = &built.cards[0];
        assert_eq!(card.label, "Remove Bo's message from Twitch?");
        assert_eq!(card.title, "Remove from chat?");
        assert_eq!(card.timer.as_deref(), Some("Expires in 18s"));
        assert_eq!(card.kind, Some(CardKind::Removal));
        assert_eq!(
            card.primary.as_ref().unwrap().variant,
            CardVariant::Destructive
        );
        assert_eq!(
            key_action(card, CardKey::Enter, KeyFocus::Window, false, false),
            Some(CardAction::RemovalConfirm {
                operation: "op1".into()
            })
        );
        assert_eq!(
            built.notices[0].1,
            "Sidekick asks before removing Bo's message, Expires in 18s"
        );
    }

    #[test]
    fn the_oldest_removal_that_is_not_answering_takes_the_window_keys() {
        let mut fixture = Fixture::new();
        fixture.operations = vec![
            operation("op2", "2026-11-28T10:00:20Z"),
            operation("op1", "2026-11-28T10:00:10Z"),
        ];
        fixture.removal_answering = vec!["op1".into()];
        let built = fixture.build();
        let card = window_card(&built, true).unwrap();
        assert_eq!(card.id, "op2");
        // The one already answering shows no key chips.
        assert!(!built.cards.iter().find(|c| c.id == "op1").unwrap().keys);
    }

    #[test]
    fn escape_keeps_the_message_even_with_a_button_focused_but_enter_does_not_remove() {
        let mut fixture = Fixture::new();
        fixture.operations = vec![operation("op1", "2026-11-28T10:00:10Z")];
        let built = fixture.build();
        let card = window_card(&built, true).unwrap();
        // As Electron: Esc acts anywhere but a text field or an open menu...
        assert_eq!(
            key_action(card, CardKey::Escape, KeyFocus::Control, false, false),
            Some(CardAction::RemovalCancel {
                operation: "op1".into()
            })
        );
        // ...but ↵ with a control focused is that control's own click, and a
        // removal never goes because a key meant something else.
        assert_eq!(
            key_action(card, CardKey::Enter, KeyFocus::Control, false, false),
            None
        );
        assert_eq!(
            key_action(card, CardKey::Backspace, KeyFocus::Control, false, false),
            None
        );
    }

    #[test]
    fn a_manual_removal_never_gets_a_card() {
        let mut fixture = Fixture::new();
        let mut manual = operation("op1", "2026-11-28T10:00:10Z");
        manual.source = "manual".into();
        fixture.operations = vec![manual];
        assert!(fixture.build().cards.is_empty());
    }

    #[test]
    fn a_proposed_post_says_where_it_goes_and_sends_only_when_answered() {
        let mut fixture = Fixture::new();
        fixture.state.utterances = vec![proposed("u1", "2026-11-28T10:00:48Z")];
        let built = fixture.build();
        let card = &built.cards[0];
        assert_eq!(card.label, "Pip wants to post");
        assert_eq!(card.title, "Answer · posts as you · to Twitch");
        assert_eq!(card.timer.as_deref(), Some("18s"));
        assert_eq!(card.primary.as_ref().unwrap().label, "Send");
        assert_eq!(card.decline.as_ref().unwrap().label, "Dismiss");
        assert_eq!(built.notices[0].1, "Pip wants to post, it expires soon");
        // Nothing is sent by building the card: only an answer is an action.
        assert_eq!(
            key_action(card, CardKey::Delete, KeyFocus::Window, false, false),
            Some(CardAction::UtteranceDismiss {
                utterance: "u1".into()
            })
        );
    }

    #[test]
    fn the_newest_post_takes_the_keys_and_only_while_sidekick_is_on_screen() {
        let mut fixture = Fixture::new();
        fixture.state.utterances = vec![
            proposed("u1", "2026-11-28T10:00:48Z"),
            proposed("u2", "2026-11-28T10:00:58Z"),
        ];
        let built = fixture.build();
        assert_eq!(window_card(&built, true).unwrap().id, "u2");
        // Behind a tab it never takes ↵ from whatever the streamer is doing.
        assert!(window_card(&built, false).is_none());
        assert_eq!(built.notices.len(), 2);
    }

    #[test]
    fn a_command_answers_before_a_removal_before_a_post() {
        let mut fixture = Fixture::new();
        fixture.state.command = Some(command("confirm", "highlight"));
        fixture.operations = vec![operation("op1", "2026-11-28T10:00:10Z")];
        fixture.state.utterances = vec![proposed("u1", "2026-11-28T10:00:48Z")];
        let built = fixture.build();
        assert_eq!(window_card(&built, true).unwrap().id, "cmd-1");
        fixture.state.command = None;
        let built = fixture.build();
        assert_eq!(window_card(&built, true).unwrap().id, "op1");
    }

    #[test]
    fn a_milestone_offers_show_on_stream_and_no_window_keys() {
        let mut fixture = Fixture::new();
        let mut welcome = proposed("w1", "2026-11-28T10:05:00Z");
        welcome.status = "sent".into();
        welcome.text = "Welcome, Ada!".into();
        welcome.milestone = Some(CohostUtteranceMilestone {
            message_id: "m9".into(),
            name: "Ada".into(),
            avatar_url: None,
            platform: "twitch".into(),
            label: "10th stream".into(),
        });
        fixture.state.utterances = vec![welcome];
        let built = fixture.build();
        let card = &built.cards[0];
        assert_eq!(card.label, "Ada's milestone");
        assert_eq!(card.title, "Ada · 10th stream");
        assert_eq!(card.primary.as_ref().unwrap().label, "Show on stream");
        assert!(card.decline.is_none());
        assert_eq!(card.kind, None);
        assert!(window_card(&built, true).is_none());
        // It is not a card that waits: no count, no announcement.
        assert!(built.notices.is_empty());
    }

    #[test]
    fn a_link_card_undoes_or_keeps_and_a_kept_one_is_gone() {
        let mut fixture = Fixture::new();
        let link = CohostLinkMade {
            person_id: "p1".into(),
            names: ["Ada".into(), "ada_dev".into()],
            platforms: ["twitch".into(), "youtube".into()],
            account_key: "yt:1".into(),
            at: "2026-11-28T10:00:00Z".into(),
        };
        fixture.state.link_made = vec![link.clone()];
        let built = fixture.build();
        let card = &built.cards[0];
        assert_eq!(card.title, "Linked Ada (Twitch) and ada_dev (YouTube)");
        assert_eq!(card.primary.as_ref().unwrap().label, "Undo");
        assert_eq!(card.decline.as_ref().unwrap().label, "Keep");
        assert_eq!(card.kind, None);
        assert_eq!(built.notices.len(), 1);
        fixture.kept.insert(cards::link_made_id(&link));
        assert!(fixture.build().cards.is_empty());
    }

    /// Each built card drawn in its frame with its Alert, the "N waiting"
    /// line and the polite line, as `cards_area` draws them.
    struct CardFrames {
        cards: Vec<(String, String, String)>,
        waiting: Option<String>,
        announcement: String,
    }

    impl gpui::Render for CardFrames {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
                .children(self.waiting.clone().map(|w| waiting_line(w, gpui::black())))
                .children(self.cards.iter().map(|(id, label, title)| {
                    card_group(id, label)
                        .child(Alert::new(format!("card-{id}")).title(title.clone()))
                }))
                .child(cards_announcement(self.announcement.clone()))
        }
    }

    /// P992, P994, P996, P997, P998: the cards' names and "N waiting" were
    /// drawn or set but never reached the accessibility tree.
    #[gpui::test]
    fn the_cards_and_their_count_are_named_nodes(cx: &mut gpui::TestAppContext) {
        use videorc_app_core::smoke::{gpui_tree::parse_gpui_tree, ui_tree::UiSelector};

        let mut fixture = Fixture::new();
        let mut ambiguous = command("ambiguous", "highlight");
        ambiguous.candidates = (0..2)
            .map(|index| CohostCommandTarget {
                message_id: format!("m{index}"),
                author_name: format!("Viewer {index}"),
                platform: "twitch".into(),
                excerpt: format!("line {index}"),
            })
            .collect();
        fixture.state.command = Some(ambiguous);
        fixture.operations = vec![operation("op1", "2026-11-28T10:00:10Z")];
        let mut welcome = proposed("w1", "2026-11-28T10:05:00Z");
        welcome.status = "sent".into();
        welcome.milestone = Some(CohostUtteranceMilestone {
            message_id: "m9".into(),
            name: "Ada".into(),
            avatar_url: None,
            platform: "twitch".into(),
            label: "10th stream".into(),
        });
        fixture.state.utterances = vec![welcome, proposed("u1", "2026-11-28T10:00:48Z")];
        let built = fixture.build();
        let labels: Vec<&str> = built.cards.iter().map(|card| card.label.as_str()).collect();
        for expected in [
            "Which comment did you mean?",
            "Remove Bo's message from Twitch?",
            "Ada's milestone",
            "Pip wants to post",
        ] {
            assert!(labels.contains(&expected), "{expected:?} in {labels:?}");
        }

        cx.update(videorc_kit::init);
        let frames = CardFrames {
            cards: built
                .cards
                .iter()
                .map(|card| (card.id.clone(), card.label.clone(), card.title.clone()))
                .collect(),
            waiting: cards_waiting(built.notices.len()),
            announcement: "Pip wants to post".into(),
        };
        let (_, window) = cx.add_window_view(|_, _| frames);
        window.update(|window, _| window.activate_a11y_in_process());
        window.run_until_parked();
        let dump = window.update(|window, _| window.debug_a11y_tree_json().unwrap());
        let tree = parse_gpui_tree(&dump).unwrap();
        let find = |role: &str, label: &str| {
            UiSelector {
                label: Some(label.to_string()),
                role: Some(role.to_string()),
                ..UiSelector::default()
            }
            .find(&tree)
            .is_some()
        };
        for label in labels {
            assert!(find("group", label), "no group named {label:?}");
        }
        assert!(find("label", "3 waiting"), "no node says 3 waiting");
        assert!(find("status", "Pip wants to post"), "no polite line");
    }

    #[test]
    fn two_waiting_cards_say_so() {
        let mut fixture = Fixture::new();
        fixture.state.utterances = vec![
            proposed("u1", "2026-11-28T10:00:48Z"),
            proposed("u2", "2026-11-28T10:00:58Z"),
        ];
        let built = fixture.build();
        assert_eq!(
            cards_waiting(built.notices.len()).as_deref(),
            Some("2 waiting")
        );
    }

    #[test]
    fn the_last_lines_say_posted_failed_or_on_stream() {
        let mut fixture = Fixture::new();
        let mut sent = proposed("a", "2026-11-28T10:00:48Z");
        sent.status = "sent".into();
        let mut failed = proposed("b", "2026-11-28T10:00:48Z");
        failed.status = "failed".into();
        fixture.state.utterances = vec![sent, failed];
        let built = fixture.build();
        assert!(built.cards.is_empty());
        assert!(built.active());
        assert!(!built.cards_active());
        assert_eq!(built.recent[0].status, "Failed");
        assert!(built.recent[0].failed);
        assert_eq!(built.recent[1].status, "Posted");
    }

    #[test]
    fn a_finished_voice_command_fades_out_of_the_strip() {
        let mut fixture = Fixture::new();
        let mut done = command("not-found", "highlight");
        done.at = "2026-11-28T10:00:28Z".into();
        fixture.state.command = Some(done.clone());
        let built = fixture.build();
        assert!(built.cards.is_empty());
        let strip = built.strip.unwrap();
        assert!(strip.quiet);
        assert!(!strip.fading, "two seconds in, the strip is still whole");
        // In its last second the strip fades.
        done.at = "2026-11-28T10:00:25Z".into();
        fixture.state.command = Some(done);
        assert!(fixture.build().strip.unwrap().fading);
        let mut old = command("not-found", "highlight");
        old.at = "2026-11-28T09:59:00Z".into();
        fixture.state.command = Some(old);
        assert!(fixture.build().strip.is_none());
    }

    #[test]
    fn keys_map_to_card_keys() {
        assert_eq!(card_key("enter"), Some(CardKey::Enter));
        assert_eq!(card_key("escape"), Some(CardKey::Escape));
        assert_eq!(card_key("backspace"), Some(CardKey::Backspace));
        assert_eq!(card_key("delete"), Some(CardKey::Delete));
        assert_eq!(card_key("2"), Some(CardKey::Pick(1)));
        assert_eq!(card_key("a"), None);
    }
}
