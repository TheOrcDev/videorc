//! The Studio's scene reload rule (plan 260 S1.6s, from `videorc-rust`'s
//! plan 220 S3.1b): the parts that stand alone, which L1's preview feed
//! (`videorc-preview`, S1.7b) reads. The renderer reloads the scene its
//! capture config describes (`scene.load_from_capture_config`) 250 ms after
//! a change, and only while nothing else holds the scene
//! (`shouldReloadSceneFromCaptureConfig`,
//! `apps/desktop/src/renderer/src/lib/layout-transaction-policy.ts`). A run
//! in the preview smoke mode (`VIDEORC_SMOKE_PREVIEW_MOTION=1`) commits the
//! test pattern and the synthetic preview camera in place of the picks
//! (`smokePreviewCompositorCaptureConfig`, `lib/capture.ts`).
//!
//! `preview_scene_request` and `studio_scene_params`, which read the Studio's
//! snapshot, capture config and settings, come with the Studio area (S1.6a).

use std::time::Duration;

use serde_json::Value;
use videorc_protocol::{
    LayoutPreset, LayoutSettings, RecordingState, SceneConfigParams, SourceSelection,
};

use super::settings::{CaptureConfig, StudioSettings};
use super::{Connection, StudioSnapshot};
use crate::cameras::ids::say_off_at_start;
use crate::cameras::options::with_camera_looks;

/// The renderer's 250 ms between a change and the reload it runs.
pub const SCENE_RELOAD_DELAY: Duration = Duration::from_millis(250);

/// `smokePreviewCompositorCaptureConfig`'s camera.
pub const SMOKE_PREVIEW_CAMERA_ID: &str = "camera:synthetic-preview-smoke";

/// What `shouldReloadSceneFromCaptureConfig` reads.
#[derive(Debug, Clone, Copy)]
pub struct ReloadInput<'a> {
    pub connected: bool,
    /// The scene editor holds the scene (S3.3b); false until it lands.
    pub scene_edit_mode: bool,
    pub recording_state: &'a RecordingState,
    pub start_pending: bool,
    pub stop_pending: bool,
    /// Plan 212's performance check holds the session slot (S3.11a's Health
    /// action brings it); false until then.
    pub performance_check_running: bool,
}

/// `shouldReloadSceneFromCaptureConfig`: the capture config's scene may be
/// committed only while connected, outside the scene editor, with no start,
/// stop, check or session holding the scene.
pub fn should_reload_scene_from_capture_config(input: ReloadInput<'_>) -> bool {
    input.connected
        && !input.scene_edit_mode
        && !input.start_pending
        && !input.stop_pending
        && !input.performance_check_running
        && !matches!(
            input.recording_state,
            RecordingState::Starting
                | RecordingState::Recording
                | RecordingState::Streaming
                | RecordingState::Stopping
        )
}

/// `layoutPresetNeedsCamera`.
pub fn layout_preset_needs_camera(preset: &LayoutPreset) -> bool {
    matches!(
        preset,
        LayoutPreset::ScreenCamera
            | LayoutPreset::CameraOnly
            | LayoutPreset::SideBySide
            | LayoutPreset::VerticalCameraTop
            | LayoutPreset::VerticalCameraBottom
            | LayoutPreset::VerticalSplit
            | LayoutPreset::VerticalScreenCamera
            | LayoutPreset::VerticalCameraOnly
    ) || preset.shows_two_cameras()
}

/// `layoutPresetNeedsScreen`.
pub fn layout_preset_needs_screen(preset: &LayoutPreset) -> bool {
    matches!(
        preset,
        LayoutPreset::ScreenCamera
            | LayoutPreset::ScreenOnly
            | LayoutPreset::SideBySide
            | LayoutPreset::VerticalCameraTop
            | LayoutPreset::VerticalCameraBottom
            | LayoutPreset::VerticalSplit
            | LayoutPreset::VerticalScreenCamera
            | LayoutPreset::VerticalScreenOnly
    )
}

