//! Point's app side (plan 274 S1/S2): the requests, the settings kept with
//! the Studio's (`settings.point`: on, the look, the hold, what to listen
//! for), and the words the Studio's control, the status bar chip, ⌘K and
//! Settings → Shortcuts show (D1: "Point", "Point here", "Pointing").
//!
//! The backend owns the state: every change goes out as `point.changed`
//! (its own too: a mark coming and going, Hide screen, the listening), so the
//! app shows what the backend holds, never what it asked for.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use serde_json::{Map, Value, json};
use tokio::sync::Notify;
use videorc_protocol::{ModelRow, ModelStatus};
pub use videorc_protocol::{PointHearing, PointLook, PointStatus};

use super::settings::StudioSettings;
use super::{Studio, StudioBackend, models};
use crate::client::RpcError;

pub const MARK_METHOD: &str = "point.mark";
pub const GET_METHOD: &str = "point.get";
pub const SET_METHOD: &str = "point.set";
pub const CLEAR_METHOD: &str = "point.clear";
/// How long after a failed hand-over the next one goes out.
pub const HAND_OVER_RETRY: Duration = Duration::from_secs(1);
/// The backend's event for every change.
pub const CHANGED_EVENT: &str = "point.changed";
/// A spoken name with no single clear match (plan 274 S4); its payload is
/// `{ "words": "Save" }`, with `"outOfTime": true` when the screen could not
/// be read in time. Shown privately, never on stream.
pub const NOT_FOUND_EVENT: &str = "point.notFound";
/// The Studio settings' field.
pub const SETTINGS_FIELD: &str = "point";

/// The feature's name, as the UI and the glossary write it (plan 274 D1).
pub const NAME: &str = "Point";
/// The Studio control's toggle.
pub const TOGGLE_LABEL: &str = "Point";
/// The key's name in Settings → Shortcuts and ⌘K.
pub const KEY_LABEL: &str = "Point here";
/// The status bar chip while a mark is up.
pub const CHIP_LABEL: &str = "Pointing";
pub const SETTINGS_LABEL: &str = "Point settings";
pub const LOOK_LABEL: &str = "Look";
pub const HOLD_LABEL: &str = "Hold";
pub const LISTEN_LABEL: &str = "Listen for";
pub const SAY_LABEL: &str = "What you can say";
/// ⌘K's rows.
pub const PALETTE_ON: &str = "Turn Point on";
pub const PALETTE_OFF: &str = "Turn Point off";
/// The chip's button that removes the mark at once.
pub const CLEAR_LABEL: &str = "Clear";

/// The holds the control offers (2, 3, 5 s), and the default.
pub const HOLDS_MS: [u32; 3] = [2_000, 3_000, 5_000];
pub const DEFAULT_HOLD_MS: u32 = 3_000;

/// The phrases the popover lists, in the order a streamer tries them. A
/// plain pointing phrase marks in the chosen Look; a look word always draws
/// its own look (D3).
pub const SAY_EXAMPLES: [(&str, &str); 9] = [
    (
        "\u{201c}Look at this\u{201d}",
        "Marks where your pointer is, in your Look.",
    ),
    ("\u{201c}Right here\u{201d}", "The same, in other words."),
    ("\u{201c}Check this out\u{201d}", "The same again."),
    ("\u{201c}Circle this\u{201d}", "Always a circle."),
    (
        "\u{201c}Highlight this\u{201d}",
        "Dims everything around it.",
    ),
    (
        "\u{201c}Zoom in on this\u{201d}",
        "Zooms in on it, then back out.",
    ),
    (
        "\u{201c}The Save button\u{201d}",
        "Marks the one place on screen it names, with names on.",
    ),
    (
        "\u{201c}The error at the bottom\u{201d}",
        "A place word narrows it down.",
    ),
    ("\u{201c}Never mind\u{201d}", "Takes the mark away."),
];

/// The looks, in the popover's order (plan 274 S3 brought Highlight and
/// Zoom).
pub const LOOKS: [PointLook; 3] = [PointLook::Circle, PointLook::Highlight, PointLook::Zoom];

/// What a look does to the spot, for the toggle's tooltip.
fn look_verb(look: PointLook) -> &'static str {
    match look {
        PointLook::Circle => "circle",
        PointLook::Highlight => "highlight",
        PointLook::Zoom => "zoom in on",
    }
}

/// The look's label.
pub fn look_label(look: PointLook) -> &'static str {
    match look {
        PointLook::Circle => "Circle",
        PointLook::Highlight => "Highlight",
        PointLook::Zoom => "Zoom",
    }
}

