//! Plan 266 M3: an agent manages banners, takeovers, sounds and live
//! backgrounds, and a recording's markers. Each calls the same Rust
//! functions the asset pages' RPCs call (`banners::import_banner`,
//! `Database::import_screen_image`, `sound_store::import_sound`,
//! the rename, update and delete functions,
//! `session_markers::dispatch`) and answers from an allowlist. Paths are
//! the agent's, full paths on this computer (D11); Videorc's own asset
//! folders never appear in an answer.

use serde_json::{Value, json};

use crate::agent_call::{ToolOutcome, codes};
use crate::agent_registry::AgentIdentity;
use crate::state::AppState;

pub mod copy {
    pub const RELATIVE: &str = "Give the file's full path on this computer.";
    pub const NO_FILE: &str = "There's no file at that path.";
    pub const HTML_NOT_HERE: &str = "An HTML banner comes from a folder the streamer picks in Videorc; an agent can import images only.";
    pub const IMPORT_FAILED: &str = "Videorc couldn't import that file.";
    pub const BACKGROUND_HERE: &str = "Import background pictures on Videorc's Images page: each goes into one of its slots. Live backgrounds are set with set_background.";
    pub const NOT_FOUND: &str = "There's no such asset. Call list_assets for the ids.";
    pub const NOTHING_TO_CHANGE: &str =
        "Say what to change: name, position, or the kind's own settings.";
    pub const SAVE_FAILED: &str = "Videorc couldn't save that change.";
    pub const DELETE_FAILED: &str = "Videorc couldn't delete that.";
    pub const SHOWING_BANNER: &str =
        "That banner is showing in the recording or stream. Hide it first, then delete it.";
    pub const MARKER_MISSING: &str =
        "There's no such marker. Call get_recording for the take's markers.";
    pub const MARKER_TITLE: &str = "Say the marker's new title, or delete: true.";
}

fn text<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
}

fn file_path(args: &Value) -> Result<std::path::PathBuf, &'static str> {
    let path = std::path::PathBuf::from(text(args, "path").unwrap_or_default());
    if !path.is_absolute() {
        return Err(copy::RELATIVE);
    }
    if !std::fs::metadata(&path).is_ok_and(|metadata| metadata.is_file()) {
        return Err(copy::NO_FILE);
    }
    Ok(path)
}

fn sound_projection(sound: &videorc_protocol::Sound) -> Value {
    json!({
        "id": sound.id,
        "name": sound.name,
        "mode": sound.mode,
        "volumeDb": sound.volume_db,
    })
}

fn takeover_projection(screen: &videorc_protocol::StreamScreen) -> Value {
    json!({ "id": screen.id, "name": screen.name })
}

