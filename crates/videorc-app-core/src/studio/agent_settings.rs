//! `get_settings` and `update_settings` (plan 209 S14, D16; Electron's
//! `lib/studio-actions/settings.ts`): the curated settings an agent may read
//! and change, and nothing else.

use serde_json::{Value, json};
use videorc_protocol::{
    VideoPreset, VideoSettings, VirtualCameraPlatformStep, VirtualCameraStatus,
};

use super::agent::AgentIntentOutcome;
use super::capture_config;
use super::settings::{SettingWrite, keys};
use super::virtual_camera::{camera_copy, camera_hidden};
use super::{Studio, StudioBackend, StudioSnapshot};
use crate::account::entitlements::{ProfileKind, video_profile_entitlement_gate};
use crate::captions;

/// D16: every name `update_settings` takes. Matches `protocol-fixtures/agent-tools.json`.
pub const CURATED_SETTINGS: [&str; 15] = [
    "resolution",
    "frameRate",
    "keepOriginalRecording",
    "recordingFolder",
    "separateSourceRecordings",
    "clips",
    "captionsLanguage",
    "chatInStudio",
    "theme",
    "videorcCamera",
    // Plan 266 M6 (GPUI only).
    "saveRecording",
    "openStreamManagerOnLive",
    "captionsOutputs",
    "captionsStyle",
    "captionsTextSize",
];

const THEMES: [&str; 3] = ["light", "dark", "system"];
const FRAME_RATE_MIN: u32 = 24;
const FRAME_RATE_MAX: u32 = 60;

pub mod copy {
    pub const UNAVAILABLE: &str = "Settings aren't available in this Studio.";
    pub const EMPTY: &str = "Say which settings to change.";
    pub const SESSION_LOCK_REASON: &str =
        "Locked while you're recording or live. Changes apply the next time you record or go live.";
    pub const RECORD_OFF: &str = "Turn on Save a local recording in Videorc → Output first: the size and rate are the recording file’s.";
    pub const FOLDER_PICKER: &str = "Only \"default\" is accepted: choose another recordings folder in Videorc → Output → Choose….";
    /// The Output row's own words, as the renderer's agent refuses
    /// (`separateSourceRecordingsIneligibilityCopy('unsupported-platform')`).
    pub const SEPARATE_SOURCES_UNSUPPORTED: &str =
        crate::studio::output_quality::SEPARATE_SOURCE_UNSUPPORTED;

    /// A refused Videorc Camera switch in plain words: never the backend's
    /// raw text (a storage error, a method name or a code).
    pub fn virtual_camera_failed(error: &crate::client::RpcError) -> String {
        let copy = crate::user_error::user_error_message(
            crate::user_error::Failure::Rpc(error),
            Some(crate::user_error::UserErrorContext {
                action: "change",
                object: "Videorc Camera",
            }),
        );
        format!("{}. {}", copy.title, copy.description)
    }

    pub fn not_curated(name: &str) -> String {
        format!(
            "\"{name}\" isn't a setting agents can change. get_settings lists the ones they can."
        )
    }
}

fn current_platform() -> &'static str {
    if cfg!(target_os = "macos") {
        "darwin"
    } else if cfg!(target_os = "windows") {
        "win32"
    } else {
        "linux"
    }
}

