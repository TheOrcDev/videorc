//! Sidekick's cards, the parts that are not drawing (`command-cards.tsx`,
//! `buddy-utterance-cards.tsx`, `link-made-cards.tsx`,
//! `remove-messages-reconnect.tsx`, `buddy-card.tsx`,
//! `buddy-card-keys.ts`, `removal-cards.tsx`): which cards are open, what
//! they say, and which key answers which card.
//!
//! Nothing here posts to chat. A proposed post only goes when the streamer
//! answers its card, and Sidekick never posts on its own.

use super::buddy::{
    CohostLinkMade, CohostUtterance, utterance_trigger_label,
};
use crate::chat::model::LiveChatProviderState;
use crate::chat::view::platform_label;

/// Recent lines shown under the cards (`RECENT_MAX`).
pub const RECENT_MAX: usize = 4;
/// Plan 225 B6: a milestone card stays offered this long after the welcome.
pub const MILESTONE_CARD_OFFER_MS: i64 = 10 * 60_000;

pub const COMMAND_CHOOSER_LABEL: &str = "Which comment did you mean?";
pub const COMMAND_CANCEL: &str = "Cancel";
pub const MILESTONE_SHOW: &str = "Show on stream";
pub const UTTERANCE_SEND: &str = "Send";
pub const UTTERANCE_DISMISS: &str = "Dismiss";
pub const LINK_UNDO: &str = "Undo";
pub const LINK_KEEP: &str = "Keep";
pub const LINK_MADE_BODY: &str =
    "They typed !link in both chats. Their streams now count as one person.";
pub const REMOVE_MESSAGES_RECONNECT: &str = "Reconnect";
pub const PERMISSIONS_LABEL: &str = "Permissions Sidekick needs";
pub const REMOVALS_LABEL: &str = "Removals Sidekick is waiting on";

fn epoch_ms(iso: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(iso)
        .ok()
        .map(|at| at.timestamp_millis())
}

// --- The viewers' `!link`s ---------------------------------------------------

/// "Linked Ada (Twitch) and ada_dev (YouTube)" (`linkMadeTitle`).
pub fn link_made_title(link: &CohostLinkMade) -> String {
    let [first, second] = &link.names;
    let [a, b] = &link.platforms;
    format!(
        "Linked {first} ({}) and {second} ({})",
        platform_label(a),
        platform_label(b)
    )
}

/// A link card's id, for the live region and its local Keep (`linkMadeId`).
pub fn link_made_id(link: &CohostLinkMade) -> String {
    format!("link:{}:{}", link.account_key, link.at)
}

// --- Proposed posts and milestones --------------------------------------------

/// The milestone welcomes the streamer may still put on stream: the card is
/// the person's, never the message text (`openMilestoneUtterances`).
pub fn open_milestone_utterances(
    utterances: &[CohostUtterance],
    now_ms: i64,
) -> Vec<&CohostUtterance> {
    utterances
        .iter()
        .filter(|utterance| {
            utterance.milestone.is_some()
                && utterance.status != "dismissed"
                && epoch_ms(&utterance.at)
                    .is_some_and(|at| now_ms - at < MILESTONE_CARD_OFFER_MS)
        })
        .collect()
}

/// The cards still waiting on the streamer: proposed and not yet expired
/// (`openProposedUtterances`).
pub fn open_proposed_utterances(utterances: &[CohostUtterance], now_ms: i64) -> Vec<&CohostUtterance> {
    utterances
        .iter()
        .filter(|utterance| {
            utterance.status == "proposed"
                && utterance
                    .expires_at
                    .as_deref()
                    .is_none_or(|expires| epoch_ms(expires).is_none_or(|at| at > now_ms))
        })
        .collect()
}

/// The last few lines Sidekick said, newest first (`recent`).
pub fn recent_utterances(utterances: &[CohostUtterance]) -> Vec<&CohostUtterance> {
    let said: Vec<&CohostUtterance> = utterances
        .iter()
        .filter(|utterance| utterance.status != "proposed" && utterance.status != "dismissed")
        .collect();
    let from = said.len().saturating_sub(RECENT_MAX);
    said[from..].iter().rev().copied().collect()
}

/// Where a proposed post goes, as platform names: its own destinations, or
/// every one when it names none (`utteranceDestinationLabels`). `destinations`
/// are the live snapshot's provider rows as (id, platform).
pub fn utterance_destination_labels(
    utterance: &CohostUtterance,
    destinations: &[(String, String)],
) -> Vec<&'static str> {
    let mut labels: Vec<&'static str> = Vec::new();
    for (id, platform) in destinations {
        if !utterance.destination_ids.is_empty() && !utterance.destination_ids.contains(id) {
            continue;
        }
        let label = platform_label(platform);
        if !labels.contains(&label) {
            labels.push(label);
        }
    }
    labels
}

