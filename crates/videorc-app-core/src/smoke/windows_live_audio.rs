//! `windows-live-audio-harness` on the GPUI app (#2786, gates step 21): the
//! Studio side of `smoke:windows-live-audio-controls`, as Electron's
//! renderer bridge answers it (`shared/windows-live-audio-smoke.ts`,
//! `lib/windows-live-audio-smoke-harness.ts` and the harness effect in
//! `use-studio.tsx`).
//!
//! The command takes no path, URL, backend method or code: each action is
//! one fixed Studio operation, and the params are checked key by key.
//!
//! - `configure {screenId, cameraId, microphoneId}`: the three available
//!   devices, Screen + camera, 1280×720 at 30 fps, record on, stream and
//!   captions off, the microphone at 0 dB and unmuted; the counts and the
//!   Studio's warning start again.
//! - `start` / `stop`: Record and Stop, as the Studio's own buttons.
//! - `set-audio {microphoneGainDb, microphoneMuted}`: the microphone's Gain
//!   and mute as one control write; the live queue sends it.
//! - `rapid-burst`: four of those 20 ms apart, the way a Gain drag lands.
//! - `state`: the session, the controls, the capture profile and what the
//!   live queue sent and heard back.
//!
//! Electron serves it only in a packaged app's harness. The GPUI rehearsal
//! runs the cargo build, so here it needs `VIDEORC_WINDOWS_LIVE_AUDIO_SMOKE=1`
//! (the app's switch) on a server that already demands its capability; a
//! packaged app's harness still sends it within its subset.

use serde_json::{Map, Value, json};
use videorc_protocol::{Device, DeviceKind, DeviceStatus};

use crate::studio::StudioSnapshot;
use crate::studio::capture_config::set_path;
use crate::studio::live_audio::LiveAudioTelemetry;

/// The command's name.
pub const COMMAND: &str = "windows-live-audio-harness";

/// The refusal outside the smoke's own run (Electron's words).
pub const UNAVAILABLE: &str = "Windows live audio harness is unavailable in this app mode.";

/// A request that fails the checks (Electron's words).
pub const INVALID: &str = "Invalid Windows live audio harness action.";

/// `WINDOWS_LIVE_AUDIO_SMOKE_BURST`: the burst's Gain and mute, in order.
pub const BURST: [(f32, bool); 4] = [(-3.0, false), (-6.0, true), (-9.0, false), (0.0, false)];

/// The pause between the burst's writes.
pub const BURST_STEP_MS: u64 = 20;

/// The longest device id taken (`EXACT_ID_MAX_LENGTH`).
const EXACT_ID_MAX_LENGTH: usize = 2_048;

/// One checked action (`WindowsLiveAudioSmokeRequest`).
#[derive(Debug, Clone, PartialEq)]
pub enum Request {
    Configure {
        screen_id: String,
        camera_id: String,
        microphone_id: String,
    },
    Start,
    SetAudio {
        microphone_gain_db: f32,
        microphone_muted: bool,
    },
    RapidBurst,
    Stop,
    State,
}

fn exact_keys(params: &Map<String, Value>, keys: &[&str]) -> bool {
    params.len() == keys.len() && keys.iter().all(|key| params.contains_key(*key))
}

fn exact_device_id(value: Option<&Value>) -> Option<String> {
    let id = value?.as_str()?;
    (!id.is_empty() && id.len() <= EXACT_ID_MAX_LENGTH && id.trim() == id && !id.contains('\0'))
        .then(|| id.to_string())
}

