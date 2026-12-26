//! Camera sync (plan 279 M8): how late each ready camera is, what the
//! streamer trims by hand, and the Sync check's dialog. The backend measures,
//! holds the faster cameras back and keeps nothing; the app saves each
//! camera's time here and sends it with the ready list. The rules of the one
//! clock are [`CommonClock`]'s, so a row says what the backend does.

use std::collections::BTreeMap;

use serde::Deserialize;
use serde_json::{Value, json};
use videorc_protocol::Device;
pub use videorc_protocol::camera_timing::MAX_TRIM_MS;
use videorc_protocol::camera_timing::{CameraTiming, CommonClock};
pub use videorc_protocol::cameras::{
    CameraSyncCheckStatus, CameraSyncFailure, CameraSyncPhase, CameraSyncResult,
};
use videorc_protocol::cameras::{
    CameraSyncMiss, SYNC_CHECK_BUSY_CODE, SYNC_CHECK_TOO_FEW_CAMERAS_CODE,
};

use super::{CameraEntry, State, ids, sync_copy as words};
use crate::stream_manager::format::relative_time;
use crate::studio::js_value::{finite_number, get, string};
use crate::studio::settings::StudioSettings;

/// The backend's event for every step of a check.
pub const CHECK_CHANGED_EVENT: &str = "cameras.syncCheck.changed";
pub const CHECK_START_METHOD: &str = "cameras.syncCheck.start";
pub const CHECK_CANCEL_METHOD: &str = "cameras.syncCheck.cancel";
/// The newest check, for an app that may have missed its events.
pub const CHECK_GET_METHOD: &str = "cameras.syncCheck.get";

/// The Studio's setting: each camera's time and trim, by its id.
pub const SYNC_KEY: &str = "cameraSync";

/// The claps of one check.
const CLAPS: u32 = 3;

/// What is saved for one camera.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CameraSync {
    /// How late its picture arrives, as the last check found it.
    pub delay_ms: Option<i32>,
    /// When that was.
    pub checked_at: Option<String>,
    /// The streamer's own correction: more shows it later.
    pub trim_ms: i32,
}

impl CameraSync {
    fn timing(&self) -> CameraTiming {
        CameraTiming {
            measured_ms: self.delay_ms,
            trim_ms: self.trim_ms,
        }
    }

    fn to_json(&self) -> Option<Value> {
        if *self == Self::default() {
            return None;
        }
        Some(json!({
            "delayMs": self.delay_ms,
            "checkedAt": self.checked_at,
            "trimMs": self.trim_ms,
        }))
    }
}

/// A stored one with everything in range; `None` for what says nothing.
pub fn normalize(raw: Option<&Value>) -> Option<Value> {
    read(raw).to_json()
}

fn read(raw: Option<&Value>) -> CameraSync {
    let ms = |key: &str| finite_number(get(raw, key)).map(|ms| ms.round() as i32);
    let delay_ms = ms("delayMs");
    CameraSync {
        delay_ms,
        checked_at: string(get(raw, "checkedAt"))
            .filter(|_| delay_ms.is_some())
            .map(str::to_string),
        trim_ms: ms("trimMs").unwrap_or(0).clamp(-MAX_TRIM_MS, MAX_TRIM_MS),
    }
}

/// Every camera's saved time.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CameraSyncs(BTreeMap<String, CameraSync>);

impl CameraSyncs {
    pub fn of(studio: &StudioSettings) -> Self {
        Self::read(studio.get(SYNC_KEY))
    }

    /// As [`SYNC_KEY`] stores them.
    pub fn read(saved: Option<&Value>) -> Self {
        Self(
            saved
                .and_then(Value::as_object)
                .into_iter()
                .flatten()
                .map(|(id, value)| (id.clone(), read(Some(value))))
                .collect(),
        )
    }

    /// A camera's, under either of its ids.
    pub fn get(&self, devices: &[Device], id: &str) -> CameraSync {
        self.0
            .get(id)
            .or_else(|| self.0.get(ids::other_id(devices, id)?))
            .cloned()
            .unwrap_or_default()
    }

