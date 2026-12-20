//! Plan 267 G2: guests' own channels on the Guests page. The host's switch
//! ("Guests can stream the show to their channels", off by default, shown
//! only when the web offers it) and each guest's channel as a chip on their
//! row, with "Stop their channel". A guest's channel is never one of the
//! host's destinations: Go Live, On air and the Stream Manager read the
//! host's legs only (the backend keeps guests' legs apart).
//!
//! GPUI-only words (Electron has no guest channels), so they live apart from
//! `view.rs`, whose words are still Electron's.

use super::view::ConfirmCopy;
use super::wire::{GuestLeg, RoomStatus};
use crate::livestream::targets::platform_name;

pub const SWITCH_LABEL: &str = "Guests can stream the show to their channels";
pub const SWITCH_DESCRIPTION: &str = "Each guest adds their own stream key on their page, and you never see it. Their stream starts when you go live and ends with yours.";
pub const STOP_CHANNEL: &str = "Stop their channel";
pub const STOPPING: &str = "Stopping…";

/// The host's switch: `Some(on)` while the web offers guest channels, else
/// `None` (the switch is not shown).
pub fn guest_channels_switch(room: &RoomStatus) -> Option<bool> {
    room.guest_channels_available.then_some(room.guest_channels)
}

fn leg_of<'a>(room: &'a RoomStatus, guest_id: &str) -> Option<&'a GuestLeg> {
    room.guest_legs.iter().find(|leg| leg.guest_id == guest_id)
}

fn state_word(state: &str) -> &'static str {
    match state {
        "live" => "Live",
        "connecting" => "Connecting",
        "reconnecting" => "Reconnecting",
        "failed" => "Failed",
        _ => "Stopped",
    }
}

/// The chip on a guest's row: "Twitch · Live". `None` when the guest has no
/// channel streaming the show.
pub fn guest_channel_chip(room: &RoomStatus, guest_id: &str) -> Option<String> {
    let leg = leg_of(room, guest_id)?;
    let platform = match platform_name(&leg.platform) {
        "" => "Their channel",
        name => name,
    };
    Some(format!("{platform} · {}", state_word(&leg.state)))
}

/// The guest's channel failed: its chip takes the warning tone, with or
/// without the platform's words.
pub fn guest_channel_failed(room: &RoomStatus, guest_id: &str) -> bool {
    leg_of(room, guest_id).is_some_and(|leg| leg.state == "failed")
}

/// Why the chip's channel needs a look: the platform's own words for a
/// failed leg, shown as the chip's tooltip. Blank words are none.
pub fn guest_channel_problem(room: &RoomStatus, guest_id: &str) -> Option<String> {
    leg_of(room, guest_id)
        .filter(|leg| leg.state == "failed")
        .and_then(|leg| leg.error.as_deref())
        .map(str::trim)
        .filter(|error| !error.is_empty())
        .map(str::to_string)
}

/// "Stop their channel" is offered while their channel is on its way or on
/// air.
pub fn guest_channel_can_stop(room: &RoomStatus, guest_id: &str) -> bool {
    leg_of(room, guest_id)
        .is_some_and(|leg| matches!(leg.state.as_str(), "connecting" | "live" | "reconnecting"))
}

/// The confirmation before a host stops a guest's channel.
pub fn stop_channel_copy(name: &str) -> ConfirmCopy {
    ConfirmCopy {
        title: format!("Stop {name}'s channel?"),
        description: format!(
            "{name}'s viewers stop seeing the show. {name} stays in the room, and your stream goes on."
        ),
        confirm: STOP_CHANNEL.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn room(value: serde_json::Value) -> RoomStatus {
        RoomStatus::from_value(&value).expect("a room")
    }

    #[test]
    fn the_switch_shows_only_when_the_web_offers_it() {
        let old = room(json!({ "phase": "open" }));
        assert_eq!(guest_channels_switch(&old), None);
        let offered = room(json!({ "phase": "open", "guestChannelsAvailable": true }));
        assert_eq!(guest_channels_switch(&offered), Some(false));
        let on = room(json!({
            "phase": "open", "guestChannelsAvailable": true, "guestChannels": true
        }));
        assert_eq!(guest_channels_switch(&on), Some(true));
    }

    #[test]
    fn each_guest_s_channel_is_a_chip_with_its_state() {
        let room = room(json!({
            "phase": "open",
            "guestLegs": [
                { "guestId": "g_bo", "platform": "twitch", "state": "live" },
                { "guestId": "g_cy", "platform": "kick", "state": "failed",
                  "error": "Kick refused the stream key." },
                { "guestId": "g_di", "platform": "youtube", "state": "ended" }
            ]
        }));
        assert_eq!(
            guest_channel_chip(&room, "g_bo").as_deref(),
            Some("Twitch · Live")
        );
        assert_eq!(
            guest_channel_chip(&room, "g_cy").as_deref(),
            Some("Kick · Failed")
        );
        assert_eq!(
            guest_channel_problem(&room, "g_cy").as_deref(),
            Some("Kick refused the stream key.")
        );
        assert_eq!(guest_channel_problem(&room, "g_bo"), None);
        assert!(guest_channel_failed(&room, "g_cy"));
        assert!(!guest_channel_failed(&room, "g_bo"));
        // A failed leg with blank words still warns, with no tooltip.
        let blank = RoomStatus::from_value(&json!({
            "phase": "open",
            "guestLegs": [{ "guestId": "g_z", "platform": "kick", "state": "failed", "error": "  " }]
        }))
        .unwrap();
        assert!(guest_channel_failed(&blank, "g_z"));
        assert_eq!(guest_channel_problem(&blank, "g_z"), None);
        assert_eq!(guest_channel_chip(&room, "g_nobody"), None);
        let odd = RoomStatus::from_value(&json!({
            "phase": "open",
            "guestLegs": [{ "guestId": "g_x", "platform": "somewhere", "state": "live" }]
        }))
        .unwrap();
        assert_eq!(
            guest_channel_chip(&odd, "g_x").as_deref(),
            Some("Their channel · Live")
        );
        assert!(guest_channel_can_stop(&room, "g_bo"));
        assert!(!guest_channel_can_stop(&room, "g_cy"));
        assert!(!guest_channel_can_stop(&room, "g_di"));
        assert_eq!(
            guest_channel_chip(&room, "g_di").as_deref(),
            Some("YouTube · Stopped")
        );
    }

    #[test]
    fn stopping_a_channel_says_what_happens() {
        let copy = stop_channel_copy("Bo");
        assert_eq!(copy.title, "Stop Bo's channel?");
        assert_eq!(copy.confirm, STOP_CHANNEL);
        assert!(copy.description.contains("Bo stays in the room"));
    }
}
