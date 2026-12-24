//! Plan 279 M3: what every output draws on the tick after a cut. The cameras
//! are the numbered fixtures, running through the whole start path.
use super::*;
use crate::camera_cut::cut_to_camera;
use crate::camera_cut::tests::two_cameras_on_air;
use videorc_protocol::cameras::CameraCutRefusal;

const WIDTH: u32 = 320;
const HEIGHT: u32 = 180;

struct Outputs {
    program: CompositorFrameStore,
    vertical: CompositorFrameStore,
    camera_file: CompositorFrameStore,
}

async fn outputs(state: &AppState) -> Outputs {
    let store = || Arc::new(StdMutex::new(FrameStore::new(2)));
    let iso = CompositorSourceIsoFrameStores {
        batches: Arc::new(source_iso_batch::SourceIsoBatchStore::default()),
        screen: store(),
        camera: store(),
        camera_size: (WIDTH, HEIGHT),
    };
    let mut compositor = state.compositor.lock().await;
    compositor.stream_frame_store = Some(store());
    compositor.source_iso_frame_stores = Some(iso.clone());
    // The Camera file records the session's selected camera.
    let camera_id = scene_camera_ids(compositor.scene.as_ref())
        .next()
        .map(ToString::to_string);
    for snapshot in [&mut compositor.scene].into_iter().flatten() {
        snapshot.selected_sources = Some(crate::protocol::SourceSelection {
            cameras: Vec::new(),
            screen_id: None,
            window_id: None,
            camera_id: camera_id.clone(),
            microphone_id: None,
            test_pattern: false,
        });
    }
    Outputs {
        program: compositor.frame_store.clone(),
        vertical: compositor.stream_frame_store.clone().unwrap(),
        camera_file: iso.camera,
    }
}

fn tick(
    state: &AppState,
    sequence: u64,
    sources: &mut CompositorLiveSources,
    cache: &mut CompositorRenderCache,
) {
    publish_compositor_frame(
        state,
        "camera-cut-test",
        sequence,
        WIDTH,
        HEIGHT,
        sources,
        cache,
        None,
        CompositorFrameConsumer::RawYuvEncoder,
        Some(CompositorAuxiliaryOutput {
            width: HEIGHT,
            height: WIDTH,
            frame_consumer: CompositorFrameConsumer::RawYuvEncoder,
            composes_simulcast_scene: true,
        }),
        None,
        Some(CompositorSourceIsoOutput {
            width: WIDTH,
            height: HEIGHT,
            camera_width: WIDTH,
            camera_height: HEIGHT,
            frame_consumer: CompositorFrameConsumer::RawYuvEncoder,
        }),
        None,
        None,
        false,
        false,
        false,
        false,
        false,
        false,
        ChatOverlayLegs::OFF,
        LiveBackgroundLeg::unmeasured(&mut None),
        ProgramLeg::off(&mut ProgramLegState::default()),
    );
}

/// Which numbered fixture a frame shows, by its chroma a quarter down the
/// middle; `None` for black or anything else.
fn camera_in(store: &CompositorFrameStore) -> Option<usize> {
    camera_at(store, 0.5)
}

