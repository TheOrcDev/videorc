//! Plan 267 P3: a paired phone's role on Settings → Phone remote. A
//! producer runs the stage and the graphics, never the session or the
//! host's devices. GPUI-only words (Electron has no producer), so they live
//! apart from `remote.rs`, whose words are still Electron's.

use serde::Deserialize;

use super::remote::{RemoteLanDevice, device_activity_label};

/// A paired phone's role (`LanRole` on the backend).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PhoneRole {
    #[default]
    Full,
    Producer,
    /// A role this app doesn't know yet reads as the narrower one.
    #[serde(other)]
    Unknown,
}

pub const PRODUCER_CHIP: &str = "Producer";
pub const MAKE_PRODUCER: &str = "Make producer";
pub const GIVE_FULL_CONTROL: &str = "Give full control";
pub const PRODUCER_HINT: &str = "Layouts, guests, banners, comments and takeovers. It can't record, go live, end the show or touch your microphone.";
pub const NOTES_ON_PHONE_LABEL: &str = "Show notes on phone";
pub const NOTES_ON_PHONE_DESCRIPTION: &str = "Read-only on paired phones over your Wi-Fi. Sent unencrypted; use only on a Wi-Fi you trust. Producers don't get notes unless you allow them.";
pub const ALLOW_NOTES: &str = "Allow notes";
pub const HIDE_NOTES: &str = "Hide notes";
pub const NOTES_ACCESS_HINT: &str =
    "Allow or hide read-only Notes on this phone. Turning it off clears the text at once.";

/// The role button on a phone's row: its label and the role it sets.
pub fn phone_role_action(device: &RemoteLanDevice) -> (&'static str, &'static str) {
    match device.role {
        PhoneRole::Full => (MAKE_PRODUCER, "producer"),
        PhoneRole::Producer | PhoneRole::Unknown => (GIVE_FULL_CONTROL, "full"),
    }
}

/// The Notes button on a phone's row while Notes on phone is enabled:
/// its label and the `allowed` boolean sent to `remote.lan.devices.notes`.
pub fn phone_notes_action(
    device: &RemoteLanDevice,
    notes_enabled: bool,
) -> Option<(&'static str, bool)> {
    if !notes_enabled {
        return None;
    }
    if device.notes_allowed {
        Some((HIDE_NOTES, false))
    } else {
        Some((ALLOW_NOTES, true))
    }
}

/// The line under a phone's name: "Producer · Connected" for a producer.
pub fn phone_activity_line(device: &RemoteLanDevice, now_ms: i64) -> String {
    phone_activity_line_with_notes(device, now_ms, false)
}

/// The line under a phone's name, noting whether it can read Notes when
/// Notes on phone is turned on.
pub fn phone_activity_line_with_notes(
    device: &RemoteLanDevice,
    now_ms: i64,
    notes_enabled: bool,
) -> String {
    let activity = device_activity_label(device, now_ms);
    let mut parts: Vec<String> = Vec::with_capacity(3);
    if matches!(device.role, PhoneRole::Producer | PhoneRole::Unknown) {
        parts.push(PRODUCER_CHIP.into());
    }
    if notes_enabled {
        parts.push(if device.notes_allowed {
            "Notes".into()
        } else {
            "No notes".into()
        });
    }
    parts.push(activity);
    parts.join(" · ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const NOW: &str = "2026-11-24T12:00:00Z";

    fn now() -> i64 {
        chrono::DateTime::parse_from_rfc3339(NOW)
            .unwrap()
            .timestamp_millis()
    }

    fn device(id: &str, name: &str, connected: bool, _seen: Option<&str>) -> RemoteLanDevice {
        RemoteLanDevice {
            id: id.into(),
            name: name.into(),
            created_at: NOW.into(),
            last_seen_at: None,
            connected,
            role: PhoneRole::Full,
            notes_allowed: false,
        }
    }

    /// Plan 267 P3: a producer's row says so and offers full control back;
    /// an older backend's device (no role) is full control.
    #[test]
    fn a_producer_phone_says_so_and_switches_back() {
        let full = device("a", "Pixel", true, None);
        assert_eq!(phone_role_action(&full), (MAKE_PRODUCER, "producer"));
        assert_eq!(phone_activity_line(&full, now()), "Connected");
        let producer = RemoteLanDevice {
            role: PhoneRole::Producer,
            ..full.clone()
        };
        assert_eq!(phone_role_action(&producer), (GIVE_FULL_CONTROL, "full"));
        assert_eq!(
            phone_activity_line(&producer, now()),
            "Producer · Connected"
        );
        let old: RemoteLanDevice = serde_json::from_value(json!({
            "id": "b", "name": "iPad", "createdAt": NOW, "connected": false
        }))
        .unwrap();
        assert_eq!(old.role, PhoneRole::Full);
        let newer: RemoteLanDevice = serde_json::from_value(json!({
            "id": "c", "name": "iPad", "createdAt": NOW, "connected": false, "role": "viewer"
        }))
        .unwrap();
        assert_eq!(newer.role, PhoneRole::Unknown);
        assert_eq!(phone_role_action(&newer).1, "full");
    }

    #[test]
    fn phone_notes_controls_and_activity_reflect_effective_access() {
        let mut full = device("a", "Pixel", true, None);
        full.notes_allowed = true;
        assert_eq!(phone_notes_action(&full, false), None);
        assert_eq!(phone_notes_action(&full, true), Some((HIDE_NOTES, false)));
        assert_eq!(
            phone_activity_line_with_notes(&full, now(), true),
            "Notes · Connected"
        );

        let producer = RemoteLanDevice {
            role: PhoneRole::Producer,
            notes_allowed: false,
            ..full.clone()
        };
        assert_eq!(
            phone_notes_action(&producer, true),
            Some((ALLOW_NOTES, true))
        );
        assert_eq!(
            phone_activity_line_with_notes(&producer, now(), true),
            "Producer · No notes · Connected"
        );

        let producer_with_notes = RemoteLanDevice {
            notes_allowed: true,
            ..producer
        };
        assert_eq!(
            phone_activity_line_with_notes(&producer_with_notes, now(), true),
            "Producer · Notes · Connected"
        );
        assert!(
            NOTES_ON_PHONE_DESCRIPTION.contains("unencrypted")
                && NOTES_ON_PHONE_DESCRIPTION.contains("Wi-Fi you trust"),
            "Settings switch description must warn that Notes travel unencrypted over Wi-Fi"
        );
    }
}
