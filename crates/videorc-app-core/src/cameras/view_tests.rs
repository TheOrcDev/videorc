use serde_json::json;
use videorc_protocol::cameras::{CameraCutRefusal, CamerasStatus};

use super::super::{CloseUps, close_up, cut_refusal, entries, is_newer, ready_ids_after};
use super::*;

/// A status as the backend sends it. `state` is its word on the wire.
fn camera(name: &str, state: &str) -> serde_json::Value {
    json!({
        "cameraId": format!("camera:{name}"), "name": format!("{name} camera"),
        "state": state, "main": false, "ready": true, "onStream": false,
        "mode": { "width": 1920, "height": 1080, "fps": 30 },
    })
}

fn with(mut camera: serde_json::Value, more: serde_json::Value) -> serde_json::Value {
    for (key, value) in more.as_object().unwrap() {
        camera[key] = value.clone();
    }
    camera
}

fn main(name: &str) -> serde_json::Value {
    with(
        camera(name, "running"),
        json!({ "main": true, "onStream": true }),
    )
}

fn status(cameras: Vec<serde_json::Value>) -> CamerasStatus {
    serde_json::from_value(json!({ "revision": 7, "cameras": cameras })).unwrap()
}

fn device(name: &str) -> videorc_protocol::Device {
    serde_json::from_value(json!({
        "id": format!("camera:{name}"), "name": format!("{name} camera"),
        "kind": "camera", "status": "available",
    }))
    .unwrap()
}

fn held(cameras: Vec<serde_json::Value>) -> Vec<CameraEntry> {
    entries(&status(cameras), &[])
}

#[test]
fn connected_cameras_follow_the_ready_ones_once_each() {
    let all = entries(
        &status(vec![main("Face"), camera("Desk", "running")]),
        &[device("Wide"), device("Desk"), device("Face")],
    );
    let names: Vec<_> = all
        .iter()
        .map(|camera| (camera.name.as_str(), camera.ready))
        .collect();
    assert_eq!(
        names,
        [
            ("Face camera", true),
            ("Desk camera", true),
            ("Wide camera", false)
        ]
    );
}

#[test]
fn a_main_camera_outside_the_list_still_shows_as_ready() {
    let all = held(vec![
        camera("Desk", "running"),
        with(main("Face"), json!({ "ready": false })),
    ]);
    assert!(all[1].ready);
    // Switching another one on puts it into the list, so a cut away from it
    // doesn't close it.
    assert_eq!(
        ready_ids_after(&all, "camera:Wide", true),
        ["camera:Desk", "camera:Face", "camera:Wide"]
    );
}

#[test]
fn switching_one_off_keeps_the_others_in_order() {
    let all = held(vec![
        main("Face"),
        camera("Desk", "running"),
        camera("Wide", "running"),
    ]);
    assert_eq!(
        ready_ids_after(&all, "camera:Desk", false),
        ["camera:Face", "camera:Wide"]
    );
    // The scenes' camera never leaves the list.
    assert_eq!(ready_ids_after(&all, "camera:Face", false).len(), 3);
    assert_eq!(ready_ids_after(&all, "camera:Desk", true).len(), 3);
}

#[test]
fn a_late_answer_never_undoes_a_newer_event() {
    let kept = status(vec![]);
    let mut next = kept.clone();
    next.revision = 6;
    assert!(!is_newer(Some(&kept), &next));
    assert!(is_newer(None, &next));
    next.revision = 8;
    assert!(is_newer(Some(&kept), &next));
}

#[test]
fn one_camera_keeps_todays_studio() {
    let alone = entries(&status(vec![main("Face")]), &[device("Desk")]);
    assert!(!StripView::of(&[]).shown());
    assert!(!StripView::of(&alone).shown());
    let two = held(vec![main("Face"), camera("Desk", "running")]);
    assert!(StripView::of(&two).shown());
    assert!(StripView::of(&two).has_two_cameras());

    // A camera and its close-up have a strip, and no layout for two cameras.
    let mut close = held(vec![main("Face")]);
    close[0].close_up = Some(super::super::close_up::first());
    assert!(StripView::of(&close).shown());
    assert!(!StripView::of(&close).has_two_cameras());
}