/// "2 s", "3 s", "5 s".
pub fn hold_label(hold_ms: u32) -> String {
    let seconds = f64::from(hold_ms) / 1000.0;
    if seconds.fract() == 0.0 {
        format!("{} s", seconds as u32)
    } else {
        format!("{seconds:.1} s")
    }
}

/// What Point listens for. Names ("the Save button", plan 274 S4) are
/// offered where the computer reads the screen ([`names_available`]).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum PointListen {
    #[default]
    Pointing,
    PointingAndNames,
}

impl PointListen {
    pub fn value(self) -> &'static str {
        match self {
            PointListen::Pointing => "pointing",
            PointListen::PointingAndNames => "pointing-and-names",
        }
    }

    pub fn from_value(value: &str) -> Option<Self> {
        match value {
            "pointing" => Some(PointListen::Pointing),
            "pointing-and-names" => Some(PointListen::PointingAndNames),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            PointListen::Pointing => "Pointing phrases only",
            PointListen::PointingAndNames => "Pointing and names",
        }
    }
}

/// The model Linux reads names with (plan 274 S5, plan 278 F3b's store). The
/// store lists it on no other system.
pub const NAMES_MODEL: &str = "point-ocr";
pub const DOWNLOAD: &str = "Download";

/// The line under "Pointing and names" while its model isn't ready.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NamesModelLine {
    pub words: String,
    /// The button that starts the download (again).
    pub action: Option<&'static str>,
}

pub fn names_model_line(listen: PointListen, model: Option<&ModelRow>) -> Option<NamesModelLine> {
    let model = model.filter(|_| listen == PointListen::PointingAndNames)?;
    let (words, action) = match model.status {
        ModelStatus::Ready => return None,
        ModelStatus::Missing => (models::needs_download(model), Some(DOWNLOAD)),
        ModelStatus::Downloading { pct } => (
            format!("Downloading what finds names on screen: {pct}%"),
            None,
        ),
        ModelStatus::Failed { reason } => (
            models::failure(reason).to_string(),
            Some(models::copy::TRY_AGAIN),
        ),
    };
    Some(NamesModelLine { words, action })
}

/// What choosing names starts first, for its tooltip.
pub fn names_download(model: Option<&ModelRow>) -> Option<String> {
    model
        .filter(|model| model.status == ModelStatus::Missing)
        .map(models::needs_download)
}

/// Why "Pointing and names" can't be chosen on this computer.
pub const NAMES_LATER_LINE: &str =
    "Naming things on screen comes to this computer in a later update.";

/// Point's settings kept with the Studio's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PointPrefs {
    pub enabled: bool,
    pub look: PointLook,
    pub hold_ms: u32,
    pub listen: PointListen,
}

impl Default for PointPrefs {
    fn default() -> Self {
        Self {
            enabled: false,
            // D3: Circle unless the streamer chooses another look.
            look: PointLook::Circle,
            hold_ms: DEFAULT_HOLD_MS,
            listen: PointListen::Pointing,
        }
    }
}

impl PointPrefs {
    /// From `settings.point`; a value the control never offers is the
    /// default.
    pub fn from_studio(studio: &StudioSettings) -> Self {
        let field = studio.get(SETTINGS_FIELD);
        let read = |key: &str| field.and_then(|field| field.get(key));
        let defaults = Self::default();
        Self {
            enabled: read("enabled")
                .and_then(Value::as_bool)
                .unwrap_or(defaults.enabled),
            look: read("look")
                .and_then(|look| serde_json::from_value(look.clone()).ok())
                .unwrap_or(defaults.look),
            hold_ms: read("holdMs")
                .and_then(Value::as_u64)
                .and_then(|hold| u32::try_from(hold).ok())
                .filter(|hold| HOLDS_MS.contains(hold))
                .unwrap_or(defaults.hold_ms),
            listen: read("listen")
                .and_then(Value::as_str)
                .and_then(PointListen::from_value)
                .unwrap_or(defaults.listen),
        }
    }

    /// Written into the Studio's settings (unknown keys kept).
    pub fn write(self, studio: &mut StudioSettings) {
        let mut field = studio
            .get(SETTINGS_FIELD)
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_else(Map::new);
        field.insert("enabled".into(), json!(self.enabled));
        field.insert("look".into(), json!(self.look));
        field.insert("holdMs".into(), json!(self.hold_ms));
        field.insert("listen".into(), json!(self.listen.value()));
        studio.set(SETTINGS_FIELD, Value::Object(field));
    }

