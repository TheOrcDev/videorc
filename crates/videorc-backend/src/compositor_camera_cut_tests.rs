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
    let frame = store.lock().unwrap().latest()?;
    let (width, height) = (frame.width as usize, frame.height as usize);
    let at = (height / 8) * (width / 2) + width / 4;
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
    }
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
