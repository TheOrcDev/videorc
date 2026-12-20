use std::sync::Arc;

use serde_json::{Value, json};

use super::*;
use crate::studio::StudioConfig;
use crate::studio::test_support::RecordingLivestream;

/// An open talk show: the host and two guests, Bo on stage, Cy backstage.
fn talk_show(stage: Value, limits: Value) -> Value {
    json!({
        "show": { "id": "sh_1", "nodeId": "node-a", "kind": "talk" },
        "room": {
            "phase": "open",
            "inviteUrl": "https://videorc.com/g/secret-slug",
            "guests": [
                { "guestId": "g_bo", "name": "Bo", "joinedAt": "t" },
                { "guestId": "g_cy", "name": "Cy", "joinedAt": "t" }
            ],
            "requests": [{ "requestId": "r1", "name": "Dee", "askedAt": "t" }],
            "participants": [
                { "identity": "host:sh_1", "name": "Orc", "role": "host", "onStage": true },
                { "identity": "g_bo", "name": "Bo", "role": "guest", "onStage": true, "quality": "poor" },
                { "identity": "g_cy", "name": "Cy", "role": "guest" }
            ],
            "stage": stage,
            "limits": limits
        }
    })
}

fn status(value: Value) -> CloudStatus {
    CloudStatus::from_value(&value).expect("valid status")
}

fn open_show() -> CloudStatus {
    status(talk_show(
        json!({ "layout": "side-by-side", "onStage": ["host:sh_1", "g_bo"] }),
        json!({ "guestsOnStage": 5, "roomSize": 10 }),
    ))
}

#[test]
fn no_open_room_has_no_room_block_and_refuses_every_key() {
    assert_eq!(remote_room_of(None), None);
    let closed = status(json!({ "show": { "id": "sh_1" }, "room": { "phase": "closed" } }));
    assert_eq!(remote_room_of(Some(&closed)), None);
    assert_eq!(
        stage_for_room_key(Some(&closed), &RoomKey::Layout("solo".into())),
        Err(copy::NO_ROOM.to_string())
    );
}

#[test]
fn the_room_block_lists_the_host_first_and_leaks_nothing_else() {
    let room = remote_room_of(Some(&open_show())).unwrap();
    assert_eq!(room.layout, "side-by-side");
    let names: Vec<(&str, &str, bool)> = room
        .people
        .iter()
        .map(|person| {
            (
                person.identity.as_str(),
                person.name.as_str(),
                person.on_stage,
            )
        })
        .collect();
    assert_eq!(
        names,
        vec![
            ("host:sh_1", "Host", true),
            ("g_bo", "Bo", true),
            ("g_cy", "Cy", false)
        ]
    );
    let ids: Vec<&str> = room.layouts.iter().map(|layout| layout.id).collect();
    assert_eq!(ids, ["solo", "side-by-side", "screen-people", "spotlight"]);
    // Solo with two on stage and Screen + people with no screen say why.
    assert!(!room.layouts[0].enabled && room.layouts[0].reason.is_some());
    assert!(!room.layouts[2].enabled && room.layouts[2].reason.is_some());
    let wire = serde_json::to_string(&room).unwrap();
    for leak in ["secret-slug", "inviteUrl", "Dee", "r1", "poor", "quality"] {
        assert!(!wire.contains(leak), "{leak} leaked: {wire}");
    }
}

#[test]
fn a_person_key_brings_on_with_the_host_first_and_never_sends_the_host_off() {
    let show = open_show();
    let on = stage_for_room_key(Some(&show), &RoomKey::PersonOn("g_cy".into())).unwrap();
    assert_eq!(on.on_stage, ["host:sh_1", "g_bo", "g_cy"]);
    let off = stage_for_room_key(Some(&show), &RoomKey::PersonOff("g_bo".into())).unwrap();
    assert_eq!(off.on_stage, ["host:sh_1"]);
    assert_eq!(
        stage_for_room_key(Some(&show), &RoomKey::PersonOff("host:sh_1".into())),
        Err(copy::HOST_STAYS.to_string())
    );
    assert_eq!(
        stage_for_room_key(Some(&show), &RoomKey::PersonOn("g_gone".into())),
        Err(copy::NOT_IN_ROOM.to_string())
    );
}

