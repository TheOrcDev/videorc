//! Debug/harness fixtures for the screen gallery's Show stage shots
//! (plan 260 C4). Builds a `CloudStatus` the Studio can commit without
//! LiveKit, X or YouTube; pure given the time (`gallery_cloud_status_at`). The smoke command `gallery-seed-show-stage` is the
//! only caller; release product paths never invoke it.

use serde_json::{Value, json};

use crate::guests::presentation::{KeyedStage, stage_key};
use crate::guests::program::MANAGED_NODE_ID;
use crate::guests::wire::Stage;
use crate::livestream::cloud_status::{CloudShow, CloudStatus};
use crate::studio::program_graphics::GraphicsContent;
use crate::studio::room_media::{RoomMedia, RoomMonitor, RoomPerson, RoomScreen};
use crate::studio::room_presentation::{RoomPresentation, presentation_topics};

/// Which Show stage look the gallery wants.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GalleryShowStage {
    /// No cloud at all: the status a signed-out Basic app starts with, so the
    /// gallery's later screens (Destinations) show no cloud show or section.
    None,
    /// Room closed: Preview stays; Show stage is not on screen.
    Closed,
    /// Room open: host + two guests, side-by-side; Screen + people is disabled
    /// (no screen shared yet) so a layout card shows the pre-blend fade.
    Open,
    /// Room open with the host sharing a screen: Screens cards have a
    /// selected "Your screen" and a guest screen to put on stage.
    Screens,
    /// Room open, host camera off: the talk-show host camera-off avatar.
    HostCameraOff,
    /// [`Self::Open`] while the host's own room connection is still
    /// connecting: the well's "Joining the room…" pill (P362).
    Joining,
    /// [`Self::Open`] while the host's room connection is reconnecting: the
    /// well's "Reconnecting…" pill (P362).
    Reconnecting,
    /// [`Self::Open`] with Ada's camera stopped sending: her tile reads "Back
    /// in a moment" (P363).
    Away,
    /// Room open on a managed show (no runner), live, and the program page
    /// reporting its stage: the Program preview draws the stage, with the
    /// avatar refused, the graphics applied and the scene drawn still, so
    /// every line and chip under it shows (P392, P393). Its report names no
    /// stage key or time: the Program state badge reads "Unconfirmed".
    Program,
    /// Room open, Ada sending an upright phone camera (a synthetic 720×1280
    /// picture): her tile draws it whole over its blurred fill (P365).
    Portrait,
    /// [`Self::Portrait`] with the stage's `hostShape: circle`: the host's
    /// tile is the circle inscribed in it (P365).
    HostCircle,
    /// [`Self::Program`] whose page reports, just now, the stage this desktop
    /// sent: the Program state badge reads "Confirmed" (P386).
    ProgramConfirmed,
    /// The page reports, just now, an earlier stage: "Updating" (P386).
    ProgramUpdating,
    /// The page last reported a minute ago: "Out of date" (P386).
    ProgramStale,
    /// [`Self::Open`] with the runner's return reaching the Program monitor,
    /// picture and sound: "Listen to the program" is enabled (P388). No room
    /// is connected, so listening plays nothing.
    ProgramAudio,
}

/// What a `program*` seed's page reports about the stage it draws.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ProgramReport {
    Undated,
    Confirmed,
    Updating,
    Stale,
}

/// How long ago the `program-stale` page last reported: past the 25 s the
/// web keeps a report.
const STALE_REPORT_AGE_MS: i64 = 60_000;

impl GalleryShowStage {
    pub fn parse(id: &str) -> Option<Self> {
        match id {
            "none" => Some(Self::None),
            "closed" => Some(Self::Closed),
            "open" => Some(Self::Open),
            "screens" => Some(Self::Screens),
            "host-camera-off" => Some(Self::HostCameraOff),
            "joining" => Some(Self::Joining),
            "reconnecting" => Some(Self::Reconnecting),
            "away" => Some(Self::Away),
            "program" => Some(Self::Program),
            "portrait" => Some(Self::Portrait),
            "host-circle" => Some(Self::HostCircle),
            "program-confirmed" => Some(Self::ProgramConfirmed),
            "program-updating" => Some(Self::ProgramUpdating),
            "program-stale" => Some(Self::ProgramStale),
            "program-audio" => Some(Self::ProgramAudio),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Closed => "closed",
            Self::Open => "open",
            Self::Screens => "screens",
            Self::HostCameraOff => "host-camera-off",
            Self::Joining => "joining",
            Self::Reconnecting => "reconnecting",
            Self::Away => "away",
            Self::Program => "program",
            Self::Portrait => "portrait",
            Self::HostCircle => "host-circle",
            Self::ProgramConfirmed => "program-confirmed",
            Self::ProgramUpdating => "program-updating",
            Self::ProgramStale => "program-stale",
            Self::ProgramAudio => "program-audio",
        }
    }

    fn program_report(self) -> Option<ProgramReport> {
        match self {
            Self::Program => Some(ProgramReport::Undated),
            Self::ProgramConfirmed => Some(ProgramReport::Confirmed),
            Self::ProgramUpdating => Some(ProgramReport::Updating),
            Self::ProgramStale => Some(ProgramReport::Stale),
            _ => None,
        }
    }

    /// A live managed show whose page reports its stage (`program*`).
    pub fn is_program(self) -> bool {
        self.program_report().is_some()
    }
}