    /// The times a check found, in place of the ones before. A camera it
    /// missed keeps what it had.
    fn measured(&mut self, devices: &[Device], results: &[CameraSyncResult], at: &str) {
        for result in results {
            let Some(delay_ms) = result.delay_ms else {
                continue;
            };
            let sync = CameraSync {
                delay_ms: Some(delay_ms),
                checked_at: Some(at.to_string()),
                ..self.get(devices, &result.camera_id)
            };
            self.0.insert(result.camera_id.clone(), sync);
        }
    }
}

fn save(studio: &mut StudioSettings, devices: &[Device], id: &str, sync: &CameraSync) {
    let mut all = studio
        .get(SYNC_KEY)
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    ids::put_setting(&mut all, devices, id, sync.to_json());
    studio.set(SYNC_KEY, Value::Object(all));
}

/// Saves what a check found, at `at` (RFC 3339).
pub fn save_results(
    studio: &mut StudioSettings,
    devices: &[Device],
    results: &[CameraSyncResult],
    at: &str,
) {
    let mut syncs = CameraSyncs::of(studio);
    syncs.measured(devices, results, at);
    for result in results.iter().filter(|result| result.delay_ms.is_some()) {
        let sync = syncs.get(devices, &result.camera_id);
        save(studio, devices, &result.camera_id, &sync);
    }
}

pub fn save_trim(studio: &mut StudioSettings, devices: &[Device], id: &str, trim_ms: i32) {
    let sync = CameraSync {
        trim_ms: trim_ms.clamp(-MAX_TRIM_MS, MAX_TRIM_MS),
        ..CameraSyncs::of(studio).get(devices, id)
    };
    save(studio, devices, id, &sync);
}

/// Each camera's time and trim on `cameras.ready.set`'s params as they go out.
pub fn put_on_ready(params: &mut Value, studio: &StudioSettings, devices: &[Device]) {
    let syncs = CameraSyncs::of(studio);
    let cameras = params["cameras"].as_array_mut();
    for camera in cameras.into_iter().flatten() {
        let sync = camera["cameraId"]
            .as_str()
            .map(|id| syncs.get(devices, id))
            .unwrap_or_default();
        if let Some(delay_ms) = sync.delay_ms {
            camera["delayMs"] = json!(delay_ms);
        }
        if sync.trim_ms != 0 {
            camera["trimMs"] = json!(sync.trim_ms);
        }
    }
}

/// What the backend does to the streamer's own Microphone sync.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MicrophoneMove {
    /// It stands, and what the trims moved the cameras by comes on top.
    By(i32),
    /// A check sets it.
    To(i32),
}

impl Default for MicrophoneMove {
    fn default() -> Self {
        Self::By(0)
    }
}

/// What `params` of `cameras.ready.set` make the backend do to the microphone.
pub fn microphone_sent(params: &Value) -> MicrophoneMove {
    let ms = |camera: &Value, key: &str| camera[key].as_i64().map(|ms| ms as i32);
    let timings: Vec<_> = params["cameras"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|camera| CameraTiming {
            measured_ms: ms(camera, "delayMs"),
            trim_ms: ms(camera, "trimMs").unwrap_or(0),
        })
        .collect();
    let Some(clock) = CommonClock::of(&timings) else {
        return MicrophoneMove::default();
    };
    let ms = clock.microphone_ms(0);
    if clock.sets_microphone() {
        MicrophoneMove::To(ms)
    } else {
        MicrophoneMove::By(ms)
    }
}

/// What the check sets the microphone to while the `ready` cameras are lined
/// up; `None` while Microphone sync is the streamer's own.
pub fn microphone_ms(ready: &[String], syncs: &CameraSyncs, devices: &[Device]) -> Option<i32> {
    let timings: Vec<_> = ready
        .iter()
        .map(|id| syncs.get(devices, id).timing())
        .collect();
    CommonClock::of(&timings)
        .filter(|clock| clock.sets_microphone())
        .map(|clock| clock.microphone_ms(0))
}

/// One ready camera in Camera sync.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncRow {
    pub id: String,
    pub name: String,
    pub line: String,
    /// Why it can't be lined up.
    pub too_slow: Option<String>,
    pub trim_ms: i32,
}

/// A camera's words, before when it was checked.
fn times(clock: Option<CommonClock>, sync: &CameraSync) -> Option<String> {
    let late = words::late(sync.delay_ms?);
    let timing = sync.timing();
    if timing.is_too_slow() {
        return Some(format!("{late} · {}", words::NOT_LINED_UP));
    }
    let held = clock.map_or(0, |clock| clock.hold(timing).as_millis());
    Some(if held > 0 {
        format!("{late} · {}", words::held_back(held))
    } else {
        late
    })
}

