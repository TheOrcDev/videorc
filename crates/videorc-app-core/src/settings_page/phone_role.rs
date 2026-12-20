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

/// The role button on a phone's row: its label and the role it sets.
pub fn phone_role_action(device: &RemoteLanDevice) -> (&'static str, &'static str) {
    match device.role {
        PhoneRole::Full => (MAKE_PRODUCER, "producer"),
        PhoneRole::Producer | PhoneRole::Unknown => (GIVE_FULL_CONTROL, "full"),
    }
}

/// The line under a phone's name: "Producer · Connected" for a producer.
pub fn phone_activity_line(device: &RemoteLanDevice, now_ms: i64) -> String {
    let activity = device_activity_label(device, now_ms);
    match device.role {
        PhoneRole::Full => activity,
        PhoneRole::Producer | PhoneRole::Unknown => format!("{PRODUCER_CHIP} · {activity}"),
    }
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
}
