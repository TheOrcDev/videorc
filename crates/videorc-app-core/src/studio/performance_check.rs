//! Plan 212's performance check on the Output page (P655), from
//! `lib/performance-check.ts`, `lib/performance-check-line.ts` and
//! use-studio's `requestPerformanceCheck`.
//!
//! - **The state:** `performance.check.get` on every connection, then
//!   `performance.check.progress` (which rung) and `.completed` (the new
//!   state). The snapshot's [`PerformanceView`] carries both.
//! - **The run** ("Check this computer"): the check holds the session slot.
//!   The Clips ring steps aside first (a buffer-only session stops and the
//!   ring waits while [`PerformanceView::hold`] is set), the preview keeps
//!   its scene, then `performance.check.run` goes out with the ceiling. The
//!   hold ends when the check completes or the request fails.
//! - **The line** under the preset select: [`performance_line`].
//! - **Following the measurement** (issue #3115, `commitPerformanceCheck`):
//!   an install that never picked an output and is still on a shipped
//!   default moves to [`auto_apply_preset`]; anyone who chose one gets
//!   [`too_heavy_notice`] once per finished check, and the suggestion in
//!   Recording → Output.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::Value;
use videorc_protocol::{
    PerformanceCheckNotRecorded, PerformanceCheckProgress, PerformanceCheckResult,
    PerformanceCheckRunParams, PerformanceCheckRung, PerformanceCheckRungVerdict,
    PerformanceCheckState, RecordingState, VideoPreset, VideoSettings,
};

use super::capture_config;
use super::clips_ring::StudioFacts;
use super::families;
use super::inspector::format_video_quality;
use super::session::session_is_replay_only;
use super::{Inner, Studio, StudioBackend, keys};
use crate::client::RpcError;

pub const GET_METHOD: &str = "performance.check.get";
pub const RUN_METHOD: &str = "performance.check.run";
pub const PROGRESS_EVENT: &str = "performance.check.progress";
pub const COMPLETED_EVENT: &str = "performance.check.completed";

/// How long the ring's stop may take before the check runs anyway.
const RING_STOP_WAIT: Duration = Duration::from_secs(5);
const MAX_CEILING_PIXELS: u64 = 3840 * 2160;
/// `AUTO_APPLY_CEILING`: the pre-check default. An automatic apply never
/// goes above it: a machine that can hold 4K is told so, not silently moved
/// to 30 Mbps files.
const AUTO_APPLY_CEILING: &str = "tutorial-1440p30";
/// `LADDER_PRESETS`: top-down, as the backend's ladder (`full_ladder`).
const LADDER_PRESETS: [&str; 6] = [
    "record-4k30",
    "tutorial-1440p30",
    "stream-safe-1080p60",
    "tutorial-1080p30",
    "tutorial-720p30",
    "tutorial-540p30",
];
/// `isShippedDefaultOutput`'s two defaults: 1440p30 before the check
/// existed, 1080p30 since.
const SHIPPED_DEFAULT_OUTPUTS: [&str; 2] = ["tutorial-1440p30", "tutorial-1080p30"];

/// What the Output page reads.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PerformanceView {
    /// `None` until the backend answered (an older one never does, and the
    /// page stays quiet).
    pub state: Option<PerformanceCheckState>,
    pub progress: Option<PerformanceCheckProgress>,
    /// A check this app started is running: the ring and the preview wait.
    pub hold: bool,
}

/// How long the Studio stays idle before a check that made way for a
/// recording runs again. Long enough that a second take, or a look at the
/// first one, comes before it.
const UNFINISHED_CHECK_IDLE: Duration = Duration::from_secs(120);

/// When a check that made way for a Record or Go Live
/// ([`PerformanceCheckState::unfinished`]) runs again: once the Studio has
/// been idle for [`UNFINISHED_CHECK_IDLE`], after the session or after the
/// next launch. One try each time, so a computer that stays busy is not asked
/// over and over. Nothing else starts a check by itself (plan 212 D1): this
/// only finishes one that was started.
#[derive(Debug, Default)]
pub(super) struct UnfinishedCheck {
    pub(super) due: Option<Instant>,
    tried: bool,
}

impl UnfinishedCheck {
    /// Follows every publish. True when the driver's timer must look again.
    pub(super) fn follow(
        &mut self,
        view: &PerformanceView,
        facts: &StudioFacts,
        connected: bool,
        now: Instant,
    ) -> bool {
        let recording = !facts.recording_replay_only
            && !matches!(
                facts.recording_state,
                RecordingState::Idle | RecordingState::Failed
            );
        if recording || facts.start_pending {
            self.tried = false;
        }
        let wanted = view
            .state
            .as_ref()
            .is_some_and(|state| !state.running && state.unfinished.is_some());
        let idle = connected
            && !recording
            && !facts.start_pending
            && !facts.stop_pending
            && !facts.check_hold
            && !facts.room_holds_camera;
        if !wanted || !idle || self.tried {
            self.due = None;
            return false;
        }
        if self.due.is_some() {
            return false;
        }
        self.due = Some(now + UNFINISHED_CHECK_IDLE);
        true
    }
}

/// How a given output stands against what this computer measured.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutputVerdict {
    Verified,
    TooHeavy,
    Unknown,
}

fn pixels(width: u32, height: u32) -> u64 {
    u64::from(width) * u64::from(height)
}

/// `a` is at least as demanding as `b` in both resolution and frame rate.
fn dominates(a: &VideoSettings, b: &VideoSettings) -> bool {
    pixels(a.width, a.height) >= pixels(b.width, b.height) && a.fps >= b.fps
}

fn label(video: &VideoSettings) -> String {
    format_video_quality(video.width, video.height, video.fps)
}

/// `isUntrustedPerformanceCheckResult`: Linux v1's `belowFloor` with every
/// measured rung `did-not-start` is a failed ladder, not a machine class.
pub fn is_untrusted(result: &PerformanceCheckResult) -> bool {
    if !result.below_floor || !result.capability_key.starts_with("performance-check-v1:") {
        return false;
    }
    let measured: Vec<_> = result
        .rungs
        .iter()
        .filter(|rung| rung.verdict != PerformanceCheckRungVerdict::Skipped)
        .collect();
    !measured.is_empty()
        && measured.iter().all(|rung| {
            rung.verdict == PerformanceCheckRungVerdict::Failed
                && rung.reasons.iter().any(|reason| reason == "did-not-start")
        })
}

/// `takeVerdict` (#3117): what a take at this rung gets. The D3D11 path's
/// verdict where the check measured it, else the CPU compositor's, which is
/// the rung's own. Mirrors the backend's `take_verdict`.
pub fn take_verdict(rung: &PerformanceCheckRung) -> PerformanceCheckRungVerdict {
    rung.d3d11
        .as_ref()
        .map_or(rung.verdict, |d3d11| d3d11.verdict)
}

/// `takeLadder`: the ladder a take was measured on, top-down to its first
/// pass. The backend keeps measuring the CPU compositor below that pass for
/// the CPU's own readers; those rungs say nothing about a take.
fn take_ladder(
    result: &PerformanceCheckResult,
) -> impl Iterator<Item = (&VideoSettings, PerformanceCheckRungVerdict)> + Clone {
    let mut passed = false;
    result
        .rungs
        .iter()
        .map(|rung| (&rung.video, take_verdict(rung)))
        .take_while(move |(_, verdict)| {
            let before_the_pass = !passed;
            passed |= *verdict == PerformanceCheckRungVerdict::Passed;
            before_the_pass
        })
}

fn verdict_on<'a>(
    video: &VideoSettings,
    ladder: impl Iterator<Item = (&'a VideoSettings, PerformanceCheckRungVerdict)> + Clone,
) -> OutputVerdict {
    if ladder.clone().any(|(rung, verdict)| {
        verdict == PerformanceCheckRungVerdict::Passed && dominates(rung, video)
    }) {
        return OutputVerdict::Verified;
    }
    if ladder.into_iter().any(|(rung, verdict)| {
        verdict == PerformanceCheckRungVerdict::Failed && dominates(video, rung)
    }) {
        return OutputVerdict::TooHeavy;
    }
    OutputVerdict::Unknown
}