#[test]
fn the_strip_cuts_only_to_a_running_camera_that_is_off_stream() {
    let strip = StripView::of(&held(vec![
        main("Face"),
        camera("Desk", "running"),
        camera("Wide", "starting"),
        camera("Phone", "paused"),
        camera("Old", "failed"),
    ]));
    let shown: Vec<_> = strip
        .cameras
        .iter()
        .map(|camera| (camera.position, camera.can_cut, camera.note.as_deref()))
        .collect();
    assert_eq!(
        shown,
        [
            (1, false, Some("On stream")),
            (2, true, None),
            (3, false, Some("Starting…")),
            (4, false, Some("Paused")),
            (5, false, Some("Can't open")),
        ]
    );
}

#[test]
fn a_cut_replaces_the_main_camera_and_never_the_second_one() {
    let strip = StripView::of(&held(vec![
        with(camera("Face", "running"), json!({ "onStream": true })),
        main("Desk"),
        camera("Wide", "running"),
    ]));
    let shown: Vec<_> = strip
        .cameras
        .iter()
        .map(|camera| (camera.on_stream, camera.can_cut, camera.note.as_deref()))
        .collect();
    assert_eq!(
        shown,
        [
            (false, false, Some("Also on stream")),
            (true, false, Some("On stream")),
            (false, true, None),
        ]
    );
}

#[test]
fn no_card_stands_alone_on_the_last_row() {
    let columns = |count, width| StripView::columns(count, width, 196., 8.);
    assert_eq!(columns(4, 1040.), 4);
    // Three would fit, and leave one over.
    assert_eq!(columns(4, 660.), 2);
    assert_eq!(columns(5, 1040.), 5);
    // Four would fit, and leave one over.
    assert_eq!(columns(5, 1000.), 3);
    assert_eq!(columns(3, 660.), 3);
    assert_eq!(columns(2, 1040.), 2);
    assert_eq!(columns(3, 100.), 1);
    // Before the first paint has measured it.
    assert_eq!(columns(4, 0.), 1);
}

#[test]
fn a_lowered_camera_still_cuts_and_says_why() {
    let strip = StripView::of(&held(vec![
        main("Face"),
        with(
            camera("Desk", "running"),
            json!({
                "mode": { "width": 1280, "height": 720, "fps": 30 },
                "reason": { "code": "usb-shared", "otherCameraId": "camera:Face" },
            }),
        ),
    ]));
    let shown = &strip.cameras[1];
    assert!(shown.can_cut && shown.warn);
    assert_eq!(shown.note.as_deref(), Some("720p"));
    assert_eq!(
        shown.detail.as_deref(),
        Some(
            "Desk camera shares USB bandwidth with Face camera, so it runs at 720p. Another USB port may help, or a USB 3 camera."
        )
    );
}

#[test]
fn the_scenes_camera_and_a_fifth_one_have_locked_switches() {
    let all = entries(
        &status(vec![
            main("Face"),
            camera("Desk", "running"),
            camera("Wide", "running"),
            camera("Phone", "running"),
        ]),
        &[device("Fifth")],
    );
    let view = ReadyCamerasView::of(&all);
    let locked: Vec<_> = view.rows.iter().map(|row| row.locked).collect();
    assert_eq!(
        locked,
        [
            Some(copy::MAIN_LOCKED),
            None,
            None,
            None,
            Some(copy::FULL_LOCKED)
        ]
    );
    assert_eq!(view.rows[0].facts.as_deref(), Some("1080p · 30 fps"));
    assert_eq!(view.rows[4].status, "Off");
    assert_eq!(view.rows[4].position, None);
}

#[test]
fn a_camera_that_cannot_open_says_why_and_offers_another_try() {
    let all = held(vec![
        main("Face"),
        camera("Desk", "running"),
        with(
            camera("Wide", "failed"),
            json!({ "reason": {
                "code": "usb-full", "otherCameraIds": ["camera:Face", "camera:Desk"],
            }}),
        ),
    ]);
    let row = &ReadyCamerasView::of(&all).rows[2];
    assert!(row.can_retry);
    assert_eq!(row.status, "Can't open");
    assert_eq!(
        row.line.as_deref(),
        Some(
            "Wide camera can't open because the USB connection it shares with Face camera and Desk camera is full. Another USB port may help, or a USB 3 camera."
        )
    );
    let refusal = cut_refusal(CameraCutRefusal::Failed, &all[2], &all);
    assert_eq!(refusal.title, "Wide camera isn't ready");
    assert_eq!(refusal.detail, row.line);
}

