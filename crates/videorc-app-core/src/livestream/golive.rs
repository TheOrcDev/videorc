//! S3.5c: the Go Live dialog as data (`go-live-dialog.tsx`,
//! `lib/go-live-dialog-view.ts`, `lib/go-live-flow.ts`,
//! `lib/go-live-exclusions.ts`, `lib/go-live-copy.ts`).
//!
//! The backend judges every destination (`streamTargets.confirmation.validate`:
//! ready, why not, what chat can do, the scheduled event); the dialog adds
//! the title it holds and what the Go Live leaves out for this livestream
//! only.

use serde::{Deserialize, Serialize};

use super::accounts::{destination_label, platform_label};
use super::captions_preflight::{Readiness, ReadinessKind};
use super::details::{MetadataDraft, info_issues};
use super::go_live_copy;
use super::go_live_privacy::{NonPublicYouTube, non_public_youtube};
use super::targets::Target;

/// `GoLiveDestinationPreflight`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct DestinationPreflight {
    pub target_id: String,
    pub platform: String,
    pub label: String,
    pub auth_mode: String,
    pub scheduled: Option<serde_json::Value>,
    pub ready: bool,
    pub account_label: Option<String>,
    pub message: String,
    pub chat_read: String,
    pub chat_write: String,
    pub chat_message: String,
}

/// `GoLivePreflightIssue`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct PreflightIssue {
    pub target_id: Option<String>,
    pub platform: Option<String>,
    pub severity: String,
    pub message: String,
}

/// `GoLivePreflight`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct Preflight {
    pub valid: bool,
    pub destinations: Vec<DestinationPreflight>,
    pub issues: Vec<PreflightIssue>,
}

/// `goLiveConfirmLabel`.
pub fn confirm_label(count: usize) -> String {
    if count > 1 {
        go_live_copy::go_live_on(count)
    } else {
        go_live_copy::GO_LIVE.to_string()
    }
}

/// `goLiveOnReadyLabel`.
pub fn on_ready_label(labels: &[String]) -> String {
    match labels {
        [one] => go_live_copy::go_live_on_label(one),
        _ => confirm_label(labels.len()),
    }
}

/// `GoLivePhase`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Phase {
    Checking,
    Preparing(String),
    Starting,
}

/// `goLivePendingLabel`: through Videorc Cloud the start's one extra step is
/// the cloud show (plan 184 C4).
pub fn pending_label(phase: Option<&Phase>, through_cloud: bool) -> String {
    match phase {
        Some(Phase::Preparing(platform)) => go_live_copy::preparing(platform_label(platform)),
        Some(Phase::Starting) if through_cloud => go_live_copy::CONNECTING_TO_CLOUD.to_string(),
        Some(Phase::Starting) => go_live_copy::STARTING.to_string(),
        _ => go_live_copy::CHECKING.to_string(),
    }
}

/// `isTitleIssue`.
fn is_title_issue(message: &str) -> bool {
    message.to_lowercase().contains("title is required")
}

/// `GoLiveDestinationView`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DestinationRow {
    pub destination: DestinationPreflight,
    pub ready: bool,
    pub problem: Option<String>,
}

/// `GoLiveDialogView`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DialogView {
    pub destinations: Vec<DestinationRow>,
    pub general_errors: Vec<String>,
    pub warnings: Vec<String>,
    pub summary: Option<String>,
    pub destinations_ready: bool,
}

fn with_platform(issue: &PreflightIssue) -> String {
    match &issue.platform {
        Some(platform) => format!("{}: {}", platform_label(platform), issue.message),
        None => issue.message.clone(),
    }
}

/// `verticalLegUnsupported`: the raw-frame encoder path (Linux, and Windows
/// without Media Foundation) has no second encoder for the vertical leg, so
/// the engine would refuse a start that streams both orientations (#691).
pub fn vertical_leg_unsupported(simulcast: bool, effective_bridge_output: Option<&str>) -> bool {
    simulcast && effective_bridge_output == Some("raw-yuv420p")
}

/// `goLiveDialogView`; `vertical_unsupported` lists the rows the engine
/// can't stream on this computer (`verticalLegUnsupported`).
pub fn dialog_view(
    preflight: Option<&Preflight>,
    title_field: bool,
    title_missing: bool,
    vertical_unsupported: &[String],
) -> DialogView {
    let Some(preflight) = preflight else {
        return DialogView::default();
    };
    let ids: Vec<&str> = preflight
        .destinations
        .iter()
        .map(|d| d.target_id.as_str())
        .collect();
    let errors: Vec<&PreflightIssue> = preflight
        .issues
        .iter()
        .filter(|i| i.severity == "error")
        .collect();
    let title_handled = |issue: &PreflightIssue| title_field && is_title_issue(&issue.message);
    let destinations: Vec<DestinationRow> = preflight
        .destinations
        .iter()
        .map(|destination| {
            let own: Vec<&&PreflightIssue> = errors
                .iter()
                .filter(|i| i.target_id.as_deref() == Some(destination.target_id.as_str()))
                .collect();
            let only_title = !own.is_empty() && own.iter().all(|i| title_handled(i));
            if destination.ready || (only_title && !title_missing) {
                if vertical_unsupported.contains(&destination.target_id) {
                    return DestinationRow {
                        destination: destination.clone(),
                        ready: false,
                        problem: Some(go_live_copy::VERTICAL_LEG_UNSUPPORTED.to_string()),
                    };
                }
                DestinationRow {
                    destination: destination.clone(),
                    ready: true,
                    problem: None,
                }
            } else {
                DestinationRow {
                    destination: destination.clone(),
                    ready: false,
                    problem: Some(if only_title {
                        go_live_copy::NEEDS_A_TITLE.to_string()
                    } else {
                        destination.message.clone()
                    }),
                }
            }
        })
        .collect();
    let general_errors = errors
        .iter()
        .filter(|i| {
            !(i.target_id.as_deref().is_some_and(|id| ids.contains(&id))) && !title_handled(i)
        })
        .map(|i| with_platform(i))
        .collect();
    let warnings = preflight
        .issues
        .iter()
        .filter(|i| i.severity == "warning")
        .map(with_platform)
        .collect();
    let ready = destinations.iter().filter(|r| r.ready).count();
    let total = destinations.len();
    let general_empty = errors
        .iter()
        .all(|i| i.target_id.as_deref().is_some_and(|id| ids.contains(&id)) || title_handled(i));
    DialogView {
        summary: (total > 0).then(|| go_live_copy::ready_of(ready, total)),
        destinations_ready: total > 0 && ready == total && general_empty,
        destinations,
        general_errors,
        warnings,
    }
}

