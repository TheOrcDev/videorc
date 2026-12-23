//! Smokes never open a real camera or microphone unless the run opts in
//! (incident 2026-12-09: `select-camera-device` with no id took the first
//! camera, the Mac's built-in one, in five lane smokes).
//!
//! A fixture device is one of the dev-only stand-ins, known by its id, never
//! by its name:
//!
//! - the fixture camera `VIDEORC_FIXTURE_CAMERA` lists
//!   (`videorc-backend/src/camera_fixture.rs`, `fixture_camera_device_id`);
//! - the room parity camera and microphones `roomFixtureDevices` seeds;
//! - the backend's synthetic microphone and its alternate
//!   (`audio.rs`, `CAPTION_CONTRACT_TEST_DEVICE_ID` and the one below it).
//!
//! Without an id, a picker takes only a fixture device. An explicit id that
//! is not a fixture is refused. `VIDEORC_SMOKE_ALLOW_REAL_DEVICES=1` lifts
//! both rules for a run that means to use real hardware. Electron keeps the
//! same list in `apps/desktop/src/shared/smoke-fixture-devices.ts`.

use videorc_protocol::{Device, DeviceKind, DeviceStatus};

/// The run's opt-in to real cameras and microphones.
pub const ALLOW_REAL_DEVICES_ENV: &str = "VIDEORC_SMOKE_ALLOW_REAL_DEVICES";

/// The fixture camera's device id: the native camera prefix plus
/// `videorc-fixture-camera`, hex encoded.
pub const FIXTURE_CAMERA_ID: &str =
    "camera:avfoundation-native:766964656f72632d666978747572652d63616d657261";

/// Every fixture camera and microphone id.
pub const FIXTURE_DEVICE_IDS: &[&str] = &[
    FIXTURE_CAMERA_ID,
    "parity-camera",
    "parity-microphone",
    "microphone:coreaudio:4294967295",
    "microphone:coreaudio:4294967294",
];

/// Set by the smoke launcher (`smokeAppEnv`) on every launch, whatever flags
/// it passes: a debug build that carries it takes no first camera or
/// microphone (round 2 of the review of #2999).
pub const SMOKE_RUN_ENV: &str = "VIDEORC_SMOKE_RUN";

/// Debug builds: `1` leaves a new profile's scenes without a display, so
/// nothing looks at a real screen before the check has picked its own source.
pub const NO_DISPLAY_ENV: &str = "VIDEORC_SMOKE_NO_DISPLAY";

/// Whether the Studio names the main display in a new profile's scenes.
pub fn names_main_display(no_display: Option<&str>, debug_build: bool) -> bool {
    !(debug_build && no_display == Some("1"))
}

/// How the Studio picks devices nobody chose.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SmokeDeviceDefaults {
    /// `StudioConfig::withhold_device_defaults`.
    pub withhold: bool,
    /// `StudioConfig::allow_default_screen`.
    pub allow_default_screen: bool,
}

/// The Studio's device defaults for this run: withheld with the smoke
/// command server on, or for any smoke launcher run of a debug build
/// (`VIDEORC_SMOKE_RUN=1`). A launcher run without the command server has no
/// way to pick a screen, so it still takes the first display (never a
/// window, camera or microphone); Windows always does (#2786).
pub fn smoke_device_defaults(
    smoke_server: bool,
    smoke_run_marker: Option<&str>,
    debug_build: bool,
    windows: bool,
) -> SmokeDeviceDefaults {
    let launcher_run = debug_build && smoke_run_marker == Some("1");
    SmokeDeviceDefaults {
        withhold: smoke_server || launcher_run,
        allow_default_screen: windows || (launcher_run && !smoke_server),
    }
}

/// Whether this run opted in to real devices (`=1` exactly).
pub fn real_devices_allowed(value: Option<&str>) -> bool {
    value == Some("1")
}

/// Reads [`ALLOW_REAL_DEVICES_ENV`] from the process.
pub fn real_devices_allowed_by_env() -> bool {
    real_devices_allowed(std::env::var(ALLOW_REAL_DEVICES_ENV).ok().as_deref())
}

pub fn is_fixture_device_id(id: &str) -> bool {
    FIXTURE_DEVICE_IDS.contains(&id)
}

