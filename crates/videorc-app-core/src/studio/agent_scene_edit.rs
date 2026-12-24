//! Plan 266 M2: an agent makes and edits scenes, through the same Studio
//! functions the Scenes section and the Scene page call (`insert_scenes`,
//! `rename_scene`, `move_scene`, `replace_listed_scene`, `delete_scene`,
//! `apply_layout_preset`, `switch_orientation`). The pages' own `move_scene`
//! and `switch_orientation` are thin spawns of these, so nothing had to move
//! into the core first (plan 266 R8).
//!
//! GPUI only (`apps: ["gpui"]`): the scene list is GPUI-owned state
//! (`videorc.scenes.v2`), never written by the backend for an agent (D4).

use std::collections::HashMap;
use std::sync::Arc;

use serde_json::{Value, json};

use super::agent::AgentIntentOutcome;
use super::{Studio, StudioBackend};
use crate::scenes::model::SavedScene;
use crate::scenes::store::{DeleteRule, can_delete_scene};
use crate::scenes::view::scene_from_saved;

/// The words an agent reads.
pub mod copy {
    pub const NOT_LOADED: &str = "Videorc's scenes haven't loaded yet. Try again in a moment.";
    pub const READ_ONLY: &str =
        "These scenes were saved by a newer Videorc, so they can't be changed here.";
    pub const NAME_MISSING: &str = "Name the scene.";
    pub const NAME_TOO_LONG: &str = "A scene's name is at most 40 characters.";
    pub const SCENE_MISSING: &str =
        "There's no scene with that id. Call list_scenes for the scenes.";
    pub const NOTHING_TO_SAVE: &str = "The look on stream can't be saved as a scene yet.";
    pub const NOT_SAVED: &str = "Videorc couldn't save the scene.";
    pub const NOTHING_TO_CHANGE: &str = "Say what to change: name, position or followApp.";
    pub const FOLLOW_ONLY_APPS: &str = "Only a scene made for an app can follow the app in front.";
    pub const NOT_DELETED: &str = "Videorc couldn't delete the scene.";
    pub const LAYOUT_EMPTY: &str =
        "Say what to change: preset, orientation, screenFraming, animateChanges or vertical.";
    pub const VERTICAL_STREAM_PRESET: &str =
        "The vertical stream takes a vertical layout (one that starts with vertical-).";
    pub const VERTICAL_STREAM_FAILED: &str =
        "Videorc couldn't save the vertical stream's layout. Is a scene on stream?";
    pub const LAYOUT_FAILED: &str = "Videorc couldn't change the layout.";
    pub const LAYOUT_MISMATCH: &str =
        "That layout is for the other orientation: vertical layouts start with vertical-.";

    pub fn name_taken(name: &str) -> String {
        format!("There's already a scene called {name}. Pick another name.")
    }
}

/// A scene's name as the rename field keeps it.
pub const SCENE_NAME_MAX_CHARS: usize = 40;

fn scene_name(args: &Value) -> Result<Option<String>, &'static str> {
    let Some(raw) = args.get("name").and_then(Value::as_str) else {
        return Ok(None);
    };
    let name = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if name.is_empty() {
        return Err(copy::NAME_MISSING);
    }
    if name.chars().count() > SCENE_NAME_MAX_CHARS {
        return Err(copy::NAME_TOO_LONG);
    }
    Ok(Some(name))
}

fn now_iso() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

