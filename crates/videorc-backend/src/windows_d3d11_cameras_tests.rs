//! The cameras here are the numbered fixtures, running through the whole start
//! path, so the list is read exactly as the session's tick reads it.
use super::*;
use crate::camera_cut::tests::two_cameras_on_air;
use crate::preview_camera::try_camera_frame_source_showing;
use crate::protocol::{LayoutPreset, SceneConfigParams};
use crate::scene::scene_from_capture_config;

fn scene(preset: LayoutPreset, main: &str, others: &[&str]) -> Scene {
    let mut layout = crate::protocol::default_layout_settings();
    layout.layout_preset = preset;
    scene_from_capture_config(SceneConfigParams {
        transition_ms: None,
        sources: serde_json::from_value(serde_json::json!({
            "cameraId": main, "cameras": others
        }))
        .unwrap(),
        layout,
        video: None,
        background: None,
        protected_overlay_window_ids: Vec::new(),
    })
}

fn running(state: &AppState, camera_id: &str) -> PreviewCameraFrameSource {
    loop {
        if let Ok(source) = try_camera_frame_source_showing(state, Some(camera_id)) {
            return source.expect("the camera runs");
        }
        std::thread::yield_now();
    }
}

fn shown(uploads: &[CameraUpload]) -> Vec<(u64, &str)> {
    uploads
        .iter()
        .map(|upload| {
            (
                upload.picture.upload_id,
                upload.picture.camera_id.as_deref().unwrap(),
            )
        })
        .collect()
}

fn picture(upload_id: u64, camera_id: Option<&str>) -> CameraPicture {
    CameraPicture {
        upload_id,
        camera_id: camera_id.map(ToString::to_string),
        dimensions: (64, 36),
    }
}