/// `validateWindowsLiveAudioSmokeRequest`: exactly the action's keys, ids
/// that are exact, a Gain within ±24 dB.
pub fn validate(params: &Map<String, Value>) -> Option<Request> {
    match params.get("action")?.as_str()? {
        "configure" => {
            if !exact_keys(params, &["action", "screenId", "cameraId", "microphoneId"]) {
                return None;
            }
            Some(Request::Configure {
                screen_id: exact_device_id(params.get("screenId"))?,
                camera_id: exact_device_id(params.get("cameraId"))?,
                microphone_id: exact_device_id(params.get("microphoneId"))?,
            })
        }
        "set-audio" => {
            if !exact_keys(params, &["action", "microphoneGainDb", "microphoneMuted"]) {
                return None;
            }
            let gain = params.get("microphoneGainDb")?.as_f64()?;
            let muted = params.get("microphoneMuted")?.as_bool()?;
            (gain.is_finite() && (-24.0..=24.0).contains(&gain)).then_some(Request::SetAudio {
                microphone_gain_db: gain as f32,
                microphone_muted: muted,
            })
        }
        action @ ("start" | "rapid-burst" | "stop" | "state") => {
            if !exact_keys(params, &["action"]) {
                return None;
            }
            Some(match action {
                "start" => Request::Start,
                "rapid-burst" => Request::RapidBurst,
                "stop" => Request::Stop,
                _ => Request::State,
            })
        }
        _ => None,
    }
}

/// `requireAvailableDevice`: the device with that id and kind, available.
pub fn available_device<'a>(
    devices: &'a [Device],
    id: &str,
    kind: DeviceKind,
) -> Result<&'a Device, String> {
    let label = match kind {
        DeviceKind::Screen => "screen",
        DeviceKind::Camera => "camera",
        DeviceKind::Microphone => "microphone",
        _ => "device",
    };
    devices
        .iter()
        .find(|device| {
            device.id == id && device.kind == kind && device.status == DeviceStatus::Available
        })
        .ok_or_else(|| format!("Windows live audio smoke could not select available {label} {id}."))
}

/// `configureWindowsLiveAudioSmokeCapture`: the capture config for the
/// acceptance scenario, over what the Studio holds.
pub fn configure_capture(
    config: &mut Value,
    screen: &Device,
    camera: &Device,
    microphone: &Device,
) {
    set_path(
        config,
        &["sources"],
        Some(json!({
            "screenId": screen.id,
            "screenName": screen.name,
            "cameraId": camera.id,
            "cameraName": camera.name,
            "microphoneId": microphone.id,
            "microphoneName": microphone.name,
            "testPattern": false,
        })),
    );
    set_path(
        config,
        &["layout", "layoutPreset"],
        Some(json!("screen-camera")),
    );
    set_path(
        config,
        &["layout", "cameraTransformMode"],
        Some(json!("preset")),
    );
    set_path(config, &["layout", "cameraTransform"], Some(Value::Null));
    set_path(
        config,
        &["video"],
        Some(json!({
            "preset": "custom",
            "width": 1280,
            "height": 720,
            "fps": 30,
            "bitrateKbps": 2_000,
        })),
    );
    set_path(config, &["verticalRestoreVideo"], Some(Value::Null));
    set_path(
        config,
        &["lastHorizontalPreset"],
        Some(json!("screen-camera")),
    );
    set_path(config, &["audio", "microphoneGainDb"], Some(json!(0)));
    set_path(config, &["audio", "microphoneMuted"], Some(json!(false)));
    set_path(config, &["recordEnabled"], Some(json!(true)));
    set_path(config, &["streamEnabled"], Some(json!(false)));
    set_path(config, &["captions", "enabled"], Some(json!(false)));
}

fn telemetry_json(telemetry: &LiveAudioTelemetry) -> Value {
    let last_settled = telemetry.last_settled.as_ref().map(|settled| {
        let mut entry = json!({
            "requested": {
                "sessionId": settled.session_id,
                "microphoneGainDb": settled.requested_gain_db,
                "microphoneMuted": settled.requested_muted,
            },
            "applied": settled.applied,
        });
        if let Some(reason) = &settled.reason_code {
            entry["reasonCode"] = json!(reason);
        }
        if let Some((gain_db, muted)) = settled.settings {
            entry["settings"] = json!({ "microphoneGainDb": gain_db, "microphoneMuted": muted });
        }
        if let Some(error) = &settled.error {
            entry["error"] = json!(error);
        }
        entry
    });
    json!({
        "requestedCount": telemetry.requested_count,
        "settledCount": telemetry.settled_count,
        "lastSettled": last_settled,
    })
}