struct Timed<'a> {
    camera: &'a CameraEntry,
    sync: CameraSync,
}

/// The ready cameras with their times, and the clock they give.
fn ready<'a>(
    cameras: &'a [CameraEntry],
    syncs: &CameraSyncs,
    devices: &[Device],
) -> (Vec<Timed<'a>>, Option<CommonClock>) {
    let ready: Vec<_> = cameras
        .iter()
        .filter(|camera| camera.ready)
        .map(|camera| Timed {
            camera,
            sync: syncs.get(devices, &camera.id),
        })
        .collect();
    let timings: Vec<_> = ready.iter().map(|timed| timed.sync.timing()).collect();
    let clock = CommonClock::of(&timings);
    (ready, clock)
}

/// Camera sync's rows: none with fewer than two ready cameras.
pub fn rows(
    cameras: &[CameraEntry],
    syncs: &CameraSyncs,
    devices: &[Device],
    now_ms: i64,
) -> Vec<SyncRow> {
    let (ready, clock) = ready(cameras, syncs, devices);
    if ready.len() < 2 {
        return Vec::new();
    }
    ready
        .into_iter()
        .map(|Timed { camera, sync }| {
            let checked = sync
                .checked_at
                .as_deref()
                .map(|at| relative_time(at, now_ms))
                .filter(|ago| !ago.is_empty())
                .map(|ago| format!(" · {}", words::checked(&ago)));
            SyncRow {
                id: camera.id.clone(),
                name: camera.name.clone(),
                line: match times(clock, &sync) {
                    Some(times) => format!("{times}{}", checked.unwrap_or_default()),
                    None => words::NOT_CHECKED.to_string(),
                },
                too_slow: sync
                    .timing()
                    .is_too_slow()
                    .then(|| words::too_slow(std::slice::from_ref(&camera.name))),
                trim_ms: sync.trim_ms,
            }
        })
        .collect()
}

/// What a check needs from the Studio.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct CheckNeeds {
    pub connected: bool,
    pub recording_or_live: bool,
    pub room_open: bool,
    /// The chosen microphone.
    pub microphone: Option<CheckMicrophone>,
    pub muted: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct CheckMicrophone {
    pub id: String,
    pub name: String,
    /// The system lets Videorc use it, as far as it says.
    pub allowed: bool,
}

impl CheckNeeds {
    /// Why a check can't start; none when it can.
    pub fn locked(&self) -> Option<&'static str> {
        if !self.connected {
            Some(words::RECONNECTING)
        } else if self.recording_or_live {
            Some(words::LOCKED_SESSION)
        } else if self.room_open {
            Some(words::LOCKED_ROOM)
        } else if self.microphone.is_none() {
            Some(words::NO_MICROPHONE)
        } else if self.muted {
            Some(words::MUTED)
        } else {
            None
        }
    }

    fn microphone_name(&self) -> &str {
        self.microphone
            .as_ref()
            .map_or(words::MICROPHONE, |microphone| &microphone.name)
    }
}

/// Why a check found nothing, as the dialog says it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckFailure {
    TooFewClaps,
    Unseen,
    Unclear,
    MicrophoneNotAllowed,
    MicrophoneNotOpen,
    /// A recording, a livestream or a room took the microphone.
    SessionStarted,
    /// The backend went away.
    Reconnecting,
}

/// Where the dialog is.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum CheckStage {
    #[default]
    Start,
    Listening {
        claps: u32,
    },
    Measuring,
    Done(Vec<CameraSyncResult>),
    Failed(CheckFailure),
}

impl CheckStage {
    /// What the backend says about the dialog's own check.
    pub fn of(status: &CameraSyncCheckStatus, needs: &CheckNeeds) -> Self {
        match status.phase {
            CameraSyncPhase::Idle => Self::Start,
            CameraSyncPhase::Listening => Self::Listening {
                claps: status.claps,
            },
            CameraSyncPhase::Measuring => Self::Measuring,
            CameraSyncPhase::Done => Self::Done(status.cameras.clone()),
            CameraSyncPhase::Failed => Self::Failed(match &status.failure {
                Some(CameraSyncFailure::Cancelled) => return Self::Start,
                Some(CameraSyncFailure::SessionStarted) => CheckFailure::SessionStarted,
                Some(CameraSyncFailure::TooFewClaps) => CheckFailure::TooFewClaps,
                Some(CameraSyncFailure::Unseen) => CheckFailure::Unseen,
                Some(CameraSyncFailure::Unclear) => CheckFailure::Unclear,
                Some(CameraSyncFailure::Microphone { .. }) | None => {
                    match needs.microphone.as_ref().is_none_or(|it| it.allowed) {
                        true => CheckFailure::MicrophoneNotOpen,
                        false => CheckFailure::MicrophoneNotAllowed,
                    }
                }
            }),
        }
    }

