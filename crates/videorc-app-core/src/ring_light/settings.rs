//! The ring light's settings, kept on this device only (a display identity
//! means nothing on another computer) in `ui-local.json` under one key.
//!
//! `UiLocal` keeps string values only and drops anything else when it opens
//! the file, so the settings are one JSON-encoded string with a `version`
//! inside. Reading never fails: a value out of range is clamped, a value of
//! the wrong type or missing takes its default, and an unknown version (or
//! text that is not a JSON object) resets everything to the defaults. The
//! on state is never stored: the light always starts off (owner, Q3).

use serde_json::{Map, Value, json};

use super::color::{DEFAULT_KELVIN, MAX_KELVIN, MIN_KELVIN};
use super::displays::DisplayId;
use super::geometry::Edge;

/// The `UiLocal` key.
pub const UI_LOCAL_KEY: &str = "ringLight";

/// The settings' shape. A different number resets them.
pub const VERSION: u64 = 1;

pub const MIN_BRIGHTNESS: f32 = 0.10;
pub const MAX_BRIGHTNESS: f32 = 1.00;
pub const DEFAULT_BRIGHTNESS: f32 = 0.80;

/// The band's width as a share of the monitor's short side. The widest
/// band is a quarter of it on each lit edge, for the most light a screen
/// without extended range can give (owner, 12-15).
pub const MIN_WIDTH: f32 = 0.02;
pub const MAX_WIDTH: f32 = 0.25;
pub const DEFAULT_WIDTH: f32 = 0.06;

/// Which edges light up. Never empty: an empty set reads as all four.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Edges {
    pub top: bool,
    pub left: bool,
    pub right: bool,
    pub bottom: bool,
}

impl Edges {
    pub const ALL: Edges = Edges {
        top: true,
        left: true,
        right: true,
        bottom: true,
    };

    pub fn has(self, edge: Edge) -> bool {
        match edge {
            Edge::Top => self.top,
            Edge::Left => self.left,
            Edge::Right => self.right,
            Edge::Bottom => self.bottom,
        }
    }

    pub fn is_empty(self) -> bool {
        !(self.top || self.left || self.right || self.bottom)
    }

    /// These edges with `edge` on or off. Turning off the last edge is
    /// refused (the set is unchanged): a ring light with no edges is no
    /// light.
    pub fn with(self, edge: Edge, on: bool) -> Edges {
        let mut next = self;
        match edge {
            Edge::Top => next.top = on,
            Edge::Left => next.left = on,
            Edge::Right => next.right = on,
            Edge::Bottom => next.bottom = on,
        }
        if next.is_empty() { self } else { next }
    }

    /// The edges that are on, in the popover's order.
    pub fn list(self) -> Vec<Edge> {
        Edge::ALL
            .into_iter()
            .filter(|edge| self.has(*edge))
            .collect()
    }

    fn from_names(names: &[Value]) -> Edges {
        let named: Vec<Edge> = names
            .iter()
            .filter_map(Value::as_str)
            .filter_map(Edge::from_id)
            .collect();
        let edges = Edges {
            top: named.contains(&Edge::Top),
            left: named.contains(&Edge::Left),
            right: named.contains(&Edge::Right),
            bottom: named.contains(&Edge::Bottom),
        };
        if edges.is_empty() { Edges::ALL } else { edges }
    }
}

