//! Plan 260 S1.8 (L1): what the room's program pages draw of the avatar,
//! the graphics and the scene, as the backend reports it on
//! `cloud.room.presentation` once it holds the host seat
//! (`use-talk-show-room.ts`'s `backendGraphics` / `backendAvatar`, and the
//! scene entry the commit wait reads). Pure: the GPUI `TalkShowRoomHost`
//! keeps the merged value for the open room, and the Show stage's Program
//! and the Guests page read it.
//!
//! The words under the Program preview (`show-stage.tsx` ProgramMonitor,
//! P392) come from here: news stays in words (a refusal, a delivery problem,
//! the scene). The renderer's avatar animation line has no source on this
//! path: the backend's avatar entry carries no animation state.

use serde::Deserialize;
use serde_json::Value;

use crate::guests::program::RoomProgramOptIn;
use crate::studio::room_scene::{PresentationSceneStatus, scene_status_line};

/// The room's presentation topics, each as the backend last reported it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct RoomPresentation {
    /// The room's static graphics (banners, timers, the chat box).
    pub graphics: Option<RoomProgramOptIn>,
    /// The worn avatar and its bubble, with the guest pages' count.
    pub avatar: Option<RoomProgramOptIn>,
    /// The committed scene.
    pub scene: Option<PresentationSceneStatus>,
}

impl RoomPresentation {
    /// Each event carries the topics that changed; the others stand
    /// (`if (event.graphics) setBackendGraphics(event.graphics)`). Answers
    /// whether anything changed.
    pub fn merge(&mut self, update: RoomPresentation) -> bool {
        let before = self.clone();
        if update.graphics.is_some() {
            self.graphics = update.graphics;
        }
        if update.avatar.is_some() {
            self.avatar = update.avatar;
        }
        if update.scene.is_some() {
            self.scene = update.scene;
        }
        *self != before
    }

    /// The host's opt-in to show the avatar to guest pages, as the room
    /// reports it (`avatar.guests.enabled`; off until it says).
    pub fn avatar_shown_to_guests(&self) -> bool {
        self.avatar
            .as_ref()
            .and_then(|avatar| avatar.guests)
            .is_some_and(|guests| guests.enabled)
    }
}

/// A `cloud.room.presentation` payload's show and the topics it carries.
/// A topic that doesn't read is left out, so the last good one stands.
pub fn presentation_topics(payload: &Value) -> Option<(String, RoomPresentation)> {
    let show_id = payload.get("showId")?.as_str()?.to_string();
    let topic = |name: &str| payload.get(name).filter(|value| !value.is_null()).cloned();
    let presentation = RoomPresentation {
        graphics: topic("graphics").and_then(|value| serde_json::from_value(value).ok()),
        avatar: topic("avatar").and_then(|value| serde_json::from_value(value).ok()),
        scene: topic("scene").and_then(|value| serde_json::from_value(value).ok()),
    };
    Some((show_id, presentation))
}

/// Which line under the Program preview.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProgramLineKind {
    /// `show-stage-avatar-reason`: why the avatar isn't on the program.
    AvatarReason,
    /// `show-stage-graphics-reason`: why the graphics aren't.
    GraphicsReason,
    /// `show-stage-scene-status`: what the outputs confirmed of the scene.
    SceneStatus,
}

impl ProgramLineKind {
    /// The ui-driver id the line is proven by (Electron's test id).
    pub fn id(self) -> &'static str {
        match self {
            Self::AvatarReason => "show-stage-avatar-reason",
            Self::GraphicsReason => "show-stage-graphics-reason",
            Self::SceneStatus => "show-stage-scene-status",
        }
    }
}

fn reason_of(opt_in: Option<&RoomProgramOptIn>) -> Option<String> {
    opt_in?
        .reason
        .as_deref()
        .filter(|reason| !reason.is_empty())
        .map(str::to_string)
}

