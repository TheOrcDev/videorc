//! Video takeovers (plan 268): a takeover whose picture moves and has sound.
//!
//! A video takeover is an ordinary takeover (`StreamScreen`) with a video
//! behind its still. This module owns what is particular to the video:
//!
//! - **The import** (V1): probe the file, refuse what can't play (the plan's
//!   sentences, verbatim), save its first frame as the takeover's still
//!   through the picture optimizer, extract its sound to a levelled WAV
//!   (`Screens/<id>.wav`, 48 kHz stereo s16, the soundboard's levelling) and
//!   copy the video as it is (`Screens/<id>.<ext>`).
//!
//! Refusals are plain `anyhow` errors whose message is the sentence the
//! Images page shows; never wrap one in `.context`.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use anyhow::{Context, Result, bail};

use crate::process_job::output_owned_std_with_timeout;
use crate::protocol::StreamScreenVideo;
use crate::repair::MediaProbe;

/// The extensions a video takeover is imported from (plan 268).
pub(crate) const VIDEO_EXTENSIONS: &[&str] = &["mp4", "m4v", "mov", "webm"];
/// D5: up to 10 minutes per video.
pub(crate) const MAX_VIDEO_DURATION_MS: u64 = 10 * 60 * 1000;
/// D5: up to 2 GB per video.
pub(crate) const MAX_VIDEO_BYTES: u64 = 2 * 1024 * 1024 * 1024;
/// V4: a video's Volume, on top of the levelling.
pub(crate) const MIN_VOLUME_DB: f64 = -24.0;
pub(crate) const MAX_VOLUME_DB: f64 = 12.0;
/// The picture's rate is capped here (×1000).
pub(crate) const MAX_FPS_MILLI: u32 = 60_000;

pub(crate) const REFUSAL_TOO_LONG: &str =
    "This video is longer than 10 minutes. Trim it and try again.";
pub(crate) const REFUSAL_FORMAT: &str =
    "Videorc can't play this video's format. Export it as MP4 (H.264) and try again.";
pub(crate) const REFUSAL_TOO_BIG: &str = "This video is bigger than 2 GB.";
pub(crate) const REFUSAL_NOT_VIDEO: &str =
    "Only MP4, MOV or WebM video files can become video takeovers.";

/// How long the sound extraction may take (a 10-minute video's sound is
/// decoded far faster than real time).
const AUDIO_EXTRACT_TIMEOUT: Duration = Duration::from_secs(120);

pub(crate) fn is_video_extension(extension: &str) -> bool {
    let lower = extension.to_ascii_lowercase();
    VIDEO_EXTENSIONS.contains(&lower.as_str())
}

fn extension_of(path: &Path) -> Option<String> {
    path.extension()
        .and_then(|value| value.to_str())
        .map(str::to_ascii_lowercase)
        .filter(|value| is_video_extension(value))
}

/// The source must be a regular file with a video extension.
pub(crate) fn validate_video_source(path: &Path) -> Result<()> {
    if !path.is_file() {
        bail!("Video does not exist: {}", path.display());
    }
    if extension_of(path).is_none() {
        bail!(REFUSAL_NOT_VIDEO);
    }
    Ok(())
}

/// What the import learned from the probe.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct VideoFacts {
    pub duration_ms: u64,
    pub width: u32,
    pub height: u32,
    pub fps_milli: u32,
    pub has_audio: bool,
    pub audio_offset_ms: i64,
}

/// The probe, judged: a picture stream, a known length within D5, a rate.
pub(crate) fn facts_from_probe(probe: &MediaProbe, bytes: u64) -> Result<VideoFacts> {
    if bytes > MAX_VIDEO_BYTES {
        bail!(REFUSAL_TOO_BIG);
    }
    let Some(video) = probe.video.as_ref() else {
        bail!(REFUSAL_FORMAT);
    };
    if video.width == 0 || video.height == 0 {
        bail!(REFUSAL_FORMAT);
    }
    let seconds = probe
        .format_duration
        .or(video.duration)
        .filter(|value| value.is_finite() && *value > 0.0);
    let Some(seconds) = seconds else {
        bail!(REFUSAL_FORMAT);
    };
    let duration_ms = (seconds * 1000.0).round() as u64;
    if duration_ms > MAX_VIDEO_DURATION_MS {
        bail!(REFUSAL_TOO_LONG);
    }
    let fps = video
        .avg_fps
        .filter(|value| value.is_finite() && *value > 0.5)
        .or(video
            .nominal_fps
            .filter(|value| value.is_finite() && *value > 0.5))
        .unwrap_or(30.0);
    let fps_milli = ((fps * 1000.0).round() as u32).clamp(1_000, MAX_FPS_MILLI);
    let audio = probe.audio.first();
    let audio_offset_ms = match (audio.and_then(|a| a.start_time), video.start_time) {
        (Some(audio_start), Some(video_start))
            if audio_start.is_finite() && video_start.is_finite() =>
        {
            ((audio_start - video_start) * 1000.0).round() as i64
        }
        _ => 0,
    };
    Ok(VideoFacts {
        duration_ms,
        width: video.width,
        height: video.height,
        fps_milli,
        has_audio: audio.is_some(),
        audio_offset_ms,
    })
}

