//! Plan 266 M5: the camera, its background effect and the Ring light, for
//! agents, through the same functions the Scene inspector, Quick settings
//! and the Ring light's popover call (`apply_layout_patch` for mirror, zoom
//! and pan, `apply_camera_look`, `set_camera_low_light`,
//! `apply_camera_background` with Quick settings' choices, and the app's
//! Ring light). GPUI only.
//!
//! Privacy (plan 258): an effect goes on through `apply_camera_background`,
//! the one path the app uses, so no raw frame reaches an output; turning an
//! effect Off asks the streamer first (the catalog's `askWhen`).

use std::sync::Arc;

use serde_json::{Map, Value, json};

use super::agent::AgentIntentOutcome;
use super::camera_background_view::{
    ChoiceId, background_for, background_for_choice, background_limit_line, is_effect,
};
use super::{Studio, StudioBackend};
use crate::editor::inspector::{LookSliders, look_of_sliders, look_sliders};

pub mod copy {
    pub const NO_CAMERA: &str = "Choose a camera first: set_sources with cameraId.";
    pub const CAMERA_EMPTY: &str =
        "Say what to change: mirror, zoom, panX, panY, look or lowLight.";
    pub const FAILED: &str = "Videorc couldn't change the camera.";
    pub const EFFECT_MISSING: &str =
        "Say the effect: off, slight-blur, strong-blur, green-screen or blue-screen.";
    pub const BACKGROUND_FAILED: &str = "Videorc couldn't change the camera's background.";
    pub const RING_EMPTY: &str = "Say what to change: on, brightness, width or warmth.";
    pub const RING_FAILED: &str = "Videorc couldn't change the Ring light.";
    pub const ROOM_MEDIA_EMPTY: &str = "Say what to change: microphone, camera or shareScreen.";
    pub const ROOM_MEDIA_FAILED: &str = "Videorc couldn't change what you send to the room.";
    pub const SCREEN_NOT_SHAREABLE: &str = "This screen can't be shared into the room here. Use a screen or window id from list_sources.";
    pub const ROOM_NOT_OPEN: &str = "The room is not open.";
}

impl<B: StudioBackend> Studio<B> {
    fn agent_camera_id(&self) -> Option<String> {
        self.snapshot()
            .settings
            .capture
            .sources
            .camera_id
            .filter(|id| !id.is_empty())
    }

    /// `set_camera`: mirror, zoom (100 to 200 %), pan (-100 to 100), the
    /// look (the inspector's sliders, -100 to 100 each, or reset) and
    /// low-light compensation, for the camera in use.
    pub(super) async fn agent_set_camera(self: &Arc<Self>, args: &Value) -> AgentIntentOutcome {
        let Some(camera_id) = self.agent_camera_id() else {
            return AgentIntentOutcome::refused(copy::NO_CAMERA);
        };
        let mut patch = Map::new();
        if let Some(mirror) = args.get("mirror").and_then(Value::as_bool) {
            patch.insert("cameraMirror".into(), json!(mirror));
        }
        for (arg, key, min, max) in [
            ("zoom", "cameraZoom", 100.0, 200.0),
            ("panX", "cameraOffsetX", -100.0, 100.0),
            ("panY", "cameraOffsetY", -100.0, 100.0),
        ] {
            if let Some(value) = args.get(arg).and_then(Value::as_f64) {
                patch.insert(key.into(), json!(value.clamp(min, max).round()));
            }
        }
        let look = args.get("look").and_then(Value::as_object);
        let low_light = args.get("lowLight").and_then(Value::as_bool);
        if patch.is_empty() && look.is_none() && low_light.is_none() {
            return AgentIntentOutcome::refused(copy::CAMERA_EMPTY);
        }
        let mut result = json!({ "cameraId": camera_id });
        let mut said = Vec::new();
        if !patch.is_empty() {
            if !self.apply_layout_patch(patch.clone()).await {
                return AgentIntentOutcome::refused(self.scene_change_failure(copy::FAILED));
            }
            for (key, value) in &patch {
                let name = match key.as_str() {
                    "cameraMirror" => "mirror",
                    "cameraZoom" => "zoom",
                    "cameraOffsetX" => "panX",
                    _ => "panY",
                };
                result[name] = value.clone();
            }
            said.push("The camera's framing changed.");
        }
        if let Some(look) = look {
            let current = self
                .snapshot()
                .settings
                .studio
                .get("cameraLooks")
                .and_then(|looks| looks.get(&camera_id))
                .cloned();
            let reset = look.get("reset").and_then(Value::as_bool) == Some(true);
            let mut sliders = if reset {
                LookSliders {
                    brightness: 0,
                    contrast: 0,
                    saturation: 0,
                }
            } else {
                look_sliders(current.as_ref())
            };
            let read = |key: &str| {
                look.get(key)
                    .and_then(Value::as_f64)
                    .map(|value| value.clamp(-100.0, 100.0).round() as i32)
            };
            if let Some(value) = read("brightness") {
                sliders.brightness = value;
            }
            if let Some(value) = read("contrast") {
                sliders.contrast = value;
            }
            if let Some(value) = read("saturation") {
                sliders.saturation = value;
            }
            if !self.apply_camera_look(None, look_of_sliders(sliders)).await {
                return AgentIntentOutcome::refused(self.scene_change_failure(copy::FAILED));
            }
            result["look"] = json!({
                "brightness": sliders.brightness,
                "contrast": sliders.contrast,
                "saturation": sliders.saturation,
            });
            said.push("The camera's look changed.");
        }
        if let Some(on) = low_light {
            self.set_camera_low_light(on).await;
            result["lowLight"] = json!(on);
            said.push(if on {
                "Low-light compensation is on."
            } else {
                "Low-light compensation is off."
            });
        }
        AgentIntentOutcome::ok(said.join(" "), result)
    }