const SHOW_ID: &str = "sh_gallery_show_stage";

/// The `program*` seeds' output profile (`cloudStatus.show.outputProfile`):
/// a horizontal and a vertical stream, as a managed show reports them.
fn gallery_output_profile() -> Value {
    use crate::livestream::talk_show_outputs::{ManagedOutput, managed_output_profile};
    let output = |orientation: &str, width, height, video_kbps| ManagedOutput {
        orientation: orientation.into(),
        width,
        height,
        fps: 30,
        video_kbps,
        audio_kbps: Some(160),
    };
    serde_json::to_value(managed_output_profile(&[
        output("horizontal", 1920, 1080, 6000),
        output("vertical", 1080, 1920, 4500),
    ]))
    .unwrap_or(Value::Null)
}
const HOST: &str = "host:sh_gallery_show_stage";

/// A `CloudStatus` for the gallery's Show stage seed, reported now. No
/// network; the room facts are enough for Show stage, Guests strip and
/// talk-show transport.
pub fn gallery_cloud_status(kind: GalleryShowStage) -> CloudStatus {
    gallery_cloud_status_at(kind, chrono::Utc::now().timestamp_millis())
}

/// [`gallery_cloud_status`] with the program page's report dated from
/// `now_ms`.
pub fn gallery_cloud_status_at(kind: GalleryShowStage, now_ms: i64) -> CloudStatus {
    if kind == GalleryShowStage::None {
        return CloudStatus::default();
    }
    let mut status = CloudStatus {
        phase: "live".into(),
        entitled: true,
        plan: Some("max".into()),
        connected: true,
        show: Some(CloudShow {
            id: SHOW_ID.into(),
            node_id: if kind.is_program() {
                MANAGED_NODE_ID.into()
            } else {
                "node_gallery".into()
            },
            kind: Some("talk".into()),
            // P394: the managed show reports what each output sends.
            output_profile: kind.is_program().then(gallery_output_profile),
            ..CloudShow::default()
        }),
        ..CloudStatus::default()
    };
    status.room = Some(match kind {
        GalleryShowStage::None | GalleryShowStage::Closed => room_closed(),
        GalleryShowStage::Open | GalleryShowStage::Portrait | GalleryShowStage::ProgramAudio => {
            room_open()
        }
        GalleryShowStage::HostCircle => room_host_circle(),
        GalleryShowStage::Screens => room_screens(),
        GalleryShowStage::HostCameraOff => room_host_camera_off(),
        GalleryShowStage::Joining => room_with_client("connecting"),
        GalleryShowStage::Reconnecting => room_with_client("reconnecting"),
        GalleryShowStage::Away => room_away("g_ada"),
        GalleryShowStage::Program
        | GalleryShowStage::ProgramConfirmed
        | GalleryShowStage::ProgramUpdating
        | GalleryShowStage::ProgramStale => {
            room_program(kind.program_report().expect("a program seed"), now_ms)
        }
    });
    status
}

fn room_closed() -> Value {
    json!({
        "phase": "closed",
        "doorOpen": false,
        "platforms": ["youtube"],
        "guests": [],
        "participants": [],
        "stage": { "layout": "solo", "onStage": [] },
        "connected": false,
        "stageSet": false,
        "live": false,
    })
}

fn room_open() -> Value {
    json!({
        "phase": "open",
        "doorOpen": true,
        "inviteUrl": "https://videorc.com/guest/galleryShowStage",
        "platforms": ["youtube", "twitch"],
        "guests": [
            {
                "guestId": "g_ada",
                "name": "Ada",
                "joinedAt": "2026-11-25T12:00:00Z",
                "muted": false,
                "screenShareAllowed": false
            },
            {
                "guestId": "g_grace",
                "name": "Grace",
                "joinedAt": "2026-11-25T12:01:00Z",
                "muted": true,
                "screenShareAllowed": true
            }
        ],
        "participants": [
            {
                "identity": HOST,
                "name": "You",
                "role": "host",
                "onStage": true,
                "video": true,
                "audio": true,
                "muted": false,
                "screen": false,
                "quality": "excellent",
                "sinceMs": 1000,
                "away": false
            },
            {
                "identity": "g_ada",
                "name": "Ada",
                "role": "guest",
                "onStage": true,
                "video": true,
                "audio": true,
                "muted": false,
                "screen": false,
                "quality": "good",
                "sinceMs": 2000,
                "away": false
            },
            {
                "identity": "g_grace",
                "name": "Grace",
                "role": "guest",
                "onStage": false,
                "video": false,
                "audio": true,
                "muted": true,
                "screen": false,
                "quality": "good",
                "sinceMs": 3000,
                "away": false
            }
        ],
        "stage": {
            "layout": "side-by-side",
            "onStage": [HOST, "g_ada"],
            "hostShape": "rounded"
        },
        "connected": true,
        "client": "connected",
        "limits": {
            "guestsOnStage": 5,
            "roomSize": 10,
            "recordingRetentionDays": 30
        },
        "stageSet": true,
        "live": false,
    })
}

fn room_host_circle() -> Value {
    let mut room = room_open();
    if let Some(stage) = room.get_mut("stage").and_then(Value::as_object_mut) {
        stage.insert("hostShape".into(), json!("circle"));
    }
    room
}

