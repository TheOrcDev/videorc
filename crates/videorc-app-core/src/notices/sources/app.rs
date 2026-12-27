//! Devices and the app's own state as notifications (plan 250 S7,
//! Electron's `sources/app.ts`): Videorc Camera, global shortcuts, the
//! engine's lifecycle, what failed on its own, live captions, Sidekick, and
//! the small things Videorc does on its own. A device that came back is
//! `super::devices`'.
//!
//! Where Electron runs a closure on a button, [`app_press`] says what the
//! press asks for, and the app does it.

use super::OPEN_HEALTH_LABEL;
use crate::notices::Store;
use crate::notices::types::{Action, ActionKind, Input, Resolution, Tone};
use crate::updater::rules::flow::UpdatePlatform;
use crate::updater::rules::kept::{FailedUpdate, KeptBecause};

/// `VIDEORC_CAMERA_KEY`.
pub const VIDEORC_CAMERA_KEY: &str = "videorc-camera";
/// `GLOBAL_SHORTCUTS_KEY`.
pub const GLOBAL_SHORTCUTS_KEY: &str = "global-shortcuts";
/// `BACKEND_KEY`.
pub const BACKEND_KEY: &str = "backend";
/// `BACKEND_ERROR_KEY` and its title.
pub const BACKEND_ERROR_KEY: &str = "backend-error";
pub const BACKEND_ERROR_TITLE: &str = "Videorc hit a problem";
/// `APP_CRASH_KEY` and its title (plan 260 S4.M2).
pub const APP_CRASH_KEY: &str = "app-crash";
pub const APP_CRASH_TITLE: &str = "Videorc quit unexpectedly";
/// Windows: the last update did not install (W118).
pub const UPDATE_FAILED_KEY: &str = "update-failed";
/// `CAPTIONS_KEY`.
pub const CAPTIONS_KEY: &str = "captions";
/// `OUTPUT_TOO_HEAVY_KEY`.
pub const OUTPUT_TOO_HEAVY_KEY: &str = "output-too-heavy";
/// The Sidekick entry's key.
pub const SIDEKICK_KEY: &str = "sidekick";

fn action(id: &str, label: &str, kind: ActionKind) -> Action {
    Action {
        id: id.into(),
        label: label.into(),
        kind,
    }
}

fn open_health() -> Action {
    action("open-health", OPEN_HEALTH_LABEL, ActionKind::Door)
}

// --- Videorc Camera ---------------------------------------------------------

/// `publishVideorcCameraStopped`, with Open Output.
pub fn videorc_camera_stopped(title: &str, description: &str) -> Input {
    Input {
        key: VIDEORC_CAMERA_KEY.into(),
        kind: "videorc-camera".into(),
        title: title.into(),
        detail: Some(description.into()),
        actions: vec![action("open-output", "Open Output", ActionKind::Door)],
        ..Input::default()
    }
}

/// `resolveVideorcCamera`: pass to `Store::resolve(VIDEORC_CAMERA_KEY, …)`.
pub fn videorc_camera_back() -> Resolution {
    Resolution {
        title: Some("Videorc Camera is back".into()),
        was: Some("It was stopped".into()),
        ..Resolution::default()
    }
}

// --- Global shortcuts -------------------------------------------------------

/// `publishGlobalShortcutsProblem`, with Open Shortcuts.
pub fn global_shortcuts_problem(title: &str, description: &str) -> Input {
    Input {
        key: GLOBAL_SHORTCUTS_KEY.into(),
        kind: "global-shortcuts".into(),
        title: title.into(),
        detail: Some(description.into()),
        actions: vec![action("open-shortcuts", "Open Shortcuts", ActionKind::Door)],
        ..Input::default()
    }
}

/// `resolveGlobalShortcuts`. (`withdrawGlobalShortcuts` is
/// `Store::withdraw(GLOBAL_SHORTCUTS_KEY, None, now)`: no key is set any
/// more, so the problem went without a fix.)
pub fn global_shortcuts_registered() -> Resolution {
    Resolution {
        title: Some("Global shortcuts registered".into()),
        ..Resolution::default()
    }
}

