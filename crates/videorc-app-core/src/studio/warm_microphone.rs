//! The standing-by microphone (`audio.mic.arm`), the idle meter's feed and
//! Record's warm start: Electron's `StudioMicVisualProvider` effects
//! (`hooks/use-studio-mic-visual.tsx`) with `lib/warm-microphone-gate.ts`.
//!
//! While the Studio or Sources page shows in a main window that is on screen
//! (Electron's `documentVisible`: not minimized, hidden or fully covered),
//! with the microphone's grant open,
//! an unmuted backend-metered microphone selected, no talk-show room open and
//! no bus (a session or the Clips ring) owning the microphone, the backend
//! is asked to stand the microphone by; anything else disarms it. A refusal
//! that says nothing lasting is asked again 3 s later, a failed open 15 s
//! later. The backend's last answer is kept: the Sources page says "Live
//! level unavailable. Recording still works." when the open failed (P436,
//! `idleLevelUnavailableReason`).

use std::time::{Duration, Instant};

use serde_json::json;
use videorc_protocol::WarmMicrophoneStatus;

use super::{Studio, StudioBackend};
use crate::desktop::permissions::MediaAccessStatus;

pub const ARM_METHOD: &str = "audio.mic.arm";
pub const DISARM_METHOD: &str = "audio.mic.disarm";

/// `WARM_MICROPHONE_RETRY_MS`.
pub const RETRY_MS: u64 = 3_000;
/// `WARM_MICROPHONE_OPEN_FAILED_RETRY_MS`: a device that failed to open is
/// tried again, but rarely, since each try logs.
pub const OPEN_FAILED_RETRY_MS: u64 = 15_000;

/// The refusal that means the device itself didn't open.
pub const OPEN_FAILED: &str = "open-failed";

/// `TRANSIENT_WARM_REFUSALS`: a session or its cleanup still holds the
/// microphone, another open is in flight, or a disarm overtook this open.
const TRANSIENT_REFUSALS: [&str; 4] =
    ["session-active", "cleanup-pending", "opening", "superseded"];

/// `warmMicrophoneRetryDelayMs`: how long to wait before arming again after
/// this refusal; `None` never retries.
pub fn retry_delay_ms(reason: Option<&str>) -> Option<u64> {
    match reason {
        Some(OPEN_FAILED) => Some(OPEN_FAILED_RETRY_MS),
        Some(reason) if TRANSIENT_REFUSALS.contains(&reason) => Some(RETRY_MS),
        _ => None,
    }
}

/// `microphoneAccessOpen`: granted, or an OS with no grant to give.
pub fn access_open(status: MediaAccessStatus) -> bool {
    matches!(
        status,
        MediaAccessStatus::Granted | MediaAccessStatus::NotApplicable
    )
}

/// `microphoneAccessOpen` of the grants as the Studio last read them (at
/// launch and each time the main window comes to the front); none read yet
/// is closed, so a never-asked Mac never opens the microphone cold.
pub fn access_open_of(media: Option<&crate::desktop::permissions::MediaAccessSnapshot>) -> bool {
    media.is_some_and(|media| access_open(media.microphone))
}

/// `warmMicrophoneMeterOnly`: with Keep microphone ready off the standing-by
/// microphone serves the meter only, and Record never takes it.
pub fn meter_only(keep_microphone_warm: bool) -> bool {
    !keep_microphone_warm
}

/// What owns the microphone besides the standing-by source: a session or the
/// Clips ring, which meter it on their bus, or a performance check. The
/// check's takes are hidden from the app (the backend withholds their
/// `recording.status`), yet each one's start closes the standing-by
/// microphone; counted here, the check's end re-arms it. Without it first-run
/// setup, which starts the check as it opens, kept a dead Sound check meter
/// once the check was over (P1479 on Windows, where the meter is the
/// backend's).
pub fn bus_owns_microphone(
    session_active: bool,
    audio_bus_active: bool,
    performance: &super::performance_check::PerformanceView,
) -> bool {
    session_active
        || audio_bus_active
        || performance.hold
        || performance
            .state
            .as_ref()
            .is_some_and(|state| state.running)
}

