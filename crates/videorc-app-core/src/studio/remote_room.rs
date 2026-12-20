//! Plan 267 P1: the talk-show stage from a remote (a producer's phone, a
//! Stream Deck). `roomLayout`, `roomPersonOn`, `roomPersonOff` and
//! `roomSpotlight` edit the stage this desktop holds with the Show stage's
//! own rules (`guests::stage_screens`) and send it whole
//! (`cloud.stage.set`), exactly as the Show stage does. The Show stage
//! confirms the change, so nothing toasts here.
//!
//! The surface's `room` block is what the remotes draw: the layouts with
//! their reasons and the people with their places. **Leak argument**:
//! display names are on the program already, identities are LiveKit
//! identities (not secrets), and no invite link, token, request, device,
//! connection quality or screen appears.

use serde::Serialize;
use serde_json::Value;

use super::remote::{IntentOutcome, accepted, refused, text_field};
use super::{Studio, StudioBackend};
use crate::guests::program::is_managed_show;
use crate::guests::stage_screens::{stage_for_layout, stage_with, stage_with_spotlight};
use crate::guests::view::{
    RoomLimits, bring_on_blocked_reason, layout_options, room_people, selected_layout,
};
use crate::guests::wire::{DrawnStageLayout, RoomPhase, RoomRole, RoomStatus, Stage, StageLayout};
use crate::livestream::cloud_status::CloudStatus;
use crate::studio::room_media::{STAGE_SET, host_shape_for_camera, stage_set_params};

/// What a remote reads when a room key can't run.
pub mod copy {
    pub const NO_ROOM: &str = "No talk show is open.";
    pub const NOT_IN_ROOM: &str = "That person isn't in the room anymore.";
    pub const NOT_ON_STAGE: &str = "Bring them on stage first.";
    pub const HOST_STAYS: &str = "The host stays on stage.";
    pub const LAYOUT_UNKNOWN: &str = "Videorc doesn't know that layout.";
    pub const STAGE_FAILED: &str = "Couldn't change the stage. Check Studio on your computer.";
    /// The host's row on a remote: a producer's phone is not the host.
    pub const HOST_NAME: &str = "Host";
}

/// A layout key: its wire name, its name, and why it can't apply now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteRoomLayout {
    pub id: &'static str,
    pub label: &'static str,
    pub enabled: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<&'static str>,
}

/// A person key: who, and where they are on the stage.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteRoomPerson {
    pub identity: String,
    pub name: String,
    pub host: bool,
    pub on_stage: bool,
    pub spotlight: bool,
}

/// `state.room`: the open talk show, as a remote may see it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteRoom {
    /// The layout the program shows now.
    pub layout: &'static str,
    pub layouts: Vec<RemoteRoomLayout>,
    pub people: Vec<RemoteRoomPerson>,
    /// Why a backstage person can't come on now (the stage is full).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bring_on_blocked: Option<String>,
}

/// The open room in a cloud status, with the host's identity and the
/// room's limits. `None` while no room is open.
struct OpenRoom {
    room: RoomStatus,
    host: Option<String>,
    managed: bool,
    limits: Option<RoomLimits>,
}

fn open_room(status: Option<&CloudStatus>) -> Option<OpenRoom> {
    let status = status?;
    let room = status
        .room
        .as_ref()
        .and_then(RoomStatus::from_value)
        .filter(|room| room.phase == RoomPhase::Open)?;
    let show = status.show.as_ref().filter(|show| !show.id.is_empty());
    let host = show.map(|show| format!("host:{}", show.id)).or_else(|| {
        room.participants
            .iter()
            .find(|participant| participant.role == RoomRole::Host)
            .map(|participant| participant.identity.clone())
    });
    let limits = room.limits.map(|limits| RoomLimits {
        guests_on_stage: limits.guests_on_stage,
        room_size: limits.room_size,
    });
    Some(OpenRoom {
        managed: show.is_some_and(|show| is_managed_show(Some(show.node_id.as_str()))),
        host,
        limits,
        room,
    })
}

/// `state.room` for the remote surface, or `None` while no room is open.
pub fn remote_room_of(status: Option<&CloudStatus>) -> Option<RemoteRoom> {
    let open = open_room(status)?;
    let room = &open.room;
    let people = room_people(Some(room), open.host.as_deref(), None);
    let spotlight = room.stage.spotlight.as_deref();
    // The remotes have the four room layouts; Two screens is the Show
    // stage's own card.
    let layouts = layout_options(Some(room), open.managed, 0)
        .into_iter()
        .filter(|option| option.value != DrawnStageLayout::TwoScreens)
        .map(|option| RemoteRoomLayout {
            id: option.value.as_str(),
            label: option.label,
            enabled: option.disabled_reason.is_none(),
            reason: option.disabled_reason,
        })
        .collect();
    let shown = match selected_layout(Some(room), false) {
        DrawnStageLayout::TwoScreens => DrawnStageLayout::ScreenPeople,
        other => other,
    };
    Some(RemoteRoom {
        layout: shown.as_str(),
        layouts,
        bring_on_blocked: bring_on_blocked_reason(&people, open.limits),
        people: people
            .into_iter()
            .map(|person| RemoteRoomPerson {
                spotlight: spotlight == Some(person.identity.as_str()),
                name: if person.host {
                    copy::HOST_NAME.to_string()
                } else {
                    person.name
                },
                identity: person.identity,
                host: person.host,
                on_stage: person.on_stage,
            })
            .collect(),
    })
}