/// The words under a managed show's Program preview, in Electron's order:
/// the avatar's refusal, the graphics' refusal, the scene's line. A node
/// show's return draws none (its picture is the encoded program).
pub fn program_lines(presentation: &RoomPresentation) -> Vec<(ProgramLineKind, String)> {
    [
        (
            ProgramLineKind::AvatarReason,
            reason_of(presentation.avatar.as_ref()),
        ),
        (
            ProgramLineKind::GraphicsReason,
            reason_of(presentation.graphics.as_ref()),
        ),
        (
            ProgramLineKind::SceneStatus,
            scene_status_line(presentation.scene.as_ref()),
        ),
    ]
    .into_iter()
    .filter_map(|(kind, line)| line.map(|line| (kind, line)))
    .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::guests::program::{OptInChip, room_program_chips, room_program_summary};
    use serde_json::json;

    fn payload() -> Value {
        json!({
            "showId": "sh_1",
            "graphics": {
                "enabled": true, "state": "applied", "reason": null, "revision": 4,
                "observed": { "page-1": { "revision": 4, "output": "stream", "orientation": "h" } }
            },
            "avatar": {
                "enabled": true, "state": "failed",
                "reason": "The avatar is too large for the program.",
                "revision": 2, "observed": {},
                "guests": { "enabled": true, "capable": 2, "applied": 1 }
            }
        })
    }

    #[test]
    fn the_topics_are_read_with_their_show() {
        let (show, presentation) = presentation_topics(&payload()).expect("topics");
        assert_eq!(show, "sh_1");
        let graphics = presentation.graphics.as_ref().expect("graphics");
        assert!(graphics.enabled);
        assert_eq!(graphics.state.as_deref(), Some("applied"));
        assert_eq!(graphics.observed.len(), 1);
        assert!(presentation.avatar_shown_to_guests());
        assert_eq!(presentation.scene, None);
        assert_eq!(presentation_topics(&json!({ "graphics": {} })), None);
    }

    #[test]
    fn each_event_replaces_only_the_topics_it_carries() {
        let (_, mut kept) = presentation_topics(&payload()).expect("topics");
        let (_, scene_only) = presentation_topics(&json!({
            "showId": "sh_1",
            "scene": { "enabled": true, "state": "preview", "reason": null, "revision": 1, "observed": {} }
        }))
        .expect("scene");
        assert!(kept.merge(scene_only.clone()));
        assert!(kept.graphics.is_some() && kept.avatar.is_some() && kept.scene.is_some());
        // The same news again changes nothing.
        assert!(!kept.merge(scene_only));
        // A media-only event (no topics) leaves every topic standing.
        let (_, media_only) =
            presentation_topics(&json!({ "showId": "sh_1", "media": {} })).expect("media");
        assert!(!kept.merge(media_only));
    }

    #[test]
    fn a_topic_that_does_not_read_leaves_the_last_good_one() {
        let (_, mut kept) = presentation_topics(&payload()).expect("topics");
        let (_, broken) =
            presentation_topics(&json!({ "showId": "sh_1", "graphics": { "enabled": "yes" } }))
                .expect("payload");
        assert_eq!(broken.graphics, None);
        assert!(!kept.merge(broken));
        assert!(
            kept.graphics
                .as_ref()
                .is_some_and(|graphics| graphics.enabled)
        );
    }

    #[test]
    fn the_program_lines_name_refusals_and_the_scene_in_order() {
        let (_, mut presentation) = presentation_topics(&payload()).expect("topics");
        assert_eq!(
            program_lines(&presentation),
            vec![(
                ProgramLineKind::AvatarReason,
                "The avatar is too large for the program.".to_string()
            )]
        );
        presentation.merge(
            presentation_topics(&json!({
                "showId": "sh_1",
                "graphics": { "enabled": true, "state": "failed", "reason": "Graphics are paused.", "revision": 5, "observed": {} },
                "scene": { "enabled": true, "state": "applied", "reason": null, "revision": 2, "observed": {} }
            }))
            .expect("update")
            .1,
        );
        let lines = program_lines(&presentation);
        assert_eq!(
            lines.iter().map(|(kind, _)| kind.id()).collect::<Vec<_>>(),
            [
                "show-stage-avatar-reason",
                "show-stage-graphics-reason",
                "show-stage-scene-status"
            ]
        );
        assert_eq!(lines[1].1, "Graphics are paused.");
        assert_eq!(
            lines[2].1,
            "Scene drawn by each output · Preview reconstruction"
        );
        // Nothing reported: no lines at all.
        assert!(program_lines(&RoomPresentation::default()).is_empty());
    }

    #[test]
    fn the_chips_read_the_parsed_topics() {
        let (_, presentation) = presentation_topics(&payload()).expect("topics");
        let chips =
            room_program_chips(presentation.avatar.as_ref(), presentation.graphics.as_ref());
        assert_eq!(chips[0], (OptInChip::Avatar, "Avatar on".to_string(), true));
        assert_eq!(
            chips[1],
            (OptInChip::Graphics, "Graphics on".to_string(), true)
        );
        assert_eq!(
            room_program_summary(None, None),
            "Avatar off · Graphics off"
        );
    }
}