impl<B: StudioBackend> Studio<B> {
    /// Ready to change the scene library, or why not.
    fn agent_scene_library_ready(&self) -> Result<crate::scenes::v2::SceneLibrary, &'static str> {
        let snapshot = self.snapshot();
        if snapshot.scenes.read_only {
            return Err(copy::READ_ONLY);
        }
        snapshot.scenes.library.ok_or(copy::NOT_LOADED)
    }

    /// `create_scene`: a new scene at the end of the list (D5), from the look
    /// on stream (Save as a scene) or as a copy of a scene (Duplicate).
    pub(super) async fn agent_create_scene(self: &Arc<Self>, args: &Value) -> AgentIntentOutcome {
        let library = match self.agent_scene_library_ready() {
            Ok(library) => library,
            Err(sentence) => return AgentIntentOutcome::refused(sentence),
        };
        let name = match scene_name(args) {
            Ok(Some(name)) => name,
            Ok(None) => return AgentIntentOutcome::refused(copy::NAME_MISSING),
            Err(sentence) => return AgentIntentOutcome::refused(sentence),
        };
        if library
            .scenes
            .iter()
            .any(|scene| scene.name.eq_ignore_ascii_case(&name))
        {
            return AgentIntentOutcome::refused(copy::name_taken(&name));
        }
        let from_scene = args
            .get("from")
            .and_then(Value::as_str)
            .is_some_and(|from| from == "scene");
        let now = now_iso();
        let id = format!("scene-{}", uuid::Uuid::new_v4());
        let scene = if from_scene {
            let source_id = args.get("sceneId").and_then(Value::as_str).unwrap_or("");
            let Some(source) = library.scenes.iter().find(|scene| scene.id == source_id) else {
                return AgentIntentOutcome::refused(copy::SCENE_MISSING);
            };
            let mut copy =
                crate::scenes::list::duplicated_scene(source, &library.scenes, &id, &now);
            copy.name = name.clone();
            copy
        } else {
            let Some(visual) = self.working_scene_visual() else {
                return AgentIntentOutcome::refused(copy::NOTHING_TO_SAVE);
            };
            let Some(template) = library
                .scenes
                .iter()
                .find(|scene| scene.id == library.on_stream_id)
                .or_else(|| library.scenes.first())
            else {
                return AgentIntentOutcome::refused(copy::NOTHING_TO_SAVE);
            };
            let saved = SavedScene {
                id: id.clone(),
                name: name.clone(),
                created_at: now.clone(),
                updated_at: now,
                visual,
                audio: None,
                cloud: None,
            };
            scene_from_saved(&saved, template)
        };
        if !self.insert_scenes(&[scene], None, &HashMap::new()).await {
            return AgentIntentOutcome::refused(copy::NOT_SAVED);
        }
        let position = self
            .snapshot()
            .scenes
            .library
            .map(|library| library.scenes.iter().position(|scene| scene.id == id))
            .unwrap_or(None)
            .map(|index| index + 1);
        AgentIntentOutcome::ok(
            format!("Made the scene {name}, at the end of the list."),
            json!({ "sceneId": id, "name": name, "position": position }),
        )
    }

    /// `edit_scene`: rename it, move it (1 is first; its key moves with
    /// it), or make an app scene follow the app in front.
    pub(super) async fn agent_edit_scene(self: &Arc<Self>, args: &Value) -> AgentIntentOutcome {
        let library = match self.agent_scene_library_ready() {
            Ok(library) => library,
            Err(sentence) => return AgentIntentOutcome::refused(sentence),
        };
        let id = args.get("sceneId").and_then(Value::as_str).unwrap_or("");
        if !library.scenes.iter().any(|scene| scene.id == id) {
            return AgentIntentOutcome::refused(copy::SCENE_MISSING);
        }
        let name = match scene_name(args) {
            Ok(name) => name,
            Err(sentence) => return AgentIntentOutcome::refused(sentence),
        };
        let position = args.get("position").and_then(Value::as_u64);
        let follow = args.get("followApp").and_then(Value::as_bool);
        let save_audio = args.get("saveAudio").and_then(Value::as_bool) == Some(true);
        if name.is_none() && position.is_none() && follow.is_none() && !save_audio {
            return AgentIntentOutcome::refused(copy::NOTHING_TO_CHANGE);
        }
        if let Some(name) = &name
            && library
                .scenes
                .iter()
                .any(|scene| scene.id != id && scene.name.eq_ignore_ascii_case(name))
        {
            return AgentIntentOutcome::refused(copy::name_taken(name));
        }
        // Review #3155 (9): everything is checked before anything is written,
        // and a move to the scene's own place is no move (`moved_scenes`
        // refuses it), so the call stays idempotent.
        let from_index = library.scenes.iter().position(|scene| scene.id == id);
        let move_to = position
            .map(|position| move_target(position, library.scenes.len()))
            .filter(|to_index| Some(*to_index) != from_index);
        if follow.is_some()
            && !self
                .snapshot()
                .scenes
                .scenes
                .iter()
                .any(|scene| scene.id == id && scene.app().is_some())
        {
            return AgentIntentOutcome::refused(copy::FOLLOW_ONLY_APPS);
        }
        if let Some(follow) = follow {
            let listed = self
                .snapshot()
                .scenes
                .scenes
                .into_iter()
                .find(|scene| scene.id == id);
            let Some(listed) = listed else {
                return AgentIntentOutcome::refused(copy::SCENE_MISSING);
            };
            if listed.app().is_none() {
                return AgentIntentOutcome::refused(copy::FOLLOW_ONLY_APPS);
            }
            let next = crate::scenes::list::scene_with_follow(&listed, follow, &now_iso());
            if !self.replace_listed_scene(&next).await {
                return AgentIntentOutcome::refused(copy::NOT_SAVED);
            }
        }
        if save_audio {
            // "Save audio with scene": the microphone and System audio as
            // they are now, kept with the scene (the ⋯ menu's own write).
            let snapshot = self.snapshot();
            let capture = &snapshot.settings.capture_doc;
            let working = crate::scenes::model::scene_audio(
                &capture["sources"],
                capture["audio"]["systemAudioEnabled"] == Value::Bool(true),
            );
            let Some(listed) = snapshot
                .scenes
                .scenes
                .iter()
                .find(|scene| scene.id == id)
                .cloned()
            else {
                return AgentIntentOutcome::refused(copy::SCENE_MISSING);
            };
            let next = crate::scenes::list::scene_with_audio(&listed, working, &now_iso());
            if !self.replace_listed_scene(&next).await {
                return AgentIntentOutcome::refused(copy::NOT_SAVED);
            }
        }
        if let Some(name) = &name
            && !self.rename_scene(id, name).await
        {
            return AgentIntentOutcome::refused(copy::NOT_SAVED);
        }
        if let Some(to_index) = move_to
            && !self.move_scene(id, to_index).await
        {
            return AgentIntentOutcome::refused(copy::NOT_SAVED);
        }
        let after = self.snapshot().scenes.library;
        let scene = after.as_ref().and_then(|library| {
            library
                .scenes
                .iter()
                .position(|scene| scene.id == id)
                .map(|index| (index + 1, library.scenes[index].name.clone()))
        });
        let (position, name) = scene.unwrap_or((0, String::new()));
        AgentIntentOutcome::ok(
            format!("The scene is {name}, number {position} in the list."),
            json!({ "sceneId": id, "name": name, "position": position }),
        )
    }

    /// `delete_scene` (always asks first, plan 266 D2): the Scenes section's
    /// Delete, with its own rule (D16): the last scene stays, and while
    /// recording or live the scene on stream can't go.
    pub(super) async fn agent_delete_scene(self: &Arc<Self>, args: &Value) -> AgentIntentOutcome {
        let library = match self.agent_scene_library_ready() {
            Ok(library) => library,
            Err(sentence) => return AgentIntentOutcome::refused(sentence),
        };
        let id = args.get("sceneId").and_then(Value::as_str).unwrap_or("");
        let Some(name) = library
            .scenes
            .iter()
            .find(|scene| scene.id == id)
            .map(|scene| scene.name.clone())
        else {
            return AgentIntentOutcome::refused(copy::SCENE_MISSING);
        };
        let session_active = self.session_owns_transport();
        let verdict = can_delete_scene(
            &library.scenes,
            id,
            &library.on_stream_id,
            session_active,
            self.scene_is_going_on(id),
        );
        if let DeleteRule::Refused(reason) = verdict {
            return AgentIntentOutcome::refused(reason.unwrap_or(copy::NOT_DELETED));
        }
        if !self.delete_scene(id).await {
            return AgentIntentOutcome::refused(copy::NOT_DELETED);
        }
        AgentIntentOutcome::ok(
            format!("Deleted the scene {name}."),
            json!({ "sceneId": id, "name": name }),
        )
    }

    /// `set_layout`: the scene on stream's layout preset, or the 16:9 / 9:16
    /// toggle, as the Scenes section's Layout and orientation do.
    pub(super) async fn agent_set_layout(self: &Arc<Self>, args: &Value) -> AgentIntentOutcome {
        let preset = args.get("preset").and_then(Value::as_str);
        let orientation = args.get("orientation").and_then(Value::as_str);
        let framing = args.get("screenFraming").and_then(Value::as_str);
        let animate = args.get("animateChanges").and_then(Value::as_bool);
        let vertical = args.get("vertical").and_then(Value::as_object);
        let vertical_preset = vertical
            .and_then(|vertical| vertical.get("preset"))
            .and_then(Value::as_str);
        let vertical_framing = vertical
            .and_then(|vertical| vertical.get("screenFraming"))
            .and_then(Value::as_str);
        if preset.is_none()
            && orientation.is_none()
            && framing.is_none()
            && animate.is_none()
            && vertical_preset.is_none()
            && vertical_framing.is_none()
        {
            return AgentIntentOutcome::refused(copy::LAYOUT_EMPTY);
        }
        if vertical_preset.is_some_and(|preset| !preset.starts_with("vertical-")) {
            return AgentIntentOutcome::refused(copy::VERTICAL_STREAM_PRESET);
        }
        if let (Some(preset), Some(orientation)) = (preset, orientation)
            && preset.starts_with("vertical-") != (orientation == "vertical")
        {
            return AgentIntentOutcome::refused(copy::LAYOUT_MISMATCH);
        }
        let mut said = Vec::new();
        if let Some(orientation) = orientation {
            let vertical = orientation == "vertical";
            if !self.switch_orientation(vertical).await {
                return AgentIntentOutcome::refused(self.scene_change_failure(copy::LAYOUT_FAILED));
            }
            said.push(if vertical {
                "The picture is vertical (9:16)."
            } else {
                "The picture is horizontal (16:9)."
            });
        }
        if let Some(preset) = preset {
            if !self.apply_layout_preset(preset).await {
                return AgentIntentOutcome::refused(self.scene_change_failure(copy::LAYOUT_FAILED));
            }
            said.push("The layout changed.");
        }
        if let Some(framing) = framing {
            // Fill or Fit for the picture's orientation now, as the Scenes
            // section's Framing does.
            let vertical_now = crate::studio::capture_config::layout_preset_is_vertical(
                self.snapshot().settings.capture_doc["layout"]["layoutPreset"]
                    .as_str()
                    .unwrap_or("screen-camera"),
            );
            let mut patch = serde_json::Map::new();
            patch.insert(
                if vertical_now {
                    "verticalScreenFraming".into()
                } else {
                    "horizontalScreenFraming".into()
                },
                json!(framing),
            );
            if !self.apply_camera_preset(patch, false).await {
                return AgentIntentOutcome::refused(self.scene_change_failure(copy::LAYOUT_FAILED));
            }
            said.push(if framing == "fit" {
                "The screen fits the picture."
            } else {
                "The screen fills the picture."
            });
        }
        if let Some(on) = animate {
            if self.set_animate_scene_changes(on).await.is_err() {
                return AgentIntentOutcome::refused(self.scene_change_failure(copy::LAYOUT_FAILED));
            }
            said.push(if on {
                "Scene changes animate."
            } else {
                "Scene changes cut straight."
            });
        }
        for (key, value) in [
            ("layoutPreset", vertical_preset),
            ("verticalScreenFraming", vertical_framing),
        ] {
            let Some(value) = value else {
                continue;
            };
            let mut patch = serde_json::Map::new();
            patch.insert(key.into(), json!(value));
            if !self.edit_vertical_stream_layout(patch).await {
                return AgentIntentOutcome::refused(copy::VERTICAL_STREAM_FAILED);
            }
            said.push("The vertical stream's layout is saved.");
        }
        let mut result = json!({});
        if let Some(framing) = framing {
            result["screenFraming"] = json!(framing);
        }
        if let Some(on) = animate {
            result["animateChanges"] = json!(on);
        }
        if vertical.is_some() {
            result["vertical"] =
                json!({ "preset": vertical_preset, "screenFraming": vertical_framing });
        }
        if let Some(preset) = preset {
            result["preset"] = json!(preset);
        }
        if let Some(orientation) = orientation {
            result["orientation"] = json!(orientation);
        }
        AgentIntentOutcome::ok(said.join(" "), result)
    }
}

