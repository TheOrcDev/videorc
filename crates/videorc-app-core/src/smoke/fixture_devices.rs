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

/// `studio-capture-configure`'s check: the camera and microphone ids a
/// patch's `sources` names. Each must be a fixture, or not a device in
/// `devices` at all (a deliberately missing id, which opens nothing), unless
/// the run allows real devices. `Err` names the first real one.
pub fn check_configured_sources(
    patch: &serde_json::Value,
    devices: &[Device],
    allow_real: bool,
) -> Result<(), String> {
    if allow_real {
        return Ok(());
    }
    for (key, kind) in [
        ("cameraId", &DeviceKind::Camera),
        ("microphoneId", &DeviceKind::Microphone),
    ] {
        let Some(id) = patch["sources"][key].as_str() else {
            continue;
        };
        let listed = devices
            .iter()
            .any(|device| device.kind == *kind && device.id == id);
        if listed && let Some(refusal) = refuse_explicit_id(kind, id, allow_real) {
            return Err(refusal);
        }
    }
    Ok(())
}

/// Whether a patch names any camera or microphone id that is not a fixture
/// (so the check needs the device list).
pub fn names_non_fixture_source(patch: &serde_json::Value) -> bool {
    ["cameraId", "microphoneId"].iter().any(|key| {
        patch["sources"][*key]
            .as_str()
            .is_some_and(|id| !is_fixture_device_id(id))
    })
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
    fn capture_configure_refuses_a_listed_real_device() {
        let devices = incident_list();
        let real_camera = json!({ "sources": { "cameraId": BUILT_IN } });
        let error = check_configured_sources(&real_camera, &devices, false).unwrap_err();
        assert!(error.contains(BUILT_IN), "{error}");
        let real_mic = json!({ "sources": { "microphoneId": REAL_MIC } });
        assert!(check_configured_sources(&real_mic, &devices, false).is_err());
        assert!(check_configured_sources(&real_mic, &devices, true).is_ok());
        assert!(names_non_fixture_source(&real_mic));
    }

    #[test]
    fn capture_configure_keeps_fixtures_nulls_and_missing_ids() {
        let devices = incident_list();
        for patch in [
            json!({ "sources": { "microphoneId": "microphone:coreaudio:4294967295" } }),
            json!({ "sources": { "cameraId": FIXTURE_CAMERA_ID, "microphoneId": null } }),
            json!({ "sources": { "screenId": null } }),
            json!({ "video": { "fps": 30 } }),
            // The Linux lab's deliberately missing microphone opens nothing.
            json!({ "sources": { "microphoneId": "microphone:linux-pulse:6c61622d6e6f2d6d6963" } }),
        ] {
            assert!(
                check_configured_sources(&patch, &devices, false).is_ok(),
                "{patch}"
            );
        }
        assert!(!names_non_fixture_source(
            &json!({ "sources": { "cameraId": "parity-camera" } })
        ));
        assert!(!names_non_fixture_source(&json!({ "video": {} })));
    }
}