fn room_host_camera_off() -> Value {
    let mut room = room_open();
    let Some(obj) = room.as_object_mut() else {
        return room;
    };
    if let Some(participants) = obj.get_mut("participants").and_then(|v| v.as_array_mut()) {
        for person in participants {
            let identity = person
                .get("identity")
                .and_then(|v| v.as_str())
                .map(str::to_owned);
            if identity.as_deref() == Some(HOST)
                && let Some(entry) = person.as_object_mut()
            {
                entry.insert("video".into(), json!(false));
            }
        }
    }
    room
}

/// The open room while the host's own room connection is `client`
/// (`connecting` or `reconnecting`).
fn room_with_client(client: &str) -> Value {
    let mut room = room_open();
    if let Some(obj) = room.as_object_mut() {
        obj.insert("client".into(), json!(client));
    }
    room
}

/// The open room with `identity`'s camera stopped sending (`away`).
fn room_away(identity: &str) -> Value {
    let mut room = room_open();
    if let Some(participants) = room.get_mut("participants").and_then(|v| v.as_array_mut()) {
        for person in participants {
            if person.get("identity").and_then(|v| v.as_str()) == Some(identity)
                && let Some(entry) = person.as_object_mut()
            {
                entry.insert("away".into(), json!(true));
            }
        }
    }
    room
}

/// The open room, live, with the program page reporting the side-by-side
/// stage it draws; dated and keyed unless the report is undated.
fn room_program(report: ProgramReport, now_ms: i64) -> Value {
    let mut room = room_open();
    let sent_key = room
        .get("stage")
        .cloned()
        .and_then(|stage| serde_json::from_value::<Stage>(stage).ok())
        .map(|stage| stage_key(&KeyedStage::from(&stage)))
        .expect("the open room has a stage");
    let mut shown = json!({
        "onStage": [HOST, "g_ada"],
        "layout": "side-by-side",
    });
    let dated = |age_ms: i64| {
        chrono::DateTime::from_timestamp_millis(now_ms - age_ms)
            .expect("a gallery time")
            .to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
    };
    let reported = match report {
        ProgramReport::Undated => None,
        ProgramReport::Confirmed => Some((sent_key, dated(0))),
        // Any other stage's key: the page still draws an earlier one.
        ProgramReport::Updating => Some((
            if sent_key == "00000000" {
                "00000001"
            } else {
                "00000000"
            }
            .into(),
            dated(0),
        )),
        ProgramReport::Stale => Some((sent_key, dated(STALE_REPORT_AGE_MS))),
    };
    if let (Some((key, at)), Some(obj)) = (reported, shown.as_object_mut()) {
        obj.insert("stageKey".into(), json!(key));
        obj.insert("at".into(), json!(at));
    }
    if let Some(obj) = room.as_object_mut() {
        obj.insert("live".into(), json!(true));
        obj.insert("shown".into(), shown);
    }
    room
}

fn room_screens() -> Value {
    let mut room = room_open();
    let Some(obj) = room.as_object_mut() else {
        return room;
    };
    obj.insert(
        "stage".into(),
        json!({
            "layout": "screen-people",
            "onStage": [HOST, "g_ada"],
            "screen": HOST,
            "hostShape": "rounded"
        }),
    );
    if let Some(participants) = obj.get_mut("participants").and_then(|v| v.as_array_mut()) {
        for person in participants {
            let identity = person
                .get("identity")
                .and_then(|v| v.as_str())
                .map(str::to_owned);
            let Some(entry) = person.as_object_mut() else {
                continue;
            };
            if identity.as_deref() == Some(HOST) || identity.as_deref() == Some("g_ada") {
                entry.insert("screen".into(), json!(true));
            }
            if identity.as_deref() == Some("g_ada") {
                entry.insert("onStage".into(), json!(true));
            }
        }
    }
    if let Some(guests) = obj.get_mut("guests").and_then(|v| v.as_array_mut()) {
        for guest in guests {
            let id = guest
                .get("guestId")
                .and_then(|v| v.as_str())
                .map(str::to_owned);
            if id.as_deref() == Some("g_ada")
                && let Some(entry) = guest.as_object_mut()
            {
                entry.insert("screenShareAllowed".into(), json!(true));
            }
        }
    }
    room
}

/// What `TalkShowRoomHost::room_media` should hold for the open gallery
/// seeds: host camera on/off, Ada camera on / Grace camera off, optional screens.
pub fn gallery_room_media(kind: GalleryShowStage) -> Option<RoomMedia> {
    match kind {
        GalleryShowStage::None | GalleryShowStage::Closed => None,
        GalleryShowStage::Open => Some(RoomMedia {
            camera: true,
            // The gallery profile has no microphone, so the room sends none
            // and the host's row reads muted, as Electron's does.
            microphone: false,
            screen: None,
            people: vec![
                person("g_ada", "Ada", true, false, false),
                person("g_grace", "Grace", false, false, true),
            ],
            monitor: None,
        }),
        GalleryShowStage::Screens => Some(RoomMedia {
            camera: true,
            // The gallery profile has no microphone, so the room sends none
            // and the host's row reads muted, as Electron's does.
            microphone: false,
            screen: Some(RoomScreen {
                source_id: "screen:gallery:1".into(),
                hidden: false,
                published: true,
                status: "visible".into(),
            }),
            people: vec![person("g_ada", "Ada", true, true, false)],
            monitor: None,
        }),
        GalleryShowStage::Portrait
        | GalleryShowStage::HostCircle
        | GalleryShowStage::Joining
        | GalleryShowStage::Reconnecting
        | GalleryShowStage::Away => gallery_room_media(GalleryShowStage::Open),
        GalleryShowStage::Program
        | GalleryShowStage::ProgramConfirmed
        | GalleryShowStage::ProgramUpdating
        | GalleryShowStage::ProgramStale => gallery_room_media(GalleryShowStage::Open),
        GalleryShowStage::ProgramAudio => Some(RoomMedia {
            monitor: Some(RoomMonitor {
                video: true,
                audio: true,
            }),
            ..gallery_room_media(GalleryShowStage::Open)?
        }),
        GalleryShowStage::HostCameraOff => Some(RoomMedia {
            camera: false,
            // The gallery profile has no microphone, so the room sends none
            // and the host's row reads muted, as Electron's does.
            microphone: false,
            screen: None,
            people: vec![
                person("g_ada", "Ada", true, false, false),
                person("g_grace", "Grace", false, false, true),
            ],
            monitor: None,
        }),
    }
}