// --- The engine -------------------------------------------------------------

/// `BackendLifecycleEvent.state`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackendLifecycle {
    Running,
    Restarting {
        attempt: Option<u32>,
    },
    Failed,
    Lost,
    /// B8: Windows ended the engine as it began to sign out or shut down.
    /// Not a crash: the recovering card goes, and no "Videorc recovered"
    /// follows (the session it ended has its own notice after Cancel).
    EndedByWindows,
}

/// `publishBackendLifecycle` (F-014): a backend crash is said, never a
/// zombie with a Ready badge.
pub fn publish_backend_lifecycle(store: &mut Store, state: BackendLifecycle, now: u64) {
    match state {
        BackendLifecycle::Running => store.resolve(
            BACKEND_KEY,
            Resolution {
                title: Some("Videorc recovered".into()),
                was: Some("It was restarting".into()),
                ..Resolution::default()
            },
            now,
        ),
        BackendLifecycle::Restarting { attempt } => store.publish(
            Input {
                key: BACKEND_KEY.into(),
                kind: "backend".into(),
                title: "Videorc is recovering".into(),
                detail: Some(format!(
                    "Restarting automatically (attempt {})…",
                    attempt.unwrap_or(1)
                )),
                ..Input::default()
            },
            now,
        ),
        BackendLifecycle::EndedByWindows => store.withdraw(BACKEND_KEY, None, now),
        BackendLifecycle::Failed | BackendLifecycle::Lost => store.publish(
            Input {
                key: BACKEND_KEY.into(),
                kind: "backend".into(),
                tone: Some(Tone::Urgent),
                title: if state == BackendLifecycle::Failed {
                    "Videorc can't recover on its own".into()
                } else {
                    "Videorc needs a restart".into()
                },
                detail: Some("Quit and reopen Videorc.".into()),
                ..Input::default()
            },
            now,
        ),
    }
}

/// `publishBackendError`: a backend `error` event nobody can explain. It can
/// repeat on every reconnect, so it is one counted entry.
pub fn backend_error() -> Input {
    Input {
        key: BACKEND_ERROR_KEY.into(),
        kind: "backend-error".into(),
        title: BACKEND_ERROR_TITLE.into(),
        detail: Some("Export a support bundle from Health if it repeats.".into()),
        actions: vec![open_health()],
        ..Input::default()
    }
}

/// Previous GPUI app crash (plan 260 S4.M2): recorded by the panic hook into
/// `app-crashes.json` and shown behind the bell on the next launch, never as a
/// toast at launch.
pub fn app_crashed_previously(_record: &crate::app_crash_log::AppCrashRecord) -> Input {
    Input {
        key: APP_CRASH_KEY.into(),
        kind: "backend-error".into(),
        title: APP_CRASH_TITLE.into(),
        detail: Some(
            "A crash log was saved. Export a support bundle from Health if it repeats.".into(),
        ),
        actions: vec![open_health()],
        once: true,
        ..Input::default()
    }
}

/// Windows and macOS (W118): the last update did not install and the version
/// before it runs on. Behind the bell at launch, counted, as the crash above: what
/// Videorc finds on its own never pops up (`policy`). Try again installs the
/// update when it is downloaded, else looks for it, in Settings, About.
pub fn update_not_installed(failed: &FailedUpdate) -> Input {
    let FailedUpdate {
        version,
        current,
        because,
        platform,
    } = failed;
    Input {
        key: UPDATE_FAILED_KEY.into(),
        kind: "backend-error".into(),
        title: format!("Videorc {version} wasn't installed"),
        detail: Some(match platform {
            UpdatePlatform::Windows => kept_on_windows(*because, current),
            UpdatePlatform::MacOs => kept_on_a_mac(*because, current),
        }),
        actions: vec![action(
            "try-update-again",
            crate::updater::copy::TRY_AGAIN,
            ActionKind::Door,
        )],
        once: true,
        ..Input::default()
    }
}