    /// `set_camera_background`: Quick settings' choices for the camera in
    /// use. Off asks first (catalog); an effect on never does.
    pub(super) async fn agent_set_camera_background(
        self: &Arc<Self>,
        args: &Value,
    ) -> AgentIntentOutcome {
        let Some(camera_id) = self.agent_camera_id() else {
            return AgentIntentOutcome::refused(copy::NO_CAMERA);
        };
        let (choice, words) = match args.get("effect").and_then(Value::as_str) {
            Some("off") => (ChoiceId::Off, "The camera's background is off."),
            Some("slight-blur") => (ChoiceId::SlightBlur, "The background is slightly blurred."),
            Some("strong-blur") => (ChoiceId::StrongBlur, "The background is strongly blurred."),
            Some("green-screen") => (ChoiceId::Green, "The green screen is keyed out."),
            Some("blue-screen") => (ChoiceId::Blue, "The blue screen is keyed out."),
            _ => return AgentIntentOutcome::refused(copy::EFFECT_MISSING),
        };
        let snapshot = self.snapshot();
        let current = background_for(
            snapshot.settings.studio.get("cameraBackgrounds"),
            Some(&camera_id),
            snapshot.settings.capture.camera_name.as_deref(),
            &snapshot.sources.devices.devices,
        );
        let next = background_for_choice(&current, &choice);
        // Plan 279: as many cameras have an effect as this computer can take.
        if is_effect(Some(&next))
            && let Some(limit) = self.background_limit(&camera_id).await
        {
            return AgentIntentOutcome::refused(background_limit_line(limit));
        }
        if !self.apply_camera_background(&next).await {
            return AgentIntentOutcome::refused(self.scene_change_failure(copy::BACKGROUND_FAILED));
        }
        AgentIntentOutcome::ok(
            words,
            json!({
                "cameraId": camera_id,
                "effect": args.get("effect").cloned().unwrap_or(Value::Null),
            }),
        )
    }

    /// `set_ring_light`: on or off, and its brightness, width and warmth,
    /// run by the app as the light's own controls run them.
    pub(super) async fn agent_set_ring_light(self: &Arc<Self>, args: &Value) -> AgentIntentOutcome {
        let on = args.get("on").and_then(Value::as_bool);
        let whole = |key: &str, min: f64, max: f64| {
            args.get(key)
                .and_then(Value::as_f64)
                .map(|value| value.clamp(min, max).round() as u32)
        };
        let brightness = whole("brightness", 10.0, 100.0);
        let width = whole("width", 20.0, 250.0);
        let warmth = whole("warmth", 2700.0, 6500.0);
        if on.is_none() && brightness.is_none() && width.is_none() && warmth.is_none() {
            return AgentIntentOutcome::refused(copy::RING_EMPTY);
        }
        if brightness.is_some() || width.is_some() || warmth.is_some() {
            let (ok, message) = self
                .agent_ring_light_settings(brightness, width, warmth)
                .await;
            if !ok {
                return AgentIntentOutcome::refused(
                    message.unwrap_or_else(|| copy::RING_FAILED.into()),
                );
            }
        }
        if let Some(on) = on {
            let (ok, message) = self.agent_ring_light_on(on).await;
            if !ok {
                return AgentIntentOutcome::refused(
                    message.unwrap_or_else(|| copy::RING_FAILED.into()),
                );
            }
        }
        let mut result = json!({});
        if let Some(on) = on {
            result["on"] = json!(on);
        }
        for (key, value) in [
            ("brightness", brightness),
            ("width", width),
            ("warmth", warmth),
        ] {
            if let Some(value) = value {
                result[key] = json!(value);
            }
        }
        AgentIntentOutcome::ok(
            match on {
                Some(true) => "The Ring light is on.",
                Some(false) => "The Ring light is off.",
                None => "The Ring light's settings changed.",
            },
            result,
        )
    }
}

