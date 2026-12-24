use super::super::{
    SrtPicture, camera_capture_target_dimensions, frame_source_locked,
    initial_preview_camera_state, nv12_to_bgra, publish_bgra_frame_at, publish_srt_frame, std_mpsc,
    yuv422_to_bgra,
};
use super::*;
use crate::screen_frames::LumaImage;

const W: u32 = 64;
const H: u32 = 36;

/// A camera slot whose running capture is `shared`.
pub(in crate::preview_camera) fn camera_showing(
    shared: &Arc<StdMutex<PreviewCameraShared>>,
) -> PreviewCameraSlot {
    let mut slot = initial_preview_camera_state();
    run_capture(&mut slot, shared, 1);
    Arc::new(tokio::sync::Mutex::new(slot))
}

fn run_capture(
    slot: &mut super::super::PreviewCameraRuntime,
    shared: &Arc<StdMutex<PreviewCameraShared>>,
    generation: u64,
) {
    let layout = crate::protocol::default_layout_settings();
    let video = crate::protocol::VideoSettings {
        preset: crate::protocol::VideoPreset::Tutorial720p30,
        width: 1280,
        height: 720,
        fps: 30,
        bitrate_kbps: 6_000,
    };
    let capture_target = camera_capture_target_dimensions(&layout, &video);
    *slot.active_generation = Some(generation);
    *slot.active = Some(super::super::NativeCameraPreviewThread {
        stop_tx: std_mpsc::channel().0,
        join_handle: None,
        shared: Arc::clone(shared),
        camera_id: "camera:test".to_string(),
        device_unique_id: "test".to_string(),
        ffmpeg_path: "ffmpeg".to_string(),
        layout,
        video,
        effective_fps: 30,
        configured_output: (W, H),
        capture_target,
    });
}

fn new_shared() -> Arc<StdMutex<PreviewCameraShared>> {
    Arc::default()
}

fn picture(value: u8) -> Vec<u8> {
    [value, value, value, 255].repeat((W * H) as usize)
}

fn publish(shared: &Arc<StdMutex<PreviewCameraShared>>, value: u8, captured_at: Instant) {
    publish_bgra_frame_at(shared, W, H, picture(value), captured_at);
}

fn copies(shared: &Arc<StdMutex<PreviewCameraShared>>) -> u64 {
    lock(shared).grey_tap.copies()
}

#[tokio::test]
async fn a_reader_takes_the_newest_frame_once_and_counts_the_rest() {
    let shared = new_shared();
    let start = Instant::now();
    let mut reader = CameraFrameReader::published(camera_showing(&shared), 240.0)
        .await
        .unwrap();
    assert!(reader.try_next(start).is_none(), "no frame yet");
    for step in 0..3_u64 {
        publish(&shared, step as u8 + 1, start + Duration::from_millis(step));
    }
    let read = reader.try_next(start).unwrap();
    assert_eq!(read.bgra(W).unwrap().bytes[0], 3, "the newest of three");
    assert_eq!(read.captured_at(), start + Duration::from_millis(2));
    let later = start + Duration::from_secs(1);
    assert!(reader.try_next(later).is_none(), "never the same one twice");
    publish(&shared, 9, later);
    publish(&shared, 10, later);
    assert_eq!(
        reader.try_next(later).unwrap().stage(),
        CameraFrameStage::Raw
    );
    let stats = reader.stats();
    assert_eq!((stats.frames, stats.raw, stats.skipped), (2, 2, 1));
}