/// `smokePreviewCompositorCaptureConfig`'s sources: the test pattern, the
/// synthetic preview camera when the layout shows a camera, the microphone
/// as chosen; the screen and window picks never reach a smoke's preview.
pub fn smoke_preview_compositor_sources(
    sources: &SourceSelection,
    preset: &LayoutPreset,
) -> SourceSelection {
    SourceSelection {
        cameras: Vec::new(),
        screen_id: None,
        window_id: None,
        camera_id: layout_preset_needs_camera(preset).then(|| SMOKE_PREVIEW_CAMERA_ID.to_string()),
        microphone_id: sources.microphone_id.clone(),
        test_pattern: true,
    }
}

/// `cameraLookLayout`: the chosen camera's look from the settings
/// (`settings.cameraLooks`) replaces whatever look the layout held; no look
/// for that camera is the neutral one. Electron's `cameraOutputLayout` also
/// puts the camera's background (plan 258) and, after the D4 migration, its
/// key on the layout: [`camera_output_layout`] adds those on top.
pub fn camera_look_layout(
    layout: &LayoutSettings,
    camera_id: Option<&str>,
    studio: &StudioSettings,
) -> LayoutSettings {
    let mut layout = layout.clone();
    layout.camera_look = studio
        .camera_look(camera_id)
        .and_then(|look| serde_json::from_value(look).ok())
        .unwrap_or_default();
    layout
}

/// `cameraOutputLayout` on the typed layout: the camera's look
/// ([`camera_look_layout`]), then its background and, once the D4
/// migration settled, its key, through the output boundary
/// ([`super::camera_background::camera_output_layout`]). The session start
/// and the Preview's idle reload both send this.
pub fn camera_output_layout(
    layout: &LayoutSettings,
    sources: &SourceSelection,
    camera_name: Option<&str>,
    in_close_up: bool,
    studio: &StudioSettings,
    devices: &[videorc_protocol::Device],
) -> LayoutSettings {
    let camera_id = sources.camera_id.as_deref();
    let looked = camera_look_layout(layout, camera_id, studio);
    serde_json::to_value(&looked)
        .ok()
        .map(|layout| {
            super::camera_background::camera_output_layout(
                &layout,
                camera_id,
                camera_name,
                in_close_up,
                studio,
                devices,
            )
        })
        .map(|layout| with_camera_looks(&layout, &sources.cameras, studio, devices))
        .and_then(|layout| serde_json::from_value(layout).ok())
        .unwrap_or(looked)
}

/// `reloadSceneFromCaptureConfig`'s params: the capture config's sources,
/// layout (through the camera's output boundary, as Electron's
/// `captureConfig.layout` is) and video; the smoke mode's sources in a
/// preview smoke run. No background: [`preview_scene_request`] adds the
/// working scene's. `protected` is the app's current capture exclusion list
/// (plan 263 R3 gap 2): a reload that rebuilds the screen capture builds it
/// with the list, never without it, and the backend takes the list as said
/// (an empty one included).
pub fn studio_scene_params(
    capture: &CaptureConfig,
    studio: &StudioSettings,
    devices: &[videorc_protocol::Device],
    smoke_preview: bool,
    protected: &[u32],
) -> SceneConfigParams {
    let layout = camera_output_layout(
        &capture.layout,
        &capture.sources,
        capture.camera_name.as_deref(),
        capture.camera_in_close_up,
        studio,
        devices,
    );
    let sources = if smoke_preview {
        smoke_preview_compositor_sources(&capture.sources, &layout.layout_preset)
    } else {
        capture.sources.clone()
    };
    SceneConfigParams {
        sources,
        layout,
        video: Some(capture.video.clone()),
        background: None,
        protected_overlay_window_ids: protected.to_vec(),
        transition_ms: None,
    }
}