/// A room key, read from its intent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RoomKey {
    Layout(String),
    PersonOn(String),
    PersonOff(String),
    Spotlight(Option<String>),
}

impl RoomKey {
    /// The key a room intent names, or `None` for another kind.
    pub fn of(kind: &str, intent: &Value) -> Option<Self> {
        let identity = || {
            text_field(intent, "identity")
                .unwrap_or_default()
                .to_string()
        };
        match kind {
            "roomLayout" => Some(Self::Layout(
                text_field(intent, "layout").unwrap_or_default().to_string(),
            )),
            "roomPersonOn" => Some(Self::PersonOn(identity())),
            "roomPersonOff" => Some(Self::PersonOff(identity())),
            "roomSpotlight" => Some(Self::Spotlight(
                text_field(intent, "identity")
                    .filter(|identity| !identity.is_empty())
                    .map(str::to_string),
            )),
            _ => None,
        }
    }
}

fn layout_named(name: &str) -> Option<DrawnStageLayout> {
    StageLayout::ALL
        .into_iter()
        .map(DrawnStageLayout::from)
        .find(|layout| layout.as_str() == name)
}

/// The stage a room key asks for, or the words it is refused with. Pure:
/// the Show stage's rules on the room as the Studio holds it.
pub fn stage_for_room_key(status: Option<&CloudStatus>, key: &RoomKey) -> Result<Stage, String> {
    let open = open_room(status).ok_or_else(|| copy::NO_ROOM.to_string())?;
    let room = &open.room;
    let host = open.host.as_deref();
    let people = room_people(Some(room), host, None);
    let in_room = |identity: &str| people.iter().any(|person| person.identity == identity);
    match key {
        RoomKey::Layout(name) => {
            let layout = layout_named(name).ok_or_else(|| copy::LAYOUT_UNKNOWN.to_string())?;
            if let Some(reason) = layout_options(Some(room), open.managed, 0)
                .into_iter()
                .find(|option| option.value == layout)
                .and_then(|option| option.disabled_reason)
            {
                return Err(reason.into());
            }
            stage_for_layout(&room.stage, layout, Some(room), host, false)
                .ok_or_else(|| copy::STAGE_FAILED.into())
        }
        RoomKey::PersonOn(identity) => {
            if !in_room(identity) {
                return Err(copy::NOT_IN_ROOM.into());
            }
            let already = room.stage.on_stage.iter().any(|entry| entry == identity);
            if !already && let Some(reason) = bring_on_blocked_reason(&people, open.limits) {
                // The same sentence the Show stage's Bring on shows.
                return Err(reason);
            }
            Ok(stage_with(&room.stage, identity, true, host))
        }
        RoomKey::PersonOff(identity) => {
            if host == Some(identity.as_str()) {
                return Err(copy::HOST_STAYS.into());
            }
            if !in_room(identity) {
                return Err(copy::NOT_IN_ROOM.into());
            }
            Ok(stage_with(&room.stage, identity, false, host))
        }
        RoomKey::Spotlight(identity) => {
            if let Some(identity) = identity
                && !in_room(identity)
            {
                return Err(copy::NOT_IN_ROOM.into());
            }
            stage_with_spotlight(&room.stage, identity.as_deref())
                .ok_or_else(|| copy::NOT_ON_STAGE.into())
        }
    }
}

impl<B: StudioBackend> Studio<B> {
    /// Runs one room key: the stage it asks for, sent whole, and the
    /// answer committed so the Show stage and the remotes see it at once.
    pub(super) async fn remote_room_key(&self, key: RoomKey) -> IntentOutcome {
        let next = self.with_cloud(|state| stage_for_room_key(state.status.as_ref(), &key));
        let next = match next {
            Ok(next) => next,
            Err(reason) => return refused(reason),
        };
        let shape = match self.snapshot().settings.capture.layout.camera_shape {
            videorc_protocol::CameraShape::Circle => Some("circle"),
            _ => Some("rounded"),
        };
        let params = stage_set_params(&next, host_shape_for_camera(shape));
        match self.cloud_request(STAGE_SET, params).await {
            Ok(status) => {
                self.commit_cloud(status).await;
                accepted()
            }
            Err(error) => {
                self.config
                    .logger
                    .warn(&format!("Studio: a remote's room key failed: {error}"));
                refused(copy::STAGE_FAILED)
            }
        }
    }

    /// The surface's `room` block follows the cloud status.
    pub(super) fn note_remote_room(&self) {
        let room = self.with_cloud(|state| remote_room_of(state.status.as_ref()));
        self.edit_remote(|remote| remote.extras.room = room);
    }
}

#[cfg(test)]
#[path = "remote_room_tests.rs"]
mod tests;
