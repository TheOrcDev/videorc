//! Plan 279 M3: what every output draws on the tick after a cut. The cameras
//! are the numbered fixtures, running through the whole start path.
use super::*;
use crate::camera_cut::cut_to_camera;
use crate::camera_cut::tests::two_cameras_on_air;
use videorc_protocol::cameras::CameraCutRefusal;

pub(super) const WIDTH: u32 = 320;
pub(super) const HEIGHT: u32 = 180;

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
    let (mut sources, mut sequence) = first_camera_showing(&state, &outputs).await;
    let mut cache = CompositorRenderCache::refresh_initial(&state).await;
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
            // taken for a moment is not; the next one is. Before the first
            // complete tick there is none at all.
            let newest = iso
                .batches
                .select(sequence, source_iso_batch::COMBINED, |_| true);
            let complete = newest
                .unwrap()
                .is_some_and(|newest| newest.frame.sequence == sequence);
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
    // It goes away: its file goes dark and stays dark, and Combined goes on.
    // Without the hold the camera is back before a slow tick has looked.
    let gone = state.cameras.test_hold_keeper().await;
    let lost = state.cameras.entry_showing(Some(&first));
    crate::preview_camera::close_ready_camera(&state, &lost).await;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while next(Some(2)) != [None, Some(2)] {
        let in_time = tokio::time::Instant::now() < deadline;
        assert!(in_time, "the lost camera's file still shows it");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    for _ in 0..10 {
        assert_eq!(next(Some(2)), [None, Some(2)], "no old picture comes back");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    // The camera comes back into its own file.
    drop(gone);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while next(Some(2)) != [Some(1), Some(2)] {
        let in_time = tokio::time::Instant::now() < deadline;
        assert!(in_time, "the camera is back, its file is not");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    crate::preview_camera::shutdown_preview_camera(&state).await;
}

/// The last guard alone: the app has said blur, and the effect does not run on
/// the camera, by whatever fault. No output shows the camera, and none of them
/// waits for a picture: without one the recording would stand still.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_plain_frame_of_a_camera_with_an_effect_reaches_no_output() {
    use crate::preview_camera as camera;
    let (state, first, _) = two_cameras_on_air().await;
    state.cameras.test_run_effects_here();
    let outputs = outputs(&state).await;
    let leg = SourceIsoCameraLeg {
        camera_id: first.clone(),
        size: (WIDTH, HEIGHT),
    };
    let iso = CompositorSourceIsoFrameStores::new(false, vec![leg]);
    state.compositor.lock().await.source_iso_frame_stores = Some(iso.clone());
    let mut sources = CompositorLiveSources::default();
    let mut cache = CompositorRenderCache::refresh_initial(&state).await;
    let mut sequence = 0;
    let mut layout = crate::protocol::default_layout_settings();
    for blurred in [false, true, false] {
        // Only the word: nothing tells the running effect stage.
        layout.camera_background = blurred.then_some(crate::protocol::CameraBackground {
            mode: crate::protocol::CameraBackgroundMode::Blur,
            blur_pct: 70,
            edges: crate::protocol::CameraBackgroundEdges::Balanced,
            asset_id: None,
            key: None,
        });
        state.cameras.note_background(&first, &layout);
        let main = state.cameras.main();
        assert!(camera::test_raw_frames_reach_consumers(&main).await);
        let (mut complete, mut seen) = (0, [None; 3]);
        for _ in 0..40 {
            sequence += 1;
            tick(&state, sequence, &mut sources, &mut cache);
            seen = [&outputs.program, &outputs.vertical, &iso.cameras[0].store].map(camera_in);
            assert!(!blurred || seen == [None; 3], "{seen:?}");
            let newest = iso
                .batches
                .select(sequence, source_iso_batch::COMBINED, |_| true);
            // None yet: the first ticks may find a camera taken.
            let whole = newest
                .unwrap()
                .is_some_and(|newest| newest.frame.sequence == sequence);
            complete += usize::from(whole);
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(complete > 20, "the recording goes on: {complete} of 40");
        assert_eq!(seen, [(!blurred).then_some(1); 3], "blur {blurred}");

        // The Preview and the small pictures.
        let ground = camera::effect_stage::NEUTRAL_GROUND_BGRA;
        let is_ground = |bytes: &[u8]| bytes.as_chunks::<4>().0.iter().all(|p| *p == ground);
        let source = camera::camera_frame_source_showing(&state, Some(&first)).await;
        let source = source.unwrap();
        let (frame, _) = source.latest_frame_blocking().unwrap();
        assert_eq!(is_ground(&frame.bytes), blurred);
        let frame = source.newest_frame_blocking().unwrap();
        assert_eq!(is_ground(&frame.bytes), blurred, "a talk show's picture");
        let png = camera::latest_preview_camera_png(&state, None).await;
        let png = image::load_from_memory(&png.unwrap()).unwrap().to_rgba8();
        let [b, g, r, _] = ground;
        let plain = png.pixels().all(|p| p.0[..3] == [r, g, b]);
        assert_eq!(plain, blurred, "the Preview's still");
    }
    crate::preview_camera::shutdown_preview_camera(&state).await;
}

/// One camera is recorded into its own file, a cut puts the other on air, and
/// the first one goes away: its file goes dark, and the recording goes on.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_only_camera_file_never_holds_up_the_recording_after_a_cut() {
    let (state, first, second) = two_cameras_on_air().await;
    let program = outputs(&state).await.program;
    let leg = SourceIsoCameraLeg {
        camera_id: first.clone(),
        size: (WIDTH, HEIGHT),
    };
    let iso = CompositorSourceIsoFrameStores::new(false, vec![leg]);
    state.compositor.lock().await.source_iso_frame_stores = Some(iso.clone());
    let mut sources = CompositorLiveSources::default();
    let mut cache = CompositorRenderCache::refresh_initial(&state).await;
    let mut sequence = 0;
    // Whether Combined gets `on_air` and the Camera file `file`, on one tick.
    let mut shows = |on_air: usize, file: Option<usize>| {
        (0..200).any(|_| {
            sequence += 1;
            tick(&state, sequence, &mut sources, &mut cache);
            std::thread::sleep(Duration::from_millis(2));
            let newest = iso
                .batches
                .select(sequence, source_iso_batch::COMBINED, |_| true);
            newest
                .unwrap()
                .is_some_and(|newest| newest.frame.sequence == sequence)
                && camera_in(&program) == Some(on_air)
                && camera_in(&iso.cameras[0].store) == file
        })
    };
    assert!(shows(1, Some(1)));
    cut_to_camera(&state, &second).await.unwrap();
    assert!(shows(2, Some(1)));
    // Without the hold the camera is back before a slow tick has looked.
    let _gone = state.cameras.test_hold_keeper().await;
    let lost = state.cameras.entry_showing(Some(&first));
    crate::preview_camera::close_ready_camera(&state, &lost).await;
    assert!(shows(2, None), "the recording stands still");
    assert!(shows(2, None), "and goes on");
    crate::preview_camera::shutdown_preview_camera(&state).await;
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
    let (mut sources, mut sequence) = first_camera_showing(&state, &outputs).await;
    let mut cache = CompositorRenderCache::refresh_initial(&state).await;
    let widths = || [&outputs.program, &outputs.vertical, &outputs.camera_file].map(band_width);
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

/// Plan 279 M11: the part of the camera a layout's main box shows, as viewers
/// see it (0 at their left).
fn viewers_see(
    layout: &LayoutSettings,
    crop: [f64; 2],
    canvas: (u32, u32),
) -> crate::focus_zoom::VisibleArea {
    const CAMERA: (u32, u32) = (1920, 1080);
    let config = two_camera_config(LayoutPreset::CameraOnly, "camera-1", &[]).config;
    let mut source = crate::scene::scene_from_capture_config(config)
        .sources
        .remove(0);
    source.transform = SceneTransform {
        x: 0.0,
        y: 0.0,
        width: 1.0,
        height: 1.0,
        crop_left: crop[0],
        crop_top: 0.0,
        crop_right: crop[1],
        crop_bottom: 0.0,
    };
    let transform = main_camera_close_up(&source, &source.transform, layout, CAMERA, canvas)
        .unwrap_or_else(|| source.transform.clone());
    let fit = source_fit(
        CAMERA.0,
        CAMERA.1,
        scene_source_rect_pixels(&transform, canvas.0, canvas.1).unwrap(),
        false,
        scene_crop_from_transform(&transform),
        source_cover_pan(&source.kind, layout),
    )
    .unwrap();
    let width = fit.source_width / f64::from(CAMERA.0);
    let left = fit.source_x / f64::from(CAMERA.0);
    crate::focus_zoom::VisibleArea {
        // Mirrored inside the crop, viewers' left is the crop's right edge.
        left: if layout.camera_mirror {
            1.0 - left - width
        } else {
            left
        },
        top: fit.source_y / f64::from(CAMERA.1),
        width,
        height: fit.source_height / f64::from(CAMERA.1),
    }
}

#[test]
fn a_close_up_is_of_what_viewers_see() {
    let mut layout = crate::protocol::default_layout_settings();
    layout.camera_fit = crate::protocol::CameraFit::Fill;
    // A close-up is of the slice the Position sliders picked, too.
    layout.camera_offset_x = 40;
    for canvas in [(1920, 1080), (1080, 1920), (1000, 1000)] {
        for crop in [[0.0, 0.0], [0.3, 0.0], [0.1, 0.25]] {
            for mirror in [false, true] {
                for offset_x in [-100, -56, 0, 56, 100] {
                    let at = format!("{canvas:?} {crop:?} {mirror} {offset_x}");
                    layout.camera_mirror = mirror;
                    layout.camera_close_up = None;
                    let wide = viewers_see(&layout, crop, canvas);
                    layout.camera_close_up = Some(videorc_protocol::cameras::CameraCloseUp {
                        zoom_pct: 160,
                        offset_x,
                        offset_y: 0,
                    });
                    let close = viewers_see(&layout, crop, canvas);
                    // The same picture, 1.6 times as close, moved by the
                    // offset's share of the room towards viewers' right.
                    let room = wide.width - wide.width / 1.6;
                    let left = wide.left + room / 2.0 * (1.0 + f64::from(offset_x) / 100.0);
                    assert!((close.width - wide.width / 1.6).abs() < 1e-3, "{at}");
                    assert!((close.height - wide.height / 1.6).abs() < 1e-3, "{at}");
                    assert!((close.left - left).abs() < 1e-3, "{at}: {close:?} {wide:?}");
                }
            }
        }
    }
}

/// The Metal and D3D11 shaders' order, `cl + (1 - u) * kept`, on the CPU's two
/// samplers: a mirrored crop is the same part of the camera, turned around.
#[test]
fn a_mirrored_crop_is_the_same_part_of_the_camera_turned_around() {
    let source = RgbaSource {
        bytes: &[],
        width: 1920,
        height: 1080,
        format: SourcePixelFormat::Bgra,
    };
    let rect = PixelRect {
        x: 40,
        y: 0,
        width: 960,
        height: 1080,
    };
    for (left, right, pan) in [
        (0.5, 0.0, 0.0),
        (0.0, 0.5, 0.0),
        (0.25, 0.0, 1.0),
        (0.0, 0.0, -1.0),
        (0.0, 0.0, 0.0),
    ] {
        let crop = SceneCrop {
            left,
            right,
            ..SceneCrop::none()
        };
        let fit = source_fit(1920, 1080, rect, false, crop, (pan, 0.0)).unwrap();
        for step in 0..960 {
            let at = format!("{left} {right} {pan} {step}");
            let u = (f64::from(step) + 0.5) / 960.0;
            let shader = fit.source_x + (1.0 - u) * fit.source_width - 0.5;
            let column = map_source_column(40 + step, &source, &fit, true).unwrap();
            assert!((f64::from(column) - shader).abs() <= 1.0, "{at}: {column}");
            let tap = linear_source_tap(
                40 + step,
                fit.x,
                fit.width,
                fit.source_x,
                fit.source_width,
                source.width,
                true,
            )
            .unwrap();
            let weight = f64::from(tap.weight) / 256.0;
            let tapped = f64::from(tap.first) * (1.0 - weight) + f64::from(tap.second) * weight;
            assert!((tapped - shader).abs() <= 0.51, "{at}: {tapped} {shader}");
        }
    }
}

/// A camera of four bars, 1 to 4 from its own left, as grey levels.
fn four_bars() -> FrameHandle<PreviewCameraPixelFormat> {
    let bars = [60_u8, 110, 160, 210];
    let mut pixels = Vec::new();
    for _ in 0..180 {
        for x in 0..320 {
            let grey = bars[x / 80];
            pixels.extend([grey, grey, grey, 255]);
        }
    }
    FrameStore::new(0).publish(
        1,
        320,
        180,
        PreviewCameraPixelFormat::Bgra8,
        Instant::now(),
        pixels,
    )
}

/// The bars at `places` across the middle of what `layout` shows, drawn by the
/// CPU: every Linux and Windows output that does not take the GPU, and what the
/// Linux GPU is held to (`screen_camera_and_background_match_cpu_i420`).
fn bars_shown(layout: &LayoutSettings, canvas: (u32, u32), places: &[f64]) -> Vec<u8> {
    let mut config = two_camera_config(layout.layout_preset.clone(), "camera-1", &[]).config;
    config.layout = layout.clone();
    let mut snapshot =
        tests::test_scene_snapshot(layout.layout_preset.clone(), None, Some("camera-1"));
    snapshot.layout = layout.clone();
    snapshot.scene = Some(crate::scene::scene_from_capture_config(config));
    let camera = four_bars();
    let snapshot = with_camera_close_up(snapshot, Some((camera.width, camera.height)), canvas);
    let mut picture = vec![0; raw_yuv420p_len(canvas.0, canvas.1)];
    render_compositor_yuv420p_frame_with_chrome(
        CompositorRenderInputs {
            sequence: 1,
            width: canvas.0,
            height: canvas.1,
            snapshot: Some(&snapshot),
            active_image_source: None,
            background_image_source: None,
            camera_frame: Some(&camera),
            cameras: CameraBinding::default(),
            screen_frame: None,
            caption_overlay: None,
            highlight_overlay: None,
            chat_overlay: None,
            buddy_overlay: None,
            buddy_leg: None,
            banners: &[],
            live_background: None,
            shared_live_frame: None,
            shared_live_output: None,
        },
        &[],
        &mut picture,
    );
    let row = (canvas.1 / 2 * canvas.0) as usize;
    places
        .iter()
        .map(|place| {
            let luma = f64::from(picture[row + (place * f64::from(canvas.0)) as usize]);
            // Back from video range to the bar's number.
            let grey = (luma - 16.0) * 255.0 / 219.0;
            ((grey - 60.0) / 50.0).round() as u8 + 1
        })
        .collect()
}

/// A saved scene keeps Zoom and Position, not a crop, so it is read back here as
/// it is stored. Program, 9:16, a close-up and the Fill cut alone.
#[test]
fn a_saved_scene_shows_a_mirrored_camera_as_the_mac_does() {
    let saved = |fields: serde_json::Value| -> LayoutSettings {
        let mut layout = serde_json::to_value(crate::protocol::default_layout_settings()).unwrap();
        layout
            .as_object_mut()
            .unwrap()
            .extend(fields.as_object().unwrap().clone());
        serde_json::from_value(layout).unwrap()
    };
    let halves = [0.25, 0.75];
    // Zoom 200 at Position's right end: the camera's bars 3 and 4.
    let mut layout = saved(serde_json::json!({
        "layoutPreset": "camera-only", "cameraFit": "fill",
        "cameraZoom": 200, "cameraOffsetX": 100,
    }));
    assert_eq!(bars_shown(&layout, (320, 180), &halves), [3, 4]);
    layout.camera_mirror = true;
    assert_eq!(bars_shown(&layout, (320, 180), &halves), [4, 3]);
    layout.camera_offset_x = -100;
    assert_eq!(bars_shown(&layout, (320, 180), &halves), [2, 1]);
    // No crop: the whole camera, turned.
    layout.camera_zoom = 100;
    let quarters = [0.125, 0.375, 0.625, 0.875];
    assert_eq!(bars_shown(&layout, (320, 180), &quarters), [4, 3, 2, 1]);

    // Position alone, where Fill cuts the sides: a square canvas shows 9/16 of
    // the camera, the right 9/16 of it here, so its left edge is in bar 2.
    layout.camera_offset_x = 100;
    assert_eq!(bars_shown(&layout, (180, 180), &[0.05, 0.95]), [4, 2]);
    layout.camera_mirror = false;
    assert_eq!(bars_shown(&layout, (180, 180), &[0.05, 0.95]), [2, 4]);

    // 9:16, the vertical stream's scene.
    let vertical = saved(serde_json::json!({
        "layoutPreset": "vertical-camera-only", "cameraMirror": true,
        "cameraZoom": 200, "cameraOffsetX": 100,
    }));
    assert_eq!(bars_shown(&vertical, (90, 160), &[0.5]), [4]);

    // A close-up to viewers' left of bars 4 and 3: bar 4.
    layout.camera_mirror = true;
    layout.camera_zoom = 200;
    layout.camera_close_up = Some(videorc_protocol::cameras::CameraCloseUp {
        zoom_pct: 150,
        offset_x: -100,
        offset_y: 0,
    });
    assert_eq!(bars_shown(&layout, (320, 180), &[0.1, 0.6]), [4, 4]);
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

pub(super) fn two_camera_config(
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

/// As in the app: the camera is on, and its picture held, before the layout
/// changes. A brand new compositor holds none, and never waits for one.
async fn first_camera_showing(state: &AppState, outputs: &Outputs) -> (CompositorLiveSources, u64) {
    let mut sources = CompositorLiveSources::default();
    let mut cache = CompositorRenderCache::refresh_initial(state).await;
    let mut sequence = 1;
    while camera_in(&outputs.program) != Some(1) {
        assert!(sequence < 200, "the camera never showed");
        tick(state, sequence, &mut sources, &mut cache);
        sequence += 1;
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    (sources, sequence)
}

/// The keeper or a status reads the second camera's entry on the very tick its
/// box appears: the tick doesn't wait, and the box has its picture.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_new_second_box_has_its_picture_while_the_camera_is_being_read() {
    let (state, first, second) = two_cameras_on_air().await;
    let outputs = outputs(&state).await;
    let (mut sources, sequence) = first_camera_showing(&state, &outputs).await;
    crate::live_layout::apply_layout_preview(
        &state,
        two_camera_config(LayoutPreset::DualSplit, &first, &[&second]),
    )
    .await
    .unwrap();
    let mut cache = CompositorRenderCache::refresh_initial(&state).await;
    let entry = state.cameras.entry_showing(Some(&second));
    let reading = entry.lock_owned().await;
    for later in 0..3 {
        tick(&state, sequence + later, &mut sources, &mut cache);
        let boxes = [0.25, 0.75].map(|across| camera_at(&outputs.program, across));
        assert_eq!(boxes, [Some(1), Some(2)], "tick {later}");
    }
    drop(reading);
    crate::preview_camera::shutdown_preview_camera(&state).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_scene_shows_two_cameras_each_in_its_own_box() {
    let (state, first, second) = two_cameras_on_air().await;
    let outputs = outputs(&state).await;
    let (mut sources, sequence) = first_camera_showing(&state, &outputs).await;
    let missing = crate::camera_fixture::numbered_fixture_device_id(4);
    // A camera nobody made ready is left out; the scene still goes on.
    let applied = crate::live_layout::apply_layout_preview(
        &state,
        two_camera_config(LayoutPreset::DualSplit, &first, &[&missing, &second]),
    )
    .await
    .unwrap();
    assert_eq!(applied.scene.sources.len(), 2);
    assert_eq!(applied.scene.sources[1].device_id, Some(second.clone()));

    let mut cache = CompositorRenderCache::refresh_initial(&state).await;
    tick(&state, sequence, &mut sources, &mut cache);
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
    let mut cache = CompositorRenderCache::refresh_initial(&state).await;
    tick(&state, sequence + 1, &mut sources, &mut cache);
    assert_eq!(camera_in(&outputs.program), Some(1));
    assert!(cut_to_camera(&state, &second).await.is_err());

    // With no second camera left, the main one fills the canvas.
    crate::live_layout::apply_layout_preview(
        &state,
        two_camera_config(LayoutPreset::DualSplit, &first, &[&missing]),
    )
    .await
    .unwrap();
    let mut cache = CompositorRenderCache::refresh_initial(&state).await;
    tick(&state, sequence + 2, &mut sources, &mut cache);
    assert_eq!(camera_at(&outputs.program, 0.25), Some(1));
    assert_eq!(camera_at(&outputs.program, 0.75), Some(1));
    crate::preview_camera::shutdown_preview_camera(&state).await;
}

/// The second camera goes away. Its box stays black, also when the app sends
/// the scene again, and nothing takes its place; it fills by itself.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_box_of_a_camera_that_is_away_is_black_until_it_is_back() {
    let (state, first, second) = two_cameras_on_air().await;
    let outputs = outputs(&state).await;
    let program = &outputs.program;
    let (mut sources, mut sequence) = first_camera_showing(&state, &outputs).await;
    let split = || two_camera_config(LayoutPreset::DualSplit, &first, &[&second]);
    let apply = || crate::live_layout::apply_layout_preview(&state, split());
    apply().await.unwrap();

    let gone = state.cameras.test_hold_keeper().await;
    let lost = state.cameras.entry_showing(Some(&second));
    crate::preview_camera::close_ready_camera(&state, &lost).await;
    for sent_again in [false, true] {
        if sent_again {
            let applied = apply().await.unwrap();
            assert_eq!(applied.scene.sources.len(), 2);
            assert_eq!(applied.scene.sources[1].device_id, Some(second.clone()));
        }
        let mut cache = CompositorRenderCache::refresh_initial(&state).await;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        loop {
            sequence += 1;
            tick(&state, sequence, &mut sources, &mut cache);
            if [0.25, 0.75].map(|across| camera_at(program, across)) == [Some(1), None] {
                break;
            }
            let in_time = tokio::time::Instant::now() < deadline;
            assert!(in_time, "the lost camera is still shown");
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        let frame = program.lock().unwrap().latest().unwrap();
        let row = (HEIGHT / 2 * WIDTH) as usize;
        let right = &frame.bytes[row + WIDTH as usize / 2 + 2..row + WIDTH as usize];
        assert!(right.iter().all(|luma| *luma == 16), "{sent_again}");
    }

    // Back, and nobody sent anything.
    drop(gone);
    let mut cache = CompositorRenderCache::refresh_initial(&state).await;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while camera_at(program, 0.75) != Some(2) {
        assert!(tokio::time::Instant::now() < deadline, "it never came back");
        tokio::time::sleep(Duration::from_millis(5)).await;
        sequence += 1;
        tick(&state, sequence, &mut sources, &mut cache);
    }
    assert_eq!(camera_at(program, 0.25), Some(1));
    crate::preview_camera::shutdown_preview_camera(&state).await;
}

/// A round box in the middle, of a camera without a picture, and the main
/// camera's white picture under it.
fn round_box_without_a_picture() -> (
    CompositorSceneSnapshot,
    FrameHandle<PreviewCameraPixelFormat>,
) {
    let config = two_camera_config(LayoutPreset::CameraPip, "camera-1", &["camera-2"]).config;
    let mut snapshot = tests::test_scene_snapshot(LayoutPreset::CameraPip, None, None);
    snapshot.layout = config.layout.clone();
    snapshot.layout.camera_options.insert(
        "camera-2".to_string(),
        videorc_protocol::cameras::CameraOptions {
            shape: Some(crate::protocol::CameraShape::Circle),
            ..Default::default()
        },
    );
    let mut scene = crate::scene::scene_from_capture_config(crate::protocol::SceneConfigParams {
        layout: snapshot.layout.clone(),
        ..config
    });
    let inset = &mut scene.sources[1].transform;
    // A square in pixels, in the middle.
    (inset.width, inset.height) = (0.28125, 0.5);
    (inset.x, inset.y) = (0.359375, 0.25);
    snapshot.scene = Some(scene);
    let below = FrameStore::new(1).publish(
        1,
        WIDTH,
        HEIGHT,
        PreviewCameraPixelFormat::Bgra8,
        Instant::now(),
        [255; 4].repeat((WIDTH * HEIGHT) as usize),
    );
    (snapshot, below)
}

fn assert_round_black_box(bytes: &[u8]) {
    let luma = |x: u32, y: u32| bytes[(y * WIDTH + x) as usize];
    assert_eq!(luma(WIDTH / 2, HEIGHT / 2), 16, "black in the box");
    assert!(luma(118, 48) > 200, "the box is round");
    assert!(
        luma(20, HEIGHT / 2) > 200,
        "and the picture beside it stays"
    );
}

fn render_with_main_camera_alone<'a>(
    snapshot: &'a CompositorSceneSnapshot,
    below: &'a FrameHandle<PreviewCameraPixelFormat>,
    main: &'a SourceKey,
) -> CompositorRenderInputs<'a> {
    CompositorRenderInputs {
        sequence: 1,
        width: WIDTH,
        height: HEIGHT,
        snapshot: Some(snapshot),
        active_image_source: None,
        background_image_source: None,
        camera_frame: Some(below),
        cameras: CameraBinding {
            main: Some((main, 1)),
            others: &[],
        },
        screen_frame: None,
        caption_overlay: None,
        highlight_overlay: None,
        chat_overlay: None,
        buddy_overlay: None,
        buddy_leg: None,
        banners: &[],
        live_background: None,
        shared_live_frame: None,
        shared_live_output: None,
    }
}

#[test]
fn nothing_shows_through_the_box_of_a_camera_without_a_picture_on_cpu() {
    let (snapshot, below) = round_box_without_a_picture();
    let main = SourceKey::camera("camera-1");
    let mut bytes = vec![0; raw_yuv420p_len(WIDTH, HEIGHT)];
    render_compositor_yuv420p_frame(
        render_with_main_camera_alone(&snapshot, &below, &main),
        &mut bytes,
    );
    assert_round_black_box(&bytes);
}

#[cfg(target_os = "macos")]
#[test]
fn nothing_shows_through_the_box_of_a_camera_without_a_picture_on_metal() {
    let Some(mut gpu) = new_gpu_compositor(false) else {
        eprintln!("SKIP: no Metal device; the black box is not checked");
        return;
    };
    let (snapshot, below) = round_box_without_a_picture();
    let main = SourceKey::camera("camera-1");
    let inputs = render_with_main_camera_alone(&snapshot, &below, &main);
    let frame = try_gpu_compose(Some(&mut gpu), &inputs, true).unwrap();
    assert_round_black_box(&frame.yuv);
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
    for source in &wide.sources {
        let close = main_camera_close_up(
            source,
            &source.transform,
            &layout,
            (1920, 1080),
            (1920, 1080),
        );
        assert_eq!(
            close.is_some_and(|close| close != source.transform),
            is_main_camera_source(source),
            "{}",
            source.id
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