/// `goLiveConfirmGate`: what holds the primary back, and the YouTube
/// destinations the privacy step names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfirmGate {
    /// The destinations this Go Live sends, ids in saved order.
    pub sent_target_ids: Vec<String>,
    pub has_scheduled: bool,
    pub has_instant: bool,
    pub instant_youtube: bool,
    pub title_issue: Option<String>,
    pub description_issue: Option<String>,
    pub view: DialogView,
    pub entitlement: Option<String>,
    pub blocked: bool,
    /// Only the empty title holds the start (audit U3): the primary stays
    /// pressable, and a press shows the title's error instead of going live.
    pub waits_on_title: bool,
    pub non_public_youtube: Vec<NonPublicYouTube>,
}

/// `sent_targets` are the sent streaming settings' targets (the enabled ones
/// are sent); `captions_block_start` is the session's captions readiness'
/// `blocksStart`; `vertical_leg_unsupported` is the output check's answer.
pub fn confirm_gate(
    preflight: Option<&Preflight>,
    draft: Option<&MetadataDraft>,
    sent_targets: &[Target],
    captions_block_start: bool,
    entitlement: Option<String>,
    vertical_leg_unsupported: bool,
) -> ConfirmGate {
    let sent: Vec<&Target> = sent_targets.iter().filter(|t| t.enabled).collect();
    let scheduled = |t: &Target| {
        t.scheduled_event_id
            .as_deref()
            .is_some_and(|id| !id.is_empty())
    };
    let has_scheduled = sent.iter().any(|t| scheduled(t));
    let has_instant = sent.iter().any(|t| !scheduled(t));
    let instant_youtube = sent
        .iter()
        .any(|t| !scheduled(t) && t.platform == "youtube");
    let (title_issue, description_issue) = match (has_instant, draft) {
        (true, Some(draft)) => info_issues(&draft.title, &draft.description, true),
        _ => (None, None),
    };
    let vertical_unsupported: Vec<String> = if vertical_leg_unsupported {
        sent.iter()
            .filter(|t| t.vertical())
            .map(|t| t.id.clone())
            .collect()
    } else {
        Vec::new()
    };
    let view = dialog_view(
        preflight,
        has_instant,
        has_instant && draft.is_none_or(|d| d.title.trim().is_empty()),
        &vertical_unsupported,
    );
    let blocked = entitlement.is_some()
        || captions_block_start
        || title_issue.is_some()
        || description_issue.is_some()
        || (has_instant && draft.is_none())
        || !view.destinations_ready;
    let waits_on_title = blocked
        && entitlement.is_none()
        && !captions_block_start
        && draft.is_some()
        && title_issue.as_deref() == Some(super::copy::ADD_A_TITLE)
        && description_issue.is_none()
        && !view.destinations.is_empty()
        && view.general_errors.is_empty()
        && view
            .destinations
            .iter()
            .all(|row| row.ready || row.problem.as_deref() == Some(go_live_copy::NEEDS_A_TITLE));
    let destinations = preflight
        .map(|p| p.destinations.as_slice())
        .unwrap_or_default();
    ConfirmGate {
        sent_target_ids: sent.iter().map(|t| t.id.clone()).collect(),
        has_scheduled,
        has_instant,
        instant_youtube,
        title_issue,
        description_issue,
        view,
        entitlement,
        blocked,
        waits_on_title,
        non_public_youtube: non_public_youtube(&sent, destinations, draft),
    }
}

/// The title's error as the dialog shows it (audit U3): an empty title says
/// so only once the streamer left the field or pressed Go live; a title
/// that is too long or has < or > says so at once.
pub fn shown_title_issue(issue: Option<&str>, touched: bool) -> Option<String> {
    issue
        .filter(|issue| touched || *issue != super::copy::ADD_A_TITLE)
        .map(str::to_string)
}

/// The primary's words (audit U3): it counts only the destinations that are
/// ready, so it never promises more than the "N of M ready" chip.
pub fn ready_confirm_label(view: &DialogView) -> String {
    let total = view.destinations.len();
    let ready = view.destinations.iter().filter(|row| row.ready).count();
    if total > 1 && ready > 0 {
        go_live_copy::go_live_on(ready)
    } else {
        go_live_copy::GO_LIVE.to_string()
    }
}

/// Why the primary can't be pressed, as its tooltip and description.
/// `left_out` is whether the streamer left any destination out of this
/// livestream in the dialog ("Go live without …"): with every one left out,
/// the fix is Add back, not Destinations (review of #3218).
pub fn blocked_reason(view: &DialogView, left_out: bool) -> &'static str {
    if view.destinations.is_empty() && left_out {
        go_live_copy::ALL_LEFT_OUT_REASON
    } else if view.destinations.is_empty() {
        go_live_copy::NO_DESTINATION_REASON
    } else if view.destinations.iter().all(|row| !row.ready) {
        go_live_copy::NONE_READY_REASON
    } else {
        go_live_copy::GO_LIVE_BLOCKED_REASON
    }
}