fn kept_on_windows(because: KeptBecause, current: &str) -> String {
    match because {
        KeptBecause::NotCopied => format!(
            "Videorc couldn't copy the new files, so you still have {current}. Check that your disk has free space, then try again. If it still doesn't work, restart your computer first."
        ),
        KeptBecause::NotPutBack => format!(
            "Windows couldn't replace Videorc's files, and part of {current} may be missing. Restart your computer, then try again. That repairs Videorc."
        ),
        // The last two are a Mac's.
        KeptBecause::NotReplaced | KeptBecause::NotQuit | KeptBecause::NotAccepted => format!(
            "Windows couldn't replace one of Videorc's files, so you still have {current}. Close other programs, then try again. If it still doesn't work, restart your computer first."
        ),
    }
}

/// A Mac swaps the whole app, so another program holding a file is not the
/// cause there, and no part of the old version goes missing.
fn kept_on_a_mac(because: KeptBecause, current: &str) -> String {
    match because {
        KeptBecause::NotCopied => format!(
            "Videorc couldn't copy the new version, so you still have {current}. Check that your disk has free space, then try again. If it still doesn't work, restart your Mac first."
        ),
        KeptBecause::NotQuit => format!(
            "Videorc took too long to quit, so you still have {current}. Try again. If it still doesn't work, restart your Mac first."
        ),
        KeptBecause::NotAccepted => format!(
            "The downloaded update didn't pass Videorc's last check, so you still have {current}. Try again, and Videorc downloads it once more."
        ),
        // The last is Windows'.
        KeptBecause::NotReplaced | KeptBecause::NotPutBack => format!(
            "macOS couldn't replace Videorc, so you still have {current}. Try again. If it still doesn't work, restart your Mac first."
        ),
    }
}

/// An earlier Videorc's scenes and settings wait in its own storage and this
/// app holds its settings writes (`studio::settings::
/// holds_writes_for_electron_migration`, W131). Warning-toned, so the bell
/// counts it (news never does) while nothing pops up at launch; no button,
/// since nothing here fixes it.
pub fn earlier_settings_held(title: &str, detail: Option<&str>) -> Input {
    Input {
        key: crate::notices::ids::EARLIER_SETTINGS.into(),
        kind: "backend-error".into(),
        title: title.into(),
        detail: detail.map(str::to_string),
        once: true,
        ..Input::default()
    }
}

/// `publishBackgroundProblem`: something Videorc tried on its own failed;
/// it waits behind the bell, and the same failure again is one counted
/// entry. One Videorc cannot explain joins the backend's own.
pub fn background_problem(title: &str, description: Option<&str>) -> Input {
    Input {
        key: if title == BACKEND_ERROR_TITLE {
            BACKEND_ERROR_KEY.into()
        } else {
            format!("background-problem:{title}")
        },
        kind: "backend-error".into(),
        title: title.into(),
        detail: description.map(str::to_string),
        actions: vec![open_health()],
        ..Input::default()
    }
}

// --- Live captions ----------------------------------------------------------

/// `publishCaptionsProblem`: captions start on their own with a session, so
/// a start that failed is an entry with its Retry (when there is one),
/// never a toast.
pub fn captions_problem(title: &str, description: Option<&str>, retryable: bool) -> Input {
    Input {
        key: CAPTIONS_KEY.into(),
        kind: "captions".into(),
        title: title.into(),
        detail: description.map(str::to_string),
        actions: if retryable {
            vec![action("retry", "Retry", ActionKind::Fix)]
        } else {
            Vec::new()
        },
        ..Input::default()
    }
}

/// `publishCaptionsOutputUnsupported`: the output cannot carry caption
/// pixels.
pub fn captions_output_unsupported(description: Option<&str>) -> Input {
    captions_problem(
        "Live captions can't start in this session",
        Some(description.unwrap_or("The active output configuration can't carry caption pixels.")),
        false,
    )
}

// --- Sidekick ---------------------------------------------------------------

/// The press a Sidekick status offers (`CohostStatusToast.action`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SidekickFix {
    SignIn,
    ViewPremium,
}