    /// Whether names ("the Save button") are listened for.
    pub fn wants_names(self) -> bool {
        self.enabled && self.listen == PointListen::PointingAndNames
    }

    /// `point.set` with these prefs, the cloud AI consent the app holds and
    /// the system's Reduce Motion (a Zoom mark cuts instead of easing).
    pub fn params(self, consent: bool, reduce_motion: bool) -> Value {
        json!({
            "enabled": self.enabled,
            "look": self.look,
            "holdMs": self.hold_ms,
            "consent": consent,
            "listen": self.listen.value(),
            "reduceMotion": reduce_motion,
        })
    }
}

/// The system's Reduce Motion, as the app last read it (macOS; off where the
/// app can't read it). The app owns reading it; every `point.set` carries it.
static REDUCE_MOTION: AtomicBool = AtomicBool::new(false);

/// Keep the system's Reduce Motion; true when it changed, so the caller
/// syncs Point.
pub fn set_reduce_motion(on: bool) -> bool {
    REDUCE_MOTION.swap(on, Ordering::Relaxed) != on
}

pub fn reduce_motion() -> bool {
    REDUCE_MOTION.load(Ordering::Relaxed)
}

/// The honest line under the toggle: why a mark can't show, why saying it
/// can't work, or that it listens. `wayland`: a Linux Wayland session, which
/// never shares the pointer (plan 274 §2).
pub fn status_lines(status: Option<&PointStatus>, wayland: bool) -> Vec<String> {
    let Some(status) = status else {
        return Vec::new();
    };
    let mut lines = Vec::new();
    if let Some(reason) = status
        .unavailable_reason
        .as_ref()
        .filter(|_| !status.available)
    {
        let words = if wayland && reason == PLATFORM_REASON {
            WAYLAND_LINE
        } else {
            reason
        };
        let names = if status.names_available
            && (words == WAYLAND_LINE || reason == SHARED_WINDOW_REASON)
        {
            NAMES_WORK
        } else {
            ""
        };
        lines.push(format!("{words}{names}"));
    }
    if status.enabled
        && let Some(line) = hearing_line(&status.hearing)
    {
        lines.push(line);
    }
    lines
}

/// The backend's reason when it can't read the pointer here.
pub const PLATFORM_REASON: &str =
    "Point here needs the pointer, and Videorc can't read it on this computer yet.";
/// The backend's reason over a window shared through Linux's portal, which
/// never says where the window is.
pub const SHARED_WINDOW_REASON: &str =
    "Point can't find the pointer over a shared window here. Share the screen to point.";
/// Plan 274 §2: Wayland's honest line.
pub const WAYLAND_LINE: &str = "Wayland doesn't share where the pointer is, so \u{201c}look at this\u{201d} can't find it here.";
/// Added to both where names work (Neon review, #3279: not before): they
/// need no pointer.
const NAMES_WORK: &str = " Naming things works.";
/// Saying it is Premium while it goes through Sidekick's listening (D5).
pub const PREMIUM_LINE: &str = "Saying \u{201c}look at this\u{201d} is part of Videorc Premium. The Point here key works without it.";
pub const VIEW_PREMIUM: &str = "View Premium";
/// The fast stream, which counts as live captions do. With captions on too it
/// is the same stream, counted once.
pub const LISTENING_LINE: &str = "Listening. This uses your captions minutes.";
pub const STARTING_LINE: &str = "Getting ready to listen\u{2026}";
/// The fast stream isn't there right now: Point listens in pieces.
pub const MARKS_LATER_LINE: &str = "Listening. Marks come a few seconds later for now.";
pub const MINUTES_USED_LINE: &str =
    "Listening. This month's captions minutes are used up, so marks come a few seconds later.";

