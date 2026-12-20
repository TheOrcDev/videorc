//! Plan 268 C2: the "Starting soon" countdown in the Studio. The backend
//! runs the clock and draws it on stream (`countdown.*`); the Studio sets it
//! up, shows the time left, and at 0:00 puts the chosen scene on stream
//! (`countdown.finished`), because scenes are the app's.

use std::sync::Arc;

use serde::{Deserialize, Serialize};

use super::{Studio, StudioBackend};

/// `countdown.changed`: once a second while one runs, and at every change.
pub const CHANGED_EVENT: &str = "countdown.changed";
/// `countdown.finished {thenSceneId}`: 0:00 with a scene to show.
pub const FINISHED_EVENT: &str = "countdown.finished";
/// `countdown.status`: read on every Takeover refresh (a countdown holding
/// 0:00 sends no more `countdown.changed`).
pub const STATUS_METHOD: &str = "countdown.status";

pub const COUNTDOWN: &str = "Countdown";
pub const TITLE_LABEL: &str = "Title";
pub const DEFAULT_TITLE: &str = "Starting soon";
pub const LENGTH_LABEL: &str = "Length";
pub const BEHIND_LABEL: &str = "Behind it";
pub const STILL: &str = "Starting soon still";
pub const WHEN_IT_ENDS: &str = "When it ends";
pub const STAY: &str = "Stay on the countdown";
pub const ENDS_LINE: &str = "The countdown comes off and this scene goes on stream.";
pub const STAY_LINE: &str = "The countdown holds 0:00 until you stop it.";
pub const START: &str = "Start countdown";
pub const STOP: &str = "Stop countdown";
pub const ADD_MINUTE: &str = "+1 min";
pub const LENGTH_REFUSAL: &str = "Choose a length from 0:10 to 59:59.";

/// The length chips, in minutes; 5 is chosen first.
pub const LENGTH_CHIPS_MIN: [u64; 4] = [1, 3, 5, 10];
pub const DEFAULT_LENGTH_MS: u64 = 5 * 60_000;
pub const MIN_LENGTH_MS: u64 = 10_000;
pub const MAX_LENGTH_MS: u64 = (59 * 60 + 59) * 1000;
pub const MAX_TITLE_CHARS: usize = 40;

/// The Select value for the still and for "Stay".
pub const STILL_VALUE: &str = "still";
pub const STAY_VALUE: &str = "stay";

/// `countdown.changed`, read.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct CountdownStatus {
    pub running: bool,
    pub title: String,
    pub remaining_ms: u64,
    pub duration_ms: u64,
    pub background_screen_id: Option<String>,
    pub then_scene_id: Option<String>,
}

/// `countdown.status`'s answer; one that doesn't read is no countdown.
pub fn status_from_answer(answer: serde_json::Value) -> CountdownStatus {
    serde_json::from_value(answer).unwrap_or_default()
}