/// `import_asset`: an image as a banner or takeover, or an audio file as a
/// sound. It stays hidden or silent until used.
pub async fn import_asset(state: &AppState, _agent: &AgentIdentity, args: Value) -> ToolOutcome {
    if args.get("html").and_then(Value::as_bool) == Some(true) {
        return ToolOutcome::refused_with(codes::NEEDS_STREAMER, copy::HTML_NOT_HERE);
    }
    if args.get("kind").and_then(Value::as_str) == Some("background") {
        return ToolOutcome::refused_with(codes::NEEDS_STREAMER, copy::BACKGROUND_HERE);
    }
    let path = match file_path(&args) {
        Ok(path) => path,
        Err(sentence) => return ToolOutcome::refused_with(codes::NOT_FOUND, sentence),
    };
    let name = text(&args, "name").map(str::to_string);
    match args.get("kind").and_then(Value::as_str).unwrap_or_default() {
        "banner" => crate::agent_call::import_banner_image(state, path, name.as_deref()).await,
        "takeover" => {
            let database = state.database.clone();
            let ffmpeg = crate::ffmpeg::resolve_ffmpeg_path_ref(None);
            let source = path.to_string_lossy().to_string();
            let imported =
                tokio::task::spawn_blocking(move || database.import_screen_image(&source, &ffmpeg))
                    .await
                    .unwrap_or_else(|error| Err(anyhow::anyhow!("worker: {error}")));
            let Ok(mut screen) = imported else {
                return ToolOutcome::refused(copy::IMPORT_FAILED);
            };
            if let Some(name) = &name
                && let Ok(renamed) = state.database.rename_stream_screen(&screen.id, name)
            {
                screen = renamed;
            }
            let _ = crate::publish_stream_screen_list(state);
            ToolOutcome::ok(
                format!(
                    "Imported {} as a takeover. It covers the picture only when shown.",
                    screen.name
                ),
                Some(json!({ "kind": "takeover", "asset": takeover_projection(&screen) })),
            )
        }
        "sound" => {
            let database = state.database.clone();
            let ffmpeg = crate::ffmpeg::resolve_ffmpeg_path(None);
            let imported = tokio::task::spawn_blocking(move || {
                crate::sound_store::import_sound(&database, &path, None, &ffmpeg)
            })
            .await
            .unwrap_or_else(|error| Err(anyhow::anyhow!("worker: {error}")));
            let Ok(mut sound) = imported else {
                return ToolOutcome::refused(copy::IMPORT_FAILED);
            };
            if let Some(name) = &name {
                let params = videorc_protocol::UpdateSoundParams {
                    id: sound.id.clone(),
                    name: Some(name.clone()),
                    ..Default::default()
                };
                if let Ok(update) = crate::sound_store::SoundUpdate::from_params(&params)
                    && let Ok(renamed) = state.database.update_sound(&sound.id, update)
                {
                    sound = renamed;
                }
            }
            let _ = crate::sound_store::on_sounds_changed(state);
            ToolOutcome::ok(
                format!("Imported {} as a sound.", sound.name),
                Some(json!({ "kind": "sound", "asset": sound_projection(&sound) })),
            )
        }
        // Plan 266 M3 call: a background picture goes into one of the
        // Images page's slots, the streamer's choice, and lives in the GPUI
        // app's registry (D4); the backend never imports one for an agent.
        "background" => ToolOutcome::refused_with(codes::NEEDS_STREAMER, copy::BACKGROUND_HERE),
        _ => ToolOutcome::refused_with(codes::INVALID, copy::NOT_FOUND),
    }
}