/// What the preview feed commits now: the Studio's scene while
/// [`should_reload_scene_from_capture_config`] holds, the settings have
/// loaded (a scene from the defaults would flash before the stored one) and
/// the working sources met the first device list (#2786: before that the
/// capture config can name no screen yet), `None` otherwise. The scene
/// editor and the performance check hold the scene. It wears the
/// working background, as Electron's `loadScene` sent `activeSceneBackground`:
/// without it every reload (at launch, 250 ms after each Stop) committed the
/// scene with no background, and a live background and its stage margin left
/// the Preview until the next Record or scene switch (owner report
/// 2026-11-26).
pub fn preview_scene_request(
    snapshot: &StudioSnapshot,
    smoke_preview: bool,
) -> Option<SceneConfigParams> {
    let allowed = snapshot.settings.hydrated
        && snapshot.sources.working_sources_reconciled
        && should_reload_scene_from_capture_config(ReloadInput {
            connected: matches!(snapshot.connection, Connection::Connected { .. }),
            scene_edit_mode: snapshot.scene_edit_mode,
            recording_state: &snapshot.session.status.state,
            start_pending: snapshot.session.start_pending,
            stop_pending: snapshot.session.stop_pending,
            performance_check_running: snapshot.performance.hold,
        });
    allowed.then(|| {
        let mut params = studio_scene_params(
            &snapshot.settings.capture,
            &snapshot.settings.studio,
            &snapshot.sources.devices.devices,
            smoke_preview,
            &snapshot.capture_exclusion.wanted,
        );
        say_off_at_start(
            &mut params.layout,
            &snapshot.settings.capture.sources,
            &snapshot.sources.devices.devices,
            &snapshot.settings.studio,
        );
        params.background = snapshot
            .scenes
            .working_background
            .as_ref()
            .and_then(|background| serde_json::from_value(background.clone()).ok());
        params
    })
}

/// A preview reload as `loadScene(config, config.sources)` keeps it: the
/// request, and the capture config's own layout and sources it was made
/// from, which are what its commit confirms as the working setup (D11).
/// The request's sources are not: they name no screen or camera, stand for
/// an absent id with `null` (which `normalizeSceneVisual` refuses as
/// "Invalid source identity"), and in the preview smoke mode are the test
/// pattern in place of the picks.
#[derive(Debug, Clone, PartialEq)]
pub struct PreviewReload {
    pub request: SceneConfigParams,
    pub layout: Value,
    pub sources: Value,
}

impl PreviewReload {
    /// The layout and sources a commit of `committed` confirms, or `None`
    /// when the feed committed another request than this one (the newer
    /// reload confirms its own).
    pub fn confirms(&self, committed: &SceneConfigParams) -> Option<(&Value, &Value)> {
        (committed.sources == self.request.sources && committed.layout == self.request.layout)
            .then_some((&self.layout, &self.sources))
    }
}

/// The reload the preview feed sent and the mark (`ReloadMark`) taken with
/// it, kept as one pair so a commit is confirmed only with the mark of the
/// request it answers. Both come from one snapshot
/// (`ScenesView::reload_mark`): a mark newer than the reload's sources reads
/// the scene being left's window as a pick made in the scene going on and
/// saves it there (the scene-window-switch probe, 2026-11-28: "Fixture
/// Alpha" kept "Fixture Beta"'s window and every switch back showed Beta).
#[derive(Debug, Clone)]
pub struct SentReload<M> {
    mark: M,
    reload: Option<PreviewReload>,
}

impl<M: Clone + PartialEq> SentReload<M> {
    pub fn new(mark: M, reload: Option<PreviewReload>) -> Self {
        Self { mark, reload }
    }

    /// A request goes out (or is confirmed again): its mark and reload
    /// change together.
    pub fn send(&mut self, mark: M, reload: Option<PreviewReload>) {
        self.mark = mark;
        self.reload = reload;
    }

    pub fn mark(&self) -> &M {
        &self.mark
    }

    pub fn reload(&self) -> Option<&PreviewReload> {
        self.reload.as_ref()
    }

    /// What the backend committing `committed` confirms: the mark taken with
    /// the request it answers, with that request's layout and sources. None
    /// for a commit of any other request (one a newer send replaced).
    pub fn confirms(&self, committed: &SceneConfigParams) -> Option<(M, Value, Value)> {
        let (layout, sources) = self.reload.as_ref()?.confirms(committed)?;
        Some((self.mark.clone(), layout.clone(), sources.clone()))
    }
}

/// [`preview_scene_request`] with the capture config it reads.
pub fn preview_scene_reload(
    snapshot: &StudioSnapshot,
    smoke_preview: bool,
) -> Option<PreviewReload> {
    preview_scene_request(snapshot, smoke_preview).map(|request| PreviewReload {
        request,
        layout: snapshot.settings.capture_doc["layout"].clone(),
        sources: snapshot.settings.capture_doc["sources"].clone(),
    })
}