    /// A start the backend refused, by its code.
    pub fn refused(code: &str) -> Self {
        match code {
            SYNC_CHECK_BUSY_CODE => Self::Failed(CheckFailure::SessionStarted),
            // The start says so itself, for as long as it is true.
            SYNC_CHECK_TOO_FEW_CAMERAS_CODE => Self::Start,
            _ => Self::Failed(CheckFailure::Reconnecting),
        }
    }

    pub fn is_running(&self) -> bool {
        matches!(self, Self::Listening { .. } | Self::Measuring)
    }
}

/// What a button of the dialog does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckAction {
    /// Ends a running check, and closes.
    Close,
    Start,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CheckButton {
    pub label: &'static str,
    pub action: CheckAction,
    /// Why it can't be pressed.
    pub disabled: Option<&'static str>,
}

/// A camera's picture in the dialog, and the line under its name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckCamera {
    pub id: String,
    pub name: String,
    pub running: bool,
    pub line: Option<String>,
}

/// The dialog, as one value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckView {
    pub title: String,
    pub text: Option<String>,
    pub cameras: Vec<CheckCamera>,
    /// Under the pictures.
    pub note: Option<String>,
    pub measuring: bool,
    /// What went wrong and what to do, with the warning icon.
    pub alerts: Vec<String>,
    pub secondary: Option<CheckButton>,
    pub primary: Option<CheckButton>,
}

/// The Sync check's dialog at `stage`. `syncs` is what is saved: what the
/// check found counts on top of it, so the lines are right before the save.
pub fn check_view(
    stage: &CheckStage,
    needs: &CheckNeeds,
    cameras: &[CameraEntry],
    syncs: &CameraSyncs,
    devices: &[Device],
) -> CheckView {
    let pictures: Vec<_> = cameras
        .iter()
        .filter(|camera| camera.ready)
        .map(|camera| {
            let running = camera.state == State::Running;
            CheckCamera {
                id: camera.id.clone(),
                name: camera.name.clone(),
                running,
                line: (!running).then(|| words::NO_PICTURE.to_string()),
            }
        })
        .collect();
    let start = |label| CheckButton {
        label,
        action: CheckAction::Start,
        disabled: needs.locked().or_else(|| {
            let running = pictures.iter().filter(|camera| camera.running).count();
            (running < 2).then_some(words::TOO_FEW_PICTURES)
        }),
    };
    let close = |label| CheckButton {
        label,
        action: CheckAction::Close,
        disabled: None,
    };
    let blank = CheckView {
        title: words::START_TITLE.to_string(),
        text: None,
        cameras: Vec::new(),
        note: None,
        measuring: false,
        alerts: Vec::new(),
        secondary: Some(close(words::CANCEL)),
        primary: None,
    };
    let view = match stage {
        CheckStage::Start => CheckView {
            text: Some(words::START_TEXT.to_string()),
            note: Some(words::listens(needs.microphone_name())),
            primary: Some(start(words::START)),
            ..blank
        },
        CheckStage::Listening { claps } => CheckView {
            title: words::CLAP_TITLE.to_string(),
            note: Some(words::clap(*claps, CLAPS)),
            ..blank
        },
        CheckStage::Measuring => CheckView {
            title: words::CLAP_TITLE.to_string(),
            measuring: true,
            ..blank
        },
        CheckStage::Done(results) => {
            let found = found(results, cameras, syncs, devices);
            let (title, again_first) = if !found.missed.is_empty() {
                (words::MISSED_TITLE, true)
            } else if !found.unmeasured.is_empty() {
                (words::UNMEASURED_TITLE, true)
            } else if !found.too_slow.is_empty() {
                (words::TOO_SLOW_TITLE, false)
            } else {
                (words::DONE_TITLE, false)
            };
            let missed = (!found.missed.is_empty()).then(|| words::missed(&found.missed));
            let unmeasured =
                (!found.unmeasured.is_empty()).then(|| words::unmeasured(&found.unmeasured));
            let mut alerts: Vec<_> = missed.into_iter().chain(unmeasured).collect();
            if let Some(last) = alerts.last_mut()
                && found.lined_up >= 2
            {
                last.push_str(words::OTHERS_LINED_UP);
            }
            let too_slow = (!found.too_slow.is_empty()).then(|| words::too_slow(&found.too_slow));
            let (again, done) = (start(words::CHECK_AGAIN), close(words::DONE));
            let (secondary, primary) = if again_first {
                (done, again)
            } else {
                (again, done)
            };
            return CheckView {
                title: title.to_string(),
                cameras: pictures
                    .into_iter()
                    .map(|camera| CheckCamera {
                        line: found.lines.get(&camera.id).cloned().or(camera.line.clone()),
                        ..camera
                    })
                    .collect(),
                alerts: alerts.into_iter().chain(too_slow).collect(),
                secondary: Some(secondary),
                primary: Some(primary),
                ..blank
            };
        }
        CheckStage::Failed(failure) => {
            let (title, text) = failure_words(*failure, needs.microphone_name());
            let ended = *failure == CheckFailure::SessionStarted;
            CheckView {
                title,
                alerts: vec![text],
                secondary: (!ended).then(|| close(words::CANCEL)),
                primary: Some(if ended {
                    close(words::CLOSE)
                } else {
                    start(words::TRY_AGAIN)
                }),
                ..blank
            }
        }
    };
    CheckView {
        cameras: pictures,
        ..view
    }
}