/// The pages whose meters it feeds (`StudioMicVisualProvider`'s `enabled`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MeterPage {
    Studio,
    Sources,
    /// First-run setup, for as long as it is open, whatever its step
    /// (`first-run-setup.tsx` wraps it in `StudioMicVisualProvider enabled`):
    /// its Sound check's meter and "Set level for me" read this feed.
    Setup,
}

/// What the effect reads, besides the pages.
#[derive(Debug, Clone, PartialEq)]
pub struct WarmInputs {
    pub connected: bool,
    /// `microphoneAccessOpen` of the grant the Studio holds
    /// ([`access_open_of`]).
    pub access_open: bool,
    pub room_open: bool,
    pub microphone_id: Option<String>,
    /// `isBackendMeteredMicrophoneId` of it.
    pub backend_metered: bool,
    pub muted: bool,
    pub gain_db: f64,
    pub keep_microphone_warm: bool,
    /// A session or the Clips ring owns (and meters) the microphone.
    pub bus_owns: bool,
}

/// One request to send.
#[derive(Debug, Clone, PartialEq)]
pub enum WarmAction {
    Arm {
        microphone_id: String,
        gain_db: f64,
        muted: bool,
        meter_only: bool,
    },
    Disarm,
}

#[derive(Debug, Clone, PartialEq)]
pub struct WarmDue {
    pub at: Instant,
    pub revision: u64,
    pub action: WarmAction,
}

/// The effect's state without the UI: the pages that show, the grant, the
/// inputs last followed, the backend's last answer and the next request.
#[derive(Debug, Clone, Default)]
pub struct WarmMicCore {
    studio_shown: bool,
    sources_shown: bool,
    setup_shown: bool,
    /// The main window is not on screen (minimized, hidden or fully covered):
    /// `documentVisible` false. Starts on screen.
    window_hidden: bool,
    /// The inputs last followed: connected, a bus owns it, and the request.
    followed: Option<(bool, bool, Option<WarmAction>)>,
    revision: u64,
    pub status: Option<WarmMicrophoneStatus>,
    pub due: Option<WarmDue>,
}

impl WarmMicCore {
    /// A page shows or hides. True when it changed.
    pub fn set_page(&mut self, page: MeterPage, shown: bool) -> bool {
        let slot = match page {
            MeterPage::Studio => &mut self.studio_shown,
            MeterPage::Sources => &mut self.sources_shown,
            MeterPage::Setup => &mut self.setup_shown,
        };
        let changed = *slot != shown;
        *slot = shown;
        changed
    }

    /// The main window went on or off screen (`documentVisible`). True when it
    /// changed.
    pub fn set_window_visible(&mut self, visible: bool) -> bool {
        let changed = self.window_hidden == visible;
        self.window_hidden = !visible;
        changed
    }

    /// `warmWanted`: a page shows in a window that is on screen, the grant is
    /// open, a backend-metered, unmuted microphone is selected, and no room is
    /// open.
    pub fn wanted(&self, inputs: &WarmInputs) -> bool {
        (self.studio_shown || self.sources_shown || self.setup_shown)
            && !self.window_hidden
            && inputs.access_open
            && inputs.connected
            && !inputs.room_open
            && inputs.backend_metered
            && !inputs.muted
            && inputs
                .microphone_id
                .as_deref()
                .is_some_and(|id| !id.is_empty())
    }