/// A layout transaction's scene as the backend committed it, in the words
/// [`preview_scene_request`] uses once the Studio's settings have taken it.
#[derive(Debug, Clone, PartialEq)]
pub struct LayoutCommit {
    pub revision: u64,
    pub scene: SceneConfigParams,
}

impl LayoutCommit {
    /// The preview smoke mode requests its own sources for the same scene.
    fn for_preview(mut self, smoke_preview: bool) -> Self {
        if smoke_preview {
            self.scene.sources = smoke_preview_compositor_sources(
                &self.scene.sources,
                &self.scene.layout.layout_preset,
            );
        }
        self
    }
}

/// What a new look at the Studio's scene asks for ([`SceneFollow::next`]).
#[derive(Debug, Clone, PartialEq)]
pub enum FollowStep {
    /// Nothing changed, or a transaction is still settling.
    Nothing,
    /// A session, a start or a stop holds the scene now.
    Hold,
    /// The scene is the one this transaction committed: the backend shows
    /// it already, so it is not committed again.
    Adopt(LayoutCommit),
    /// The scene goes to the backend. `over`: the transaction commit the
    /// backend shows in its place, so a scene equal to the one sent before
    /// that commit still goes out.
    Send { over: Option<LayoutCommit> },
}

/// Which scenes a follower of the Studio sends. A layout transaction commits
/// its scene itself, and the settings take it a moment later: that one scene
/// is adopted. Adopted means equal to what the transaction committed, never
/// "the next change": taking any change within 3 s as the transaction's
/// swallowed a Camera Off, a Screen Off or another device picked after a
/// layout change that changed nothing (W128), and the source stayed in the
/// Preview and Videorc Camera. Whatever is not the transaction's scene is
/// sent, at the latest when the transaction ends.
#[derive(Debug, Default)]
pub struct SceneFollow {
    sent: Option<SceneConfigParams>,
    seen: u64,
    /// The newest transaction's commit, until a scene is held against it.
    open: Option<LayoutCommit>,
}

impl SceneFollow {
    /// Starts at `snapshot`, with its scene `sent` already on its way.
    pub fn new(snapshot: &StudioSnapshot, sent: Option<SceneConfigParams>) -> Self {
        let commit = snapshot.scenes.layout_commit.as_ref();
        Self::after(commit.map_or(0, |commit| commit.revision), sent)
    }

    fn after(seen: u64, sent: Option<SceneConfigParams>) -> Self {
        Self {
            sent,
            seen,
            open: None,
        }
    }

    /// The scene sent last didn't land: it goes out again.
    pub fn forget(&mut self) {
        self.sent = None;
    }

    /// What to do about `request`, the scene made from `snapshot`. The
    /// transaction's commit, whether it is still pending and the scene come
    /// from that one snapshot: a commit read apart from it can miss the
    /// transaction whose settings it already carries, and a scene change
    /// would be committed twice (its glide cut short).
    pub fn next(
        &mut self,
        snapshot: &StudioSnapshot,
        smoke_preview: bool,
        request: Option<&SceneConfigParams>,
    ) -> FollowStep {
        let scenes = &snapshot.scenes;
        let commit = scenes
            .layout_commit
            .as_ref()
            .filter(|commit| commit.revision > self.seen)
            .map(|commit| (**commit).clone().for_preview(smoke_preview));
        self.step(commit, request, scenes.transaction_pending)
    }

    /// `commit`: a transaction commit this follower has not seen.
    fn step(
        &mut self,
        commit: Option<LayoutCommit>,
        request: Option<&SceneConfigParams>,
        pending: bool,
    ) -> FollowStep {
        if let Some(commit) = commit {
            self.seen = commit.revision;
            self.open = Some(commit);
        }
        let Some(now) = request else {
            if !pending {
                self.open = None;
            }
            return match self.sent.take() {
                Some(_) => FollowStep::Hold,
                None => FollowStep::Nothing,
            };
        };
        let unchanged = self.sent.as_ref() == Some(now);
        match self.open.take() {
            Some(commit) if commit.scene == *now => {
                self.sent = Some(now.clone());
                FollowStep::Adopt(commit)
            }
            Some(commit) if unchanged && pending => {
                self.open = Some(commit);
                FollowStep::Nothing
            }
            None if unchanged => FollowStep::Nothing,
            over => {
                self.sent = Some(now.clone());
                FollowStep::Send { over }
            }
        }
    }
}