/// A destination row's one fix (audit U22).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RowFix {
    /// Connect, Reconnect or Check again ([`sign_in_fix`]).
    SignIn(SignInFix),
    /// Chat needs the Videorc account.
    VideorcSignIn,
    /// "Go live without …": nothing else here fixes it.
    LeaveOut,
}

/// The row's other answers, in its ⋯ menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowAction {
    UseStreamKey,
    LeaveOut,
}

/// One destination row (audit U22): one state word with its tone, the one
/// fix, what the platform said (under the row), and the rest in ⋯.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RowState {
    pub word: &'static str,
    /// "good", "warn", "error" or "neutral", as [`read_label`]'s tones.
    pub tone: &'static str,
    pub fix: Option<RowFix>,
    pub detail: Option<String>,
    pub more: Vec<RowAction>,
    /// Problems lead the list: 0 not ready, 1 ready with chat limited,
    /// 2 ready.
    pub rank: u8,
}

pub fn row_state(row: &DestinationRow, reconnected: bool) -> RowState {
    let dest = &row.destination;
    let non_empty = |text: &str| (!text.is_empty()).then(|| text.to_string());
    if !row.ready {
        let problem = row.problem.clone().or_else(|| non_empty(&dest.message));
        let oauth = dest.auth_mode == "oauth";
        let (word, fix, detail) = if problem.as_deref() == Some(go_live_copy::NEEDS_A_TITLE) {
            // The title field above is the fix.
            (go_live_copy::STATE_NEEDS_TITLE, None, None)
        } else if problem.as_deref() == Some(go_live_copy::VERTICAL_LEG_UNSUPPORTED) {
            (
                go_live_copy::STATE_NO_VERTICAL,
                Some(RowFix::LeaveOut),
                problem,
            )
        } else if let Some(sign_in) = sign_in_fix(dest, reconnected) {
            let signed_in = dest
                .account_label
                .as_deref()
                .is_some_and(|label| !label.is_empty());
            let word = if signed_in {
                go_live_copy::STATE_NEEDS_RECONNECT
            } else {
                go_live_copy::STATE_NEEDS_SIGN_IN
            };
            (word, Some(RowFix::SignIn(sign_in)), problem)
        } else {
            (
                go_live_copy::STATE_NOT_READY,
                Some(RowFix::LeaveOut),
                problem,
            )
        };
        let mut more = Vec::new();
        if oauth && word != go_live_copy::STATE_NEEDS_TITLE {
            more.push(RowAction::UseStreamKey);
        }
        if fix != Some(RowFix::LeaveOut) {
            more.push(RowAction::LeaveOut);
        }
        return RowState {
            word,
            tone: "warn",
            fix,
            detail,
            more,
            rank: 0,
        };
    }
    let chat = |word, tone, fix| RowState {
        word,
        tone,
        fix,
        detail: non_empty(&dest.chat_message),
        more: Vec::new(),
        rank: 1,
    };
    match (dest.chat_read.as_str(), dest.chat_write.as_str()) {
        ("needs-videorc-sign-in", _) => chat(
            go_live_copy::STATE_CHAT_SIGN_IN,
            "warn",
            Some(RowFix::VideorcSignIn),
        ),
        (_, "missing-scope") => chat(go_live_copy::STATE_RECONNECT_TO_SEND, "warn", None),
        ("failed", _) | (_, "failed") => chat(go_live_copy::STATE_CHAT_FAILED, "error", None),
        (_, "read-only") => chat(go_live_copy::STATE_CHAT_READ_ONLY, "neutral", None),
        _ => RowState {
            word: go_live_copy::STATE_READY,
            tone: "good",
            fix: None,
            detail: None,
            more: Vec::new(),
            rank: 2,
        },
    }
}

/// `GoLiveCaptionsStatus`: what the dialog shows for this livestream's
/// captions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CaptionsStatus {
    /// "Captions can't start", the reason, and "Go live without captions".
    Blocked { description: String },
    /// "No captions this time" and why.
    Skipped { description: String },
    /// The "Captions" row: "Ready", good only when ready.
    Row { good: bool, description: String },
    /// Captions are off: the dialog draws nothing.
    Hidden,
}

pub fn captions_status(readiness: &Readiness) -> CaptionsStatus {
    let description = readiness.description.clone();
    match readiness.kind {
        ReadinessKind::Blocked => CaptionsStatus::Blocked { description },
        ReadinessKind::Skipped => CaptionsStatus::Skipped { description },
        ReadinessKind::Disabled => CaptionsStatus::Hidden,
        kind => CaptionsStatus::Row {
            good: kind == ReadinessKind::Ready,
            description,
        },
    }
}

/// `runGoLiveConfirmation`'s first check: a captions blocker stops the
/// confirm (with [`go_live_copy::CAPTIONS_NOT_READY`] and the reason) unless
/// the talk-show room is open.
pub fn captions_block(readiness: &Readiness, talk_show_room_open: bool) -> Option<&str> {
    (!talk_show_room_open && readiness.blocks_start).then_some(readiness.description.as_str())
}

/// `commentsReadLabel` and its tone (`READ_TONE`).
pub fn read_label(state: &str) -> (&'static str, &'static str) {
    match state {
        "ready" => ("Ready", "good"),
        "connecting" => ("Connecting", "neutral"),
        "waiting-for-broadcast-context" => ("After publish", "neutral"),
        "ended" => ("Ended", "neutral"),
        "failed" => ("Failed", "error"),
        "needs-sign-in" => ("Needs Sign in", "neutral"),
        "needs-videorc-sign-in" => ("Needs Videorc sign-in", "warn"),
        _ => ("Unavailable", "neutral"),
    }
}

/// `commentsWriteLabel` and its tone.
pub fn write_label(state: &str) -> (&'static str, &'static str) {
    match state {
        "ready" => ("Ready", "good"),
        "missing-scope" => ("Reconnect to send", "warn"),
        "read-only" => ("Read-only", "neutral"),
        "failed" => ("Failed", "error"),
        _ => ("Unavailable", "neutral"),
    }
}