/// `edit_asset`: rename, reorder, and each kind's own settings (a banner's
/// hide-after and repeat, a sound's mode and volume).
pub async fn edit_asset(state: &AppState, _agent: &AgentIdentity, args: Value) -> ToolOutcome {
    let id = text(&args, "id").unwrap_or_default().to_string();
    let name = text(&args, "name").map(str::to_string);
    let position = args.get("position").and_then(Value::as_u64);
    match args.get("kind").and_then(Value::as_str).unwrap_or_default() {
        "sound" => {
            let mode = args
                .pointer("/sound/mode")
                .and_then(|mode| serde_json::from_value(mode.clone()).ok());
            let volume_db = args
                .pointer("/sound/volumeDb")
                .and_then(Value::as_i64)
                .map(|volume| volume as i32);
            if name.is_none() && mode.is_none() && volume_db.is_none() && position.is_none() {
                return ToolOutcome::refused_with(codes::INVALID, copy::NOTHING_TO_CHANGE);
            }
            let board = match state.database.soundboard_state().map(|board| board.sounds) {
                Ok(sounds) => sounds,
                Err(_) => return ToolOutcome::failed(copy::SAVE_FAILED),
            };
            if !board.iter().any(|sound| sound.id == id) {
                return ToolOutcome::refused_with(codes::NOT_FOUND, copy::NOT_FOUND);
            }
            let params = videorc_protocol::UpdateSoundParams {
                id: id.clone(),
                name,
                volume_db,
                mode,
                hotkey: None,
            };
            let update = match crate::sound_store::SoundUpdate::from_params(&params) {
                Ok(update) => update,
                Err(error) => return ToolOutcome::refused_with(codes::INVALID, error.to_string()),
            };
            let Ok(mut sound) = state.database.update_sound(&id, update) else {
                return ToolOutcome::failed(copy::SAVE_FAILED);
            };
            if let Some(position) = position {
                let mut ids: Vec<String> = board.iter().map(|sound| sound.id.clone()).collect();
                move_id(&mut ids, &id, position);
                let _ = state.database.reorder_sounds(&ids);
            }
            if let Ok(sounds) = state.database.soundboard_state().map(|board| board.sounds)
                && let Some(updated) = sounds.into_iter().find(|sound| sound.id == id)
            {
                sound = updated;
            }
            let _ = crate::sound_store::on_sounds_changed(state);
            ToolOutcome::ok(
                format!("{} is saved.", sound.name),
                Some(json!({ "kind": "sound", "asset": sound_projection(&sound) })),
            )
        }
        "takeover" => {
            if name.is_none() && position.is_none() {
                return ToolOutcome::refused_with(codes::INVALID, copy::NOTHING_TO_CHANGE);
            }
            let Ok(screens) = state.database.list_stream_screens() else {
                return ToolOutcome::failed(copy::SAVE_FAILED);
            };
            let Some(mut screen) = screens.iter().find(|screen| screen.id == id).cloned() else {
                return ToolOutcome::refused_with(codes::NOT_FOUND, copy::NOT_FOUND);
            };
            if let Some(name) = &name {
                match state.database.rename_stream_screen(&id, name) {
                    Ok(renamed) => screen = renamed,
                    Err(error) => {
                        return ToolOutcome::refused_with(codes::INVALID, error.to_string());
                    }
                }
            }
            if let Some(position) = position {
                let mut ids: Vec<String> = screens.iter().map(|screen| screen.id.clone()).collect();
                move_id(&mut ids, &id, position);
                let _ = state.database.reorder_stream_screens(&ids);
            }
            let _ = crate::publish_stream_screen_list(state);
            // `screens.rename`'s own event: the takeover on air shows its new
            // name in the Studio.
            if name.is_some()
                && let Ok(Some(active)) = state.database.active_stream_screen()
                && active.id == screen.id
            {
                state.emit_event("screens.active.changed", active);
            }
            ToolOutcome::ok(
                format!("{} is saved.", screen.name),
                Some(json!({ "kind": "takeover", "asset": takeover_projection(&screen) })),
            )
        }
        "banner" => {
            let hide_after = args
                .pointer("/banner/hideAfterSeconds")
                .and_then(Value::as_u64);
            let repeat = args
                .pointer("/banner/repeatEveryMinutes")
                .and_then(Value::as_u64);
            if name.is_none() && hide_after.is_none() && repeat.is_none() && position.is_none() {
                return ToolOutcome::refused_with(codes::INVALID, copy::NOTHING_TO_CHANGE);
            }
            let Ok(banners) = state.database.list_banners() else {
                return ToolOutcome::failed(copy::SAVE_FAILED);
            };
            if !banners.iter().any(|banner| banner.id == id) {
                return ToolOutcome::refused_with(codes::NOT_FOUND, copy::NOT_FOUND);
            }
            let params = videorc_protocol::UpdateBannerParams {
                id: id.clone(),
                name,
                horizontal: None,
                vertical: None,
                show_on_stream: None,
                show_in_recording: None,
                opacity: None,
                hide_after_sec: hide_after.map(|seconds| seconds as u32),
                repeat_every_min: repeat.map(|minutes| minutes as u32),
            };
            let update = match crate::banners::BannerUpdate::from_params(&params) {
                Ok(update) => update,
                Err(error) => return ToolOutcome::refused_with(codes::INVALID, error.to_string()),
            };
            let Ok(banner) = state.database.update_banner(&id, update) else {
                return ToolOutcome::failed(copy::SAVE_FAILED);
            };
            if let Some(position) = position {
                let mut ids: Vec<String> = banners.iter().map(|banner| banner.id.clone()).collect();
                move_id(&mut ids, &id, position);
                let _ = state.database.reorder_banners(&ids);
            }
            let _ = crate::banners::on_banners_changed(state).await;
            ToolOutcome::ok(
                format!("{} is saved.", banner.name),
                Some(
                    json!({ "kind": "banner", "asset": crate::agent_call::banner_projection(&banner) }),
                ),
            )
        }
        _ => ToolOutcome::refused_with(codes::INVALID, copy::NOT_FOUND),
    }
}