/// `outputVerdict`: how a take at this output stands, for Recording Output,
/// the automatic apply and its notices. On Windows that is the D3D11 path
/// where it was measured, so it agrees with `result.recommended`.
pub fn output_verdict(
    video: &VideoSettings,
    result: Option<&PerformanceCheckResult>,
) -> OutputVerdict {
    let Some(result) = result.filter(|result| !is_untrusted(result)) else {
        return OutputVerdict::Unknown;
    };
    verdict_on(video, take_ladder(result))
}

/// `cpuOutputVerdict`: the same question for the CPU compositor and a
/// software encoder, from each rung's own verdict. The software stream cap
/// reads this one.
pub fn cpu_output_verdict(
    video: &VideoSettings,
    result: Option<&PerformanceCheckResult>,
) -> OutputVerdict {
    let Some(result) = result.filter(|result| !is_untrusted(result)) else {
        return OutputVerdict::Unknown;
    };
    verdict_on(
        video,
        result.rungs.iter().map(|rung| (&rung.video, rung.verdict)),
    )
}

/// `cpuRecommendation`: what the check recommends for the CPU compositor and
/// a software encoder, as `(recommended, below_floor)`. It is the backend's
/// `recommend` over each rung's own verdict. `result.recommended` and
/// `result.below_floor` follow the take (#3117), which on Windows is the
/// D3D11 path where it was measured, so the CPU's readers (the software
/// stream cap, CPU Go Live headroom) take theirs from here. A check that
/// measured no D3D11 rung has one ladder, and its own answer is returned.
pub fn cpu_recommendation(result: &PerformanceCheckResult) -> (VideoSettings, bool) {
    let own = || (result.recommended.clone(), result.below_floor);
    let Some(floor) = result.rungs.last() else {
        return own();
    };
    if result.rungs.iter().all(|rung| rung.d3d11.is_none()) {
        return own();
    }
    match result
        .rungs
        .iter()
        .find(|rung| rung.verdict == PerformanceCheckRungVerdict::Passed)
    {
        Some(passed) => (passed.video.clone(), false),
        None => (
            floor.video.clone(),
            floor.verdict == PerformanceCheckRungVerdict::Failed,
        ),
    }
}

/// `shouldRunPerformanceCheck`: run when nothing was ever measured, or it
/// was measured on other hardware (stale), or the result is untrusted. `None`
/// (the backend has not answered, or an older one never does) never runs.
pub fn should_run(state: Option<&PerformanceCheckState>) -> bool {
    state.is_some_and(|state| {
        !state.running && (state.result.as_ref().is_none_or(is_untrusted) || state.stale)
    })
}

/// `firstRunSetupStartsPerformanceCheck`: first-run setup (not a replay of it
/// from Settings) starts the check as it opens, behind the setup card, when
/// no take is running and [`should_run`] says so.
pub fn first_run_starts(
    first_run: bool,
    session_active: bool,
    state: Option<&PerformanceCheckState>,
) -> bool {
    first_run && !session_active && should_run(state)
}

/// `videoPresets[name]`, typed.
fn preset_video(name: &str) -> Option<VideoSettings> {
    serde_json::from_value(capture_config::video_preset(name)?).ok()
}

/// `autoApplyPreset`: the preset an untouched install is moved to, or `None`
/// to leave it. Below the floor that is the recommendation (the floor, even
/// unverified); otherwise the best verified 30 fps ladder rung at or under
/// [`AUTO_APPLY_CEILING`].
pub fn auto_apply_preset(result: &PerformanceCheckResult) -> Option<VideoPreset> {
    if is_untrusted(result) {
        return None;
    }
    if result.below_floor {
        return Some(result.recommended.preset.clone());
    }
    let ceiling = preset_video(AUTO_APPLY_CEILING)?;
    LADDER_PRESETS
        .iter()
        .filter_map(|name| preset_video(name))
        .find(|video| {
            video.fps <= 30
                && dominates(&ceiling, video)
                && output_verdict(video, Some(result)) == OutputVerdict::Verified
        })
        .map(|video| video.preset)
}

/// `isShippedDefaultOutput`: only an output nobody picked may be moved.
/// Installs older than the "chosen by user" flag are judged by value: still
/// on a shipped default means never chosen.
pub fn is_shipped_default_output(video: &VideoSettings) -> bool {
    SHIPPED_DEFAULT_OUTPUTS
        .iter()
        .filter_map(|name| preset_video(name))
        .any(|shipped| {
            pixels(video.width, video.height) == pixels(shipped.width, shipped.height)
                && video.fps == shipped.fps
                && video.bitrate_kbps == shipped.bitrate_kbps
        })
}

/// The output a capture config moves to when the check says `preset`
/// (`commitPerformanceCheck`'s `setCaptureConfig`): `videoPresets[preset]`
/// in the layout's orientation. `None` when the config's output is not a
/// shipped default, or already has that size and rate.
pub fn followed_output(config: &Value, preset: &VideoPreset) -> Option<Value> {
    let current: VideoSettings = serde_json::from_value(config.get("video")?.clone()).ok()?;
    if !is_shipped_default_output(&current) {
        return None;
    }
    let name = serde_json::to_value(preset).ok()?;
    let vertical = config
        .pointer("/layout/layoutPreset")
        .and_then(Value::as_str)
        .is_some_and(capture_config::layout_preset_is_vertical);
    let next = capture_config::coerce_video_to_orientation(
        &capture_config::video_preset(name.as_str()?)?,
        vertical,
    );
    let unchanged = next["width"].as_u64() == Some(u64::from(current.width))
        && next["height"].as_u64() == Some(u64::from(current.height))
        && next["fps"].as_u64() == Some(u64::from(current.fps));
    (!unchanged).then_some(next)
}

/// `performanceCheckTooHeavyToast`'s words: a finished check found the
/// chosen output heavier than what held, and the lighter preset is one press.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TooHeavyNotice {
    pub title: String,
    pub description: String,
    pub action_label: String,
    pub preset: VideoPreset,
}

/// `performanceCheckTooHeavyToast`: `None` below the floor (the floor is
/// recommended even when it failed; never claim it held), for a shipped
/// default (the check moves those itself) and for anything not too heavy.
pub fn too_heavy_notice(
    chosen: &VideoSettings,
    result: &PerformanceCheckResult,
) -> Option<TooHeavyNotice> {
    if result.below_floor
        || is_shipped_default_output(chosen)
        || output_verdict(chosen, Some(result)) != OutputVerdict::TooHeavy
    {
        return None;
    }
    let recommended = label(&result.recommended);
    Some(TooHeavyNotice {
        title: format!("{} is too heavy for this computer", label(chosen)),
        description: format!("Recordings will stutter. {recommended} held steady."),
        action_label: format!("Use {recommended}"),
        preset: result.recommended.preset.clone(),
    })
}

/// What a too-heavy notice was said about: the output the check found too
/// heavy, the check that found it, and the lighter preset it offers. The
/// notice's "Use …" carries this (review of #3118). The preset alone does
/// not say which notice a press answers: on one weak verdict 4K30 and 4K60
/// are both too heavy and both offer 720p30.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TooHeavyOffer {
    /// The output the notice named.
    pub chosen: VideoSettings,
    /// The check it was read from (`checkedAt`).
    pub checked_at: String,
    /// The lighter output it offers.
    pub preset: VideoPreset,
}

/// [`too_heavy_notice`] with the identity its press carries.
fn too_heavy_offer(
    chosen: &VideoSettings,
    result: &PerformanceCheckResult,
) -> Option<(TooHeavyNotice, TooHeavyOffer)> {
    let notice = too_heavy_notice(chosen, result)?;
    let offer = TooHeavyOffer {
        chosen: chosen.clone(),
        checked_at: result.checked_at.clone(),
        preset: notice.preset.clone(),
    };
    Some((notice, offer))
}

/// `performanceCheckCeiling`: the largest output worth testing, the
/// selected one or the display's native size when larger (capped at 4K).
/// `display` is in device pixels.
pub fn ceiling(
    selected: &VideoSettings,
    display: Option<(u32, u32)>,
    separate_source_recordings: bool,
) -> PerformanceCheckRunParams {
    let ceiling_fps = selected.fps.max(30);
    let (ceiling_width, ceiling_height) = match display {
        Some((width, height))
            if pixels(width, height) > pixels(selected.width, selected.height) =>
        {
            if pixels(width, height) > MAX_CEILING_PIXELS {
                (3840, 2160)
            } else {
                (width, height)
            }
        }
        _ => (selected.width, selected.height),
    };
    PerformanceCheckRunParams {
        ceiling_width,
        ceiling_height,
        ceiling_fps,
        separate_source_recordings,
    }
}