#[test]
fn a_paused_camera_says_what_to_check() {
    for (continuity, words) in [(true, "iPhone may be locked"), (false, "cable and power")] {
        let all = held(vec![with(
            camera("Phone", "paused"),
            json!({ "reason": { "code": "stalled", "continuity": continuity } }),
        )]);
        let refusal = cut_refusal(CameraCutRefusal::Paused, &all[0], &all);
        assert_eq!(refusal.title, "Phone camera is paused");
        assert!(refusal.detail.unwrap().contains(words));
    }
}

#[test]
fn every_refusal_has_a_title_without_a_period() {
    let all = held(vec![camera("Desk", "running")]);
    for refusal in CameraCutRefusal::ALL {
        let words = cut_refusal(refusal, &all[0], &all);
        assert!(!words.title.is_empty() && !words.title.ends_with('.'));
    }
}

#[test]
fn a_guess_about_usb_never_reads_as_a_fact() {
    let all = held(vec![
        with(
            camera("Desk", "running"),
            json!({ "reason": { "code": "usb-shared", "suspected": true } }),
        ),
        with(
            camera("Card", "failed"),
            json!({ "reason": { "code": "usb-full", "suspected": true } }),
        ),
    ]);
    let lines: Vec<_> = all
        .iter()
        .map(|camera| reason_line(camera, &all).unwrap())
        .collect();
    assert!(lines[0].starts_with("Desk camera may share USB bandwidth with another device"));
    assert!(lines[1].contains("signal") && lines[1].contains("may be full"));
}

/// Its background effect has no place, so it stays off rather than show the
/// room. It opens by itself, so there is nothing to try again.
#[test]
fn a_camera_kept_off_for_its_background_says_so_and_never_looks_like_starting() {
    let all = held(vec![
        main("Face"),
        with(
            camera("Desk", "closed"),
            json!({ "backgroundLimit": 2, "reason": { "code": "background-limit", "limit": 2 } }),
        ),
        camera("Wide", "closed"),
    ]);
    let words = "Desk camera is off because background effects run on two cameras at a time. Turn off another camera's background to use it.";
    let rows = ReadyCamerasView::of(&all).rows;
    assert_eq!((rows[1].status, rows[1].tone), ("Off", Tone::Warn));
    assert_eq!(rows[1].line.as_deref(), Some(words));
    assert!(rows[1].ready && !rows[1].can_retry && rows[1].locked.is_none());
    let strip = StripView::of(&all).cameras;
    assert_eq!(strip[1].note.as_deref(), Some("Off"));
    assert_eq!(strip[1].detail.as_deref(), Some(words));
    assert!(strip[1].warn && !strip[1].starting && !strip[1].can_cut);
    // A closed camera without the reason is on its way.
    assert_eq!(rows[2].status, "Starting…");
    assert!(strip[2].starting && !strip[2].warn);
    let refusal = cut_refusal(CameraCutRefusal::NotReady, &all[1], &all);
    assert_eq!(refusal.title, "Desk camera isn't ready");
    assert_eq!(refusal.detail.as_deref(), Some(words));
    assert_eq!(all[1].background_limit, Some(2));
}

fn close(mut all: Vec<CameraEntry>, names: &[&str], chosen: bool) -> Vec<CameraEntry> {
    let close_ups = CloseUps {
        saved: names
            .iter()
            .map(|name| (format!("camera:{name}"), close_up::first()))
            .collect(),
        chosen,
        ..Default::default()
    };
    close_ups.put_on(&mut all, &[]);
    all
}

fn cards(all: &[CameraEntry]) -> Vec<(String, bool, bool, Option<String>)> {
    StripView::of(all)
        .cameras
        .into_iter()
        .map(|card| (card.name, card.on_stream, card.can_cut, card.note))
        .collect()
}

#[test]
fn one_camera_and_its_close_up_are_two_to_cut_between() {
    let on = Some("On stream".to_string());
    let whole = close(held(vec![main("Face")]), &["Face"], false);
    assert_eq!(
        cards(&whole),
        [
            ("Face camera".into(), true, false, on.clone()),
            ("Face camera, close".into(), false, true, None),
        ]
    );
    let framed = close(held(vec![main("Face")]), &["Face"], true);
    assert_eq!(
        cards(&framed),
        [
            ("Face camera".into(), false, true, None),
            ("Face camera, close".into(), true, false, on),
        ]
    );
    let row = &ReadyCamerasView::of(&framed).rows[0];
    let close_up = row.close_up.as_ref().unwrap();
    assert!(close_up.on_stream && !row.can_add_close_up);
    assert_eq!(close_up.position, 2);
}