/// `resolutionOptionsForOrientation`: the names an agent may ask for, at the
/// orientation of the scene on stream. The rate is `pickRecordingResolution`'s.
fn resolution_options(vertical: bool) -> [(&'static str, u32, u32); 4] {
    if vertical {
        [
            ("720p", 720, 1280),
            ("1080p", 1080, 1920),
            ("1440p", 1440, 2560),
            ("4K", 2160, 3840),
        ]
    } else {
        [
            ("720p", 1280, 720),
            ("1080p", 1920, 1080),
            ("1440p", 2560, 1440),
            ("4K", 3840, 2160),
        ]
    }
}

fn resolution_label(video: &VideoSettings, vertical: bool) -> String {
    resolution_options(vertical)
        .iter()
        .find(|(_, w, h)| *w == video.width && *h == video.height)
        .map(|(label, ..)| (*label).to_string())
        .unwrap_or_else(|| format!("{}x{}", video.width, video.height))
}

fn is_vertical(snapshot: &StudioSnapshot) -> bool {
    snapshot
        .settings
        .capture_doc
        .get("layout")
        .and_then(|l| l.get("layoutPreset"))
        .and_then(Value::as_str)
        .is_some_and(capture_config::layout_preset_is_vertical)
}

pub fn curated_settings_json(
    snapshot: &StudioSnapshot,
    virtual_camera: Option<&VirtualCameraStatus>,
) -> Value {
    let vertical = is_vertical(snapshot);
    let video = &snapshot.settings.capture.video;
    // The folder this app records into, by its name (never a path); a
    // folder Electron chose that never came over is the default here.
    let folder = snapshot.recordings_folder.folder.as_ref().map(|folder| {
        let name = folder.display_name.trim();
        if name.is_empty() {
            crate::studio::recordings_folder::copy::CHOSEN_FOLDER.to_string()
        } else {
            name.to_string()
        }
    });
    let theme = snapshot
        .settings
        .theme
        .as_deref()
        .filter(|t| THEMES.contains(t))
        .unwrap_or("system");
    let separate_supported =
        crate::studio::output_quality::separate_source_supported(current_platform());
    let separate_enabled = snapshot
        .settings
        .capture_doc
        .get("separateSourceRecordings")
        .and_then(|s| s.get("enabled"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let videorc_camera =
        virtual_camera.is_some_and(|status| status.on && !camera_hidden(Some(status)));
    json!({
        "resolution": resolution_label(video, vertical),
        "frameRate": video.fps,
        "keepOriginalRecording": snapshot.settings.studio.keep_original_recording(),
        "recordingFolder": folder.as_deref().unwrap_or("default"),
        "separateSourceRecordings": separate_supported && separate_enabled,
        "clips": snapshot.settings.capture.replay_buffer.enabled,
        "captionsLanguage": snapshot.settings.capture.captions.language,
        "chatInStudio": snapshot.settings.studio.studio_chat(),
        "theme": theme,
        "videorcCamera": videorc_camera,
        "saveRecording": snapshot.settings.capture.record_enabled,
        "captionsOutputs": snapshot.settings.capture_doc["captions"]["burnTarget"].as_str().unwrap_or("stream"),
        "captionsStyle": snapshot.settings.capture_doc["captions"]["styleId"].as_str().unwrap_or("classic"),
        "captionsTextSize": snapshot.settings.capture_doc["captions"]["textSize"].as_str().unwrap_or("m"),
        "openStreamManagerOnLive": snapshot.settings.studio.open_stream_manager_on_live(),
    })
}

pub fn virtual_camera_setting_refusal(
    status: Option<&VirtualCameraStatus>,
    connected: bool,
    os: &str,
    on: bool,
) -> Option<String> {
    if !connected {
        return Some(crate::studio::virtual_camera::OFFLINE_LOCK.to_string());
    }
    let Some(status) = status else {
        return Some(camera_copy::NOT_IN_THIS_STUDIO.to_string());
    };
    if camera_hidden(Some(status)) {
        return Some(camera_copy::UNSUPPORTED.to_string());
    }
    if !status.available {
        if status.platform_step == Some(VirtualCameraPlatformStep::Failed)
            && let Some(msg) = status.message.as_deref().filter(|m| !m.trim().is_empty())
        {
            return Some(msg.to_string());
        }
        return Some(camera_copy::cant_run(crate::format::device_noun(os)));
    }
    if on && status.platform_step == Some(VirtualCameraPlatformStep::NeedsReboot) {
        return Some(camera_copy::needs_restart(crate::format::device_noun(os)));
    }
    None
}

impl<B: StudioBackend> Studio<B> {
    async fn read_virtual_camera_status(&self) -> Option<VirtualCameraStatus> {
        let value = self
            .backend
            .virtual_camera_request("virtualCamera.status", Value::Null)
            .await
            .ok()?;
        serde_json::from_value(value).ok()
    }

    pub(super) async fn agent_get_settings(&self) -> AgentIntentOutcome {
        if !self.is_connected() {
            return AgentIntentOutcome::refused(copy::UNAVAILABLE);
        }
        let snapshot = self.snapshot();
        let vcam = self.read_virtual_camera_status().await;
        let mut settings = curated_settings_json(&snapshot, vcam.as_ref());
        // Plan 266 M8 (read only): the password managers that hide the
        // screen (an agent may read the list, never weaken it), and the
        // bell's notifications.
        let privacy = &snapshot.settings.families.privacy;
        let removed: Vec<String> = privacy
            .removed_password_manager_bundle_ids
            .iter()
            .map(|id| id.to_lowercase())
            .collect();
        let mut managers: Vec<String> = super::families::BUILT_IN_PASSWORD_MANAGERS
            .iter()
            .filter(|(_, ids)| !ids.iter().any(|id| removed.contains(&id.to_lowercase())))
            .map(|(name, _)| name.to_string())
            .collect();
        managers.extend(
            privacy
                .added_password_managers
                .iter()
                .map(|added| added.name.clone()),
        );
        settings["passwordManagers"] = json!({
            "hideScreen": privacy.hide_for_password_managers,
            "apps": managers,
        });
        let (ok, message) = self.agent_notification_list().await;
        if ok
            && let Some(list) = message
                .as_deref()
                .and_then(|text| serde_json::from_str::<Value>(text).ok())
        {
            settings["notifications"] = list;
        }
        AgentIntentOutcome::ok("The settings agents can change, as they stand.", settings)
    }

    pub(super) async fn agent_update_settings(&self, args: &Value) -> AgentIntentOutcome {
        if !self.is_connected() {
            return AgentIntentOutcome::refused(copy::UNAVAILABLE);
        }
        let Some(map) = args.as_object() else {
            return AgentIntentOutcome::refused(copy::EMPTY);
        };
        if map.is_empty() {
            return AgentIntentOutcome::refused(copy::EMPTY);
        }
        for name in map.keys() {
            if !CURATED_SETTINGS.contains(&name.as_str()) {
                return AgentIntentOutcome::refused(copy::not_curated(name));
            }
        }

        let snapshot = self.snapshot();
        let session_active = self.session_owns_transport();
        let vertical = is_vertical(&snapshot);
        let os = current_platform();
        let mut said: Vec<String> = Vec::new();

        // Validate everything first so a refusal changes nothing.
        // Output's size and rate, as the Output page writes them: always
        // `preset: custom` (a preset's name no longer describes the file, and
        // the backend refuses a start whose preset and size disagree).
        let mut video_patch: Option<Value> = None;
        if map.contains_key("resolution") || map.contains_key("frameRate") {
            if session_active {
                return AgentIntentOutcome::refused(copy::SESSION_LOCK_REASON);
            }
            if !snapshot.settings.capture.record_enabled {
                return AgentIntentOutcome::refused(copy::RECORD_OFF);
            }
            let mut video = snapshot.settings.capture.video.clone();
            if let Some(res_val) = map.get("resolution") {
                let Some(label) = res_val.as_str() else {
                    return AgentIntentOutcome::refused(
                        "resolution must be 720p, 1080p, 1440p or 4K.",
                    );
                };
                let Some((_, w, h)) = resolution_options(vertical)
                    .into_iter()
                    .find(|(candidate, ..)| *candidate == label)
                else {
                    return AgentIntentOutcome::refused(
                        "resolution must be 720p, 1080p, 1440p or 4K.",
                    );
                };
                let picked = capture_config::pick_recording_resolution(&video, w, h);
                video.width = w;
                video.height = h;
                video.bitrate_kbps = picked["bitrateKbps"]
                    .as_u64()
                    .and_then(|kbps| u32::try_from(kbps).ok())
                    .unwrap_or(video.bitrate_kbps);
                said.push(format!("Resolution {label}."));
            }
            if let Some(fps_val) = map.get("frameRate") {
                let valid_fps = fps_val
                    .as_u64()
                    .filter(|&v| v >= u64::from(FRAME_RATE_MIN) && v <= u64::from(FRAME_RATE_MAX))
                    .and_then(|v| u32::try_from(v).ok());
                let Some(fps) = valid_fps else {
                    return AgentIntentOutcome::refused(format!(
                        "frameRate must be a whole number from {FRAME_RATE_MIN} to {FRAME_RATE_MAX}."
                    ));
                };
                video.fps = fps;
                said.push(format!("{fps} fps."));
            }
            let gate = video_profile_entitlement_gate(
                snapshot.entitlements.as_ref(),
                ProfileKind::Recording,
                &video,
            );
            if !gate.allowed() {
                return AgentIntentOutcome::refused(
                    gate.reason()
                        .unwrap_or("This recording profile requires Videorc Premium.")
                        .to_string(),
                );
            }
            video.preset = VideoPreset::Custom;
            video_patch = Some(json!({
                "preset": "custom",
                "width": video.width,
                "height": video.height,
                "fps": video.fps,
                "bitrateKbps": video.bitrate_kbps,
            }));
        }

        let mut separate_patch: Option<bool> = None;
        if let Some(val) = map.get("separateSourceRecordings") {
            let Some(on) = val.as_bool() else {
                return AgentIntentOutcome::refused(
                    "separateSourceRecordings must be true or false.",
                );
            };
            if on && !crate::studio::output_quality::separate_source_supported(os) {
                return AgentIntentOutcome::refused(copy::SEPARATE_SOURCES_UNSUPPORTED);
            }
            if session_active {
                return AgentIntentOutcome::refused(copy::SESSION_LOCK_REASON);
            }
            if !snapshot.settings.capture.record_enabled {
                return AgentIntentOutcome::refused(copy::RECORD_OFF);
            }
            separate_patch = Some(on);
            said.push(
                if on {
                    "Separate source recordings on."
                } else {
                    "Separate source recordings off."
                }
                .to_string(),
            );
        }

        let mut captions_lang_patch: Option<&'static str> = None;
        if let Some(val) = map.get("captionsLanguage") {
            let found = val.as_str().and_then(|id| {
                captions::LANGUAGES
                    .iter()
                    .find(|(lang_id, _)| *lang_id == id)
            });
            let Some(&(id, label)) = found else {
                let ids = captions::LANGUAGES
                    .iter()
                    .map(|(id, _)| *id)
                    .collect::<Vec<_>>()
                    .join(", ");
                return AgentIntentOutcome::refused(format!(
                    "captionsLanguage must be one of {ids}."
                ));
            };
            if session_active {
                return AgentIntentOutcome::refused(copy::SESSION_LOCK_REASON);
            }
            captions_lang_patch = Some(id);
            said.push(format!("Captions language: {label}."));
        }

        let mut reset_folder = false;
        if let Some(val) = map.get("recordingFolder") {
            if val.as_str() != Some("default") {
                return AgentIntentOutcome::refused(copy::FOLDER_PICKER);
            }
            reset_folder = true;
            said.push("Recordings go to Videorc's default folder.".to_string());
        }

        let mut keep_original_patch: Option<bool> = None;
        let mut clips_patch: Option<bool> = None;
        let mut chat_in_studio_patch: Option<bool> = None;
        for (name, label) in [
            ("keepOriginalRecording", "Keep original recording"),
            ("clips", "Clips"),
            ("chatInStudio", "Chat in Studio"),
        ] {
            if let Some(val) = map.get(name) {
                let Some(on) = val.as_bool() else {
                    return AgentIntentOutcome::refused(format!("{name} must be true or false."));
                };
                match name {
                    "keepOriginalRecording" => keep_original_patch = Some(on),
                    "clips" => clips_patch = Some(on),
                    _ => chat_in_studio_patch = Some(on),
                }
                said.push(format!("{label} {}.", if on { "on" } else { "off" }));
            }
        }

        // Plan 266 M6: Save a local recording (whether Go Live records too),
        // locked while a session runs; Open the Stream Manager on going live.
        let mut save_recording_patch: Option<bool> = None;
        if let Some(val) = map.get("saveRecording") {
            let Some(on) = val.as_bool() else {
                return AgentIntentOutcome::refused("saveRecording must be true or false.");
            };
            if session_active {
                return AgentIntentOutcome::refused(copy::SESSION_LOCK_REASON);
            }
            save_recording_patch = Some(on);
            said.push(
                if on {
                    "Going live also saves a recording."
                } else {
                    "Going live doesn't save a recording."
                }
                .to_string(),
            );
        }
        let mut open_manager_patch: Option<bool> = None;
        if let Some(val) = map.get("openStreamManagerOnLive") {
            let Some(on) = val.as_bool() else {
                return AgentIntentOutcome::refused(
                    "openStreamManagerOnLive must be true or false.",
                );
            };
            open_manager_patch = Some(on);
            said.push(format!(
                "Open the Stream Manager on going live {}.",
                if on { "on" } else { "off" }
            ));
        }

        // Plan 266 M6: the Captions page's outputs (locked while a session
        // runs), style and text size (they apply live).
        let mut captions_outputs: Option<&'static str> = None;
        if let Some(val) = map.get("captionsOutputs") {
            let Some(&(id, label)) = val.as_str().and_then(|value| {
                crate::captions::OUTPUT_OPTIONS
                    .iter()
                    .find(|(id, _)| *id == value)
            }) else {
                return AgentIntentOutcome::refused("captionsOutputs must be stream or both.");
            };
            if session_active {
                return AgentIntentOutcome::refused(copy::SESSION_LOCK_REASON);
            }
            captions_outputs = Some(id);
            said.push(format!("Captions show on: {}.", label.to_lowercase()));
        }
        let mut captions_style: Option<&'static str> = None;
        if let Some(val) = map.get("captionsStyle") {
            let Some(style) = val.as_str().and_then(|value| {
                crate::captions::STYLES
                    .iter()
                    .find(|style| style.id == value)
            }) else {
                let ids: Vec<&str> = crate::captions::STYLES
                    .iter()
                    .map(|style| style.id)
                    .collect();
                return AgentIntentOutcome::refused(format!(
                    "captionsStyle must be one of {}.",
                    ids.join(", ")
                ));
            };
            captions_style = Some(style.id);
            said.push(format!("Caption style: {}.", style.id));
        }
        let mut captions_size: Option<&'static str> = None;
        if let Some(val) = map.get("captionsTextSize") {
            let Some(&(id, label)) = val.as_str().and_then(|value| {
                crate::captions::TEXT_SIZES
                    .iter()
                    .find(|(id, _)| *id == value)
            }) else {
                return AgentIntentOutcome::refused("captionsTextSize must be s, m or l.");
            };
            captions_size = Some(id);
            said.push(format!("Caption text: {}.", label.to_lowercase()));
        }

        let mut theme_patch: Option<&'static str> = None;
        if let Some(val) = map.get("theme") {
            let Some(&theme) = val
                .as_str()
                .and_then(|t| THEMES.iter().find(|&&candidate| candidate == t))
            else {
                return AgentIntentOutcome::refused("theme must be light, dark or system.");
            };
            theme_patch = Some(theme);
            said.push(format!("Theme: {theme}."));
        }

        let mut vcam_patch: Option<bool> = None;
        if let Some(val) = map.get("videorcCamera") {
            let Some(on) = val.as_bool() else {
                return AgentIntentOutcome::refused("videorcCamera must be true or false.");
            };
            let vcam = self.read_virtual_camera_status().await;
            if let Some(refusal) = virtual_camera_setting_refusal(vcam.as_ref(), true, os, on) {
                return AgentIntentOutcome::refused(refusal);
            }
            vcam_patch = Some(on);
            said.push(
                if on {
                    "Videorc Camera on."
                } else {
                    "Videorc Camera off."
                }
                .to_string(),
            );
        }

        // Apply: async virtual camera first so a failure changes nothing else.
        if let Some(on) = vcam_patch {
            // The backend's one switch (`virtualCamera.set { on }`), as the
            // Output page and Electron's `use-virtual-camera.ts` send it.
            if let Err(error) = self
                .backend
                .virtual_camera_request("virtualCamera.set", json!({ "on": on }))
                .await
            {
                return AgentIntentOutcome::refused(copy::virtual_camera_failed(&error));
            }
        }

        if video_patch.is_some() {
            // `patchVideo` marks the output chosen (issue #3115): no later
            // performance check moves an output an agent picked.
            let _ = self.stage_settings(&[super::families::mark_output_chosen_by_user()]);
        }
        if video_patch.is_some()
            || separate_patch.is_some()
            || captions_lang_patch.is_some()
            || save_recording_patch.is_some()
            || captions_outputs.is_some()
            || captions_style.is_some()
            || captions_size.is_some()
        {
            let _ = self
                .update_capture_config(move |config| {
                    if let Some(on) = save_recording_patch {
                        config["recordEnabled"] = json!(on);
                    }
                    if let Some(outputs) = captions_outputs {
                        capture_config::set_path(
                            config,
                            &["captions", "burnTarget"],
                            Some(json!(outputs)),
                        );
                    }
                    let restyled = captions_style.is_some() || captions_size.is_some();
                    if let Some(style) = captions_style {
                        capture_config::set_path(
                            config,
                            &["captions", "styleId"],
                            Some(json!(style)),
                        );
                    }
                    if let Some(size) = captions_size {
                        capture_config::set_path(
                            config,
                            &["captions", "textSize"],
                            Some(json!(size)),
                        );
                    }
                    if restyled {
                        let revision = config["captions"]["styleRevision"].as_u64().unwrap_or(0);
                        capture_config::set_path(
                            config,
                            &["captions", "styleRevision"],
                            Some(json!(revision + 1)),
                        );
                    }
                    if let Some(video) = video_patch {
                        capture_config::set_path(config, &["video"], Some(video));
                    }
                    if let Some(on) = separate_patch {
                        if !config["separateSourceRecordings"].is_object() {
                            config["separateSourceRecordings"] = json!({});
                        }
                        config["separateSourceRecordings"]["enabled"] = json!(on);
                    }
                    if let Some(lang) = captions_lang_patch {
                        if !config["captions"].is_object() {
                            config["captions"] = json!({});
                        }
                        config["captions"]["language"] = json!(lang);
                    }
                })
                .await;
        }

        // Output's Use default: this app's folder key and Electron's record of
        // a folder both go, so the next start records into the default.
        if reset_folder {
            self.use_default_recordings_folder().await;
        }

        if keep_original_patch.is_some()
            || chat_in_studio_patch.is_some()
            || open_manager_patch.is_some()
        {
            let _ = self
                .update_studio_settings(move |settings| {
                    if let Some(on) = open_manager_patch {
                        settings.set("openStreamManagerOnLive", json!(on));
                    }
                    if let Some(on) = keep_original_patch {
                        settings.set("keepOriginalRecording", json!(on));
                    }
                    if let Some(on) = chat_in_studio_patch {
                        settings.set("studioChat", json!(on));
                    }
                })
                .await;
        }

        if let Some(on) = clips_patch {
            self.set_clips_enabled(on).await;
        }

        if let Some(theme) = theme_patch {
            let _ = self
                .write_settings(vec![SettingWrite::text(keys::THEME, theme)])
                .await;
        }

        AgentIntentOutcome::ok(
            said.join(" "),
            json!({ "changed": Value::Object(map.clone()) }),
        )
    }
}