/// `ids` with `id` moved to `position` (1 is first).
fn move_id(ids: &mut Vec<String>, id: &str, position: u64) {
    let Some(from) = ids.iter().position(|item| item == id) else {
        return;
    };
    let item = ids.remove(from);
    let to = (position.max(1) as usize - 1).min(ids.len());
    ids.insert(to, item);
}

/// `delete_asset` (always asks first): a banner, takeover or sound, with
/// the pages' own rules (a showing banner can't go while a session runs).
pub async fn delete_asset(state: &AppState, _agent: &AgentIdentity, args: Value) -> ToolOutcome {
    let id = text(&args, "id").unwrap_or_default().to_string();
    match args.get("kind").and_then(Value::as_str).unwrap_or_default() {
        "banner" => {
            let Ok(banners) = state.database.list_banners() else {
                return ToolOutcome::failed(copy::DELETE_FAILED);
            };
            let Some(name) = banners
                .iter()
                .find(|banner| banner.id == id)
                .map(|banner| banner.name.clone())
            else {
                return ToolOutcome::refused_with(codes::NOT_FOUND, copy::NOT_FOUND);
            };
            let session_active = state.recording.lock().await.is_some();
            if crate::banners::delete_banner(&state.database, &id, session_active).is_err() {
                return ToolOutcome::refused_with(codes::BUSY, copy::SHOWING_BANNER);
            }
            let _ = crate::banners::on_banners_changed(state).await;
            deleted("banner", &id, &name)
        }
        "takeover" => {
            let Ok(screens) = state.database.list_stream_screens() else {
                return ToolOutcome::failed(copy::DELETE_FAILED);
            };
            let Some(name) = screens
                .iter()
                .find(|screen| screen.id == id)
                .map(|screen| screen.name.clone())
            else {
                return ToolOutcome::refused_with(codes::NOT_FOUND, copy::NOT_FOUND);
            };
            if crate::delete_stream_screen_transition(state, &id)
                .await
                .is_err()
            {
                return ToolOutcome::failed(copy::DELETE_FAILED);
            }
            let _ = crate::publish_stream_screen_list(state);
            if let Ok(active) = state.database.active_stream_screen() {
                state.emit_event("screens.active.changed", active);
            }
            deleted("takeover", &id, &name)
        }
        "sound" => {
            let Ok(sounds) = state.database.soundboard_state().map(|board| board.sounds) else {
                return ToolOutcome::failed(copy::DELETE_FAILED);
            };
            let Some(name) = sounds
                .iter()
                .find(|sound| sound.id == id)
                .map(|sound| sound.name.clone())
            else {
                return ToolOutcome::refused_with(codes::NOT_FOUND, copy::NOT_FOUND);
            };
            state.soundboard.evict(state, &id);
            if crate::sound_store::delete_sound(&state.database, &id).is_err() {
                return ToolOutcome::failed(copy::DELETE_FAILED);
            }
            let _ = crate::sound_store::on_sounds_changed(state);
            deleted("sound", &id, &name)
        }
        _ => ToolOutcome::refused_with(codes::INVALID, copy::NOT_FOUND),
    }
}

fn deleted(kind: &str, id: &str, name: &str) -> ToolOutcome {
    ToolOutcome::ok(
        format!("Deleted {name}."),
        Some(json!({ "kind": kind, "id": id, "name": name })),
    )
}

