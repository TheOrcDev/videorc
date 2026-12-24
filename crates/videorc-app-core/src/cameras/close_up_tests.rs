use super::*;

fn settings(value: Value) -> StudioSettings {
    StudioSettings::load(Some(&Value::String(value.to_string())))
}

/// Where someone at 50% of the whole picture is in the close-up.
fn middle_at(close_up: &CameraCloseUp) -> f32 {
    let (left, _, size) = view(close_up);
    (0.5 - left) / size
}

#[test]
fn a_new_one_is_close_with_the_streamer_on_the_left_third() {
    let close_up = first();
    assert_eq!(close_up.zoom_pct, 160);
    assert!((middle_at(&close_up) - 1.0 / 3.0).abs() < 0.01);
    assert_eq!(Framing::of(&close_up), Some(Framing::Close));
    assert_eq!(Place::of(&close_up), Some(Place::LeftThird));
}

#[test]
fn a_closer_framing_keeps_the_streamers_place() {
    let closer = with_framing(first(), Framing::Closer);
    assert!((middle_at(&closer) - 1.0 / 3.0).abs() < 0.01);
    let right = with_place(closer, Place::RightThird);
    assert!((middle_at(&right) - 2.0 / 3.0).abs() < 0.01);
    assert_eq!(
        middle_at(&with_place(closer, Place::Center)),
        0.5,
        "the middle"
    );
    // Medium has little room to pan: as far as the picture reaches.
    let medium = with_framing(first(), Framing::Medium);
    assert_eq!(medium.offset_x, 100);
    let (left, _, size) = view(&medium);
    assert!((left + size - 1.0).abs() < 1e-6);
    assert_eq!(Place::of(&medium), Some(Place::LeftThird));
    // A pan by hand stays as it is.
    let panned = CameraCloseUp {
        offset_x: 12,
        ..first()
    };
    assert_eq!(Place::of(&panned), None);
    assert_eq!(with_framing(panned, Framing::Closer).offset_x, 12);
}

#[test]
fn a_stored_one_is_in_range_or_none() {
    let studio = settings(json!({ "cameraCloseUps": {
        "a": { "zoomPct": 900, "offsetX": -400.4, "offsetY": "up" },
        "b": { "offsetX": 3 }, "c": null,
    }}));
    assert_eq!(
        saved(&studio, &[], "a"),
        Some(CameraCloseUp {
            zoom_pct: 200,
            offset_x: -100,
            offset_y: 0
        })
    );
    for id in ["b", "c", "d"] {
        assert_eq!(saved(&studio, &[], id), None, "{id}");
    }
    assert_eq!(saved(&settings(json!({})), &[], "a"), None);
}

#[test]
fn saving_and_taking_away_touches_one_camera() {
    let mut studio = settings(json!({}));
    save(&mut studio, &[], "a", Some(first()));
    save(&mut studio, &[], "b", Some(first()));
    save(&mut studio, &[], "a", None);
    assert_eq!(saved(&studio, &[], "a"), None);
    assert_eq!(saved(&studio, &[], "b"), Some(first()));
}

#[test]
fn the_choice_is_only_the_named_cameras() {
    let mut sources = json!({ "cameraId": "a", "screenId": "s" });
    assert!(!is_chosen(&sources));
    choose(sources.as_object_mut().unwrap(), "a", true);
    assert!(is_chosen(&sources));
    // A stand-in, a pick or Off: the whole camera.
    sources["cameraId"] = json!("b");
    assert!(!is_chosen(&sources));
    sources.as_object_mut().unwrap().remove("cameraId");
    assert!(!is_chosen(&sources));
    choose(sources.as_object_mut().unwrap(), "a", false);
    assert_eq!(sources, json!({ "screenId": "s" }));
}