#[test]
fn an_other_cameras_box_never_draws_the_main_camera_in_its_place() {
    let scene = scene(LayoutPreset::DualSplit, "camera-1", &["camera-2"]);
    let [main, other] = scene.sources.as_slice() else {
        panic!("two cameras: {:?}", scene.sources)
    };
    let one = picture(MAIN_CAMERA_UPLOAD_ID, Some("camera-1"));
    let two = picture(OTHER_CAMERA_UPLOAD_ID_BASE, Some("camera-2"));

    let both = [one.clone(), two.clone()];
    assert_eq!(picture_for(&both, main), Some(&one));
    assert_eq!(picture_for(&both, other), Some(&two));
    let main_only = [one.clone()];
    assert_eq!(picture_for(&main_only, main), Some(&one));
    assert_eq!(picture_for(&main_only, other), None);
    let other_only = [two.clone()];
    assert_eq!(picture_for(&other_only, main), None);
    assert_eq!(picture_for(&other_only, other), Some(&two));
    // A frame that says no camera is not the one a box without a device means.
    let mut unnamed = other.clone();
    unnamed.device_id = None;
    assert_eq!(
        picture_for(&[picture(OTHER_CAMERA_UPLOAD_ID_BASE, None)], &unnamed),
        None
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn only_the_cameras_a_scene_shows_are_uploaded() {
    let (state, first, second) = two_cameras_on_air().await;
    let missing = crate::camera_fixture::numbered_fixture_device_id(4);
    let mut cameras = SessionCameras::default();
    cameras.set_main(Some(running(&state, &first)));

    // Both cameras run; a scene with one of them reads one.
    let alone = scene(LayoutPreset::CameraOnly, &first, &[]);
    let uploads = cameras.uploads(&state, std::iter::once(&alone));
    assert_eq!(shown(&uploads), [(MAIN_CAMERA_UPLOAD_ID, first.as_str())]);

    // Its first tick already has the other one's picture.
    let split = scene(LayoutPreset::DualSplit, &first, &[&second]);
    let uploads = cameras.uploads(&state, std::iter::once(&split));
    assert_eq!(
        shown(&uploads),
        [
            (MAIN_CAMERA_UPLOAD_ID, first.as_str()),
            (OTHER_CAMERA_UPLOAD_ID_BASE, second.as_str()),
        ]
    );
    // Shown by both legs, it is still one upload.
    let uploads = cameras.uploads(&state, [&split, &split].into_iter());
    assert_eq!(uploads.len(), 2);

    let mut hidden = split.clone();
    hidden.sources[1].visible = false;
    let uploads = cameras.uploads(&state, std::iter::once(&hidden));
    assert_eq!(shown(&uploads), [(MAIN_CAMERA_UPLOAD_ID, first.as_str())]);

    let not_running = scene(LayoutPreset::DualSplit, &first, &[&missing]);
    let uploads = cameras.uploads(&state, std::iter::once(&not_running));
    assert_eq!(shown(&uploads), [(MAIN_CAMERA_UPLOAD_ID, first.as_str())]);

    // The main camera stopped: the other one goes on.
    cameras.set_main(None);
    let uploads = cameras.uploads(&state, std::iter::once(&split));
    assert_eq!(
        shown(&uploads),
        [(OTHER_CAMERA_UPLOAD_ID_BASE, second.as_str())]
    );
    crate::preview_camera::shutdown_preview_camera(&state).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_revision_names_one_frame_also_when_two_cameras_swap_places() {
    let (state, first, second) = two_cameras_on_air().await;
    let split = scene(LayoutPreset::DualSplit, &first, &[&second]);
    let swapped = scene(LayoutPreset::DualSplit, &second, &[&first]);
    let mut cameras = SessionCameras::default();
    let mut on_texture = std::collections::BTreeMap::<u64, (u64, CameraFrame)>::new();
    let (mut repeats, mut changes) = (0, 0);
    for tick in 0..200 {
        let (main, shown_scene) = if (tick / 25) % 2 == 0 {
            (&first, &split)
        } else {
            (&second, &swapped)
        };
        cameras.set_main(Some(running(&state, main)));
        let uploads = cameras.uploads(&state, std::iter::once(shown_scene));
        assert_eq!(uploads.len(), 2, "no tick of a swap misses a camera");
        for upload in uploads {
            let id = upload.picture.upload_id;
            if let Some((revision, frame)) = on_texture.get(&id) {
                // The GPU keeps an upload id's texture while the revision
                // stays, so equal has to mean the same picture.
                let same_frame = std::ptr::eq(frame.as_ptr(), upload.frame.as_ptr());
                assert_eq!(*revision == upload.revision, same_frame);
                *(if same_frame {
                    &mut repeats
                } else {
                    &mut changes
                }) += 1;
            }
            on_texture.insert(id, (upload.revision, upload.frame));
        }
        std::thread::sleep(Duration::from_millis(4));
    }
    assert!(repeats > 0 && changes > 0, "{repeats} / {changes}");
    crate::preview_camera::shutdown_preview_camera(&state).await;
}

/// Closed is also what happens to a camera whose effect is over the limit: the
/// picture it showed last must not stay, on the program or in its own file.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_closed_camera_leaves_no_picture_behind() {
    let (state, first, second) = two_cameras_on_air().await;
    let split = scene(LayoutPreset::DualSplit, &first, &[&second]);
    let mut cameras = SessionCameras::default();
    cameras.set_main(Some(running(&state, &first)));
    let uploads = cameras.uploads(&state, std::iter::once(&split));
    assert_eq!(uploads.len(), 2);

    // Off the ready list first, so the keeper does not open it again.
    let ready = serde_json::json!({
        "cameras": [{ "cameraId": first }],
        "video": { "preset": "custom", "width": 320, "height": 180, "fps": 30, "bitrateKbps": 1000 },
        "ffmpegPath": "ffmpeg"
    });
    crate::camera_pool::set_ready_cameras(&state, serde_json::from_value(ready).unwrap())
        .await
        .unwrap();
    let entry = state.cameras.entry_showing(Some(second.as_str()));
    crate::preview_camera::close_ready_camera(&state, &entry).await;

    let uploads = cameras.uploads(&state, std::iter::once(&split));
    assert_eq!(shown(&uploads), [(MAIN_CAMERA_UPLOAD_ID, first.as_str())]);
    assert!(cameras.others.is_empty() && cameras.uploaded.len() == 1);
    crate::preview_camera::shutdown_preview_camera(&state).await;
}
