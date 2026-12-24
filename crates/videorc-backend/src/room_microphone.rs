//! Opt-in capture-only room speech. Never creates a recording or camera session.
//!
//! Clock (Plan 249 S13a): the open reply and every frame carry `originUs` and
//! `incarnation` (null when unavailable, never zero) from the tap's generation
//! epoch (`RoomMicrophoneTap.epoch`). `firstSampleUs` and `observedAtUs` stay
//! relative to that epoch. `originUs + firstSampleUs` is the PROCESSED
//! timeline position (resampled, offset-delayed, RNNoise lookahead), not raw
//! capture time; the configured offset stays separate in `offsetMs`.
use crate::audio::AudioProcessingSettings;
use crate::protocol::MicrophoneNoiseSuppression;
use crate::session_audio::room_tap::RoomMicrophoneTap;
use crate::state::AppState;
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

static CLAIMED: AtomicBool = AtomicBool::new(false);
pub(crate) struct Claim;
impl Drop for Claim {
    fn drop(&mut self) {
        CLAIMED.store(false, Ordering::Release);
    }
}
pub(crate) fn claimed() -> bool {
    CLAIMED.load(Ordering::Acquire)
}
/// The microphone outside a session, for one owner at a time: the room, or the
/// Sync check. The standby microphone stays closed meanwhile.
pub(crate) fn claim() -> Option<Claim> {
    CLAIMED
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .ok()
        .map(|_| Claim)
}

// Transport callers cannot bypass the device picker with a Pulse default alias
// or speaker-monitor source. No implicit source is permitted on this lane.
fn exact_microphone_id(id: &str) -> bool {
    if let Some(id) = crate::audio::parse_coreaudio_microphone_id(id) {
        return id != 0;
    }
    if let Some(name) = crate::audio::parse_windows_dshow_microphone_id(id) {
        return !name.is_empty() && !name.contains(['\0', '\r', '\n']);
    }
    crate::linux_pulse_audio::parse_linux_pulse_microphone_id(id).is_some_and(|name| {
        !name.starts_with(['@', '-'])
            && name != "default"
            && !name.ends_with(".monitor")
            && !name.contains(['\0', '\r', '\n'])
    })
}