/// `edit_scene`'s 1-based `position` as the list index it moves to.
fn move_target(position: u64, count: usize) -> usize {
    let last = count.saturating_sub(1);
    (usize::try_from(position.max(1)).unwrap_or(usize::MAX) - 1).min(last)
}

#[cfg(test)]
mod tests {

    /// Review #3155 (9): a position past the end is the last place; a
    /// position is 1-based.
    #[test]
    fn a_position_is_the_list_index_it_moves_to() {
        assert_eq!(super::move_target(1, 3), 0);
        assert_eq!(super::move_target(3, 3), 2);
        assert_eq!(super::move_target(9, 3), 2);
        assert_eq!(super::move_target(0, 3), 0);
    }

    use super::*;

    #[test]
    fn a_scene_name_is_trimmed_collapsed_and_capped() {
        assert_eq!(
            scene_name(&json!({ "name": "  Just   chatting " })),
            Ok(Some("Just chatting".to_string()))
        );
        assert_eq!(scene_name(&json!({})), Ok(None));
        assert_eq!(
            scene_name(&json!({ "name": "   " })),
            Err(copy::NAME_MISSING)
        );
        assert_eq!(
            scene_name(&json!({ "name": "x".repeat(41) })),
            Err(copy::NAME_TOO_LONG)
        );
        assert_eq!(
            copy::name_taken("Coding"),
            "There's already a scene called Coding. Pick another name."
        );
    }
}