#[tokio::test]
async fn the_rate_cap_holds_at_5_10_and_30_hz() {
    for (hz, fps, expected) in [
        (5.0, 30.0, 50),
        (10.0, 30.0, 100),
        (30.0, 30.0, 300),
        (30.0, 60.0, 300),
        (10.0, 24.0, 100),
    ] {
        let shared = new_shared();
        let start = Instant::now();
        let camera = camera_showing(&shared);
        let mut reader = CameraFrameReader::published(Arc::clone(&camera), hz)
            .await
            .unwrap();
        let mut grey = CameraFrameReader::pre_effect_grey(camera, hz, W)
            .await
            .unwrap();
        for frame in 0..(fps * 10.0) as u32 {
            // Every other frame comes 3 ms late.
            let late = f64::from(frame % 2) * 0.003;
            let at = start + Duration::from_secs_f64(f64::from(frame) / fps + late);
            publish(&shared, frame as u8, at);
            reader.try_next(at);
            grey.try_next(at);
        }
        let read = reader.stats().frames;
        assert!(
            read.abs_diff(expected) <= 1,
            "{hz} Hz of {fps} fps: {read} frames in 10 s"
        );
        let grey_expected = expected.min(100);
        assert!(
            grey.stats().frames.abs_diff(grey_expected) <= 1
                && copies(&shared).abs_diff(grey_expected) <= 1,
            "{hz} Hz grey of {fps} fps: {} read, {} made",
            grey.stats().frames,
            copies(&shared)
        );
    }
}

#[tokio::test]
async fn a_layout_change_keeps_a_reader_and_a_new_capture_ends_it() {
    let shared = new_shared();
    let camera = camera_showing(&shared);
    let mut reader = CameraFrameReader::published(Arc::clone(&camera), 240.0)
        .await
        .unwrap();
    // What a scene switch that keeps the camera running writes.
    camera
        .lock()
        .await
        .active
        .as_mut()
        .unwrap()
        .layout
        .camera_mirror = true;
    publish(&shared, 7, Instant::now());
    assert!(reader.next().await.is_some(), "the capture still runs");
    run_capture(&mut *camera.lock().await, &new_shared(), 2);
    publish(&shared, 8, Instant::now());
    assert!(reader.next().await.is_none(), "another capture took over");

    let mut reader = CameraFrameReader::published(Arc::clone(&camera), 240.0)
        .await
        .unwrap();
    *camera.lock().await.active = None;
    assert!(reader.next().await.is_none(), "the capture stopped");
    assert!(
        CameraFrameReader::published(camera, 240.0).await.is_none(),
        "a closed camera has no reader"
    );
}

#[tokio::test]
async fn a_waiting_reader_gets_the_next_frame() {
    let shared = new_shared();
    let mut reader = CameraFrameReader::published(camera_showing(&shared), 30.0)
        .await
        .unwrap();
    let waiting = tokio::spawn(async move { reader.next().await.map(|frame| frame.width()) });
    tokio::task::yield_now().await;
    publish(&shared, 1, Instant::now());
    let read = tokio::time::timeout(Duration::from_secs(10), waiting).await;
    assert_eq!(read.unwrap().unwrap(), Some(W));
}

/// A gradient with some colour in it: `(luma, cb, cr)` in video range.
fn ycbcr(x: u32, y: u32) -> (u8, u8, u8) {
    let luma = 40 + (x * 120 / W + y * 40 / H) as u8;
    let cb = 118 + (x / 2 * 20 / (W / 2)) as u8;
    let cr = 138 - (y / 2 * 20 / (H / 2)) as u8;
    (luma, cb, cr)
}

fn nv12_planes(stride: usize) -> (Vec<u8>, Vec<u8>) {
    let mut luma = vec![0; stride * H as usize];
    let mut chroma = vec![0; stride * H as usize / 2];
    for y in 0..H {
        for x in 0..W {
            let (value, cb, cr) = ycbcr(x, y);
            luma[y as usize * stride + x as usize] = value;
            if x % 2 == 0 && y % 2 == 0 {
                let at = y as usize / 2 * stride + x as usize;
                (chroma[at], chroma[at + 1]) = (cb, cr);
            }
        }
    }
    (luma, chroma)
}

fn packed_422(stride: usize, layout: LumaLayout) -> Vec<u8> {
    let mut packed = vec![0; stride * H as usize];
    let (luma_at, chroma_at) = if layout == LumaLayout::Uyvy {
        (1, 0)
    } else {
        (0, 1)
    };
    for y in 0..H {
        for x in 0..W {
            let (value, ..) = ycbcr(x, y);
            let (_, cb, cr) = ycbcr(x & !1, y & !1);
            let at = y as usize * stride + x as usize * 2;
            packed[at + luma_at] = value;
            packed[at + chroma_at] = if x % 2 == 0 { cb } else { cr };
        }
    }
    packed
}

