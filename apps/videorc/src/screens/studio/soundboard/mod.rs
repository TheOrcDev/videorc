//! Studio → Soundboard (`soundboard-section.tsx`, plan 189 / parity P340–P350):
//! the pads under Scenes, room sounds while the talk-show room is open, and
//! keys 1–9. Words and helpers live in `videorc_app_core::soundboard`; this
//! module draws them and talks to the backend. Pad chrome is kit
//! `SoundPad` / `SoundPadGrid`.

pub(crate) mod pads;
mod room;

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::time::Duration;

use gpui::{
    Context, Entity, EventEmitter, Global, KeyContext, KeyDownEvent, KeyUpEvent, Window, div,
    prelude::*,
};
use serde_json::json;
use tokio::sync::watch;
use videorc_app_core::BackendEvent;
use videorc_app_core::nav::PageId;
use videorc_app_core::protocol::{Sound, SoundMode, SoundVoice, SoundboardState, SoundsPlayback};
use videorc_app_core::soundboard::{
    self, PadPress, RoomAudioRouting, RoomAux, SystemAudio, copy as words, description, pad_click,
    pad_key, sound_for_key, sound_key_digit, voice_by_sound,
};
use videorc_app_core::studio::StudioBackend;
use videorc_app_core::studio::scenes_section::session_active;
use videorc_app_core::studio::screen_views::TalkShowRoomView;
use videorc_app_core::studio::{Connection, StudioSnapshot, connection_blocked_reason};
use videorc_kit::button::{Button, ButtonSize, ButtonVariant};
use videorc_kit::dropdown_menu::MENU_CONTEXT;
use videorc_kit::empty::Empty;
use videorc_kit::icon::{IconName, icon};
use videorc_kit::label::static_text_with_id;
use videorc_kit::panel_section::PanelSection;
use videorc_kit::select::SELECT_CONTENT_CONTEXT;
use videorc_kit::slider::SLIDER_CONTEXT;
use videorc_kit::theme::{self, TypeScale, hsla};
use videorc_kit::tokens::text;

use super::transport::{AppStudio, OpenPage};
use crate::app::bridge::Mirror;

/// Backend events this section follows; `main.rs` adds them to the filter.
pub const EVENTS: [&str; 2] = ["sounds.changed", "sounds.playback"];

/// Shared handle to Studio's `SoundboardSection`, so the Stream Manager's
/// Sounds popover (and debug-only parity seeds) read live board/voice state
/// and relay play/stop/stop-all through Studio.
pub(crate) struct SharedSoundboard(pub(crate) Entity<SoundboardSection>);

impl Global for SharedSoundboard {}