/// The words for a camera or a microphone.
fn noun(kind: &DeviceKind) -> &'static str {
    match kind {
        DeviceKind::Microphone => "microphone",
        _ => "camera",
    }
}

/// The refusal of an explicit id, before any wait: `Some` when `id` is a
/// real device and the run did not opt in.
pub fn refuse_explicit_id(kind: &DeviceKind, id: &str, allow_real: bool) -> Option<String> {
    (!allow_real && !is_fixture_device_id(id)).then(|| {
        format!(
            "Refused real {} {id}: smokes use fixture devices only; real devices need {ALLOW_REAL_DEVICES_ENV}=1.",
            noun(kind)
        )
    })
}

/// The error when no device could be picked without an id.
pub fn no_device_error(kind: &DeviceKind, allow_real: bool) -> String {
    if allow_real {
        format!("No {} device available to select.", noun(kind))
    } else if *kind == DeviceKind::Camera {
        format!(
            "No fixture camera to select (run a debug build with VIDEORC_FIXTURE_CAMERA set); real devices need {ALLOW_REAL_DEVICES_ENV}=1."
        )
    } else {
        format!("No fixture microphone to select; real devices need {ALLOW_REAL_DEVICES_ENV}=1.")
    }
}

/// The device a smoke picker takes. With `id`: that available device, when
/// it is a fixture or the run allows real devices. Without: the first
/// available fixture, else (only with `allow_real`) the first available one.
pub fn pick_smoke_device<'a>(
    devices: &'a [Device],
    kind: &DeviceKind,
    id: Option<&str>,
    allow_real: bool,
) -> Option<&'a Device> {
    let available =
        |device: &&Device| device.kind == *kind && device.status == DeviceStatus::Available;
    match id {
        Some(id) if refuse_explicit_id(kind, id, allow_real).is_some() => None,
        Some(id) => devices
            .iter()
            .filter(available)
            .find(|device| device.id == id),
        None => devices
            .iter()
            .filter(available)
            .find(|device| is_fixture_device_id(&device.id))
            .or_else(|| {
                allow_real
                    .then(|| devices.iter().find(|device| available(device)))
                    .flatten()
            }),
    }
}

/// Microphone ids the Linux lab's input fixtures name on purpose because no
/// device has them (`scripts/fixtures/linux-input/standby-microphone.mjs`,
/// `scenes-audio.mjs`): PulseAudio sources that do not exist, so they open
/// nothing. Any other id that is not a fixture is refused, listed or not: the
/// backend opens an unlisted id it can parse (`camera:avfoundation:0`).
pub const KNOWN_MISSING_DEVICE_IDS: &[&str] = &[
    // hex("alsa_input.videorc-harness-missing")
    "microphone:linux-pulse:616c73615f696e7075742e766964656f72632d6861726e6573732d6d697373696e67",
    // hex("lab-no-mic")
    "microphone:linux-pulse:6c61622d6e6f2d6d6963",
];

/// The `sources` fields that pick a camera or microphone: its id field and
/// the name field the Studio's reconcile matches a device by.
const SOURCE_PICK_FIELDS: [(&str, &str, DeviceKind); 3] = [
    ("cameraId", "cameraName", DeviceKind::Camera),
    ("wantedCameraId", "wantedCameraName", DeviceKind::Camera),
    ("microphoneId", "microphoneName", DeviceKind::Microphone),
];

fn configurable_id(id: &str) -> bool {
    is_fixture_device_id(id) || KNOWN_MISSING_DEVICE_IDS.contains(&id)
}