/// The `program` seed's presentation topics, as `cloud.room.presentation`
/// would carry them: the avatar refused, the graphics applied on the
/// stream, and a scene drawn with its background still. The other seeds
/// carry none.
pub fn gallery_room_presentation(kind: GalleryShowStage) -> Option<RoomPresentation> {
    if !kind.is_program() {
        return None;
    }
    let payload = json!({
        "showId": SHOW_ID,
        "graphics": {
            "enabled": true, "state": "applied", "reason": null, "revision": 3,
            "observed": { "program-h": { "revision": 3, "output": "stream", "orientation": "h" } }
        },
        "avatar": {
            "enabled": true, "state": "failed",
            "reason": "The avatar couldn't be drawn on the program.",
            "revision": 2, "observed": {},
            "guests": { "enabled": false, "capable": 0, "applied": 0 }
        },
        "scene": {
            "enabled": true, "state": "applied", "reason": null, "revision": 5,
            "observed": {},
            "background": {
                "wanted": { "h": "live:aurora", "v": "none" },
                "drawn": { "h": { "key": "live:aurora", "rendering": "still", "reason": "gpu-budget" } },
                "unsupported": 0
            }
        }
    });
    presentation_topics(&payload).map(|(_, presentation)| presentation)
}

/// The identity whose camera the `portrait` seed draws, if any.
pub fn gallery_portrait_identity(kind: GalleryShowStage) -> Option<&'static str> {
    matches!(
        kind,
        GalleryShowStage::Portrait | GalleryShowStage::HostCircle
    )
    .then_some("g_ada")
}

/// The `portrait` seed's camera: a 720×1280 upright picture, BGRA, a face
/// (a light disc on the upper third) on a blue-to-orange ground, so the
/// fill's window and the whole picture can both be seen. Fake pixels only.
pub fn gallery_portrait_frame() -> (u32, u32, Vec<u8>) {
    let (w, h) = (720u32, 1280u32);
    let mut pixels = Vec::with_capacity((w * h * 4) as usize);
    let (cx, cy, r) = (360.0f64, 1280.0 / 3.0, 170.0f64);
    for y in 0..h {
        let t = f64::from(y) / f64::from(h);
        for x in 0..w {
            let (dx, dy) = (f64::from(x) - cx, f64::from(y) - cy);
            let (r8, g8, b8) = if dx * dx + dy * dy < r * r {
                (236u8, 200u8, 170u8)
            } else {
                (
                    (40.0 + 200.0 * t) as u8,
                    (70.0 + 60.0 * t) as u8,
                    (200.0 - 160.0 * t) as u8,
                )
            };
            pixels.extend_from_slice(&[b8, g8, r8, 255]);
        }
    }
    (w, h, pixels)
}