pub(crate) fn shared(cx: &gpui::App) -> Option<Entity<SoundboardSection>> {
    cx.try_global::<SharedSoundboard>().map(|g| g.0.clone())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BoardState {
    Loading,
    Ready,
    Failed,
}

/// Studio Soundboard section under the Scenes gallery (P273 order).
pub struct SoundboardSection {
    studio: Arc<AppStudio>,
    runtime: tokio::runtime::Handle,
    /// The pads' `sounds.*` requests, sent one at a time in press order. A
    /// While held key's down and up come in one instant: sent from two tasks,
    /// the `sounds.stop` could reach the backend before its `sounds.press`,
    /// stop nothing, and leave the whole sound to play.
    requests: tokio::sync::mpsc::UnboundedSender<(&'static str, serde_json::Value)>,
    talk_show: Entity<Mirror<TalkShowRoomView>>,
    connected: bool,
    disconnected: Option<&'static str>,
    session_active: bool,
    board: Option<SoundboardState>,
    board_state: BoardState,
    voices: Vec<SoundVoice>,
    session_without_sounds: bool,
    load_epoch: u64,
    load_failures: usize,
    /// Keys held for While held pads (`useSoundKeys`).
    held: HashMap<String, String>,
    room_aux: Option<RoomAux>,
    room_routing: RoomAudioRouting,
    room_sliders: room::RoomSliders,
    /// Cancels a stale progress-notify loop when playback changes.
    progress_epoch: u64,
    /// Debug-only parity seed override: prevents background snapshot/event
    /// updates from overwriting a deterministically seeded parity state.
    #[cfg(debug_assertions)]
    seed_override: bool,
}

impl EventEmitter<OpenPage> for SoundboardSection {}

impl SoundboardSection {
    pub fn new(
        studio: Arc<AppStudio>,
        runtime: tokio::runtime::Handle,
        mut snapshot: watch::Receiver<StudioSnapshot>,
        talk_show: Entity<Mirror<TalkShowRoomView>>,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe(&talk_show, |section, talk, cx| {
            let open = talk.read(cx).value().open;
            section.on_room_open(open, cx);
        })
        .detach();
        let initial = snapshot.borrow().clone();
        cx.spawn(async move |this, cx| {
            loop {
                if snapshot.changed().await.is_err() {
                    break;
                }
                let snap = snapshot.borrow_and_update().clone();
                if this
                    .update(cx, |section, cx| section.apply_snapshot(&snap, cx))
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        let mut events = studio.backend().subscribe();
        cx.spawn(async move |this, cx| {
            loop {
                let event = match events.recv().await {
                    Ok(event) => event,
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                };
                // Only what `on_event` reads hops to the UI thread.
                if !crate::app::backend_events::is_named(&event, &EVENTS) {
                    continue;
                }
                if this
                    .update(cx, |section, cx| section.on_event(event, cx))
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();

        let room_sliders = room::RoomSliders::new(cx);
        room::subscribe(&room_sliders, cx);

        let (requests, mut queue) = tokio::sync::mpsc::unbounded_channel();
        let backend = studio.clone();
        runtime.spawn(async move {
            while let Some((method, params)) = queue.recv().await {
                let _ = backend.backend().sounds_request(method, params).await;
            }
        });

        let mut section = Self {
            studio,
            runtime,
            requests,
            talk_show,
            connected: false,
            disconnected: None,
            session_active: false,
            board: None,
            board_state: BoardState::Loading,
            voices: Vec::new(),
            session_without_sounds: false,
            load_epoch: 0,
            load_failures: 0,
            held: HashMap::new(),
            room_aux: None,
            room_routing: RoomAudioRouting::default(),
            room_sliders,
            progress_epoch: 0,
            #[cfg(debug_assertions)]
            seed_override: false,
        };
        cx.set_global(SharedSoundboard(cx.entity()));
        section.apply_snapshot(&initial, cx);
        let open = section.talk_show.read(cx).value().open;
        section.on_room_open(open, cx);
        section
    }

    fn apply_snapshot(&mut self, snapshot: &StudioSnapshot, cx: &mut Context<Self>) {
        #[cfg(debug_assertions)]
        if self.seed_override {
            return;
        }
        let connected = matches!(snapshot.connection, Connection::Connected { .. });
        let disconnected = connection_blocked_reason(&snapshot.connection);
        let session = session_active(snapshot);
        let mut dirty = false;
        if self.connected != connected {
            self.connected = connected;
            dirty = true;
            if connected {
                self.load_failures = 0;
                self.refresh(cx);
            } else {
                self.board_state = BoardState::Loading;
                self.voices.clear();
                self.session_without_sounds = false;
                self.kick_progress_tick(cx);
            }
        }
        if self.disconnected != disconnected {
            self.disconnected = disconnected;
            dirty = true;
        }
        if self.session_active != session {
            self.session_active = session;
            dirty = true;
        }
        if dirty {
            cx.notify();
        }
    }

    fn on_room_open(&mut self, open: bool, cx: &mut Context<Self>) {
        if open {
            if self.room_aux.is_none() {
                self.room_aux = Some(RoomAux::closed_room_default());
                self.room_routing = RoomAudioRouting::default();
                self.push_aux(cx);
            }
        } else if self.room_aux.take().is_some() {
            self.room_routing = RoomAudioRouting::default();
        }
        cx.notify();
    }

    fn on_event(&mut self, event: BackendEvent, cx: &mut Context<Self>) {
        #[cfg(debug_assertions)]
        if self.seed_override {
            return;
        }
        match event {
            BackendEvent::Untyped { event, payload } if event == "sounds.changed" => {
                if let Ok(board) = serde_json::from_value::<SoundboardState>(payload) {
                    self.board = Some(board);
                    self.board_state = BoardState::Ready;
                    self.load_failures = 0;
                    cx.notify();
                }
            }
            BackendEvent::Untyped { event, payload } if event == "sounds.playback" => {
                if let Ok(playback) = serde_json::from_value::<SoundsPlayback>(payload) {
                    self.voices = playback.voices;
                    self.session_without_sounds = playback.session_without_sounds;
                    self.kick_progress_tick(cx);
                    cx.notify();
                }
            }
            _ => {}
        }
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        if !self.connected {
            return;
        }
        self.load_epoch = self.load_epoch.wrapping_add(1);
        let epoch = self.load_epoch;
        self.board_state = BoardState::Loading;
        cx.notify();
        let studio = self.studio.clone();
        let runtime = self.runtime.clone();
        cx.spawn(async move |this, cx| {
            let result = runtime
                .spawn(async move { studio.backend().sounds_list().await })
                .await;
            let _ = this.update(cx, |section, cx| {
                if section.load_epoch != epoch {
                    return;
                }
                match result {
                    Ok(Ok(board)) => {
                        section.board = Some(board);
                        section.board_state = BoardState::Ready;
                        section.load_failures = 0;
                    }
                    _ => {
                        section.load_failures = section.load_failures.saturating_add(1);
                        section.board_state = if section.load_failures >= 3 {
                            BoardState::Failed
                        } else {
                            BoardState::Loading
                        };
                        if section.board_state == BoardState::Loading {
                            section.schedule_retry(cx);
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn schedule_retry(&mut self, cx: &mut Context<Self>) {
        let waits = [3_000u64, 6_000, 15_000];
        let wait = waits
            .get(self.load_failures.saturating_sub(1))
            .copied()
            .unwrap_or(15_000);
        let epoch = self.load_epoch;
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(wait))
                .await;
            let _ = this.update(cx, |section, cx| {
                if section.load_epoch == epoch && section.board_state == BoardState::Loading {
                    section.refresh(cx);
                }
            });
        })
        .detach();
    }

    pub(crate) fn board(&self) -> Option<&SoundboardState> {
        self.board.as_ref()
    }

    pub(crate) fn voices(&self) -> &[SoundVoice] {
        &self.voices
    }

    pub(crate) fn disconnected(&self) -> Option<&'static str> {
        self.disconnected
    }

    fn sounds(&self) -> &[Sound] {
        self.board
            .as_ref()
            .map(|b| b.sounds.as_slice())
            .unwrap_or(&[])
    }

    fn monitor(&self) -> bool {
        self.board.as_ref().map(|b| b.monitor).unwrap_or(true)
    }

    /// A sound and whether it plays now, for a pad or key press.
    fn pad_state(&self, id: &str) -> Option<(SoundMode, bool)> {
        let mode = self.sounds().iter().find(|s| s.id == id)?.mode;
        Some((mode, self.voices.iter().any(|v| v.sound_id == id)))
    }

    /// A pad click: a second press of a playing pad stops that sound
    /// instead of restarting it (`pad_press_stops`).
    pub(crate) fn pad_click(&mut self, id: String, cx: &mut Context<Self>) {
        let press = self
            .pad_state(&id)
            .map_or(PadPress::Play, |(mode, playing)| pad_click(mode, playing));
        self.action(press.method(), Some(id), cx);
    }

    pub(crate) fn stop(&mut self, id: String, cx: &mut Context<Self>) {
        self.action("sounds.stop", Some(id), cx);
    }

    pub(crate) fn stop_all(&mut self, cx: &mut Context<Self>) {
        self.action("sounds.stop", None, cx);
    }

    /// The pad's key, 1–9: the same toggle as the click.
    fn press(&mut self, id: String, cx: &mut Context<Self>) {
        let press = self
            .pad_state(&id)
            .map_or(PadPress::Press, |(mode, playing)| pad_key(mode, playing));
        self.action(press.method(), Some(id), cx);
    }

    fn action(&mut self, method: &'static str, id: Option<String>, cx: &mut Context<Self>) {
        if self.disconnected.is_some() {
            return;
        }
        let params = match id {
            Some(id) => json!({ "id": id }),
            None => json!({}),
        };
        let _ = self.requests.send((method, params));
        cx.notify();
    }

    /// Digit key down while Studio is up (P343).
    pub fn key_down(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) -> bool {
        if self.disconnected.is_some() || event.is_held {
            return false;
        }
        let mods = &event.keystroke.modifiers;
        if mods.control || mods.alt || mods.shift || mods.platform || mods.function {
            return false;
        }
        let Some(digit) = sound_key_digit(&event.keystroke.key) else {
            return false;
        };
        let Some(sound) = sound_for_key(digit, self.sounds()) else {
            return false;
        };
        let id = sound.id.clone();
        self.held.insert(event.keystroke.key.clone(), id.clone());
        self.press(id, cx);
        true
    }

    /// Digit key up: stop a While held pad (P343).
    pub fn key_up(&mut self, event: &KeyUpEvent, cx: &mut Context<Self>) -> bool {
        let Some(id) = self.held.remove(&event.keystroke.key) else {
            return false;
        };
        let hold = self
            .sounds()
            .iter()
            .find(|s| s.id == id)
            .is_some_and(|s| s.mode == SoundMode::Hold);
        if hold {
            self.stop(id, cx);
        }
        true
    }

    /// Window blur / page leave: release every held pad.
    pub fn release_held(&mut self, cx: &mut Context<Self>) {
        let held: Vec<String> = self.held.drain().map(|(_, id)| id).collect();
        for id in held {
            let hold = self
                .sounds()
                .iter()
                .find(|s| s.id == id)
                .is_some_and(|s| s.mode == SoundMode::Hold);
            if hold {
                self.stop(id, cx);
            }
        }
    }

    /// `room-switch-set {switch: "sounds"}` (the cloud-parity smokes; Electron's `roomSounds`):
    /// room sounds on or off through the row's own toggle. Refused by name
    /// while no room is open (the row isn't there).
    pub(crate) fn smoke_set_room_sounds(
        &mut self,
        enabled: bool,
        cx: &mut Context<Self>,
    ) -> Result<serde_json::Value, String> {
        let Some(aux) = self.room_aux.as_ref() else {
            return Err(
                "room-switch-set sounds: no room is open, so there are no room sounds.".into(),
            );
        };
        if aux.enabled != enabled {
            self.toggle_room_sounds(cx);
        }
        Ok(serde_json::json!({ "enabled": enabled }))
    }

    /// Debug-only parity seed (`studio-room-picker-parity-seed`): seeds or
    /// clears synthetic Room sounds and Room audio routing controls without
    /// opening a live cloud talk-show room.
    #[cfg(debug_assertions)]
    pub(crate) fn smoke_seed_room_audio(
        &mut self,
        aux: Option<RoomAux>,
        routing: Option<RoomAudioRouting>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match aux {
            Some(aux) => {
                self.room_aux = Some(aux);
                self.room_routing = routing.unwrap_or_default();
            }
            None => {
                let open = self.talk_show.read(cx).value().open;
                self.room_aux = open.then(RoomAux::closed_room_default);
                self.room_routing = RoomAudioRouting::default();
            }
        }
        let sys_gain = self.room_routing.system.gain_db as f32;
        let speech_gain = self.room_routing.program.speech_gain;
        let aux_gain = self.room_routing.program.auxiliary_gain;
        self.room_sliders
            .system_gain
            .update(cx, |s, cx| s.set_value(sys_gain, window, cx));
        self.room_sliders
            .speech_gain
            .update(cx, |s, cx| s.set_value(speech_gain, window, cx));
        self.room_sliders
            .auxiliary_gain
            .update(cx, |s, cx| s.set_value(aux_gain, window, cx));
        cx.notify();
    }

    #[cfg(debug_assertions)]
    pub(crate) fn smoke_seed_devices(
        &self,
        override_devices: Option<(bool, Vec<videorc_protocol::Device>)>,
    ) {
        self.studio.seed_devices_for_smoke(override_devices);
    }

    #[cfg(debug_assertions)]
    pub(crate) fn smoke_set_live_session_for_stop_test(&self, live: bool) {
        self.studio.smoke_set_live_session_for_stop_test(live);
    }

    /// Debug-only parity seed (`studio-soundboard-parity-seed`): inspects live
    /// soundboard state (empty params) or seeds loading, empty, disconnected,
    /// or playing-voice states for Studio Soundboard (`P341`-`P346`) and Stream
    /// Manager Sounds popover (`P1023`-`P1025`).
    #[cfg(debug_assertions)]
    pub(crate) fn smoke_seed_soundboard(
        &mut self,
        params: &serde_json::Map<String, serde_json::Value>,
        cx: &mut Context<Self>,
    ) -> Result<serde_json::Value, String> {
        for key in params.keys() {
            if !matches!(
                key.as_str(),
                "reset" | "loading" | "failed" | "empty" | "disconnected" | "playingSoundIds"
            ) {
                return Err(format!(
                    "studio-soundboard-parity-seed: unknown parameter {key:?}."
                ));
            }
        }
        let reset = params
            .get("reset")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false);
        if reset {
            self.seed_override = false;
            self.voices.clear();
            self.kick_progress_tick(cx);
            let snap = self.studio.snapshot();
            self.connected = matches!(snap.connection, Connection::Connected { .. });
            self.disconnected = connection_blocked_reason(&snap.connection);
            self.session_active = session_active(&snap);
            if self.connected {
                self.load_failures = 0;
                self.refresh(cx);
            } else {
                self.board_state = BoardState::Loading;
            }
            cx.notify();
            return Ok(self.smoke_soundboard_state());
        }

        let mut mutated = false;
        if params
            .get("loading")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false)
        {
            self.seed_override = true;
            self.board = None;
            self.board_state = BoardState::Loading;
            self.voices.clear();
            self.disconnected = None;
            mutated = true;
        }
        if params
            .get("failed")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false)
        {
            self.seed_override = true;
            self.board = None;
            self.board_state = BoardState::Failed;
            self.voices.clear();
            self.disconnected = None;
            mutated = true;
        }
        if params
            .get("empty")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false)
        {
            self.seed_override = true;
            self.board = Some(SoundboardState {
                sounds: Vec::new(),
                volume_db: 0,
                monitor: true,
                starters_seeded: true,
            });
            self.board_state = BoardState::Ready;
            self.voices.clear();
            self.disconnected = None;
            mutated = true;
        }
        if let Some(value) = params.get("disconnected") {
            self.seed_override = true;
            self.disconnected = match value {
                serde_json::Value::Null | serde_json::Value::Bool(false) => None,
                serde_json::Value::Bool(true) => Some("Videorc is reconnecting."),
                serde_json::Value::String(s) if s == "starting" => Some("Videorc is starting."),
                serde_json::Value::String(s) if s == "offline" => Some("Videorc is offline."),
                serde_json::Value::String(_) => Some("Videorc is reconnecting."),
                _ => {
                    return Err(
                        "studio-soundboard-parity-seed: disconnected must be bool, string, or null."
                            .into(),
                    );
                }
            };
            mutated = true;
        }
        if let Some(value) = params.get("playingSoundIds") {
            let Some(list) = value.as_array() else {
                return Err(
                    "studio-soundboard-parity-seed: playingSoundIds must be an array.".into(),
                );
            };
            self.seed_override = true;
            let now = pads::wall_now_ms();
            let mut voices = Vec::with_capacity(list.len());
            for (ix, entry) in list.iter().enumerate() {
                let Some(raw) = entry.as_str() else {
                    return Err(
                        "studio-soundboard-parity-seed: playingSoundIds entries must be strings."
                            .into(),
                    );
                };
                let resolved_id = if raw == "__first__" {
                    self.sounds().first().map(|s| s.id.clone()).ok_or_else(|| {
                        "studio-soundboard-parity-seed: no sounds available for __first__."
                            .to_string()
                    })?
                } else {
                    raw.to_string()
                };
                voices.push(SoundVoice {
                    voice_id: format!("seed-voice-{ix}"),
                    sound_id: resolved_id,
                    started_at_ms: now.saturating_sub(15_000),
                    duration_ms: 60_000,
                    r#loop: false,
                    on_air: false,
                });
            }
            self.voices = voices;
            mutated = true;
        }
        if mutated {
            self.kick_progress_tick(cx);
            cx.notify();
        }
        Ok(self.smoke_soundboard_state())
    }

    #[cfg(debug_assertions)]
    fn smoke_soundboard_state(&self) -> serde_json::Value {
        let board_state = match self.board_state {
            BoardState::Loading => "loading",
            BoardState::Ready => "ready",
            BoardState::Failed => "failed",
        };
        let sounds: Vec<serde_json::Value> = self
            .sounds()
            .iter()
            .map(|s| {
                json!({
                    "id": s.id,
                    "name": s.name,
                    "hotkey": s.hotkey,
                    "mode": format!("{:?}", s.mode),
                })
            })
            .collect();
        let voice_sound_ids: Vec<&str> = self.voices.iter().map(|v| v.sound_id.as_str()).collect();
        json!({
            "boardState": board_state,
            "loaded": self.board.is_some(),
            "soundCount": sounds.len(),
            "voiceCount": self.voices.len(),
            "voiceSoundIds": voice_sound_ids,
            "disconnected": self.disconnected,
            "sounds": sounds,
        })
    }

    pub(crate) fn toggle_room_sounds(&mut self, cx: &mut Context<Self>) {
        let Some(aux) = self.room_aux.as_mut() else {
            return;
        };
        aux.enabled = !aux.enabled;
        self.push_aux(cx);
        cx.notify();
    }

    pub(crate) fn toggle_system_share(&mut self, cx: &mut Context<Self>) {
        if !cfg!(debug_assertions) {
            return;
        }
        self.room_routing.system.enabled = !self.room_routing.system.enabled;
        if !self.room_routing.system.enabled {
            self.room_routing.system_state = soundboard::SystemState::Off;
            self.room_routing.reason = None;
        }
        self.push_aux(cx);
        cx.notify();
    }

    pub(crate) fn toggle_system_mute(&mut self, cx: &mut Context<Self>) {
        self.room_routing.system.muted = !self.room_routing.system.muted;
        self.push_aux(cx);
        cx.notify();
    }

    pub(crate) fn toggle_speech_mute(&mut self, cx: &mut Context<Self>) {
        self.room_routing.program.speech_muted = !self.room_routing.program.speech_muted;
        self.push_program();
        cx.notify();
    }

    pub(crate) fn toggle_auxiliary_mute(&mut self, cx: &mut Context<Self>) {
        self.room_routing.program.auxiliary_muted = !self.room_routing.program.auxiliary_muted;
        self.push_program();
        cx.notify();
    }

    pub(crate) fn set_system_gain(&mut self, gain_db: i32, cx: &mut Context<Self>) {
        self.room_routing.system.gain_db = SystemAudio::clamp_gain(gain_db);
        self.push_aux(cx);
        cx.notify();
    }

    pub(crate) fn set_speech_gain(&mut self, gain: f32, cx: &mut Context<Self>) {
        self.room_routing.program.speech_gain = gain.clamp(0., 1.);
        self.push_program();
        cx.notify();
    }

    pub(crate) fn set_auxiliary_gain(&mut self, gain: f32, cx: &mut Context<Self>) {
        self.room_routing.program.auxiliary_gain = gain.clamp(0., 1.);
        self.push_program();
        cx.notify();
    }

    /// Plan 260 S1.8 (L1): the program audio routing goes to the backend's
    /// room while it is open (`cloud.room.routing.set`, as the renderer's
    /// room sent it on to the program pages that route).
    fn push_program(&self) {
        if self.room_aux.is_none() {
            return;
        }
        let params =
            videorc_app_core::studio::room_media::routing_params(&self.room_routing.program);
        let studio = self.studio.clone();
        self.runtime.spawn(async move {
            let _ = studio
                .backend()
                .livestream_request(videorc_app_core::studio::room_media::ROUTING_SET, params)
                .await;
        });
    }

    fn push_aux(&self, _cx: &mut Context<Self>) {
        let Some(aux) = self.room_aux.as_ref() else {
            return;
        };
        let params = RoomAudioRouting::aux_set_params(aux.enabled, self.room_routing.system);
        let studio = self.studio.clone();
        self.runtime.spawn(async move {
            let _ = studio
                .backend()
                .livestream_request("cloud.room.aux.set", params)
                .await;
        });
    }

    /// Re-render pads while non-loop voices play so the kit progress ring moves.
    fn kick_progress_tick(&mut self, cx: &mut Context<Self>) {
        let needs = self.voices.iter().any(|v| !v.r#loop && v.duration_ms > 0);
        if !needs {
            self.progress_epoch = self.progress_epoch.wrapping_add(1);
            return;
        }
        self.progress_epoch = self.progress_epoch.wrapping_add(1);
        let epoch = self.progress_epoch;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(50))
                    .await;
                let cont = this
                    .update(cx, |section, cx| {
                        if section.progress_epoch != epoch {
                            return false;
                        }
                        let needs = section
                            .voices
                            .iter()
                            .any(|v| !v.r#loop && v.duration_ms > 0);
                        if needs {
                            cx.notify();
                        }
                        needs
                    })
                    .unwrap_or(false);
                if !cont {
                    break;
                }
            }
        })
        .detach();
    }
}

impl Render for SoundboardSection {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = theme::resolve(None, window, cx);
        let muted = hsla(theme.muted_foreground);
        let ink = hsla(theme.foreground);
        let entity = cx.entity();
        let weak = entity.downgrade();

        let desc = description(
            self.session_active,
            self.monitor(),
            self.session_without_sounds,
        );
        let playing = !self.voices.is_empty();
        let stop_all = entity.clone();
        let stop_tooltip = self
            .disconnected
            .filter(|_| playing)
            .unwrap_or(words::STOP_ALL);
        // An outlined button, not ghost: it has to read as a button.
        let stop_button = Button::new("soundboard-stop-all")
            .variant(ButtonVariant::Outline)
            .size(ButtonSize::Xs)
            .disabled(!playing || self.disconnected.is_some())
            .tooltip(stop_tooltip)
            // Named by its words: the kit button names itself from `label`,
            // not from a child, so this read as an unnamed button (P341).
            .accessibility_label(words::STOP_ALL)
            .child(icon(IconName::Stop, 14., ink))
            .child(words::STOP_ALL)
            .on_click(move |_, _, cx| {
                stop_all.update(cx, |section, cx| section.stop_all(cx));
            });
        // Keep layout stable when idle (Electron `invisible`).
        let stop_action = div()
            .opacity(if playing { 1. } else { 0. })
            .when(!playing, |el| el.invisible())
            .child(stop_button);

        let mut section = PanelSection::new("studio-soundboard")
            .title(words::STUDIO_TITLE)
            .description_text(desc)
            .action(stop_action);

        if let Some(aux) = self.room_aux.as_ref() {
            section = section.child(room::render(
                aux,
                &self.room_routing,
                &self.room_sliders,
                weak.clone(),
                window,
                cx,
            ));
        }

        let sounds = self.sounds().to_vec();
        let voices: BTreeMap<String, SoundVoice> = voice_by_sound(&self.voices);
        let loaded = self.board_state == BoardState::Ready;

        if !sounds.is_empty() {
            section = section.child(pads::grid(
                &sounds,
                &voices,
                self.disconnected.is_some(),
                weak.clone(),
            ));
            if let Some(reason) = self.disconnected {
                section = section.child(div().type_scale(text::META).text_color(muted).child(
                    static_text_with_id(
                        "soundboard-disconnected-line",
                        soundboard::disconnected_line(reason),
                    ),
                ));
            }
        } else if !loaded {
            if self.disconnected.is_none() {
                match self.board_state {
                    BoardState::Failed => {
                        let retry = entity.clone();
                        section = section.child(
                            Empty::new().title(words::LOAD_FAILED).child(
                                Button::new("soundboard-retry")
                                    .label(words::RETRY)
                                    .variant(ButtonVariant::Outline)
                                    .on_click(move |_, _, cx| {
                                        retry.update(cx, |section, cx| {
                                            section.load_failures = 0;
                                            section.refresh(cx);
                                        });
                                    }),
                            ),
                        );
                    }
                    _ => {
                        let label = self.disconnected.unwrap_or(words::LOADING);
                        section = section.child(Empty::new().title(label));
                    }
                }
            } else {
                section =
                    section.child(Empty::new().title(self.disconnected.unwrap_or(words::LOADING)));
            }
        } else {
            let open = entity.clone();
            section = section.child(
                Empty::new().title(words::STUDIO_NO_SOUNDS).child(
                    Button::new("soundboard-add-in-sounds")
                        .variant(ButtonVariant::Outline)
                        .label(words::ADD_IN_SOUNDS)
                        .on_click(move |_, _, cx| {
                            open.update(cx, |_, cx| cx.emit(OpenPage::of(PageId::Sounds)));
                        }),
                ),
            );
        }

        div()
            .id("studio-soundboard-root")
            .relative()
            .flex()
            .flex_col()
            .w_full()
            .child(section)
    }
}

/// `SOUND_KEY_WIDGET_SELECTOR` (`lib/sound-keys.ts`) as GPUI key contexts:
/// a field or a list that types or picks with digits (text and number
/// fields, the time field, combobox, select and its open list, colour
/// picker), a slider (`role="slider"`: the kit's [`SLIDER_CONTEXT`]), and an
/// open popover, menu (a context menu's panel is outside any popover: the
/// kit's [`MENU_CONTEXT`]), dialog or sheet. A focused button owns no digit,
/// so a pad with focus still lets the keys through.
pub const SOUND_KEY_WIDGET_CONTEXTS: [&str; 12] = [
    "Input",
    "NumberInput",
    "TimeField",
    "Combobox",
    "Select",
    SELECT_CONTENT_CONTEXT,
    "ColorPicker",
    SLIDER_CONTEXT,
    "PopoverContent",
    MENU_CONTEXT,
    "Dialog",
    "Sheet",
];

/// `soundKeyBlocked`'s widget test over the focused element's path (P343):
/// a digit typed into a Studio field types, it never presses a pad.
pub fn sound_key_blocked_by_focus(contexts: &[KeyContext]) -> bool {
    contexts.iter().any(|context| {
        SOUND_KEY_WIDGET_CONTEXTS
            .iter()
            .any(|widget| context.contains(widget))
    })
}

/// Forwards Studio page digit keys into the soundboard (P343), unless the
/// focus is in something that takes the digit itself.
pub fn handle_key_down(
    section: &Entity<SoundboardSection>,
    event: &KeyDownEvent,
    window: &Window,
    cx: &mut gpui::App,
) -> bool {
    if sound_key_blocked_by_focus(&window.context_stack()) {
        return false;
    }
    section.update(cx, |section, cx| section.key_down(event, cx))
}

pub fn handle_key_up(
    section: &Entity<SoundboardSection>,
    event: &KeyUpEvent,
    cx: &mut gpui::App,
) -> bool {
    section.update(cx, |section, cx| section.key_up(event, cx))
}

pub fn release_held(section: &Entity<SoundboardSection>, cx: &mut gpui::App) {
    section.update(cx, |section, cx| section.release_held(cx));
}

#[cfg(test)]
mod key_guard_tests {
    use super::*;

    #[test]
    fn the_kit_names_its_slider_menu_and_select_list_as_the_guard_reads_them() {
        // The kit's own constants are the names in the guard's list, so a
        // rename in the kit can't quietly let digits through again.
        assert_eq!(SLIDER_CONTEXT, "Slider");
        assert_eq!(MENU_CONTEXT, "Menu");
        assert_eq!(SELECT_CONTENT_CONTEXT, "SelectContent");
        // A digit on a focused Studio slider (a gain fader) or in an open
        // context menu never presses a pad.
        assert!(sound_key_blocked_by_focus(&path(&[
            "Root",
            "StudioPage",
            "Slider"
        ])));
        assert!(sound_key_blocked_by_focus(&path(&[
            "Root",
            "StudioPage",
            "Menu"
        ])));
    }

    fn path(contexts: &[&str]) -> Vec<KeyContext> {
        contexts
            .iter()
            .map(|source| KeyContext::parse(source).expect("a key context"))
            .collect()
    }

    #[test]
    fn a_digit_typed_into_a_studio_field_never_presses_a_pad() {
        // The Studio page with a text field focused (gpui-base's input, and
        // its multi-line editor mode).
        assert!(sound_key_blocked_by_focus(&path(&[
            "Root",
            "StudioPage",
            "Input"
        ])));
        assert!(sound_key_blocked_by_focus(&path(&[
            "Root",
            "StudioPage",
            "Input mode=editor"
        ])));
        for widget in [
            "NumberInput",
            "TimeField",
            "Combobox",
            "Select",
            "SelectContent",
            "ColorPicker",
            "Slider",
            "PopoverContent",
            "Menu",
            "Dialog",
            "Sheet",
        ] {
            assert!(
                sound_key_blocked_by_focus(&path(&["Root", "StudioPage", widget])),
                "{widget}"
            );
        }
    }

    #[test]
    fn the_page_itself_or_a_focused_pad_lets_the_digit_through() {
        assert!(!sound_key_blocked_by_focus(&path(&["Root", "StudioPage"])));
        assert!(!sound_key_blocked_by_focus(&path(&[
            "Root",
            "StudioPage",
            "SegmentedControl"
        ])));
        assert!(!sound_key_blocked_by_focus(&[]));
    }
}
