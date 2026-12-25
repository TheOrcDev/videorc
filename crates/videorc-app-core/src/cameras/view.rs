//! What the two surfaces draw: Sources' Ready cameras (its home) and the
//! Cameras strip under the Preview.

use super::close_up::CameraCloseUp;
use super::{CameraEntry, MAX_READY, Reason, State, copy};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Good,
    Warn,
    Neutral,
}

/// One row of Ready cameras.
#[derive(Debug, Clone, PartialEq)]
pub struct ReadyRow {
    pub id: String,
    pub name: String,
    /// "1080p · 30 fps" once pictures arrive.
    pub facts: Option<String>,
    pub status: &'static str,
    pub tone: Tone,
    pub ready: bool,
    /// Why the switch can't move; none when it can.
    pub locked: Option<&'static str>,
    /// Why it runs lower, paused, is kept off or can't open.
    pub line: Option<String>,
    pub can_retry: bool,
    /// Its place on the strip (from 1), while it is ready.
    pub position: Option<usize>,
    /// The camera sends pictures now.
    pub running: bool,
    /// Its close-up, while the camera is ready.
    pub close_up: Option<ReadyCloseUp>,
    /// It sends pictures or is the one in use, and has no close-up yet.
    pub can_add_close_up: bool,
}

/// A camera's close-up in Ready cameras.
#[derive(Debug, Clone, PartialEq)]
pub struct ReadyCloseUp {
    pub name: String,
    pub close_up: CameraCloseUp,
    pub on_stream: bool,
    /// Its place on the strip: after every camera.
    pub position: usize,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ReadyCamerasView {
    pub rows: Vec<ReadyRow>,
}

/// One camera on the strip, or a camera's close-up.
#[derive(Debug, Clone, PartialEq)]
pub struct StripCamera {
    /// The camera's; its close-up has the same.
    pub id: String,
    /// This card is the camera's close-up.
    pub close_up: Option<CameraCloseUp>,
    pub name: String,
    /// The camera a cut replaces: the main one, while viewers see it.
    pub on_stream: bool,
    pub can_cut: bool,
    pub starting: bool,
    /// It sends pictures now.
    pub running: bool,
    /// The second line: "On stream", "Starting…", "Paused", "Can't open", "Off", or
    /// a lowered size. None for a camera that is simply ready.
    pub note: Option<String>,
    pub warn: bool,
    /// The whole reason, on hover and for a screen reader.
    pub detail: Option<String>,
    pub position: usize,
}

/// The strip: the ready cameras, then their close-ups. Empty (not drawn) with
/// fewer than two of them.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct StripView {
    pub cameras: Vec<StripCamera>,
}

fn other_names(ids: &[String], all: &[CameraEntry]) -> Vec<String> {
    ids.iter()
        .filter_map(|id| all.iter().find(|camera| &camera.id == id))
        .map(|camera| camera.name.clone())
        .collect()
}

/// The sentence for a camera's reason, if it has one worth saying.
pub fn reason_line(camera: &CameraEntry, all: &[CameraEntry]) -> Option<String> {
    let name = camera.name.as_str();
    match (&camera.reason, camera.state) {
        (Some(Reason::BackgroundLimit { limit }), State::Closed) => {
            Some(copy::background_limit(name, *limit))
        }
        (_, State::Closed | State::Starting) => None,
        (
            Some(Reason::UsbShared {
                other_camera_id,
                suspected,
            }),
            _,
        ) => Some(copy::usb_shared(
            name,
            &other_names(other_camera_id.as_slice(), all),
            &camera.size_label()?,
            *suspected,
        )),
        // Whatever slowed it, it runs.
        (_, State::Running) => None,
        (
            Some(Reason::UsbFull {
                other_camera_ids,
                suspected,
            }),
            _,
        ) => Some(copy::usb_full(
            name,
            &other_names(other_camera_ids, all),
            *suspected,
        )),
        (Some(Reason::InUse), _) => Some(copy::in_use(name)),
        (Some(Reason::Unplugged), _) => Some(copy::unplugged(name)),
        (Some(Reason::Permission), _) => Some(copy::PERMISSION.into()),
        (Some(Reason::Stalled { continuity: true }), _) => Some(copy::phone_stalled(name)),
        (Some(Reason::LentToTalkShow), _) => Some(copy::in_the_room(name)),
        (_, State::Paused) => Some(copy::stalled(name)),
        (_, State::Failed) => Some(copy::failed(name)),
    }
}

fn facts(camera: &CameraEntry) -> Option<String> {
    let mode = camera.mode.filter(|_| camera.state == State::Running)?;
    let size = camera.size_label()?;
    Some(if mode.fps > 0 {
        format!("{size} · {} fps", mode.fps)
    } else {
        size
    })
}