/// The `program` seed's fake graphics (a 480×80 lower-third banner and a
/// 480×48 caption, generated PNGs), as `cloud.graphics.snapshot`'s content
/// would carry them: the backend answers that only while it holds a real
/// room, so the gallery hands the Show stage its content directly.
const GALLERY_BANNER_PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAeAAAABQCAYAAADBaaZUAAAEaElEQVR42u3VQ54QABgH0DlJdpNdM9k2J9u2bdu26xLdpUu0/f++Zeu3eGd4Da2a/vxNrUOb0Da0C+2LDqFj6BQ6hy5F19AtdA+NoUfRM/QKvUOf0LfoF/qHAWFgGFQMDkPC0DAsNBXNYXgYEUaGUcXoMCaMDePC+GJCmBgmhclhSjE1TAvTw4wws5gVZoc5YW6YV8wPC8LCsCgsLpaElrA0LAvLixVhZVgVVoc1xdqwLqwPG8LGYlPYHLaErWFbsT3sCDvDrrC72BP2hn1hfzhQHAyHwuFwJBwtjoXj4UQ4GU4Vp8OZcDacC+eLC+FiuBQuhyvF1XAtXA83ws3iVrgd7oS74V5xPzwID8Oj8Lh4Ep6GZ+F5eFG8DK/C6/AmvC3ehffhQ/gYPhWfw5fwNXwL34sf4Wf4FX6HBgELWMACFrCABSxgAQtYwAIWsIAFLGABC1jAAhawgAUsYAELWMACFrCABSxgAQtYwAIWsIAFLGABC1jAAhawgAUsYAELWMACFrCABSxgAQtYwAIWsIAFLGABC1jAAhawgAUsYAELWMACFrCABSxgAQtYwAIWsIAFLGABC1jAAhawgAUsYAELWMACFrCABSxgAQtYwAIWsIAFLGABC1jAAhawgAUsYAELWMACFrCABSxgAQtYwAIWsIAFLGABC1jAAhawgAUsYAELWMACFrCABSxgAQtYwAIWsIAFLGABC1jAAhawgAUsYAELWMACFrCABSxgAQtYwAIWsIAFLGABC1jAAhawgAUsYAELWMACFrCABSxgAQtYwAIWsIAFLGABC1jAAhawgAUsYAELWMACFrCABSxgAQtYwAIWsIAFLGABC1jAAhawgAUsYAELWMACFrCABSxgAQtYwAIWsIAFLGABC1jAAhawgAUsYAELWMACFrCABSxgAQtYwAIWsIAFLGABC1jAAhawgAUsYAELWMACFrCABSxgAQtYwAIWsIAFLGABC1jAAhawgAUsYAELWMACFrCABSxgAQtYwAIWsIAFLGABC1jAAhawgAUsYAELWMACFrCABSxgAQtYwAIWsIAFLGABC1jAAhawgAUsYAELWMACFrCABSxgAQtYwAIWsIAFLGABC1jAAhawgAUsYAELWMACFrCABSxgAQtYwAIWsIAFLGABC1jAAhawgAUsYAELWMACFrCABSxgAQtYwAIWsIAFLGABC1jAAhawgAUsYAELWMACFrCABSxgAQtYwAIWsIAFLGABC1jAAhawgAUsYAELWMACFrCABSxgAQtYwAIWsIAFLGABC1jAAhawgAUsYAELWMACFrCABSxgAQtYwAIWsIAFLGABC1jAAhawgAUsYAELWMACFrCABSxgAQtYwAIWsIAFLGABC1jAAhawgAUsYAELWMACFrCABSxgAQtYwAIWsIAFLGABC1jAAhawgAUsYAELWMACFrCABSxgAQtYwAIWsIAFLGABC1jAAhawgAUsYAELWMACFrCABSxgAQtYwAL+v4D/Ad1nRtKOcILMAAAAAElFTkSuQmCC";
const GALLERY_BANNER_HASH: &str =
    "8bd724edb81745ef14a2f5dcf3525a2b5d49da7e0eca5025dde69c1b5a33da03";
const GALLERY_CAPTION_PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAeAAAAAwCAYAAADJnakOAAAAtElEQVR42u3VMQEAAAjDsImYfz3IwgUPOWKgT9N2AIBbEQEADBgADBgAMGAAMGAAwIABwIABAAMGAAMGAAwYAAwYAAwYADBgADBgAMCAAcCAAQADBgADBgAMGAAMGAAMGAAwYAAwYADAgAHAgAEAAwYAAwYADBgADBgADBgAMGAAMGAAwIABwIABAAMGAAMGAAwYAAwYAAwYADBgADBgAMCAAcCAAQADBgADBgAMGAAMGAA+WvyYbVZTOYSbAAAAAElFTkSuQmCC";
const GALLERY_CAPTION_HASH: &str =
    "af42856d7737b7b9ebf990e98753dc0c60820b2889e5859f2890fedad8ba51ee";

pub fn gallery_room_graphics(kind: GalleryShowStage) -> Option<GraphicsContent> {
    if kind != GalleryShowStage::Program {
        return None;
    }
    serde_json::from_value(json!({
        "h": [
            {
                "id": "banner:gallery-lower-third", "kind": "banner",
                "rect": { "x": 0.05, "y": 0.72, "w": 0.5, "h": 0.0833 },
                "asset": { "png": GALLERY_BANNER_PNG, "hash": GALLERY_BANNER_HASH, "width": 480, "height": 80 },
                "opacity": 1, "fade": null, "expiresAt": null, "stream": true, "recording": true
            },
            {
                "id": "caption", "kind": "caption",
                "rect": { "x": 0.25, "y": 0.86, "w": 0.5, "h": 0.05 },
                "asset": { "png": GALLERY_CAPTION_PNG, "hash": GALLERY_CAPTION_HASH, "width": 480, "height": 48 },
                "opacity": 1, "fade": null, "expiresAt": 9.0e15, "stream": true, "recording": true
            }
        ],
        "v": [],
        "unsupported": []
    }))
    .ok()
}

