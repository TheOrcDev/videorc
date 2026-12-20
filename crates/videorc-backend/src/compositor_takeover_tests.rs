//! A takeover covers the whole output frame (owner fix list 2026-12-17,
//! item 14): edge to edge on 16:9 and 9:16, a picture of another aspect
//! scaled to cover (cropped, never letterboxed), and no scene pixel under
//! it: not the background's ring, not a source. The CPU path draws every
//! leg off macOS and the fallbacks everywhere; the Linux GLES plan and the
//! Windows D3D11 layer keep the same rule (`windows_d3d11_session.rs`), and
//! the Metal path shares `takeover_rect_pixels` and `TAKEOVER_CONTAIN`.
use super::*;

const LANDSCAPE: (u32, u32) = (64, 36);
const PORTRAIT: (u32, u32) = (36, 64);

/// A scene a takeover must hide: a red background on the classic 80 %
/// stage (a ring of background around the sources) and a full-stage test
/// pattern on it.
fn staged_scene() -> CompositorSceneSnapshot {
    let mut scene = crate::scene::default_scene();
    let transform = SceneTransform {
        x: 0.0,
        y: 0.0,
        width: 1.0,
        height: 1.0,
        crop_left: 0.0,
        crop_top: 0.0,
        crop_right: 0.0,
        crop_bottom: 0.0,
    };
    scene.sources.push(SceneSource {
        id: "source:pattern".into(),
        name: "Pattern".into(),
        kind: SceneSourceKind::TestPattern,
        device_id: None,
        transform: transform.clone(),
        default_transform: transform,
        visible: true,
        locked: false,
    });
    scene.background = Some(EffectiveSceneBackground {
        asset_id: "background-red".into(),
        managed_asset_path: "/tmp/background-red.png".into(),
        fit: BackgroundFit::Fill,
        scale: 100.0,
        offset_x: 0.0,
        offset_y: 0.0,
        blur_px: 0.0,
        dim_percent: 0.0,
        saturation_percent: 100.0,
        vignette_percent: 0.0,
        visibility_percent: 40.0,
        live: None,
    });
    let mut layout = crate::protocol::default_layout_settings();
    layout.layout_preset = crate::protocol::LayoutPreset::ScreenOnly;
    CompositorSceneSnapshot {
        synthetic_hard_content: false,
        selected_sources: None,
        revision: 1,
        scene: Some(scene),
        layout,
        active_screen: None,
    }
}

fn picture(width: u32, height: u32, pixel: impl Fn(u32, u32) -> [u8; 4]) -> CompositorImageSource {
    let rgba: Vec<u8> = (0..height)
        .flat_map(|y| (0..width).map(move |x| (x, y)))
        .flat_map(|(x, y)| pixel(x, y))
        .collect();
    let bgra = rgba
        .chunks_exact(4)
        .flat_map(|p| [p[2], p[1], p[0], p[3]])
        .collect();
    CompositorImageSource {
        image_path: "picture.png".into(),
        file_revision: None,
        width: Some(width),
        height: Some(height),
        rgba: Some(Arc::new(rgba)),
        bgra: Some(Arc::new(bgra)),
        content_revision: 1,
        state: "ready".into(),
        message: None,
    }
}

fn solid(width: u32, height: u32, rgb: [u8; 3]) -> CompositorImageSource {
    picture(width, height, |_, _| [rgb[0], rgb[1], rgb[2], 255])
}