/// The line's tone: the warning rides on the icon, the words stay plain.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineTone {
    Muted,
    Warning,
}

/// `PerformanceCheckLine`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PerformanceLine {
    pub tone: LineTone,
    pub busy: bool,
    pub text: String,
    /// "Use {recommended}" next to the text.
    pub apply: Option<(VideoPreset, String)>,
    /// "Check this computer" or "Check again".
    pub check_label: Option<&'static str>,
    /// What pressing the check costs, for its tooltip.
    pub check_hint: Option<&'static str>,
}

pub const CHECK_THIS_COMPUTER: &str = "Check this computer";
pub const CHECK_AGAIN: &str = "Check again";
pub const HINT: &str = "Takes about 20 seconds.";
pub const HINT_CLIPS: &str = "Takes about 20 seconds. Clips pauses while it runs.";

/// `performanceCheckLine`: the one line under the preset select. `None`
/// until the backend answered. `device_noun` is "Mac", "PC" or "computer".
pub fn performance_line(
    view: &PerformanceView,
    video: &VideoSettings,
    device_noun: &str,
    clips_on: bool,
) -> Option<PerformanceLine> {
    let mut line = line_words(view, video, device_noun)?;
    if line.check_label.is_some() {
        line.check_hint = Some(if clips_on { HINT_CLIPS } else { HINT });
    }
    Some(line)
}

fn line_words(
    view: &PerformanceView,
    video: &VideoSettings,
    device_noun: &str,
) -> Option<PerformanceLine> {
    let state = view.state.as_ref()?;
    let line = |tone: LineTone, text: String, check: Option<&'static str>| PerformanceLine {
        tone,
        busy: false,
        text,
        apply: None,
        check_label: check,
        check_hint: None,
    };
    if state.running || view.hold {
        let text = match &view.progress {
            Some(progress) => format!(
                "Checking what this computer can record… {}",
                label(&progress.video)
            ),
            None => "Checking what this computer can record…".into(),
        };
        return Some(PerformanceLine {
            busy: true,
            ..line(LineTone::Muted, text, None)
        });
    }
    // Plan 212 D3: a busy computer records nothing and keeps the verdict.
    if state.last_run_not_recorded == Some(PerformanceCheckNotRecorded::HostBusy) {
        return Some(line(
            LineTone::Warning,
            format!(
                "Your {device_noun} was busy, so the check stopped. Try again when it's quieter."
            ),
            Some(CHECK_AGAIN),
        ));
    }
    let Some(result) = state.result.as_ref().filter(|result| !is_untrusted(result)) else {
        return Some(line(
            LineTone::Muted,
            format!("Not checked on this {device_noun} yet."),
            Some(CHECK_THIS_COMPUTER),
        ));
    };
    // Plan 212 D1: the check never reruns on its own.
    if state.stale {
        return Some(line(
            LineTone::Muted,
            format!("Your {device_noun} changed since the last check."),
            Some(CHECK_AGAIN),
        ));
    }
    if result.below_floor {
        return Some(line(
            LineTone::Warning,
            format!(
                "Nothing held steady on this computer, not even {}. Close other apps and check again.",
                label(&result.recommended)
            ),
            Some(CHECK_AGAIN),
        ));
    }
    let recommended = label(&result.recommended);
    let same = pixels(video.width, video.height)
        == pixels(result.recommended.width, result.recommended.height)
        && video.fps == result.recommended.fps;
    let offer = (!same).then(|| {
        (
            result.recommended.preset.clone(),
            format!("Use {recommended}"),
        )
    });
    Some(match output_verdict(video, Some(result)) {
        OutputVerdict::Verified => line(
            LineTone::Muted,
            format!("{} is verified for this computer.", label(video)),
            Some(CHECK_AGAIN),
        ),
        OutputVerdict::TooHeavy => PerformanceLine {
            apply: offer,
            ..line(
                LineTone::Warning,
                format!(
                    "{} is too heavy for this computer. Recordings will stutter. {recommended} held steady.",
                    label(video)
                ),
                Some(CHECK_AGAIN),
            )
        },
        OutputVerdict::Unknown => PerformanceLine {
            apply: offer,
            ..line(
                LineTone::Muted,
                format!(
                    "{} hasn't been measured. {recommended} held steady.",
                    label(video)
                ),
                Some(CHECK_AGAIN),
            )
        },
    })
}

impl<B: StudioBackend> Studio<B> {
    /// `drive`'s timer fell due: the check that made way runs again, on its
    /// own task.
    pub(super) fn spawn_unfinished_check(self: &Arc<Self>) {
        let params = {
            let mut inner = self.lock();
            inner.unfinished_check.due = None;
            inner.unfinished_check.tried = true;
            inner
                .performance
                .state
                .as_ref()
                .and_then(|state| state.unfinished.clone())
        };
        let Some(params) = params else {
            return;
        };
        self.config
            .logger
            .info("[performance-check] running again the check that made way for a recording");
        let studio = self.clone();
        tokio::spawn(async move {
            if let Err(message) = studio.run_performance_check(params).await {
                studio
                    .config
                    .logger
                    .info(format!("[performance-check] not run again: {message}"));
            }
        });
    }

    /// `performance.check.get`, on every connection. An older backend has
    /// no such method: the line stays away.
    pub(super) async fn read_performance_check(&self, generation: u64) {
        let Ok(answer) = self
            .backend
            .performance_request(GET_METHOD, Value::Null)
            .await
        else {
            return;
        };
        let Ok(state) = serde_json::from_value::<PerformanceCheckState>(answer) else {
            return;
        };
        {
            let mut inner = self.lock();
            if inner.bootstrap_generation != generation {
                return;
            }
            // A backend that restarted mid-check never sends `completed`:
            // the read on the new connection ends the hold.
            if !state.running {
                inner.performance.hold = false;
                inner.performance.progress = None;
            }
            inner.performance.state = Some(state);
        }
        self.publish();
        self.follow_performance_check().await;
    }

    /// `commitPerformanceCheck`'s second half: an install that never picked
    /// an output and still sits on a shipped default follows the
    /// measurement; anyone who chose one only ever gets the suggestion.
    /// Before the UI settings are in, the output counts as chosen
    /// ([`families::output_chosen_by_user`]), so nothing moves.
    pub(super) async fn follow_performance_check(&self) {
        let staged = {
            let mut guard = self.lock();
            match self.stage_performance_follow(&mut guard) {
                Some(staged) => staged,
                None => return,
            }
        };
        let applied = match staged {
            Ok(()) => {
                self.publish();
                self.flush_settings().await
            }
            Err(error) => Err(error),
        };
        if let Err(error) = applied {
            self.config.logger.warn(format!(
                "[performance-check] couldn't follow the check's output: {}",
                error.message
            ));
        }
    }

    /// [`Self::follow_performance_check`]'s half under the lock: it reads
    /// the user-chosen flag and stages the followed output in one hold, so a
    /// pick made in between (`choose_output_video`, which marks the flag and
    /// then sets the same shipped default's value) is never written over
    /// (review of #3118). `None` when there is nothing to follow; else the
    /// staging's result, the write waiting in the journal.
    fn stage_performance_follow(&self, inner: &mut Inner) -> Option<Result<(), RpcError>> {
        let state = inner.performance.state.as_ref()?;
        if state.running || state.stale || families::output_chosen_by_user(&inner.settings) {
            return None;
        }
        let preset = state.result.as_ref().and_then(auto_apply_preset)?;
        inner.capture.sync(inner.settings.get(keys::CAPTURE_CONFIG));
        let video = followed_output(&inner.capture.config, &preset)?;
        let staged = self.stage_capture_config(inner, move |config| {
            capture_config::set_path(config, &["video"], Some(video));
        });
        if staged.is_ok() {
            // As `update_capture_config`: a running session hears it.
            self.stage_live_audio_and_kick(inner);
        }
        Some(staged)
    }