#[derive(Default)]
struct Found {
    /// Under each camera of the check.
    lines: BTreeMap<String, String>,
    missed: Vec<String>,
    /// They saw something, but no delay that can be trusted.
    unmeasured: Vec<String>,
    too_slow: Vec<String>,
    lined_up: usize,
}

fn found(
    results: &[CameraSyncResult],
    cameras: &[CameraEntry],
    syncs: &CameraSyncs,
    devices: &[Device],
) -> Found {
    let mut syncs = syncs.clone();
    syncs.measured(devices, results, "");
    let (ready, clock) = ready(cameras, &syncs, devices);
    let mut found = Found::default();
    for Timed { camera, sync } in ready {
        let result = results.iter().find(|result| {
            result.camera_id == camera.id
                || ids::other_id(devices, &camera.id) == Some(result.camera_id.as_str())
        });
        let Some(result) = result else {
            continue;
        };
        let line = if result.miss == Some(CameraSyncMiss::Unclear) {
            found.unmeasured.push(camera.name.clone());
            words::UNCLEAR.to_string()
        } else if result.delay_ms.is_none() {
            found.missed.push(camera.name.clone());
            words::MISSED.to_string()
        } else {
            if sync.timing().is_too_slow() {
                found.too_slow.push(camera.name.clone());
            } else {
                found.lined_up += 1;
            }
            times(clock, &sync).unwrap_or_default()
        };
        found.lines.insert(camera.id.clone(), line);
    }
    found
}

fn failure_words(failure: CheckFailure, microphone: &str) -> (String, String) {
    let (title, text) = match failure {
        CheckFailure::TooFewClaps => {
            let text = words::too_few_claps_text(microphone);
            return (words::TOO_FEW_CLAPS.to_string(), text);
        }
        CheckFailure::MicrophoneNotOpen => {
            let text = words::NOT_OPEN_TEXT.to_string();
            return (words::not_open(microphone), text);
        }
        CheckFailure::Unseen => (words::UNSEEN, words::UNSEEN_TEXT),
        CheckFailure::Unclear => (words::UNCLEAR, words::UNCLEAR_TEXT),
        CheckFailure::MicrophoneNotAllowed => (words::NOT_ALLOWED, words::NOT_ALLOWED_TEXT),
        CheckFailure::SessionStarted => (words::STOPPED, words::SESSION_STARTED_TEXT),
        CheckFailure::Reconnecting => (words::STOPPED, words::RECONNECTING),
    };
    (title.to_string(), text.to_string())
}

#[cfg(test)]
#[path = "sync_tests.rs"]
mod tests;