/// The `program` seed's fake avatar (E1 part 2): a 128×64 atlas of two
/// 64 px cells (neutral and a blink), its 64 px still, and a 320×80 bubble,
/// generated PNGs, as `cloud.room.avatar.get`'s `content` would carry them
/// (the backend answers that only while it holds a real room).
const GALLERY_AVATAR_ATLAS_PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAIAAAABACAYAAADS1n9/AAABrUlEQVR42u2dQQ7CMAwE8wgOHBBv4ciT+kD+BeKKgKaOU9vdWSnXqLPZNKUkbmsIIYQQQgghhNAcnZf7s6fBLwZ8VENk+b3Aqxohy78GcHssXa2qEbL8HtAWM+BPCj8KvcUM+JOlfhb82oyA/6CpzzgbpPkzwEeaIM2fCT7CBHX+lg3+lwnwC8HvZYI0f3b42Sao87cK8N9MgF8o/bNmgTp/qfTPmAXS/BXhPU1Q5x8y4HS9uMFY+iIAg/zWte89WJ9tZOCtfY2uhdXWfvdnAa/Bt4bAoy+vAFQbfJe7AAHo5/93rVuv3bOvXQPgccHefREAI7/19pftDmA1YUb4IwJgDgEBqL/+hwQg068AAhAUgCzvAQhAcAAqG0AACAABIAAEgAAQAAJAAAiAXgD4MwR+t3cBHq1qACrzEwACML4hItKADBtCKvOzJQp+DJAPANvC4edgiPrBEI6Gwc/hUPXDoRwPh58CCfBTIkW+REw2EygSJVwpjDJxCWsFUihShz9kNlAqtlC9YIpF6/B3GUG5+OPzdxvBByP4cgifjBHgNxvSDip1foQQQqn0At3aurFOGcSXAAAAAElFTkSuQmCC";
const GALLERY_AVATAR_ATLAS_HASH: &str =
    "c848ddcbe44a970f370b12d54174757298584ca524dc421c1d62b31e91986e35";
const GALLERY_AVATAR_STILL_PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAEAAAABACAYAAACqaXHeAAABGklEQVR42u2bTQ4CIQxGOYQLF8azuPRIc8C5l8at0flpS2np+xK2Dd+jAwyU1hBCCCHkoevyfB1p5QxPB8TKeDoQewYe63KopQNhYVoCI6x5rekzMMKNei/zexkx7aiHy4YI5odBiGR+CIRo5v9BKGXeBUJ0890hZDD/C0Kp0e+WBZnMm2dBRvOmEDQALvebmRlJLDUA6bf/6ex30xiXxlLPBVbmpRAsYgHAE8BWh8923CqWGIB08ouWAWIIAFAufxFWgWEAouwDhgNIvSMEAAAAAIDSAGaB4P4zJNnTW/5DAKAXACmEkQBMDkc5E6wOoPyxOBcjXI1xOcr1OAUSlMhQJEWZHIWSlMpSLE25PA8meDLjB6QhhLz0Bla/SnmsErlUAAAAAElFTkSuQmCC";
const GALLERY_AVATAR_STILL_HASH: &str =
    "699b9736a2e5e254479a8c0e154f3232d1688b600362d97198a68f7b1066b037";
const GALLERY_AVATAR_BUBBLE_PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAUAAAABQCAYAAABoMayFAAABXUlEQVR42u3cwQmEMABFwVS3Jyuw/ypEUNwC9rQq5E1gGvjBdzNj/Ols234APGG8eVwAkIqigYFkDA0K5CJoRCAZQsMByQgaDEhG0FBANoJGApIBNBCQjKBhgGwEjQIIIEApgAYBshE0BiCAAAIIIIAA8wbQEEA2gkYABBBAAAEE8FafZQX4EkBAAAUQEEABBARQAAEBFEBAAAUQEEABBARQAAEBFEBAAAUQEEABBATQYwgAAggggIAAAggggAACCCCAAAIIIIAAAggggAACCKDHEPAzPwIogAggAiiACCACKIAIIALoo0EAEUAQQAQQBBABBAFEAEEAEUAQQAQQBBABBAHEYwgAAggggAACCPArgNcxBJCMnwACAggggAACCDB/AEUQyMZPAAEBBCgGUASBbPxEEEjHTwCBdABFEMjGTwSBdPxEEEjHTwiBdPhEEMjHTwyBdPREEZgtdidHhlWvjrbRNgAAAABJRU5ErkJggg==";
const GALLERY_AVATAR_BUBBLE_HASH: &str =
    "0130abdb695aedba569508e931fb4d182e4fe023172c7d1061170f4699efa364";

pub fn gallery_room_avatar(kind: GalleryShowStage) -> Option<Value> {
    if kind != GalleryShowStage::Program {
        return None;
    }
    // The Buddy's square box (240 px on the 1920×1080 canvas) at the lower
    // right, its bubble to the left of it.
    let place = json!({ "x": 1600.0 / 1920.0, "y": 640.0 / 1080.0, "w": 240.0 / 1920.0, "h": 240.0 / 1080.0 });
    let bubble = json!({
        "kind": "bubble",
        "rect": { "x": 1260.0 / 1920.0, "y": 620.0 / 1080.0, "w": 320.0 / 1920.0, "h": 80.0 / 1080.0 },
        "asset": { "hash": GALLERY_AVATAR_BUBBLE_HASH, "png": GALLERY_AVATAR_BUBBLE_PNG, "width": 320, "height": 80 },
        "expiresAt": 9.0e15
    });
    let atlas = json!({
        "neutral": "idle", "pivot": [0.5, 0.9], "headTop": 0.1, "talk": [],
        "cells": [
            { "id": "idle", "kind": "gaze", "gaze": [0, 0], "rect": [0, 0, 64, 64] },
            { "id": "blink", "kind": "reaction", "gaze": null, "rect": [64, 0, 64, 64] }
        ]
    });
    Some(json!({
        "h": [
            {
                "kind": "avatar", "rect": place,
                "asset": { "hash": GALLERY_AVATAR_STILL_HASH, "png": GALLERY_AVATAR_STILL_PNG, "width": 64, "height": 64 },
                "expiresAt": null
            },
            bubble
        ],
        "v": [],
        "stream": true,
        "recording": true,
        "animated": {
            "h": [
                {
                    "kind": "avatar", "rect": place,
                    "asset": { "hash": GALLERY_AVATAR_ATLAS_HASH, "png": GALLERY_AVATAR_ATLAS_PNG, "width": 128, "height": 64 },
                    "expiresAt": null,
                    "atlas": atlas
                },
                bubble
            ],
            "v": []
        }
    }))
}