impl Default for Edges {
    fn default() -> Self {
        Edges::ALL
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct RingLightSettings {
    /// The screen the streamer picked, by identity. `None` follows the
    /// default rule ([`super::displays::target_display`]).
    pub display: Option<DisplayId>,
    /// 0.10 to 1.00.
    pub brightness: f32,
    /// 0.02 to 0.25 of the monitor's short side.
    pub width: f32,
    /// 2700 to 6500.
    pub warmth_kelvin: u32,
    pub edges: Edges,
    /// Turn on when a recording or a livestream starts (owner, Q6: offered,
    /// off by default).
    pub auto_on_session: bool,
}

impl Default for RingLightSettings {
    fn default() -> Self {
        Self {
            display: None,
            brightness: DEFAULT_BRIGHTNESS,
            width: DEFAULT_WIDTH,
            warmth_kelvin: DEFAULT_KELVIN,
            edges: Edges::ALL,
            auto_on_session: false,
        }
    }
}

fn clamp_unit(value: f64, min: f32, max: f32) -> f32 {
    (value as f32).clamp(min, max)
}

impl RingLightSettings {
    /// The settings in a stored string. Never fails (see the module).
    pub fn parse(text: &str) -> Self {
        let defaults = Self::default();
        let Ok(Value::Object(object)) = serde_json::from_str::<Value>(text) else {
            return defaults;
        };
        if object.get("version").and_then(Value::as_u64) != Some(VERSION) {
            return defaults;
        }
        Self::from_object(&object, defaults)
    }

    /// The settings stored under [`UI_LOCAL_KEY`], or the defaults.
    pub fn from_stored(stored: Option<&str>) -> Self {
        stored.map(Self::parse).unwrap_or_default()
    }

    fn from_object(object: &Map<String, Value>, defaults: Self) -> Self {
        let display = match object.get("display") {
            Some(Value::String(id)) if !id.trim().is_empty() => Some(DisplayId::new(id.trim())),
            _ => None,
        };
        let brightness = object
            .get("brightness")
            .and_then(Value::as_f64)
            .map(|value| clamp_unit(value, MIN_BRIGHTNESS, MAX_BRIGHTNESS))
            .unwrap_or(defaults.brightness);
        let width = object
            .get("width")
            .and_then(Value::as_f64)
            .map(|value| clamp_unit(value, MIN_WIDTH, MAX_WIDTH))
            .unwrap_or(defaults.width);
        let warmth_kelvin = object
            .get("warmthKelvin")
            .and_then(Value::as_f64)
            .map(|value| {
                value
                    .round()
                    .clamp(f64::from(MIN_KELVIN), f64::from(MAX_KELVIN)) as u32
            })
            .unwrap_or(defaults.warmth_kelvin);
        let edges = match object.get("edges") {
            Some(Value::Array(names)) => Edges::from_names(names),
            _ => defaults.edges,
        };
        let auto_on_session = object
            .get("autoOnSession")
            .and_then(Value::as_bool)
            .unwrap_or(defaults.auto_on_session);
        Self {
            display,
            brightness,
            width,
            warmth_kelvin,
            edges,
            auto_on_session,
        }
    }

    /// The string stored under [`UI_LOCAL_KEY`].
    pub fn to_stored(&self) -> String {
        let edges: Vec<&str> = self.edges.list().into_iter().map(Edge::id).collect();
        json!({
            "version": VERSION,
            "display": self.display.as_ref().map(DisplayId::as_str),
            "brightness": round_to(self.brightness, 100.0),
            "width": round_to(self.width, 1000.0),
            "warmthKelvin": self.warmth_kelvin,
            "edges": edges,
            "autoOnSession": self.auto_on_session,
        })
        .to_string()
    }

    /// These settings with every value inside its range (after a setter
    /// took a value straight from a slider).
    pub fn clamped(mut self) -> Self {
        // `NaN.clamp` is NaN: a value that is not a number takes its default.
        self.brightness = if self.brightness.is_finite() {
            self.brightness.clamp(MIN_BRIGHTNESS, MAX_BRIGHTNESS)
        } else {
            DEFAULT_BRIGHTNESS
        };
        self.width = if self.width.is_finite() {
            self.width.clamp(MIN_WIDTH, MAX_WIDTH)
        } else {
            DEFAULT_WIDTH
        };
        self.warmth_kelvin = self.warmth_kelvin.clamp(MIN_KELVIN, MAX_KELVIN);
        if self.edges.is_empty() {
            self.edges = Edges::ALL;
        }
        self
    }
}

/// A float kept short in the file (`0.8`, not `0.800000011920929`).
fn round_to(value: f32, steps: f64) -> f64 {
    (f64::from(value) * steps).round() / steps
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_or_unreadable_is_the_defaults() {
        assert_eq!(
            RingLightSettings::from_stored(None),
            RingLightSettings::default()
        );
        for text in ["", "not json", "[]", "42", "\"ringLight\"", "null"] {
            assert_eq!(
                RingLightSettings::parse(text),
                RingLightSettings::default(),
                "{text:?}"
            );
        }
        let defaults = RingLightSettings::default();
        assert_eq!(defaults.brightness, 0.80);
        assert_eq!(defaults.width, 0.06);
        assert_eq!(defaults.warmth_kelvin, 4500);
        assert_eq!(defaults.edges, Edges::ALL);
        assert!(!defaults.auto_on_session, "auto-on is off by default (Q6)");
        assert_eq!(defaults.display, None);
    }

    #[test]
    fn an_unknown_version_resets_to_the_defaults() {
        for version in ["0", "2", "\"1\"", "null"] {
            let text = format!(
                r#"{{"version":{version},"brightness":0.3,"warmthKelvin":3000,"autoOnSession":true}}"#
            );
            assert_eq!(
                RingLightSettings::parse(&text),
                RingLightSettings::default(),
                "{version}"
            );
        }
        let no_version = r#"{"brightness":0.3}"#;
        assert_eq!(
            RingLightSettings::parse(no_version),
            RingLightSettings::default()
        );
    }

    #[test]
    fn a_bad_value_is_clamped_or_takes_its_default() {
        let text = r#"{
            "version": 1,
            "display": "  ",
            "brightness": 7,
            "width": -1,
            "warmthKelvin": 99999,
            "edges": ["top", "middle", 4],
            "autoOnSession": "yes"
        }"#;
        let settings = RingLightSettings::parse(text);
        assert_eq!(settings.display, None, "a blank display is no pick");
        assert_eq!(settings.brightness, MAX_BRIGHTNESS);
        assert_eq!(settings.width, MIN_WIDTH);
        assert_eq!(settings.warmth_kelvin, MAX_KELVIN);
        assert_eq!(
            settings.edges,
            Edges {
                top: true,
                left: false,
                right: false,
                bottom: false
            }
        );
        assert!(!settings.auto_on_session, "a non-bool takes the default");

        let low = RingLightSettings::parse(
            r#"{"version":1,"brightness":0,"width":0.5,"warmthKelvin":1000,"edges":[]}"#,
        );
        assert_eq!(low.brightness, MIN_BRIGHTNESS);
        assert_eq!(low.width, MAX_WIDTH);
        assert_eq!(low.warmth_kelvin, MIN_KELVIN);
        assert_eq!(low.edges, Edges::ALL, "no edges reads as all four");

        let wrong_types = RingLightSettings::parse(
            r#"{"version":1,"brightness":"bright","width":null,"warmthKelvin":true,"edges":"top"}"#,
        );
        assert_eq!(wrong_types, RingLightSettings::default());
    }

    #[test]
    fn it_round_trips_through_its_stored_string() {
        let settings = RingLightSettings {
            display: Some(DisplayId::new("37D8832A-2D66-02CA-B9F7-8F30A301B230")),
            brightness: 0.45,
            width: 0.11,
            warmth_kelvin: 3200,
            edges: Edges {
                top: true,
                left: true,
                right: true,
                bottom: false,
            },
            auto_on_session: true,
        };
        let stored = settings.to_stored();
        assert!(stored.contains(r#""version":1"#), "{stored}");
        assert!(stored.contains(r#""brightness":0.45"#), "{stored}");
        let Value::Object(object) = serde_json::from_str::<Value>(&stored).unwrap() else {
            panic!("an object: {stored}");
        };
        let mut sorted: Vec<&str> = object.keys().map(String::as_str).collect();
        sorted.sort_unstable();
        let mut expected = vec![
            "autoOnSession",
            "brightness",
            "display",
            "edges",
            "version",
            "warmthKelvin",
            "width",
        ];
        expected.sort_unstable();
        assert_eq!(sorted, expected, "the on state is never stored (Q3)");
        assert_eq!(RingLightSettings::parse(&stored), settings);
        assert_eq!(
            RingLightSettings::parse(&RingLightSettings::default().to_stored()),
            RingLightSettings::default()
        );
    }

    #[test]
    fn the_last_edge_cannot_be_turned_off() {
        let one = Edges::ALL
            .with(Edge::Top, false)
            .with(Edge::Left, false)
            .with(Edge::Right, false);
        assert_eq!(one.list(), vec![Edge::Bottom]);
        assert_eq!(one.with(Edge::Bottom, false), one);
        assert_eq!(
            one.with(Edge::Top, true).list(),
            vec![Edge::Top, Edge::Bottom]
        );
    }

    #[test]
    fn clamped_holds_a_slider_value_in_range() {
        let settings = RingLightSettings {
            brightness: 1.4,
            width: 0.0,
            warmth_kelvin: 1500,
            edges: Edges {
                top: false,
                left: false,
                right: false,
                bottom: false,
            },
            ..RingLightSettings::default()
        }
        .clamped();
        assert_eq!(settings.brightness, MAX_BRIGHTNESS);
        assert_eq!(settings.width, MIN_WIDTH);
        assert_eq!(settings.warmth_kelvin, MIN_KELVIN);
        assert_eq!(settings.edges, Edges::ALL);

        let not_numbers = RingLightSettings {
            brightness: f32::NAN,
            width: f32::INFINITY,
            ..RingLightSettings::default()
        }
        .clamped();
        assert_eq!(not_numbers.brightness, DEFAULT_BRIGHTNESS);
        assert_eq!(not_numbers.width, DEFAULT_WIDTH);
    }
}
