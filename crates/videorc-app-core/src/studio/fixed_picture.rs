//! A recording whose picture is fixed at its start (W132).
//!
//! FFmpeg's own whole-display graph (4K at 60 fps on a Mac) and the direct
//! D3D11 recording read no scene after they start. A scene, layout,
//! background or source changed then would show in the Preview while the file
//! keeps the whole screen, so the Studio refuses every one of them with one
//! short notice, as it does Hide screen, before anything is written or sent.
//! The backend refuses the same (`scene-change-refused`).
//!
//! The backend says which session it is
//! (`recording.status.acceptsLiveSceneEdits: false`). The Clips ring says it
//! too, but refuses nothing: the streamer is idle then.

use std::sync::Arc;

use super::scene_switch::SwitchRefusal;
use super::source_selection::SourceKind;
use super::{Inner, Studio, StudioBackend};
use crate::notices::{NoticeCommand, ToastRequest};

/// The streamer's words.
pub mod copy {
    pub const SCENE: &str =
        "Changing the scene isn't available on this recording. Stop and record again.";
    /// One id, so a key held down never stacks notices.
    pub const SCENE_ID: &str = "scene-change-unavailable";
    /// The Screen and Camera pickers' own.
    pub const SCREEN: &str =
        "Changing the screen isn't available on this recording. Stop and record again.";
    pub const CAMERA: &str =
        "Changing the camera isn't available on this recording. Stop and record again.";
    pub const TAKEOVER: &str =
        "Takeovers aren't available on this recording. Stop and record again.";
    pub const TAKEOVER_ID: &str = "takeover-unavailable";
}

/// The backend's refusals of a scene change and of a takeover.
pub const SCENE_CHANGE_REFUSED_CODE: &str = "scene-change-refused";
pub const TAKEOVER_REFUSED_CODE: &str = "takeover-refused";

/// The notice for a refused scene change.
pub(super) fn scene_notice() -> NoticeCommand {
    NoticeCommand::Show(
        ToastRequest::warning(copy::SCENE)
            .id(copy::SCENE_ID)
            .finish(),
    )
}

/// The notice for a takeover the recording can't draw.
pub fn takeover_notice() -> NoticeCommand {
    NoticeCommand::Show(
        ToastRequest::warning(copy::TAKEOVER)
            .id(copy::TAKEOVER_ID)
            .finish(),
    )
}

pub(super) fn scene_refusal() -> SwitchRefusal {
    SwitchRefusal {
        code: SCENE_CHANGE_REFUSED_CODE.to_string(),
        reason: copy::SCENE.to_string(),
    }
}

/// A Clips ring at this quality runs outside the compositor's envelope
/// (4K at 60 fps), so on a Mac FFmpeg records the display itself and the ring
/// keeps the picture it started with.
pub(super) fn ring_keeps_its_picture(video: &videorc_protocol::VideoSettings) -> bool {
    !super::output_quality::record_only_bridge_fits(video)
}

impl Inner {
    /// The running recording keeps the picture it started with. Never with
    /// only the Clips ring running, though the backend says the same of its
    /// picture: the streamer is idle, the Preview follows, and the ring
    /// starts again.
    pub(super) fn picture_is_fixed(&self) -> bool {
        let status = self.session.status();
        self.session.is_active()
            && !super::session_is_replay_only(status)
            && status.accepts_live_scene_edits == Some(false)
    }

    /// Why the Screen or Camera picker can't change its source. The
    /// microphone is not in the picture.
    pub(super) fn fixed_picture_source_reason(&self, kind: SourceKind) -> Option<&'static str> {
        if !self.picture_is_fixed() {
            return None;
        }
        match kind {
            SourceKind::Capture => Some(copy::SCREEN),
            SourceKind::Camera => Some(copy::CAMERA),
            SourceKind::Microphone => None,
        }
    }
}

impl<B: StudioBackend> Studio<B> {
    /// Whether the running recording keeps the picture it started with.
    pub fn picture_is_fixed(&self) -> bool {
        self.lock().picture_is_fixed()
    }

    /// True, with the notice, when a change of the scene must be refused.
    /// Every way in asks this before it writes or sends anything.
    pub(super) fn refuse_fixed_picture(self: &Arc<Self>) -> bool {
        let fixed = self.picture_is_fixed();
        if fixed {
            self.post(vec![scene_notice()]);
        }
        fixed
    }

    /// The same for Follow the app in front, which asks at every app change:
    /// it says so once per recording.
    pub(super) fn refuse_fixed_picture_to_follow(self: &Arc<Self>) -> bool {
        let tell = {
            let mut guard = self.lock();
            let inner = &mut *guard;
            if !inner.picture_is_fixed() {
                return false;
            }
            let session = inner.session.status().session_id.clone();
            let told = &mut inner.scenes.switch.follow_refused_in;
            let tell = told.is_none() || *told != session;
            *told = session;
            tell
        };
        if tell {
            self.post(vec![scene_notice()]);
        }
        true
    }

    /// What an agent is told when a change of the scene did not land: the
    /// fixed picture's words, or `fallback`.
    pub(super) fn scene_change_failure(&self, fallback: &'static str) -> &'static str {
        if self.picture_is_fixed() {
            copy::SCENE
        } else {
            fallback
        }
    }
}
