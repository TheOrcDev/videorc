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
    let iso = CompositorSourceIsoFrameStores::new(
        true,
        vec![SourceIsoCameraLeg {
            camera_id: "camera:test".into(),
            size: (WIDTH, HEIGHT),
        }],
    );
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
        camera_file: iso.cameras[0].store.clone(),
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
            frame_consumer: CompositorFrameConsumer::RawYuvEncoder,
        }),
        None,
        &mut [None],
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

/// Plan 279 M7: each camera's file shows that camera and no other, at its own
/// size, on air or standing by; and one that goes away never holds up Combined.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn every_camera_file_shows_its_own_camera_through_cuts_and_a_lost_camera() {
    let (state, first, second) = two_cameras_on_air().await;
    let program = outputs(&state).await.program;
    let leg = |camera_id: &str, size| SourceIsoCameraLeg {
        camera_id: camera_id.to_string(),
        size,
    };
    let small = (WIDTH / 2, HEIGHT / 2);
    let iso = CompositorSourceIsoFrameStores::new(
        false,
        vec![leg(&first, (WIDTH, HEIGHT)), leg(&second, small)],
    );
    state.compositor.lock().await.source_iso_frame_stores = Some(iso.clone());
    let mut sources = CompositorLiveSources::default();
    let mut cache = CompositorRenderCache::refresh_initial(&state).await;
    let mut sequence = 0;
    let mut next = |on_air: Option<usize>| {
        for _ in 0..50 {
            sequence += 1;
            tick(&state, sequence, &mut sources, &mut cache);
            // The tick is complete, so Combined has it. One that finds a camera
            // taken for a moment is not; the next one is.
            let newest = iso
                .batches
                .select(sequence, source_iso_batch::COMBINED, |_| true);
            let complete = newest.unwrap().unwrap().frame.sequence == sequence;
            if complete && camera_in(&program) == on_air {
                return iso
                    .cameras
                    .iter()
                    .map(|file| camera_in(&file.store))
                    .collect::<Vec<_>>();
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        panic!("Combined does not show camera {on_air:?}");
    };
    assert_eq!(next(Some(1)), [Some(1), Some(2)]);
    let size = |place: usize| {
        let frame = iso.cameras[place].store.lock().unwrap().latest().unwrap();
        (frame.width, frame.height)
    };
    assert_eq!((size(0), size(1)), ((WIDTH, HEIGHT), small));
    for (camera_id, number) in [(&second, 2), (&first, 1), (&second, 2)] {
        cut_to_camera(&state, camera_id).await.unwrap();
        assert_eq!(next(Some(number)), [Some(1), Some(2)], "camera {number}");
    }
    // The camera off air is recorded, so it is kept, and it is not on stream.
    let in_use = cameras_in_use(&state).await;
    assert_eq!(in_use.on_air, std::slice::from_ref(&second));
    assert_eq!(in_use.all.len(), 2);
    // It goes away: its file goes dark, and Combined goes on.
    let lost = state.cameras.entry_showing(Some(&first));
    crate::preview_camera::close_ready_camera(&state, &lost).await;
    for _ in 0..100 {
        if next(Some(2)) == [None, Some(2)] {
            crate::preview_camera::shutdown_preview_camera(&state).await;
            return;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    panic!("the lost camera's file still shows it");
}

/// A camera plugged in elsewhere during the take runs under its other id: its
/// file goes on, and no other file takes it up.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_camera_file_goes_on_under_the_cameras_other_id() {
    let (state, first, second) = two_cameras_on_air().await;
    let before = "camera:fixture:before-it-moved";
    let leg = |camera_id: &str| SourceIsoCameraLeg {
        camera_id: camera_id.to_string(),
        size: (WIDTH, HEIGHT),
    };
    let iso = CompositorSourceIsoFrameStores::new(false, vec![leg(&first), leg(before)]);
    state.compositor.lock().await.source_iso_frame_stores = Some(iso.clone());
    let mut sources = CompositorLiveSources::default();
    let mut cache = CompositorRenderCache::refresh_initial(&state).await;
    let mut sequence = 0;
    let mut shows = |wanted: [Option<usize>; 2]| {
        (0..50).any(|_| {
            sequence += 1;
            tick(&state, sequence, &mut sources, &mut cache);
            std::thread::sleep(Duration::from_millis(1));
            [0, 1].map(|place| camera_in(&iso.cameras[place].store)) == wanted
        })
    };
    assert!(shows([Some(1), None]), "an id nobody knows");
    state.cameras.test_alias(before, &second);
    assert!(shows([Some(1), Some(2)]));
    let same = |one: &str, other: &str| state.cameras.same_camera(one, other);
    let files = |selected: &str| -> Vec<String> {
        let recorded = iso.cameras_recorded(Some(selected), same);
        recorded.map(|(_, camera_id)| camera_id.into()).collect()
    };
    assert_eq!(files(&second), [first.as_str(), before], "one file each");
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