/// " · to Twitch and YouTube", or nothing when the window knows no chat
/// (`destinationsLine`).
pub fn destinations_line(labels: &[&str]) -> String {
    match labels {
        [] => String::new(),
        [only] => format!(" · to {only}"),
        [rest @ .., last] => format!(" · to {} and {last}", rest.join(", ")),
    }
}

/// A proposed card's title row (`BUDDY_UTTERANCE_TRIGGER_LABELS[kind] · posts
/// as you · to …`).
pub fn utterance_title(utterance: &CohostUtterance, destinations: &[(String, String)]) -> String {
    format!(
        "{} · posts as you{}",
        utterance_trigger_label(&utterance.trigger.kind),
        destinations_line(&utterance_destination_labels(utterance, destinations))
    )
}

/// A recent line's word: a failed post reads as failed, never as faded text.
pub fn utterance_status_label(status: &str) -> &'static str {
    match status {
        "sent" => "Posted",
        "failed" => "Failed",
        "bubble-only" => "On stream",
        _ => "",
    }
}

/// "18s" (`secondsLeft`).
pub fn utterance_seconds_left(expires_at: &str, now_ms: i64) -> Option<String> {
    let at = epoch_ms(expires_at)?;
    let seconds = (((at - now_ms) as f64) / 1000.0).ceil().max(0.0) as i64;
    Some(format!("{seconds}s"))
}

// --- Reconnect rows ------------------------------------------------------------

/// Platforms whose missing permission one reconnect grants.
pub fn is_scope_reconnect_platform(platform: &str) -> bool {
    matches!(platform, "twitch" | "kick")
}

/// The reconnect rows: each Twitch or Kick chat whose `moderate` state is
/// `missing-scope`, once per platform, in provider order
/// (`removeMessagesReconnectPlatforms`).
pub fn remove_messages_reconnect_platforms(
    providers: &[LiveChatProviderState],
) -> Vec<&'static str> {
    let mut platforms: Vec<&'static str> = Vec::new();
    for provider in providers {
        if provider.moderate.as_deref() != Some("missing-scope") {
            continue;
        }
        let platform = match provider.platform.as_str() {
            "twitch" => "twitch",
            "kick" => "kick",
            _ => continue,
        };
        if !platforms.contains(&platform) {
            platforms.push(platform);
        }
    }
    platforms
}

// --- Keys ---------------------------------------------------------------------

/// A key a card cares about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CardKey {
    Enter,
    Escape,
    Backspace,
    Delete,
    /// "1" to "3" as 0 to 2.
    Pick(usize),
}

/// Where the keyboard is when a key arrives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyFocus {
    /// Nothing has it: the window itself.
    Window,
    /// The card itself (its own focus), not one of its buttons.
    Card,
    /// A button or a row has the keyboard: it has its own say over ↵, ⌫
    /// and the digits, but Esc still declines (Electron's `removalKeyAnswer`:
    /// Esc acts anywhere but a text field or an open menu, and those take
    /// Esc before it reaches the window).
    Control,
}

/// What a key means to a card.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CardAnswer {
    Primary,
    Decline,
    Pick(usize),
}

/// The key's gates: never with a modifier, a held key or during composition
/// (`removalKeyAnswer`). ↵, ⌫, Delete and the digits answer only while nothing
/// else has the keyboard (or the card itself has it); Esc answers from
/// anywhere a text field or menu did not take it first.
pub fn card_key_answer(
    key: CardKey,
    focus: KeyFocus,
    modified: bool,
    repeat: bool,
    picks: usize,
    primary_allowed: bool,
) -> Option<CardAnswer> {
    if modified || repeat {
        return None;
    }
    if focus == KeyFocus::Control && key != CardKey::Escape {
        return None;
    }
    match key {
        CardKey::Enter => primary_allowed.then_some(CardAnswer::Primary),
        CardKey::Escape | CardKey::Backspace | CardKey::Delete => Some(CardAnswer::Decline),
        CardKey::Pick(index) => (index < picks).then_some(CardAnswer::Pick(index)),
    }
}

/// `1` to `3` as a pick, anything else as none.
pub fn pick_key(key: &str) -> Option<CardKey> {
    match key {
        "1" => Some(CardKey::Pick(0)),
        "2" => Some(CardKey::Pick(1)),
        "3" => Some(CardKey::Pick(2)),
        _ => None,
    }
}

/// Who answers a window-level key first when several cards are open: a voice
/// command, then a removal (destructive and timed), then a proposed post.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CardKind {
    Command,
    Removal,
    Utterance,
}