/// `edit_marker`: a recording's marker renamed, or deleted (that asks
/// first: plan 266 R4).
pub async fn edit_marker(state: &AppState, _agent: &AgentIdentity, args: Value) -> ToolOutcome {
    let session_id = text(&args, "recordingId").unwrap_or_default();
    let marker_id = text(&args, "markerId").unwrap_or_default();
    let delete = args.get("delete").and_then(Value::as_bool) == Some(true);
    let (method, params) = if delete {
        (
            "session.marker.delete",
            json!({ "sessionId": session_id, "markerId": marker_id }),
        )
    } else {
        let Some(title) = text(&args, "title") else {
            return ToolOutcome::refused_with(codes::INVALID, copy::MARKER_TITLE);
        };
        (
            "session.marker.rename",
            json!({ "sessionId": session_id, "markerId": marker_id, "label": title }),
        )
    };
    match crate::session_markers::dispatch(state, method, params).await {
        Ok(_) if delete => ToolOutcome::ok(
            "Deleted the marker.",
            Some(json!({ "markerId": marker_id, "deleted": true })),
        ),
        Ok(marker) => ToolOutcome::ok(
            "The marker is renamed.",
            Some(json!({
                "markerId": marker_id,
                "title": marker.get("label").cloned().unwrap_or(Value::Null),
            })),
        ),
        Err(_) => ToolOutcome::refused_with(codes::NOT_FOUND, copy::MARKER_MISSING),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent_mcp::test_support::{connect_agent, test_state};

    #[test]
    fn move_id_puts_an_item_at_its_one_based_position() {
        let mut ids: Vec<String> = ["a", "b", "c"].iter().map(|id| id.to_string()).collect();
        move_id(&mut ids, "c", 1);
        assert_eq!(ids, ["c", "a", "b"]);
        move_id(&mut ids, "c", 99);
        assert_eq!(ids, ["a", "b", "c"]);
        move_id(&mut ids, "nope", 1);
        assert_eq!(ids, ["a", "b", "c"]);
    }

    #[tokio::test]
    async fn the_asset_tools_refuse_in_words() {
        let state = test_state();
        let (agent, _) = connect_agent(&state, "Cursor");
        let outcome = import_asset(
            &state,
            &agent,
            json!({ "kind": "sound", "path": "relative.wav" }),
        )
        .await;
        assert_eq!(outcome.text, copy::RELATIVE);
        // An absolute path on every platform: `/no/such` is not absolute on Windows.
        let missing = std::env::temp_dir().join("videorc-no-such-asset-file.png");
        let outcome = import_asset(
            &state,
            &agent,
            json!({ "kind": "takeover", "path": missing.to_str().unwrap() }),
        )
        .await;
        assert_eq!(outcome.text, copy::NO_FILE);
        let outcome = import_asset(
            &state,
            &agent,
            json!({ "kind": "banner", "html": true, "path": "/x" }),
        )
        .await;
        assert_eq!(outcome.code, Some(codes::NEEDS_STREAMER));
        for kind in ["banner", "takeover", "sound"] {
            let outcome = delete_asset(&state, &agent, json!({ "kind": kind, "id": "nope" })).await;
            assert_eq!(outcome.text, copy::NOT_FOUND, "{kind}");
            let outcome = edit_asset(
                &state,
                &agent,
                json!({ "kind": kind, "id": "nope", "name": "x" }),
            )
            .await;
            assert_eq!(outcome.text, copy::NOT_FOUND, "{kind}");
        }
        let outcome = edit_asset(&state, &agent, json!({ "kind": "sound", "id": "nope" })).await;
        assert_eq!(outcome.text, copy::NOTHING_TO_CHANGE);
        let outcome = edit_marker(
            &state,
            &agent,
            json!({ "recordingId": "s", "markerId": "m" }),
        )
        .await;
        assert_eq!(outcome.text, copy::MARKER_TITLE);
        let outcome = edit_marker(
            &state,
            &agent,
            json!({ "recordingId": "s", "markerId": "m", "title": "Intro" }),
        )
        .await;
        assert_eq!(outcome.text, copy::MARKER_MISSING);
    }
}