    /// The check's two events. True when the event was one of them.
    pub(super) async fn handle_performance_event(&self, event: &str, payload: &Value) -> bool {
        match event {
            PROGRESS_EVENT => {
                let Ok(progress) = serde_json::from_value(payload.clone()) else {
                    return true;
                };
                self.lock().performance.progress = Some(progress);
            }
            COMPLETED_EVENT => {
                let Ok(state) = serde_json::from_value(payload.clone()) else {
                    return true;
                };
                let mut inner = self.lock();
                inner.performance.state = Some(state);
                inner.performance.progress = None;
                inner.performance.hold = false;
            }
            _ => return false,
        }
        self.publish();
        if event == COMPLETED_EVENT {
            self.follow_performance_check().await;
        }
        true
    }

    /// "Check this computer" (`requestPerformanceCheck`): the ring steps
    /// aside, then the run. `Err` carries the refusal's words.
    pub async fn run_performance_check(
        &self,
        params: PerformanceCheckRunParams,
    ) -> Result<(), String> {
        {
            let mut inner = self.lock();
            if inner.performance.hold {
                return Ok(());
            }
            inner.performance.hold = true;
            inner.performance.progress = None;
        }
        self.publish();
        let replay_only = session_is_replay_only(self.lock().session.status());
        if replay_only {
            self.stop_buffer_only_session().await;
            let deadline = Instant::now() + RING_STOP_WAIT;
            while Instant::now() < deadline
                && self.lock().session.status().state != RecordingState::Idle
            {
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        }
        let params = serde_json::to_value(&params).map_err(|error| error.to_string())?;
        match self.backend.performance_request(RUN_METHOD, params).await {
            Ok(answer) => {
                if let Ok(state) = serde_json::from_value::<PerformanceCheckState>(answer) {
                    let mut inner = self.lock();
                    // A check that answered already finished releases now.
                    if !state.running {
                        inner.performance.hold = false;
                    }
                    inner.performance.state = Some(state);
                }
                self.publish();
                Ok(())
            }
            Err(error) => {
                self.lock().performance.hold = false;
                self.publish();
                Err(error.message)
            }
        }
    }

    /// The too-heavy notice's "Use …" (`publishOutputTooHeavy`'s `run`):
    /// chooses the offer's preset only while [`lighter_output_allowed`]
    /// holds, so the bell keeps the Output screen's lock and never applies a
    /// suggestion made for another output or by an earlier check. `Ok(true)`:
    /// the choice is staged (the Studio holds it and the store's write is
    /// sent, or waits in the journal for the retry). `Ok(false)`: nothing
    /// changed, and the notice stays.
    pub async fn use_lighter_output(&self, offer: &TooHeavyOffer) -> Result<bool, RpcError> {
        let staged = {
            let mut guard = self.lock();
            self.stage_lighter_output(&mut guard, offer)
        };
        match staged {
            None => Ok(false),
            Some(Err(error)) => Err(error),
            Some(Ok(())) => {
                self.publish();
                if let Err(error) = self.flush_settings().await {
                    self.config.logger.warn(format!(
                        "[performance-check] the lighter output waits to be stored: {}",
                        error.message
                    ));
                }
                Ok(true)
            }
        }
    }

    /// [`Self::use_lighter_output`]'s half under the lock (review of #3118).
    /// The session, the chosen output and the verdict are read in the same
    /// hold that stages the write, so none of these can land in between: a
    /// Record press, a newer check, an output picked elsewhere. The output
    /// and the check are compared with the ones the notice was said about,
    /// not only its preset. `None` when the press no longer applies; else
    /// the staging's result.
    fn stage_lighter_output(
        &self,
        inner: &mut Inner,
        offer: &TooHeavyOffer,
    ) -> Option<Result<(), RpcError>> {
        let capture = inner.settings_view().capture;
        let session = &inner.session;
        let session_active = (session.phase().is_active() && !session.status().replay_only)
            || session.start_pending()
            || session.stop_pending();
        if !lighter_output_allowed(
            session_active,
            capture.record_enabled,
            &capture.video,
            inner.performance.state.as_ref(),
            offer,
        ) {
            return None;
        }
        let video = serde_json::to_value(&offer.preset)
            .ok()
            .and_then(|name| name.as_str().and_then(capture_config::video_preset))?;
        Some(self.stage_output_choice(inner, &video))
    }
}

/// Whether a too-heavy notice's lighter output may be chosen: no session is
/// active (`is_session_active`: one owns the transport, or Record, Go Live
/// or Stop was pressed and not yet answered), Record is on, and the notice
/// is still the one the Studio would say now. That is: `chosen` is the
/// output it named, the latest finished check, not stale, is the one it was
/// read from, and that check still offers the same preset for it. The Output
/// screen withholds its own "Use …" for a running or stale check and locks
/// on the same session and Record facts.
fn lighter_output_allowed(
    session_active: bool,
    record_enabled: bool,
    chosen: &VideoSettings,
    state: Option<&PerformanceCheckState>,
    offer: &TooHeavyOffer,
) -> bool {
    if session_active || !record_enabled {
        return false;
    }
    state
        .filter(|state| !state.running && !state.stale)
        .and_then(|state| state.result.as_ref())
        .and_then(|result| too_heavy_offer(chosen, result))
        .is_some_and(|(_, current)| &current == offer)
}

/// [`lighter_output_allowed`] on a published snapshot: whether the bell
/// offers the press. The press itself is judged again where it is staged
/// ([`Studio::use_lighter_output`]).
pub fn lighter_output_applies(snapshot: &super::StudioSnapshot, offer: &TooHeavyOffer) -> bool {
    let capture = &snapshot.settings.capture;
    lighter_output_allowed(
        snapshot.session.is_session_active(),
        capture.record_enabled,
        &capture.video,
        snapshot.performance.state.as_ref(),
        offer,
    )
}

/// What a `performance.check.completed` does to the bell's too-heavy entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TooHeavyEntry {
    /// A check still running, or one with no result: the entry stays as it is.
    Unchanged,
    /// The check verified the chosen output, names nothing lighter, or is
    /// stale (measured on other hardware): an earlier suggestion is retired.
    Retire,
    /// The notice to say, and what its "Use …" carries.
    Say(TooHeavyNotice, TooHeavyOffer),
}