/// The tools an import runs.
pub(crate) struct VideoImportTools<'a> {
    pub ffmpeg_path: &'a str,
    pub ffprobe_path: &'a str,
}

/// The managed name of a takeover's video.
pub(crate) fn managed_video_path(screen_dir: &Path, id: &str, extension: &str) -> PathBuf {
    screen_dir.join(format!("{id}.{extension}"))
}

/// The managed name of a takeover's sound.
pub(crate) fn managed_audio_path(screen_dir: &Path, id: &str) -> PathBuf {
    screen_dir.join(format!("{id}.wav"))
}

/// Remove a takeover's video and sound by their managed names (never a
/// stored path). Missing files are fine.
pub(crate) fn remove_video_files(screen_dir: &Path, id: &str) {
    for extension in VIDEO_EXTENSIONS {
        let _ = std::fs::remove_file(managed_video_path(screen_dir, id, extension));
    }
    let _ = std::fs::remove_file(managed_audio_path(screen_dir, id));
}

/// V1: everything the import writes besides the row. `still` is where the
/// still goes; `optimize` is the picture optimizer (it reads one frame).
pub(crate) fn prepare_video_takeover<O>(
    tools: &VideoImportTools<'_>,
    source: &Path,
    still: &Path,
    id: &str,
    screen_dir: &Path,
    optimize: O,
) -> Result<StreamScreenVideo>
where
    O: FnOnce(&Path, &Path) -> Result<()>,
{
    let extension = extension_of(source).context(REFUSAL_NOT_VIDEO)?;
    let bytes = std::fs::metadata(source)
        .with_context(|| format!("Could not read {}", source.display()))?
        .len();
    if bytes > MAX_VIDEO_BYTES {
        bail!(REFUSAL_TOO_BIG);
    }
    let probe = crate::repair::probe_media(tools.ffprobe_path, &source.display().to_string())
        .map_err(|error| {
            tracing::info!(source = %source.display(), "ffprobe refused a video takeover: {error}");
            anyhow::anyhow!(REFUSAL_FORMAT)
        })?;
    let facts = facts_from_probe(&probe, bytes)?;

    // The first frame, decoded for real: an undecodable picture (AV1 here,
    // a broken file) is refused now, never on air.
    if let Err(error) = optimize(source, still) {
        tracing::info!(source = %source.display(), "A video takeover's first frame did not decode: {error:#}");
        bail!(REFUSAL_FORMAT);
    }

    let (audio_path, level_db) = if facts.has_audio {
        let audio = managed_audio_path(screen_dir, id);
        match extract_audio(tools.ffmpeg_path, source, &audio).and_then(|()| level_of(&audio)) {
            Ok(level) => (Some(audio.display().to_string()), level),
            Err(error) => {
                // A sound that won't decode leaves the picture to play silent.
                tracing::warn!(source = %source.display(), "A video takeover's sound did not decode: {error:#}");
                let _ = std::fs::remove_file(&audio);
                (None, 0.0)
            }
        }
    } else {
        (None, 0.0)
    };

    let video = managed_video_path(screen_dir, id, &extension);
    std::fs::copy(source, &video)
        .with_context(|| format!("Could not copy the video into {}", screen_dir.display()))?;

    Ok(StreamScreenVideo {
        file_path: video.display().to_string(),
        duration_ms: facts.duration_ms,
        width: facts.width,
        height: facts.height,
        fps_milli: facts.fps_milli,
        audio_path,
        audio_offset_ms: facts.audio_offset_ms,
        level_db,
        volume_db: 0.0,
        loop_playback: false,
    })
}