    /// The effects on their dependencies: a change arms (unless a bus owns
    /// the microphone) or disarms now. The first look disarms too when the
    /// microphone isn't wanted, as Electron's effect does on mount: a backend
    /// that outlived a crash (S4.M1) may still hold it, and a disarm with
    /// nothing armed is harmless. The connection is part of what is followed:
    /// while disconnected nothing is due (there is nobody to ask), and the
    /// first connected look, or a reconnect, sends what is wanted then.
    /// True when a request fell due.
    pub fn follow(&mut self, inputs: &WarmInputs, now: Instant) -> bool {
        let wanted = self.wanted(inputs);
        let action = wanted.then(|| WarmAction::Arm {
            microphone_id: inputs.microphone_id.clone().unwrap_or_default(),
            gain_db: inputs.gain_db,
            muted: inputs.muted,
            meter_only: meter_only(inputs.keep_microphone_warm),
        });
        let key = (inputs.connected, inputs.bus_owns, action.clone());
        if self.followed.as_ref() == Some(&key) {
            return false;
        }
        self.followed = Some(key);
        self.revision += 1;
        self.due = match action {
            _ if !inputs.connected => None,
            Some(_) if inputs.bus_owns => None,
            Some(arm) => Some(WarmDue {
                at: now,
                revision: self.revision,
                action: arm,
            }),
            None => Some(WarmDue {
                at: now,
                revision: self.revision,
                action: WarmAction::Disarm,
            }),
        };
        if !wanted {
            self.status = None;
        }
        self.due.is_some()
    }

    /// The request due by `now`, taken.
    pub fn take_due(&mut self, now: Instant) -> Option<WarmDue> {
        if self.due.as_ref().is_some_and(|due| due.at <= now) {
            self.due.take()
        } else {
            None
        }
    }

    /// The backend answered `request` (`None`: the call failed; a cold open
    /// at Record is the fallback, so nothing is said). An answer for an
    /// older request is dropped. A refused arm is asked again on its delay.
    pub fn answered(
        &mut self,
        request: &WarmDue,
        status: Option<WarmMicrophoneStatus>,
        now: Instant,
    ) -> bool {
        if request.revision != self.revision {
            return false;
        }
        let Some(status) = status else {
            return false;
        };
        if let WarmAction::Arm { .. } = request.action
            && !status.armed
            && let Some(delay) = retry_delay_ms(status.reason.as_deref())
        {
            self.due = Some(WarmDue {
                at: now + Duration::from_millis(delay),
                revision: self.revision,
                action: request.action.clone(),
            });
        }
        if matches!(request.action, WarmAction::Disarm) {
            self.status = None;
        } else {
            self.status = Some(status);
        }
        true
    }

    /// The Sources page's `warmMicrophone` input: armed, and whether the last
    /// arm failed to open the device.
    pub fn armed_and_open_failed(&self) -> (Option<bool>, bool) {
        match &self.status {
            Some(status) => (
                Some(status.armed),
                !status.armed && status.reason.as_deref() == Some(OPEN_FAILED),
            ),
            None => (None, false),
        }
    }
}

impl<B: StudioBackend> Studio<B> {
    /// What the standing-by microphone follows, for a smoke whose meter never
    /// moves (`studio-state`'s `warmFollow`): the pages, the window and the
    /// last decision (`None` before the first look).
    pub fn warm_microphone_follow_json(&self) -> serde_json::Value {
        let inner = self.lock();
        let core = &inner.warm_mic;
        serde_json::json!({
            "studioShown": core.studio_shown,
            "sourcesShown": core.sources_shown,
            "setupShown": core.setup_shown,
            "windowHidden": core.window_hidden,
            "followed": core.followed.as_ref().map(|(connected, bus_owns, action)| serde_json::json!({
                "connected": connected,
                "busOwns": bus_owns,
                "action": format!("{action:?}"),
            })),
        })
    }

    /// A meter page shows or hides (`StudioMicVisualProvider`'s `enabled`).
    /// The grant is the one the Studio holds, read again each time the main
    /// window comes to the front, wherever the page is.
    pub fn set_microphone_meter_shown(&self, page: MeterPage, shown: bool) {
        let changed = self.lock().warm_mic.set_page(page, shown);
        if changed {
            self.publish();
            self.settings_retry.notify_one();
        }
    }

    /// The main window went on or off screen (`documentVisible`): off screen
    /// the standing-by microphone is disarmed at once, and armed again when
    /// the window shows.
    pub fn set_microphone_window_visible(&self, visible: bool) {
        let changed = self.lock().warm_mic.set_window_visible(visible);
        if changed {
            self.publish();
            self.settings_retry.notify_one();
        }
    }

