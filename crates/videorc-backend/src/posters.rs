//! Recording posters (Library rewrite L2): one thumbnail frame per session,
//! extracted at finalize and lazily backfilled on demand for older
//! recordings. Posters live under the backend's own data dir
//! (`<db parent>/posters/<session id>.jpg`) and are served over the existing
//! token-authenticated HTTP server — the renderer never touches raw paths.

use std::path::{Path, PathBuf};

use crate::process_job::status_owned_tokio;
use crate::state::AppState;

const POSTER_WIDTH: u32 = 320;
/// Seek to ~10% in (clamped) so the poster shows content, not a black lead-in.
const POSTER_MIN_SEEK_SECONDS: f64 = 1.0;
const POSTER_MAX_SEEK_SECONDS: f64 = 30.0;

/// How long after a source joined a voice take its picture is taken: past the
/// first frame reaching the file and a camera's own exposure settling.
const POSTER_AFTER_JOIN_SECONDS: f64 = 2.0;
/// A poster this dark, over this much of it, shows nothing.
const POSTER_BLACK_LUMA: u8 = 24;
const POSTER_BLACK_SHARE: f64 = 0.98;

pub fn posters_directory() -> PathBuf {
    crate::storage::default_database_path()
        .parent()
        .map(|parent| parent.join("posters"))
        .unwrap_or_else(|| PathBuf::from("posters"))
}

pub fn poster_path(session_id: &str) -> PathBuf {
    // Session ids are UUIDs we mint; sanitize anyway so a hostile id can
    // never escape the posters directory.
    let safe: String = session_id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
        .collect();
    posters_directory().join(format!("{safe}.jpg"))
}

pub fn poster_seek_seconds(duration_ms: Option<i64>) -> f64 {
    let duration_seconds = duration_ms.unwrap_or(0).max(0) as f64 / 1000.0;
    (duration_seconds * 0.1).clamp(POSTER_MIN_SEEK_SECONDS, POSTER_MAX_SEEK_SECONDS)
}

/// Where to look for the picture of a voice take that a camera or a screen
/// joined: shortly after the join, then halfway and near the end of what
/// follows it. Everything before the join is the still, often black, opening.
fn joined_poster_seeks(joined_at_ms: i64, duration_ms: Option<i64>) -> Vec<f64> {
    let joined = joined_at_ms.max(0) as f64 / 1000.0;
    let Some(duration_ms) = duration_ms else {
        return vec![joined + POSTER_AFTER_JOIN_SECONDS];
    };
    let rest = duration_ms as f64 / 1000.0 - joined;
    if rest <= 0.0 {
        return Vec::new();
    }
    let first = POSTER_AFTER_JOIN_SECONDS.min(rest * 0.5);
    let mut seeks = vec![joined + first];
    if rest * 0.5 > first {
        seeks.push(joined + rest * 0.5);
    }
    seeks.push(joined + rest * 0.9);
    seeks
}

/// Whether an extracted poster shows nothing. One that cannot be read is not
/// better than today's either.
fn poster_is_black(jpeg: &[u8]) -> bool {
    let Ok(image) = image::load_from_memory_with_format(jpeg, image::ImageFormat::Jpeg) else {
        return true;
    };
    let luma = image.to_luma8();
    let dark = luma
        .iter()
        .filter(|value| **value <= POSTER_BLACK_LUMA)
        .count();
    dark as f64 >= luma.len() as f64 * POSTER_BLACK_SHARE
}

/// ffmpeg argv for the extraction (pure, tested).
pub fn poster_extract_args(input: &str, output: &str, seek_seconds: f64) -> Vec<String> {
    vec![
        "-y".to_string(),
        "-ss".to_string(),
        format!("{seek_seconds:.2}"),
        "-i".to_string(),
        crate::ffmpeg::ffmpeg_file_path(std::path::Path::new(input)),
        "-frames:v".to_string(),
        "1".to_string(),
        "-vf".to_string(),
        format!("scale={POSTER_WIDTH}:-2"),
        "-q:v".to_string(),
        "4".to_string(),
        crate::ffmpeg::ffmpeg_file_path(std::path::Path::new(output)),
    ]
}