pub const KEY_PRECEDENCE: [CardKind; 3] =
    [CardKind::Command, CardKind::Removal, CardKind::Utterance];

/// Of the kinds that are open, the one that takes a window key.
pub fn key_taker(open: &[CardKind]) -> Option<CardKind> {
    KEY_PRECEDENCE.into_iter().find(|kind| open.contains(kind))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stream_manager::buddy::{CohostUtteranceMilestone, CohostUtteranceTrigger};

    fn utterance(id: &str, status: &str) -> CohostUtterance {
        CohostUtterance {
            id: id.into(),
            text: format!("text {id}"),
            status: status.into(),
            at: "2026-11-28T10:00:00Z".into(),
            trigger: CohostUtteranceTrigger {
                kind: "greeting".into(),
            },
            ..CohostUtterance::default()
        }
    }

    fn now() -> i64 {
        epoch_ms("2026-11-28T10:00:30Z").unwrap()
    }

    #[test]
    fn a_link_card_names_both_accounts_and_both_platforms() {
        let link = CohostLinkMade {
            names: ["Ada".into(), "ada_dev".into()],
            platforms: ["twitch".into(), "youtube".into()],
            account_key: "yt:1".into(),
            at: "2026-11-28T10:00:00Z".into(),
            ..CohostLinkMade::default()
        };
        assert_eq!(
            link_made_title(&link),
            "Linked Ada (Twitch) and ada_dev (YouTube)"
        );
        assert_eq!(link_made_id(&link), "link:yt:1:2026-11-28T10:00:00Z");
    }

    #[test]
    fn only_proposed_unexpired_posts_wait() {
        let mut open = utterance("a", "proposed");
        open.expires_at = Some("2026-11-28T10:01:00Z".into());
        let mut gone = utterance("b", "proposed");
        gone.expires_at = Some("2026-11-28T10:00:10Z".into());
        let no_expiry = utterance("c", "proposed");
        let sent = utterance("d", "sent");
        let all = [open, gone, no_expiry, sent];
        let ids: Vec<&str> = open_proposed_utterances(&all, now())
            .iter()
            .map(|u| u.id.as_str())
            .collect();
        assert_eq!(ids, ["a", "c"]);
    }

    #[test]
    fn a_milestone_card_is_offered_for_ten_minutes_unless_dismissed() {
        let mut fresh = utterance("m1", "sent");
        fresh.milestone = Some(CohostUtteranceMilestone::default());
        let mut dismissed = utterance("m2", "dismissed");
        dismissed.milestone = Some(CohostUtteranceMilestone::default());
        let mut old = utterance("m3", "sent");
        old.at = "2026-11-28T09:40:00Z".into();
        old.milestone = Some(CohostUtteranceMilestone::default());
        let plain = utterance("p", "sent");
        let all = [fresh, dismissed, old, plain];
        let ids: Vec<&str> = open_milestone_utterances(&all, now())
            .iter()
            .map(|u| u.id.as_str())
            .collect();
        assert_eq!(ids, ["m1"]);
    }

    #[test]
    fn recent_lines_are_the_last_four_said_newest_first() {
        let all: Vec<CohostUtterance> = [
            ("1", "sent"),
            ("2", "dismissed"),
            ("3", "failed"),
            ("4", "bubble-only"),
            ("5", "proposed"),
            ("6", "sent"),
            ("7", "sent"),
        ]
        .iter()
        .map(|(id, status)| utterance(id, status))
        .collect();
        let ids: Vec<&str> = recent_utterances(&all)
            .iter()
            .map(|u| u.id.as_str())
            .collect();
        assert_eq!(ids, ["7", "6", "4", "3"]);
    }

    #[test]
    fn a_post_says_where_it_goes() {
        let destinations = vec![
            ("d1".to_string(), "twitch".to_string()),
            ("d2".to_string(), "youtube".to_string()),
            ("d3".to_string(), "twitch".to_string()),
        ];
        let mut named = utterance("a", "proposed");
        named.destination_ids = vec!["d2".into()];
        assert_eq!(
            utterance_title(&named, &destinations),
            "Greeting · posts as you · to YouTube"
        );
        let everywhere = utterance("b", "proposed");
        assert_eq!(
            utterance_title(&everywhere, &destinations),
            "Greeting · posts as you · to Twitch and YouTube"
        );
        assert_eq!(
            utterance_title(&everywhere, &[]),
            "Greeting · posts as you"
        );
        assert_eq!(destinations_line(&["A", "B", "C"]), " · to A, B and C");
    }

    #[test]
    fn a_failed_post_reads_as_failed() {
        assert_eq!(utterance_status_label("failed"), "Failed");
        assert_eq!(utterance_status_label("sent"), "Posted");
        assert_eq!(utterance_status_label("bubble-only"), "On stream");
        assert_eq!(utterance_status_label("proposed"), "");
    }

    #[test]
    fn the_timer_counts_whole_seconds_and_stops_at_zero() {
        assert_eq!(
            utterance_seconds_left("2026-11-28T10:00:48.200Z", now()).as_deref(),
            Some("19s")
        );
        assert_eq!(
            utterance_seconds_left("2026-11-28T10:00:10Z", now()).as_deref(),
            Some("0s")
        );
        assert_eq!(utterance_seconds_left("nope", now()), None);
    }

    fn provider(platform: &str, moderate: Option<&str>) -> LiveChatProviderState {
        LiveChatProviderState {
            id: format!("id-{platform}"),
            platform: platform.into(),
            moderate: moderate.map(str::to_string),
            ..LiveChatProviderState::default()
        }
    }

    #[test]
    fn a_reconnect_row_per_platform_that_cannot_remove_yet() {
        let providers = [
            provider("twitch", Some("missing-scope")),
            provider("youtube", Some("missing-scope")),
            provider("twitch", Some("missing-scope")),
            provider("kick", Some("ready")),
            provider("kick", Some("missing-scope")),
            provider("x", Some("missing-scope")),
        ];
        assert_eq!(
            remove_messages_reconnect_platforms(&providers),
            ["twitch", "kick"]
        );
        assert!(remove_messages_reconnect_platforms(&[]).is_empty());
    }

    #[test]
    fn enter_answers_only_with_nothing_focused_or_the_card_itself() {
        let key = |key, focus, modified, repeat| card_key_answer(key, focus, modified, repeat, 0, true);
        assert_eq!(
            key(CardKey::Enter, KeyFocus::Window, false, false),
            Some(CardAnswer::Primary)
        );
        assert_eq!(
            key(CardKey::Enter, KeyFocus::Card, false, false),
            Some(CardAnswer::Primary)
        );
        // A focused button, field or row clicks or types for itself.
        assert_eq!(key(CardKey::Enter, KeyFocus::Control, false, false), None);
        assert_eq!(key(CardKey::Enter, KeyFocus::Window, true, false), None);
        assert_eq!(key(CardKey::Enter, KeyFocus::Window, false, true), None);
    }

    #[test]
    fn escape_backspace_and_delete_decline() {
        for key in [CardKey::Escape, CardKey::Backspace, CardKey::Delete] {
            assert_eq!(
                card_key_answer(key, KeyFocus::Window, false, false, 0, false),
                Some(CardAnswer::Decline)
            );
        }
        // A button or row that has the keyboard keeps ⌫ and Delete for
        // itself, but Esc still declines, as in Electron.
        for key in [CardKey::Backspace, CardKey::Delete] {
            assert_eq!(
                card_key_answer(key, KeyFocus::Control, false, false, 0, true),
                None
            );
        }
        assert_eq!(
            card_key_answer(CardKey::Escape, KeyFocus::Control, false, false, 0, true),
            Some(CardAnswer::Decline)
        );
        assert_eq!(
            card_key_answer(CardKey::Escape, KeyFocus::Control, true, false, 0, true),
            None
        );
        assert_eq!(
            card_key_answer(CardKey::Escape, KeyFocus::Control, false, true, 0, true),
            None
        );
    }

    #[test]
    fn a_card_with_no_primary_ignores_enter() {
        assert_eq!(
            card_key_answer(CardKey::Enter, KeyFocus::Window, false, false, 0, false),
            None
        );
    }

    #[test]
    fn digits_pick_among_the_candidates_there_are() {
        assert_eq!(pick_key("2"), Some(CardKey::Pick(1)));
        assert_eq!(pick_key("4"), None);
        assert_eq!(
            card_key_answer(CardKey::Pick(1), KeyFocus::Window, false, false, 3, false),
            Some(CardAnswer::Pick(1))
        );
        assert_eq!(
            card_key_answer(CardKey::Pick(2), KeyFocus::Window, false, false, 2, false),
            None
        );
        // A digit typed in the composer stays a digit.
        assert_eq!(
            card_key_answer(CardKey::Pick(0), KeyFocus::Control, false, false, 3, false),
            None
        );
    }

    #[test]
    fn a_command_answers_before_a_removal_before_a_post() {
        use CardKind::*;
        assert_eq!(key_taker(&[Utterance, Removal, Command]), Some(Command));
        assert_eq!(key_taker(&[Utterance, Removal]), Some(Removal));
        assert_eq!(key_taker(&[Utterance]), Some(Utterance));
        assert_eq!(key_taker(&[]), None);
    }
}
