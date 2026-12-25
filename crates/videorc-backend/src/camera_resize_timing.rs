//! W211, engine plan 9: what a resized camera costs on the processor before
//! and after, in one run, with the pictures compared in every round. Never
//! merged.
//!
//! `videorc-backend --camera-resize`, the release program as users get it.
use std::sync::atomic::{AtomicBool, Ordering};

use super::*;
use crate::protocol::{LayoutPreset, SceneConfigParams, SourceSelection};

/// The recording's size in every layout.
const CANVAS: (u32, u32) = (1920, 1080);
const ROUNDS: usize = 40;

/// Draws a resized camera as main did.
pub(crate) static AS_BEFORE: AtomicBool = AtomicBool::new(false);

/// One scene without a screen, and the cameras it shows, the main one first.
struct CameraLayout {
    name: &'static str,
    scene: Scene,
    layout: LayoutSettings,
    sources: SourceSelection,
    cameras: Vec<Camera>,
}

struct Camera {
    id: String,
    frame: FrameHandle<PreviewCameraPixelFormat>,
}

fn camera_id(number: usize) -> String {
    format!("camera:{number}")
}

/// Slow colour changes everywhere, as a room has them, and a few hard edges.
/// Every camera looks different.
fn camera(number: usize, (width, height): (u32, u32)) -> Camera {
    let mut pixels = Vec::with_capacity(width as usize * height as usize * 4);
    for y in 0..height {
        for x in 0..width {
            let (u, v) = (x * 1000 / width, y * 1000 / height);
            let (column, row) = (u / 125, v / 200);
            let mut colour = [
                30 + u * 180 / 1000,
                30 + v * 180 / 1000,
                210 - (u + v) * 90 / 1000,
            ];
            if u % 125 > 80 && v % 200 > 130 {
                // Blocks of strong colour, one in every field.
                colour = [
                    [230, 40, 40],
                    [40, 230, 40],
                    [40, 40, 230],
                    [240, 240, 240],
                    [16, 16, 16],
                ][(column + row) as usize % 5];
            }
            colour.rotate_left(number % 3);
            pixels.extend(colour.map(|channel| channel as u8));
            pixels.push(255);
        }
    }
    Camera {
        id: camera_id(number),
        frame: FrameStore::new(0).publish_with_metadata(
            number as u64 + 1,
            width,
            height,
            PreviewCameraPixelFormat::Bgra8,
            (),
            sustained_camera_fixture_time(),
            pixels,
        ),
    }
}

fn layouts() -> Vec<CameraLayout> {
    const HD: (u32, u32) = (1920, 1080);
    let build = |name, preset, mirror, sizes: &[(u32, u32)]| {
        let cameras: Vec<Camera> = sizes
            .iter()
            .enumerate()
            .map(|(number, size)| camera(number, *size))
            .collect();
        let mut layout = crate::protocol::default_layout_settings();
        layout.layout_preset = preset;
        layout.camera_mirror = mirror;
        let sources = SourceSelection {
            screen_id: None,
            window_id: None,
            camera_id: Some(cameras[0].id.clone()),
            cameras: cameras[1..]
                .iter()
                .map(|camera| camera.id.clone())
                .collect(),
            microphone_id: None,
            test_pattern: false,
        };
        let scene = crate::scene::scene_from_capture_config(SceneConfigParams {
            transition_ms: None,
            sources: sources.clone(),
            layout: layout.clone(),
            video: Some(crate::protocol::VideoSettings {
                preset: crate::protocol::VideoPreset::Custom,
                width: CANVAS.0,
                height: CANVAS.1,
                fps: 30,
                bitrate_kbps: 6000,
            }),
            background: None,
            protected_overlay_window_ids: Vec::new(),
        });
        CameraLayout {
            name,
            scene,
            layout,
            sources,
            cameras,
        }
    };
    let mut four = build("four cameras", LayoutPreset::DualSplit, false, &[HD; 4]);
    let main = four.scene.sources[0].clone();
    four.scene.sources = four
        .cameras
        .iter()
        .enumerate()
        .map(|(index, camera)| {
            let mut source = main.clone();
            if index > 0 {
                source.id = videorc_protocol::cameras::other_camera_source_id(&camera.id);
            }
            source.device_id = Some(camera.id.clone());
            source.transform.x = (index % 2) as f64 * 0.5;
            source.transform.y = (index / 2) as f64 * 0.5;
            source.transform.width = 0.5;
            source.transform.height = 0.5;
            source
        })
        .collect();
    let mut rounded = build(
        "720p, rounded box",
        LayoutPreset::CameraOnly,
        false,
        &[(1280, 720)],
    );
    rounded.layout.camera_shape = crate::protocol::CameraShape::Rounded;
    rounded.layout.arrangement_mode = crate::protocol::ArrangementMode::Freeform;
    assert_ne!(camera_mask(&rounded.layout), SceneMask::None);
    let mut look = build(
        "720p, changed look",
        LayoutPreset::CameraOnly,
        false,
        &[(1280, 720)],
    );
    look.layout.camera_look = crate::protocol::CameraLook {
        brightness: 0.08,
        contrast: 1.24,
        saturation: 0.71,
    };
    let mut odd = build(
        "720p, box at an odd place",
        LayoutPreset::CameraOnly,
        false,
        &[(1280, 720)],
    );
    let place = &mut odd.scene.sources[0].transform;
    (place.x, place.y) = (101.0 / 1920.0, 101.0 / 1080.0);
    (place.width, place.height) = (1601.0 / 1920.0, 901.0 / 1080.0);
    vec![
        rounded,
        look,
        odd,
        build(
            "4K camera, mirrored",
            LayoutPreset::CameraOnly,
            true,
            &[(3840, 2160)],
        ),
        build("camera only, plain", LayoutPreset::CameraOnly, false, &[HD]),
        build(
            "camera only, mirrored",
            LayoutPreset::CameraOnly,
            true,
            &[HD],
        ),
        build(
            "camera only, 720p camera",
            LayoutPreset::CameraOnly,
            false,
            &[(1280, 720)],
        ),
        build(
            "camera only, 4K camera",
            LayoutPreset::CameraOnly,
            false,
            &[(3840, 2160)],
        ),
        build("dual split", LayoutPreset::DualSplit, false, &[HD; 2]),
        build(
            "picture in picture",
            LayoutPreset::CameraPip,
            false,
            &[HD; 2],
        ),
        four,
    ]
}