/// [`camera_in`], that far across the frame.
fn camera_at(store: &CompositorFrameStore, across: f64) -> Option<usize> {
    let frame = store.lock().unwrap().latest()?;
    let (width, height) = (frame.width as usize, frame.height as usize);
    let at = (height / 8) * (width / 2) + (across * (width / 2) as f64) as usize;
    let (u, v) = (
        frame.bytes[width * height + at],
        frame.bytes[width * height + (width / 2) * (height / 2) + at],
    );
    match (u, v) {
        (_, 170..) => Some(1),
        (..=115, ..=100) => Some(2),
        _ => None,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_cut_lands_on_every_output_on_the_same_tick_and_never_shows_black() {
    let (state, first, second) = two_cameras_on_air().await;
    let outputs = outputs(&state).await;
    let mut sources = CompositorLiveSources::default();
    let mut cache = CompositorRenderCache::refresh_initial(&state).await;
    let mut sequence = 1;
    tick(&state, sequence, &mut sources, &mut cache);
    assert_eq!(camera_in(&outputs.program), Some(1));
    assert_eq!(camera_in(&outputs.vertical), Some(1));
    assert_eq!(camera_in(&outputs.camera_file), Some(1));

    for round in 0..10 {
        let (camera_id, number) = if round % 2 == 0 {
            (&second, 2)
        } else {
            (&first, 1)
        };
        cut_to_camera(&state, camera_id).await.unwrap();
        // Someone reads the camera's status on the very tick that has to show
        // it for the first time, and the camera's that has just left the box.
        let mut reading = Vec::new();
        for entry in state.cameras.entries() {
            reading.push(entry.lock_owned().await);
        }
        // A tick that finds the compositor taken (the keeper asks it which
        // cameras are shown) draws the scene before the cut once more, on
        // every output.
        let before = Some(3 - number);
        for _ in 0..50 {
            sequence += 1;
            tick(&state, sequence, &mut sources, &mut cache);
            if camera_in(&outputs.program) != before {
                break;
            }
            assert_eq!(camera_in(&outputs.vertical), before, "round {round}");
            assert_eq!(camera_in(&outputs.camera_file), Some(1), "round {round}");
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        drop(reading);
        assert_eq!(
            (camera_in(&outputs.program), camera_in(&outputs.vertical)),
            (Some(number), Some(number)),
            "round {round}"
        );
        assert_eq!(
            camera_in(&outputs.camera_file),
            Some(1),
            "round {round}: the Camera file keeps its camera"
        );
        // The strip says who viewers see; being recorded is not that.
        let status = crate::camera_pool::cameras_status(&state).await;
        let on_stream: Vec<_> = status
            .cameras
            .iter()
            .filter(|camera| camera.on_stream)
            .map(|camera| &camera.camera_id)
            .collect();
        assert_eq!(on_stream, [camera_id], "round {round}");
    }
    crate::preview_camera::shutdown_preview_camera(&state).await;
}

/// How wide the fixture's band of black and white blocks is, as a part of the
/// frame: closer is wider.
fn band_width(store: &CompositorFrameStore) -> f64 {
    let frame = store.lock().unwrap().latest().unwrap();
    let (width, height) = (frame.width as usize, frame.height as usize);
    let ground = i32::from(frame.bytes[width * (height / 2)]);
    let hits: Vec<usize> = (0..width * height)
        .filter(|at| (i32::from(frame.bytes[*at]) - ground).abs() > 40)
        .map(|at| at % width)
        .collect();
    let (first, last) = (hits.iter().min().unwrap(), hits.iter().max().unwrap());
    (last - first + 1) as f64 / width as f64
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_close_up_reaches_every_output_on_one_tick_but_never_the_camera_file() {
    let (state, first, second) = two_cameras_on_air().await;
    let outputs = outputs(&state).await;
    let mut sources = CompositorLiveSources::default();
    let mut cache = CompositorRenderCache::refresh_initial(&state).await;
    let widths = || [&outputs.program, &outputs.vertical, &outputs.camera_file].map(band_width);
    let mut sequence = 1;
    tick(&state, sequence, &mut sources, &mut cache);
    let wide = widths();
    let close = videorc_protocol::cameras::CameraCloseUp {
        zoom_pct: 125,
        offset_x: 0,
        offset_y: 0,
    };
    for round in 0..6 {
        let (close_up, zoom, before) = if round % 2 == 0 {
            (Some(close), 1.25, 1.0)
        } else {
            (None, 1.0, 1.25)
        };
        crate::camera_cut::cut_to(&state, &first, close_up)
            .await
            .unwrap();
        let mut now = widths();
        // A tick that finds the compositor taken draws the one before again.
        for _ in 0..50 {
            sequence += 1;
            tick(&state, sequence, &mut sources, &mut cache);
            now = widths();
            let shown = now[0] / wide[0];
            if (shown - zoom).abs() < 0.05 {
                break;
            }
            // A cut, not a glide.
            assert!((shown - before).abs() < 0.05, "round {round}: {shown}");
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        for (name, now, wide, zoom) in [
            ("program", now[0], wide[0], zoom),
            ("vertical", now[1], wide[1], zoom),
            ("Camera file", now[2], wide[2], 1.0),
        ] {
            let zoom = (wide * zoom).min(1.0) / wide;
            assert!(
                (now / wide - zoom).abs() < 0.05,
                "round {round}: {name} {now} was {wide}"
            );
        }
        assert_eq!(camera_in(&outputs.program), Some(1), "round {round}");
    }
    // The Camera file keeps a camera only once a cut took it off air.
    assert!(state.compositor.lock().await.iso_camera_id().is_none());
    crate::camera_cut::cut_to(&state, &second, None)
        .await
        .unwrap();
    assert_eq!(
        state.compositor.lock().await.iso_camera_id(),
        Some(first.as_str())
    );
    crate::preview_camera::shutdown_preview_camera(&state).await;
}

/// The Windows D3D11 session draws `source_render_edit`, not the tick's scene.
#[tokio::test]
async fn the_windows_session_draws_the_close_up_in_both_scenes() {
    let (state, first, _) = two_cameras_on_air().await;
    let close = videorc_protocol::cameras::CameraCloseUp {
        zoom_pct: 200,
        offset_x: 0,
        offset_y: 0,
    };
    crate::camera_cut::cut_to(&state, &first, Some(close))
        .await
        .unwrap();
    let compositor = state.compositor.lock().await;
    let edit = compositor.source_edit_snapshot().unwrap();
    let main_width = |scene: &Scene| {
        let main = scene
            .sources
            .iter()
            .find(|source| is_main_camera_source(source));
        crate::focus_zoom::VisibleArea::of(&main.unwrap().transform).width
    };
    let wide: Vec<f64> = edit.scenes().map(main_width).collect();
    let (drawn, _) = compositor.focus_zoomed_render_edit(&state, edit);
    let drawn: Vec<f64> = drawn.scenes().map(main_width).collect();
    assert_eq!(wide.len(), 2);
    for (wide, drawn) in wide.iter().zip(&drawn) {
        assert!((drawn - wide / 2.0).abs() < 1e-9, "{wide} {drawn}");
    }
    drop(compositor);
    crate::preview_camera::shutdown_preview_camera(&state).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_cut_during_a_scene_change_lands_on_the_scene_it_goes_to() {
    let (state, _, second) = two_cameras_on_air().await;
    let (from, started_at) = {
        let mut compositor = state.compositor.lock().await;
        let mut from = compositor.scene.clone().unwrap().scene.unwrap();
        from.sources[0].transform.width = 0.5;
        let started_at = Instant::now();
        compositor.scene_transition = Some(SceneTransition {
            from: from.clone(),
            started_at,
            duration: Duration::from_secs(10),
            matches: None,
        });
        (from, started_at)
    };
    cut_to_camera(&state, &second).await.unwrap();
    let compositor = state.compositor.lock().await;
    let transition = compositor.scene_transition.as_ref().expect("it goes on");
    assert_eq!(transition.from, from);
    let gliding = snapshot_with_transition(
        compositor.scene.clone(),
        Some(transition),
        started_at + Duration::from_secs(5),
    )
    .unwrap()
    .scene
    .unwrap();
    assert_eq!(gliding.sources[0].device_id, Some(second));
    let width = gliding.sources[0].transform.width;
    assert!((0.51..0.99).contains(&width), "still gliding at {width}");
    drop(compositor);
    crate::preview_camera::shutdown_preview_camera(&state).await;
}

fn two_camera_config(
    preset: LayoutPreset,
    main: &str,
    others: &[&str],
) -> crate::protocol::SceneLayoutApplyParams {
    let mut layout = crate::protocol::default_layout_settings();
    layout.layout_preset = preset;
    serde_json::from_value(serde_json::json!({
        "sources": { "cameraId": main, "cameras": others },
        "layout": layout,
        "video": {
            "preset": "tutorial-1440p30",
            "width": 320,
            "height": 180,
            "fps": 30,
            "bitrateKbps": 1000
        }
    }))
    .unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_scene_shows_two_cameras_each_in_its_own_box() {
    let (state, first, second) = two_cameras_on_air().await;
    let outputs = outputs(&state).await;
    let missing = crate::camera_fixture::numbered_fixture_device_id(4);
    // A camera that is not open is left out; the scene still goes on.
    let applied = crate::live_layout::apply_layout_preview(
        &state,
        two_camera_config(LayoutPreset::DualSplit, &first, &[&missing, &second]),
    )
    .await
    .unwrap();
    assert_eq!(applied.scene.sources.len(), 2);
    assert_eq!(applied.scene.sources[1].device_id, Some(second.clone()));

    let mut sources = CompositorLiveSources::default();
    let mut cache = CompositorRenderCache::refresh_initial(&state).await;
    tick(&state, 1, &mut sources, &mut cache);
    assert_eq!(camera_at(&outputs.program, 0.25), Some(1));
    assert_eq!(camera_at(&outputs.program, 0.75), Some(2));
    let status = crate::camera_pool::cameras_status(&state).await;
    assert!(status.cameras.iter().all(|camera| camera.on_stream));

    // Picture in picture: a cut changes the full picture and never the inset.
    crate::live_layout::apply_layout_preview(
        &state,
        two_camera_config(LayoutPreset::CameraPip, &first, &[&second]),
    )
    .await
    .unwrap();
    tick(&state, 2, &mut sources, &mut cache);
    assert_eq!(camera_in(&outputs.program), Some(1));
    assert!(cut_to_camera(&state, &second).await.is_err());

    // With no second camera left, the main one fills the canvas.
    crate::live_layout::apply_layout_preview(
        &state,
        two_camera_config(LayoutPreset::DualSplit, &first, &[&missing]),
    )
    .await
    .unwrap();
    tick(&state, 3, &mut sources, &mut cache);
    assert_eq!(camera_at(&outputs.program, 0.25), Some(1));
    assert_eq!(camera_at(&outputs.program, 0.75), Some(1));
    crate::preview_camera::shutdown_preview_camera(&state).await;
}

#[test]
fn a_cut_in_picture_in_picture_takes_the_main_box_wherever_it_is_in_the_stack() {
    let config = two_camera_config(LayoutPreset::CameraPip, "camera-1", &["camera-2"]);
    let mut snapshot = tests::test_scene_snapshot(LayoutPreset::CameraPip, None, None);
    let mut scene = crate::scene::scene_from_capture_config(config.config);
    scene.sources.reverse();
    snapshot.scene = Some(scene);
    let mut cut = edit(snapshot);
    assert_eq!(cut.cut_main_camera("camera-3"), Ok(true));
    let shown: Vec<_> = cut
        .primary()
        .sources
        .iter()
        .map(|source| (source.id.as_str(), source.device_id.as_deref()))
        .collect();
    assert_eq!(
        shown,
        [
            ("source:camera:camera-2", Some("camera-2")),
            ("source:camera", Some("camera-3")),
        ]
    );
    assert_eq!(scene_camera_id(cut.primary()).as_deref(), Some("camera-3"));
}

#[test]
fn a_close_up_narrows_the_main_box_and_no_other() {
    let config = two_camera_config(LayoutPreset::CameraPip, "camera-1", &["camera-2"]).config;
    let mut layout = config.layout.clone();
    layout.camera_close_up = Some(videorc_protocol::cameras::CameraCloseUp {
        zoom_pct: 160,
        offset_x: 56,
        offset_y: 0,
    });
    let mut wide = crate::scene::scene_from_capture_config(config);
    // The other camera first in the stack: it is found by what it is, not by
    // where it is.
    wide.sources.reverse();
    assert_eq!(wide.sources.len(), 2);
    let mut close = wide.clone();
    crate::camera_close_up::apply_to_scene(&mut close, &layout);
    for (wide, close) in wide.sources.iter().zip(&close.sources) {
        assert_eq!(
            wide.transform != close.transform,
            is_main_camera_source(wide),
            "{}",
            wide.id
        );
    }
}

fn edit(primary: CompositorSceneSnapshot) -> CompositorSourceEdit {
    CompositorSourceEdit {
        auxiliary: Some(primary.clone()),
        primary,
    }
}

#[test]
fn a_cut_changes_only_which_camera_the_main_box_names() {
    let mut cut = edit(tests::test_scene_snapshot(
        LayoutPreset::ScreenCamera,
        Some("screen-1"),
        Some("camera-1"),
    ));
    let before = cut.clone();
    assert_eq!(cut.cut_main_camera("camera-2"), Ok(true));
    assert_eq!(cut.cut_main_camera("camera-2"), Ok(false));
    for (snapshot, before) in [
        (&cut.primary, &before.primary),
        (
            cut.auxiliary.as_ref().unwrap(),
            before.auxiliary.as_ref().unwrap(),
        ),
    ] {
        let mut expected = before.clone();
        expected.selected_sources.as_mut().unwrap().camera_id = Some("camera-2".to_string());
        for source in &mut expected.scene.as_mut().unwrap().sources {
            if source.kind == SceneSourceKind::Camera {
                source.device_id = Some("camera-2".to_string());
            }
        }
        assert_eq!(snapshot, &expected);
    }
}

#[test]
fn a_scene_that_cannot_take_the_cut_refuses_it() {
    let mut no_camera = edit(tests::test_scene_snapshot(
        LayoutPreset::ScreenOnly,
        Some("screen-1"),
        None,
    ));
    assert_eq!(
        no_camera.cut_main_camera("camera-2"),
        Err(CameraCutRefusal::SceneHasNoCamera)
    );

    // Picture in picture: the camera is already the inset.
    let mut two = edit(tests::test_scene_snapshot(
        LayoutPreset::CameraOnly,
        None,
        Some("camera-1"),
    ));
    let scene = two.primary.scene.as_mut().unwrap();
    let mut inset = scene.sources[0].clone();
    inset.id = "source:camera-2".to_string();
    inset.device_id = Some("camera-2".to_string());
    scene.sources.push(inset);
    let before = two.clone();
    assert_eq!(
        two.cut_main_camera("camera-2"),
        Err(CameraCutRefusal::AlreadyInScene)
    );
    assert!(two == before);
    assert_eq!(two.cut_main_camera("camera-3"), Ok(true));
    let cameras: Vec<_> = visible_camera_ids(two.primary()).collect();
    assert_eq!(
        cameras,
        ["camera-3", "camera-2"],
        "only the main box changes"
    );
}