/// `updateGoLiveExclusions`.
pub fn update_exclusions(excluded: &[String], target_id: &str, exclude: bool) -> Vec<String> {
    let has = excluded.iter().any(|id| id == target_id);
    if exclude == has {
        return excluded.to_vec();
    }
    if exclude {
        let mut next = excluded.to_vec();
        next.push(target_id.to_string());
        next
    } else {
        excluded
            .iter()
            .filter(|id| *id != target_id)
            .cloned()
            .collect()
    }
}

/// The destination's name in "Go live without …".
pub fn without_label(label: &str) -> String {
    go_live_copy::go_live_without(&destination_label(label))
}

/// `GoLiveSimulcastAdvisory`'s upstream estimate: the enabled destinations'
/// bitrates, in whole Mbps (at least 1).
pub fn simulcast_mbps(targets: &[Target], default_kbps: u32) -> u64 {
    let total: u64 = targets
        .iter()
        .filter(|t| t.enabled)
        .map(|t| u64::from(t.output_bitrate_kbps.unwrap_or(default_kbps)))
        .sum();
    ((total as f64 / 1000.0).round() as u64).max(1)
}

/// `GoLiveProducerReminder`: the Live Producer steps for the stream-key
/// Facebook and Instagram destinations this livestream sends.
pub fn producer_steps(targets: &[Target]) -> Vec<&'static str> {
    [
        ("facebook", go_live_copy::FACEBOOK_PRODUCER_STEP),
        ("instagram", go_live_copy::INSTAGRAM_PRODUCER_STEP),
    ]
    .into_iter()
    .filter(|(platform, _)| {
        targets
            .iter()
            .any(|t| t.platform == *platform && t.auth_mode == "manual-rtmp" && t.enabled)
    })
    .map(|(_, step)| step)
    .collect()
}

/// The dialog's LockAlert (P828): `goLiveEntitlementGate`'s reason, and
/// View Premium's page only when the reason sells Premium (a destination cap
/// locks with its reason alone).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntitlementLock {
    pub reason: String,
    pub upgrade_url: Option<&'static str>,
}

/// `goLiveEntitlementGate({ entitlements, streaming: captureConfig.streaming })`:
/// livestreaming, then the cap over the saved destinations that are on.
pub fn entitlement_lock(
    entitlements: Option<&videorc_protocol::EntitlementsSnapshot>,
    streaming: &serde_json::Value,
) -> Option<EntitlementLock> {
    use crate::account::entitlements::{EntitlementGate, go_live_entitlement_gate};
    let enabled_ids: Vec<String> = streaming
        .get("enabledTargetIds")
        .and_then(serde_json::Value::as_array)
        .map(|ids| {
            ids.iter()
                .filter_map(serde_json::Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    match go_live_entitlement_gate(entitlements, &enabled_ids) {
        EntitlementGate::Allowed => None,
        EntitlementGate::Locked {
            reason,
            upgrade_url,
            ..
        } => Some(EntitlementLock {
            reason,
            upgrade_url,
        }),
    }
}

/// What a press of the Go Live primary (or ⌘↵) does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrimaryPress {
    /// The button wouldn't take a click, or a step is up over the dialog
    /// (the privacy step, the SRT Camera's "Go live anyway?"): its keys
    /// are its own, ⌘↵ never answers it.
    Nothing,
    /// "Go live on {ready}" after a partial setup: no privacy step.
    ContinuePartial,
    /// A YouTube destination goes live Unlisted or Private: ask once more
    /// ("Go live unlisted?").
    AskPrivacy,
    GoLive,
    /// Only the empty title holds the start: show its error and put the
    /// cursor in it (audit U3).
    ShowTitleIssue,
}

/// `confirm` and `onKeyDown`: `can_press` is the primary's enabled state,
/// `asks_privacy` that the privacy step has words (some YouTube destination
/// isn't Public), `step_open` that it or the SRT Camera's ask is up, and
/// `waits_on_title` that only the empty title holds it ([`ConfirmGate`]).
pub fn primary_press(
    can_press: bool,
    partial: bool,
    asks_privacy: bool,
    step_open: bool,
    waits_on_title: bool,
) -> PrimaryPress {
    if step_open {
        PrimaryPress::Nothing
    } else if !can_press {
        if waits_on_title && !partial {
            PrimaryPress::ShowTitleIssue
        } else {
            PrimaryPress::Nothing
        }
    } else if partial {
        PrimaryPress::ContinuePartial
    } else if asks_privacy {
        PrimaryPress::AskPrivacy
    } else {
        PrimaryPress::GoLive
    }
}

/// `SIGN_IN_PLATFORMS`: the platforms whose destinations sign in, so a
/// Reconnect can fix them.
pub const SIGN_IN_PLATFORMS: [&str; 4] = ["youtube", "twitch", "kick", "x"];

/// A destination's sign-in fix (`GoLiveDestinationRow`): "Connect
/// {platform}…" / "Reconnect {platform}…" signs it in again in the browser;
/// once the streamer was sent there, "Check again" asks the backend once
/// more.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SignInFix {
    /// The button's words, "Reconnect YouTube…".
    Connect(String),
    CheckAgain,
}

/// The sign-in fix a destination that isn't ready offers: only a signed-in
/// destination on a platform that signs in.
pub fn sign_in_fix(destination: &DestinationPreflight, reconnected: bool) -> Option<SignInFix> {
    let can_sign_in = destination.auth_mode == "oauth"
        && SIGN_IN_PLATFORMS.contains(&destination.platform.as_str());
    if !can_sign_in {
        return None;
    }
    if reconnected {
        return Some(SignInFix::CheckAgain);
    }
    let signed_in = destination
        .account_label
        .as_deref()
        .is_some_and(|label| !label.is_empty());
    Some(SignInFix::Connect(go_live_copy::connect_platform_again(
        platform_label(&destination.platform),
        signed_in,
    )))
}

/// What the output check proved about the bridge output
/// (`streamOutputTopologyPreflight.result.effectiveBridgeOutput`).
pub fn effective_bridge_output(output_check: Option<&serde_json::Value>) -> Option<&str> {
    output_check?.get("effectiveBridgeOutput")?.as_str()
}

/// The destinations a Go Live's streaming settings send: on, and among the
/// enabled ids (`target.enabled && streaming.enabledTargetIds.includes(id)`).
pub fn sending_targets(streaming: &serde_json::Value) -> Vec<Target> {
    let enabled_ids: Vec<&str> = streaming
        .get("enabledTargetIds")
        .and_then(serde_json::Value::as_array)
        .map(|ids| ids.iter().filter_map(serde_json::Value::as_str).collect())
        .unwrap_or_default();
    streaming
        .get("targets")
        .and_then(serde_json::Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(|t| serde_json::from_value::<Target>(t.clone()).ok())
                .filter(|t| t.enabled && enabled_ids.contains(&t.id.as_str()))
                .collect()
        })
        .unwrap_or_default()
}