fn grey_of_bgra(bytes: &[u8], max_side: u32) -> LumaImage {
    downscale_bgra(bytes, W, H, W as usize * 4, max_side)
        .unwrap()
        .luma()
}

fn assert_close(a: &LumaImage, b: &LumaImage, levels: u8, what: &str) {
    assert_eq!((a.width, a.height), (b.width, b.height), "{what}");
    let worst = a
        .values
        .iter()
        .zip(&b.values)
        .map(|(a, b)| a.abs_diff(*b))
        .max()
        .unwrap();
    assert!(worst <= levels, "{what}: {worst} levels apart");
}

#[test]
fn the_grey_of_every_capture_format_agrees_with_its_bgra() {
    let stride = W as usize + 16;
    let (luma, chroma) = nv12_planes(stride);
    let mut bgra = vec![0; (W * H * 4) as usize];
    for max_side in [W, W / 2, 20, 7] {
        for full_range in [false, true] {
            nv12_to_bgra(
                &luma, stride, &chroma, stride, W as usize, H as usize, full_range, &mut bgra,
            );
            let layout = LumaLayout::Plane { full_range };
            let grey = downscale_luma(&luma, (W, H), stride, layout, max_side).unwrap();
            assert_close(&grey, &grey_of_bgra(&bgra, max_side), 2, "NV12");
        }
        for layout in [LumaLayout::Uyvy, LumaLayout::Yuy2] {
            let stride = W as usize * 2 + 32;
            let packed = packed_422(stride, layout);
            let uyvy = layout == LumaLayout::Uyvy;
            yuv422_to_bgra(&packed, stride, W as usize, H as usize, uyvy, &mut bgra);
            let grey = downscale_luma(&packed, (W, H), stride, layout, max_side).unwrap();
            assert_close(&grey, &grey_of_bgra(&bgra, max_side), 2, "4:2:2");
        }
    }
    let plane = LumaLayout::Plane { full_range: false };
    assert!(
        downscale_luma(&luma[..100], (W, H), stride, plane, W).is_none(),
        "a short buffer is refused"
    );
}

#[tokio::test]
async fn nothing_is_copied_while_nobody_reads() {
    let shared = new_shared();
    let camera = camera_showing(&shared);
    let start = Instant::now();
    let every_publish_point = |step: u64| {
        publish(&shared, 1, start + Duration::from_secs(step));
        publish_srt_frame(&shared, SrtPicture::Sender, W, H, picture(2), None);
    };
    every_publish_point(0);
    assert_eq!(copies(&shared), 0);

    // A reader of what the outputs draw asks for no grey copy.
    let mut published = CameraFrameReader::published(Arc::clone(&camera), 30.0)
        .await
        .unwrap();
    every_publish_point(1);
    assert!(published.try_next(Instant::now()).is_some());
    assert_eq!(copies(&shared), 0);

    let grey = CameraFrameReader::pre_effect_grey(camera, 10.0, 32)
        .await
        .unwrap();
    publish(&shared, 3, start + Duration::from_secs(2));
    assert_eq!(copies(&shared), 1);
    drop(grey);
    every_publish_point(3);
    assert_eq!(copies(&shared), 1, "the last reader left");
    assert!(lock(&shared).grey_tap.latest.is_none(), "and its picture");
}

#[tokio::test]
async fn the_grey_copy_is_small_and_the_srt_path_makes_it_too() {
    let shared = new_shared();
    let camera = camera_showing(&shared);
    let mut grey = CameraFrameReader::pre_effect_grey(Arc::clone(&camera), 10.0, 4_000)
        .await
        .unwrap();
    let start = Instant::now();
    publish(&shared, 120, start);
    let read = grey.try_next(start).unwrap();
    assert_eq!(
        (read.image.width, read.image.height),
        (W / 2, H / 2),
        "never over half the camera's size"
    );
    assert_eq!(read.captured_at, start);
    assert!(
        read.image
            .values
            .iter()
            .all(|value| value.abs_diff(120) <= 1)
    );

    let shared = new_shared();
    let mut grey = CameraFrameReader::pre_effect_grey(camera_showing(&shared), 10.0, 16)
        .await
        .unwrap();
    // Videorc's own waiting still is no camera picture.
    publish_srt_frame(&shared, SrtPicture::Still, W, H, picture(1), None);
    assert!(grey.try_next(Instant::now()).is_none());
    publish_srt_frame(&shared, SrtPicture::Sender, W, H, picture(77), None);
    let read = grey.try_next(Instant::now()).unwrap();
    assert_eq!((read.image.width, read.image.height), (16, 9));
    assert!(
        read.image
            .values
            .iter()
            .all(|value| value.abs_diff(77) <= 1)
    );
}

