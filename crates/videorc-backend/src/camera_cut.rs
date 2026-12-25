//! Plan 279 M3: `compositor.cameraCut`, the hot cut between open cameras.
//!
//! A cut changes which open camera the scene's main camera box shows, and
//! what belongs to it: its background and its green or blue screen. No capture
//! starts, stops or restarts, and the layout, the crop and the Lens stay the
//! box's. The program and the vertical scene are
//! rebound under one hold of the compositor, so every output that draws them
//! changes on the same tick. The Camera file of a running take keeps the
//! camera it started with.
//!
//! A recording whose picture is fixed refuses it like every other change of
//! scene, at the request (`ensure_scene_can_change`).
//!
//! A cut may ask for the camera's close-up (M11): the same cut, to a closer
//! framing. Between a camera and its own close-up only the framing changes, so
//! nothing about the camera is touched.
//!
//! A camera that is not running refuses the cut with a reason. A cut never
//! opens a camera and never shows black.
use std::sync::Arc;

use chrono::Utc;
use videorc_protocol::cameras::{CameraCloseUp, CameraCutRefusal, CameraCutResult};

use crate::live_layout::next_scene_revision;
use crate::preview_camera::{
    begin_capture_recovery_explicit_camera_configuration_mutation, frame_source_locked,
    reconcile_explicit_camera_configuration_change, source_identity_locked,
};
use crate::state::AppState;

/// [`cut_to`] a camera as the Lens frames it.
#[cfg(test)]
pub async fn cut_to_camera(
    state: &AppState,
    camera_id: &str,
) -> Result<CameraCutResult, CameraCutRefusal> {
    cut_to(state, camera_id, None).await
}

pub async fn cut_to(
    state: &AppState,
    camera_id: &str,
    close_up: Option<CameraCloseUp>,
) -> Result<CameraCutResult, CameraCutRefusal> {
    // A cut that is refused, or that asks for the picture already there, changes
    // nothing, a running recovery included.
    let committed = match check_cut(state, camera_id, close_up).await? {
        Change::Nothing(unchanged) => return Ok(unchanged),
        // The same camera goes on, and so does what repairs it.
        Change::Framing => commit_cut(state, camera_id, close_up, Change::Framing).await?,
        Change::Camera => None,
    };
    let committed = match committed {
        Some(committed) => committed,
        // Also when another camera came on air since the look above.
        None => {
            let mutation =
                begin_capture_recovery_explicit_camera_configuration_mutation(state).await;
            let result = commit_cut(state, camera_id, close_up, Change::Camera).await;
            // The camera on air changed by the creator's hand: a recovery of the
            // one before it no longer has anything to repair.
            mutation.finish();
            reconcile_explicit_camera_configuration_change(state).await;
            result?.expect("a cut that may change the camera is made or refused")
        }
    };
    let Committed { result, announce } = committed;
    if let Some(announce) = announce {
        crate::recording::note_live_sources_in_voice_take(state, &announce.scene, &announce.layout)
            .await;
        state.emit_event("scene.changed", announce.scene);
        state.emit_event("compositor.status", announce.status);
        if let Some(sources) = announce.sources {
            state.emit_event("session.sources.changed", sources);
        }
        state.emit_event("preview.camera.status", announce.camera);
        state.cameras.wake();
    }
    Ok(result)
}

enum Change {
    Nothing(CameraCutResult),
    /// The camera stays, in its close-up or out of it.
    Framing,
    Camera,
}

/// Whether the cut would be refused, and what it would change. A look only:
/// [`commit_cut`] asks everything again under its locks.
async fn check_cut(
    state: &AppState,
    camera_id: &str,
    close_up: Option<CameraCloseUp>,
) -> Result<Change, CameraCutRefusal> {
    let (key, camera) = state.cameras.running_entry(camera_id).await?;
    if state.cameras.lock_main().await.lent_to_talk_show {
        return Err(CameraCutRefusal::LentToTalkShow);
    }
    let compositor = state.compositor.lock().await;
    let Some(mut edit) = compositor.source_edit_snapshot() else {
        return Err(CameraCutRefusal::SceneHasNoCamera);
    };
    if edit.cut_main_camera(&key.id)? || !state.cameras.is_main(&camera) {
        return Ok(Change::Camera);
    }
    if edit.set_close_up(close_up) {
        return Ok(Change::Framing);
    }
    Ok(Change::Nothing(CameraCutResult {
        camera_id: key.id.clone(),
        changed: false,
        scene_revision: compositor.status.scene_revision.unwrap_or(0),
    }))
}