/// The cameras keep their places, and so their keys, when a close-up is added.
#[test]
fn close_ups_come_after_every_camera_and_work_as_their_camera_does() {
    let all = close(
        held(vec![
            with(camera("Face", "paused"), json!({ "onStream": false })),
            main("Desk"),
            with(camera("Wide", "running"), json!({ "onStream": true })),
        ]),
        &["Face", "Wide"],
        false,
    );
    let strip = StripView::of(&all);
    let shown: Vec<_> = strip
        .cameras
        .iter()
        .map(|card| (card.id.as_str(), card.close_up.is_some(), card.can_cut))
        .collect();
    assert_eq!(
        shown,
        [
            ("camera:Face", false, false),
            ("camera:Desk", false, false),
            ("camera:Wide", false, false),
            // Paused, and in the other box: no cut, as the cameras themselves.
            ("camera:Face", true, false),
            ("camera:Wide", true, false),
        ]
    );
    let rows = ReadyCamerasView::of(&all).rows;
    let places: Vec<_> = rows
        .iter()
        .map(|row| row.close_up.as_ref().map(|close_up| close_up.position))
        .collect();
    assert_eq!(places, [Some(4), None, Some(5)]);
    assert!(rows[1].can_add_close_up);
}

#[test]
fn a_camera_that_is_not_ready_has_no_close_up_to_cut_to() {
    let mut all = entries(
        &status(vec![main("Face"), camera("Desk", "running")]),
        &[device("Wide")],
    );
    all = close(all, &["Wide"], false);
    assert_eq!(StripView::of(&all).cameras.len(), 2);
    let row = &ReadyCamerasView::of(&all).rows[2];
    assert!(row.close_up.is_none() && !row.can_add_close_up);
}

/// Seen in the real app: the backend names no camera until one is kept ready,
/// so the whole section went away and nothing could be made ready.
#[test]
fn ready_cameras_show_before_any_camera_is_ready() {
    let shows = |devices: &[&str], in_use: Option<&str>| {
        let devices: Vec<_> = devices.iter().map(|name| device(name)).collect();
        let mut all = entries(&status(vec![]), &devices);
        CloseUps {
            in_use: in_use.map(|name| format!("camera:{name}")),
            ..Default::default()
        }
        .put_on(&mut all, &devices);
        let view = ReadyCamerasView::of(&all);
        let can_add: Vec<bool> = view.rows.iter().map(|row| row.can_add_close_up).collect();
        (view.shows(), can_add)
    };
    // Two cameras to choose from; the one in use can get a close-up at once.
    assert_eq!(
        shows(&["Face", "Desk"], Some("Face")),
        (true, vec![true, false])
    );
    assert_eq!(shows(&["Face", "Desk"], None), (true, vec![false, false]));
    // One camera: only its close-up is there to add.
    assert_eq!(shows(&["Face"], Some("Face")), (true, vec![true]));
    assert_eq!(shows(&["Face"], None), (false, vec![false]));
    assert_eq!(shows(&[], None), (false, vec![]));
}

/// Its own problem comes first; a close-up it already has stays.
#[test]
fn a_camera_without_a_picture_offers_no_close_up() {
    let all = held(vec![
        main("Face"),
        camera("Desk", "failed"),
        camera("Wide", "paused"),
    ]);
    let can_add = |all: &[CameraEntry]| -> Vec<bool> {
        let rows = ReadyCamerasView::of(all).rows;
        rows.iter().map(|row| row.can_add_close_up).collect()
    };
    assert_eq!(can_add(&all), [true, false, false]);
    let row = &ReadyCamerasView::of(&close(all, &["Desk"], false)).rows[1];
    assert!(row.close_up.is_some());
}

/// Camera Off closes them all. They are off, not on their way, and still chosen.
#[test]
fn a_ready_camera_is_off_while_the_camera_is_turned_off() {
    let off = json!({ "reason": { "code": "camera-off" }, "mode": null });
    let cameras = held(vec![
        with(camera("Face", "closed"), off.clone()),
        with(camera("Desk", "closed"), off),
    ]);
    for row in ReadyCamerasView::of(&cameras).rows {
        assert_eq!(
            (row.status, row.tone, row.ready),
            ("Off", Tone::Neutral, true)
        );
        assert_eq!(row.line, None);
    }
    for card in StripView::of(&cameras).cameras {
        assert_eq!(card.note.as_deref(), Some("Off"));
        assert!(!card.starting && !card.can_cut && !card.warn);
    }
}