/// Plan 278: only derived data leaves a worker. If one of these ever became
/// `Serialize`, `marker` would be ambiguous and this would not compile.
#[test]
fn a_frame_never_serializes() {
    trait Ambiguous<A> {
        fn marker() {}
    }
    impl<T: ?Sized> Ambiguous<()> for T {}
    struct Serializes;
    impl<T: ?Sized + serde::Serialize> Ambiguous<Serializes> for T {}
    let _ = <CameraFrameView as Ambiguous<_>>::marker;
    let _ = <GreyFrame as Ambiguous<_>>::marker;
    let _ = <BgraImage as Ambiguous<_>>::marker;
    let _ = <LumaImage as Ambiguous<_>>::marker;
}

#[tokio::test]
async fn debug_prints_sizes_and_never_pixels() {
    let shared = new_shared();
    publish(&shared, 201, Instant::now());
    let mut reader = CameraFrameReader::published(camera_showing(&shared), 30.0)
        .await
        .unwrap();
    let view = reader.try_next(Instant::now()).unwrap();
    let text = format!("{view:?} {:?}", view.luma(8).unwrap());
    assert!(
        text.contains("width: 64") && !text.contains("201"),
        "{text}"
    );
}

#[tokio::test]
async fn the_frame_source_names_the_capture_the_reader_reads() {
    let shared = new_shared();
    let camera = camera_showing(&shared);
    let source = frame_source_locked(&*camera.lock().await).unwrap();
    assert!(Arc::ptr_eq(&source.shared, &shared));
}

#[cfg(target_os = "macos")]
mod macos {
    use std::ptr::NonNull;

    use objc2_core_foundation::CFRetained;
    use objc2_core_video::{
        CVPixelBuffer, CVPixelBufferCreate, CVPixelBufferGetBaseAddress,
        CVPixelBufferGetBaseAddressOfPlane, CVPixelBufferGetBytesPerRow,
        CVPixelBufferGetBytesPerRowOfPlane, CVPixelBufferLockBaseAddress, CVPixelBufferLockFlags,
        CVPixelBufferUnlockBaseAddress, kCVPixelFormatType_32BGRA,
        kCVPixelFormatType_420YpCbCr8BiPlanarFullRange,
        kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange, kCVPixelFormatType_422YpCbCr8,
        kCVPixelFormatType_422YpCbCr8_yuvs,
    };

    use super::super::super::macos::grey_of_pixel_buffer;
    use super::*;
    use crate::frame_store::RetainedPixelBuffer;

    fn write_rows(base: *mut u8, stride: usize, rows: &[u8], row_bytes: usize) {
        for (row, line) in rows.chunks_exact(row_bytes).enumerate() {
            // SAFETY: the buffer is locked and holds `stride` bytes a row.
            unsafe {
                std::ptr::copy_nonoverlapping(line.as_ptr(), base.add(row * stride), row_bytes)
            };
        }
    }

    fn buffer(format: u32, planes: &[(&[u8], usize)]) -> CFRetained<CVPixelBuffer> {
        let mut made: *mut CVPixelBuffer = std::ptr::null_mut();
        // SAFETY: a plain buffer, filled under its own lock.
        unsafe {
            let code = CVPixelBufferCreate(
                None,
                W as usize,
                H as usize,
                format,
                None,
                NonNull::from(&mut made),
            );
            assert_eq!(code, 0);
            let made = CFRetained::from_raw(NonNull::new(made).unwrap());
            assert_eq!(
                CVPixelBufferLockBaseAddress(&made, CVPixelBufferLockFlags(0)),
                0
            );
            if let [(rows, row_bytes)] = planes {
                let stride = CVPixelBufferGetBytesPerRow(&made);
                let base = CVPixelBufferGetBaseAddress(&made).cast();
                write_rows(base, stride, rows, *row_bytes);
            } else {
                for (plane, (rows, row_bytes)) in planes.iter().enumerate() {
                    let stride = CVPixelBufferGetBytesPerRowOfPlane(&made, plane);
                    let base = CVPixelBufferGetBaseAddressOfPlane(&made, plane).cast();
                    write_rows(base, stride, rows, *row_bytes);
                }
            }
            CVPixelBufferUnlockBaseAddress(&made, CVPixelBufferLockFlags(0));
            made
        }
    }