#[cfg(test)]
mod tests {

    fn reload(window: &str) -> PreviewReload {
        let sources = serde_json::json!({ "windowId": window });
        let layout = serde_json::json!({ "layoutPreset": "screen-only" });
        PreviewReload {
            request: SceneConfigParams {
                sources: SourceSelection {
                    cameras: Vec::new(),
                    screen_id: None,
                    window_id: Some(window.to_string()),
                    camera_id: None,
                    microphone_id: None,
                    test_pattern: false,
                },
                layout: videorc_protocol::default_layout_settings(),
                video: None,
                background: None,
                protected_overlay_window_ids: Vec::new(),
                transition_ms: None,
            },
            layout,
            sources,
        }
    }

    /// The race behind "Fixture Alpha" saved with Beta's window: the commit
    /// of the scene being left lands after the next request went out. It
    /// confirms nothing; the new request's commit confirms with its own mark.
    #[test]
    fn a_commit_confirms_only_with_the_mark_of_its_own_request() {
        let beta = reload("window:beta");
        let alpha = reload("window:alpha");
        let mut sent = SentReload::new(1_u64, Some(beta.clone()));
        assert_eq!(
            sent.confirms(&beta.request)
                .map(|(mark, _, sources)| (mark, sources)),
            Some((1, serde_json::json!({ "windowId": "window:beta" })))
        );
        // The switch to Alpha: a new mark and its request, together.
        sent.send(2, Some(alpha.clone()));
        assert!(
            sent.confirms(&beta.request).is_none(),
            "Beta's late commit must not confirm under Alpha's mark"
        );
        assert_eq!(
            sent.confirms(&alpha.request)
                .map(|(mark, _, sources)| (mark, sources)),
            Some((2, serde_json::json!({ "windowId": "window:alpha" })))
        );
        sent.send(3, None);
        assert!(sent.confirms(&alpha.request).is_none());
    }
    use super::*;

