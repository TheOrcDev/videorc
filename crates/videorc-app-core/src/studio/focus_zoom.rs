//! Focus zoom's app side (plan 269 S1/S2): the requests, the settings kept
//! with the Studio's (`settings.focusZoom`: the level and the follow), and
//! the words the Studio's control, the status bar chip and ⌘K show.
//!
//! The backend owns the state: every change goes out as `focusZoom.changed`
//! (its own too: Hide screen and a scene without a screen end the zoom), so
//! the app shows what the backend holds, never what it asked for.

use serde_json::{Map, Value, json};
pub use videorc_protocol::{FocusZoomFollow, FocusZoomStatus};

use super::settings::StudioSettings;
use super::{Studio, StudioBackend};
use crate::client::RpcError;

pub const SET_METHOD: &str = "compositor.focusZoom.set";
pub const GET_METHOD: &str = "compositor.focusZoom.get";
/// The backend's event for every change.
pub const CHANGED_EVENT: &str = "focusZoom.changed";
/// The Studio settings' field.
pub const SETTINGS_FIELD: &str = "focusZoom";

/// Plan 269 D4: the levels the control offers, and the default.
pub const LEVELS: [f64; 3] = [1.5, 2.0, 3.0];
pub const DEFAULT_LEVEL: f64 = 2.0;

/// The feature's name, as the UI and the glossary write it.
pub const NAME: &str = "Focus zoom";
/// The Studio control's toggle.
pub const TOGGLE_LABEL: &str = "Zoom";
pub const SETTINGS_LABEL: &str = "Focus zoom settings";
pub const LEVEL_LABEL: &str = "Zoom";
pub const FOLLOW_LABEL: &str = "Follow";
pub const CALM_LABEL: &str = "Calm";
pub const TIGHT_LABEL: &str = "Tight";
/// The line under Follow.
pub fn follow_line(follow: FocusZoomFollow) -> &'static str {
    match follow {
        FocusZoomFollow::Calm => "Small moves and typing keep the view still.",
        FocusZoomFollow::Tight => "The view keeps the pointer near the middle.",
    }
}
/// ⌘K's rows.
pub const PALETTE_IN: &str = "Focus zoom in";
pub const PALETTE_OUT: &str = "Focus zoom out";

/// "2×", "1.5×".
pub fn level_label(level: f64) -> String {
    let rounded = (level * 10.0).round() / 10.0;
    if rounded.fract() == 0.0 {
        format!("{}×", rounded as i64)
    } else {
        format!("{rounded}×")
    }
}

/// The status bar chip while zoomed: "Zoom 2×".
pub fn chip_label(level: f64) -> String {
    format!("{TOGGLE_LABEL} {}", level_label(level))
}

/// The toggle's tooltip: why it can't run, or what a press does.
pub fn tooltip_words(status: Option<&FocusZoomStatus>) -> String {
    match status {
        Some(status) if !status.available => status
            .unavailable_reason
            .clone()
            .unwrap_or_else(|| format!("{NAME} isn't available right now.")),
        Some(status) if status.on => format!("Zoom out ({})", level_label(status.level)),
        Some(status) => format!("Zoom in {} on the pointer", level_label(status.level)),
        None => "Zoom in on the pointer".to_string(),
    }
}

/// The level and follow kept with the Studio's settings.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FocusZoomPrefs {
    pub level: f64,
    pub follow: FocusZoomFollow,
}

impl Default for FocusZoomPrefs {
    fn default() -> Self {
        Self {
            level: DEFAULT_LEVEL,
            follow: FocusZoomFollow::Calm,
        }
    }
}

impl FocusZoomPrefs {
    /// From `settings.focusZoom`; a level the control never offers is the
    /// default.
    pub fn from_studio(studio: &StudioSettings) -> Self {
        let field = studio.get(SETTINGS_FIELD);
        let level = field
            .and_then(|field| field.get("level"))
            .and_then(Value::as_f64)
            .filter(|level| LEVELS.iter().any(|offered| (offered - level).abs() < 1e-9))
            .unwrap_or(DEFAULT_LEVEL);
        let follow = field
            .and_then(|field| field.get("follow"))
            .and_then(|follow| serde_json::from_value(follow.clone()).ok())
            .unwrap_or_default();
        Self { level, follow }
    }

    /// Written into the Studio's settings.
    pub fn write(self, studio: &mut StudioSettings) {
        let mut field = studio
            .get(SETTINGS_FIELD)
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_else(Map::new);
        field.insert("level".into(), json!(self.level));
        field.insert("follow".into(), json!(self.follow));
        studio.set(SETTINGS_FIELD, Value::Object(field));
    }

    /// The request with these prefs on it.
    pub fn params(self, mut params: Map<String, Value>) -> Value {
        params.insert("level".into(), json!(self.level));
        params.insert("follow".into(), json!(self.follow));
        Value::Object(params)
    }
}