impl<B: StudioBackend> Studio<B> {
    /// Plan 266 M10 `set_room_media`: the host's microphone, camera and
    /// screen share in the Cloud room. The room host publishes the Studio's
    /// own microphone (muted or not) and camera (shown or not), so those go
    /// through the Studio's switches; the screen share is the same backend
    /// call the room host sends. Camera on and a screen share ask under the
    /// switch (catalog, R3).
    pub(super) async fn agent_set_room_media(self: &Arc<Self>, args: &Value) -> AgentIntentOutcome {
        let microphone = args.get("microphone").and_then(Value::as_bool);
        let camera = args.get("camera").and_then(Value::as_bool);
        let screen = args.get("shareScreen");
        if microphone.is_none() && camera.is_none() && screen.is_none() {
            return AgentIntentOutcome::refused(copy::ROOM_MEDIA_EMPTY);
        }
        if !self.talk_show_room_open() {
            return AgentIntentOutcome::refused(copy::ROOM_NOT_OPEN);
        }
        let mut said = Vec::new();
        let mut result = json!({});
        if let Some(on) = microphone {
            let mode = if on {
                super::MicrophoneMode::Unmute
            } else {
                super::MicrophoneMode::Mute
            };
            if !self.set_microphone_muted(mode).await {
                return AgentIntentOutcome::refused(copy::ROOM_MEDIA_FAILED);
            }
            result["microphone"] = json!(on);
            said.push(if on {
                "Your microphone is on in the room."
            } else {
                "Your microphone is muted in the room."
            });
        }
        if let Some(on) = camera {
            let camera_source = self.snapshot().sources.scene.and_then(|scene| {
                scene
                    .sources
                    .into_iter()
                    .find(|source| source.kind == videorc_protocol::SceneSourceKind::Camera)
            });
            let Some(source) = camera_source else {
                return AgentIntentOutcome::refused(copy::NO_CAMERA);
            };
            if !self.set_source_visible(&source.id, on).await {
                return AgentIntentOutcome::refused(copy::ROOM_MEDIA_FAILED);
            }
            result["camera"] = json!(on);
            said.push(if on {
                "Your camera is on in the room."
            } else {
                "Your camera is off in the room."
            });
        }
        if let Some(screen) = screen {
            let params = match screen.as_str() {
                Some(source_id) => match super::room_media::screen_params(source_id) {
                    Some(params) => params,
                    None => return AgentIntentOutcome::refused(copy::SCREEN_NOT_SHAREABLE),
                },
                None => super::room_media::stop_screen_params(),
            };
            match self
                .backend
                .livestream_request(super::room_media::SCREEN_SET, params)
                .await
            {
                Ok(answer) if screen.is_null() || super::room_media::held(&answer) => {}
                Ok(_) => return AgentIntentOutcome::refused(copy::ROOM_NOT_OPEN),
                Err(error) => return AgentIntentOutcome::refused(error.message),
            }
            // The Show stage's Share and Stop: a held share goes on stage
            // (in place of a screen already there, as with one screen
            // picked); a stopped one comes off.
            if let Some(next) = self.room_media_stage(!screen.is_null()) {
                let shape = match self.snapshot().settings.capture.layout.camera_shape {
                    videorc_protocol::CameraShape::Circle => Some("circle"),
                    _ => Some("rounded"),
                };
                let params = super::room_media::stage_set_params(
                    &next,
                    super::room_media::host_shape_for_camera(shape),
                );
                if let Err(error) = self
                    .backend
                    .livestream_request(super::room_media::STAGE_SET, params)
                    .await
                {
                    return AgentIntentOutcome::refused(error.message);
                }
            }
            result["shareScreen"] = screen.clone();
            said.push(if screen.is_null() {
                "Your screen share stopped."
            } else {
                "Your screen is shared into the room."
            });
        }
        AgentIntentOutcome::ok(said.join(" "), result)
    }

    /// The stage after the host's screen share starts or stops, when it
    /// changes: `add_screen` / `remove_screen` for `host:{show}`.
    fn room_media_stage(&self, sharing: bool) -> Option<crate::guests::wire::Stage> {
        let status = self.cloud_now().status?;
        let show = status.show.as_ref().map(|show| show.id.clone())?;
        let room = status
            .room
            .as_ref()
            .and_then(crate::guests::wire::RoomStatus::from_value)?;
        room_media_stage_for(&room.stage, &format!("host:{show}"), sharing)
    }
}

/// Review #3155 (6): the Show stage's rule for the host's screen.
pub(super) fn room_media_stage_for(
    stage: &crate::guests::wire::Stage,
    host: &str,
    sharing: bool,
) -> Option<crate::guests::wire::Stage> {
    use crate::guests::stage_screens::{add_screen, remove_screen, screens_of};
    let on_stage = screens_of(stage).iter().any(|id| id == host);
    match (sharing, on_stage) {
        (true, _) => Some(add_screen(stage, host, 1)),
        (false, true) => Some(remove_screen(stage, host)),
        (false, false) => None,
    }
}