/// The clock: "4:59".
pub fn format_clock(remaining_ms: u64) -> String {
    let seconds = remaining_ms.div_ceil(1000);
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

/// "5 min".
pub fn chip_label(minutes: u64) -> String {
    format!("{minutes} min")
}

/// A typed length: "4:30", "90" (seconds), "5m". `None` when it doesn't
/// read or is out of range.
pub fn parse_length(text: &str) -> Option<u64> {
    let text = text.trim();
    let ms = if let Some((minutes, seconds)) = text.split_once(':') {
        let minutes: u64 = minutes.trim().parse().ok()?;
        let seconds: u64 = seconds.trim().parse().ok()?;
        if seconds >= 60 {
            return None;
        }
        (minutes * 60 + seconds) * 1000
    } else if let Some(minutes) = text.strip_suffix('m') {
        minutes.trim().parse::<u64>().ok()? * 60_000
    } else {
        text.parse::<u64>().ok()? * 1000
    };
    (MIN_LENGTH_MS..=MAX_LENGTH_MS).contains(&ms).then_some(ms)
}

/// The title as it goes on stream: trimmed and at most 40 characters.
pub fn clean_title(text: &str) -> String {
    text.trim().chars().take(MAX_TITLE_CHARS).collect()
}

/// `countdown.start`'s params.
pub fn start_params(
    title: &str,
    duration_ms: u64,
    behind: &str,
    when_it_ends: &str,
) -> serde_json::Value {
    let background = (behind != STILL_VALUE).then(|| behind.to_string());
    let then_scene = (when_it_ends != STAY_VALUE).then(|| when_it_ends.to_string());
    serde_json::json!({
        "title": clean_title(title),
        "durationMs": duration_ms,
        "backgroundScreenId": background,
        "thenSceneId": then_scene,
    })
}

/// `countdown.finished`'s scene, when it names one.
pub fn finished_scene(payload: &serde_json::Value) -> Option<String> {
    payload
        .get("thenSceneId")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .map(str::to_string)
}

impl<B: StudioBackend> Studio<B> {
    /// `countdown.finished`: the scene goes on stream from the driver (the
    /// switch needs the Studio's `Arc`).
    pub(super) fn countdown_finished(&self, payload: &serde_json::Value) {
        if let Some(scene_id) = finished_scene(payload) {
            *self
                .countdown_scene
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(scene_id);
            self.countdown_kick.notify_one();
        }
    }

    /// Puts the countdown's scene on stream when it ends. A scene deleted
    /// meanwhile is skipped by the switch itself (the scene on stream stays).
    /// Driven by [`Studio::drive`].
    pub(super) async fn switch_after_countdown_when_kicked(self: &Arc<Self>) {
        loop {
            self.countdown_kick.notified().await;
            let scene_id = self
                .countdown_scene
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .take();
            if let Some(scene_id) = scene_id
                && !self.apply_saved_scene_by_id(&scene_id).await
            {
                self.config.logger.warn(format!(
                    "[countdown] the scene after the countdown did not go on stream ({scene_id})."
                ));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lengths_read_from_what_the_streamer_types() {
        assert_eq!(parse_length("4:30"), Some(270_000));
        assert_eq!(parse_length(" 0:10 "), Some(10_000));
        assert_eq!(parse_length("59:59"), Some(MAX_LENGTH_MS));
        assert_eq!(parse_length("90"), Some(90_000));
        assert_eq!(parse_length("5m"), Some(300_000));
        assert_eq!(parse_length("0:09"), None);
        assert_eq!(parse_length("60:00"), None);
        assert_eq!(parse_length("1:75"), None);
        assert_eq!(parse_length("soon"), None);
        assert_eq!(parse_length(""), None);
    }

    #[test]
    fn the_clock_and_chips_read_as_the_plan_says() {
        assert_eq!(format_clock(300_000), "5:00");
        assert_eq!(format_clock(299_001), "5:00");
        assert_eq!(format_clock(299_000), "4:59");
        assert_eq!(format_clock(0), "0:00");
        let labels: Vec<String> = LENGTH_CHIPS_MIN.iter().map(|m| chip_label(*m)).collect();
        assert_eq!(labels, ["1 min", "3 min", "5 min", "10 min"]);
    }

    #[test]
    fn start_params_name_the_background_and_the_scene_or_none() {
        let params = start_params("  Starting soon  ", 300_000, STILL_VALUE, "scene-1");
        assert_eq!(params["title"], "Starting soon");
        assert_eq!(params["durationMs"], 300_000);
        assert!(params["backgroundScreenId"].is_null());
        assert_eq!(params["thenSceneId"], "scene-1");
        let params = start_params("", 60_000, "takeover-9", STAY_VALUE);
        assert_eq!(params["backgroundScreenId"], "takeover-9");
        assert!(params["thenSceneId"].is_null());
        assert_eq!(
            clean_title(&"x".repeat(50)).chars().count(),
            MAX_TITLE_CHARS
        );
    }

    /// Review fix: a countdown holding 0:00 ("Stay on the countdown") reads
    /// as running from `countdown.status`, so Stop shows after a reconnect.
    #[test]
    fn a_status_read_holding_zero_is_still_running() {
        let held = status_from_answer(serde_json::json!({
            "running": true,
            "title": "Starting soon",
            "remainingMs": 0,
            "durationMs": 300000
        }));
        assert!(held.running);
        assert_eq!(format_clock(held.remaining_ms), "0:00");
        assert!(!status_from_answer(serde_json::json!({ "running": false })).running);
        assert!(!status_from_answer(serde_json::Value::Null).running);
    }

    #[test]
    fn a_finish_names_its_scene_or_nothing() {
        assert_eq!(
            finished_scene(&serde_json::json!({ "thenSceneId": "scene-main" })),
            Some("scene-main".to_string())
        );
        assert_eq!(
            finished_scene(&serde_json::json!({ "thenSceneId": " " })),
            None
        );
        assert_eq!(finished_scene(&serde_json::json!({})), None);
    }
}