/// A backend answer or event as the status, if it is one.
pub fn parse_status(value: &Value) -> Option<FocusZoomStatus> {
    serde_json::from_value(value.clone()).ok()
}

impl<B: StudioBackend> Studio<B> {
    fn focus_zoom_prefs(&self) -> FocusZoomPrefs {
        FocusZoomPrefs::from_studio(&self.snapshot().settings.studio)
    }

    async fn send_focus_zoom(
        &self,
        params: Map<String, Value>,
    ) -> Result<FocusZoomStatus, RpcError> {
        let params = self.focus_zoom_prefs().params(params);
        let answer = self.backend().scene_request(SET_METHOD, params).await?;
        parse_status(&answer).ok_or_else(|| {
            RpcError::new(
                SET_METHOD,
                "invalid-response",
                "Focus zoom answered no status.",
            )
        })
    }

    /// The key and ⌘K: zoom in, or out when zoomed.
    pub async fn toggle_focus_zoom(&self) -> Result<FocusZoomStatus, RpcError> {
        let mut params = Map::new();
        params.insert("toggle".into(), json!(true));
        self.send_focus_zoom(params).await
    }

    /// The Studio's toggle and ⌘K's rows.
    pub async fn set_focus_zoom(&self, on: bool) -> Result<FocusZoomStatus, RpcError> {
        let mut params = Map::new();
        params.insert("on".into(), json!(on));
        self.send_focus_zoom(params).await
    }

    /// The popover: keep `prefs` and hand them to the backend, zoomed or not.
    pub async fn set_focus_zoom_prefs(
        &self,
        prefs: FocusZoomPrefs,
    ) -> Result<FocusZoomStatus, RpcError> {
        self.update_studio_settings(|settings| prefs.write(settings))
            .await?;
        self.send_focus_zoom(Map::new()).await
    }

    /// What the backend holds now (at start and after a reconnect).
    pub async fn focus_zoom_status(&self) -> Result<FocusZoomStatus, RpcError> {
        let answer = self
            .backend()
            .scene_request(GET_METHOD, Value::Null)
            .await?;
        parse_status(&answer).ok_or_else(|| {
            RpcError::new(
                GET_METHOD,
                "invalid-response",
                "Focus zoom answered no status.",
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn levels_read_as_the_control_writes_them() {
        assert_eq!(level_label(2.0), "2×");
        assert_eq!(level_label(1.5), "1.5×");
        assert_eq!(level_label(3.0), "3×");
        assert_eq!(chip_label(2.0), "Zoom 2×");
    }

    #[test]
    fn prefs_round_trip_through_the_studio_settings() {
        let mut studio = StudioSettings::default();
        assert_eq!(
            FocusZoomPrefs::from_studio(&studio),
            FocusZoomPrefs::default()
        );
        let prefs = FocusZoomPrefs {
            level: 3.0,
            follow: FocusZoomFollow::Tight,
        };
        prefs.write(&mut studio);
        assert_eq!(FocusZoomPrefs::from_studio(&studio), prefs);
        assert_eq!(
            studio.get(SETTINGS_FIELD),
            Some(&json!({ "level": 3.0, "follow": "tight" }))
        );
    }

    #[test]
    fn a_level_the_control_never_offers_is_the_default() {
        let mut studio = StudioSettings::default();
        studio.set(SETTINGS_FIELD, json!({ "level": 9, "follow": "jumpy" }));
        assert_eq!(
            FocusZoomPrefs::from_studio(&studio),
            FocusZoomPrefs::default()
        );
    }

    #[test]
    fn every_request_carries_the_prefs() {
        let mut params = Map::new();
        params.insert("toggle".into(), json!(true));
        assert_eq!(
            FocusZoomPrefs::default().params(params),
            json!({ "toggle": true, "level": 2.0, "follow": "calm" })
        );
    }

    #[test]
    fn the_tooltip_says_why_it_cannot_run() {
        let unavailable = FocusZoomStatus {
            on: false,
            level: 2.0,
            follow: FocusZoomFollow::Calm,
            available: false,
            unavailable_reason: Some("Focus zoom needs a screen or window in the scene.".into()),
        };
        assert_eq!(
            tooltip_words(Some(&unavailable)),
            "Focus zoom needs a screen or window in the scene."
        );
        let on = FocusZoomStatus {
            on: true,
            available: true,
            unavailable_reason: None,
            ..unavailable.clone()
        };
        assert_eq!(tooltip_words(Some(&on)), "Zoom out (2×)");
        let off = FocusZoomStatus { on: false, ..on };
        assert_eq!(tooltip_words(Some(&off)), "Zoom in 2× on the pointer");
    }

    #[test]
    fn the_backend_status_parses() {
        let status = parse_status(&json!({
            "on": true,
            "level": 1.5,
            "follow": "tight",
            "available": true
        }))
        .expect("status");
        assert!(status.on);
        assert_eq!(status.follow, FocusZoomFollow::Tight);
        assert_eq!(parse_status(&json!({ "nope": 1 })), None);
    }
}