fn render(
    canvas: (u32, u32),
    snapshot: &CompositorSceneSnapshot,
    takeover: Option<&CompositorImageSource>,
    background: &CompositorImageSource,
) -> Vec<u8> {
    let mut bytes = vec![0; raw_yuv420p_len(canvas.0, canvas.1)];
    render_compositor_yuv420p_frame(
        CompositorRenderInputs {
            sequence: 7,
            width: canvas.0,
            height: canvas.1,
            snapshot: Some(snapshot),
            active_image_source: takeover,
            background_image_source: Some(background),
            camera_frame: None,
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
        &mut bytes,
    );
    bytes
}

fn luma_at(frame: &[u8], canvas: (u32, u32), x: u32, y: u32) -> u8 {
    frame[(y * canvas.0 + x) as usize]
}

/// Every luma and chroma sample of the frame is the takeover's colour.
fn assert_only(frame: &[u8], canvas: (u32, u32), rgb: [u8; 3], what: &str) {
    let (y, u, v) = rgb_to_yuv(rgb[0], rgb[1], rgb[2]);
    let luma = (canvas.0 * canvas.1) as usize;
    let chroma = luma / 4;
    for (index, sample) in frame[..luma].iter().enumerate() {
        let (x, row) = (index as u32 % canvas.0, index as u32 / canvas.0);
        assert!(
            sample.abs_diff(y) <= 1,
            "{what}: luma {sample} at ({x}, {row}) is not the takeover's {y}"
        );
    }
    assert!(
        frame[luma..luma + chroma]
            .iter()
            .all(|sample| sample.abs_diff(u) <= 1),
        "{what}: U shows something other than the takeover"
    );
    assert!(
        frame[luma + chroma..luma + 2 * chroma]
            .iter()
            .all(|sample| sample.abs_diff(v) <= 1),
        "{what}: V shows something other than the takeover"
    );
}

#[test]
fn the_scene_shows_a_background_ring_without_a_takeover() {
    // The fixture's own check: with no takeover the red background ring is
    // on the frame's edge, so the tests below would see it if it leaked.
    let scene = staged_scene();
    let red = solid(16, 9, [255, 0, 0]);
    let (red_y, _, _) = rgb_to_yuv(255, 0, 0);
    for canvas in [LANDSCAPE, PORTRAIT] {
        let frame = render(canvas, &scene, None, &red);
        assert!(
            luma_at(&frame, canvas, 0, 0).abs_diff(red_y) <= 1,
            "{canvas:?}: the background ring is drawn"
        );
    }
}

#[test]
fn a_takeover_covers_the_whole_frame_with_no_scene_pixels_on_16_9_and_9_16() {
    let scene = staged_scene();
    let red = solid(16, 9, [255, 0, 0]);
    let white = [255, 255, 255];
    // Pictures of the canvas's aspect, of the other orientation, square,
    // and very wide or tall: each must reach every edge.
    for canvas in [LANDSCAPE, PORTRAIT] {
        for (width, height) in [(16, 9), (9, 16), (12, 12), (40, 8), (6, 30)] {
            let takeover = solid(width, height, white);
            let frame = render(canvas, &scene, Some(&takeover), &red);
            assert_only(
                &frame,
                canvas,
                white,
                &format!("{width}x{height} takeover on {canvas:?}"),
            );
        }
    }
}

#[test]
fn a_takeover_of_another_aspect_is_cropped_to_cover_not_letterboxed() {
    let scene = staged_scene();
    let red = solid(16, 9, [255, 0, 0]);
    // A square picture: blue left and right halves' outer quarters, white
    // across the middle. Covering a 16:9 frame crops its top and bottom,
    // so the blue reaches the left and right edges and nothing else does;
    // a contained picture would sit in a box with the scene beside it.
    let square = picture(36, 36, |x, _| {
        if !(4..32).contains(&x) {
            [0, 0, 255, 255]
        } else {
            [255, 255, 255, 255]
        }
    });
    let frame = render(LANDSCAPE, &scene, Some(&square), &red);
    let (blue_y, _, _) = rgb_to_yuv(0, 0, 255);
    let (white_y, _, _) = rgb_to_yuv(255, 255, 255);
    for y in 0..LANDSCAPE.1 {
        assert!(
            luma_at(&frame, LANDSCAPE, 0, y).abs_diff(blue_y) <= 1,
            "row {y}: the picture's left band reaches the frame's left edge"
        );
        assert!(
            luma_at(&frame, LANDSCAPE, LANDSCAPE.0 - 1, y).abs_diff(blue_y) <= 1,
            "row {y}: the picture's right band reaches the frame's right edge"
        );
        assert!(
            luma_at(&frame, LANDSCAPE, LANDSCAPE.0 / 2, y).abs_diff(white_y) <= 1,
            "row {y}: the middle is the picture, top to bottom"
        );
    }

    // The same square on 9:16 crops its sides: the blue bands go and only
    // white is left, edge to edge.
    let frame = render(PORTRAIT, &scene, Some(&square), &red);
    assert_only(&frame, PORTRAIT, [255, 255, 255], "square on 9:16");
}

#[test]
fn a_takeover_that_cannot_be_read_still_hides_the_whole_scene() {
    let scene = staged_scene();
    let red = solid(16, 9, [255, 0, 0]);
    let missing = CompositorImageSource {
        image_path: "missing.png".into(),
        file_revision: None,
        width: None,
        height: None,
        rgba: None,
        bgra: None,
        content_revision: 1,
        state: "source-missing".into(),
        message: Some("Image unavailable".into()),
    };
    for canvas in [LANDSCAPE, PORTRAIT] {
        let frame = render(canvas, &scene, Some(&missing), &red);
        let luma = (canvas.0 * canvas.1) as usize;
        // The red background (and the colour pattern) would put chroma off
        // neutral anywhere they showed.
        assert!(
            frame[luma..].iter().all(|sample| sample.abs_diff(128) <= 1),
            "{canvas:?}: the scene shows around an unreadable takeover"
        );
    }
}

/// The Linux GLES plan for a takeover is one opaque layer over the whole
/// canvas, cropped to cover: no background layer and no source layer.
#[cfg(target_os = "linux")]
#[test]
fn the_linux_gles_plan_draws_only_the_takeover_over_the_whole_canvas() {
    let scene = staged_scene();
    let red = solid(16, 9, [255, 0, 0]);
    for canvas in [LANDSCAPE, PORTRAIT] {
        let takeover = solid(12, 12, [255, 255, 255]);
        let inputs = CompositorRenderInputs {
            sequence: 7,
            width: canvas.0,
            height: canvas.1,
            snapshot: Some(&scene),
            active_image_source: Some(&takeover),
            background_image_source: Some(&red),
            camera_frame: None,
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
        };
        let layers = linux_scene_layers(inputs, &[]).expect("a takeover plans on GLES");
        assert_eq!(layers.len(), 1, "{canvas:?}: only the takeover is drawn");
        let layer = &layers[0];
        assert_eq!(
            layer.dest_rect,
            [0, 0, canvas.0 as i32, canvas.1 as i32],
            "{canvas:?}: edge to edge"
        );
        assert!(layer.opaque);
        // Cover crops the square to the canvas's aspect: a 12x12 picture
        // shows 12x6.75 on 16:9 and 6.75x12 on 9:16, centred.
        let [x, y, width, height] = layer.src_pixel_rect;
        if canvas.0 > canvas.1 {
            assert_eq!((x, width), (0.0, 12.0), "{canvas:?}: full width");
            assert!(
                height < 12.0 && y > 0.0,
                "{canvas:?}: top and bottom cropped"
            );
        } else {
            assert_eq!((y, height), (0.0, 12.0), "{canvas:?}: full height");
            assert!(width < 12.0 && x > 0.0, "{canvas:?}: sides cropped");
        }
    }
}

/// Plan 268 V2: a playing video takeover's newest frame stands in for its
/// still on the takeover layer, with its own revision, and covers the whole
/// frame like any takeover; a picture takeover never takes a frame.
#[test]
fn a_video_takeovers_frame_stands_in_for_its_still() {
    let scene = staged_scene();
    let red = solid(16, 9, [255, 0, 0]);
    let still = solid(16, 9, [255, 255, 255]);
    let frames = crate::video_takeover_player::TakeoverFrames::default();
    let mut screen = StreamScreen {
        id: "intro".into(),
        name: "Intro".into(),
        image_path: "/tmp/intro.png".into(),
        thumbnail_path: None,
        sort_order: 0,
        status: crate::protocol::StreamScreenStatus::Ready,
        created_at: String::new(),
        updated_at: String::new(),
        video: Some(crate::protocol::StreamScreenVideo {
            file_path: "/tmp/intro.mp4".into(),
            duration_ms: 1_000,
            width: 16,
            height: 9,
            fps_milli: 30_000,
            audio_path: None,
            audio_offset_ms: 0,
            level_db: 0.0,
            volume_db: 0.0,
            loop_playback: false,
        }),
    };

    // Before the first frame: the still (the video's first frame).
    let shown = takeover_frame_or_still(Some(&screen), Some(&still), &frames).unwrap();
    assert_eq!(shown.content_revision, still.content_revision);

    // A blue frame lands: it is drawn edge to edge in place of the still.
    let blue_bgra: Vec<u8> = std::iter::repeat_n([255u8, 0, 0, 255], 16 * 9)
        .flatten()
        .collect();
    frames.publish_for_test("intro", blue_bgra.clone(), 16, 9);
    let shown = takeover_frame_or_still(Some(&screen), Some(&still), &frames).unwrap();
    assert!(shown.content_revision > still.content_revision);
    assert_eq!(
        shown.image_path, still.image_path,
        "the frame keeps the still's path"
    );
    for canvas in [LANDSCAPE, PORTRAIT] {
        let frame = render(canvas, &scene, Some(&shown), &red);
        assert_only(
            &frame,
            canvas,
            [0, 0, 255],
            &format!("video frame on {canvas:?}"),
        );
    }

    // The next frame has a new revision, so every keyed path re-uploads.
    frames.publish_for_test("intro", blue_bgra, 16, 9);
    let next = takeover_frame_or_still(Some(&screen), Some(&still), &frames).unwrap();
    assert!(next.content_revision > shown.content_revision);

    // A picture takeover with the same id never takes a frame.
    screen.video = None;
    let picture = takeover_frame_or_still(Some(&screen), Some(&still), &frames).unwrap();
    assert_eq!(picture.content_revision, still.content_revision);
    // No takeover, nothing drawn.
    assert!(takeover_frame_or_still(None, Some(&still), &frames).is_none());
}