struct Committed {
    result: CameraCutResult,
    /// `None` when the camera already was the main one.
    announce: Option<Announce>,
}

struct Announce {
    scene: crate::protocol::Scene,
    layout: crate::protocol::LayoutSettings,
    status: crate::protocol::CompositorStatus,
    sources: Option<crate::live_source_switch::SessionSources>,
    camera: crate::protocol::PreviewCameraStatus,
}

/// `None`, with nothing changed, when only the framing `may` change and the
/// camera would have to as well.
async fn commit_cut(
    state: &AppState,
    camera_id: &str,
    close_up: Option<CameraCloseUp>,
    may: Change,
) -> Result<Option<Committed>, CameraCutRefusal> {
    // The same order as a source transaction: intents, commit, scene, camera,
    // compositor, coordinator.
    let mut intents = state.layout_intents.lock().await;
    let _commit = state.scene_commit.lock().await;
    let mut scene = state.scene.lock().await;
    if state.cameras.lock_main().await.lent_to_talk_show {
        return Err(CameraCutRefusal::LentToTalkShow);
    }
    // Asked under the commit lock, so no scene can change the answer; the
    // camera's own state is read again below, with its entry held.
    // From here on the camera goes by the id it is open under, which its
    // frames carry; a twin's new id would match none of them.
    let (key, camera) = state.cameras.running_entry(camera_id).await?;
    let camera_id = key.id.as_str();
    let slot = Arc::clone(&camera).lock_owned().await;
    let source = frame_source_locked(&slot).ok_or(CameraCutRefusal::NotReady)?;
    if source_identity_locked(&slot).is_none_or(|(live, _)| live != key)
        || !state.cameras.holds(&key, &camera)
    {
        return Err(CameraCutRefusal::NotReady);
    }
    let mut compositor = state.compositor.lock().await;
    let Some(mut edit) = compositor.source_edit_snapshot() else {
        return Err(CameraCutRefusal::SceneHasNoCamera);
    };
    let other_camera = edit.cut_main_camera(camera_id)? || !state.cameras.is_main(&camera);
    if other_camera && matches!(may, Change::Framing) {
        return Ok(None);
    }
    if !edit.set_close_up(close_up) && !other_camera {
        return Ok(Some(Committed {
            result: CameraCutResult {
                camera_id: camera_id.to_string(),
                changed: false,
                scene_revision: compositor.status.scene_revision.unwrap_or(0),
            },
            announce: None,
        }));
    }
    if other_camera {
        edit.dress(&state.cameras, camera_id);
    }
    let revision = next_scene_revision(
        compositor.status.scene_revision,
        u64::try_from(Utc::now().timestamp_millis()).unwrap_or(0),
    );
    *scene = edit.primary().clone();
    let layout = edit.layout().clone();
    let status = compositor.commit_camera_cut(state, edit, revision, source);
    // The D3D11 session reads the confirmed camera beside the scene, so both
    // change while it cannot read either.
    let sources = state
        .live_source_switch
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .camera_cut(camera_id);
    if let Some(latest) = intents.latest_sources.as_mut() {
        latest.camera_id = Some(camera_id.to_string());
    }
    state.cameras.cut_main(&camera, &key);
    let camera_status = slot.status.clone();
    // The camera's entry is free before a tick can look for it.
    drop(slot);
    drop(compositor);
    Ok(Some(Committed {
        result: CameraCutResult {
            camera_id: camera_id.to_string(),
            changed: true,
            scene_revision: revision,
        },
        announce: Some(Announce {
            scene: scene.clone(),
            layout,
            status,
            sources,
            camera: camera_status,
        }),
    }))
}

#[cfg(test)]
pub(crate) mod tests {
    use std::time::Duration;

    use videorc_protocol::cameras::{
        CamerasReadySetParams, CamerasStatus, PoolCameraState, ReadyCamera,
    };

    use super::*;
    use crate::camera_fixture::numbered_fixture_device_id;
    use crate::camera_pool::{cameras_status, set_ready_cameras};
    use crate::compositor::{update_compositor_scene, update_compositor_simulcast_scene};
    // Waits for the running camera on Windows too, where the public command
    // answers before it runs.
    use crate::preview_camera::start_preview_camera_and_wait as start_preview_camera;
    use crate::preview_camera::{shutdown_preview_camera, test_camera_generation};
    use crate::protocol::{
        CameraBackground, CameraBackgroundEdges, CameraBackgroundMode, CompositorSceneUpdateParams,
        LayoutPreset, PreviewCameraStartParams, SceneConfigParams, SourceSelection, VideoPreset,
        VideoSettings, default_layout_settings,
    };