/// What saying it can do now, in words; `None` while it just works quietly.
pub fn hearing_line(hearing: &PointHearing) -> Option<String> {
    if hearing.on {
        let line = match hearing.reason_code.as_deref() {
            None => LISTENING_LINE,
            Some("starting") => STARTING_LINE,
            Some("captions-minutes-used") => MINUTES_USED_LINE,
            // A later backend's reason still never reads as plain listening.
            Some(_) => MARKS_LATER_LINE,
        };
        return Some(line.to_string());
    }
    let line = match hearing.reason_code.as_deref() {
        None => return None,
        Some("premium-required") => PREMIUM_LINE,
        Some("consent-required") => {
            "Saying \u{201c}look at this\u{201d} needs Sidekick's listening: turn on cloud AI in Settings. The Point here key works without it."
        }
        Some("signed-out") => {
            "Sign in to say \u{201c}look at this\u{201d}. The Point here key works without it."
        }
        Some("no-capture") => "Point listens once you record or go live.",
        Some("no-microphone") => "Choose a microphone so Point can hear you.",
        Some("talk-show") => "Point can't hear you during a talk show.",
        Some("listen-monthly-quota-exhausted") => {
            "Point can't hear you for now: this month's listening minutes are used up. The Point here key still works."
        }
        Some("service-unavailable") => {
            "Point can't hear you right now: Videorc AI is unavailable. The Point here key still works."
        }
        Some(code) if code.starts_with("audio-path") => {
            "Point can't hear your microphone. Choose it again in Sources."
        }
        Some(_) => {
            return Some(hearing.message.clone().unwrap_or_else(|| {
                "Saying it isn't available right now. The Point here key still works.".to_string()
            }));
        }
    };
    Some(line.to_string())
}

/// Whether this computer reads the words on screen, so "Pointing and
/// names" can be chosen (plan 274 S4: the backend says so).
pub fn names_available(status: Option<&PointStatus>) -> bool {
    status.is_some_and(|status| status.names_available)
}

/// Whether the line asks for Premium (the popover adds "View Premium").
pub fn needs_premium(status: Option<&PointStatus>) -> bool {
    status.is_some_and(|status| {
        status.enabled && status.hearing.reason_code.as_deref() == Some("premium-required")
    })
}

/// The toggle's tooltip.
pub fn tooltip_words(prefs: PointPrefs) -> String {
    if prefs.enabled {
        "Turn Point off".to_string()
    } else {
        format!(
            "Turn Point on: say \u{201c}look at this\u{201d} to {} what your pointer is on",
            look_verb(prefs.look)
        )
    }
}

/// The private line under the Preview when a spoken name matched nothing
/// clear (S4): "Didn't find ‘Save’". Never on stream.
pub fn not_found_line(words: &str) -> String {
    format!("Didn\u{2019}t find \u{2018}{}\u{2019}", words.trim())
}

/// The private line when the screen has more text than Point can read in
/// time.
pub const OUT_OF_TIME_LINE: &str = "Too much text to read in time.";
/// The same, where naming a part of the screen would help.
pub const SAY_WHERE_LINE: &str =
    "Too much text to read in time. Say where, like \u{201c}at the top\u{201d}.";

/// Why a spoken name marked nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Missed {
    NotFound(String),
    OutOfTime { say_where: bool },
}

impl Missed {
    /// What the creator reads, privately.
    pub fn line(&self) -> String {
        match self {
            Missed::NotFound(words) => not_found_line(words),
            Missed::OutOfTime { say_where: true } => SAY_WHERE_LINE.to_string(),
            Missed::OutOfTime { say_where: false } => OUT_OF_TIME_LINE.to_string(),
        }
    }

    /// How long the line stays: longer when there is more to read.
    pub fn seconds(&self) -> u64 {
        match self {
            Missed::NotFound(_) => 3,
            Missed::OutOfTime { .. } => 6,
        }
    }
}

/// Whether `status` takes the private line away before its time (Neon
/// review, #3311): a mark came, no mark could show any more, or the backend
/// is gone. Where only the pointer is missing names still mark.
pub fn ends_missed(status: Option<&PointStatus>) -> bool {
    status.is_none_or(|status| {
        let names_can_mark = status.available
            || matches!(
                status.unavailable_reason.as_deref(),
                Some(PLATFORM_REASON | SHARED_WINDOW_REASON)
            );
        status.marking || !names_can_mark
    })
}

/// A backend answer or event as the status, if it is one.
pub fn parse_status(value: &Value) -> Option<PointStatus> {
    serde_json::from_value(value.clone()).ok()
}

/// What a `point.notFound` payload says.
pub fn parse_missed(value: &Value) -> Option<Missed> {
    let is = |field: &str| value.get(field).and_then(Value::as_bool) == Some(true);
    if is("outOfTime") {
        return Some(Missed::OutOfTime {
            say_where: is("sayWhere"),
        });
    }
    value
        .get("words")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|words| !words.is_empty())
        .map(|words| Missed::NotFound(words.to_string()))
}

impl<B: StudioBackend> Studio<B> {
    pub fn point_prefs(&self) -> PointPrefs {
        PointPrefs::from_studio(&self.snapshot().settings.studio)
    }

    fn point_consent(&self) -> bool {
        self.read_ui_settings(super::families::ai_consent)
    }