#[test]
fn a_full_stage_refuses_bring_on_with_the_show_stage_s_words() {
    let show = status(talk_show(
        json!({ "layout": "side-by-side", "onStage": ["host:sh_1", "g_bo"] }),
        json!({ "guestsOnStage": 1, "roomSize": 10 }),
    ));
    let refused = stage_for_room_key(Some(&show), &RoomKey::PersonOn("g_cy".into())).unwrap_err();
    assert_eq!(refused, crate::guests::view::GUESTS_PREMIUM_SEAT_LINE);
    assert_eq!(
        remote_room_of(Some(&show))
            .unwrap()
            .bring_on_blocked
            .as_deref(),
        Some(crate::guests::view::GUESTS_PREMIUM_SEAT_LINE)
    );
    // Someone already on stage stays a no-op, never a refusal.
    assert!(stage_for_room_key(Some(&show), &RoomKey::PersonOn("g_bo".into())).is_ok());
}

#[test]
fn layout_and_spotlight_keys_follow_the_show_stage_rules() {
    let show = open_show();
    let spot = stage_for_room_key(Some(&show), &RoomKey::Layout("spotlight".into())).unwrap();
    assert_eq!(spot.layout, StageLayout::Spotlight);
    assert!(stage_for_room_key(Some(&show), &RoomKey::Layout("solo".into())).is_err());
    assert_eq!(
        stage_for_room_key(Some(&show), &RoomKey::Layout("mosaic".into())),
        Err(copy::LAYOUT_UNKNOWN.to_string())
    );
    let bo = stage_for_room_key(Some(&show), &RoomKey::Spotlight(Some("g_bo".into()))).unwrap();
    assert_eq!(bo.spotlight.as_deref(), Some("g_bo"));
    assert_eq!(
        stage_for_room_key(Some(&show), &RoomKey::Spotlight(Some("g_cy".into()))),
        Err(copy::NOT_ON_STAGE.to_string())
    );
}

#[test]
fn room_keys_read_from_their_intents() {
    assert_eq!(
        RoomKey::of("roomLayout", &json!({ "layout": "solo" })),
        Some(RoomKey::Layout("solo".into()))
    );
    assert_eq!(
        RoomKey::of("roomSpotlight", &json!({})),
        Some(RoomKey::Spotlight(None))
    );
    assert_eq!(RoomKey::of("bannerShow", &json!({})), None);
}

#[tokio::test]
async fn a_room_key_sends_the_whole_stage_and_commits_the_answer() {
    let answer = talk_show(
        json!({ "layout": "side-by-side", "onStage": ["host:sh_1", "g_bo", "g_cy"] }),
        json!({ "guestsOnStage": 5, "roomSize": 10 }),
    );
    let backend = Arc::new(RecordingLivestream::answering(Ok(answer)));
    let studio = Studio::new(backend.clone(), StudioConfig::default());
    studio.commit_cloud(open_show()).await;
    assert_eq!(
        studio
            .remote_surface()
            .state
            .room
            .map(|room| room.people.len()),
        Some(3)
    );

    let (ok, message) = studio
        .remote_room_key(RoomKey::PersonOn("g_cy".into()))
        .await;
    assert!(ok, "{message:?}");
    let requests = backend.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].0, STAGE_SET);
    assert_eq!(
        requests[0].1["onStage"],
        json!(["host:sh_1", "g_bo", "g_cy"])
    );
    assert_eq!(requests[0].1["hostShape"], json!("rounded"));
    // The answer is committed: the surface shows Cy on stage.
    let room = studio.remote_surface().state.room.unwrap();
    assert!(room.people.iter().all(|person| person.on_stage));
}

#[tokio::test]
async fn a_refused_key_sends_nothing_and_a_failed_send_says_so() {
    let backend = Arc::new(RecordingLivestream::answering(Err(
        crate::client::RpcError::new("cloud.stage.set", "cloud-stage-failed", "runner gone"),
    )));
    let studio = Studio::new(backend.clone(), StudioConfig::default());
    let (ok, message) = studio.remote_room_key(RoomKey::Layout("solo".into())).await;
    assert!(!ok);
    assert_eq!(message.as_deref(), Some(copy::NO_ROOM));
    assert!(backend.requests().is_empty());

    studio.commit_cloud(open_show()).await;
    let (ok, message) = studio
        .remote_room_key(RoomKey::Layout("spotlight".into()))
        .await;
    assert!(!ok);
    assert_eq!(message.as_deref(), Some(copy::STAGE_FAILED));
    assert_eq!(backend.requests().len(), 1);
}