    pub(crate) fn sources(camera_id: &str) -> SourceSelection {
        SourceSelection {
            cameras: Vec::new(),
            camera_id: Some(camera_id.to_string()),
            screen_id: None,
            window_id: None,
            microphone_id: None,
            test_pattern: false,
        }
    }

    fn video() -> VideoSettings {
        VideoSettings {
            preset: VideoPreset::Custom,
            width: 320,
            height: 180,
            fps: 30,
            bitrate_kbps: 1000,
        }
    }

    /// Cameras 1 and 2 ready and running, camera 1 on air in the program and
    /// in the vertical scene. Returns the state and both ids.
    pub(crate) async fn two_cameras_on_air() -> (AppState, String, String) {
        two_cameras_on_air_with(None).await
    }

    pub(crate) async fn two_cameras_on_air_with(
        background: Option<CameraBackground>,
    ) -> (AppState, String, String) {
        let (events, _) = tokio::sync::broadcast::channel(256);
        let state = AppState::new(
            "camera-cut-test-token".to_string(),
            1234,
            events,
            crate::storage::Database::open_in_memory_for_tests(),
        );
        let (first, second) = put_two_cameras_on_air(&state, background).await;
        (state, first, second)
    }

    /// [`two_cameras_on_air`] in a state of the caller's.
    pub(crate) async fn put_two_cameras_on_air(
        state: &AppState,
        background: Option<CameraBackground>,
    ) -> (String, String) {
        let (first, second) = (numbered_fixture_device_id(1), numbered_fixture_device_id(2));
        let params = |layout_preset| {
            let mut layout = default_layout_settings();
            layout.layout_preset = layout_preset;
            let scene = crate::scene::scene_from_capture_config(SceneConfigParams {
                transition_ms: None,
                sources: sources(&first),
                layout: layout.clone(),
                video: Some(video()),
                background: None,
                protected_overlay_window_ids: Vec::new(),
            });
            CompositorSceneUpdateParams {
                revision: 1,
                scene: Some(scene),
                layout,
                active_screen: None,
                transition_ms: None,
            }
        };
        update_compositor_scene(state, params(LayoutPreset::CameraOnly)).await;
        update_compositor_simulcast_scene(state, params(LayoutPreset::VerticalCameraOnly)).await;
        start_preview_camera(
            state.clone(),
            PreviewCameraStartParams {
                sources: sources(&first),
                layout: default_layout_settings(),
                video: video(),
                ffmpeg_path: Some("ffmpeg".to_string()),
            },
        )
        .await;
        set_ready_cameras(
            state,
            CamerasReadySetParams {
                cameras: [(&first, None), (&second, background)]
                    .into_iter()
                    .map(|(camera_id, background)| ReadyCamera {
                        camera_id: camera_id.clone(),
                        background,
                        ..ReadyCamera::default()
                    })
                    .collect(),
                video: video(),
                ffmpeg_path: Some("ffmpeg".to_string()),
                camera_off: false,
            },
        )
        .await
        .unwrap();
        for _ in 0..200 {
            let status = cameras_status(state).await;
            if status
                .cameras
                .iter()
                .filter(|camera| camera.state == PoolCameraState::Running)
                .count()
                == 2
            {
                return (first, second);
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!("the cameras never ran: {:?}", cameras_status(state).await);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_cut_makes_the_camera_the_main_one_and_restarts_none() {
        let (state, first, second) = two_cameras_on_air().await;
        let entries = [&first, &second].map(|id| state.cameras.entry_showing(Some(id.as_str())));
        let generations = [
            test_camera_generation(&entries[0]).await,
            test_camera_generation(&entries[1]).await,
        ];
        let mut events = state.events.subscribe();

        let cut = cut_to_camera(&state, &second).await.unwrap();
        assert!(cut.changed);
        assert_eq!(cut.camera_id, second);
        assert!(state.cameras.is_main(&entries[1]));
        assert_eq!(
            state.compositor.lock().await.status.scene_revision,
            Some(cut.scene_revision)
        );
        assert_eq!(
            crate::compositor::scene_camera_id(&*state.scene.lock().await).as_deref(),
            Some(second.as_str()),
            "the scene the app reads names the camera too"
        );
        let status = cameras_status(&state).await;
        assert_eq!(
            status
                .cameras
                .iter()
                .map(|camera| (camera.main, camera.on_stream))
                .collect::<Vec<_>>(),
            [(false, false), (true, true)]
        );
        let mut told = Vec::new();
        while let Ok(event) = events.try_recv() {
            told.push(event.event);
        }
        for event in [
            "scene.changed",
            "compositor.status",
            "preview.camera.status",
        ] {
            assert!(told.iter().any(|name| name == event), "{event}: {told:?}");
        }

        // Asking for the camera already on air does nothing.
        let again = cut_to_camera(&state, &second).await.unwrap();
        assert!(!again.changed);
        assert_eq!(again.scene_revision, cut.scene_revision);
        // And back.
        assert!(cut_to_camera(&state, &first).await.unwrap().changed);
        assert_eq!(
            generations,
            [
                test_camera_generation(&entries[0]).await,
                test_camera_generation(&entries[1]).await
            ],
            "a cut never opens a camera"
        );
        shutdown_preview_camera(&state).await;
    }

    /// A look at the cameras that began before a cut is never told after one
    /// that began after it: the list would name the camera that has just left.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn after_a_cut_nobody_is_told_that_the_camera_before_is_on_stream() {
        let (state, first, second) = two_cameras_on_air().await;
        let on_stream = |status: &CamerasStatus| -> Vec<String> {
            let cameras = status.cameras.iter().filter(|camera| camera.on_stream);
            cameras.map(|camera| camera.camera_id.clone()).collect()
        };
        let mut events = state.events.subscribe();
        let looks: Vec<_> = (0..6)
            .map(|_| {
                let state = state.clone();
                tokio::spawn(async move {
                    loop {
                        cameras_status(&state).await;
                        tokio::task::yield_now().await;
                    }
                })
            })
            .collect();
        for round in 0..60 {
            let camera_id = if round % 2 == 0 { &second } else { &first };
            cut_to_camera(&state, camera_id).await.unwrap();
            for _ in 0..5 {
                let told = on_stream(&cameras_status(&state).await);
                assert_eq!(told, [camera_id.as_str()], "round {round}: the answer");
            }
            let mut told = Vec::new();
            while let Ok(event) = events.try_recv() {
                if event.event == "cameras.status.changed" {
                    told.push(on_stream(&serde_json::from_value(event.payload).unwrap()));
                }
            }
            // The camera before may be told until the first word of the cut.
            told.dedup();
            assert!(told.len() <= 2, "round {round}: the events {told:?}");
            assert_eq!(told.last().unwrap(), &[camera_id.as_str()], "round {round}");
        }
        for look in looks {
            look.abort();
        }
        shutdown_preview_camera(&state).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_close_up_is_cut_like_a_camera_and_opens_nothing() {
        let (state, first, second) = two_cameras_on_air().await;
        let entries = [
            state.cameras.entry_showing(Some(first.as_str())),
            state.cameras.entry_showing(Some(second.as_str())),
        ];
        let generations = async || {
            [
                test_camera_generation(&entries[0]).await,
                test_camera_generation(&entries[1]).await,
            ]
        };
        let framings = async || {
            let compositor = state.compositor.lock().await;
            let edit = compositor.source_edit_snapshot().unwrap();
            edit.close_ups()
        };
        let before = generations().await;
        let recovery = state.capture_recovery_camera_mutation_epoch();
        let close = CameraCloseUp {
            zoom_pct: 160,
            offset_x: 55,
            offset_y: 0,
        };

        // The camera on air to its own close-up: the camera is not touched.
        let cut = cut_to(&state, &first, Some(close)).await.unwrap();
        assert!(cut.changed);
        assert_eq!(framings().await, [Some(close), Some(close)]);
        assert_eq!(state.capture_recovery_camera_mutation_epoch(), recovery);
        assert!(state.cameras.is_main(&entries[0]));
        let again = cut_to(&state, &first, Some(close)).await.unwrap();
        assert!(!again.changed && again.scene_revision == cut.scene_revision);

        // A refused one leaves it.
        let missing = numbered_fixture_device_id(3);
        assert_eq!(
            cut_to(&state, &missing, None).await,
            Err(CameraCutRefusal::NotReady)
        );
        assert_eq!(framings().await, [Some(close), Some(close)]);

        // Another camera comes whole, and back into the close-up in one cut.
        assert!(cut_to(&state, &second, None).await.unwrap().changed);
        assert_eq!(framings().await, [None, None]);
        assert!(cut_to(&state, &first, Some(close)).await.unwrap().changed);
        assert!(state.cameras.is_main(&entries[0]));
        assert_eq!(framings().await, [Some(close), Some(close)]);
        assert!(cut_to(&state, &first, None).await.unwrap().changed);
        assert_eq!(framings().await, [None, None]);

        assert_eq!(generations().await, before, "no camera was opened again");
        assert_eq!(cameras_status(&state).await.cameras.len(), 2);

        // Another camera came on air between the look and the commit: that is
        // no framing any more, and nothing is touched until it goes the long
        // way round.
        let revision = state.compositor.lock().await.status.scene_revision;
        let late = commit_cut(&state, &second, Some(close), Change::Framing).await;
        assert!(late.unwrap().is_none());
        assert_eq!(framings().await, [None, None]);
        assert_eq!(
            state.compositor.lock().await.status.scene_revision,
            revision
        );
        assert!(state.cameras.is_main(&entries[0]));
        shutdown_preview_camera(&state).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_refused_cut_says_why_and_changes_nothing() {
        let (state, first, second) = two_cameras_on_air().await;
        let revision = state.compositor.lock().await.status.scene_revision;
        let recovery = state.capture_recovery_camera_mutation_epoch();
        assert_eq!(
            cut_to_camera(&state, &numbered_fixture_device_id(3)).await,
            Err(CameraCutRefusal::NotReady)
        );
        #[cfg(debug_assertions)]
        for (forced, refusal) in [
            (PoolCameraState::Starting, CameraCutRefusal::Starting),
            (PoolCameraState::Paused, CameraCutRefusal::Paused),
            (PoolCameraState::Failed, CameraCutRefusal::Failed),
            (PoolCameraState::Closed, CameraCutRefusal::NotReady),
        ] {
            crate::camera_pool::force_state(&state, second.clone(), Some((forced, None))).await;
            assert_eq!(cut_to_camera(&state, &second).await, Err(refusal));
        }
        #[cfg(debug_assertions)]
        crate::camera_pool::force_state(&state, second.clone(), None).await;
        assert_eq!(
            state.compositor.lock().await.status.scene_revision,
            revision
        );
        assert_eq!(state.capture_recovery_camera_mutation_epoch(), recovery);
        assert!(
            state
                .cameras
                .is_main(&state.cameras.entry_showing(Some(first.as_str())))
        );

        // The talk show's room has the camera.
        state.cameras.lock_main().await.lent_to_talk_show = true;
        assert_eq!(
            cut_to_camera(&state, &second).await,
            Err(CameraCutRefusal::LentToTalkShow)
        );
        state.cameras.lock_main().await.lent_to_talk_show = false;
        // The camera already on air.
        assert!(!cut_to_camera(&state, &first).await.unwrap().changed);
        assert_eq!(
            state.capture_recovery_camera_mutation_epoch(),
            recovery,
            "none of them calls off a recovery"
        );
        shutdown_preview_camera(&state).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_cut_to_a_camera_with_an_effect_never_shows_its_room() {
        // Rule 4: the effect runs in the camera's own session, so its first
        // frame on air is the processed one or the cover.
        let (state, _, second) = two_cameras_on_air_with(Some(CameraBackground {
            mode: CameraBackgroundMode::Blur,
            blur_pct: 70,
            edges: CameraBackgroundEdges::Balanced,
            asset_id: None,
            key: None,
        }))
        .await;
        cut_to_camera(&state, &second).await.unwrap();
        let camera = state.cameras.main();
        let raw = crate::preview_camera::test_raw_frames_reach_consumers(&camera).await;
        assert!(!raw, "the effect was off on the camera's first tick on air");
        shutdown_preview_camera(&state).await;
    }

    fn background(mode: CameraBackgroundMode) -> CameraBackground {
        CameraBackground {
            mode,
            blur_pct: 70,
            edges: CameraBackgroundEdges::Balanced,
            asset_id: None,
            key: None,
        }
    }

    fn blur() -> CameraBackground {
        background(CameraBackgroundMode::Blur)
    }

    async fn shows_its_room(state: &AppState, camera_id: &str) -> bool {
        let camera = state.cameras.entry_showing(Some(camera_id));
        crate::preview_camera::test_raw_frames_reach_consumers(&camera).await
    }

    /// A camera's own blur, said in a layout of its own.
    async fn turn_blur_on(state: &AppState, camera_id: &str) {
        let mut layout = default_layout_settings();
        layout.camera_background = Some(blur());
        crate::preview_camera::apply_camera_background(state, Some(camera_id), &layout).await;
    }

    /// Any edit of a box: the scene on air, committed with the layout on air.
    async fn move_a_box(state: &AppState) {
        let mut scene = state.scene.lock().await.clone();
        scene.sources[0].transform.width = 0.9;
        crate::live_layout::commit_scene_with_current_layout(state, &scene)
            .await
            .unwrap();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn an_edit_after_a_cut_leaves_each_camera_its_own_background() {
        let (state, first, second) = two_cameras_on_air_with(Some(blur())).await;
        for _ in 0..2 {
            cut_to_camera(&state, &second).await.unwrap();
            assert!(!shows_its_room(&state, &second).await, "on the cut");
            move_a_box(&state).await;
            assert!(!shows_its_room(&state, &second).await, "after an edit");
            // And back: the first camera never had a blur, and gets none.
            cut_to_camera(&state, &first).await.unwrap();
            move_a_box(&state).await;
            assert!(shows_its_room(&state, &first).await);
            assert!(!shows_its_room(&state, &second).await, "off air");
        }
        shutdown_preview_camera(&state).await;
    }

    /// What a change does after the app has named the blur may take seconds, or
    /// fail. The camera has its blur from the start, not just the plain ground.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_blur_starts_with_the_word_and_not_with_the_change_it_came_with() {
        // A change of the scene, held before its commit, that never lands.
        let (state, first, _) = two_cameras_on_air().await;
        let mut layout = default_layout_settings();
        layout.layout_preset = LayoutPreset::CameraOnly;
        layout.camera_background = Some(blur());
        let held = state.scene_commit.lock().await;
        let change = {
            let (state, sources) = (state.clone(), sources(&first));
            let request = crate::protocol::SceneLayoutApplyParams {
                intent_id: None,
                simulcast_leg: false,
                retain_screen: None,
                vertical_leg_screen: None,
                config: SceneConfigParams {
                    transition_ms: None,
                    sources,
                    layout: layout.clone(),
                    video: Some(video()),
                    background: None,
                    protected_overlay_window_ids: Vec::new(),
                },
            };
            tokio::spawn(
                async move { crate::live_layout::apply_layout_preview(&state, request).await },
            )
        };
        let mut blurred = false;
        for _ in 0..200 {
            blurred = !shows_its_room(&state, &first).await;
            if blurred || change.is_finished() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(!change.is_finished(), "the commit is held");
        assert!(blurred, "before the commit");
        change.abort();
        drop(held);
        shutdown_preview_camera(&state).await;

        // A session that is refused: one runs already.
        let (state, first, _) = two_cameras_on_air().await;
        in_a_session(&state, &first).await;
        let mut params = crate::replay_buffer::replay_only_test_params();
        params.sources = sources(&first);
        params.layout = layout;
        assert!(
            crate::recording::start_session(state.clone(), params)
                .await
                .is_err()
        );
        assert!(!shows_its_room(&state, &first).await, "a refused session");
        shutdown_preview_camera(&state).await;
    }

    /// The scene's main camera isn't running, so the other one is the main
    /// entry. The layout on air is not that one's: its Off never waits for it.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn an_off_for_the_other_camera_of_a_scene_never_waits() {
        let (state, first, second) = two_cameras_on_air().await;
        let mut layout = default_layout_settings();
        layout.layout_preset = LayoutPreset::DualSplit;
        let mut named = sources("camera:not-connected");
        named.cameras = vec![first.clone()];
        let scene = crate::scene::scene_from_capture_config(SceneConfigParams {
            transition_ms: None,
            sources: named,
            layout: layout.clone(),
            video: Some(video()),
            background: None,
            protected_overlay_window_ids: Vec::new(),
        });
        let params = CompositorSceneUpdateParams {
            revision: 2,
            scene: Some(scene),
            layout,
            active_screen: None,
            transition_ms: None,
        };
        update_compositor_scene(&state, params).await;
        let in_use = crate::compositor::cameras_in_use(&state).await;
        assert_eq!(in_use.on_air, ["camera:not-connected", first.as_str()]);

        turn_blur_on(&state, &first).await;
        assert!(!shows_its_room(&state, &first).await);
        let off = background(CameraBackgroundMode::Off);
        let ready = |camera_id: &str, background| ReadyCamera {
            camera_id: camera_id.to_string(),
            background,
            ..ReadyCamera::default()
        };
        let list = CamerasReadySetParams {
            cameras: vec![ready(&first, Some(off)), ready(&second, None)],
            video: video(),
            ffmpeg_path: Some("ffmpeg".to_string()),
            camera_off: false,
        };
        set_ready_cameras(&state, list).await.unwrap();
        assert!(
            state
                .cameras
                .is_main(&state.cameras.entry_showing(Some(&first)))
        );
        assert!(shows_its_room(&state, &first).await, "the app said Off");
        shutdown_preview_camera(&state).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_scene_without_a_camera_takes_no_background_off() {
        let (state, first, second) = two_cameras_on_air().await;
        turn_blur_on(&state, &first).await;
        // The scene is made for the second camera, which has none.
        let mut layout = default_layout_settings();
        layout.layout_preset = LayoutPreset::ScreenOnly;
        let scene = crate::scene::scene_from_capture_config(SceneConfigParams {
            transition_ms: None,
            sources: sources(&second),
            layout: layout.clone(),
            video: Some(video()),
            background: None,
            protected_overlay_window_ids: Vec::new(),
        });
        assert_eq!(crate::compositor::scene_camera_id(&scene), None);
        crate::live_layout::commit_idle_scene_with_layout(
            &state,
            &scene,
            layout,
            None,
            &sources(&second),
        )
        .await
        .unwrap();
        assert!(!shows_its_room(&state, &first).await);
        assert!(shows_its_room(&state, &second).await);
        shutdown_preview_camera(&state).await;
    }

    /// A session whose camera can be changed in Sources. The screens and
    /// cameras of its scene are the ones on air.
    async fn in_a_session(state: &AppState, camera_id: &str) {
        *state.recording.lock().await = Some(crate::recording::test_active_recording_stub("picks"));
        let devices = [1, 2, 3, 4].map(|number| crate::protocol::Device {
            app: None,
            window_title: None,
            display_uuid: None,
            alternate_id: None,
            builtin: None,
            only_known_display: None,
            id: numbered_fixture_device_id(number),
            name: format!("Fixture {number}"),
            kind: crate::protocol::DeviceKind::Camera,
            status: crate::protocol::DeviceStatus::Available,
            detail: None,
            width: None,
            height: None,
        });
        let mut coordinator = state.live_source_switch.lock().unwrap();
        coordinator.start("picks".into(), sources(camera_id));
        coordinator.enable_video();
        coordinator.observe_devices(&devices);
    }

    /// The camera picked in Sources, with what the app says of it.
    async fn pick(
        state: &AppState,
        camera_id: &str,
        camera: Option<crate::live_source_switch::PickedCamera>,
    ) {
        use crate::live_source_switch::{SourceKind, SourceSwitchParams, SwitchStage};
        let revision = crate::live_source_switch::get(state, "picks")
            .await
            .unwrap()
            .source_revision;
        let answer = crate::live_source_switch::switch(
            state,
            SourceSwitchParams {
                session_id: "picks".into(),
                request_id: format!("pick-{revision}"),
                expected_source_revision: revision,
                kind: SourceKind::Camera,
                device_id: Some(camera_id.to_string()),
                protected_overlay_window_ids: Vec::new(),
                camera,
            },
        )
        .await
        .expect("session.source.switch");
        let operation = answer.last_operation.expect("a receipt");
        assert_eq!(operation.stage, SwitchStage::Applied, "{operation:?}");
        assert_eq!(answer.confirmed.camera_id.as_deref(), Some(camera_id));
    }

    fn says(
        background: Option<CameraBackground>,
    ) -> Option<crate::live_source_switch::PickedCamera> {
        Some(crate::live_source_switch::PickedCamera { background })
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_picked_camera_has_its_own_background_ready_or_not() {
        let (state, first, second) = two_cameras_on_air_with(Some(blur())).await;
        let third = numbered_fixture_device_id(3);
        in_a_session(&state, &first).await;
        // A ready one, from a camera without a background.
        pick(&state, &second, says(Some(blur()))).await;
        assert!(!shows_its_room(&state, &second).await, "ready");
        move_a_box(&state).await;
        assert!(
            !shows_its_room(&state, &second).await,
            "ready, after an edit"
        );
        // Back, from a blurred one: no blur comes with it.
        pick(&state, &first, says(None)).await;
        assert!(shows_its_room(&state, &first).await);
        assert!(!shows_its_room(&state, &second).await, "off air");
        // One that was not open.
        pick(&state, &third, says(Some(blur()))).await;
        assert!(!shows_its_room(&state, &third).await, "not ready");
        move_a_box(&state).await;
        assert!(
            !shows_its_room(&state, &third).await,
            "not ready, after an edit"
        );
        shutdown_preview_camera(&state).await;
    }

    /// Most people use no background: whatever brings such a camera on air, its
    /// own picture is there at once, on every system.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_camera_without_an_effect_is_never_covered_on_air() {
        let (state, first, second) = two_cameras_on_air().await;
        state.cameras.test_run_effects_here();
        let [third, fourth] = [3, 4].map(numbered_fixture_device_id);
        in_a_session(&state, &first).await;
        let appears = async |camera_id: &str, how: &str| {
            assert!(shows_its_room(&state, camera_id).await, "{how}");
            let source =
                crate::preview_camera::camera_frame_source_showing(&state, Some(camera_id))
                    .await
                    .expect("a running camera");
            let (frame, _) = source.latest_frame_blocking().expect("a frame");
            let ground = crate::preview_camera::effect_stage::NEUTRAL_GROUND_BGRA;
            let covered = frame.bytes.as_chunks::<4>().0.iter().all(|p| *p == ground);
            assert!(!covered, "{how}: covered");
        };
        appears(&first, "launch").await;
        appears(&second, "a ready one, or a second box").await;
        cut_to_camera(&state, &second).await.unwrap();
        appears(&second, "a cut").await;
        move_a_box(&state).await;
        appears(&second, "an edit").await;
        // Not open until now, and the app says that nothing is saved for it.
        pick(&state, &third, says(None)).await;
        appears(&third, "a pick").await;
        let off = background(CameraBackgroundMode::Off);
        pick(&state, &first, says(Some(off))).await;
        appears(&first, "a pick with Off").await;
        // Nobody says anything of a camera nobody knows: a fault of the app,
        // which the log names, and still no reason to cover it.
        assert!(!state.cameras.test_is_known(&fourth));
        pick(&state, &fourth, None).await;
        appears(&fourth, "a pick without a word").await;
        // A saved scene, committed with a layout of its own, after the session.
        *state.recording.lock().await = None;
        let mut scene = state.scene.lock().await.clone();
        scene.sources[0].device_id = Some(second.clone());
        crate::live_layout::commit_idle_scene_with_layout(
            &state,
            &scene,
            default_layout_settings(),
            None,
            &sources(&second),
        )
        .await
        .unwrap();
        appears(&second, "a saved scene").await;
        shutdown_preview_camera(&state).await;
    }

    /// Green and blue screen, and Hide edges, are drawn from the layout.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_green_screen_goes_with_its_camera_on_a_cut_and_on_a_pick() {
        let hide_edges = crate::protocol::CameraKeyEdges {
            left_pct: 7,
            ..Default::default()
        };
        let green = CameraBackground {
            key: Some(crate::protocol::CameraBackgroundKey {
                similarity_pct: 31,
                smoothness_pct: 12,
                spill_pct: 9,
                hide_edges,
            }),
            ..background(CameraBackgroundMode::Green)
        };
        let (state, first, second) = two_cameras_on_air_with(Some(green.clone())).await;
        in_a_session(&state, &first).await;
        let keyed = async || {
            let compositor = state.compositor.lock().await;
            let edit = compositor.source_edit_snapshot().unwrap();
            let on_air = compositor.status.scene_layout.clone().unwrap();
            let layouts: Vec<_> = edit.legs().map(|(_, layout)| layout.clone()).collect();
            assert_eq!(layouts.len(), 2, "the program and the vertical scene");
            let keys = layouts.iter().chain([&on_air]).map(|layout| {
                assert_eq!(
                    layout.camera_background.is_some(),
                    layout.camera_chroma_key_enabled
                );
                layout.camera_chroma_key_enabled.then_some((
                    layout.camera_chroma_key_similarity_pct,
                    layout.camera_chroma_key_edges,
                ))
            });
            let keys: Vec<_> = keys.collect();
            assert!(keys.iter().all(|key| *key == keys[0]), "{keys:?}");
            keys[0]
        };
        let on = Some((31, hide_edges));
        assert_eq!(keyed().await, None);
        cut_to_camera(&state, &second).await.unwrap();
        assert_eq!(keyed().await, on, "a cut to it");
        cut_to_camera(&state, &first).await.unwrap();
        assert_eq!(keyed().await, None, "a cut away");
        pick(&state, &second, says(Some(green))).await;
        assert_eq!(keyed().await, on, "a pick of it");
        assert!(
            shows_its_room(&state, &second).await,
            "no effect runs for it"
        );
        pick(&state, &first, says(None)).await;
        assert_eq!(keyed().await, None, "a pick of another");
        shutdown_preview_camera(&state).await;
    }
}