/// The layout as the engine's processor path draws it: planar 4:2:0.
fn draw_on_processor(shown: &CameraLayout, bytes: &mut [u8]) {
    let snapshot = CompositorSceneSnapshot {
        synthetic_hard_content: false,
        selected_sources: Some(shown.sources.clone()),
        revision: 1,
        scene: Some(shown.scene.clone()),
        layout: shown.layout.clone(),
        active_screen: None,
    };
    let main_key = SourceKey::camera(&shown.cameras[0].id);
    let others: Vec<LiveCameraFrame> = shown.cameras[1..]
        .iter()
        .enumerate()
        .map(|(index, camera)| LiveCameraFrame {
            key: SourceKey::camera(&camera.id),
            identity: index as u64 + 2,
            frame: camera.frame.clone(),
        })
        .collect();
    render_compositor_yuv420p_frame(
        CompositorRenderInputs {
            sequence: 1,
            width: CANVAS.0,
            height: CANVAS.1,
            snapshot: Some(&snapshot),
            active_image_source: None,
            background_image_source: None,
            camera_frame: Some(&shown.cameras[0].frame),
            cameras: CameraBinding {
                main: Some((&main_key, 1)),
                others: &others,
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
        },
        bytes,
    );
}

fn at_share(values: &mut [f64], share: f64) -> f64 {
    values.sort_by(f64::total_cmp);
    values[((values.len() - 1) as f64 * share).round() as usize]
}

pub(crate) fn run() {
    println!(
        "CAMERA RESIZE machine: {} {}, {} cores, {} compositor threads, debug assertions {}",
        std::env::consts::OS,
        std::env::consts::ARCH,
        std::thread::available_parallelism().map_or(1, |cores| cores.get()),
        compositor_cpu_pool().current_num_threads(),
        cfg!(debug_assertions)
    );
    let mut all_same = true;
    for shown in &layouts() {
        let mut pictures = [(); 2].map(|()| vec![0; raw_yuv420p_len(CANVAS.0, CANVAS.1)]);
        let mut times = [(); 2].map(|()| Vec::with_capacity(ROUNDS));
        let mut same = true;
        for round in 0..ROUNDS + 5 {
            // Turn about, and each goes first in half of the rounds.
            for turn in 0..2 {
                let now = (round + turn) % 2;
                AS_BEFORE.store(now == 0, Ordering::Relaxed);
                let started = Instant::now();
                draw_on_processor(shown, &mut pictures[now]);
                if round >= 5 {
                    times[now].push(started.elapsed().as_secs_f64() * 1000.0);
                }
            }
            same &= pictures[0] == pictures[1];
        }
        all_same &= same;
        let [before, after] = &mut times;
        let (was, is) = (at_share(before, 0.5), at_share(after, 0.5));
        println!(
            "CAMERA RESIZE {}: before {was:.2} ms (95 % under {:.2}), after {is:.2} ms (95 % under {:.2}), {:.0} % less, {:.1} times as fast, same bytes: {}",
            shown.name,
            at_share(before, 0.95),
            at_share(after, 0.95),
            (1.0 - is / was) * 100.0,
            was / is,
            if same { "YES" } else { "NO" }
        );
    }
    println!(
        "CAMERA RESIZE rule, same bytes in every layout and round: {}",
        if all_same { "YES" } else { "NO" }
    );
}