/// `studio-capture-configure`'s check of a patch's `sources`, unless the run
/// allows real devices: every camera or microphone id is a fixture (or a
/// known missing one), and every name either goes with such an id in the
/// patch or is the name of a fixture device in `fixture_names`. `Err` names
/// the first that is not.
pub fn check_configured_sources(
    patch: &serde_json::Value,
    fixture_names: &[String],
    allow_real: bool,
) -> Result<(), String> {
    if allow_real {
        return Ok(());
    }
    let sources = &patch["sources"];
    for (id_key, name_key, kind) in &SOURCE_PICK_FIELDS {
        let id = sources[*id_key].as_str();
        if let Some(id) = id
            && !configurable_id(id)
        {
            return Err(format!(
                "Refused real {} {id} ({id_key}): smokes use fixture devices only; real devices need {ALLOW_REAL_DEVICES_ENV}=1.",
                noun(kind)
            ));
        }
        // A name is checked whatever id goes with it: when the id is missing
        // from the list (a known missing one, or unseeded parity devices) the
        // Studio's reconcile falls back to matching the name.
        if let Some(name) = sources[*name_key].as_str()
            && !is_fixture_device_name(name)
            && !fixture_names.iter().any(|fixture| fixture == name)
        {
            return Err(format!(
                "Refused {} name {name:?} ({name_key}): it is no fixture device's name, so it could match a real one; real devices need {ALLOW_REAL_DEVICES_ENV}=1.",
                noun(kind)
            ));
        }
    }
    Ok(())
}

/// Whether the check needs the device list: a patch names a camera or
/// microphone by name without a fixture id beside it.
pub fn names_need_device_list(patch: &serde_json::Value) -> bool {
    let sources = &patch["sources"];
    SOURCE_PICK_FIELDS.iter().any(|(_, name_key, _)| {
        sources[*name_key]
            .as_str()
            .is_some_and(|name| !is_fixture_device_name(name))
    })
}

/// The names the fixture devices carry (`camera_fixture.rs`
/// `FIXTURE_CAMERA_NAME`, `roomFixtureDevices`): a name the Studio may match
/// without the device list.
pub const FIXTURE_DEVICE_NAMES: &[&str] = &[
    "Fixture camera (dev)",
    "Parity camera",
    "Parity microphone",
    "Alternate parity microphone",
];

pub fn is_fixture_device_name(name: &str) -> bool {
    FIXTURE_DEVICE_NAMES.contains(&name)
}