impl ReadyCamerasView {
    pub fn of(cameras: &[CameraEntry]) -> Self {
        let ready = cameras.iter().filter(|camera| camera.ready).count();
        let mut position = 0;
        let mut close_up_position = ready;
        let rows = cameras
            .iter()
            .map(|camera| {
                if camera.ready {
                    position += 1;
                }
                let close_up = camera.close_up.filter(|_| camera.ready).map(|close_up| {
                    close_up_position += 1;
                    ReadyCloseUp {
                        name: copy::close_up_name(&camera.name),
                        close_up,
                        on_stream: camera.on_stream && camera.in_close_up,
                        position: close_up_position,
                    }
                });
                let (status, tone) = match camera.state {
                    _ if !camera.ready => (copy::OFF, Tone::Neutral),
                    State::Running if camera.on_stream => (copy::ON_STREAM, Tone::Good),
                    State::Running => (copy::READY, Tone::Good),
                    _ if camera.is_kept_off() => (copy::OFF, Tone::Warn),
                    _ if camera.is_turned_off() => (copy::OFF, Tone::Neutral),
                    State::Starting | State::Closed => (copy::STARTING, Tone::Neutral),
                    State::Paused => (copy::PAUSED, Tone::Warn),
                    State::Failed => (copy::NOT_OPEN, Tone::Warn),
                };
                ReadyRow {
                    id: camera.id.clone(),
                    name: camera.name.clone(),
                    facts: facts(camera),
                    status,
                    tone,
                    ready: camera.ready,
                    locked: if camera.main {
                        Some(copy::MAIN_LOCKED)
                    } else if !camera.ready && ready >= MAX_READY {
                        Some(copy::FULL_LOCKED)
                    } else {
                        None
                    },
                    line: camera.ready.then(|| reason_line(camera, cameras)).flatten(),
                    can_retry: camera.ready && camera.state == State::Failed,
                    position: camera.ready.then_some(position),
                    running: camera.state == State::Running,
                    can_add_close_up: camera.close_up.is_none()
                        && match camera.ready {
                            true => camera.state == State::Running,
                            false => camera.in_use,
                        },
                    close_up,
                }
            })
            .collect();
        Self { rows }
    }
}

impl ReadyCamerasView {
    /// Something to choose: a camera to keep ready beside another, or a
    /// close-up of the only one.
    pub fn shows(&self) -> bool {
        self.rows.len() > 1
            || self
                .rows
                .iter()
                .any(|camera| camera.can_add_close_up || camera.close_up.is_some())
    }
}

impl StripView {
    pub fn of(cameras: &[CameraEntry]) -> Self {
        let ready: Vec<&CameraEntry> = cameras.iter().filter(|camera| camera.ready).collect();
        let whole = ready.iter().map(|camera| (*camera, None));
        let close = ready
            .iter()
            .filter_map(|camera| Some((*camera, Some(camera.close_up?))));
        let cards: Vec<_> = whole.chain(close).collect();
        if cards.len() < 2 {
            return Self::default();
        }
        let cameras = cards
            .into_iter()
            .enumerate()
            .map(|(index, (camera, close_up))| {
                let lowered = camera.is_lowered().then(|| camera.size_label()).flatten();
                // The camera is on stream either whole or in its close-up; the
                // other one can be cut to like any camera.
                let framed = camera.in_close_up == close_up.is_some();
                let main = camera.on_stream && camera.main && framed;
                let beside = camera.on_stream && !camera.main;
                let note = match camera.state {
                    State::Running if main => Some(copy::ON_STREAM.to_string()),
                    State::Running if beside => Some(copy::ALSO_ON_STREAM.to_string()),
                    State::Running => lowered.clone(),
                    _ if camera.is_kept_off() || camera.is_turned_off() => Some(copy::OFF.into()),
                    State::Starting | State::Closed => Some(copy::STARTING.into()),
                    State::Paused => Some(copy::PAUSED.into()),
                    State::Failed => Some(copy::NOT_OPEN.into()),
                };
                StripCamera {
                    id: camera.id.clone(),
                    close_up,
                    name: match close_up {
                        Some(_) => copy::close_up_name(&camera.name),
                        None => camera.name.clone(),
                    },
                    on_stream: main,
                    can_cut: camera.state == State::Running && !main && !beside,
                    running: camera.state == State::Running,
                    starting: matches!(camera.state, State::Starting | State::Closed)
                        && !camera.is_kept_off()
                        && !camera.is_turned_off(),
                    note,
                    warn: lowered.is_some()
                        || camera.is_kept_off()
                        || matches!(camera.state, State::Paused | State::Failed),
                    detail: reason_line(camera, cameras),
                    position: index + 1,
                }
            })
            .collect();
        Self { cameras }
    }

    /// How many cards stand side by side in `width`: as many as fit, but never
    /// one card alone on the last row.
    pub fn columns(count: usize, width: f32, card_min: f32, gap: f32) -> usize {
        let fit = (((width + gap) / (card_min + gap)).floor() as usize).clamp(1, count.max(1));
        if fit > 2 && count % fit == 1 {
            fit - 1
        } else {
            fit
        }
    }

    pub fn shown(&self) -> bool {
        !self.cameras.is_empty()
    }

    /// Two ready cameras for one scene; a camera and its close-up are one.
    pub fn has_two_cameras(&self) -> bool {
        let cameras = self.cameras.iter();
        cameras.filter(|camera| camera.close_up.is_none()).count() > 1
    }
}

#[cfg(test)]
#[path = "view_tests.rs"]
mod tests;