/// `windowsLiveAudioSmokeState`: what the harness answers every action with.
pub fn state_json(snapshot: &StudioSnapshot, telemetry: &LiveAudioTelemetry) -> Value {
    let status = &snapshot.session.status;
    let mut recording = json!({
        "state": serde_json::to_value(&status.state).unwrap_or(Value::Null),
    });
    if let Some(session_id) = &status.session_id {
        recording["sessionId"] = json!(session_id);
    }
    let doc = &snapshot.settings.capture_doc;
    let audio = &snapshot.settings.capture.audio;
    json!({
        "recording": recording,
        "lastError": snapshot.last_error,
        "audio": {
            "microphoneGainDb": audio.microphone_gain_db,
            "microphoneMuted": audio.microphone_muted,
        },
        "sources": {
            "screenId": doc["sources"]["screenId"],
            "cameraId": doc["sources"]["cameraId"],
            "microphoneId": doc["sources"]["microphoneId"],
            "testPattern": snapshot.settings.capture.sources.test_pattern,
        },
        "video": doc["video"],
        "layout": doc["layout"],
        "output": {
            "recordEnabled": doc["recordEnabled"],
            "streamEnabled": doc["streamEnabled"],
        },
        "telemetry": telemetry_json(telemetry),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::studio::live_audio::SettledUpdate;

    fn params(value: Value) -> Map<String, Value> {
        value.as_object().cloned().expect("an object")
    }

    fn device(id: &str, kind: DeviceKind, status: DeviceStatus) -> Device {
        Device {
            app: None,
            window_title: None,
            display_uuid: None,
            alternate_id: None,
            builtin: None,
            only_known_display: None,
            id: id.to_string(),
            name: format!("{id} name"),
            kind,
            status,
            detail: None,
            width: None,
            height: None,
        }
    }

    #[test]
    fn takes_each_action_with_exactly_its_keys() {
        assert_eq!(
            validate(&params(json!({
                "action": "configure",
                "screenId": "screen:windows-dxgi:0",
                "cameraId": "camera:windows-dshow:C920",
                "microphoneId": "microphone:windows-dshow:C920",
            }))),
            Some(Request::Configure {
                screen_id: "screen:windows-dxgi:0".into(),
                camera_id: "camera:windows-dshow:C920".into(),
                microphone_id: "microphone:windows-dshow:C920".into(),
            })
        );
        assert_eq!(
            validate(&params(json!({
                "action": "set-audio",
                "microphoneGainDb": 6,
                "microphoneMuted": true,
            }))),
            Some(Request::SetAudio {
                microphone_gain_db: 6.0,
                microphone_muted: true,
            })
        );
        for (action, request) in [
            ("start", Request::Start),
            ("rapid-burst", Request::RapidBurst),
            ("stop", Request::Stop),
            ("state", Request::State),
        ] {
            assert_eq!(
                validate(&params(json!({ "action": action }))),
                Some(request)
            );
        }
    }

    #[test]
    fn refuses_extra_keys_bad_ids_and_gains_out_of_range() {
        let refused = [
            json!({}),
            json!({ "action": "eval" }),
            json!({ "action": "start", "extra": 1 }),
            json!({ "action": "configure", "screenId": "s", "cameraId": "c" }),
            json!({ "action": "configure", "screenId": " s", "cameraId": "c", "microphoneId": "m" }),
            json!({ "action": "configure", "screenId": "", "cameraId": "c", "microphoneId": "m" }),
            json!({ "action": "configure", "screenId": "s\u{0}", "cameraId": "c", "microphoneId": "m" }),
            json!({ "action": "configure", "screenId": "x".repeat(2_049), "cameraId": "c", "microphoneId": "m" }),
            json!({ "action": "set-audio", "microphoneGainDb": 25, "microphoneMuted": false }),
            json!({ "action": "set-audio", "microphoneGainDb": -24.5, "microphoneMuted": false }),
            json!({ "action": "set-audio", "microphoneGainDb": "6", "microphoneMuted": false }),
            json!({ "action": "set-audio", "microphoneGainDb": 6, "microphoneMuted": "no" }),
            json!({ "action": "set-audio", "microphoneGainDb": 6 }),
        ];
        for value in refused {
            assert_eq!(validate(&params(value.clone())), None, "{value}");
        }
    }

    #[test]
    fn picks_only_an_available_device_of_the_right_kind() {
        let devices = vec![
            device("screen-1", DeviceKind::Screen, DeviceStatus::Available),
            device("camera-1", DeviceKind::Camera, DeviceStatus::Unavailable),
        ];
        assert_eq!(
            available_device(&devices, "screen-1", DeviceKind::Screen).map(|d| d.id.as_str()),
            Ok("screen-1")
        );
        assert_eq!(
            available_device(&devices, "camera-1", DeviceKind::Camera),
            Err("Windows live audio smoke could not select available camera camera-1.".into())
        );
        assert!(available_device(&devices, "screen-1", DeviceKind::Camera).is_err());
    }

    #[test]
    fn configures_screen_and_camera_at_720p30_recording_only() {
        let mut config = json!({
            "sources": { "screenId": "old", "windowId": "w", "cameraOff": true, "testPattern": true },
            "layout": { "layoutPreset": "camera-only", "cameraTransform": { "x": 1 }, "cameraShape": "circle" },
            "video": { "preset": "1080p60", "width": 1920, "height": 1080, "fps": 60, "bitrateKbps": 9000 },
            "audio": { "microphoneGainDb": 6, "microphoneMuted": true, "systemAudioEnabled": true },
            "recordEnabled": false,
            "streamEnabled": true,
            "captions": { "enabled": true, "language": "en" },
        });
        let screen = device("screen-1", DeviceKind::Screen, DeviceStatus::Available);
        let camera = device("camera-1", DeviceKind::Camera, DeviceStatus::Available);
        let microphone = device("mic-1", DeviceKind::Microphone, DeviceStatus::Available);
        configure_capture(&mut config, &screen, &camera, &microphone);
        assert_eq!(
            config["sources"],
            json!({
                "screenId": "screen-1",
                "screenName": "screen-1 name",
                "cameraId": "camera-1",
                "cameraName": "camera-1 name",
                "microphoneId": "mic-1",
                "microphoneName": "mic-1 name",
                "testPattern": false,
            })
        );
        assert_eq!(config["layout"]["layoutPreset"], "screen-camera");
        assert_eq!(config["layout"]["cameraTransformMode"], "preset");
        assert_eq!(config["layout"]["cameraTransform"], Value::Null);
        assert_eq!(
            config["layout"]["cameraShape"], "circle",
            "the rest of the layout stays"
        );
        assert_eq!(
            config["video"],
            json!({ "preset": "custom", "width": 1280, "height": 720, "fps": 30, "bitrateKbps": 2000 })
        );
        assert_eq!(config["audio"]["microphoneGainDb"], 0);
        assert_eq!(config["audio"]["microphoneMuted"], false);
        assert_eq!(config["audio"]["systemAudioEnabled"], true);
        assert_eq!(config["recordEnabled"], true);
        assert_eq!(config["streamEnabled"], false);
        assert_eq!(
            config["captions"],
            json!({ "enabled": false, "language": "en" })
        );
        assert_eq!(config["lastHorizontalPreset"], "screen-camera");
        assert_eq!(config["verticalRestoreVideo"], Value::Null);
    }

    #[test]
    fn telemetry_answers_in_electrons_shape() {
        assert_eq!(
            telemetry_json(&LiveAudioTelemetry::default()),
            json!({ "requestedCount": 0, "settledCount": 0, "lastSettled": null })
        );
        let telemetry = LiveAudioTelemetry {
            requested_count: 2,
            settled_count: 1,
            last_settled: Some(SettledUpdate {
                session_id: "s1".into(),
                requested_gain_db: -6.0,
                requested_muted: true,
                applied: false,
                reason_code: Some("live-audio-control-unavailable".into()),
                settings: Some((0.0, false)),
                error: None,
            }),
        };
        assert_eq!(
            telemetry_json(&telemetry),
            json!({
                "requestedCount": 2,
                "settledCount": 1,
                "lastSettled": {
                    "requested": { "sessionId": "s1", "microphoneGainDb": -6.0, "microphoneMuted": true },
                    "applied": false,
                    "reasonCode": "live-audio-control-unavailable",
                    "settings": { "microphoneGainDb": 0.0, "microphoneMuted": false },
                },
            })
        );
    }
}