    #[test]
    fn a_zero_copy_frame_reads_like_its_bytes() {
        let bytes: Vec<u8> = (0..H)
            .flat_map(|y| (0..W).flat_map(move |x| [x as u8 * 3, y as u8 * 5, 90, 255]))
            .collect();
        let pixel_buffer = buffer(kCVPixelFormatType_32BGRA, &[(&bytes, W as usize * 4)]);
        let view = |bytes: Vec<u8>, buffer: Option<RetainedPixelBuffer>| {
            let shared = new_shared();
            let frame = lock(&shared).frame_store.publish_with_source_handles(
                1,
                W,
                H,
                PreviewCameraPixelFormat::Bgra8,
                Instant::now(),
                bytes,
                None,
                buffer,
            );
            CameraFrameView {
                arrived_at: frame.captured_at,
                frame,
                stage: CameraFrameStage::Raw,
            }
        };
        let copied = view(bytes, None);
        let zero_copy = view(Vec::new(), Some(RetainedPixelBuffer::new(pixel_buffer)));
        assert!(!zero_copy.has_cpu_bytes() && zero_copy.pixel_buffer().is_some());
        for max_side in [W, 20, 9] {
            let (a, b) = (
                copied.bgra(max_side).unwrap(),
                zero_copy.bgra(max_side).unwrap(),
            );
            let worst = a
                .bytes
                .iter()
                .zip(&b.bytes)
                .map(|(a, b)| a.abs_diff(*b))
                .max();
            assert!(worst <= Some(1), "BGRA at {max_side}: {worst:?}");
            assert_close(
                &copied.luma(max_side).unwrap(),
                &zero_copy.luma(max_side).unwrap(),
                1,
                "luma",
            );
        }
    }

    #[test]
    fn the_grey_of_a_capture_buffer_agrees_with_its_bgra() {
        let (width, height) = (W as usize, H as usize);
        let (luma, chroma) = nv12_planes(width);
        let mut bgra = vec![0; width * height * 4];
        for (format, full_range) in [
            (kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange, false),
            (kCVPixelFormatType_420YpCbCr8BiPlanarFullRange, true),
        ] {
            nv12_to_bgra(
                &luma, width, &chroma, width, width, height, full_range, &mut bgra,
            );
            let nv12 = buffer(format, &[(&luma, width), (&chroma, width)]);
            let grey = grey_of_pixel_buffer(&nv12, 20).unwrap();
            assert_close(&grey, &grey_of_bgra(&bgra, 20), 2, "NV12");
            let same = buffer(kCVPixelFormatType_32BGRA, &[(&bgra, width * 4)]);
            let grey = grey_of_pixel_buffer(&same, 20).unwrap();
            assert_close(&grey, &grey_of_bgra(&bgra, 20), 1, "BGRA");
        }
        for (format, layout) in [
            (kCVPixelFormatType_422YpCbCr8, LumaLayout::Uyvy),
            (kCVPixelFormatType_422YpCbCr8_yuvs, LumaLayout::Yuy2),
        ] {
            let packed = packed_422(width * 2, layout);
            let uyvy = layout == LumaLayout::Uyvy;
            yuv422_to_bgra(&packed, width * 2, width, height, uyvy, &mut bgra);
            let made = buffer(format, &[(&packed, width * 2)]);
            let grey = grey_of_pixel_buffer(&made, 20).unwrap();
            assert_close(&grey, &grey_of_bgra(&bgra, 20), 2, "4:2:2");
        }
    }
}