fn person(identity: &str, name: &str, camera: bool, screen: bool, camera_off: bool) -> RoomPerson {
    RoomPerson {
        identity: identity.into(),
        name: name.into(),
        camera,
        screen,
        audio: true,
        mic_muted: camera_off,
        camera_off,
        speaking: false,
        quality: "good".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::guests::wire::RoomStatus;
    use crate::studio::screen_views::talk_show_room;

    #[test]
    fn none_clears_the_cloud() {
        let status = gallery_cloud_status(GalleryShowStage::None);
        assert_eq!(status, CloudStatus::default());
        assert!(status.show.is_none() && !status.entitled);
        assert!(gallery_room_media(GalleryShowStage::None).is_none());
        assert_eq!(
            GalleryShowStage::parse("none"),
            Some(GalleryShowStage::None)
        );
    }

    #[test]
    fn program_audio_gives_the_monitor_sound_on_an_unmanaged_room() {
        let kind = GalleryShowStage::parse("program-audio").unwrap();
        assert_eq!(kind.as_str(), "program-audio");
        let monitor = gallery_room_media(kind).unwrap().monitor.unwrap();
        assert!(monitor.audio && monitor.video);
        let status = gallery_cloud_status(kind);
        assert!(talk_show_room(Some(&status)).open);
        // Not a managed show: the Program well is the runner's return, where
        // the Listen button lives.
        assert!(!kind.is_program());
    }

    #[test]
    fn closed_keeps_the_preview() {
        let status = gallery_cloud_status(GalleryShowStage::Closed);
        let talk = talk_show_room(Some(&status));
        assert!(!talk.open);
        assert!(!talk.preview_replaced);
    }

    #[test]
    fn open_replaces_the_preview_and_names_guests() {
        let status = gallery_cloud_status(GalleryShowStage::Open);
        let talk = talk_show_room(Some(&status));
        assert!(talk.open);
        assert!(talk.preview_replaced);
        let room = RoomStatus::from_value(status.room.as_ref().unwrap()).unwrap();
        assert_eq!(room.guests.len(), 2);
        assert!(room.stage.screen.is_none());
    }

    #[test]
    fn screens_names_the_host_screen_on_stage() {
        let status = gallery_cloud_status(GalleryShowStage::Screens);
        let room = RoomStatus::from_value(status.room.as_ref().unwrap()).unwrap();
        assert_eq!(room.stage.screen.as_deref(), Some(HOST));
        assert!(
            room.participants
                .iter()
                .any(|p| p.identity == HOST && p.screen)
        );
    }

    #[test]
    fn program_is_a_live_managed_show_whose_page_reports_its_stage() {
        use crate::guests::program::{ProgramMonitorView, StageMonitorState, program_monitor_view};
        use crate::guests::session::TalkShowFacts;
        use crate::studio::room_presentation::{ProgramLineKind, program_lines};

        let status = gallery_cloud_status(GalleryShowStage::Program);
        let room = RoomStatus::from_value(status.room.as_ref().unwrap()).unwrap();
        assert!(room.live && room.shown.is_some());
        let facts = TalkShowFacts {
            room: Some(room),
            ..TalkShowFacts::default()
        };
        assert_eq!(
            program_monitor_view(
                Some(&facts),
                status.show.as_ref().map(|s| s.node_id.as_str())
            ),
            ProgramMonitorView::Stage(StageMonitorState::Shown)
        );
        let presentation = gallery_room_presentation(GalleryShowStage::Program).unwrap();
        let kinds: Vec<_> = program_lines(&presentation)
            .into_iter()
            .map(|(kind, _)| kind)
            .collect();
        assert_eq!(
            kinds,
            [ProgramLineKind::AvatarReason, ProgramLineKind::SceneStatus]
        );
        assert!(gallery_room_presentation(GalleryShowStage::Open).is_none());
        let graphics = gallery_room_graphics(GalleryShowStage::Program).expect("graphics");
        let layers = crate::studio::program_graphics::preview_layers(Some(&graphics)).unwrap();
        assert_eq!(layers.len(), 2);
        assert!(
            layers
                .iter()
                .all(|layer| crate::studio::program_graphics::layer_png(layer).is_some())
        );
        assert!(gallery_room_graphics(GalleryShowStage::Open).is_none());
        assert!(gallery_room_media(GalleryShowStage::Program).is_some());
    }

    /// P386: each `program*` seed is the same live managed show; its page's
    /// report gives the Program state badge's every state.
    #[test]
    fn program_seeds_report_each_program_state() {
        use crate::guests::presentation::managed_program_preview_of;
        use crate::guests::program::ProgramPreviewState;

        let now = 1_764_763_200_000; // 2025-12-03T12:00:00Z
        for (kind, id, state) in [
            (
                GalleryShowStage::Program,
                "program",
                ProgramPreviewState::Unconfirmed,
            ),
            (
                GalleryShowStage::ProgramConfirmed,
                "program-confirmed",
                ProgramPreviewState::Applied,
            ),
            (
                GalleryShowStage::ProgramUpdating,
                "program-updating",
                ProgramPreviewState::Updating,
            ),
            (
                GalleryShowStage::ProgramStale,
                "program-stale",
                ProgramPreviewState::Stale,
            ),
        ] {
            assert_eq!(GalleryShowStage::parse(id), Some(kind));
            assert_eq!(kind.as_str(), id);
            assert!(kind.is_program());
            let status = gallery_cloud_status_at(kind, now);
            assert_eq!(
                status.show.as_ref().map(|show| show.node_id.as_str()),
                Some(MANAGED_NODE_ID)
            );
            let room = RoomStatus::from_value(status.room.as_ref().unwrap()).unwrap();
            assert!(room.live);
            assert_eq!(
                managed_program_preview_of(Some(&room), true, now).state,
                state,
                "{id}"
            );
            assert!(gallery_room_media(kind).is_some());
            assert!(gallery_room_presentation(kind).is_some());
        }
        assert!(!GalleryShowStage::Open.is_program());
    }

    /// P362 / P363: the joining, reconnecting and away seeds are the open room
    /// with the host's connection, or Ada's camera, in that state.
    #[test]
    fn joining_reconnecting_and_away_seeds_change_only_their_fact() {
        use crate::guests::wire::RoomClientState;

        for (kind, id, client) in [
            (
                GalleryShowStage::Joining,
                "joining",
                RoomClientState::Connecting,
            ),
            (
                GalleryShowStage::Reconnecting,
                "reconnecting",
                RoomClientState::Reconnecting,
            ),
            (GalleryShowStage::Away, "away", RoomClientState::Connected),
        ] {
            assert_eq!(GalleryShowStage::parse(id), Some(kind));
            assert_eq!(kind.as_str(), id);
            assert!(!kind.is_program());
            let status = gallery_cloud_status(kind);
            let room = RoomStatus::from_value(status.room.as_ref().unwrap()).unwrap();
            assert_eq!(room.client, client, "{id}");
            let away: Vec<&str> = room
                .participants
                .iter()
                .filter(|person| person.away)
                .map(|person| person.identity.as_str())
                .collect();
            let expected: &[&str] = if kind == GalleryShowStage::Away {
                &["g_ada"]
            } else {
                &[]
            };
            assert_eq!(away, expected, "{id}");
            assert!(gallery_room_media(kind).is_some());
        }
    }

    /// P394: a program seed reports its outputs; the others report none.
    #[test]
    fn program_seeds_report_an_output_profile() {
        use crate::guests::view::{ManagedOutputProfile, output_profile_chips};
        let status = gallery_cloud_status(GalleryShowStage::Program);
        let raw = status
            .show
            .and_then(|show| show.output_profile)
            .expect("a profile");
        let profile: ManagedOutputProfile = serde_json::from_value(raw).unwrap();
        let chips = output_profile_chips(Some(&profile));
        assert_eq!(chips.len(), 2);
        assert_eq!(chips[0].facts, vec!["1920×1080", "30 fps", "6 Mbps"]);
        assert_eq!(chips[1].facts[..2], ["1080×1920", "30 fps"]);
        let open = gallery_cloud_status(GalleryShowStage::Open);
        assert!(open.show.and_then(|show| show.output_profile).is_none());
    }

    #[test]
    fn portrait_gives_ada_an_upright_camera() {
        assert_eq!(
            gallery_portrait_identity(GalleryShowStage::Portrait),
            Some("g_ada")
        );
        assert_eq!(gallery_portrait_identity(GalleryShowStage::Open), None);
        let (w, h, pixels) = gallery_portrait_frame();
        assert!(h > w);
        assert_eq!(pixels.len(), (w * h * 4) as usize);
        assert!(gallery_room_media(GalleryShowStage::Portrait).is_some());
    }

    /// P365: `host-circle` is the portrait room with the host drawn as a circle.
    #[test]
    fn host_circle_is_the_portrait_room_with_a_circle_host() {
        use crate::guests::wire::HostShape;

        assert_eq!(
            GalleryShowStage::parse("host-circle"),
            Some(GalleryShowStage::HostCircle)
        );
        assert_eq!(GalleryShowStage::HostCircle.as_str(), "host-circle");
        let status = gallery_cloud_status(GalleryShowStage::HostCircle);
        let room = RoomStatus::from_value(status.room.as_ref().unwrap()).unwrap();
        assert_eq!(room.stage.host_shape, Some(HostShape::Circle));
        assert_eq!(
            gallery_portrait_identity(GalleryShowStage::HostCircle),
            Some("g_ada")
        );
        let open = gallery_cloud_status(GalleryShowStage::Open);
        let open = RoomStatus::from_value(open.room.as_ref().unwrap()).unwrap();
        assert_eq!(open.stage.host_shape, Some(HostShape::Rounded));
    }

    #[test]
    fn host_camera_off_media_turns_the_host_camera_off() {
        let media = gallery_room_media(GalleryShowStage::HostCameraOff).unwrap();
        assert!(!media.camera);
        assert!(
            media
                .people
                .iter()
                .any(|p| p.identity == "g_grace" && p.camera_off)
        );
        let status = gallery_cloud_status(GalleryShowStage::HostCameraOff);
        let room = RoomStatus::from_value(status.room.as_ref().unwrap()).unwrap();
        assert!(
            room.participants
                .iter()
                .any(|p| p.identity == HOST && !p.video)
        );
    }
}