    /// The driver's standing-by microphone request, when it falls due.
    pub(super) async fn warm_microphone_due(&self) {
        let request = self.lock().warm_mic.take_due(Instant::now());
        let Some(request) = request else {
            return;
        };
        let (method, params) = match &request.action {
            WarmAction::Arm {
                microphone_id,
                gain_db,
                muted,
                meter_only,
            } => {
                let mut params = json!({
                    "microphoneId": microphone_id,
                    "microphoneGainDb": gain_db,
                    "microphoneMuted": muted,
                });
                // Sent only when set, so the default request is unchanged.
                if *meter_only {
                    params["meterOnly"] = json!(true);
                }
                (ARM_METHOD, params)
            }
            WarmAction::Disarm => (DISARM_METHOD, json!({})),
        };
        let answer = self
            .backend
            .microphone_request(method, params)
            .await
            .and_then(|value| super::backend::read_json::<WarmMicrophoneStatus>(method, value));
        match &answer {
            Ok(status) if !status.armed && matches!(request.action, WarmAction::Arm { .. }) => {
                self.config.logger.info(format!(
                    "Studio: the standing-by microphone was not armed ({})",
                    status.reason.as_deref().unwrap_or("no reason")
                ));
            }
            Err(error) => self.config.logger.info(format!(
                "Studio: {method} failed ({}): {}",
                error.code, error.message
            )),
            Ok(_) => {}
        }
        let changed = self
            .lock()
            .warm_mic
            .answered(&request, answer.ok(), Instant::now());
        self.settings_retry.notify_one();
        if changed {
            self.publish();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inputs() -> WarmInputs {
        WarmInputs {
            connected: true,
            access_open: true,
            room_open: false,
            microphone_id: Some("microphone:linux-pulse:mic".into()),
            backend_metered: true,
            muted: false,
            gain_db: 0.0,
            keep_microphone_warm: true,
            bus_owns: false,
        }
    }

    fn status(armed: bool, reason: Option<&str>) -> WarmMicrophoneStatus {
        WarmMicrophoneStatus {
            armed,
            device_id: None,
            device_name: None,
            reason: reason.map(str::to_string),
            captured_frames: 0,
            armed_for_ms: None,
        }
    }

    #[test]
    fn a_performance_check_owns_the_microphone_and_its_end_arms_it_again() {
        use super::super::performance_check::PerformanceView;
        use videorc_protocol::PerformanceCheckState;
        let state = |running| PerformanceCheckState {
            last_run_not_recorded: None,
            running,
            result: None,
            stale: false,
            unfinished: None,
        };
        let idle = PerformanceView::default();
        assert!(!bus_owns_microphone(false, false, &idle));
        assert!(bus_owns_microphone(true, false, &idle));
        assert!(bus_owns_microphone(false, true, &idle));
        // This app's own check, before the backend says it runs.
        let held = PerformanceView {
            hold: true,
            ..PerformanceView::default()
        };
        assert!(bus_owns_microphone(false, false, &held));
        // One the backend says runs (started elsewhere), and one that ended.
        let running = PerformanceView {
            state: Some(state(true)),
            ..PerformanceView::default()
        };
        assert!(bus_owns_microphone(false, false, &running));
        let done = PerformanceView {
            state: Some(state(false)),
            ..PerformanceView::default()
        };
        assert!(!bus_owns_microphone(false, false, &done));

        // Setup shows and the microphone stands by; the check starts (no
        // request: its takes close the standing-by source themselves) and
        // ends: armed again.
        let now = Instant::now();
        let mut core = WarmMicCore::default();
        core.set_page(MeterPage::Setup, true);
        assert!(core.follow(&inputs(), now));
        assert!(matches!(
            core.take_due(now).map(|due| due.action),
            Some(WarmAction::Arm { .. })
        ));
        let during = WarmInputs {
            bus_owns: bus_owns_microphone(false, false, &held),
            ..inputs()
        };
        assert!(!core.follow(&during, now));
        assert!(core.due.is_none());
        let after = WarmInputs {
            bus_owns: bus_owns_microphone(false, false, &done),
            ..inputs()
        };
        assert!(core.follow(&after, now));
        assert!(matches!(
            core.take_due(now).map(|due| due.action),
            Some(WarmAction::Arm { .. })
        ));
    }

    #[test]
    fn refusals_retry_on_electrons_delays() {
        assert_eq!(retry_delay_ms(Some("open-failed")), Some(15_000));
        for reason in ["session-active", "cleanup-pending", "opening", "superseded"] {
            assert_eq!(retry_delay_ms(Some(reason)), Some(3_000), "{reason}");
        }
        assert_eq!(retry_delay_ms(Some("not-coreaudio")), None);
        assert_eq!(retry_delay_ms(None), None);
        assert!(access_open(MediaAccessStatus::Granted));
        assert!(access_open(MediaAccessStatus::NotApplicable));
        assert!(!access_open(MediaAccessStatus::NotDetermined));
        assert!(meter_only(false) && !meter_only(true));
    }

    #[test]
    fn first_run_setup_feeds_its_sound_check_whatever_page_is_behind_it() {
        let now = Instant::now();
        let mut core = WarmMicCore::default();
        core.follow(&inputs(), now);
        core.take_due(now);
        // Setup opens over a page with no meter (Settings' Run setup again).
        assert!(core.set_page(MeterPage::Setup, true));
        assert!(core.follow(&inputs(), now));
        assert!(matches!(
            core.take_due(now).map(|due| due.action),
            Some(WarmAction::Arm { .. })
        ));
        // Setup closes: disarm.
        assert!(core.set_page(MeterPage::Setup, false));
        assert!(core.follow(&inputs(), now));
        assert_eq!(
            core.take_due(now).map(|due| due.action),
            Some(WarmAction::Disarm)
        );
    }

    #[test]
    fn it_arms_only_while_a_meter_page_shows_the_grant_open_and_no_bus_owns_it() {
        let now = Instant::now();
        let mut core = WarmMicCore::default();
        // Nothing shows: the first look disarms (a backend that outlived a
        // crash may still hold the microphone), and only once.
        assert!(core.follow(&inputs(), now));
        assert_eq!(
            core.take_due(now).map(|due| due.action),
            Some(WarmAction::Disarm)
        );
        assert!(!core.follow(&inputs(), now));
        assert!(core.due.is_none());
        // Sources shows with the grant: arm now, meter and Record alike.
        assert!(core.set_page(MeterPage::Sources, true));
        assert!(core.follow(&inputs(), now));
        let due = core.take_due(now).expect("an arm");
        assert!(matches!(
            due.action,
            WarmAction::Arm {
                meter_only: false,
                ..
            }
        ));
        // The same inputs again: nothing new.
        assert!(!core.follow(&inputs(), now));
        // A bus owns the microphone: no request while it does.
        assert!(!core.follow(
            &WarmInputs {
                bus_owns: true,
                ..inputs()
            },
            now
        ));
        assert!(core.due.is_none());
        // The page goes: disarm.
        core.set_page(MeterPage::Sources, false);
        assert!(core.follow(&inputs(), now));
        assert_eq!(
            core.take_due(now).map(|due| due.action),
            Some(WarmAction::Disarm)
        );
        // A muted microphone, a closed grant, a room or a non-metered one is
        // never armed.
        for case in [
            WarmInputs {
                muted: true,
                ..inputs()
            },
            WarmInputs {
                room_open: true,
                ..inputs()
            },
            WarmInputs {
                backend_metered: false,
                ..inputs()
            },
        ] {
            let mut core = WarmMicCore::default();
            core.set_page(MeterPage::Studio, true);
            assert!(!core.wanted(&case), "{case:?}");
        }
        let mut closed = WarmMicCore::default();
        closed.set_page(MeterPage::Studio, true);
        assert!(!closed.wanted(&WarmInputs {
            access_open: false,
            ..inputs()
        }));
        // Keep microphone ready off: meter only.
        let mut core = WarmMicCore::default();
        core.set_page(MeterPage::Studio, true);
        core.follow(
            &WarmInputs {
                keep_microphone_warm: false,
                ..inputs()
            },
            now,
        );
        assert!(matches!(
            core.take_due(now).map(|due| due.action),
            Some(WarmAction::Arm {
                meter_only: true,
                ..
            })
        ));
    }

    /// S4.M1: the first look comes before the backend connects; the first
    /// connected look disarms a microphone that isn't wanted (a backend that
    /// outlived a crash may hold it), once, and a reconnect sends again.
    #[test]
    fn nothing_is_due_until_connected_then_the_first_look_disarms_once() {
        let now = Instant::now();
        let mut core = WarmMicCore::default();
        let offline = WarmInputs {
            connected: false,
            ..inputs()
        };
        // Before the connection: nothing to send.
        assert!(!core.follow(&offline, now));
        assert!(core.due.is_none());
        // Connected, nothing shows: one Disarm.
        assert!(core.follow(&inputs(), now));
        assert_eq!(
            core.take_due(now).map(|due| due.action),
            Some(WarmAction::Disarm)
        );
        assert!(!core.follow(&inputs(), now));
        assert!(core.due.is_none());
        // Wanted: arm; the connection drops (nothing due) and comes back: arm again.
        core.set_page(MeterPage::Sources, true);
        assert!(core.follow(&inputs(), now));
        assert!(matches!(
            core.take_due(now).map(|due| due.action),
            Some(WarmAction::Arm { .. })
        ));
        assert!(!core.follow(&offline, now));
        assert!(core.due.is_none());
        assert!(core.follow(&inputs(), now));
        assert!(matches!(
            core.take_due(now).map(|due| due.action),
            Some(WarmAction::Arm { .. })
        ));
    }

    /// `documentVisible`: a minimized, hidden or covered window disarms at
    /// once, and showing it again arms again.
    #[test]
    fn the_window_going_off_screen_disarms_and_coming_back_arms() {
        let now = Instant::now();
        let mut core = WarmMicCore::default();
        core.set_page(MeterPage::Studio, true);
        assert!(core.follow(&inputs(), now));
        assert!(matches!(
            core.take_due(now).map(|due| due.action),
            Some(WarmAction::Arm { .. })
        ));
        // Off screen: not wanted, disarm now.
        assert!(core.set_window_visible(false));
        assert!(!core.set_window_visible(false));
        assert!(!core.wanted(&inputs()));
        assert!(core.follow(&inputs(), now));
        assert_eq!(
            core.take_due(now).map(|due| due.action),
            Some(WarmAction::Disarm)
        );
        // Back on screen: armed again.
        assert!(core.set_window_visible(true));
        assert!(core.wanted(&inputs()));
        assert!(core.follow(&inputs(), now));
        assert!(matches!(
            core.take_due(now).map(|due| due.action),
            Some(WarmAction::Arm { .. })
        ));
        // A page hidden while the window is off screen stays disarmed.
        core.set_window_visible(false);
        core.set_page(MeterPage::Studio, false);
        core.set_window_visible(true);
        assert!(!core.wanted(&inputs()));
    }

    /// P436: a failed open is kept (the Sources page's line) and asked
    /// again 15 s later; an older answer is dropped.
    #[test]
    fn a_failed_open_is_kept_and_tried_again_fifteen_seconds_later() {
        let now = Instant::now();
        let mut core = WarmMicCore::default();
        core.set_page(MeterPage::Sources, true);
        core.follow(&inputs(), now);
        let arm = core.take_due(now).expect("an arm");
        assert!(core.answered(&arm, Some(status(false, Some("open-failed"))), now));
        assert_eq!(core.armed_and_open_failed(), (Some(false), true));
        let later = now + Duration::from_millis(15_000);
        assert!(core.take_due(now).is_none());
        let retry = core.take_due(later).expect("a retry");
        assert_eq!(retry.at, later);
        // It opens on the retry: the line goes.
        assert!(core.answered(&retry, Some(status(true, None)), now));
        assert_eq!(core.armed_and_open_failed(), (Some(true), false));
        assert!(core.due.is_none());
        // A newer microphone fences the old answer.
        core.follow(
            &WarmInputs {
                microphone_id: Some("microphone:linux-pulse:other".into()),
                ..inputs()
            },
            now,
        );
        assert!(!core.answered(&arm, Some(status(false, Some("open-failed"))), now));
        assert_eq!(core.armed_and_open_failed(), (Some(true), false));
    }

    /// The grant the Studio holds: given while the Studio stays shown, the
    /// microphone arms with no page change; revoked, it disarms.
    #[test]
    fn a_grant_given_while_the_studio_shows_arms_and_a_revoked_one_disarms() {
        let now = Instant::now();
        let mut core = WarmMicCore::default();
        core.set_page(MeterPage::Studio, true);
        let closed = WarmInputs {
            access_open: false,
            ..inputs()
        };
        core.follow(&closed, now);
        assert!(!matches!(
            core.take_due(now).map(|due| due.action),
            Some(WarmAction::Arm { .. })
        ));
        // Granted in System Settings, read back when the window returns.
        assert!(core.follow(&inputs(), now));
        assert!(matches!(
            core.take_due(now).map(|due| due.action),
            Some(WarmAction::Arm { .. })
        ));
        // Revoked: disarm.
        assert!(core.follow(&closed, now));
        assert_eq!(
            core.take_due(now).map(|due| due.action),
            Some(WarmAction::Disarm)
        );
    }

    /// A never-asked Mac (`NotDetermined`), a denied grant and grants not yet
    /// read never arm: the backend must not open the microphone cold.
    #[test]
    fn a_never_asked_or_unread_grant_never_arms() {
        use crate::desktop::permissions::MediaAccessSnapshot;
        let media = |microphone| MediaAccessSnapshot {
            camera: MediaAccessStatus::NotDetermined,
            microphone,
            screen: MediaAccessStatus::NotDetermined,
        };
        for status in [
            MediaAccessStatus::NotDetermined,
            MediaAccessStatus::Denied,
            MediaAccessStatus::Restricted,
            MediaAccessStatus::Unknown,
        ] {
            let access = access_open_of(Some(&media(status)));
            assert!(!access, "{status:?}");
            let now = Instant::now();
            let mut core = WarmMicCore::default();
            core.set_page(MeterPage::Studio, true);
            core.set_page(MeterPage::Sources, true);
            core.follow(
                &WarmInputs {
                    access_open: access,
                    ..inputs()
                },
                now,
            );
            assert!(
                !matches!(
                    core.take_due(now).map(|due| due.action),
                    Some(WarmAction::Arm { .. })
                ),
                "{status:?}"
            );
        }
        assert!(!access_open_of(None));
        assert!(access_open_of(Some(&media(MediaAccessStatus::Granted))));
        assert!(access_open_of(Some(&media(
            MediaAccessStatus::NotApplicable
        ))));
    }

    /// `isBackendMeteredMicrophoneId`: CoreAudio everywhere it appears, a
    /// PulseAudio/PipeWire source on Linux, a DirectShow one on Windows.
    #[test]
    fn the_backend_meters_coreaudio_pulse_on_linux_and_dshow_on_windows() {
        use super::super::audio_actions::is_backend_metered_microphone_id as metered;
        assert!(metered("microphone:coreaudio:42"));
        assert_eq!(
            metered("microphone:linux-pulse:616c73615f696e707574"),
            cfg!(target_os = "linux")
        );
        assert_eq!(
            metered("microphone:windows-dshow:4d6963726f70686f6e65"),
            cfg!(windows)
        );
        assert!(!metered("microphone:avfoundation:0"));
        assert!(!metered(""));
    }
}
