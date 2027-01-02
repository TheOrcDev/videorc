//! The Library's playback family (plan 220 S3.7b, P3-D3): the backend
//! decodes a finished recording into its own three-slot frame ring and plays
//! the sound itself, so the Rust app's preview element shows it on the same
//! `CAMetalLayer` path as the live preview and the sound never reaches the
//! System audio capture (`setExcludesCurrentProcessAudio`, as the soundboard
//! monitor since S1.3b).
//!
//! Methods (renderer or admin): `playback.open {sessionId, maxWidth?,
//! maxHeight?}`, `playback.play`, `playback.pause`, `playback.seek
//! {positionMs}`, `playback.mute {muted}`, `playback.close` and
//! `playback.status`, each answering a [`PlaybackStatus`]. One playback at a
//! time: a second open closes the first. Leases (admin, connection-owned
//! like the preview's): `playback.frame.acquire {leaseId, playbackId}`
//! answers a [`PlaybackFrameReady`] or null, `playback.frame.release
//! {leaseId}` answers true when it matched.
//!
//! Events: `playback.status` on every change and four times a second while
//! playing; `playback.frameReady` per published frame (coalesced, latest
//! wins).
//!
//! Windows and Linux (plan 260, L5): no IOSurface, so the frames reach the
//! app through a CPU ring, the live preview's route (d) (`preview.cpu.*`,
//! #1930) for the playback. `playback.cpu.open` (admin, owned by the socket
//! that opened it, like the preview's) answers a
//! [`crate::PreviewCpuRingStatus`] whose `ring` the app maps with
//! `videorc-preview-ring` and draws the newest frame of; `playback.cpu.close`
//! answers whether this socket held it; `playback.cpu.status` observes it.
//! The decoder publishes into the ring's store and the backend converts
//! I420 to BGRA as for the preview; a new frame size is a new ring with the
//! next generation.

use serde::{Deserialize, Serialize};

pub const PLAYBACK_STATUS_EVENT: &str = "playback.status";
pub const PLAYBACK_FRAME_READY_EVENT: &str = "playback.frameReady";

/// The CPU ring's methods (Windows and Linux): see the module's notes.
pub const PLAYBACK_CPU_OPEN_METHOD: &str = "playback.cpu.open";
pub const PLAYBACK_CPU_CLOSE_METHOD: &str = "playback.cpu.close";
pub const PLAYBACK_CPU_STATUS_METHOD: &str = "playback.cpu.status";

/// Why a recording cannot play here (Electron's `SessionMediaGrantRefusal`,
/// `main/session-media.ts`): the player's copy keys on it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PlaybackRefusal {
    /// No such session, no file, a symlink, or not a regular file.
    NotFound,
    /// Only `.mp4` plays in Videorc (the Finder's player may play the rest).
    NotMp4,
    /// Empty, or its `moov` is not written yet: the take still records or
    /// finalizes.
    NotReady,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PlaybackState {
    /// Nothing open.
    Closed,
    /// The file is being inspected, probed and its first frame decoded.
    Opening,
    /// Open with a frame on the surface; the clock stands.
    Paused,
    Playing,
    /// The clock reached the end; `play` starts over from the top.
    Ended,
    /// The file was refused (`refusal` says why) or playback failed
    /// (`message` says how); nothing is open.
    Failed,
}

/// How the frames leave the backend.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PlaybackSurface {
    /// macOS: each frame is an IOSurface the app imports by id (zero copy
    /// into the presenter).
    Iosurface,
    /// Windows and Linux: whole BGRA frames in a shared-memory ring the app
    /// maps (`playback.cpu.open`), the live preview's route (d).
    CpuRing,
    /// No surface leaves the backend: the frames are decoded and counted
    /// only (a platform with neither route, or before the decoder publishes).
    None,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlaybackStatus {
    pub state: PlaybackState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub playback_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    pub position_ms: u64,
    pub duration_ms: u64,
    /// The decoded picture's size (the file's, capped at the open's
    /// `maxWidth` × `maxHeight` with its aspect kept).
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    pub has_audio: bool,
    pub muted: bool,
    pub surface: PlaybackSurface,
    /// Frames published to the ring since the open.
    pub frames_published: u64,
    /// Audio frames (48 kHz stereo) of the recording handed to the output
    /// since the open, muted ones included. Silence played because the sound
    /// was not there in time is not counted.
    pub audio_frames_played: u64,
    /// Audio frames left out since the open to catch up with the picture,
    /// after silence was played in their place. Played plus skipped is how far
    /// the sound has come.
    #[serde(default)]
    pub audio_frames_skipped: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refusal: Option<PlaybackRefusal>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    pub updated_at: String,
}