/// Make sure a poster exists for the session; returns true when one is
/// available afterwards. Extraction holds the ffmpeg maintenance permit so it
/// never competes with a live capture (idle-perf law); a single frame decode
/// is subsecond work.
pub async fn ensure_session_poster(
    state: &AppState,
    session_id: &str,
    recording_path: &str,
    duration_ms: Option<i64>,
    ffmpeg_path: &str,
) -> bool {
    let output = poster_path(session_id);
    if output.exists() {
        return true;
    }
    if !std::path::Path::new(recording_path).exists() {
        return false;
    }
    if let Some(parent) = output.parent()
        && tokio::fs::create_dir_all(parent).await.is_err()
    {
        return false;
    }
    let Some(_maintenance) = poster_maintenance(&state.ffmpeg_work).await else {
        // A live room may last hours. Missing posters can retry later;
        // they must not outlive the sessions.poster request deadline.
        return false;
    };
    // Another request may have generated this poster while we waited.
    if output.exists() {
        return true;
    }
    let joined_at_ms = state
        .database
        .session_joined_at_ms(session_id)
        .unwrap_or_default();
    extract_poster(
        ffmpeg_path,
        recording_path,
        &output,
        duration_ms,
        joined_at_ms,
    )
    .await
}

/// Writes the poster. A voice take that a source joined takes the first frame
/// after the join that shows something; without one, and for every other
/// recording, it is the usual frame.
async fn extract_poster(
    ffmpeg_path: &str,
    recording_path: &str,
    output: &Path,
    duration_ms: Option<i64>,
    joined_at_ms: Option<i64>,
) -> bool {
    if let Some(joined_at_ms) = joined_at_ms {
        // Judged beside the poster's own path: a file there is served at once.
        let candidate = output.with_extension("candidate.jpg");
        for seek in joined_poster_seeks(joined_at_ms, duration_ms) {
            if extract_frame(ffmpeg_path, recording_path, &candidate, seek).await
                && let Ok(jpeg) = tokio::fs::read(&candidate).await
                && !poster_is_black(&jpeg)
                && tokio::fs::rename(&candidate, output).await.is_ok()
            {
                return true;
            }
            let _ = tokio::fs::remove_file(&candidate).await;
        }
    }
    extract_frame(
        ffmpeg_path,
        recording_path,
        output,
        poster_seek_seconds(duration_ms),
    )
    .await
}

async fn extract_frame(
    ffmpeg_path: &str,
    recording_path: &str,
    output: &Path,
    seek_seconds: f64,
) -> bool {
    let mut command = tokio::process::Command::new(ffmpeg_path);
    command
        .args(poster_extract_args(
            recording_path,
            &output.to_string_lossy(),
            seek_seconds,
        ))
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    let status = status_owned_tokio(&mut command).await;
    let ok = matches!(status, Ok(status) if status.success()) && output.exists();
    if !ok {
        // Never leave a truncated poster behind to be served.
        let _ = tokio::fs::remove_file(output).await;
    }
    ok
}

async fn poster_maintenance(
    work: &std::sync::Arc<crate::ffmpeg_work::FfmpegWorkCoordinator>,
) -> Option<crate::ffmpeg_work::MaintenancePermit> {
    tokio::time::timeout(
        std::time::Duration::from_millis(250),
        work.begin_priority_maintenance_when_idle(),
    )
    .await
    .ok()
}

/// Delete a session's poster (session deletion, L3).
pub async fn remove_session_poster(session_id: &str) {
    let _ = tokio::fs::remove_file(poster_path(session_id)).await;
}

#[cfg(test)]
mod tests {
    #[tokio::test(start_paused = true)]
    async fn a_live_room_defers_posters_without_leaking_a_priority_waiter() {
        let work = std::sync::Arc::new(crate::ffmpeg_work::FfmpegWorkCoordinator::new());
        let hold = work.begin_live_hold();
        let started = tokio::time::Instant::now();
        assert!(super::poster_maintenance(&work).await.is_none());
        assert!(started.elapsed() <= std::time::Duration::from_millis(250));
        drop(hold);
        // Ordinary maintenance can start: the cancelled priority waiter
        // cannot keep it excluded after the room ends.
        assert!(work.try_begin_maintenance().is_ok());
        assert!(super::poster_maintenance(&work).await.is_some());
    }