/// `publishSidekickStatus`: Sidekick stopped or failed on its own (a lapse
/// of Premium, a sign-out, a quota). A plain message is news, else a
/// warning; one entry, with the press that fixes it.
pub fn sidekick_status(title: &str, message: bool, fix: Option<SidekickFix>) -> Input {
    Input {
        key: SIDEKICK_KEY.into(),
        kind: "sidekick".into(),
        tone: Some(if message { Tone::News } else { Tone::Warning }),
        title: title.into(),
        actions: match fix {
            Some(SidekickFix::SignIn) => vec![action("sign-in", "Sign in", ActionKind::Fix)],
            Some(SidekickFix::ViewPremium) => {
                vec![action("view-premium", "View Premium", ActionKind::Door)]
            }
            None => Vec::new(),
        },
        ..Input::default()
    }
}

// --- What Videorc did on its own ---------------------------------------------

/// `publishAppNews`: news with nothing to do, never a pop-up, never
/// counted. `action` is a button the caller names.
pub fn app_news(key: &str, title: &str, detail: Option<&str>, action: Option<Action>) -> Input {
    Input {
        key: key.into(),
        kind: "app-news".into(),
        title: title.into(),
        detail: detail.map(str::to_string),
        actions: action.into_iter().collect(),
        once: true,
        ..Input::default()
    }
}

/// `publishAgentNotice` (plan 233 D11): an agent did something on air, and
/// where agents are set up.
pub fn agent_notice(id: &str, title: &str) -> Input {
    Input {
        key: id.into(),
        kind: "app-news".into(),
        title: title.into(),
        actions: vec![action("open-settings", "Open Settings", ActionKind::Door)],
        ..Input::default()
    }
}

/// The event the agents' D11 notices ride on (an Activity row, with the
/// backend's filled `notice` sentence for a successful `onAir` call).
pub const AGENTS_ACTIVITY_EVENT: &str = "agents.activity";

/// `startAgentNotices`' one step: the bell entry for one `agents.activity`
/// payload, or `None` for a row without a notice. The title is the
/// backend's sentence without its period (`agentNoticeTitle`); the key is
/// one per agent and tool, so a newer notice replaces the older
/// (`agentNoticeId`).
pub fn agent_activity_notice(payload: &serde_json::Value) -> Option<Input> {
    let notice = payload["notice"].as_str()?.trim();
    if notice.is_empty() {
        return None;
    }
    let title = notice.strip_suffix('.').unwrap_or(notice);
    let id = format!(
        "agent-notice:{}:{}",
        payload["agentId"].as_str().unwrap_or_default(),
        payload["tool"].as_str().unwrap_or_default()
    );
    Some(agent_notice(&id, title))
}

// --- An agent asks first (plan 266 D2) -----------------------------------------

/// The event an agent's ask card rides on, and the one that takes cards down.
pub const AGENT_CONFIRM_EVENT: &str = "agent.confirm";
pub const AGENT_CONFIRM_CLOSED_EVENT: &str = "agent.confirm.closed";

/// The ask card's words. The card is a kit toast with two buttons: it waits
/// for the streamer (no timer of its own; the backend closes it at its
/// deadline), and closing it by hand is Deny.
pub mod agent_ask_copy {
    pub const ALLOW: &str = "Allow";
    pub const DENY: &str = "Deny";

    /// The line under the agent's sentence. Review #3155 (18): a fixed
    /// line, not a countdown (a toast pushed again every second replays its
    /// entrance), so it says how long Videorc waits, not how long is left.
    pub fn description(seconds_left: u64) -> String {
        if seconds_left == 0 {
            "It runs only if you allow it.".to_string()
        } else {
            format!(
                "It runs only if you allow it. Videorc waits {seconds_left} s for your answer, then counts it as no."
            )
        }
    }
}

/// One open ask card.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentAsk {
    pub confirm_id: String,
    pub agent_id: String,
    /// "Claude Desktop wants to delete the banner Sponsor." (the backend's
    /// filled catalog sentence; it names the agent).
    pub sentence: String,
    /// Epoch ms when the backend stops waiting.
    pub deadline_at: Option<i64>,
}