    async fn send_point(
        &self,
        method: &'static str,
        params: Value,
    ) -> Result<PointStatus, RpcError> {
        let answer = self.backend().scene_request(method, params).await?;
        parse_status(&answer)
            .ok_or_else(|| RpcError::new(method, "invalid-response", "Point answered no status."))
    }

    /// Hand the backend what the Studio keeps (once the saved settings are
    /// in, after a reconnect, when the cloud AI consent changes, and after
    /// a sign-in or a plan change). Before the settings are in, the prefs
    /// are only defaults, so it only asks (Neon review, #3279): the
    /// hydration that follows syncs.
    pub async fn sync_point(&self) -> Result<PointStatus, RpcError> {
        if !self.watch().borrow().settings.hydrated {
            return self.point_status().await;
        }
        let params = self
            .point_prefs()
            .params(self.point_consent(), reduce_motion());
        self.send_point(SET_METHOD, params).await
    }

    /// The popover and the toggle: keep `prefs` now, before the next click
    /// can, and ask for them to be handed over ([`Self::hand_over_point`]
    /// waits on `hand_over`). Every click asks itself: whoever follows the
    /// snapshot may never see an On that an Off took back, while the
    /// hand-over read it and sent it. The caller saves them
    /// ([`Self::flush_settings`]), and a save that is slow or fails never
    /// keeps the backend listening.
    pub fn keep_point_prefs(&self, prefs: PointPrefs, hand_over: &Notify) -> Result<(), RpcError> {
        let kept = self.keep_studio_settings(|settings| prefs.write(settings));
        // After it is kept, so whoever this wakes reads it.
        hand_over.notify_one();
        kept
    }

    /// Whether the backend has Point on or off as the switch was left. An
    /// older request can land after a newer one; then the settings are
    /// handed over again. Before the settings are in there is nothing to
    /// hold it to.
    pub fn point_is_as_left(&self, status: &PointStatus) -> bool {
        let snapshots = self.watch();
        let snapshot = snapshots.borrow();
        let settings = &snapshot.settings;
        !settings.hydrated || status.enabled == PointPrefs::from_studio(&settings.studio).enabled
    }

    /// [`Self::sync_point`] until the backend has the settings. One failed
    /// "off" used to be the last one: the button read off while the
    /// microphone went on to the service, in the next recording too.
    /// `changed` cuts the wait short; each try reads the newest settings.
    /// Without a backend it only waits for `changed`: a connection is one.
    /// A backend that answers with Point the other way round doesn't have
    /// them either.
    pub async fn hand_over_point(&self, changed: &Notify) -> PointStatus {
        let mut said = false;
        loop {
            if !self.is_connected() {
                changed.notified().await;
                continue;
            }
            let asked = self.point_prefs().enabled;
            match self.sync_point().await {
                Ok(status) if self.point_is_as_left(&status) => return status,
                // Clicked since: the newest settings go out at once.
                Ok(_) if self.point_prefs().enabled != asked => continue,
                // It took them and does something else. Its own word on that
                // is a `changed` too, so the pause here never gives way.
                Ok(_) => {
                    tokio::time::sleep(HAND_OVER_RETRY).await;
                    continue;
                }
                Err(_) if !self.is_connected() => continue,
                Err(error) if !said => {
                    said = true;
                    self.config.logger.warn(format!(
                        "Point: the backend didn't take its settings, trying again until it does: {error}"
                    ));
                }
                Err(_) => {}
            }
            let _ = tokio::time::timeout(HAND_OVER_RETRY, changed.notified()).await;
        }
    }

    /// The Point here key: a mark at the pointer now. Free (D5): it needs
    /// no Premium. The backend refuses, with the reason, while a mark can't
    /// show (Hide screen, a takeover, no screen in the scene).
    pub async fn point_here(&self) -> Result<PointStatus, RpcError> {
        self.send_point(MARK_METHOD, Value::Null).await
    }

    /// The chip's Clear: remove the mark now.
    pub async fn clear_point(&self) -> Result<PointStatus, RpcError> {
        self.send_point(CLEAR_METHOD, Value::Null).await
    }