    use super::*;

    #[test]
    fn seek_clamps_to_a_sane_window() {
        assert_eq!(poster_seek_seconds(None), 1.0);
        assert_eq!(poster_seek_seconds(Some(0)), 1.0);
        // 10% of a 2-minute recording = 12s.
        assert_eq!(poster_seek_seconds(Some(120_000)), 12.0);
        // Long recordings clamp to 30s so extraction stays fast.
        assert_eq!(poster_seek_seconds(Some(3_600_000)), 30.0);
    }

    #[test]
    fn extract_args_shape_the_ffmpeg_call() {
        let args = poster_extract_args("/tmp/in.mp4", "/tmp/out.jpg", 12.0);
        assert_eq!(args[0], "-y");
        assert_eq!(args[1], "-ss");
        assert_eq!(args[2], "12.00");
        assert!(args.contains(&"-frames:v".to_string()));
        assert!(args.contains(&"scale=320:-2".to_string()));
        assert_eq!(args.last().unwrap(), "/tmp/out.jpg");
    }

    #[test]
    fn a_joined_take_is_pictured_after_the_join() {
        // The Mac check's take: a camera at 18 s of 27 s.
        assert_eq!(
            joined_poster_seeks(18_000, Some(27_000)),
            vec![20.0, 22.5, 26.1]
        );
        // A join near the end stays inside the file.
        assert_eq!(joined_poster_seeks(9_000, Some(10_000)), vec![9.5, 9.9]);
        assert_eq!(joined_poster_seeks(9_000, None), vec![11.0]);
        // A join at or past the end leaves the usual frame.
        assert!(joined_poster_seeks(10_000, Some(10_000)).is_empty());
    }

    /// Through the real FFmpeg: 6 s of black, then one colour a second.
    #[tokio::test]
    async fn a_joined_takes_poster_skips_the_black_opening() {
        let temp = crate::test_temp_dir::TestTempDir::new("joined-take-poster");
        let ffmpeg = crate::ffmpeg::resolve_ffmpeg_path(None);
        let input = temp.join("take.mkv").display().to_string();
        let make = |filter: &str| {
            std::process::Command::new(&ffmpeg)
                .args(["-y", "-v", "error", "-f", "lavfi", "-i", filter])
                .args(["-c:v", "mjpeg", "-q:v", "2", &input])
                .output()
        };
        // Black, then red from 6 s; the whole take is 12 s.
        let red_from = |at: u32| {
            format!("color=black:s=320x180:r=10:d=12,drawbox=c=red:t=fill:enable='gte(t,{at})'")
        };
        match make(&red_from(6)) {
            Ok(made) if made.status.success() => {}
            _ => {
                eprintln!("skipping: no FFmpeg at {ffmpeg} on this machine");
                return;
            }
        }
        let poster = temp.join("take.jpg");
        let black = async |joined_at_ms: Option<i64>| {
            assert!(extract_poster(&ffmpeg, &input, &poster, Some(12_000), joined_at_ms).await);
            assert!(!poster.with_extension("candidate.jpg").exists());
            poster_is_black(&std::fs::read(&poster).unwrap())
        };
        assert!(black(None).await, "the usual frame is in the opening");
        assert!(!black(Some(6_000)).await, "2 s after the join");

        // Still black 2 s after the join: a later frame.
        assert!(make(&red_from(10)).unwrap().status.success());
        assert!(!black(Some(6_000)).await, "a later frame");

        // Black to the end: the usual frame, as before.
        assert!(make(&red_from(99)).unwrap().status.success());
        assert!(black(Some(6_000)).await, "nothing better exists");
    }

    #[test]
    fn poster_paths_are_traversal_safe() {
        let path = poster_path("../../etc/passwd");
        let name = path.file_name().unwrap().to_string_lossy().to_string();
        assert_eq!(name, "etcpasswd.jpg");
        assert!(poster_path("ab12-cd34").ends_with("posters/ab12-cd34.jpg"));
    }
}
