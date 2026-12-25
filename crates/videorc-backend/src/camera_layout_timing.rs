//! W211, engine plan 7 step 0: what every camera layout costs on the
//! processor, and (Windows) how far the graphics chip's picture of the same
//! scene is from the processor's. Never merged: it decides whether plan 7 is
//! built. Nothing here changes how the engine draws.
//!
//! `videorc-backend --camera-layouts`, the release program as users get it.
use super::*;
use crate::protocol::{LayoutPreset, SceneConfigParams, SourceSelection};

/// The recording's size in every layout.
pub(crate) const CANVAS: (u32, u32) = (1920, 1080);
const ROUNDS: usize = 60;

/// One scene without a screen, and the cameras it shows, the main one first.
pub(crate) struct CameraLayout {
    pub(crate) name: &'static str,
    pub(crate) scene: Scene,
    pub(crate) layout: LayoutSettings,
    pub(crate) sources: SourceSelection,
    pub(crate) cameras: Vec<Camera>,
}

pub(crate) struct Camera {
    pub(crate) id: String,
    pub(crate) frame: FrameHandle<PreviewCameraPixelFormat>,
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

pub(crate) fn layouts() -> Vec<CameraLayout> {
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
    vec![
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
pub(crate) fn draw_on_processor(shown: &CameraLayout, bytes: &mut [u8]) {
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

/// How far two pictures of one plane are apart.
#[cfg(target_os = "windows")]
#[derive(Default)]
struct PlaneDifference {
    worst: u8,
    worst_at: (usize, usize),
    /// Where neither picture has an edge within three pixels.
    worst_away_from_edges: u8,
    worst_away_at: (usize, usize),
    mean: f64,
    share_away_from_edges: f64,
}

/// More than this between the darkest and brightest of the 7 x 7 pixels
/// around one is an edge.
#[cfg(target_os = "windows")]
const EDGE: u8 = 10;

#[cfg(target_os = "windows")]
fn plane_difference(left: &[u8], right: &[u8], width: usize, height: usize) -> PlaneDifference {
    assert_eq!((left.len(), right.len()), (width * height, width * height));
    let has_edge = |plane: &[u8], x: usize, y: usize| {
        let (mut low, mut high) = (u8::MAX, u8::MIN);
        for row in y.saturating_sub(3)..(y + 4).min(height) {
            for value in &plane[row * width..][x.saturating_sub(3)..(x + 4).min(width)] {
                low = low.min(*value);
                high = high.max(*value);
            }
        }
        high - low > EDGE
    };
    let mut result = PlaneDifference::default();
    let (mut sum, mut away) = (0_u64, 0_u64);
    for y in 0..height {
        for x in 0..width {
            let at = y * width + x;
            let difference = left[at].abs_diff(right[at]);
            sum += u64::from(difference);
            if difference > result.worst {
                (result.worst, result.worst_at) = (difference, (x, y));
            }
            if !has_edge(left, x, y) && !has_edge(right, x, y) {
                away += 1;
                if difference > result.worst_away_from_edges {
                    (result.worst_away_from_edges, result.worst_away_at) = (difference, (x, y));
                }
            }
        }
    }
    let count = (width * height) as f64;
    result.mean = sum as f64 / count;
    result.share_away_from_edges = away as f64 / count;
    result
}

/// Prints how far `chip` (NV12) is from the processor's picture (4:2:0
/// planes); says whether it stays within plan 7's 2 of 255 away from edges.
#[cfg(target_os = "windows")]
pub(crate) fn report_difference(name: &str, processor: &[u8], chip_nv12: &[u8]) -> bool {
    let (width, height) = (CANVAS.0 as usize, CANVAS.1 as usize);
    let (luma, chroma) = (width * height, width / 2 * (height / 2));
    assert_eq!(processor.len(), luma + 2 * chroma);
    assert_eq!(chip_nv12.len(), luma + 2 * chroma);
    let of_chip = |offset: usize| -> Vec<u8> {
        chip_nv12[luma + offset..]
            .iter()
            .step_by(2)
            .copied()
            .collect()
    };
    let (chip_u, chip_v) = (of_chip(0), of_chip(1));
    let mut within = true;
    for (plane, left, right, w, h) in [
        ("Y", &processor[..luma], &chip_nv12[..luma], width, height),
        (
            "U",
            &processor[luma..luma + chroma],
            &chip_u[..],
            width / 2,
            height / 2,
        ),
        (
            "V",
            &processor[luma + chroma..],
            &chip_v[..],
            width / 2,
            height / 2,
        ),
    ] {
        let found = plane_difference(left, right, w, h);
        within &= found.worst_away_from_edges <= 2;
        println!(
            "CAMERA LAYOUT picture, {name}, {plane}: away from edges worst {} at {:?} ({:.0} % of the picture), anywhere worst {} at {:?}, mean {:.3}",
            found.worst_away_from_edges,
            found.worst_away_at,
            found.share_away_from_edges * 100.0,
            found.worst,
            found.worst_at,
            found.mean,
        );
    }
    within
}

fn at_share(values: &mut [f64], share: f64) -> f64 {
    values.sort_by(f64::total_cmp);
    values[((values.len() - 1) as f64 * share).round() as usize]
}

pub(crate) fn run() {
    println!(
        "CAMERA LAYOUT machine: {} {}, processor {}, {} cores, {} compositor threads, debug assertions {}",
        std::env::consts::OS,
        std::env::consts::ARCH,
        std::env::var("PROCESSOR_IDENTIFIER").unwrap_or_else(|_| "not named".to_string()),
        std::thread::available_parallelism().map_or(1, |cores| cores.get()),
        compositor_cpu_pool().current_num_threads(),
        cfg!(debug_assertions)
    );
    let layouts = layouts();
    let mut bytes = vec![0; raw_yuv420p_len(CANVAS.0, CANVAS.1)];
    let mut slowest = 0.0_f64;
    for shown in &layouts {
        let mut times = Vec::with_capacity(ROUNDS);
        for round in 0..ROUNDS + 5 {
            let started = Instant::now();
            draw_on_processor(shown, &mut bytes);
            if round >= 5 {
                times.push(started.elapsed().as_secs_f64() * 1000.0);
            }
        }
        let median = at_share(&mut times, 0.5);
        slowest = slowest.max(median);
        println!(
            "CAMERA LAYOUT time, {}: {median:.2} ms on the processor (95 % under {:.2})",
            shown.name,
            at_share(&mut times, 0.95)
        );
    }
    println!(
        "CAMERA LAYOUT rule, time: slowest {slowest:.2} ms, over 10 ms: {}",
        if slowest > 10.0 { "YES" } else { "NO" }
    );
    #[cfg(target_os = "windows")]
    crate::windows_d3d11_session::compare_camera_layout_pictures(&layouts);
}