pub fn too_heavy_entry(chosen: &VideoSettings, state: &PerformanceCheckState) -> TooHeavyEntry {
    let Some(result) = state.result.as_ref().filter(|_| !state.running) else {
        return TooHeavyEntry::Unchanged;
    };
    match too_heavy_offer(chosen, result).filter(|_| !state.stale) {
        Some((notice, offer)) => TooHeavyEntry::Say(notice, offer),
        None => TooHeavyEntry::Retire,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn video(width: u32, height: u32, fps: u32) -> VideoSettings {
        serde_json::from_value(json!({
            "preset": "custom",
            "width": width,
            "height": height,
            "fps": fps,
            "bitrateKbps": 8000,
        }))
        .expect("video")
    }

    fn result(rungs: serde_json::Value, below_floor: bool, key: &str) -> PerformanceCheckResult {
        serde_json::from_value(json!({
            "capabilityKey": key,
            "checkedAt": "2026-11-25T00:00:00Z",
            "appVersion": "0.0.0",
            "durationMs": 1,
            "recommended": {
                "preset": "tutorial-1080p30",
                "width": 1920,
                "height": 1080,
                "fps": 30,
                "bitrateKbps": 8000
            },
            "belowFloor": below_floor,
            "rungs": rungs,
        }))
        .expect("result")
    }

    fn rung(width: u32, height: u32, fps: u32, verdict: &str) -> serde_json::Value {
        json!({
            "video": { "preset": "custom", "width": width, "height": height, "fps": fps, "bitrateKbps": 8000 },
            "verdict": verdict,
            "reasons": if verdict == "failed" { vec!["did-not-start"] } else { Vec::new() },
        })
    }

    fn view(state: serde_json::Value) -> PerformanceView {
        PerformanceView {
            state: Some(serde_json::from_value(state).expect("state")),
            ..PerformanceView::default()
        }
    }

    #[test]
    fn the_verdict_reads_the_rungs() {
        let measured = result(
            json!([
                rung(2560, 1440, 30, "failed"),
                rung(1920, 1080, 30, "passed")
            ]),
            false,
            "performance-check-v2:x",
        );
        assert_eq!(
            output_verdict(&video(1280, 720, 30), Some(&measured)),
            OutputVerdict::Verified
        );
        assert_eq!(
            output_verdict(&video(3840, 2160, 30), Some(&measured)),
            OutputVerdict::TooHeavy
        );
        assert_eq!(
            output_verdict(&video(1920, 1080, 60), Some(&measured)),
            OutputVerdict::Unknown
        );
        let untrusted = result(
            json!([rung(1280, 720, 30, "failed")]),
            true,
            "performance-check-v1:linux",
        );
        assert!(is_untrusted(&untrusted));
        assert_eq!(
            output_verdict(&video(640, 360, 30), Some(&untrusted)),
            OutputVerdict::Unknown
        );
    }

    /// A rung the check measured on both paths (#3117): its own verdict is
    /// the CPU compositor's, `d3d11` the take's.
    fn rung_on_both(
        width: u32,
        height: u32,
        fps: u32,
        cpu: &str,
        d3d11: &str,
    ) -> serde_json::Value {
        let mut both = rung(width, height, fps, cpu);
        both["d3d11"] = rung(width, height, fps, d3d11);
        both
    }

    /// #3117 review: the reviewer's case. The CPU compositor holds 1080p30,
    /// a take (on D3D11) holds only 720p30, and 720p30 is recommended.
    #[test]
    fn a_take_is_judged_on_the_d3d11_path_where_it_was_measured() {
        let mut weaker = result(
            json!([
                rung_on_both(1920, 1080, 30, "passed", "failed"),
                rung_on_both(1280, 720, 30, "passed", "passed")
            ]),
            false,
            "performance-check-v2:x",
        );
        weaker.recommended = video(1280, 720, 30);
        let p1080 = video(1920, 1080, 30);
        assert_eq!(
            output_verdict(&p1080, Some(&weaker)),
            OutputVerdict::TooHeavy
        );
        assert_eq!(
            output_verdict(&video(1280, 720, 30), Some(&weaker)),
            OutputVerdict::Verified
        );
        assert_eq!(
            cpu_output_verdict(&p1080, Some(&weaker)),
            OutputVerdict::Verified,
            "the CPU's readers keep the CPU compositor's verdict"
        );
        let line = performance_line(
            &view(json!({"running": false, "stale": false, "result": weaker})),
            &p1080,
            "PC",
            true,
        )
        .unwrap();
        assert_eq!(
            line.text,
            "1080p · 30 fps is too heavy for this computer. Recordings will stutter. 720p · 30 fps held steady."
        );
        assert_eq!(
            line.apply.map(|(_, label)| label).as_deref(),
            Some("Use 720p · 30 fps")
        );

        // The Iris Xe tester: the CPU compositor fails every rung above 540p,
        // a take holds 1080p30. Below the take's pass the backend only
        // finishes the CPU ladder, and those rungs say nothing about a take.
        let stronger = result(
            json!([
                rung_on_both(1920, 1080, 30, "failed", "passed"),
                rung(1280, 720, 30, "failed"),
                rung(960, 540, 30, "passed")
            ]),
            false,
            "performance-check-v2:x",
        );
        assert_eq!(
            output_verdict(&p1080, Some(&stronger)),
            OutputVerdict::Verified
        );
        assert_eq!(
            cpu_output_verdict(&p1080, Some(&stronger)),
            OutputVerdict::TooHeavy
        );
        // Never measured: above the ceiling, or 60 fps.
        for unmeasured in [video(2560, 1440, 30), video(1920, 1080, 60)] {
            assert_eq!(
                output_verdict(&unmeasured, Some(&stronger)),
                OutputVerdict::Unknown
            );
            assert_eq!(
                cpu_output_verdict(&unmeasured, Some(&stronger)),
                OutputVerdict::TooHeavy
            );
        }
        // The CPU ladder's own recommendation: the first rung it held.
        assert_eq!(cpu_recommendation(&weaker), (p1080.clone(), false));
        assert_eq!(cpu_recommendation(&stronger), (video(960, 540, 30), false));
        // Nothing held on the CPU: its floor, flagged, whatever a take held.
        let cpu_nothing = result(
            json!([
                rung_on_both(1280, 720, 30, "failed", "passed"),
                rung(960, 540, 30, "failed")
            ]),
            false,
            "performance-check-v2:x",
        );
        assert_eq!(
            cpu_recommendation(&cpu_nothing),
            (video(960, 540, 30), true)
        );
        // A check without the D3D11 path reads the same either way.
        let cpu_only = result(
            json!([
                rung(2560, 1440, 30, "failed"),
                rung(1920, 1080, 30, "passed")
            ]),
            false,
            "performance-check-v2:x",
        );
        for v in [video(3840, 2160, 30), p1080.clone(), video(1920, 1080, 60)] {
            assert_eq!(
                output_verdict(&v, Some(&cpu_only)),
                cpu_output_verdict(&v, Some(&cpu_only))
            );
        }
        assert_eq!(
            cpu_recommendation(&cpu_only),
            (cpu_only.recommended.clone(), cpu_only.below_floor),
            "one ladder: the check's own answer"
        );
    }

    #[test]
    fn the_line_says_each_state() {
        let v = video(2560, 1440, 30);
        assert_eq!(
            performance_line(&PerformanceView::default(), &v, "Mac", false),
            None
        );
        let unchecked = performance_line(
            &view(json!({"running": false, "stale": false})),
            &v,
            "Mac",
            true,
        )
        .unwrap();
        assert_eq!(unchecked.text, "Not checked on this Mac yet.");
        assert_eq!(unchecked.check_label, Some(CHECK_THIS_COMPUTER));
        assert_eq!(unchecked.check_hint, Some(HINT_CLIPS));
        let running = performance_line(
            &view(json!({"running": true, "stale": false})),
            &v,
            "Mac",
            false,
        )
        .unwrap();
        assert!(running.busy);
        assert_eq!(running.check_label, None);
        let busy = performance_line(
            &view(json!({"running": false, "stale": false, "lastRunNotRecorded": "host-busy"})),
            &v,
            "PC",
            false,
        )
        .unwrap();
        assert_eq!(busy.tone, LineTone::Warning);
        assert!(busy.text.starts_with("Your PC was busy"));
        let heavy_state = json!({
            "running": false,
            "stale": false,
            "result": serde_json::to_value(result(
                json!([rung(2560, 1440, 30, "failed"), rung(1920, 1080, 30, "passed")]),
                false,
                "performance-check-v2:x",
            )).unwrap(),
        });
        let heavy = performance_line(&view(heavy_state), &v, "Mac", false).unwrap();
        assert_eq!(heavy.tone, LineTone::Warning);
        assert_eq!(
            heavy.apply,
            Some((VideoPreset::Tutorial1080p30, "Use 1080p · 30 fps".into()))
        );
    }

    #[test]
    fn the_ceiling_is_the_larger_of_the_output_and_the_display() {
        let selected = video(1920, 1080, 30);
        let same = ceiling(&selected, Some((1440, 900)), false);
        assert_eq!(
            (same.ceiling_width, same.ceiling_height, same.ceiling_fps),
            (1920, 1080, 30)
        );
        let retina = ceiling(&selected, Some((2880, 1800)), true);
        assert_eq!((retina.ceiling_width, retina.ceiling_height), (2880, 1800));
        assert!(retina.separate_source_recordings);
        let huge = ceiling(&video(1280, 720, 60), Some((5120, 2880)), false);
        assert_eq!(
            (huge.ceiling_width, huge.ceiling_height, huge.ceiling_fps),
            (3840, 2160, 60)
        );
    }

    fn check_state(
        running: bool,
        stale: bool,
        result: Option<PerformanceCheckResult>,
    ) -> PerformanceCheckState {
        serde_json::from_value(json!({
            "running": running,
            "stale": stale,
            "result": result,
        }))
        .expect("state")
    }

    #[test]
    fn a_check_runs_when_nothing_was_measured_it_is_stale_or_untrusted() {
        assert!(should_run(Some(&check_state(false, false, None))));
        let fine = result(
            json!([rung(1920, 1080, 30, "passed")]),
            false,
            "performance-check-v1:mac",
        );
        assert!(!should_run(Some(&check_state(
            false,
            false,
            Some(fine.clone())
        ))));
        assert!(should_run(Some(&check_state(false, true, Some(fine)))));
        let untrusted = result(
            json!([rung(1280, 720, 30, "failed")]),
            true,
            "performance-check-v1:linux",
        );
        assert!(should_run(Some(&check_state(
            false,
            false,
            Some(untrusted)
        ))));
        // One already running, or no answer from the backend, never starts another.
        assert!(!should_run(Some(&check_state(true, false, None))));
        assert!(!should_run(None));
    }

    #[test]
    fn only_first_run_with_no_take_starts_the_check() {
        let fresh = check_state(false, false, None);
        assert!(first_run_starts(true, false, Some(&fresh)));
        assert!(
            !first_run_starts(false, false, Some(&fresh)),
            "a replay is not a first run"
        );
        assert!(
            !first_run_starts(true, true, Some(&fresh)),
            "a running take keeps its studio"
        );
    }

    // --- issue #3115: following the measurement (`performance-check.test.ts`) ---

    /// A result over named presets, as the Electron tests build theirs.
    fn ladder(
        rungs: &[(&str, &str)],
        recommended: &str,
        below_floor: bool,
    ) -> PerformanceCheckResult {
        let rungs: Vec<_> = rungs
            .iter()
            .map(|(preset, verdict)| {
                json!({
                    "video": capture_config::video_preset(preset).expect("preset"),
                    "verdict": verdict,
                    "reasons": if *verdict == "failed" { vec!["encoder-below-realtime"] } else { Vec::new() },
                })
            })
            .collect();
        serde_json::from_value(json!({
            "capabilityKey": "performance-check-v3:test",
            "checkedAt": "2026-12-14T00:00:00Z",
            "appVersion": "0.0.0",
            "durationMs": 6000,
            "recommended": capture_config::video_preset(recommended).expect("preset"),
            "belowFloor": below_floor,
            "rungs": rungs,
        }))
        .expect("result")
    }

    fn named(preset: &str) -> VideoSettings {
        preset_video(preset).expect("preset")
    }

    fn preset_name(preset: &VideoPreset) -> String {
        serde_json::to_value(preset)
            .unwrap()
            .as_str()
            .unwrap()
            .to_string()
    }

    /// The UHD 600 tester: 1440p30 selected on a 1080p display, only 720p holds.
    fn weak() -> PerformanceCheckResult {
        ladder(
            &[
                ("tutorial-1440p30", "failed"),
                ("tutorial-1080p30", "failed"),
                ("tutorial-720p30", "passed"),
            ],
            "tutorial-720p30",
            false,
        )
    }

    fn strong() -> PerformanceCheckResult {
        ladder(&[("record-4k30", "passed")], "record-4k30", false)
    }

    #[test]
    fn the_check_lowers_a_weak_machine_and_never_raises_one_above_the_old_default() {
        let apply =
            |result: &PerformanceCheckResult| auto_apply_preset(result).map(|p| preset_name(&p));
        assert_eq!(apply(&weak()).as_deref(), Some("tutorial-720p30"));
        assert_eq!(apply(&strong()).as_deref(), Some("tutorial-1440p30"));
        assert_eq!(
            apply(&ladder(
                &[("tutorial-1080p30", "passed")],
                "tutorial-1080p30",
                false
            ))
            .as_deref(),
            Some("tutorial-1080p30")
        );
        // Nothing passed: the unverified floor.
        let nothing = ladder(&[("tutorial-720p30", "failed")], "tutorial-720p30", true);
        assert_eq!(apply(&nothing).as_deref(), Some("tutorial-720p30"));
        // Plan 090 D1's floor, when only it held.
        let floor_held = ladder(
            &[
                ("tutorial-1080p30", "failed"),
                ("tutorial-720p30", "failed"),
                ("tutorial-540p30", "passed"),
            ],
            "tutorial-540p30",
            false,
        );
        assert_eq!(apply(&floor_held).as_deref(), Some("tutorial-540p30"));
        // Linux v1's did-not-start poison is never applied.
        let poison = result(
            json!([rung(1280, 720, 30, "failed")]),
            true,
            "performance-check-v1:linux",
        );
        assert_eq!(auto_apply_preset(&poison), None);
    }

    #[test]
    fn only_the_two_shipped_defaults_count_as_never_chosen() {
        assert!(is_shipped_default_output(&named("tutorial-1440p30")));
        assert!(is_shipped_default_output(&named("tutorial-1080p30")));
        assert!(!is_shipped_default_output(&named("record-4k30")));
        assert!(!is_shipped_default_output(&named("stream-youtube-1080p30")));
        let mut sixty = named("tutorial-1080p30");
        sixty.fps = 60;
        assert!(!is_shipped_default_output(&sixty));
    }

    #[test]
    fn the_followed_output_keeps_the_layouts_orientation_and_leaves_a_chosen_one() {
        let config = |video: &str, layout: &str| {
            json!({
                "video": capture_config::video_preset(video).expect("preset"),
                "layout": { "layoutPreset": layout },
            })
        };
        let preset = auto_apply_preset(&weak()).expect("preset");
        let landscape = followed_output(&config("tutorial-1080p30", "screen-camera"), &preset)
            .expect("a shipped default follows");
        assert_eq!(
            (landscape["width"].as_u64(), landscape["height"].as_u64()),
            (Some(1280), Some(720))
        );
        let vertical_layout = capture_config::DEFAULT_LAST_VERTICAL_PRESET;
        let portrait = followed_output(&config("tutorial-1080p30", vertical_layout), &preset)
            .expect("a shipped default follows");
        assert_eq!(
            (portrait["width"].as_u64(), portrait["height"].as_u64()),
            (Some(720), Some(1280))
        );
        assert_eq!(portrait["preset"], json!("custom"));
        // Chosen by value, or already there: nothing moves.
        assert_eq!(
            followed_output(&config("record-4k30", "screen-camera"), &preset),
            None
        );
        let at_1080 = auto_apply_preset(&ladder(
            &[("tutorial-1080p30", "passed")],
            "tutorial-1080p30",
            false,
        ))
        .expect("preset");
        assert_eq!(
            followed_output(&config("tutorial-1080p30", "screen-camera"), &at_1080),
            None
        );
    }

    #[test]
    fn a_chosen_output_heavier_than_what_held_is_said_once_with_the_lighter_one() {
        assert_eq!(
            too_heavy_notice(&named("record-4k30"), &weak()),
            Some(TooHeavyNotice {
                title: "4K · 30 fps is too heavy for this computer".into(),
                description: "Recordings will stutter. 720p · 30 fps held steady.".into(),
                action_label: "Use 720p · 30 fps".into(),
                preset: named("tutorial-720p30").preset,
            })
        );
        // Never claims the floor held when nothing passed.
        let nothing = ladder(&[("tutorial-720p30", "failed")], "tutorial-720p30", true);
        assert_eq!(too_heavy_notice(&named("tutorial-720p30"), &nothing), None);
        assert_eq!(too_heavy_notice(&named("record-4k30"), &nothing), None);
        // A shipped default is moved, not told; a verified one is fine.
        assert_eq!(too_heavy_notice(&named("tutorial-1080p30"), &weak()), None);
        assert_eq!(too_heavy_notice(&named("tutorial-720p30"), &weak()), None);
    }

    // --- the Studio following a finished check ---

    async fn studio_with(
        entries: serde_json::Value,
    ) -> Studio<crate::studio::test_support::Silent> {
        let studio = Studio::new(
            std::sync::Arc::new(crate::studio::test_support::Silent),
            crate::studio::StudioConfig::default(),
        );
        let snapshot: videorc_protocol::ui_settings::UiSettingsSnapshot =
            serde_json::from_value(json!({
                "revision": 1,
                "localStorageMigrated": true,
                "entries": entries,
            }))
            .expect("snapshot");
        studio.lock().settings.hydrate(snapshot);
        studio.publish();
        studio
    }

    fn completed(result: &PerformanceCheckResult, running: bool, stale: bool) -> Value {
        json!({ "running": running, "stale": stale, "result": result })
    }

    fn output(studio: &Studio<crate::studio::test_support::Silent>) -> (u32, u32, u32) {
        let video = studio.snapshot().settings.capture.video;
        (video.width, video.height, video.fps)
    }

    #[tokio::test]
    async fn an_untouched_install_follows_a_finished_check() {
        let studio = studio_with(json!({})).await;
        assert_eq!(output(&studio), (1920, 1080, 30), "the shipped default");
        assert!(
            studio
                .handle_performance_event(COMPLETED_EVENT, &completed(&weak(), false, false))
                .await
        );
        assert_eq!(output(&studio), (1280, 720, 30));
    }

    #[tokio::test]
    async fn a_running_or_stale_check_moves_nothing() {
        let studio = studio_with(json!({})).await;
        studio
            .handle_performance_event(COMPLETED_EVENT, &completed(&weak(), true, false))
            .await;
        studio
            .handle_performance_event(COMPLETED_EVENT, &completed(&weak(), false, true))
            .await;
        assert_eq!(output(&studio), (1920, 1080, 30));
    }

    #[tokio::test]
    async fn an_output_the_streamer_chose_is_never_moved() {
        // Chosen by the flag, still on the shipped default's value.
        let studio = studio_with({
            let mut entries = serde_json::Map::new();
            entries.insert(keys::OUTPUT_CHOSEN_BY_USER.into(), json!("1"));
            Value::Object(entries)
        })
        .await;
        studio
            .handle_performance_event(COMPLETED_EVENT, &completed(&weak(), false, false))
            .await;
        assert_eq!(output(&studio), (1920, 1080, 30));

        // Chosen here: the pick marks it, and the next check only suggests.
        let studio = studio_with(json!({})).await;
        let _ = studio
            .choose_output_video(capture_config::video_preset("tutorial-1080p30").unwrap())
            .await;
        assert!(families::output_chosen_by_user(&studio.lock().settings));
        studio
            .handle_performance_event(COMPLETED_EVENT, &completed(&weak(), false, false))
            .await;
        assert_eq!(output(&studio), (1920, 1080, 30));
    }

    /// Review of #3118: the follower used to read the flag under one hold
    /// and write under a second. A pick of the shipped default's own value
    /// landing between them (marked chosen, video still 1080p30) was then
    /// written over with 720p30. The flag is now read where the write is
    /// staged, so the follower resuming after the pick moves nothing.
    #[tokio::test]
    async fn a_pick_between_the_check_and_its_write_is_never_written_over() {
        let studio = studio_with(json!({})).await;
        let finished: PerformanceCheckState =
            serde_json::from_value(completed(&weak(), false, false)).expect("state");
        studio.lock().performance.state = Some(finished);

        // The pick lands after the check finished, before its write.
        let _ = studio
            .choose_output_video(capture_config::video_preset("tutorial-1080p30").unwrap())
            .await;
        assert_eq!(output(&studio), (1920, 1080, 30));

        // The follower resumes: the same hold sees the flag, stages nothing.
        assert!(
            studio
                .stage_performance_follow(&mut studio.lock())
                .is_none()
        );
        assert_eq!(output(&studio), (1920, 1080, 30));

        // Untouched, the same staging moves the output.
        let studio = studio_with(json!({})).await;
        let finished: PerformanceCheckState =
            serde_json::from_value(completed(&weak(), false, false)).expect("state");
        studio.lock().performance.state = Some(finished);
        let staged = studio.stage_performance_follow(&mut studio.lock());
        assert!(matches!(staged, Some(Ok(()))));
        studio.publish();
        assert_eq!(output(&studio), (1280, 720, 30));
    }

    /// #3115 review: the bell's "Use …" keeps the Output screen's lock and
    /// never applies a suggestion a later check superseded.
    #[tokio::test]
    async fn the_bells_lighter_output_keeps_the_output_lock_and_its_verdict() {
        let studio = studio_with(json!({})).await;
        let _ = studio
            .choose_output_video(capture_config::video_preset("record-4k30").unwrap())
            .await;
        let finished: PerformanceCheckState =
            serde_json::from_value(completed(&weak(), false, false)).expect("state");
        studio.lock().performance.state = Some(finished);
        studio.publish();
        let lighter = offer_of(&studio);
        assert_eq!(lighter.preset, named("tutorial-720p30").preset);
        let snapshot = studio.snapshot();
        assert!(lighter_output_applies(&snapshot, &lighter));
        assert!(!lighter_output_applies(
            &snapshot,
            &TooHeavyOffer {
                preset: named("tutorial-1080p30").preset,
                ..lighter.clone()
            }
        ));

        // The Output screen's lock: a recording runs, or Record is off.
        let mut recording = snapshot.clone();
        recording.session.phase = super::super::session::SessionPhase::Recording;
        assert!(!lighter_output_applies(&recording, &lighter));
        let mut record_off = snapshot.clone();
        record_off.settings.capture.record_enabled = false;
        assert!(!lighter_output_applies(&record_off, &lighter));
        // A running check has no verdict to act on yet.
        let mut running = snapshot.clone();
        running.performance.state.as_mut().unwrap().running = true;
        assert!(!lighter_output_applies(&running, &lighter));

        // A later check that verified the chosen output supersedes it.
        let verified: PerformanceCheckState =
            serde_json::from_value(completed(&strong(), false, false)).expect("state");
        studio.lock().performance.state = Some(verified);
        studio.publish();
        assert!(!studio.use_lighter_output(&lighter).await.unwrap());
        assert_eq!(output(&studio), (3840, 2160, 30));

        // The current verdict still names it: chosen. (This test backend
        // refuses the store's write, which stays pending; the choice holds.)
        let finished: PerformanceCheckState =
            serde_json::from_value(completed(&weak(), false, false)).expect("state");
        studio.lock().performance.state = Some(finished);
        studio.publish();
        assert!(matches!(
            studio.use_lighter_output(&lighter).await,
            Ok(true)
        ));
        assert_eq!(output(&studio), (1280, 720, 30));
    }

    /// What the bell's entry carries now: the offer of the notice the Studio
    /// would say for the chosen output on the current check.
    fn offer_of(studio: &Studio<crate::studio::test_support::Silent>) -> TooHeavyOffer {
        let snapshot = studio.snapshot();
        let state = snapshot.performance.state.as_ref().expect("a check");
        match too_heavy_entry(&snapshot.settings.capture.video, state) {
            TooHeavyEntry::Say(_, offer) => offer,
            other => panic!("no too-heavy notice: {other:?}"),
        }
    }

    /// A 4K pick the weak check found too heavy: the bell offers 720p30.
    async fn offered_a_lighter_output() -> Studio<crate::studio::test_support::Silent> {
        let studio = studio_with(json!({})).await;
        let _ = studio
            .choose_output_video(capture_config::video_preset("record-4k30").unwrap())
            .await;
        let finished: PerformanceCheckState =
            serde_json::from_value(completed(&weak(), false, false)).expect("state");
        studio.lock().performance.state = Some(finished);
        studio.publish();
        studio
    }

    /// Review of #3118: the bell judged its press on a published snapshot
    /// and wrote in a task that ran later, so a change in between passed
    /// the lock. The press is now judged in the hold that stages the write:
    /// whatever landed between the press and the staging, nothing is
    /// written and `Ok(false)` leaves the notice up.
    #[tokio::test]
    async fn a_change_between_the_bells_press_and_its_write_changes_nothing() {
        // Every case starts from the same notice, so one offer serves all.
        let lighter = offer_of(&offered_a_lighter_output().await);
        assert_eq!(lighter.preset, named("tutorial-720p30").preset);

        // Record begins after the press was accepted. The published
        // snapshot the press was judged on still shows an idle Studio.
        let studio = offered_a_lighter_output().await;
        assert!(lighter_output_applies(&studio.snapshot(), &lighter));
        {
            let mut inner = studio.lock();
            let mut status = inner.session.status().clone();
            status.state = videorc_protocol::RecordingState::Recording;
            inner.session.apply_status(status);
        }
        assert!(lighter_output_applies(&studio.snapshot(), &lighter));
        assert!(
            studio
                .stage_lighter_output(&mut studio.lock(), &lighter)
                .is_none()
        );
        assert!(!studio.use_lighter_output(&lighter).await.unwrap());
        studio.publish();
        assert_eq!(output(&studio), (3840, 2160, 30));
        assert!(!lighter_output_applies(&studio.snapshot(), &lighter));

        // Record pressed and not yet answered locks it too.
        let studio = offered_a_lighter_output().await;
        assert!(
            studio
                .lock()
                .session
                .begin_start(super::super::session::SessionStartIntent::RECORD)
        );
        assert!(!studio.use_lighter_output(&lighter).await.unwrap());
        studio.publish();
        assert_eq!(output(&studio), (3840, 2160, 30));

        // Record switched off in between.
        let studio = offered_a_lighter_output().await;
        let _ = studio
            .update_capture_config(|config| {
                capture_config::set_path(config, &["recordEnabled"], Some(json!(false)));
            })
            .await;
        assert!(!studio.use_lighter_output(&lighter).await.unwrap());
        assert_eq!(output(&studio), (3840, 2160, 30));

        // Another output picked in between: the verdict no longer names
        // this preset for it.
        let studio = offered_a_lighter_output().await;
        let _ = studio
            .choose_output_video(capture_config::video_preset("tutorial-1080p30").unwrap())
            .await;
        assert!(!studio.use_lighter_output(&lighter).await.unwrap());
        assert_eq!(output(&studio), (1920, 1080, 30));

        // The verdict went stale in between (the hardware changed): the
        // Output screen withholds its "Use …" then, and so does the bell.
        let studio = offered_a_lighter_output().await;
        let stale: PerformanceCheckState =
            serde_json::from_value(completed(&weak(), false, true)).expect("state");
        studio.lock().performance.state = Some(stale);
        assert!(!studio.use_lighter_output(&lighter).await.unwrap());
        studio.publish();
        assert_eq!(output(&studio), (3840, 2160, 30));
        assert!(!lighter_output_applies(&studio.snapshot(), &lighter));

        // Nothing in between: the same press stages the lighter output.
        let studio = offered_a_lighter_output().await;
        assert!(matches!(
            studio.stage_lighter_output(&mut studio.lock(), &lighter),
            Some(Ok(()))
        ));
        studio.publish();
        assert_eq!(output(&studio), (1280, 720, 30));
    }

    /// Review of #3118: the preset alone does not say which notice a press
    /// answers. On the weak verdict 4K30 and 4K60 are both too heavy and
    /// both offer 720p30, and so does the same ladder measured again. A
    /// press made on the 4K30 notice must not write over what came after.
    #[tokio::test]
    async fn a_press_for_another_output_or_an_earlier_check_changes_nothing() {
        let p720 = named("tutorial-720p30").preset;

        // 4K60 is picked between the press and its write.
        let studio = offered_a_lighter_output().await;
        let pressed = offer_of(&studio);
        let _ = studio
            .choose_output_video(capture_config::video_preset("record-4k60-experimental").unwrap())
            .await;
        let replacement = offer_of(&studio);
        assert_eq!(
            (&replacement.preset, &pressed.preset),
            (&p720, &p720),
            "the suggestion is the same for both outputs"
        );
        assert_ne!(replacement, pressed);
        assert!(
            studio
                .stage_lighter_output(&mut studio.lock(), &pressed)
                .is_none()
        );
        assert!(!studio.use_lighter_output(&pressed).await.unwrap());
        studio.publish();
        assert_eq!(output(&studio), (3840, 2160, 60), "the newer pick is kept");
        assert!(!lighter_output_applies(&studio.snapshot(), &pressed));
        // The notice said for 4K60 is the one that applies.
        assert!(matches!(
            studio.use_lighter_output(&replacement).await,
            Ok(true)
        ));
        assert_eq!(output(&studio), (1280, 720, 30));

        // A newer check lands between the press and its write: the same
        // ladder and the same recommendation, measured again.
        let studio = offered_a_lighter_output().await;
        let pressed = offer_of(&studio);
        let mut again = weak();
        again.checked_at = "2026-12-16T09:00:00Z".to_string();
        let finished: PerformanceCheckState =
            serde_json::from_value(completed(&again, false, false)).expect("state");
        studio.lock().performance.state = Some(finished);
        assert!(
            studio
                .stage_lighter_output(&mut studio.lock(), &pressed)
                .is_none()
        );
        assert!(!studio.use_lighter_output(&pressed).await.unwrap());
        studio.publish();
        assert_eq!(output(&studio), (3840, 2160, 30));
        let replacement = offer_of(&studio);
        assert_eq!(replacement.preset, p720);
        assert_eq!(replacement.chosen, pressed.chosen);
        assert_ne!(replacement, pressed);
        assert!(matches!(
            studio.use_lighter_output(&replacement).await,
            Ok(true)
        ));
        assert_eq!(output(&studio), (1280, 720, 30));
    }

    /// What a finished check does to the bell's entry: a stale or verified
    /// one retires an earlier suggestion; a running one leaves it alone.
    #[test]
    fn a_stale_or_verified_check_retires_the_bells_suggestion() {
        let state = |result: &PerformanceCheckResult, running, stale| -> PerformanceCheckState {
            serde_json::from_value(completed(result, running, stale)).expect("state")
        };
        let chosen = named("record-4k30");
        assert!(matches!(
            too_heavy_entry(&chosen, &state(&weak(), false, false)),
            TooHeavyEntry::Say(notice, offer)
                if notice.preset == named("tutorial-720p30").preset
                    && offer.chosen == chosen
                    && offer.checked_at == weak().checked_at
                    && offer.preset == notice.preset
        ));
        assert_eq!(
            too_heavy_entry(&chosen, &state(&weak(), false, true)),
            TooHeavyEntry::Retire
        );
        assert_eq!(
            too_heavy_entry(&chosen, &state(&strong(), false, false)),
            TooHeavyEntry::Retire
        );
        assert_eq!(
            too_heavy_entry(&chosen, &state(&weak(), true, false)),
            TooHeavyEntry::Unchanged
        );
        let unmeasured: PerformanceCheckState =
            serde_json::from_value(json!({ "running": false, "stale": false })).expect("state");
        assert_eq!(
            too_heavy_entry(&chosen, &unmeasured),
            TooHeavyEntry::Unchanged
        );
    }

    #[test]
    fn a_check_that_made_way_waits_for_an_idle_studio() {
        let state = |unfinished: bool, running: bool| PerformanceView {
            state: Some(PerformanceCheckState {
                last_run_not_recorded: None,
                running,
                result: None,
                stale: false,
                unfinished: unfinished.then_some(PerformanceCheckRunParams {
                    ceiling_width: 1920,
                    ceiling_height: 1080,
                    ceiling_fps: 30,
                    separate_source_recordings: false,
                }),
            }),
            ..PerformanceView::default()
        };
        let idle = StudioFacts {
            recording_state: RecordingState::Idle,
            recording_replay_only: false,
            start_pending: false,
            stop_pending: false,
            layout_awaiting_proof: false,
            check_hold: false,
            room_holds_camera: false,
            record_blocked: false,
            wait: None,
        };
        let recording = StudioFacts {
            recording_state: RecordingState::Recording,
            ..idle.clone()
        };
        let now = Instant::now();
        let due = Some(now + UNFINISHED_CHECK_IDLE);
        let unfinished = state(true, false);
        let mut check = UnfinishedCheck::default();

        // Nothing to finish, the check still ends, no engine: no timer.
        assert!(!check.follow(&state(false, false), &idle, true, now));
        assert!(!check.follow(&state(true, true), &idle, true, now));
        assert!(!check.follow(&unfinished, &idle, false, now));
        assert_eq!(check.due, None);

        // The recording it made way for, then idle. Clips are idle too.
        assert!(!check.follow(&unfinished, &recording, true, now));
        assert_eq!(check.due, None);
        let clips = StudioFacts {
            recording_replay_only: true,
            ..recording.clone()
        };
        assert!(check.follow(&unfinished, &clips, true, now));
        assert_eq!(check.due, due);
        let later = now + Duration::from_secs(60);
        assert!(!check.follow(&unfinished, &idle, true, later));
        assert_eq!(check.due, due, "a publish in between does not push it back");

        // A press takes the timer away; so do a room and another check.
        for busy in [
            StudioFacts {
                start_pending: true,
                ..idle.clone()
            },
            StudioFacts {
                room_holds_camera: true,
                ..idle.clone()
            },
            StudioFacts {
                check_hold: true,
                ..idle.clone()
            },
        ] {
            check.follow(&unfinished, &idle, true, now);
            assert!(!check.follow(&unfinished, &busy, true, now));
            assert_eq!(check.due, None);
        }

        // One try, then again only after the next recording.
        check.tried = true;
        assert!(!check.follow(&unfinished, &idle, true, now));
        assert!(!check.follow(&unfinished, &recording, true, now));
        assert!(check.follow(&unfinished, &idle, true, now));
    }
}