/// The advice under the destinations (`GoLiveSimulcastAdvisory`,
/// `GoLiveProducerReminder`), for what this Go Live sends.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Advice {
    /// The engine can't encode the vertical leg here (#691): the vertical
    /// rows say so and hold the primary.
    pub vertical_leg_unsupported: bool,
    /// "Streaming both orientations": its sentence, with the upstream
    /// estimate. `None` unless both orientations go out.
    pub simulcast: Option<String>,
    /// "Publish in Live Producer": one step per stream-key Facebook or
    /// Instagram destination, in that order.
    pub producer_steps: Vec<&'static str>,
}

/// [`Advice`] for the sent capture config (the saved one with the left-out
/// destinations off) and the output check's answer, when it settled.
pub fn advice(
    sent_capture: &serde_json::Value,
    output_check: Option<&serde_json::Value>,
) -> Advice {
    let simulcast = crate::studio::capture_config::simulcast_armed(sent_capture);
    let vertical_unsupported =
        vertical_leg_unsupported(simulcast, effective_bridge_output(output_check));
    let streaming = &sent_capture["streaming"];
    let sending = sending_targets(streaming);
    let default_kbps = streaming["defaultBitrateKbps"]
        .as_u64()
        .and_then(|kbps| u32::try_from(kbps).ok())
        .unwrap_or(6000);
    Advice {
        vertical_leg_unsupported: vertical_unsupported,
        simulcast: (simulcast && !vertical_unsupported)
            .then(|| go_live_copy::simulcast_advice(simulcast_mbps(&sending, default_kbps))),
        producer_steps: producer_steps(&sending),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn destination(id: &str, ready: bool, message: &str) -> DestinationPreflight {
        DestinationPreflight {
            target_id: id.into(),
            platform: id.into(),
            label: id.into(),
            auth_mode: "manual-rtmp".into(),
            ready,
            message: message.into(),
            ..DestinationPreflight::default()
        }
    }

    /// smoke:start-labels' `logic` row: the Go Live dialog's words
    /// (`lib/go-live-copy.ts`) and `decideGoLiveStart`.
    #[test]
    fn the_start_words_are_the_dialogs() {
        assert_eq!(go_live_copy::GO_LIVE, "Go live");
        assert_eq!(confirm_label(1), "Go live");
        assert_eq!(confirm_label(3), "Go live on 3 destinations");
        assert_eq!(on_ready_label(&["Twitch".into()]), "Go live on Twitch");
        assert_eq!(
            on_ready_label(&["Twitch".into(), "Kick".into()]),
            "Go live on 2 destinations"
        );
        assert_eq!(pending_label(None, false), "Checking…");
        assert_eq!(
            pending_label(Some(&Phase::Preparing("youtube".into())), false),
            "Preparing YouTube…"
        );
        assert_eq!(pending_label(Some(&Phase::Starting), false), "Starting…");
        assert_eq!(
            pending_label(Some(&Phase::Starting), true),
            "Connecting to Videorc Cloud…"
        );
        assert_eq!(super::go_live_copy::GO_LIVE_LABEL, "Go Live");
    }

    #[test]
    fn the_view_names_what_holds_the_start() {
        let preflight = Preflight {
            valid: false,
            destinations: vec![
                destination("twitch", true, ""),
                destination("kick", false, "Add a stream key."),
                destination("youtube", false, "Title is required."),
            ],
            issues: vec![
                PreflightIssue {
                    target_id: Some("youtube".into()),
                    platform: Some("youtube".into()),
                    severity: "error".into(),
                    message: "YouTube title is required.".into(),
                },
                PreflightIssue {
                    target_id: Some("kick".into()),
                    severity: "error".into(),
                    message: "Add a stream key.".into(),
                    ..PreflightIssue::default()
                },
                PreflightIssue {
                    platform: Some("twitch".into()),
                    severity: "warning".into(),
                    message: "Chat is read-only.".into(),
                    ..PreflightIssue::default()
                },
            ],
        };
        let view = dialog_view(Some(&preflight), true, false, &[]);
        let problems: Vec<Option<&str>> = view
            .destinations
            .iter()
            .map(|r| r.problem.as_deref())
            .collect();
        assert_eq!(problems, [None, Some("Add a stream key."), None]);
        assert_eq!(view.summary.as_deref(), Some("2 of 3 ready"));
        assert!(!view.destinations_ready);
        assert_eq!(view.warnings, ["Twitch: Chat is read-only."]);
        // With the title empty, YouTube says why.
        let view = dialog_view(Some(&preflight), true, true, &[]);
        assert_eq!(
            view.destinations[2].problem.as_deref(),
            Some("Needs a title.")
        );
        // The raw-frame path can't encode the vertical leg (#691): a ready
        // vertical row says so instead of "Ready".
        assert!(vertical_leg_unsupported(true, Some("raw-yuv420p")));
        assert!(!vertical_leg_unsupported(false, Some("raw-yuv420p")));
        assert!(!vertical_leg_unsupported(true, Some("nv12")));
        assert!(!vertical_leg_unsupported(true, None));
        let view = dialog_view(Some(&preflight), true, false, &["twitch".to_string()]);
        assert!(!view.destinations[0].ready);
        assert_eq!(
            view.destinations[0].problem.as_deref(),
            Some(
                "This computer can't encode a separate vertical stream yet, so this destination would get the landscape video."
            )
        );
        assert_eq!(view.summary.as_deref(), Some("1 of 3 ready"));
        assert_eq!(update_exclusions(&[], "kick", true), ["kick"]);
        assert!(update_exclusions(&["kick".into()], "kick", false).is_empty());
        assert_eq!(without_label("Kick"), "Go live without Kick");
    }

    fn sent(id: &str, platform: &str, orientation: Option<&str>) -> Target {
        Target {
            id: id.into(),
            platform: platform.into(),
            label: id.into(),
            enabled: true,
            output_orientation: orientation.map(str::to_string),
            ..Target::default()
        }
    }

    #[test]
    fn the_confirm_gate_holds_for_captions_and_names_non_public_youtube() {
        let preflight = Preflight {
            valid: true,
            destinations: vec![destination("yt", true, ""), destination("yt-v", true, "")],
            issues: Vec::new(),
        };
        let draft = MetadataDraft {
            title: "Show".into(),
            default_privacy: super::super::details::Privacy::Unlisted,
            ..MetadataDraft::default()
        };
        let targets = [
            sent("yt", "youtube", None),
            sent("yt-v", "youtube", Some("vertical")),
            Target {
                enabled: false,
                ..sent("off", "twitch", None)
            },
        ];
        let gate = confirm_gate(Some(&preflight), Some(&draft), &targets, false, None, false);
        assert_eq!(gate.sent_target_ids, ["yt", "yt-v"]);
        assert!(!gate.blocked);
        assert!(gate.instant_youtube && gate.has_instant && !gate.has_scheduled);
        assert_eq!(gate.non_public_youtube.len(), 2);

        assert!(confirm_gate(Some(&preflight), Some(&draft), &targets, true, None, false).blocked);
        let vertical = confirm_gate(Some(&preflight), Some(&draft), &targets, false, None, true);
        assert!(vertical.blocked);
    }

    /// P821: a signed-in destination that isn't ready offers Connect or
    /// Reconnect, then Check again once the streamer was sent to sign in.
    #[test]
    fn a_signed_in_destination_offers_reconnect_then_check_again() {
        let youtube = DestinationPreflight {
            target_id: "yt".into(),
            platform: "youtube".into(),
            auth_mode: "oauth".into(),
            account_label: Some("Orc channel".into()),
            ..DestinationPreflight::default()
        };
        assert_eq!(
            sign_in_fix(&youtube, false),
            Some(SignInFix::Connect("Reconnect YouTube…".into()))
        );
        assert_eq!(sign_in_fix(&youtube, true), Some(SignInFix::CheckAgain));
        let never = DestinationPreflight {
            account_label: Some(String::new()),
            platform: "x".into(),
            ..youtube.clone()
        };
        assert_eq!(
            sign_in_fix(&never, false),
            Some(SignInFix::Connect("Connect X…".into()))
        );
        let key = DestinationPreflight {
            auth_mode: "manual-rtmp".into(),
            ..youtube.clone()
        };
        assert_eq!(sign_in_fix(&key, false), None);
        let facebook = DestinationPreflight {
            platform: "facebook".into(),
            ..youtube
        };
        assert_eq!(sign_in_fix(&facebook, true), None);
    }

    /// P828: more destinations on than the plan's cap locks Go Live with the
    /// cap's reason (no Premium prompt); within it, nothing locks.
    #[test]
    fn the_entitlement_lock_holds_the_primary_over_the_cap() {
        use crate::account::entitlements::default_basic_entitlements;
        let basic = default_basic_entitlements();
        let six = serde_json::json!({ "enabledTargetIds": ["a", "b", "c", "d", "e", "f"] });
        let lock = entitlement_lock(Some(&basic), &six).expect("six destinations are over the cap");
        assert!(lock.reason.contains('5'), "{}", lock.reason);
        assert_eq!(lock.upgrade_url, None);
        let one = serde_json::json!({ "enabledTargetIds": ["a"] });
        assert_eq!(entitlement_lock(Some(&basic), &one), None);

        let preflight = Preflight {
            valid: true,
            destinations: vec![destination("yt", true, "")],
            issues: Vec::new(),
        };
        let draft = MetadataDraft {
            title: "Show".into(),
            ..MetadataDraft::default()
        };
        let targets = [sent("yt", "youtube", None)];
        let gate = confirm_gate(
            Some(&preflight),
            Some(&draft),
            &targets,
            false,
            Some(lock.reason.clone()),
            false,
        );
        assert!(gate.blocked);
        assert_eq!(gate.entitlement, Some(lock.reason));
    }

    /// P840: Go live asks once more while a YouTube destination isn't Public;
    /// a partial setup's "Go live on …" and a blocked primary never do.
    #[test]
    fn the_primary_asks_about_privacy_before_going_live() {
        assert_eq!(
            primary_press(true, false, true, false, false),
            PrimaryPress::AskPrivacy
        );
        assert_eq!(
            primary_press(true, false, false, false, false),
            PrimaryPress::GoLive
        );
        assert_eq!(
            primary_press(false, false, true, false, false),
            PrimaryPress::Nothing
        );
        assert_eq!(
            primary_press(true, true, true, false, false),
            PrimaryPress::ContinuePartial
        );
        // ⌘↵ while the step is up is its own.
        assert_eq!(
            primary_press(true, false, true, true, false),
            PrimaryPress::Nothing
        );

        // The gate names the YouTube destinations the step asks about.
        let preflight = Preflight {
            valid: true,
            destinations: vec![destination("yt", true, "")],
            issues: Vec::new(),
        };
        let unlisted = MetadataDraft {
            title: "Show".into(),
            default_privacy: super::super::details::Privacy::Unlisted,
            ..MetadataDraft::default()
        };
        let targets = [sent("yt", "youtube", None)];
        let gate = confirm_gate(
            Some(&preflight),
            Some(&unlisted),
            &targets,
            false,
            None,
            false,
        );
        let step = super::super::go_live_privacy::confirm_step(&gate.non_public_youtube)
            .expect("an unlisted YouTube asks");
        assert_eq!(step.title, "Go live unlisted?");
        assert_eq!(step.confirm_label, "Go live unlisted");
        assert_eq!(step.cancel_label, "Change privacy");
        let public = MetadataDraft {
            default_privacy: super::super::details::Privacy::Public,
            ..unlisted
        };
        let gate = confirm_gate(
            Some(&preflight),
            Some(&public),
            &targets,
            false,
            None,
            false,
        );
        assert_eq!(
            super::super::go_live_privacy::confirm_step(&gate.non_public_youtube),
            None
        );
    }

    /// Audit U3: an empty title holds the start but says so only after a
    /// press or a blur; the primary counts only ready destinations, and a
    /// blocked one says why.
    #[test]
    fn an_empty_title_waits_for_a_press_and_the_primary_counts_ready_rows() {
        let title_issue = |id: &str| PreflightIssue {
            target_id: Some(id.into()),
            severity: "error".into(),
            message: "Title is required.".into(),
            ..PreflightIssue::default()
        };
        let preflight = Preflight {
            valid: false,
            destinations: vec![
                destination("yt", false, "Title is required."),
                destination("tw", false, "Title is required."),
            ],
            issues: vec![title_issue("yt"), title_issue("tw")],
        };
        let empty = MetadataDraft::default();
        let targets = [sent("yt", "youtube", None), sent("tw", "twitch", None)];
        let gate = confirm_gate(Some(&preflight), Some(&empty), &targets, false, None, false);
        assert!(gate.blocked);
        assert!(gate.waits_on_title);
        assert_eq!(gate.view.summary.as_deref(), Some("0 of 2 ready"));
        // Nothing is ready yet, so the primary doesn't promise two.
        assert_eq!(ready_confirm_label(&gate.view), "Go live");
        // Red only after the streamer left the field or pressed Go live.
        assert_eq!(shown_title_issue(gate.title_issue.as_deref(), false), None);
        assert_eq!(
            shown_title_issue(gate.title_issue.as_deref(), true).as_deref(),
            Some("Add a title before you go live.")
        );
        assert_eq!(
            shown_title_issue(Some("Titles can't contain < or >."), false).as_deref(),
            Some("Titles can't contain < or >.")
        );
        assert_eq!(
            primary_press(false, false, false, false, gate.waits_on_title),
            PrimaryPress::ShowTitleIssue
        );
        // A partial setup never asks for the title.
        assert_eq!(
            primary_press(false, true, false, false, true),
            PrimaryPress::Nothing
        );

        // Titled: both ready, and the primary names both.
        let titled = MetadataDraft {
            title: "Show".into(),
            ..MetadataDraft::default()
        };
        let gate = confirm_gate(
            Some(&preflight),
            Some(&titled),
            &targets,
            false,
            None,
            false,
        );
        assert!(!gate.blocked && !gate.waits_on_title);
        assert_eq!(ready_confirm_label(&gate.view), "Go live on 2 destinations");

        // One of two ready: the primary counts the one, held with a reason.
        let one_ready = Preflight {
            valid: false,
            destinations: vec![
                destination("yt", true, ""),
                destination("tw", false, "Add a stream key."),
            ],
            issues: Vec::new(),
        };
        let gate = confirm_gate(
            Some(&one_ready),
            Some(&titled),
            &targets,
            false,
            None,
            false,
        );
        assert!(gate.blocked && !gate.waits_on_title);
        assert_eq!(ready_confirm_label(&gate.view), "Go live on 1 destination");
        assert_eq!(
            blocked_reason(&gate.view, false),
            "Fix the items above, then go live."
        );
        let none_ready = Preflight {
            destinations: vec![destination("tw", false, "Add a stream key.")],
            ..one_ready
        };
        let view = dialog_view(Some(&none_ready), true, false, &[]);
        assert_eq!(ready_confirm_label(&view), "Go live");
        assert_eq!(
            blocked_reason(&view, false),
            "No destination is ready. Fix one above, then go live."
        );
        // A destination left out while another still shows: the rows speak.
        assert_eq!(
            blocked_reason(&view, true),
            "No destination is ready. Fix one above, then go live."
        );
        assert_eq!(
            blocked_reason(&DialogView::default(), false),
            "Turn on a destination in Destinations, then go live."
        );
        // Review of #3218: every destination on was left out in the dialog,
        // so Destinations is not the fix; Add back is.
        assert_eq!(
            blocked_reason(&DialogView::default(), true),
            "Every destination is left out. Add one back above, then go live."
        );
    }

    /// Audit U22: one state word per row and its one fix, problems first.
    #[test]
    fn each_row_says_one_state_and_its_one_fix() {
        let row = |destination: DestinationPreflight, ready: bool, problem: Option<&str>| {
            DestinationRow {
                destination,
                ready,
                problem: problem.map(str::to_string),
            }
        };
        let title = row_state(
            &row(
                destination("yt", false, ""),
                false,
                Some(go_live_copy::NEEDS_A_TITLE),
            ),
            false,
        );
        assert_eq!(
            (title.word, title.fix, title.detail, title.rank),
            ("Needs a title", None, None, 0)
        );
        assert_eq!(title.more, [RowAction::LeaveOut]);

        let signed_out = DestinationPreflight {
            auth_mode: "oauth".into(),
            platform: "youtube".into(),
            account_label: Some("Orc channel".into()),
            ..destination("yt", false, "Sign in to YouTube again.")
        };
        let state = row_state(
            &row(signed_out.clone(), false, Some("Sign in to YouTube again.")),
            false,
        );
        assert_eq!(state.word, "Needs reconnect");
        assert_eq!(
            state.fix,
            Some(RowFix::SignIn(SignInFix::Connect(
                "Reconnect YouTube…".into()
            )))
        );
        assert_eq!(state.detail.as_deref(), Some("Sign in to YouTube again."));
        assert_eq!(state.more, [RowAction::UseStreamKey, RowAction::LeaveOut]);

        let key = row_state(
            &row(
                destination("kick", false, "Add a stream key."),
                false,
                Some("Add a stream key."),
            ),
            false,
        );
        assert_eq!(
            (key.word, key.fix, key.more.len()),
            ("Not ready", Some(RowFix::LeaveOut), 0)
        );

        let ready = |read: &str, write: &str| {
            row_state(
                &row(
                    DestinationPreflight {
                        chat_read: read.into(),
                        chat_write: write.into(),
                        chat_message: "Chat note.".into(),
                        ..destination("tw", true, "")
                    },
                    true,
                    None,
                ),
                false,
            )
        };
        assert_eq!(ready("ready", "ready").word, "Ready");
        assert_eq!(ready("ready", "ready").detail, None);
        assert_eq!(ready("unavailable", "unavailable").word, "Ready");
        let read_only = ready("ready", "read-only");
        assert_eq!((read_only.word, read_only.rank), ("Chat read-only", 1));
        assert_eq!(read_only.detail.as_deref(), Some("Chat note."));
        assert_eq!(ready("ready", "missing-scope").word, "Reconnect to send");
        assert_eq!(ready("failed", "ready").word, "Chat failed");
        let videorc = ready("needs-videorc-sign-in", "ready");
        assert_eq!(
            (videorc.word, videorc.fix),
            ("Chat needs sign-in", Some(RowFix::VideorcSignIn))
        );
    }

    fn capture(targets: serde_json::Value, enabled_ids: &[&str]) -> serde_json::Value {
        serde_json::json!({
            "streamEnabled": true,
            "layout": { "layoutPreset": "screen-camera-right" },
            "streaming": {
                "enabled": true,
                "defaultBitrateKbps": 6000,
                "enabledTargetIds": enabled_ids,
                "targets": targets,
            }
        })
    }

    /// P831 and P832: both orientations say the upstream they take, unless
    /// this computer can't encode the vertical leg; a stream-key Facebook or
    /// Instagram destination that goes out says to publish in Live Producer.
    #[test]
    fn the_advice_names_both_orientations_and_the_live_producer_step() {
        use serde_json::json;
        let targets = json!([
            { "id": "yt", "platform": "youtube", "label": "YouTube", "enabled": true, "authMode": "oauth" },
            { "id": "tt", "platform": "tiktok", "label": "TikTok", "enabled": true,
              "authMode": "manual-rtmp", "outputOrientation": "vertical", "outputBitrateKbps": 4500 },
            { "id": "fb", "platform": "facebook", "label": "Facebook", "enabled": true, "authMode": "manual-rtmp" },
            { "id": "ig", "platform": "instagram", "label": "Instagram", "enabled": true, "authMode": "manual-rtmp" },
        ]);
        // Instagram is on but not among the enabled ids: never counted.
        let sent = capture(targets.clone(), &["yt", "tt", "fb"]);
        let advice = advice(&sent, Some(&json!({ "effectiveBridgeOutput": "nv12" })));
        assert!(!advice.vertical_leg_unsupported);
        assert_eq!(
            advice.simulcast.as_deref(),
            Some(
                "The horizontal scene streams to your landscape destinations while the saved vertical scene streams to the vertical ones, about 17 Mbps upstream across all legs."
            )
        );
        assert_eq!(
            advice.producer_steps,
            [go_live_copy::FACEBOOK_PRODUCER_STEP]
        );

        // The raw-frame path can't encode the vertical leg: no advisory, the
        // rows say why instead.
        let raw = super::advice(
            &sent,
            Some(&json!({ "effectiveBridgeOutput": "raw-yuv420p" })),
        );
        assert!(raw.vertical_leg_unsupported);
        assert_eq!(raw.simulcast, None);

        // Horizontal only: no advisory, but the Live Producer steps stay.
        let flat = capture(targets, &["yt", "fb", "ig"]);
        let flat = super::advice(&flat, None);
        assert_eq!(flat.simulcast, None);
        assert!(!flat.vertical_leg_unsupported);
        assert_eq!(
            flat.producer_steps,
            [
                go_live_copy::FACEBOOK_PRODUCER_STEP,
                go_live_copy::INSTAGRAM_PRODUCER_STEP
            ]
        );
    }

    #[test]
    fn captions_read_as_a_blocker_a_skip_or_a_row() {
        use super::super::captions_preflight::go_live_readiness;
        let blocked = go_live_readiness(true, false, None, None, None);
        assert!(matches!(
            captions_status(&blocked),
            CaptionsStatus::Blocked { .. }
        ));
        assert_eq!(
            captions_block(&blocked, false),
            Some(blocked.description.as_str())
        );
        assert_eq!(captions_block(&blocked, true), None);
        let skipped = go_live_readiness(true, true, None, None, None);
        assert!(matches!(
            captions_status(&skipped),
            CaptionsStatus::Skipped { .. }
        ));
        let off = go_live_readiness(false, false, None, None, None);
        assert_eq!(captions_status(&off), CaptionsStatus::Hidden);
        assert_eq!(captions_block(&off, false), None);
    }
}