/// The video's first sound stream as 48 kHz stereo s16 WAV.
fn extract_audio(ffmpeg_path: &str, source: &Path, destination: &Path) -> Result<()> {
    let mut command = Command::new(ffmpeg_path);
    command
        .arg("-nostdin")
        .arg("-hide_banner")
        .args(["-v", "error", "-y"])
        .arg("-i")
        .arg(crate::ffmpeg::ffmpeg_path_arg(source))
        .args(["-map", "0:a:0", "-vn", "-sn", "-ac", "2", "-ar", "48000"])
        .args(["-c:a", "pcm_s16le", "-f", "wav"])
        .arg(crate::ffmpeg::ffmpeg_path_arg(destination));
    let output = output_owned_std_with_timeout(&mut command, AUDIO_EXTRACT_TIMEOUT)?;
    if !output.status.success() {
        bail!(
            "FFmpeg could not extract the sound: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    Ok(())
}

/// The soundboard's levelling of the extracted sound, in dB.
fn level_of(wav: &Path) -> Result<f64> {
    let bytes = std::fs::read(wav).with_context(|| format!("Could not read {}", wav.display()))?;
    let samples = crate::sound_store::read_wav_s16_stereo_48k(&bytes)?;
    let loudness = crate::sound_loudness::integrated_loudness_lufs(&samples);
    let peak = crate::sound_loudness::peak_dbfs(&samples);
    Ok(crate::sound_loudness::round_tenth(
        crate::sound_loudness::level_db(loudness, peak),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::repair::{AudioStreamInfo, VideoStreamInfo};

    fn probe(duration: f64, audio_start: Option<f64>) -> MediaProbe {
        MediaProbe {
            format_duration: Some(duration),
            format_bit_rate: None,
            video: Some(VideoStreamInfo {
                codec: "h264".into(),
                width: 1920,
                height: 1080,
                avg_fps: Some(29.97),
                nominal_fps: Some(30.0),
                nb_frames: None,
                duration: Some(duration),
                start_time: Some(0.0),
                bit_rate: None,
            }),
            audio: audio_start
                .map(|start| AudioStreamInfo {
                    codec: "aac".into(),
                    channels: 2,
                    channel_layout: None,
                    sample_rate: Some(48_000),
                    duration: Some(duration),
                    start_time: Some(start),
                })
                .into_iter()
                .collect(),
        }
    }

    #[test]
    fn a_probe_becomes_facts_with_the_sound_offset() {
        let facts = facts_from_probe(&probe(42.5, Some(0.12)), 1_000).unwrap();
        assert_eq!(facts.duration_ms, 42_500);
        assert_eq!((facts.width, facts.height), (1920, 1080));
        assert_eq!(facts.fps_milli, 29_970);
        assert!(facts.has_audio);
        assert_eq!(facts.audio_offset_ms, 120);
    }

    #[test]
    fn refusals_are_the_plans_sentences() {
        let too_long = facts_from_probe(&probe(601.0, None), 1).unwrap_err();
        assert_eq!(too_long.to_string(), REFUSAL_TOO_LONG);
        let too_big = facts_from_probe(&probe(10.0, None), MAX_VIDEO_BYTES + 1).unwrap_err();
        assert_eq!(too_big.to_string(), REFUSAL_TOO_BIG);
        let mut no_picture = probe(10.0, Some(0.0));
        no_picture.video = None;
        assert_eq!(
            facts_from_probe(&no_picture, 1).unwrap_err().to_string(),
            REFUSAL_FORMAT
        );
        let mut no_length = probe(10.0, None);
        no_length.format_duration = None;
        no_length.video.as_mut().unwrap().duration = None;
        assert_eq!(
            facts_from_probe(&no_length, 1).unwrap_err().to_string(),
            REFUSAL_FORMAT
        );
    }

    #[test]
    fn exactly_ten_minutes_is_allowed_and_fast_rates_are_capped() {
        let mut fast = probe(600.0, None);
        fast.video.as_mut().unwrap().avg_fps = Some(120.0);
        let facts = facts_from_probe(&fast, 1).unwrap();
        assert_eq!(facts.duration_ms, MAX_VIDEO_DURATION_MS);
        assert_eq!(facts.fps_milli, MAX_FPS_MILLI);
        assert!(!facts.has_audio);
        assert_eq!(facts.audio_offset_ms, 0);
    }

    #[test]
    fn video_extensions_ignore_case() {
        assert!(is_video_extension("MP4"));
        assert!(is_video_extension("webm"));
        assert!(is_video_extension("mov"));
        assert!(!is_video_extension("mkv"));
        assert!(!is_video_extension("png"));
    }
}