impl PlaybackStatus {
    pub fn closed(updated_at: String) -> Self {
        Self {
            state: PlaybackState::Closed,
            playback_id: None,
            session_id: None,
            position_ms: 0,
            duration_ms: 0,
            width: 0,
            height: 0,
            fps: 0.0,
            has_audio: false,
            muted: false,
            surface: PlaybackSurface::None,
            frames_published: 0,
            audio_frames_played: 0,
            audio_frames_skipped: 0,
            refusal: None,
            message: None,
            updated_at,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlaybackOpenParams {
    pub session_id: String,
    /// The slot's device pixels: the decode is scaled to fit them (aspect
    /// kept, never enlarged). Absent: 1920 × 1080.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_width: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_height: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlaybackSeekParams {
    pub position_ms: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlaybackMuteParams {
    pub muted: bool,
}

/// One published frame: the latest in the ring at the event, the leased one
/// in a `playback.frame.acquire` answer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlaybackFrameReady {
    pub playback_id: String,
    /// Counts from 1 at the open; a seek keeps counting.
    pub frame_id: u64,
    pub width: u32,
    pub height: u32,
    /// The frame's time in the recording.
    pub position_ms: u64,
    /// macOS: the global IOSurface the frame sits in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub iosurface_id: Option<u32>,
    pub updated_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlaybackFrameAcquireParams {
    pub lease_id: String,
    pub playback_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlaybackFrameReleaseParams {
    pub lease_id: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_cpu_ring_surface_and_its_methods_have_their_wire_names() {
        assert_eq!(
            serde_json::to_value(PlaybackSurface::CpuRing).unwrap(),
            "cpu-ring"
        );
        let back: PlaybackSurface = serde_json::from_value("cpu-ring".into()).unwrap();
        assert_eq!(back, PlaybackSurface::CpuRing);
        assert_eq!(PLAYBACK_CPU_OPEN_METHOD, "playback.cpu.open");
        assert_eq!(PLAYBACK_CPU_CLOSE_METHOD, "playback.cpu.close");
        assert_eq!(PLAYBACK_CPU_STATUS_METHOD, "playback.cpu.status");
    }

    #[test]
    fn a_closed_status_omits_its_options_and_names_its_state() {
        let mut json = serde_json::to_value(PlaybackStatus::closed("t".into())).unwrap();
        assert_eq!(json["state"], "closed");
        assert_eq!(json["surface"], "none");
        assert!(json.get("playbackId").is_none());
        assert!(json.get("refusal").is_none());
        assert!(json.get("message").is_none());
        assert_eq!(json["audioFramesSkipped"], 0);
        // An older backend does not send it.
        json.as_object_mut().unwrap().remove("audioFramesSkipped");
        let back: PlaybackStatus = serde_json::from_value(json).unwrap();
        assert_eq!(back.state, PlaybackState::Closed);
        assert_eq!(back.audio_frames_skipped, 0);
    }

    #[test]
    fn refusals_and_params_use_electron_s_words() {
        assert_eq!(
            serde_json::to_string(&PlaybackRefusal::NotMp4).unwrap(),
            "\"not-mp4\""
        );
        assert_eq!(
            serde_json::to_string(&PlaybackRefusal::NotReady).unwrap(),
            "\"not-ready\""
        );
        let params: PlaybackOpenParams =
            serde_json::from_str(r#"{"sessionId":"s1","maxWidth":1280}"#).unwrap();
        assert_eq!(params.max_width, Some(1280));
        assert_eq!(params.max_height, None);
        let frame = PlaybackFrameReady {
            playback_id: "p".into(),
            frame_id: 3,
            width: 320,
            height: 180,
            position_ms: 66,
            iosurface_id: None,
            updated_at: "t".into(),
        };
        let json = serde_json::to_value(&frame).unwrap();
        assert!(json.get("iosurfaceId").is_none());
        assert_eq!(json["frameId"], 3);
    }
}