/// The names of the fixture devices in a device list.
pub fn fixture_device_names(devices: &[Device]) -> Vec<String> {
    devices
        .iter()
        .filter(|device| is_fixture_device_id(&device.id))
        .map(|device| device.name.clone())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn device(id: &str, kind: DeviceKind) -> Device {
        Device {
            app: None,
            window_title: None,
            display_uuid: None,
            builtin: None,
            id: id.to_string(),
            name: id.to_string(),
            kind,
            status: DeviceStatus::Available,
            detail: None,
            width: None,
            height: None,
        }
    }

    const BUILT_IN: &str = "camera:avfoundation-native:4d6163426f6f6b";
    const REAL_MIC: &str = "microphone:coreaudio:73";

    /// The incident's list: the built-in camera first, the fixture after.
    fn incident_list() -> Vec<Device> {
        vec![
            device(BUILT_IN, DeviceKind::Camera),
            device(FIXTURE_CAMERA_ID, DeviceKind::Camera),
            device(REAL_MIC, DeviceKind::Microphone),
            device("microphone:coreaudio:4294967295", DeviceKind::Microphone),
        ]
    }

    #[test]
    fn the_fixture_camera_id_is_the_hex_of_its_unique_id() {
        let hex: String = "videorc-fixture-camera"
            .bytes()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        assert_eq!(
            FIXTURE_CAMERA_ID,
            format!("camera:avfoundation-native:{hex}")
        );
    }

    #[test]
    fn without_an_id_only_a_fixture_is_picked() {
        let devices = incident_list();
        let camera = pick_smoke_device(&devices, &DeviceKind::Camera, None, false);
        assert_eq!(camera.map(|d| d.id.as_str()), Some(FIXTURE_CAMERA_ID));
        let microphone = pick_smoke_device(&devices, &DeviceKind::Microphone, None, false);
        assert_eq!(
            microphone.map(|d| d.id.as_str()),
            Some("microphone:coreaudio:4294967295")
        );
    }

    #[test]
    fn without_a_fixture_nothing_is_picked_and_the_error_names_the_opt_in() {
        let devices = vec![
            device(BUILT_IN, DeviceKind::Camera),
            device(REAL_MIC, DeviceKind::Microphone),
        ];
        assert!(pick_smoke_device(&devices, &DeviceKind::Camera, None, false).is_none());
        assert!(pick_smoke_device(&devices, &DeviceKind::Microphone, None, false).is_none());
        let error = no_device_error(&DeviceKind::Camera, false);
        assert!(error.starts_with("No fixture camera"), "{error}");
        assert!(
            error.contains("VIDEORC_SMOKE_ALLOW_REAL_DEVICES=1"),
            "{error}"
        );
        let error = no_device_error(&DeviceKind::Microphone, false);
        assert!(error.starts_with("No fixture microphone"), "{error}");
    }

    #[test]
    fn an_unavailable_fixture_is_not_picked() {
        let mut fixture = device(FIXTURE_CAMERA_ID, DeviceKind::Camera);
        fixture.status = DeviceStatus::Unavailable;
        let devices = vec![device(BUILT_IN, DeviceKind::Camera), fixture];
        assert!(pick_smoke_device(&devices, &DeviceKind::Camera, None, false).is_none());
    }

    #[test]
    fn an_explicit_real_id_is_refused_without_the_opt_in() {
        let devices = incident_list();
        assert!(pick_smoke_device(&devices, &DeviceKind::Camera, Some(BUILT_IN), false).is_none());
        let refusal = refuse_explicit_id(&DeviceKind::Camera, BUILT_IN, false).unwrap();
        assert!(refusal.contains(BUILT_IN), "{refusal}");
        assert!(
            refusal.contains("VIDEORC_SMOKE_ALLOW_REAL_DEVICES=1"),
            "{refusal}"
        );
        assert!(refuse_explicit_id(&DeviceKind::Microphone, REAL_MIC, false).is_some());
        // Fixture ids pass.
        for id in FIXTURE_DEVICE_IDS {
            assert_eq!(
                refuse_explicit_id(&DeviceKind::Camera, id, false),
                None,
                "{id}"
            );
        }
        assert_eq!(
            pick_smoke_device(
                &devices,
                &DeviceKind::Camera,
                Some(FIXTURE_CAMERA_ID),
                false
            )
            .map(|d| d.id.as_str()),
            Some(FIXTURE_CAMERA_ID)
        );
    }

    #[test]
    fn the_opt_in_allows_real_devices_and_still_prefers_a_fixture() {
        let devices = incident_list();
        assert_eq!(
            pick_smoke_device(&devices, &DeviceKind::Camera, None, true).map(|d| d.id.as_str()),
            Some(FIXTURE_CAMERA_ID)
        );
        assert_eq!(
            pick_smoke_device(&devices, &DeviceKind::Camera, Some(BUILT_IN), true)
                .map(|d| d.id.as_str()),
            Some(BUILT_IN)
        );
        let real_only = vec![device(BUILT_IN, DeviceKind::Camera)];
        assert_eq!(
            pick_smoke_device(&real_only, &DeviceKind::Camera, None, true).map(|d| d.id.as_str()),
            Some(BUILT_IN)
        );
        assert_eq!(
            refuse_explicit_id(&DeviceKind::Camera, BUILT_IN, true),
            None
        );
    }

    #[test]
    fn only_exactly_one_opts_in() {
        assert!(real_devices_allowed(Some("1")));
        for value in [None, Some(""), Some("0"), Some("true"), Some(" 1")] {
            assert!(!real_devices_allowed(value), "{value:?}");
        }
    }

    #[test]
    fn capture_configure_refuses_every_real_id_listed_or_not() {
        for patch in [
            json!({ "sources": { "cameraId": BUILT_IN } }),
            json!({ "sources": { "microphoneId": REAL_MIC } }),
            json!({ "sources": { "wantedCameraId": BUILT_IN } }),
            // Legacy index ids are never listed, yet the backend opens them.
            json!({ "sources": { "cameraId": "camera:avfoundation:0" } }),
            json!({ "sources": { "microphoneId": "microphone:avfoundation:0" } }),
        ] {
            let error = check_configured_sources(&patch, &[], false).unwrap_err();
            assert!(
                error.contains("VIDEORC_SMOKE_ALLOW_REAL_DEVICES=1"),
                "{error}"
            );
            assert!(
                check_configured_sources(&patch, &[], true).is_ok(),
                "{patch}"
            );
        }
    }

    #[test]
    fn capture_configure_refuses_a_name_that_could_match_a_real_device() {
        let fixtures = fixture_device_names(&incident_list());
        for patch in [
            json!({ "sources": { "cameraName": "MacBook Pro Camera" } }),
            json!({ "sources": { "wantedCameraName": "MacBook Pro Camera" } }),
            json!({ "sources": { "microphoneName": "MacBook Pro Microphone" } }),
        ] {
            assert!(names_need_device_list(&patch), "{patch}");
            let error = check_configured_sources(&patch, &fixtures, false).unwrap_err();
            assert!(error.contains("name"), "{error}");
        }
        // A fixture's own name, or a name beside a fixture id, passes.
        let fixture_name = json!({ "sources": { "cameraName": FIXTURE_CAMERA_ID } });
        assert!(check_configured_sources(&fixture_name, &fixtures, false).is_ok());
        let paired = json!({ "sources": { "microphoneId": "parity-microphone", "microphoneName": "Parity microphone" } });
        assert!(!names_need_device_list(&paired));
        assert!(check_configured_sources(&paired, &[], false).is_ok());
        // A fixture or known missing id never carries a real name past the
        // check: the reconcile would match the name when the id is absent.
        for patch in [
            json!({ "sources": { "microphoneId": KNOWN_MISSING_DEVICE_IDS[0], "microphoneName": "MacBook Pro Microphone" } }),
            json!({ "sources": { "cameraId": "parity-camera", "cameraName": "MacBook Pro Camera" } }),
            json!({ "sources": { "wantedCameraId": FIXTURE_CAMERA_ID, "wantedCameraName": "MacBook Pro Camera" } }),
        ] {
            assert!(names_need_device_list(&patch), "{patch}");
            let error = check_configured_sources(&patch, &fixtures, false).unwrap_err();
            assert!(error.contains("name"), "{error}");
        }
    }

    #[test]
    fn capture_configure_keeps_fixtures_nulls_and_the_labs_missing_ids() {
        for patch in [
            json!({ "sources": { "microphoneId": "microphone:coreaudio:4294967295" } }),
            json!({ "sources": { "cameraId": FIXTURE_CAMERA_ID, "microphoneId": null } }),
            json!({ "sources": { "screenId": null } }),
            json!({ "video": { "fps": 30 } }),
            json!({ "sources": { "microphoneId": "microphone:linux-pulse:6c61622d6e6f2d6d6963" } }),
            json!({ "sources": { "microphoneId": KNOWN_MISSING_DEVICE_IDS[0] } }),
        ] {
            assert!(!names_need_device_list(&patch), "{patch}");
            assert!(
                check_configured_sources(&patch, &[], false).is_ok(),
                "{patch}"
            );
        }
        let hex: String = "alsa_input.videorc-harness-missing"
            .bytes()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        assert_eq!(
            KNOWN_MISSING_DEVICE_IDS[0],
            format!("microphone:linux-pulse:{hex}")
        );
    }

    #[test]
    fn only_a_debug_check_that_asks_leaves_the_scenes_without_a_display() {
        assert!(names_main_display(None, true));
        assert!(names_main_display(Some("0"), true));
        assert!(names_main_display(Some("1"), false));
        assert!(!names_main_display(Some("1"), true));
    }

    #[test]
    fn every_smoke_launcher_run_withholds_device_defaults() {
        // The launcher's marker alone, no command server: no camera or
        // microphone, the first display still.
        assert_eq!(
            smoke_device_defaults(false, Some("1"), true, false),
            SmokeDeviceDefaults {
                withhold: true,
                allow_default_screen: true
            }
        );
        // The command server: as before, nothing, Windows keeps its display.
        assert_eq!(
            smoke_device_defaults(true, Some("1"), true, false),
            SmokeDeviceDefaults {
                withhold: true,
                allow_default_screen: false
            }
        );
        assert_eq!(
            smoke_device_defaults(true, None, false, true),
            SmokeDeviceDefaults {
                withhold: true,
                allow_default_screen: true
            }
        );
        // A release build ignores the marker; no marker, no server: product.
        for (marker, debug) in [(Some("1"), false), (Some("0"), true), (None, true)] {
            assert_eq!(
                smoke_device_defaults(false, marker, debug, false),
                SmokeDeviceDefaults {
                    withhold: false,
                    allow_default_screen: false
                },
                "{marker:?} {debug}"
            );
        }
    }
}