impl AgentAsk {
    /// One toast per card.
    pub fn toast_id(&self) -> String {
        agent_ask_toast_id(&self.confirm_id)
    }

    /// Whole seconds until the deadline (0 when unknown or past).
    pub fn seconds_left(&self, now_ms: i64) -> u64 {
        self.deadline_at
            .map(|deadline| ((deadline - now_ms).max(0) as u64).div_ceil(1000))
            .unwrap_or(0)
    }
}

pub fn agent_ask_toast_id(confirm_id: &str) -> String {
    format!("agent-ask:{confirm_id}")
}

/// An `agent.confirm` payload as a card, or `None` when it lacks an id or a
/// sentence.
pub fn agent_ask(payload: &serde_json::Value) -> Option<AgentAsk> {
    let confirm_id = payload["confirmId"].as_str()?.trim();
    let sentence = payload["sentence"].as_str()?.trim();
    if confirm_id.is_empty() || sentence.is_empty() {
        return None;
    }
    Some(AgentAsk {
        confirm_id: confirm_id.to_string(),
        agent_id: payload["agentId"].as_str().unwrap_or_default().to_string(),
        sentence: sentence.to_string(),
        deadline_at: payload["deadlineAt"].as_i64(),
    })
}

/// The cards an `agent.confirm.closed` payload takes down.
pub fn agent_asks_closed(payload: &serde_json::Value) -> Vec<String> {
    payload["confirmIds"]
        .as_array()
        .map(|ids| {
            ids.iter()
                .filter_map(|id| id.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

/// `publishOutputTooHeavy`: a finished check found the output too heavy;
/// the lighter preset is one press. After it runs, the app clears the entry
/// (`Store::clear(OUTPUT_TOO_HEAVY_KEY, now)`): nothing is left to say.
pub fn output_too_heavy(title: &str, description: &str, action_label: &str) -> Input {
    Input {
        key: OUTPUT_TOO_HEAVY_KEY.into(),
        kind: "output-too-heavy".into(),
        title: title.into(),
        detail: Some(description.into()),
        actions: vec![action("use-preset", action_label, ActionKind::Fix)],
        ..Input::default()
    }
}

// --- Buttons ----------------------------------------------------------------

/// What a pressed app button asks the app to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppPress {
    /// Output, at Videorc Camera.
    OpenOutputVideorcCamera,
    /// Settings, at Shortcuts.
    OpenShortcuts,
    OpenHealth,
    /// Live captions' start again.
    RetryCaptions,
    SignIn,
    /// `openVideorcWebLink(VIDEORC_PREMIUM_URL)`.
    ViewPremium,
    /// Settings, at Remote (where agents are set up).
    OpenRemoteSettings,
    /// The lighter output preset; then the entry is cleared.
    UseLighterPreset,
    /// The update that did not install: now, or Settings at About.
    TryUpdateAgain,
}

/// The press for an entry's button; `None` when it is not this source's.
pub fn app_press(key: &str, action_id: &str) -> Option<AppPress> {
    Some(match (key, action_id) {
        (VIDEORC_CAMERA_KEY, "open-output") => AppPress::OpenOutputVideorcCamera,
        (GLOBAL_SHORTCUTS_KEY, "open-shortcuts") => AppPress::OpenShortcuts,
        (_, "open-health") => AppPress::OpenHealth,
        (CAPTIONS_KEY, "retry") => AppPress::RetryCaptions,
        (SIDEKICK_KEY, "sign-in") => AppPress::SignIn,
        (SIDEKICK_KEY, "view-premium") => AppPress::ViewPremium,
        (_, "open-settings") => AppPress::OpenRemoteSettings,
        (OUTPUT_TOO_HEAVY_KEY, "use-preset") => AppPress::UseLighterPreset,
        (UPDATE_FAILED_KEY, "try-update-again") => AppPress::TryUpdateAgain,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn held_earlier_settings_count_on_the_bell_without_a_button() {
        let notice = crate::notices::earlier_settings_not_carried_over();
        let entry = earlier_settings_held(&notice.title, notice.description.as_deref());
        assert_eq!(entry.key, crate::notices::ids::EARLIER_SETTINGS);
        assert_eq!(entry.title, "Your earlier scenes aren't here yet");
        let detail = entry.detail.as_deref().unwrap();
        assert!(detail.contains("aren't saved"));
        assert!(detail.contains("the app log says why"), "{detail}");
        assert!(entry.actions.is_empty());
        let kind = crate::notices::kinds::find(&entry.kind).expect("a registered kind");
        assert_eq!(
            kind.tone,
            Tone::Warning,
            "the bell counts a warning, never news"
        );
    }

    #[test]
    fn an_update_that_did_not_install_waits_behind_the_bell_with_one_button() {
        let said_on = |platform, because| {
            let mut store = Store::new(0, crate::notices::policy::LAUNCH_QUIET_MS);
            store.publish(
                update_not_installed(&FailedUpdate {
                    version: "0.40.2".into(),
                    current: "0.40.1".into(),
                    because,
                    platform,
                }),
                1_000,
            );
            let entry = store.snapshot()[0].clone();
            assert_eq!(entry.title, "Videorc 0.40.2 wasn't installed");
            assert_eq!(entry.tone, Tone::Warning, "the bell counts it");
            assert_eq!(entry.actions.len(), 1);
            assert_eq!(entry.actions[0].label, "Try again");
            assert_eq!(
                app_press(&entry.key, &entry.actions[0].id),
                Some(AppPress::TryUpdateAgain)
            );
            entry.detail.unwrap()
        };
        let said = |because| said_on(UpdatePlatform::Windows, because);
        assert_eq!(
            said(KeptBecause::NotReplaced),
            "Windows couldn't replace one of Videorc's files, so you still have 0.40.1. Close other programs, then try again. If it still doesn't work, restart your computer first."
        );
        assert!(said(KeptBecause::NotCopied).contains("free space"));
        assert!(said(KeptBecause::NotPutBack).contains("Restart your computer"));

        let said = |because| said_on(UpdatePlatform::MacOs, because);
        assert_eq!(
            said(KeptBecause::NotReplaced),
            "macOS couldn't replace Videorc, so you still have 0.40.1. Try again. If it still doesn't work, restart your Mac first."
        );
        assert!(said(KeptBecause::NotCopied).contains("free space"));
        assert!(said(KeptBecause::NotQuit).contains("took too long to quit"));
        assert!(said(KeptBecause::NotAccepted).contains("downloads it once more"));
        for because in [
            KeptBecause::NotCopied,
            KeptBecause::NotReplaced,
            KeptBecause::NotPutBack,
            KeptBecause::NotQuit,
            KeptBecause::NotAccepted,
        ] {
            let detail = said(because);
            assert!(detail.contains("you still have 0.40.1"), "{detail}");
            assert!(!detail.contains("Windows"), "{detail}");
            assert!(!detail.contains("computer"), "{detail}");
        }
    }

    #[test]
    fn an_agent_activity_row_with_a_notice_becomes_one_entry_per_agent_and_tool() {
        let entry = agent_activity_notice(&serde_json::json!({
            "id": "a1",
            "agentId": "claude",
            "agentName": "Claude Desktop",
            "tool": "stop",
            "outcome": "ok",
            "summary": "",
            "at": "2026-11-25T12:00:00Z",
            "notice": " Claude Desktop ended the livestream. ",
        }))
        .unwrap();
        assert_eq!(entry.key, "agent-notice:claude:stop");
        assert_eq!(entry.kind, "app-news");
        assert_eq!(entry.title, "Claude Desktop ended the livestream");
        assert_eq!(entry.actions[0].id, "open-settings");
        assert!(agent_activity_notice(&serde_json::json!({ "tool": "status" })).is_none());
        assert!(agent_activity_notice(&serde_json::json!({ "notice": "  " })).is_none());
    }
    use crate::notices::Effect;
    use crate::notices::types::State;

    #[test]
    fn the_engine_restarts_then_recovers_or_needs_a_restart() {
        let mut store = Store::new(0, 0);
        publish_backend_lifecycle(
            &mut store,
            BackendLifecycle::Restarting { attempt: Some(2) },
            1_000,
        );
        assert_eq!(
            store.snapshot()[0].detail.as_deref(),
            Some("Restarting automatically (attempt 2)…")
        );
        publish_backend_lifecycle(&mut store, BackendLifecycle::Running, 4_000);
        assert_eq!(store.snapshot()[0].state, State::Resolved);
        assert_eq!(store.snapshot()[0].title, "Videorc recovered");

        let mut lost = Store::new(0, 0);
        publish_backend_lifecycle(&mut lost, BackendLifecycle::Lost, 1_000);
        assert_eq!(lost.snapshot()[0].tone, Tone::Urgent);
        assert_eq!(lost.snapshot()[0].title, "Videorc needs a restart");
    }

    /// B8: Windows ends the engine about 100 ms before it asks Videorc, so
    /// the recovering card is up when the sign-out screen comes. It goes,
    /// and the fresh start after Cancel never reads "Videorc recovered".
    #[test]
    fn a_windows_sign_out_withdraws_the_recovering_card() {
        let mut store = Store::new(0, 0);
        publish_backend_lifecycle(
            &mut store,
            BackendLifecycle::Restarting { attempt: Some(1) },
            1_000,
        );
        assert_eq!(store.snapshot().len(), 1);
        publish_backend_lifecycle(&mut store, BackendLifecycle::EndedByWindows, 1_100);
        assert!(store.snapshot().is_empty(), "{:?}", store.snapshot());
        publish_backend_lifecycle(&mut store, BackendLifecycle::Running, 9_000);
        assert!(store.snapshot().is_empty(), "no \"Videorc recovered\"");
        // Restarts that gave up during the screen go too.
        let mut gave_up = Store::new(0, 0);
        publish_backend_lifecycle(&mut gave_up, BackendLifecycle::Failed, 1_000);
        publish_backend_lifecycle(&mut gave_up, BackendLifecycle::EndedByWindows, 1_100);
        assert!(gave_up.snapshot().is_empty());
    }

    #[test]
    fn a_problem_videorc_cannot_explain_is_one_counted_entry() {
        let mut store = Store::new(0, 0);
        store.publish(backend_error(), 1_000);
        store.publish(background_problem(BACKEND_ERROR_TITLE, None), 2_000);
        store.publish(
            background_problem("Couldn't load your scenes", Some("Try again.")),
            3_000,
        );
        assert_eq!(store.snapshot().len(), 2);
        let error = store
            .snapshot()
            .iter()
            .find(|entry| entry.key == BACKEND_ERROR_KEY)
            .unwrap();
        assert_eq!(error.occurrences, 2);
        // Nobody pressed anything: behind the bell.
        assert!(
            !store
                .take_effects()
                .iter()
                .any(|effect| matches!(effect, Effect::Show { .. }))
        );
    }

    #[test]
    fn previous_app_crash_waits_behind_the_bell_and_never_pops_a_toast() {
        let crash = crate::app_crash_log::build_app_crash_record(
            "0.38.0",
            "main",
            "forced panic in studio",
            Some("apps/videorc/src/main.rs:10:5"),
            None,
        );
        let mut store = Store::new(1_000, crate::notices::LAUNCH_QUIET_MS);
        store.publish(app_crashed_previously(&crash), 1_000);
        assert!(
            !store
                .take_effects()
                .iter()
                .any(|effect| matches!(effect, Effect::Show { .. })),
            "app crash notice must never pop a toast at launch"
        );
        assert_eq!(store.count().unread, 1);
        assert_eq!(store.count().tone, Some(Tone::Warning));
        let entry = store
            .snapshot()
            .iter()
            .find(|entry| entry.key == APP_CRASH_KEY)
            .expect("app-crash bell entry");
        assert_eq!(entry.title, APP_CRASH_TITLE);
        assert_eq!(entry.actions.len(), 1);
        assert_eq!(entry.actions[0].id, "open-health");
        assert_eq!(
            app_press(APP_CRASH_KEY, "open-health"),
            Some(AppPress::OpenHealth)
        );
    }

    #[test]
    fn captions_sidekick_and_the_lighter_output() {
        assert!(
            captions_problem("Couldn't start live captions", None, false)
                .actions
                .is_empty()
        );
        assert_eq!(
            captions_output_unsupported(None).detail.as_deref(),
            Some("The active output configuration can't carry caption pixels.")
        );
        let lapse = sidekick_status(
            "Sidekick stopped: Premium ended",
            false,
            Some(SidekickFix::ViewPremium),
        );
        assert_eq!(lapse.tone, Some(Tone::Warning));
        assert_eq!(lapse.actions[0].kind, ActionKind::Door);
        assert_eq!(
            sidekick_status("Sidekick is resting", true, None).tone,
            Some(Tone::News)
        );
        assert_eq!(
            app_press(SIDEKICK_KEY, "view-premium"),
            Some(AppPress::ViewPremium)
        );
        assert_eq!(
            app_press(OUTPUT_TOO_HEAVY_KEY, "use-preset"),
            Some(AppPress::UseLighterPreset)
        );
        assert_eq!(app_press("clips", "use-preset"), None);
        assert!(
            app_news(
                "closed-window",
                "Closed a window for the recording",
                None,
                None
            )
            .once
        );
    }

    /// The words are Electron's.
    #[test]
    fn the_words_are_electrons() {
        const APP: &str = include_str!(
            "../../../../../apps/desktop/src/renderer/src/lib/notifications/sources/app.ts"
        );
        for words in [
            "title: 'Videorc Camera is back', was: 'It was stopped'",
            "label: 'Open Shortcuts'",
            "title: 'Global shortcuts registered'",
            "title: 'Videorc recovered', was: 'It was restarting'",
            "title: 'Videorc is recovering'",
            "`Restarting automatically (attempt ${event.attempt ?? 1})…`",
            "\"Videorc can't recover on its own\"",
            "'Videorc needs a restart'",
            "detail: 'Quit and reopen Videorc.'",
            "BACKEND_ERROR_TITLE = 'Videorc hit a problem'",
            "detail: 'Export a support bundle from Health if it repeats.'",
            "title: \"Live captions can't start in this session\"",
            "\"The active output configuration can't carry caption pixels.\"",
            "label: 'View Premium'",
            "label: 'Open Settings'",
        ] {
            assert!(APP.contains(words), "app.ts lacks {words}");
        }
    }

    #[test]
    fn an_agent_ask_reads_its_card_and_closes_by_id() {
        let ask = agent_ask(&serde_json::json!({
            "confirmId": "ac-3",
            "agentId": "a1",
            "agentName": "Claude Desktop",
            "tool": "go_live",
            "sentence": "Claude Desktop wants to start the livestream.",
            "deadlineAt": 10_000,
        }))
        .unwrap();
        assert_eq!(ask.toast_id(), "agent-ask:ac-3");
        assert_eq!(ask.seconds_left(1_000), 9);
        assert_eq!(ask.seconds_left(9_500), 1);
        assert_eq!(ask.seconds_left(20_000), 0);
        assert_eq!(
            agent_ask_copy::description(9),
            "It runs only if you allow it. Videorc waits 9 s for your answer, then counts it as no."
        );
        assert!(agent_ask(&serde_json::json!({ "confirmId": "x" })).is_none());
        assert!(agent_ask(&serde_json::json!({ "sentence": "x" })).is_none());
        assert_eq!(
            agent_asks_closed(&serde_json::json!({ "confirmIds": ["ac-1", 2, "ac-3"] })),
            ["ac-1", "ac-3"]
        );
        assert!(agent_asks_closed(&serde_json::json!({})).is_empty());
    }
}