    fn input(state: &RecordingState) -> ReloadInput<'_> {
        ReloadInput {
            connected: true,
            scene_edit_mode: false,
            recording_state: state,
            start_pending: false,
            stop_pending: false,
            performance_check_running: false,
        }
    }

    /// `layout-transaction-policy.test.ts`'s reload cases.
    #[test]
    fn the_scene_reloads_only_while_nothing_holds_it() {
        assert!(should_reload_scene_from_capture_config(input(
            &RecordingState::Idle
        )));
        assert!(should_reload_scene_from_capture_config(input(
            &RecordingState::Failed
        )));
        for state in [
            RecordingState::Starting,
            RecordingState::Recording,
            RecordingState::Streaming,
            RecordingState::Stopping,
        ] {
            assert!(!should_reload_scene_from_capture_config(input(&state)));
        }
        let base = input(&RecordingState::Idle);
        for blocked in [
            ReloadInput {
                connected: false,
                ..base
            },
            ReloadInput {
                scene_edit_mode: true,
                ..base
            },
            ReloadInput {
                start_pending: true,
                ..base
            },
            ReloadInput {
                stop_pending: true,
                ..base
            },
            ReloadInput {
                performance_check_running: true,
                ..base
            },
        ] {
            assert!(!should_reload_scene_from_capture_config(blocked));
        }
    }

    /// `capture.test.ts`'s `smokePreviewCompositorCaptureConfig` cases.
    #[test]
    fn a_preview_smoke_shows_the_test_pattern_and_the_synthetic_camera() {
        let picks = SourceSelection {
            cameras: Vec::new(),
            screen_id: Some("screen:1".into()),
            window_id: Some("window:2".into()),
            camera_id: Some("camera:real".into()),
            microphone_id: Some("mic:1".into()),
            test_pattern: false,
        };
        let with_camera = smoke_preview_compositor_sources(&picks, &LayoutPreset::ScreenCamera);
        assert_eq!(
            with_camera.camera_id.as_deref(),
            Some(SMOKE_PREVIEW_CAMERA_ID)
        );
        assert_eq!(with_camera.microphone_id.as_deref(), Some("mic:1"));
        assert!(with_camera.test_pattern);
        assert!(with_camera.screen_id.is_none() && with_camera.window_id.is_none());
        let screen_only = smoke_preview_compositor_sources(&picks, &LayoutPreset::ScreenOnly);
        assert!(screen_only.camera_id.is_none());
        assert!(screen_only.test_pattern);
    }

    #[test]
    fn every_preset_says_what_it_needs() {
        use LayoutPreset::*;
        for preset in [
            ScreenCamera,
            SideBySide,
            VerticalCameraTop,
            VerticalCameraBottom,
            VerticalSplit,
            VerticalScreenCamera,
        ] {
            assert!(layout_preset_needs_camera(&preset), "{preset:?}");
            assert!(layout_preset_needs_screen(&preset), "{preset:?}");
        }
        for preset in [CameraOnly, VerticalCameraOnly] {
            assert!(layout_preset_needs_camera(&preset));
            assert!(!layout_preset_needs_screen(&preset));
        }
        for preset in [ScreenOnly, VerticalScreenOnly] {
            assert!(!layout_preset_needs_camera(&preset));
            assert!(layout_preset_needs_screen(&preset));
        }
    }

    /// Review of #1813: the Preview's idle reload goes through the camera's
    /// output boundary, as Electron's `captureConfig.layout` does: the
    /// camera's background, and its key once the D4 migration settled.
    #[test]
    fn the_idle_reload_carries_the_cameras_background_and_key() {
        let mut capture = CaptureConfig::default();
        capture.sources.camera_id = Some("camera-a".into());
        let blue = serde_json::json!({"mode": "blue", "blurPct": 70, "edges": "balanced"});
        let studio = StudioSettings::load(Some(&serde_json::Value::String(
            serde_json::json!({
                "cameraBackgrounds": {"camera-a": blue},
                "cameraBackgroundMigration": 1
            })
            .to_string(),
        )));
        let params = studio_scene_params(&capture, &studio, &[], false, &[]);
        assert!(params.layout.camera_background.is_some());
        assert!(params.layout.camera_chroma_key_enabled);
        assert_eq!(params.layout.camera_chroma_key_color, "#0000FF");
    }

    /// Owner report 2026-11-26: the idle reload (at launch, 250 ms after a
    /// Stop) committed the scene with no background, so a live background
    /// and its stage margin left the Preview. It wears the working
    /// background, as Electron's `loadScene` did; with none it sends none.
    /// Neon review 1 (plan 263 R3 gap 2): the reload carries the app's
    /// exclusion list as it is now, an empty one included, so a capture it
    /// rebuilds never drops Notes, the Stream Manager or the ring light, and
    /// never keeps a window that left the list.
    #[test]
    fn the_idle_reload_carries_the_exclusion_list_as_it_is() {
        let mut snapshot = super::super::test_support::ready_snapshot();
        snapshot.capture_exclusion.wanted = vec![40, 977];
        let request = preview_scene_request(&snapshot, false).expect("idle reloads");
        assert_eq!(request.protected_overlay_window_ids, vec![40, 977]);
        snapshot.capture_exclusion.wanted = Vec::new();
        let request = preview_scene_request(&snapshot, false).expect("idle reloads");
        assert!(request.protected_overlay_window_ids.is_empty());
    }

    #[test]
    fn the_idle_reload_wears_the_working_background() {
        let mut snapshot = super::super::test_support::ready_snapshot();
        let request = preview_scene_request(&snapshot, false).expect("idle reloads");
        assert_eq!(request.background, None);
        snapshot.scenes.working_background = Some(serde_json::json!({
            "assetId": "live-silk-satin",
            "managedAssetPath": "videorc-asset://background/live-silk-satin.webp",
            "fit": "fill",
            "scale": 100,
            "offsetX": 0,
            "offsetY": 0,
            "blurPx": 0,
            "dimPercent": 0,
            "saturationPercent": 100,
            "vignettePercent": 0,
            "visibilityPercent": 20,
            "live": {"id": "silk", "look": "satin", "motion": "calm"}
        }));
        let request = preview_scene_request(&snapshot, false).expect("idle reloads");
        let background = request.background.expect("the working background");
        assert_eq!(background.asset_id, "live-silk-satin");
        assert_eq!(background.visibility_percent, 20.0);
        assert!(background.live.is_some(), "the live spec rides along");
    }

    /// #2786: the bootstrap publishes the device list and the settings, then
    /// makes its other reads, and only then reconciles the working sources.
    /// A reload in that gap committed the stored sources (no screen yet), and
    /// a session that started in the gap recorded that empty scene in black.
    #[test]
    fn preview_scene_request_waits_for_the_first_source_reconcile() {
        let mut snapshot = super::super::test_support::ready_snapshot();
        snapshot.sources.working_sources_reconciled = false;
        assert!(
            preview_scene_request(&snapshot, false).is_none(),
            "no reload before the working sources meet the first device list"
        );

        snapshot.sources.working_sources_reconciled = true;
        assert!(preview_scene_request(&snapshot, false).is_some());
    }

    #[test]
    fn preview_scene_request_pauses_while_scene_edit_mode_is_on() {
        let mut snapshot = super::super::test_support::ready_snapshot();
        assert!(preview_scene_request(&snapshot, false).is_some());

        snapshot.scene_edit_mode = true;
        assert!(
            preview_scene_request(&snapshot, false).is_none(),
            "idle preview reload must pause while scene_edit_mode is true"
        );
    }

    /// `loadScene(config, config.sources)`: a reload confirms the capture
    /// config's own sources, which read as a scene visual. The request's
    /// protocol sources don't (a `null` id is "Invalid source identity"),
    /// so confirming those saved nothing and the scene on stream never took
    /// a screen pick such as the test pattern (L6's layout-source-loop red).
    #[test]
    fn a_reload_confirms_the_capture_configs_sources_not_the_requests() {
        use crate::scenes::model::{normalize_scene_visual, visual_sources};
        use serde_json::json;

        let doc = json!({
            "layout": {"layoutPreset": "screen-camera"},
            "sources": {"cameraId": "camera:1", "cameraName": "Camera", "testPattern": true},
        });
        let mut capture = CaptureConfig::default();
        capture.sources.camera_id = Some("camera:1".into());
        capture.sources.test_pattern = true;
        let request = studio_scene_params(&capture, &StudioSettings::default(), &[], false, &[]);
        let reload = PreviewReload {
            request: request.clone(),
            layout: doc["layout"].clone(),
            sources: doc["sources"].clone(),
        };

        let (layout, sources) = reload.confirms(&request).expect("its own commit");
        let visual = normalize_scene_visual(&json!({
            "layout": layout,
            "sources": visual_sources(sources),
            "background": null,
        }))
        .expect("the capture config's sources read");
        assert_eq!(visual["sources"]["testPattern"], json!(true));
        assert_eq!(visual["sources"]["cameraName"], json!("Camera"));

        let protocol = serde_json::to_value(&request.sources).unwrap();
        assert_eq!(
            normalize_scene_visual(&json!({
                "layout": layout,
                "sources": visual_sources(&protocol),
                "background": null,
            })),
            Err("Invalid source identity")
        );

        // The feed committed another request: the newer reload confirms its own.
        let mut other = request.clone();
        other.sources.test_pattern = false;
        assert_eq!(reload.confirms(&other), None);
        let mut moved = request;
        moved.layout.layout_preset = LayoutPreset::CameraOnly;
        assert_eq!(reload.confirms(&moved), None);
    }

    fn picks(screen: Option<&str>, camera: Option<&str>) -> SceneConfigParams {
        let mut scene = reload("window:none").request;
        scene.sources.window_id = None;
        scene.sources.screen_id = screen.map(str::to_string);
        scene.sources.camera_id = camera.map(str::to_string);
        scene
    }

    fn both() -> SceneConfigParams {
        picks(Some("screen:1"), Some("camera:1"))
    }

    fn commit(revision: u64, scene: &SceneConfigParams) -> Option<LayoutCommit> {
        Some(LayoutCommit {
            revision,
            scene: scene.clone(),
        })
    }

    fn sent(step: &FollowStep) -> bool {
        matches!(step, FollowStep::Send { .. })
    }

    #[test]
    fn a_new_scene_is_sent_once_and_again_after_a_session() {
        let mut follow = SceneFollow::after(0, None);
        assert_eq!(follow.step(None, None, false), FollowStep::Nothing);
        assert!(sent(&follow.step(None, Some(&both()), false)));
        assert_eq!(follow.step(None, Some(&both()), false), FollowStep::Nothing);
        assert_eq!(follow.step(None, None, false), FollowStep::Hold);
        assert!(sent(&follow.step(None, Some(&both()), false)));
        follow.forget();
        assert!(sent(&follow.step(None, Some(&both()), false)));
    }

    #[test]
    fn a_layout_transactions_own_scene_is_adopted_not_sent() {
        let mut follow = SceneFollow::after(0, Some(both()));
        let mut after = both();
        after.layout.layout_preset = LayoutPreset::CameraOnly;
        // Committed, not in the settings yet.
        assert_eq!(
            follow.step(commit(1, &after), Some(&both()), true),
            FollowStep::Nothing
        );
        assert_eq!(
            follow.step(None, Some(&after), true),
            FollowStep::Adopt(commit(1, &after).unwrap())
        );
        // Once: back and forth again is sent.
        assert!(sent(&follow.step(None, Some(&both()), false)));
        assert!(sent(&follow.step(None, Some(&after), false)));
    }

    /// W128: these stayed in the Preview and Videorc Camera.
    #[test]
    fn an_off_or_a_device_change_after_a_layout_change_is_sent() {
        let changes = [
            ("Camera Off", picks(Some("screen:1"), None)),
            ("Screen Off", picks(None, Some("camera:1"))),
            ("another camera", picks(Some("screen:1"), Some("camera:2"))),
            ("another screen", picks(Some("screen:2"), Some("camera:1"))),
        ];
        for (what, after) in changes {
            // The layout change changed nothing; it settled or not.
            for pending in [true, false] {
                let mut follow = SceneFollow::after(0, Some(both()));
                follow.step(commit(1, &both()), Some(&both()), true);
                assert!(
                    sent(&follow.step(None, Some(&after), pending)),
                    "{what}, pending {pending}"
                );
            }
            // Seen in one look with the commit.
            let mut follow = SceneFollow::after(0, Some(both()));
            assert!(
                sent(&follow.step(commit(1, &both()), Some(&after), true)),
                "{what} with the commit"
            );
            // The layout change is still settling.
            let mut moved = both();
            moved.layout.layout_preset = LayoutPreset::CameraOnly;
            let mut follow = SceneFollow::after(0, Some(both()));
            follow.step(commit(1, &moved), Some(&both()), true);
            assert!(
                sent(&follow.step(None, Some(&after), true)),
                "{what} before the settle"
            );
        }
    }

    /// The transaction switched the camera on; an Off before the follower
    /// looked again leaves the scene it sent last, which the backend no
    /// longer shows.
    #[test]
    fn an_off_back_to_the_scene_sent_last_is_sent() {
        let off = picks(Some("screen:1"), None);
        let mut follow = SceneFollow::after(0, Some(off.clone()));
        assert_eq!(
            follow.step(commit(1, &both()), Some(&off), true),
            FollowStep::Nothing
        );
        assert_eq!(
            follow.step(None, Some(&off), false),
            FollowStep::Send {
                over: commit(1, &both())
            }
        );
        assert_eq!(follow.step(None, Some(&off), false), FollowStep::Nothing);
    }

    #[test]
    fn a_commit_made_during_a_session_does_not_outlive_it() {
        let mut follow = SceneFollow::after(0, Some(both()));
        assert_eq!(follow.step(None, None, false), FollowStep::Hold);
        follow.step(commit(1, &both()), None, true);
        follow.step(None, None, false);
        assert_eq!(
            follow.step(None, Some(&both()), false),
            FollowStep::Send { over: None }
        );
    }
}