#[derive(Clone, Debug, PartialEq, Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Settings {
    pub device_id: String,
    pub gain_db: f32,
    pub muted: bool,
    pub noise: MicrophoneNoiseSuppression,
    pub offset_ms: u32,
}
impl Settings {
    pub(crate) fn valid(&self) -> bool {
        !self.device_id.is_empty()
            && self.device_id.len() <= 512
            && exact_microphone_id(&self.device_id)
            && self.gain_db.is_finite()
            && (-24.0..=24.0).contains(&self.gain_db)
            && self.offset_ms <= 1000
    }
    fn processing(&self) -> AudioProcessingSettings {
        AudioProcessingSettings {
            noise_suppression: self.noise,
            gain_db: self.gain_db,
            muted: self.muted,
        }
    }
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Command {
    pub action: String,
    pub generation: u64,
    pub role: String,
    pub sample_rate: u32,
    pub channels: u32,
    pub frames: u32,
    pub show_id: String,
    pub settings: Option<Settings>,
}
impl Command {
    fn valid(&self) -> bool {
        self.generation > 0
            && self.generation <= 9_007_199_254_740_991
            && self.role == "host-microphone"
            && self.sample_rate == 48000
            && self.channels == 1
            && self.frames == 480
            && !self.show_id.is_empty()
            && self.show_id.len() <= 128
            && match self.action.as_str() {
                "open" | "update" => self.settings.as_ref().is_some_and(Settings::valid),
                "pull" | "close" | "disconnect-test" | "starve-test" | "resume-test" => {
                    self.settings.is_none()
                }
                _ => false,
            }
    }
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Frame {
    generation: u64,
    sequence: u64,
    first_sample: u64,
    first_sample_us: u64,
    observed_at_us: u64,
    sample_rate: u32,
    channels: u32,
    frames: u32,
    dropped_frames: u64,
    // Never skipped: absent serializes as null, never as 0 or a missing key.
    origin_us: Option<u64>,
    incarnation: Option<u64>,
    pub(crate) samples: Vec<f32>,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Opened {
    generation: u64,
    origin_us: Option<u64>,
    incarnation: Option<u64>,
}
#[derive(Serialize)]
#[serde(untagged)]
pub(crate) enum Reply {
    Opened(Opened),
    Frame(Frame),
}
#[derive(Default)]
pub(crate) struct Bridge {
    claim: Option<Claim>,
    tap: Option<RoomMicrophoneTap>,
    generation: u64,
    show_id: String,
    settings: Option<Settings>,
}
impl Bridge {
    pub(crate) async fn command(
        &mut self,
        state: &AppState,
        command: Command,
    ) -> anyhow::Result<Option<Reply>> {
        anyhow::ensure!(command.valid(), "Invalid room microphone contract");
        if command.action == "close" {
            anyhow::ensure!(
                self.generation == command.generation && self.show_id == command.show_id,
                "Stale microphone owner"
            );
            if let Some(mut tap) = self.tap.take() {
                tap.close().await?;
            }
            anyhow::ensure!(
                crate::session_audio::room_microphone_producers() == 0,
                "Microphone producer cleanup still pending"
            );
            self.claim.take();
            return Ok(None);
        }
        anyhow::ensure!(
            crate::cloud_show::lock(&state.cloud_show)
                .talk_show_room_show_id()
                .as_deref()
                == Some(command.show_id.as_str()),
            "Room microphone owner is no longer current"
        );
        if command.action == "open" {
            anyhow::ensure!(
                self.tap.is_none() && command.generation > self.generation,
                "Stale microphone generation"
            );
            let Some(claim) = claim() else {
                anyhow::bail!("Room microphone already owned");
            };
            let work = state.ffmpeg_work.snapshot();
            anyhow::ensure!(
                !work.capture_active
                    && work.capture_waiting == 0
                    && state.capture_interruption.capture_admission_is_idle(),
                "Native capture owns microphone"
            );
            // Fence warm opens first, then await their actual release. Never open
            // a second physical producer beside a delayed warm/session cleanup.
            state.warm_microphone.disarm();
            anyhow::ensure!(
                state.warm_microphone.wait_for_open().await,
                "Warm microphone opening did not settle"
            );
            let ready = tokio::task::spawn_blocking(|| {
                super::session_audio::room_microphone_cleanup_ready()
            })
            .await?;
            anyhow::ensure!(ready, "Microphone producer cleanup still pending");
            let settings = command.settings.as_ref().expect("validated settings");
            if settings.noise == MicrophoneNoiseSuppression::Rnnoise {
                tokio::task::spawn_blocking(crate::microphone_denoise::prewarm).await?;
            }
            let source = if let Some(id) =
                crate::audio::parse_coreaudio_microphone_id(&settings.device_id)
            {
                crate::session_audio::prepare_initial_native(id).await?
            } else {
                // Existing capture-only adapter validates exact platform ids;
                // it has no implicit default-device or recording-output path.
                crate::session_audio::prepare_initial_adapter(
                    settings.device_id.clone(),
                    crate::ffmpeg::default_ffmpeg_path(),
                )
                .await?
            };
            anyhow::ensure!(
                crate::cloud_show::lock(&state.cloud_show)
                    .talk_show_room_show_id()
                    .as_deref()
                    == Some(command.show_id.as_str()),
                "Room closed during microphone acquisition"
            );
            let tap = RoomMicrophoneTap::new(source, settings.processing(), settings.offset_ms)?;
            let (origin_us, incarnation) = tap.clock_origin();
            self.tap = Some(tap);
            self.settings = command.settings;
            self.generation = command.generation;
            self.show_id = command.show_id;
            self.claim = Some(claim);
            return Ok(Some(Reply::Opened(Opened {
                generation: command.generation,
                origin_us,
                incarnation,
            })));
        }
        anyhow::ensure!(
            self.generation == command.generation && self.show_id == command.show_id,
            "Stale microphone owner"
        );
        let tap = self
            .tap
            .as_mut()
            .ok_or_else(|| anyhow::anyhow!("Room microphone closed"))?;
        if matches!(command.action.as_str(), "starve-test" | "resume-test") {
            #[cfg(debug_assertions)]
            {
                tap.starve_fixture(command.action == "starve-test")?;
                return Ok(None);
            }
            #[cfg(not(debug_assertions))]
            anyhow::bail!("Fixture unavailable");
        }
        if command.action == "disconnect-test" {
            #[cfg(debug_assertions)]
            {
                tap.disconnect_fixture()?;
                return Ok(None);
            }
            #[cfg(not(debug_assertions))]
            anyhow::bail!("Fixture unavailable");
        }
        if command.action == "update" {
            let next = command.settings.expect("validated settings");
            let current = self.settings.as_ref().expect("opened settings");
            anyhow::ensure!(
                current.device_id == next.device_id && current.offset_ms == next.offset_ms,
                "Device or offset changes require a new generation"
            );
            if next.noise == MicrophoneNoiseSuppression::Rnnoise {
                tokio::task::spawn_blocking(crate::microphone_denoise::prewarm).await?;
            }
            tap.update(next.processing());
            self.settings = Some(next);
            return Ok(None);
        }
        // The tap refuses a pull whose origin + observedAtUs exceeds 2^53 - 1.
        let chunk = tap.pull(Instant::now())?;
        let (origin_us, incarnation) = tap.clock_origin();
        Ok(chunk.map(|chunk| {
            Reply::Frame(Frame {
                generation: self.generation,
                sequence: chunk.sequence,
                first_sample: chunk.sequence * 480,
                first_sample_us: chunk.sequence * 10000,
                observed_at_us: chunk.observed_at_us,
                sample_rate: 48000,
                channels: 1,
                frames: 480,
                dropped_frames: chunk.dropped_frames,
                origin_us,
                incarnation,
                samples: chunk.samples,
            })
        }))
    }
}

/// Plan 260 S1.8c c4a: the recording session's processed microphone for the
/// backend's room. While native capture owns the device, the room
/// microphone cannot open its own (the bridge refuses), so it takes what the
/// session writes: the processed microphone chunk the caption tap sees
/// (gain, mute, noise suppression, offset; never system audio or sounds),
/// downmixed to mono. Off unless the room asks; a full queue drops.
pub(crate) mod session_tap {
    use std::sync::Mutex as StdMutex;
    use std::sync::atomic::{AtomicBool, Ordering};

    use tokio::sync::mpsc;

    static ACTIVE: AtomicBool = AtomicBool::new(false);
    static TAP: StdMutex<Option<mpsc::Sender<Vec<f32>>>> = StdMutex::new(None);
    /// About 320 ms of 10 ms chunks.
    const QUEUE: usize = 32;

    /// From the session bus, beside the caption tap (hot path: one atomic
    /// load while off). Test buses never feed it, as they never feed the
    /// caption tap.
    #[cfg_attr(test, allow(dead_code))]
    pub(crate) fn offer(frame: &crate::audio::AudioFrame) {
        if !ACTIVE.load(Ordering::Acquire) || frame.sample_rate != 48_000 {
            return;
        }
        let Ok(tap) = TAP.try_lock() else {
            return;
        };
        if let Some(sender) = tap.as_ref() {
            let _ = sender.try_send(mono(&frame.samples, frame.channels));
        }
    }

    /// The room microphone takes the session's frames from now on.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub(crate) fn open() -> mpsc::Receiver<Vec<f32>> {
        let (sender, receiver) = mpsc::channel(QUEUE);
        *TAP.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(sender);
        ACTIVE.store(true, Ordering::Release);
        receiver
    }

    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub(crate) fn close() {
        ACTIVE.store(false, Ordering::Release);
        *TAP.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
    }

    /// Interleaved samples to mono: the channels' mean.
    pub(crate) fn mono(samples: &[f32], channels: u16) -> Vec<f32> {
        let channels = usize::from(channels.max(1));
        if channels == 1 {
            return samples.to_vec();
        }
        samples
            .chunks_exact(channels)
            .map(|frame| frame.iter().sum::<f32>() / channels as f32)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn the_session_tap_downmixes_to_mono() {
        let mono = session_tap::mono(&[0.2, 0.4, -1.0, 1.0, 0.5, 0.5], 2);
        assert_eq!(mono.len(), 3);
        for (sample, expected) in mono.iter().zip([0.3, 0.0, 0.5]) {
            assert!((sample - expected).abs() < 1e-6, "{mono:?}");
        }
        assert_eq!(session_tap::mono(&[0.1, 0.2], 1), vec![0.1, 0.2]);
    }

    #[test]
    fn refuses_default_aliases_and_speaker_monitor_identities() {
        assert!(!exact_microphone_id("microphone:coreaudio:0"));
        for name in [
            "default",
            "@DEFAULT_SOURCE@",
            "alsa_output.speakers.monitor",
        ] {
            assert!(!exact_microphone_id(
                &crate::linux_pulse_audio::linux_pulse_microphone_id(name)
            ));
        }
        assert!(exact_microphone_id(
            &crate::linux_pulse_audio::linux_pulse_microphone_id("alsa_input.exact-microphone")
        ));
    }
    #[test]
    fn shared_fixture_matches_native_transport_and_processing_bounds() {
        let fixture: serde_json::Value = serde_json::from_str(include_str!(
            "../../../protocol-fixtures/room-microphone.json"
        ))
        .unwrap();
        let mut command: Command = serde_json::from_value(serde_json::json!({
            "action":"open", "generation":1, "role":fixture["role"],
            "sampleRate":fixture["sampleRate"], "channels":fixture["channels"], "frames":fixture["frames"],
            "showId":"show", "settings":{"deviceId":"microphone:coreaudio:7","gainDb":fixture["gainDb"]["max"],
                "muted":false,"noise":"rnnoise","offsetMs":fixture["offsetMs"]["max"]}
        })).unwrap();
        assert!(command.valid());
        command.settings.as_mut().unwrap().offset_ms += 1;
        assert!(!command.valid());
        command.settings.as_mut().unwrap().offset_ms = 0;
        command.settings.as_mut().unwrap().gain_db += 1.0;
        assert!(!command.valid());
        for id in fixture["rejectedDeviceIds"].as_array().unwrap() {
            assert!(!exact_microphone_id(id.as_str().unwrap()));
        }
        assert_eq!(fixture["queueFrames"], 1920);
        assert_eq!(fixture["nativeProductionQualified"], false);
        assert_eq!(fixture["clockQualification"], "unavailable");
        assert_eq!(fixture["clock"]["timeline"], "processed");
        assert!(fixture["clock"]["absent"].is_null());
    }
    #[test]
    fn open_reply_and_frames_carry_nullable_origin_fields() {
        let fixture: serde_json::Value = serde_json::from_str(include_str!(
            "../../../protocol-fixtures/room-microphone.json"
        ))
        .unwrap();
        let absent = serde_json::to_value(Reply::Opened(Opened {
            generation: 2,
            origin_us: None,
            incarnation: None,
        }))
        .unwrap();
        assert_eq!(
            absent,
            serde_json::json!({ "generation": 2, "originUs": null, "incarnation": null })
        );
        let frame = serde_json::to_value(Reply::Frame(Frame {
            generation: 2,
            sequence: 3,
            first_sample: 1440,
            first_sample_us: 30_000,
            observed_at_us: 70_000,
            sample_rate: 48000,
            channels: 1,
            frames: 480,
            dropped_frames: 0,
            origin_us: Some(1_000_000),
            incarnation: Some(9),
            samples: vec![0.0; 480],
        }))
        .unwrap();
        for field in fixture["clock"]["fields"].as_array().unwrap() {
            let field = field.as_str().unwrap();
            assert!(absent.as_object().unwrap().contains_key(field));
            assert!(frame.as_object().unwrap().contains_key(field));
        }
        assert_eq!(frame["originUs"], 1_000_000);
        assert_eq!(frame["incarnation"], 9);
        assert_eq!(frame["firstSampleUs"], 30_000);
    }
    #[test]
    fn rejects_unknown_devices_lengths_and_controls_before_capture() {
        let value = serde_json::json!({"action":"open","generation":1,"role":"host-microphone","sampleRate":48000,"channels":1,"frames":480,"showId":"show","settings":{"deviceId":"microphone:coreaudio:7","gainDb":0,"muted":false,"noise":"rnnoise","offsetMs":0}});
        let mut c: Command = serde_json::from_value(value.clone()).unwrap();
        assert!(c.valid());
        c.frames = 481;
        assert!(!c.valid());
        let mut c: Command = serde_json::from_value(value).unwrap();
        c.settings.as_mut().unwrap().device_id.clear();
        assert!(!c.valid());
    }
}