    /// What the backend holds now.
    pub async fn point_status(&self) -> Result<PointStatus, RpcError> {
        self.send_point(GET_METHOD, Value::Null).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use videorc_protocol::ModelFailure;

    fn status(json: Value) -> PointStatus {
        parse_status(&json).expect("status")
    }

    fn ready(hearing: Value) -> PointStatus {
        status(json!({
            "enabled": true,
            "look": "circle",
            "holdMs": 3000,
            "reduceMotion": false,
            "available": true,
            "marking": false,
            "hearing": hearing,
        }))
    }

    #[test]
    fn the_d1_words() {
        assert_eq!(NAME, "Point");
        assert_eq!(TOGGLE_LABEL, "Point");
        assert_eq!(KEY_LABEL, "Point here");
        assert_eq!(CHIP_LABEL, "Pointing");
        assert_eq!(
            crate::desktop::global_shortcuts::global_shortcut_label(
                crate::desktop::global_shortcuts::POINT_HERE
            ),
            KEY_LABEL
        );
    }

    #[test]
    fn the_look_defaults_to_circle() {
        assert_eq!(PointPrefs::default().look, PointLook::Circle);
        assert_eq!(
            PointPrefs::from_studio(&StudioSettings::default()),
            PointPrefs::default()
        );
        assert_eq!(look_label(PointLook::Circle), "Circle");
        assert_eq!(look_label(PointLook::Highlight), "Highlight");
        assert_eq!(look_label(PointLook::Zoom), "Zoom");
    }

    #[test]
    fn prefs_round_trip_through_the_studio_settings() {
        let mut studio = StudioSettings::default();
        let prefs = PointPrefs {
            enabled: true,
            look: PointLook::Highlight,
            hold_ms: 5_000,
            listen: PointListen::PointingAndNames,
        };
        prefs.write(&mut studio);
        assert_eq!(PointPrefs::from_studio(&studio), prefs);
        assert_eq!(
            studio.get(SETTINGS_FIELD),
            Some(&json!({
                "enabled": true,
                "look": "highlight",
                "holdMs": 5000,
                "listen": "pointing-and-names",
            }))
        );
        // A hold the control never offers is the default.
        studio.set(SETTINGS_FIELD, json!({ "holdMs": 4000, "look": "sparkle" }));
        let read = PointPrefs::from_studio(&studio);
        assert_eq!(read.hold_ms, DEFAULT_HOLD_MS);
        assert_eq!(read.look, PointLook::Circle);
    }

    #[test]
    fn the_request_carries_the_prefs_and_the_consent() {
        let params = PointPrefs {
            enabled: true,
            ..PointPrefs::default()
        }
        .params(true, true);
        assert_eq!(
            params,
            json!({
                "enabled": true,
                "look": "circle",
                "holdMs": 3000,
                "consent": true,
                "listen": "pointing",
                "reduceMotion": true,
            })
        );
        // The backend takes it as it is.
        let parsed: videorc_protocol::PointSetParams = serde_json::from_value(params).unwrap();
        assert_eq!(parsed.enabled, Some(true));
        assert_eq!(parsed.reduce_motion, Some(true));
        // Plan 274 S4: names travel in the backend's own words.
        let names = PointPrefs {
            listen: PointListen::PointingAndNames,
            ..PointPrefs::default()
        }
        .params(false, false);
        let parsed: videorc_protocol::PointSetParams = serde_json::from_value(names).unwrap();
        assert_eq!(
            parsed.listen,
            Some(videorc_protocol::PointListen::PointingAndNames)
        );
    }

    /// Plan 274 S4: names are offered only where the backend says it reads
    /// the screen; an older backend that doesn't say offers none.
    #[test]
    fn names_are_offered_where_the_screen_is_read() {
        assert!(!names_available(None));
        assert!(!names_available(Some(&ready(json!({ "on": true })))));
        let mut status = ready(json!({ "on": true }));
        status.names_available = true;
        assert!(names_available(Some(&status)));
    }

    #[test]
    fn holds_read_as_the_control_writes_them() {
        let labels: Vec<String> = HOLDS_MS.iter().map(|hold| hold_label(*hold)).collect();
        assert_eq!(labels, ["2 s", "3 s", "5 s"]);
    }

    /// W97: Point said "Listening" while nothing it heard could mark. Now
    /// each way of listening has its own words, and off never reads as on.
    #[test]
    fn listening_says_which_way_and_never_more_than_is_true() {
        let line = |hearing: Value| status_lines(Some(&ready(hearing)), false).join(" ");
        assert_eq!(line(json!({ "on": true })), LISTENING_LINE);
        assert!(LISTENING_LINE.contains("captions minutes"));
        assert_eq!(
            line(json!({ "on": true, "reasonCode": "starting" })),
            STARTING_LINE
        );
        for code in ["marks-later", "something-new"] {
            assert_eq!(
                line(json!({ "on": true, "reasonCode": code })),
                MARKS_LATER_LINE
            );
        }
        let used = line(json!({ "on": true, "reasonCode": "captions-minutes-used" }));
        assert!(used.contains("used up") && used.contains("later"));
        for code in [
            "no-capture",
            "talk-show",
            "listen-monthly-quota-exhausted",
            "service-unavailable",
            "audio-path-disconnected",
        ] {
            let off =
                line(json!({ "on": false, "reasonCode": code, "message": "Sidekick can't." }));
            assert!(!off.starts_with("Listening"), "{code}: {off}");
            assert!(!off.contains("Sidekick"), "{code}: {off}");
        }
    }

    #[test]
    fn the_honest_lines() {
        // Premium: the Premium sentence, and the key still works.
        let premium = ready(json!({ "on": false, "reasonCode": "premium-required" }));
        let lines = status_lines(Some(&premium), false);
        assert_eq!(lines, [PREMIUM_LINE]);
        assert!(lines[0].contains("is part of Videorc Premium"));
        assert!(lines[0].contains("Point here key works"));
        assert!(needs_premium(Some(&premium)));
        // Sidekick's listening needs cloud AI.
        let consent = ready(json!({ "on": false, "reasonCode": "consent-required" }));
        assert!(status_lines(Some(&consent), false)[0].contains("Sidekick's listening"));
        // A scene with no screen: the backend's reason, word for word.
        let mut no_screen = ready(json!({ "on": true }));
        no_screen.available = false;
        no_screen.unavailable_reason = Some("Point needs a screen or window in the scene.".into());
        assert_eq!(
            status_lines(Some(&no_screen), false),
            [
                "Point needs a screen or window in the scene.".to_string(),
                LISTENING_LINE.to_string()
            ]
        );
        // Wayland names why the pointer can't be read.
        let mut wayland = ready(json!({ "on": false }));
        wayland.available = false;
        wayland.unavailable_reason = Some(PLATFORM_REASON.into());
        assert_eq!(status_lines(Some(&wayland), true), [WAYLAND_LINE]);
        assert_eq!(status_lines(Some(&wayland), false), [PLATFORM_REASON]);
        wayland.names_available = true;
        assert_eq!(
            status_lines(Some(&wayland), true),
            [
                "Wayland doesn't share where the pointer is, so \u{201c}look at this\u{201d} can't find it here. Naming things works."
            ]
        );
        // A window shared on Linux: where to point instead, on any session.
        let mut window = ready(json!({ "on": false }));
        window.available = false;
        window.unavailable_reason = Some(SHARED_WINDOW_REASON.into());
        assert_eq!(status_lines(Some(&window), false), [SHARED_WINDOW_REASON]);
        window.names_available = true;
        assert_eq!(
            status_lines(Some(&window), false),
            [
                "Point can't find the pointer over a shared window here. Share the screen to point. Naming things works."
            ]
        );
        // Point off: no line about hearing.
        let mut off = premium.clone();
        off.enabled = false;
        assert!(status_lines(Some(&off), false).is_empty());
        assert!(!needs_premium(Some(&off)));
        assert!(status_lines(None, false).is_empty());
    }

    #[test]
    fn names_say_what_their_model_needs() {
        let row = |status| ModelRow {
            id: NAMES_MODEL.to_string(),
            name: "Words on screen".to_string(),
            used_by: "Point".to_string(),
            bytes: 12_703_349,
            status,
        };
        let line = |status| names_model_line(PointListen::PointingAndNames, Some(&row(status)));
        let missing = line(ModelStatus::Missing).unwrap();
        assert_eq!(missing.words, "This needs a one-time download of 13 MB.");
        assert_eq!(missing.action, Some(DOWNLOAD));
        let running = line(ModelStatus::Downloading { pct: 42 }).unwrap();
        assert_eq!(running.words, "Downloading what finds names on screen: 42%");
        assert_eq!(running.action, None);
        let failed = line(ModelStatus::Failed {
            reason: ModelFailure::Offline,
        })
        .unwrap();
        assert_eq!(failed.action, Some("Try again"));
        assert_eq!(line(ModelStatus::Ready), None);
        // Nothing while names are off, or where no model is needed.
        let missing = row(ModelStatus::Missing);
        assert_eq!(
            names_model_line(PointListen::Pointing, Some(&missing)),
            None
        );
        assert_eq!(names_model_line(PointListen::PointingAndNames, None), None);
        // The tooltip only warns of a download that is still to come.
        assert!(names_download(Some(&missing)).is_some());
        assert_eq!(names_download(Some(&row(ModelStatus::Ready))), None);
    }

    #[test]
    fn the_lines_follow_the_copy_rules() {
        let mut every = vec![
            PREMIUM_LINE.to_string(),
            WAYLAND_LINE.to_string(),
            LISTENING_LINE.to_string(),
            STARTING_LINE.to_string(),
            MARKS_LATER_LINE.to_string(),
            MINUTES_USED_LINE.to_string(),
            NAMES_LATER_LINE.to_string(),
            not_found_line("Save"),
            OUT_OF_TIME_LINE.to_string(),
            SAY_WHERE_LINE.to_string(),
        ];
        for look in LOOKS {
            every.push(tooltip_words(PointPrefs {
                look,
                ..PointPrefs::default()
            }));
        }
        for code in [
            "consent-required",
            "signed-out",
            "no-capture",
            "no-microphone",
            "talk-show",
            "listen-monthly-quota-exhausted",
            "service-unavailable",
            "audio-path-stalled",
            "other",
        ] {
            every.extend(hearing_line(&PointHearing {
                on: false,
                reason_code: Some(code.into()),
                message: None,
            }));
        }
        for (phrase, what) in SAY_EXAMPLES {
            every.push(phrase.to_string());
            every.push(what.to_string());
        }
        for line in every {
            assert!(!line.contains('\u{2014}'), "no em dash: {line}");
            assert!(!line.contains("..."), "one-character ellipsis: {line}");
            for word in ["backend", "RPC", "entitlement", "compositor", "Buddy"] {
                assert!(!line.contains(word), "{word} in {line}");
            }
        }
    }

    #[test]
    fn didnt_find_quotes_the_spoken_words() {
        assert_eq!(
            not_found_line(" Save "),
            "Didn\u{2019}t find \u{2018}Save\u{2019}"
        );
        assert_eq!(
            parse_missed(&json!({ "words": "Deploy" })),
            Some(Missed::NotFound("Deploy".to_string()))
        );
        assert_eq!(parse_missed(&json!({ "words": "  " })), None);
        assert_eq!(parse_missed(&json!({})), None);
    }

    /// Neon review (#3311): after "say where", the mark that followed stood
    /// beside a line that said there was none.
    #[test]
    fn the_private_line_ends_with_a_mark_or_once_none_could_show() {
        let quiet = ready(json!({ "on": true, "message": "Listening." }));
        assert!(!ends_missed(Some(&quiet)));
        assert!(ends_missed(None), "the backend is gone");
        let marked = PointStatus {
            marking: true,
            ..quiet.clone()
        };
        assert!(ends_missed(Some(&marked)));
        let cannot = |reason: &str| PointStatus {
            available: false,
            unavailable_reason: Some(reason.to_string()),
            ..quiet.clone()
        };
        assert!(ends_missed(Some(&cannot(
            "Point is off while the screen is hidden."
        ))));
        // Wayland and a shared window: only the pointer is missing.
        assert!(!ends_missed(Some(&cannot(PLATFORM_REASON))));
        assert!(!ends_missed(Some(&cannot(SHARED_WINDOW_REASON))));

        let names = PointPrefs {
            enabled: true,
            listen: PointListen::PointingAndNames,
            ..PointPrefs::default()
        };
        assert!(names.wants_names());
        let off = PointPrefs {
            enabled: false,
            ..names
        };
        let pointing_only = PointPrefs {
            listen: PointListen::Pointing,
            ..names
        };
        assert!(!off.wants_names() && !pointing_only.wants_names());
    }

    #[test]
    fn out_of_time_says_so_and_asks_where_only_if_that_helps() {
        let line = |say_where: bool| {
            let payload = json!({ "words": "Save", "outOfTime": true, "sayWhere": say_where });
            parse_missed(&payload).expect("missed").line()
        };
        assert_eq!(line(true), SAY_WHERE_LINE);
        assert_eq!(line(false), OUT_OF_TIME_LINE);
    }

    #[test]
    fn a_status_reads_as_the_backend_writes_it() {
        let status = parse_status(&json!({
            "enabled": false,
            "look": "circle",
            "holdMs": 3000,
            "reduceMotion": false,
            "available": true,
            "marking": true,
            "hearing": { "on": false }
        }))
        .expect("status");
        assert!(status.marking && status.available);
        assert_eq!(status.look, PointLook::Circle);
        assert!(parse_status(&json!({ "on": true })).is_none());
    }

    #[test]
    fn listen_values_round_trip() {
        for listen in [PointListen::Pointing, PointListen::PointingAndNames] {
            assert_eq!(PointListen::from_value(listen.value()), Some(listen));
        }
        assert_eq!(PointListen::from_value("names"), None);
    }
}
