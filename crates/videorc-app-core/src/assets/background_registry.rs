//! Persisted background slot registry (`lib/background-assets.ts` and
//! `lib/background-library.ts`).
//!
//! Videorc ships ten curated slots (`bg-01`..`bg-10`), each starting with a
//! bundled picture and replaceable with an imported managed copy. Stored under
//! UI settings key `videorc.backgroundAssets` as Electron v2 JSON text so a
//! profile moves between Electron and GPUI without losing slots, renames,
//! empty slots, style defaults or live background choices.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::scenes::background::{
    BUNDLED_BACKGROUNDS, LIVE_BACKGROUND_IDS, MANAGED_BACKGROUND_ROOT, bundled_background_name,
    current_poster_asset_id, decode_uri_component, encode_uri_component,
    parse_live_poster_asset_id,
};
use crate::settings_page::obs_import::{BackgroundLibrary, BackgroundTarget, ManagedBackground};
use crate::studio::js_value::{finite_number, number_value, stored_text};

/// Canonical ten slots (`SLOT_DEFS` in `background-assets.ts`).
pub const BACKGROUND_SLOT_COUNT: usize = 10;
pub const BUNDLED_PRESET_VERSION: u32 = 1;
const BUILTIN_TIMESTAMP: &str = "2026-06-15T00:00:00.000Z";

/// Canonical slot ids in display order (`bg-01`..`bg-10`).
pub const BACKGROUND_SLOT_IDS: [&str; BACKGROUND_SLOT_COUNT] = [
    "bg-01", "bg-02", "bg-03", "bg-04", "bg-05", "bg-06", "bg-07", "bg-08", "bg-09", "bg-10",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum BackgroundAssetSlotStatus {
    Empty,
    Ready,
    Active,
    MissingFile,
    Unsupported,
}

/// Stored per-slot status (`IntrinsicSlotStatus`): never `'active'`, which is
/// derived from `activeSlotId` so the source of truth cannot disagree with
/// itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum IntrinsicSlotStatus {
    Empty,
    Ready,
    MissingFile,
    Unsupported,
}

impl From<IntrinsicSlotStatus> for BackgroundAssetSlotStatus {
    fn from(status: IntrinsicSlotStatus) -> Self {
        match status {
            IntrinsicSlotStatus::Empty => Self::Empty,
            IntrinsicSlotStatus::Ready => Self::Ready,
            IntrinsicSlotStatus::MissingFile => Self::MissingFile,
            IntrinsicSlotStatus::Unsupported => Self::Unsupported,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum BackgroundAssetKind {
    PresetPlaceholder,
    Builtin,
    Imported,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BackgroundFit {
    #[default]
    Fill,
    Fit,
    Stretch,
}

impl BackgroundFit {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Fill => "fill",
            Self::Fit => "fit",
            Self::Stretch => "stretch",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "fill" => Some(Self::Fill),
            "fit" => Some(Self::Fit),
            "stretch" => Some(Self::Stretch),
            _ => None,
        }
    }
}

/// Numeric style field identifiers (`NumericStyleField` in `background-assets.ts`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NumericStyleField {
    VisibilityPercent,
    Scale,
    OffsetX,
    OffsetY,
    BlurPx,
    DimPercent,
    SaturationPercent,
    VignettePercent,
}

/// Descriptor for one numeric background-style control (`BACKGROUND_STYLE_FIELDS`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BackgroundStyleFieldSpec {
    pub field: NumericStyleField,
    pub label: &'static str,
    pub min: f64,
    pub max: f64,
    pub suffix: Option<&'static str>,
    pub bipolar: bool,
}

/// Numeric background-style controls in display order (`BACKGROUND_STYLE_FIELDS`).
pub const BACKGROUND_STYLE_FIELDS: [BackgroundStyleFieldSpec; 8] = [
    BackgroundStyleFieldSpec {
        field: NumericStyleField::VisibilityPercent,
        label: "Visibility",
        min: 0.0,
        max: 40.0,
        suffix: Some("%"),
        bipolar: false,
    },
    BackgroundStyleFieldSpec {
        field: NumericStyleField::Scale,
        label: "Scale",
        min: 50.0,
        max: 200.0,
        suffix: Some("%"),
        bipolar: false,
    },
    BackgroundStyleFieldSpec {
        field: NumericStyleField::OffsetX,
        label: "Pan X",
        min: -100.0,
        max: 100.0,
        suffix: None,
        bipolar: true,
    },
    BackgroundStyleFieldSpec {
        field: NumericStyleField::OffsetY,
        label: "Pan Y",
        min: -100.0,
        max: 100.0,
        suffix: None,
        bipolar: true,
    },
    BackgroundStyleFieldSpec {
        field: NumericStyleField::BlurPx,
        label: "Blur",
        min: 0.0,
        max: 40.0,
        suffix: Some("px"),
        bipolar: false,
    },
    BackgroundStyleFieldSpec {
        field: NumericStyleField::DimPercent,
        label: "Dim",
        min: 0.0,
        max: 80.0,
        suffix: Some("%"),
        bipolar: false,
    },
    BackgroundStyleFieldSpec {
        field: NumericStyleField::SaturationPercent,
        label: "Saturation",
        min: 0.0,
        max: 150.0,
        suffix: Some("%"),
        bipolar: false,
    },
    BackgroundStyleFieldSpec {
        field: NumericStyleField::VignettePercent,
        label: "Vignette",
        min: 0.0,
        max: 100.0,
        suffix: Some("%"),
        bipolar: false,
    },
];

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BackgroundStyle {
    pub fit: BackgroundFit,
    pub scale: f64,
    pub offset_x: f64,
    pub offset_y: f64,
    pub blur_px: f64,
    pub dim_percent: f64,
    pub saturation_percent: f64,
    pub vignette_percent: f64,
    pub visibility_percent: f64,
}

impl Default for BackgroundStyle {
    fn default() -> Self {
        default_background_style()
    }
}

impl BackgroundStyle {
    pub fn get(&self, field: NumericStyleField) -> f64 {
        match field {
            NumericStyleField::VisibilityPercent => self.visibility_percent,
            NumericStyleField::Scale => self.scale,
            NumericStyleField::OffsetX => self.offset_x,
            NumericStyleField::OffsetY => self.offset_y,
            NumericStyleField::BlurPx => self.blur_px,
            NumericStyleField::DimPercent => self.dim_percent,
            NumericStyleField::SaturationPercent => self.saturation_percent,
            NumericStyleField::VignettePercent => self.vignette_percent,
        }
    }

    pub fn with_field(mut self, field: NumericStyleField, value: f64) -> Self {
        match field {
            NumericStyleField::VisibilityPercent => self.visibility_percent = value,
            NumericStyleField::Scale => self.scale = value,
            NumericStyleField::OffsetX => self.offset_x = value,
            NumericStyleField::OffsetY => self.offset_y = value,
            NumericStyleField::BlurPx => self.blur_px = value,
            NumericStyleField::DimPercent => self.dim_percent = value,
            NumericStyleField::SaturationPercent => self.saturation_percent = value,
            NumericStyleField::VignettePercent => self.vignette_percent = value,
        }
        self
    }

    pub fn apply_patch(mut self, patch: &BackgroundStylePatch) -> Self {
        if let Some(fit) = patch.fit {
            self.fit = fit;
        }
        if let Some(v) = patch.scale {
            self.scale = v;
        }
        if let Some(v) = patch.offset_x {
            self.offset_x = v;
        }
        if let Some(v) = patch.offset_y {
            self.offset_y = v;
        }
        if let Some(v) = patch.blur_px {
            self.blur_px = v;
        }
        if let Some(v) = patch.dim_percent {
            self.dim_percent = v;
        }
        if let Some(v) = patch.saturation_percent {
            self.saturation_percent = v;
        }
        if let Some(v) = patch.vignette_percent {
            self.vignette_percent = v;
        }
        if let Some(v) = patch.visibility_percent {
            self.visibility_percent = v;
        }
        self
    }

    pub fn to_json(&self) -> Value {
        json!({
            "fit": self.fit.as_str(),
            "scale": number_value(self.scale),
            "offsetX": number_value(self.offset_x),
            "offsetY": number_value(self.offset_y),
            "blurPx": number_value(self.blur_px),
            "dimPercent": number_value(self.dim_percent),
            "saturationPercent": number_value(self.saturation_percent),
            "vignettePercent": number_value(self.vignette_percent),
            "visibilityPercent": number_value(self.visibility_percent),
        })
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct BackgroundStylePatch {
    pub fit: Option<BackgroundFit>,
    pub scale: Option<f64>,
    pub offset_x: Option<f64>,
    pub offset_y: Option<f64>,
    pub blur_px: Option<f64>,
    pub dim_percent: Option<f64>,
    pub saturation_percent: Option<f64>,
    pub vignette_percent: Option<f64>,
    pub visibility_percent: Option<f64>,
}

impl BackgroundStylePatch {
    pub fn field(field: NumericStyleField, value: f64) -> Self {
        let mut patch = Self::default();
        match field {
            NumericStyleField::VisibilityPercent => patch.visibility_percent = Some(value),
            NumericStyleField::Scale => patch.scale = Some(value),
            NumericStyleField::OffsetX => patch.offset_x = Some(value),
            NumericStyleField::OffsetY => patch.offset_y = Some(value),
            NumericStyleField::BlurPx => patch.blur_px = Some(value),
            NumericStyleField::DimPercent => patch.dim_percent = Some(value),
            NumericStyleField::SaturationPercent => patch.saturation_percent = Some(value),
            NumericStyleField::VignettePercent => patch.vignette_percent = Some(value),
        }
        patch
    }

    pub fn fit(fit: BackgroundFit) -> Self {
        Self {
            fit: Some(fit),
            ..Self::default()
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct BackgroundAsset {
    pub id: String,
    pub name: String,
    pub kind: BackgroundAssetKind,
    pub asset_path: Option<String>,
    pub thumbnail_path: Option<String>,
    pub status: BackgroundAssetSlotStatus,
    pub dominant_color: Option<String>,
    pub style_defaults: BackgroundStyle,
    pub created_at: String,
    pub updated_at: String,
}

impl BackgroundAsset {
    pub fn to_json(&self) -> Value {
        let mut map = Map::new();
        map.insert("id".into(), json!(self.id));
        map.insert("name".into(), json!(self.name));
        map.insert("kind".into(), serde_json::to_value(self.kind).unwrap());
        if let Some(path) = &self.asset_path {
            map.insert("assetPath".into(), json!(path));
        }
        if let Some(path) = &self.thumbnail_path {
            map.insert("thumbnailPath".into(), json!(path));
        }
        map.insert("status".into(), serde_json::to_value(self.status).unwrap());
        if let Some(color) = &self.dominant_color {
            map.insert("dominantColor".into(), json!(color));
        }
        map.insert("styleDefaults".into(), self.style_defaults.to_json());
        map.insert("createdAt".into(), json!(self.created_at));
        map.insert("updatedAt".into(), json!(self.updated_at));
        Value::Object(map)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackgroundAssetSlot {
    pub id: String,
    pub default_label: String,
    pub asset_id: Option<String>,
    pub status: IntrinsicSlotStatus,
}

impl BackgroundAssetSlot {
    pub fn to_json(&self) -> Value {
        json!({
            "id": self.id,
            "defaultLabel": self.default_label,
            "assetId": self.asset_id,
            "status": self.status,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LiveBackgroundMotion {
    #[default]
    Calm,
    Normal,
}

impl LiveBackgroundMotion {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Calm => "calm",
            Self::Normal => "normal",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct LiveBackgroundSettings {
    pub look: String,
    pub motion: LiveBackgroundMotion,
    pub dim_percent: f64,
    pub visibility_percent: f64,
}

impl LiveBackgroundSettings {
    pub fn to_json(&self) -> Value {
        json!({
            "look": self.look,
            "motion": self.motion.as_str(),
            "dimPercent": number_value(self.dim_percent),
            "visibilityPercent": number_value(self.visibility_percent),
        })
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct LiveBackgroundSettingsPatch {
    pub look: Option<String>,
    pub motion: Option<LiveBackgroundMotion>,
    pub dim_percent: Option<f64>,
    pub visibility_percent: Option<f64>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct LiveBackgroundState {
    pub active_id: Option<String>,
    pub settings: BTreeMap<String, LiveBackgroundSettings>,
}

impl LiveBackgroundState {
    pub fn to_json(&self) -> Value {
        let mut settings = Map::new();
        for (id, entry) in &self.settings {
            settings.insert(id.clone(), entry.to_json());
        }
        json!({
            "activeId": self.active_id,
            "settings": Value::Object(settings),
        })
    }
}

/// Persisted registry matching Electron `BackgroundAssetRegistry` v2.
#[derive(Debug, Clone, PartialEq)]
pub struct BackgroundAssetRegistry {
    pub version: u32,
    pub slots: Vec<BackgroundAssetSlot>,
    pub assets: BTreeMap<String, BackgroundAsset>,
    pub active_slot_id: Option<String>,
    pub bundled_preset_version: u32,
    pub live: LiveBackgroundState,
}

impl Default for BackgroundAssetRegistry {
    fn default() -> Self {
        create_default_registry()
    }
}

impl BackgroundAssetRegistry {
    /// Serializes to Electron's exact `videorc.backgroundAssets` v2 JSON object.
    pub fn to_json(&self) -> Value {
        let slots: Vec<Value> = self
            .slots
            .iter()
            .map(BackgroundAssetSlot::to_json)
            .collect();
        let mut assets = Map::new();
        for (id, asset) in &self.assets {
            assets.insert(id.clone(), asset.to_json());
        }
        json!({
            "version": self.version,
            "slots": slots,
            "assets": Value::Object(assets),
            "activeSlotId": self.active_slot_id,
            "bundledPresetVersion": self.bundled_preset_version,
            "live": self.live.to_json(),
        })
    }

    pub fn slot(&self, slot_id: &str) -> Option<&BackgroundAssetSlot> {
        self.slots.iter().find(|slot| slot.id == slot_id)
    }

    pub fn slot_asset(&self, slot: &BackgroundAssetSlot) -> Option<&BackgroundAsset> {
        slot_asset(slot, self)
    }

    pub fn slot_name<'a>(&'a self, slot: &'a BackgroundAssetSlot) -> &'a str {
        slot_name(slot, self)
    }

    pub fn slot_display_status(&self, slot: &BackgroundAssetSlot) -> BackgroundAssetSlotStatus {
        slot_display_status(slot, self)
    }

    pub fn live_settings(&self, live_id: &str) -> LiveBackgroundSettings {
        live_background_settings(self, live_id)
    }

    /// Smoke seam shape (`state().backgroundSlots`): `[{ id, assetId }, ...]`.
    pub fn smoke_slots_json(&self) -> Value {
        Value::Array(
            self.slots
                .iter()
                .map(|slot| {
                    json!({
                        "id": slot.id,
                        "assetId": slot.asset_id,
                    })
                })
                .collect(),
        )
    }
}

/// Where Images' Import puts a new image (`BackgroundImportTarget`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BackgroundImportTarget {
    Slot { slot_id: String },
    Replace { preselected_slot_id: String },
}

pub fn default_background_style() -> BackgroundStyle {
    BackgroundStyle {
        fit: BackgroundFit::Fill,
        scale: 100.0,
        offset_x: 0.0,
        offset_y: 0.0,
        blur_px: 0.0,
        dim_percent: 0.0,
        saturation_percent: 100.0,
        vignette_percent: 0.0,
        visibility_percent: 20.0,
    }
}

pub fn live_background_default_look(id: &str) -> Option<&'static str> {
    Some(match id {
        "silk" => "satin",
        "side-rays" => "sunbeam",
        "plasma-wave" => "plasma",
        "liquid-chrome" => "polished",
        "line-waves" => "silk",
        "beams" | "ferrofluid" => "studio",
        "color-bends" => "default",
        "dither" => "classic",
        "ghost-fibers" => "violet",
        "veils" => "cold-veil",
        "smoke" => "wisps",
        "topography" => "night-lines",
        "dot-field" => "night-relief",
        "pixel-valley" => "dusk",
        "rainy-window" => "evening",
        "canyon" => "sandstone",
        "cloudbank" => "storm-light",
        "frost" => "blue-ice",
        "sea-villa" => "daylight",
        "robot-room" => "neon",
        _ => return None,
    })
}

pub fn is_live_background_id(id: &str) -> bool {
    LIVE_BACKGROUND_IDS.contains(&id)
}

fn slot_def(slot_id: &str) -> Option<(&'static str, &'static str, &'static str, &'static str)> {
    let index = BACKGROUND_SLOT_IDS.iter().position(|id| *id == slot_id)?;
    let (builtin_id, file) = BUNDLED_BACKGROUNDS[index];
    let label = bundled_background_name(builtin_id)?;
    Some((BACKGROUND_SLOT_IDS[index], builtin_id, label, file))
}

fn create_builtin_asset(builtin_id: &str, label: &str, file: &str) -> BackgroundAsset {
    let url = format!("{MANAGED_BACKGROUND_ROOT}{}", encode_uri_component(file));
    BackgroundAsset {
        id: builtin_id.to_string(),
        name: label.to_string(),
        kind: BackgroundAssetKind::Builtin,
        asset_path: Some(url.clone()),
        thumbnail_path: Some(url),
        status: BackgroundAssetSlotStatus::Ready,
        dominant_color: None,
        style_defaults: default_background_style(),
        created_at: BUILTIN_TIMESTAMP.to_string(),
        updated_at: BUILTIN_TIMESTAMP.to_string(),
    }
}

pub fn builtin_asset_for_slot(slot_id: &str) -> Option<BackgroundAsset> {
    let (_, builtin_id, label, file) = slot_def(slot_id)?;
    Some(create_builtin_asset(builtin_id, label, file))
}

pub fn create_default_background_slots() -> Vec<BackgroundAssetSlot> {
    BACKGROUND_SLOT_IDS
        .iter()
        .filter_map(|id| slot_def(id))
        .map(|(slot_id, builtin_id, label, _)| BackgroundAssetSlot {
            id: slot_id.to_string(),
            default_label: label.to_string(),
            asset_id: Some(builtin_id.to_string()),
            status: IntrinsicSlotStatus::Ready,
        })
        .collect()
}

pub fn create_default_registry() -> BackgroundAssetRegistry {
    let mut assets = BTreeMap::new();
    for id in BACKGROUND_SLOT_IDS {
        if let Some((_, builtin_id, label, file)) = slot_def(id) {
            let asset = create_builtin_asset(builtin_id, label, file);
            assets.insert(asset.id.clone(), asset);
        }
    }
    BackgroundAssetRegistry {
        version: 2,
        slots: create_default_background_slots(),
        assets,
        active_slot_id: None,
        bundled_preset_version: BUNDLED_PRESET_VERSION,
        live: LiveBackgroundState::default(),
    }
}

pub fn slot_asset<'a>(
    slot: &BackgroundAssetSlot,
    registry: &'a BackgroundAssetRegistry,
) -> Option<&'a BackgroundAsset> {
    let id = slot.asset_id.as_deref()?;
    registry.assets.get(id)
}

pub fn slot_name<'a>(
    slot: &'a BackgroundAssetSlot,
    registry: &'a BackgroundAssetRegistry,
) -> &'a str {
    slot_asset(slot, registry)
        .map(|asset| asset.name.as_str())
        .unwrap_or(slot.default_label.as_str())
}

pub fn slot_display_status(
    slot: &BackgroundAssetSlot,
    registry: &BackgroundAssetRegistry,
) -> BackgroundAssetSlotStatus {
    if registry.active_slot_id.as_deref() == Some(slot.id.as_str())
        && slot.status == IntrinsicSlotStatus::Ready
    {
        return BackgroundAssetSlotStatus::Active;
    }
    slot.status.into()
}

pub fn can_apply_slot(slot: &BackgroundAssetSlot) -> bool {
    slot.status == IntrinsicSlotStatus::Ready
}

/// Loads `videorc.backgroundAssets` from a UI settings store entry (either a
/// JSON string as Electron writes, or a bare JSON object) and reconciles it.
pub fn load_background_registry(stored: Option<&Value>) -> BackgroundAssetRegistry {
    let parsed = match stored {
        Some(Value::Object(_)) => stored.cloned(),
        _ => stored_text(stored)
            .filter(|text| !text.is_empty())
            .and_then(|text| serde_json::from_str::<Value>(&text).ok()),
    };
    reconcile_registry(parsed.as_ref())
}

fn number_or(value: Option<&Value>, fallback: f64) -> f64 {
    finite_number(value).unwrap_or(fallback)
}

fn normalize_style(raw: Option<&Value>) -> BackgroundStyle {
    let base = default_background_style();
    let Some(Value::Object(obj)) = raw else {
        return base;
    };
    let fit = obj
        .get("fit")
        .and_then(Value::as_str)
        .and_then(BackgroundFit::parse)
        .unwrap_or(base.fit);
    BackgroundStyle {
        fit,
        scale: number_or(obj.get("scale"), base.scale),
        offset_x: number_or(obj.get("offsetX"), base.offset_x),
        offset_y: number_or(obj.get("offsetY"), base.offset_y),
        blur_px: number_or(obj.get("blurPx"), base.blur_px),
        dim_percent: number_or(obj.get("dimPercent"), base.dim_percent),
        saturation_percent: number_or(obj.get("saturationPercent"), base.saturation_percent),
        vignette_percent: number_or(obj.get("vignettePercent"), base.vignette_percent),
        visibility_percent: number_or(obj.get("visibilityPercent"), base.visibility_percent),
    }
}

fn normalize_asset(raw: &Value) -> Option<BackgroundAsset> {
    let obj = raw.as_object()?;
    let id = obj.get("id").and_then(Value::as_str)?.to_string();
    let asset_path = obj.get("assetPath").and_then(Value::as_str)?.to_string();
    let name = obj
        .get("name")
        .and_then(Value::as_str)
        .filter(|name| !name.trim().is_empty())
        .unwrap_or("Background")
        .to_string();
    let kind = match obj.get("kind").and_then(Value::as_str) {
        Some("builtin") => BackgroundAssetKind::Builtin,
        Some("preset-placeholder") => BackgroundAssetKind::PresetPlaceholder,
        _ => BackgroundAssetKind::Imported,
    };
    let thumbnail_path = obj
        .get("thumbnailPath")
        .and_then(Value::as_str)
        .map(str::to_string)
        .unwrap_or_else(|| asset_path.clone());
    let dominant_color = obj
        .get("dominantColor")
        .and_then(Value::as_str)
        .map(str::to_string);
    let created_at = obj
        .get("createdAt")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let updated_at = obj
        .get("updatedAt")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    Some(BackgroundAsset {
        id,
        name,
        kind,
        asset_path: Some(asset_path),
        thumbnail_path: Some(thumbnail_path),
        status: BackgroundAssetSlotStatus::Ready,
        dominant_color,
        style_defaults: normalize_style(obj.get("styleDefaults")),
        created_at,
        updated_at,
    })
}

fn with_stored_builtin_edits(mut builtin: BackgroundAsset, raw: &Value) -> BackgroundAsset {
    let Some(obj) = raw.as_object() else {
        return builtin;
    };
    if let Some(name) = obj
        .get("name")
        .and_then(Value::as_str)
        .filter(|name| !name.trim().is_empty())
    {
        builtin.name = name.to_string();
    }
    if let Some(style) = obj.get("styleDefaults").filter(|v| v.is_object()) {
        builtin.style_defaults = normalize_style(Some(style));
    }
    builtin
}

pub fn normalize_live_settings(id: &str, raw: Option<&Value>) -> LiveBackgroundSettings {
    let default_look = live_background_default_look(id).unwrap_or("default");
    let obj = raw.and_then(Value::as_object);
    let clamp = |key: &str, max: f64, fallback: f64| {
        number_or(obj.and_then(|map| map.get(key)), fallback).clamp(0.0, max)
    };
    let look = obj
        .and_then(|map| map.get("look"))
        .and_then(Value::as_str)
        .filter(|look| parse_live_poster_asset_id(&format!("live-{id}-{look}")).is_some())
        .unwrap_or(default_look)
        .to_string();
    let motion = match obj
        .and_then(|map| map.get("motion"))
        .and_then(Value::as_str)
    {
        Some("normal") => LiveBackgroundMotion::Normal,
        _ => LiveBackgroundMotion::Calm,
    };
    LiveBackgroundSettings {
        look,
        motion,
        dim_percent: clamp("dimPercent", 80.0, 0.0),
        visibility_percent: clamp("visibilityPercent", 40.0, 20.0),
    }
}

/// The live background and look shown for one that left the catalogue.
fn live_stand_in(gone: &str, look: &str) -> Option<(&'static str, String)> {
    let poster = format!("live-{gone}-{look}");
    let current = current_poster_asset_id(&poster);
    (current != poster)
        .then(|| parse_live_poster_asset_id(current))
        .flatten()
}

fn normalize_live_state(raw: Option<&Value>) -> LiveBackgroundState {
    let Some(obj) = raw.and_then(Value::as_object) else {
        return LiveBackgroundState::default();
    };
    let mut settings = BTreeMap::new();
    if let Some(raw_settings) = obj.get("settings").and_then(Value::as_object) {
        for id in LIVE_BACKGROUND_IDS {
            if let Some(entry) = raw_settings.get(id).filter(|v| !v.is_null()) {
                settings.insert(id.to_string(), normalize_live_settings(id, Some(entry)));
            }
        }
    }
    let stored_id = obj.get("activeId").and_then(Value::as_str);
    let mut active_id = stored_id
        .filter(|id| is_live_background_id(id))
        .map(str::to_string);
    // The active one may be gone from the catalogue: its stand-in keeps the choices.
    if active_id.is_none()
        && let Some(gone) = stored_id
    {
        let stored = obj.get("settings").and_then(|settings| settings.get(gone));
        let look = stored.and_then(|stored| stored.get("look")?.as_str());
        // Picked but never tuned, it has no look stored: it showed its first one.
        if let Some((id, look)) = look
            .and_then(|look| live_stand_in(gone, look))
            .or_else(|| live_stand_in(gone, "silver-line"))
        {
            let choices = normalize_live_settings(id, stored);
            settings.insert(id.to_string(), LiveBackgroundSettings { look, ..choices });
            active_id = Some(id.to_string());
        }
    }
    LiveBackgroundState {
        active_id,
        settings,
    }
}

/// Rebuilds a trustworthy registry from stored JSON (`reconcileRegistry`).
pub fn reconcile_registry(loaded: Option<&Value>) -> BackgroundAssetRegistry {
    let base = create_default_registry();
    let Some(data) = loaded.and_then(Value::as_object) else {
        return base;
    };

    let mut assets = base.assets.clone();
    if let Some(raw_assets) = data.get("assets").and_then(Value::as_object) {
        for (id, raw) in raw_assets {
            if let Some(builtin) = base.assets.get(id) {
                assets.insert(id.clone(), with_stored_builtin_edits(builtin.clone(), raw));
                continue;
            }
            if let Some(asset) = normalize_asset(raw)
                && asset.id == *id
                && asset.kind != BackgroundAssetKind::Builtin
            {
                assets.insert(id.clone(), asset);
            }
        }
    }

    let mut stored_asset_id: BTreeMap<String, Option<String>> = BTreeMap::new();
    let mut stored_has_slot: BTreeSet<String> = BTreeSet::new();
    if let Some(raw_slots) = data.get("slots").and_then(Value::as_array) {
        for raw in raw_slots {
            let Some(slot) = raw.as_object() else {
                continue;
            };
            let Some(id) = slot.get("id").and_then(Value::as_str) else {
                continue;
            };
            stored_has_slot.insert(id.to_string());
            match slot.get("assetId") {
                Some(Value::Null) => {
                    stored_asset_id.insert(id.to_string(), None);
                }
                Some(Value::String(asset_id)) => {
                    stored_asset_id.insert(id.to_string(), Some(asset_id.clone()));
                }
                _ => {}
            }
        }
    }

    let is_v2 = data.get("version").and_then(Value::as_u64) == Some(2);
    let slots: Vec<BackgroundAssetSlot> = base
        .slots
        .into_iter()
        .map(|slot| {
            let asset_id = match stored_asset_id.get(&slot.id) {
                Some(None) if is_v2 => None,
                Some(Some(id)) if assets.contains_key(id) => Some(id.clone()),
                _ => slot.asset_id,
            };
            match asset_id {
                Some(asset_id) => BackgroundAssetSlot {
                    asset_id: Some(asset_id),
                    status: IntrinsicSlotStatus::Ready,
                    ..slot
                },
                None => BackgroundAssetSlot {
                    asset_id: None,
                    status: IntrinsicSlotStatus::Empty,
                    ..slot
                },
            }
        })
        .collect();

    let active_slot_id = data
        .get("activeSlotId")
        .and_then(Value::as_str)
        .filter(|id| {
            slots
                .iter()
                .any(|slot| slot.id == *id && slot.status == IntrinsicSlotStatus::Ready)
        })
        .map(str::to_string);

    let referenced: BTreeSet<&str> = slots
        .iter()
        .filter_map(|slot| slot.asset_id.as_deref())
        .collect();
    let pruned_assets: BTreeMap<String, BackgroundAsset> = assets
        .into_iter()
        .filter(|(id, asset)| {
            asset.kind == BackgroundAssetKind::Builtin || referenced.contains(id.as_str())
        })
        .collect();

    let live = normalize_live_state(data.get("live"));
    let active_slot_id = if live.active_id.is_some() {
        None
    } else {
        active_slot_id
    };

    BackgroundAssetRegistry {
        version: 2,
        slots,
        assets: pruned_assets,
        active_slot_id,
        bundled_preset_version: BUNDLED_PRESET_VERSION,
        live,
    }
}

pub fn live_background_settings(
    registry: &BackgroundAssetRegistry,
    id: &str,
) -> LiveBackgroundSettings {
    registry
        .live
        .settings
        .get(id)
        .cloned()
        .unwrap_or_else(|| normalize_live_settings(id, None))
}

pub fn set_live_background_settings(
    registry: &BackgroundAssetRegistry,
    id: &str,
    patch: &LiveBackgroundSettingsPatch,
) -> BackgroundAssetRegistry {
    if !is_live_background_id(id) {
        return registry.clone();
    }
    let current = live_background_settings(registry, id);
    let merged = json!({
        "look": patch.look.as_deref().unwrap_or(&current.look),
        "motion": patch.motion.unwrap_or(current.motion).as_str(),
        "dimPercent": patch.dim_percent.unwrap_or(current.dim_percent),
        "visibilityPercent": patch.visibility_percent.unwrap_or(current.visibility_percent),
    });
    let normalized = normalize_live_settings(id, Some(&merged));
    let mut next = registry.clone();
    next.live.settings.insert(id.to_string(), normalized);
    next
}

pub fn apply_live_background(
    registry: &BackgroundAssetRegistry,
    id: &str,
) -> BackgroundAssetRegistry {
    if !is_live_background_id(id) {
        return registry.clone();
    }
    let mut next = registry.clone();
    next.active_slot_id = None;
    next.live.active_id = Some(id.to_string());
    next
}

pub fn apply_slot(registry: &BackgroundAssetRegistry, slot_id: &str) -> BackgroundAssetRegistry {
    let Some(slot) = registry.slot(slot_id) else {
        return registry.clone();
    };
    let asset = slot_asset(slot, registry);
    let can_recover_bundled = slot.status == IntrinsicSlotStatus::MissingFile
        && asset.is_some_and(|asset| asset.kind == BackgroundAssetKind::Builtin);
    if !can_apply_slot(slot) && !can_recover_bundled {
        return registry.clone();
    }
    let mut next = registry.clone();
    next.active_slot_id = Some(slot_id.to_string());
    next.live.active_id = None;
    if can_recover_bundled {
        for entry in &mut next.slots {
            if entry.id == slot_id {
                entry.status = IntrinsicSlotStatus::Ready;
            }
        }
    }
    next
}

pub fn clear_active_slot(registry: &BackgroundAssetRegistry) -> BackgroundAssetRegistry {
    if registry.active_slot_id.is_none() && registry.live.active_id.is_none() {
        return registry.clone();
    }
    let mut next = registry.clone();
    next.active_slot_id = None;
    next.live.active_id = None;
    next
}

/// Removing a library entry empties its slot without deleting its managed file
/// or saved-scene references (`removeSlotAsset`).
pub fn remove_slot_asset(
    registry: &BackgroundAssetRegistry,
    slot_id: &str,
) -> BackgroundAssetRegistry {
    if registry.slot(slot_id).is_none() {
        return registry.clone();
    }
    let mut next = registry.clone();
    if next.active_slot_id.as_deref() == Some(slot_id) {
        next.active_slot_id = None;
    }
    for slot in &mut next.slots {
        if slot.id == slot_id {
            slot.asset_id = None;
            slot.status = IntrinsicSlotStatus::Empty;
        }
    }
    next
}

pub fn first_empty_slot_id(registry: &BackgroundAssetRegistry) -> Option<String> {
    registry
        .slots
        .iter()
        .find(|slot| slot.status == IntrinsicSlotStatus::Empty)
        .map(|slot| slot.id.clone())
}

pub fn background_import_target(
    registry: &BackgroundAssetRegistry,
) -> Option<BackgroundImportTarget> {
    if let Some(slot_id) = first_empty_slot_id(registry) {
        return Some(BackgroundImportTarget::Slot { slot_id });
    }
    let active = registry
        .active_slot_id
        .as_deref()
        .and_then(|id| registry.slot(id));
    let preselected = active.or_else(|| registry.slots.last())?;
    Some(BackgroundImportTarget::Replace {
        preselected_slot_id: preselected.id.clone(),
    })
}

pub fn unattended_import_slot(registry: &BackgroundAssetRegistry) -> Option<BackgroundTarget> {
    if let Some(slot_id) = first_empty_slot_id(registry) {
        return Some(BackgroundTarget {
            slot_id,
            replaces: None,
        });
    }
    let slot = registry
        .slots
        .iter()
        .rev()
        .find(|entry| {
            slot_asset(entry, registry)
                .is_some_and(|asset| asset.kind == BackgroundAssetKind::Builtin)
        })
        .or_else(|| registry.slots.last())?;
    Some(BackgroundTarget {
        slot_id: slot.id.clone(),
        replaces: Some(slot_name(slot, registry).to_string()),
    })
}

pub fn create_imported_asset(
    id: impl Into<String>,
    name: impl Into<String>,
    asset_path: impl Into<String>,
    thumbnail_path: Option<String>,
    now: impl Into<String>,
) -> BackgroundAsset {
    let asset_path = asset_path.into();
    let thumbnail_path = thumbnail_path.unwrap_or_else(|| asset_path.clone());
    let now = now.into();
    BackgroundAsset {
        id: id.into(),
        name: name.into(),
        kind: BackgroundAssetKind::Imported,
        asset_path: Some(asset_path),
        thumbnail_path: Some(thumbnail_path),
        status: BackgroundAssetSlotStatus::Ready,
        dominant_color: None,
        style_defaults: default_background_style(),
        created_at: now.clone(),
        updated_at: now,
    }
}

pub fn import_into_slot(
    registry: &BackgroundAssetRegistry,
    slot_id: &str,
    asset: BackgroundAsset,
) -> BackgroundAssetRegistry {
    let Some(slot) = registry.slot(slot_id) else {
        return registry.clone();
    };
    let mut next = registry.clone();
    if let Some(previous_id) = slot.asset_id.as_deref()
        && previous_id != asset.id
        && next
            .assets
            .get(previous_id)
            .is_some_and(|previous| previous.kind != BackgroundAssetKind::Builtin)
    {
        next.assets.remove(previous_id);
    }
    let asset_id = asset.id.clone();
    next.assets.insert(asset_id.clone(), asset);
    for entry in &mut next.slots {
        if entry.id == slot_id {
            entry.asset_id = Some(asset_id.clone());
            entry.status = IntrinsicSlotStatus::Ready;
        }
    }
    next
}

pub fn rename_asset(
    registry: &BackgroundAssetRegistry,
    asset_id: &str,
    name: &str,
) -> BackgroundAssetRegistry {
    let trimmed = name.trim();
    let Some(asset) = registry.assets.get(asset_id) else {
        return registry.clone();
    };
    if trimmed.is_empty() || trimmed == asset.name {
        return registry.clone();
    }
    let mut next = registry.clone();
    if let Some(entry) = next.assets.get_mut(asset_id) {
        entry.name = trimmed.to_string();
    }
    next
}

pub fn set_asset_style(
    registry: &BackgroundAssetRegistry,
    asset_id: &str,
    patch: &BackgroundStylePatch,
) -> BackgroundAssetRegistry {
    if !registry.assets.contains_key(asset_id) {
        return registry.clone();
    }
    let mut next = registry.clone();
    if let Some(entry) = next.assets.get_mut(asset_id) {
        entry.style_defaults = entry.style_defaults.apply_patch(patch);
    }
    next
}

pub fn reset_asset_style(
    registry: &BackgroundAssetRegistry,
    asset_id: &str,
) -> BackgroundAssetRegistry {
    if !registry.assets.contains_key(asset_id) {
        return registry.clone();
    }
    let mut next = registry.clone();
    if let Some(entry) = next.assets.get_mut(asset_id) {
        entry.style_defaults = default_background_style();
    }
    next
}

pub fn remove_slot_needs_confirm(
    registry: &BackgroundAssetRegistry,
    slot_id: &str,
    scene_background_asset_id: Option<&str>,
) -> bool {
    let Some(slot) = registry.slot(slot_id) else {
        return false;
    };
    if registry.active_slot_id.as_deref() == Some(slot_id) {
        return true;
    }
    if let (Some(slot_asset_id), Some(scene_asset_id)) =
        (slot.asset_id.as_deref(), scene_background_asset_id)
        && slot_asset_id == scene_asset_id
    {
        return true;
    }
    slot_asset(slot, registry).is_some_and(|asset| asset.kind == BackgroundAssetKind::Imported)
}

pub fn restore_slot_default(
    registry: &BackgroundAssetRegistry,
    slot_id: &str,
) -> BackgroundAssetRegistry {
    let Some(slot) = registry.slot(slot_id) else {
        return registry.clone();
    };
    if slot.asset_id.is_some() {
        return registry.clone();
    }
    let Some(builtin) = builtin_asset_for_slot(slot_id) else {
        return registry.clone();
    };
    let mut next = registry.clone();
    let builtin_id = builtin.id.clone();
    next.assets.entry(builtin_id.clone()).or_insert(builtin);
    for entry in &mut next.slots {
        if entry.id == slot_id {
            entry.asset_id = Some(builtin_id.clone());
            entry.status = IntrinsicSlotStatus::Ready;
        }
    }
    next
}

pub fn mark_slot_status(
    registry: &BackgroundAssetRegistry,
    slot_id: &str,
    status: IntrinsicSlotStatus,
) -> BackgroundAssetRegistry {
    let Some(slot) = registry.slot(slot_id) else {
        return registry.clone();
    };
    if slot.status == status {
        return registry.clone();
    }
    let mut next = registry.clone();
    for entry in &mut next.slots {
        if entry.id == slot_id {
            entry.status = status;
        }
    }
    next
}

pub fn mark_slot_missing_if_asset_matches(
    registry: &BackgroundAssetRegistry,
    slot_id: &str,
    expected_asset_id: &str,
    expected_asset_path: &str,
) -> BackgroundAssetRegistry {
    let Some(slot) = registry.slot(slot_id) else {
        return registry.clone();
    };
    let Some(asset) = slot_asset(slot, registry) else {
        return registry.clone();
    };
    if asset.id != expected_asset_id
        || asset.asset_path.as_deref() != Some(expected_asset_path)
        || asset.kind != BackgroundAssetKind::Imported
    {
        return registry.clone();
    }
    mark_slot_status(registry, slot_id, IntrinsicSlotStatus::MissingFile)
}

/// Extracts `<file>` from a `videorc-asset://background/<file>` URL or a
/// filesystem path.
pub fn managed_file_name_from_path(path: &str) -> Option<String> {
    if let Some(rest) = path.strip_prefix(MANAGED_BACKGROUND_ROOT) {
        let decoded = decode_uri_component(rest);
        return (!decoded.is_empty()).then_some(decoded);
    }
    let last = path.rsplit(['/', '\\']).next().unwrap_or_default();
    let decoded = decode_uri_component(last);
    (!decoded.is_empty()).then_some(decoded)
}

/// Resolves a `BackgroundAsset`'s thumbnail or image file on disk for GPUI
/// rendering. Built-ins read from `bundled_dir`; imported files read from
/// `imported_dir` (`userData/background-assets`).
pub fn resolve_asset_disk_path(
    asset: &BackgroundAsset,
    bundled_dir: &Path,
    imported_dir: &Path,
) -> Option<PathBuf> {
    if asset.kind == BackgroundAssetKind::Builtin {
        let file = BUNDLED_BACKGROUNDS
            .iter()
            .find(|(id, _)| *id == asset.id)
            .map(|(_, file)| *file)?;
        return Some(bundled_dir.join(file));
    }
    let prefer = asset
        .thumbnail_path
        .as_deref()
        .or(asset.asset_path.as_deref())?;
    let file = managed_file_name_from_path(prefer)?;
    let candidate = imported_dir.join(&file);
    if candidate.is_file() {
        return Some(candidate);
    }
    let fallback = asset.asset_path.as_deref()?;
    let fallback_file = managed_file_name_from_path(fallback)?;
    Some(imported_dir.join(fallback_file))
}

/// Resolves the managed file for `asset` as a `videorc-asset://background/...`
/// URL accepted by the backend compositor.
fn managed_url_for_asset(asset: &BackgroundAsset) -> Option<String> {
    if asset.kind == BackgroundAssetKind::Builtin
        && let Some((_, file)) = BUNDLED_BACKGROUNDS.iter().find(|(id, _)| *id == asset.id)
    {
        return Some(format!(
            "{MANAGED_BACKGROUND_ROOT}{}",
            encode_uri_component(file)
        ));
    }
    let path = asset.asset_path.as_deref()?;
    if path.starts_with(MANAGED_BACKGROUND_ROOT) {
        return Some(path.to_string());
    }
    let file = managed_file_name_from_path(path)?;
    Some(format!(
        "{MANAGED_BACKGROUND_ROOT}{}",
        encode_uri_component(&file)
    ))
}

/// Saved-scene background descriptor for a single asset (the shape
/// `Studio::apply_working_background` / `normalize_saved_background` takes).
pub fn saved_background_for_asset(asset: &BackgroundAsset) -> Option<Value> {
    let style = asset.style_defaults;
    let mut map = Map::new();
    map.insert("assetId".into(), json!(asset.id));
    if asset.kind != BackgroundAssetKind::Builtin {
        let file_name = managed_file_name_from_path(asset.asset_path.as_deref()?)?;
        map.insert("fileName".into(), json!(file_name));
    }
    map.insert("fit".into(), json!(style.fit.as_str()));
    map.insert("scale".into(), number_value(style.scale));
    map.insert("offsetX".into(), number_value(style.offset_x));
    map.insert("offsetY".into(), number_value(style.offset_y));
    map.insert("blurPx".into(), number_value(style.blur_px));
    map.insert("dimPercent".into(), number_value(style.dim_percent));
    map.insert(
        "saturationPercent".into(),
        number_value(style.saturation_percent),
    );
    map.insert(
        "vignettePercent".into(),
        number_value(style.vignette_percent),
    );
    map.insert(
        "visibilityPercent".into(),
        number_value(style.visibility_percent),
    );
    Some(Value::Object(map))
}

/// Saved-scene background descriptor for `slot_id` (ready slot, or recoverable
/// missing-file built-in).
pub fn saved_background_for_slot(
    registry: &BackgroundAssetRegistry,
    slot_id: &str,
) -> Option<Value> {
    let slot = registry.slot(slot_id)?;
    let asset = slot_asset(slot, registry)?;
    let recoverable = slot.status == IntrinsicSlotStatus::MissingFile
        && asset.kind == BackgroundAssetKind::Builtin;
    if !can_apply_slot(slot) && !recoverable {
        return None;
    }
    saved_background_for_asset(asset)
}

/// Saved-scene background descriptor for a live background with its stored
/// choices (`liveSceneBackground` without `managedAssetPath`).
pub fn saved_background_for_live(
    registry: &BackgroundAssetRegistry,
    live_id: &str,
) -> Option<Value> {
    if !is_live_background_id(live_id) {
        return None;
    }
    let settings = live_background_settings(registry, live_id);
    let asset_id = format!("live-{live_id}-{}", settings.look);
    let defaults = default_background_style();
    Some(json!({
        "assetId": asset_id,
        "fit": defaults.fit.as_str(),
        "scale": number_value(defaults.scale),
        "offsetX": number_value(defaults.offset_x),
        "offsetY": number_value(defaults.offset_y),
        "blurPx": number_value(defaults.blur_px),
        "dimPercent": number_value(settings.dim_percent),
        "saturationPercent": number_value(defaults.saturation_percent),
        "vignettePercent": number_value(defaults.vignette_percent),
        "visibilityPercent": number_value(settings.visibility_percent),
        "live": {
            "id": live_id,
            "look": settings.look,
            "motion": settings.motion.as_str(),
        },
    }))
}

/// `liveSceneBackground`: the resolved backend background for a live
/// background with its choices.
pub fn live_scene_background(id: &str, settings: &LiveBackgroundSettings) -> Value {
    let asset_id = format!("live-{id}-{}", settings.look);
    let defaults = default_background_style();
    json!({
        "fit": defaults.fit.as_str(),
        "scale": number_value(defaults.scale),
        "offsetX": number_value(defaults.offset_x),
        "offsetY": number_value(defaults.offset_y),
        "blurPx": number_value(defaults.blur_px),
        "dimPercent": number_value(settings.dim_percent),
        "saturationPercent": number_value(defaults.saturation_percent),
        "vignettePercent": number_value(defaults.vignette_percent),
        "visibilityPercent": number_value(settings.visibility_percent),
        "assetId": asset_id,
        "managedAssetPath": format!("{MANAGED_BACKGROUND_ROOT}{asset_id}.webp"),
        "live": {
            "id": id,
            "look": settings.look,
            "motion": settings.motion.as_str(),
        },
    })
}

/// `effectiveSceneBackground`: resolved background for the active slot or
/// active live background, or `None` when none is active.
pub fn effective_scene_background(registry: &BackgroundAssetRegistry) -> Option<Value> {
    let Some(active_slot_id) = registry.active_slot_id.as_deref() else {
        let live_id = registry.live.active_id.as_deref()?;
        return Some(live_scene_background(
            live_id,
            &live_background_settings(registry, live_id),
        ));
    };
    let slot = registry.slot(active_slot_id)?;
    if slot.status != IntrinsicSlotStatus::Ready {
        return None;
    }
    let asset = slot_asset(slot, registry)?;
    let managed_url = managed_url_for_asset(asset)?;
    let style = asset.style_defaults;
    Some(json!({
        "assetId": asset.id,
        "managedAssetPath": managed_url,
        "fit": style.fit.as_str(),
        "scale": number_value(style.scale),
        "offsetX": number_value(style.offset_x),
        "offsetY": number_value(style.offset_y),
        "blurPx": number_value(style.blur_px),
        "dimPercent": number_value(style.dim_percent),
        "saturationPercent": number_value(style.saturation_percent),
        "vignettePercent": number_value(style.vignette_percent),
        "visibilityPercent": number_value(style.visibility_percent),
    }))
}

/// `registryForCommittedLiveBackground`: updates `live` and clears
/// `active_slot_id` when the backend committed a live background. Returns
/// `None` if nothing in the registry changed.
pub fn registry_for_committed_live_background(
    registry: &BackgroundAssetRegistry,
    background: &Value,
) -> Option<BackgroundAssetRegistry> {
    let live = background.get("live")?.as_object()?;
    let id = live.get("id").and_then(Value::as_str)?;
    if !is_live_background_id(id) {
        return None;
    }
    let merged = json!({
        "look": live.get("look"),
        "motion": live.get("motion"),
        "dimPercent": background.get("dimPercent"),
        "visibilityPercent": background.get("visibilityPercent"),
    });
    let settings = normalize_live_settings(id, Some(&merged));
    let mut next = registry.clone();
    next.active_slot_id = None;
    next.live.active_id = Some(id.to_string());
    next.live.settings.insert(id.to_string(), settings);
    if next.active_slot_id == registry.active_slot_id && next.live == registry.live {
        None
    } else {
        Some(next)
    }
}

/// Syncs `active_slot_id` and `live` to match a committed scene background
/// (matching Electron's `use-studio.tsx` commit handler). Returns `Some(next)`
/// only when the registry actually changed.
pub fn registry_for_committed_background(
    registry: &BackgroundAssetRegistry,
    background: Option<&Value>,
) -> Option<BackgroundAssetRegistry> {
    if let Some(bg) = background
        && bg.get("live").is_some_and(Value::is_object)
    {
        return registry_for_committed_live_background(registry, bg);
    }
    let asset_id = background
        .and_then(|bg| bg.get("assetId"))
        .and_then(Value::as_str);
    let active_slot_id = asset_id.and_then(|id| {
        registry
            .slots
            .iter()
            .find(|slot| {
                slot.status == IntrinsicSlotStatus::Ready && slot.asset_id.as_deref() == Some(id)
            })
            .map(|slot| slot.id.clone())
    });
    if registry.active_slot_id == active_slot_id && registry.live.active_id.is_none() {
        return None;
    }
    let mut next = registry.clone();
    next.active_slot_id = active_slot_id;
    next.live.active_id = None;
    Some(next)
}

impl BackgroundLibrary for BackgroundAssetRegistry {
    fn unattended_import_slot(&self) -> Option<BackgroundTarget> {
        unattended_import_slot(self)
    }

    fn import_and_apply(&mut self, slot_id: &str, picture: &ManagedBackground, now: &str) -> bool {
        if self.slot(slot_id).is_none() {
            return false;
        }
        let asset = create_imported_asset(
            picture.id.clone(),
            picture.name.clone(),
            picture.asset_path.clone(),
            Some(picture.thumbnail_path.clone()),
            now.to_string(),
        );
        let imported = import_into_slot(self, slot_id, asset);
        *self = apply_slot(&imported, slot_id);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings_page::obs_import::{ObsImportPlan, with_obs_background};

    #[test]
    fn an_active_horizon_moves_to_its_looks_stand_in_with_its_choices() {
        let stored = |active: Value, look: &str| {
            let mut json = create_default_registry().to_json();
            json["live"] = json!({
                "activeId": active,
                "settings": {
                    "horizon": {
                        "look": look, "motion": "normal", "dimPercent": 35, "visibilityPercent": 30
                    },
                    "silk": { "look": "midnight" },
                },
            });
            reconcile_registry(Some(&json)).live
        };
        for (look, id, stand_in) in [
            ("silver-line", "smoke", "wisps"),
            ("orbit", "veils", "cold-veil"),
            ("coal-edge", "veils", "ember"),
        ] {
            let live = stored(json!("horizon"), look);
            assert_eq!(live.active_id.as_deref(), Some(id));
            let settings = &live.settings[id];
            assert_eq!(settings.look, stand_in);
            assert_eq!(settings.motion, LiveBackgroundMotion::Normal);
            assert_eq!(
                (settings.dim_percent, settings.visibility_percent),
                (35.0, 30.0)
            );
            assert_eq!(live.settings["silk"].look, "midnight");
            assert_eq!(live.settings.len(), 2);
        }
        // Picked in the first setup and never tuned: no look is stored.
        for settings in [json!({}), json!({ "horizon": { "dimPercent": 35 } })] {
            let mut json = create_default_registry().to_json();
            json["live"] = json!({ "activeId": "horizon", "settings": settings });
            let live = reconcile_registry(Some(&json)).live;
            assert_eq!(live.active_id.as_deref(), Some("smoke"));
            assert_eq!(live.settings["smoke"].look, "wisps");
        }
        // An id nobody ever shipped stays unknown.
        let mut json = create_default_registry().to_json();
        json["live"] = json!({ "activeId": "silk-x", "settings": {} });
        assert_eq!(reconcile_registry(Some(&json)).live.active_id, None);
        // One that was not on the scene leaves nothing behind.
        let idle = stored(Value::Null, "orbit");
        assert_eq!(idle.active_id, None);
        assert_eq!(idle.settings.keys().collect::<Vec<_>>(), ["silk"]);
    }

    #[test]
    fn default_registry_has_ten_curated_slots_and_matching_v2_json() {
        let registry = create_default_registry();
        assert_eq!(registry.version, 2);
        assert_eq!(registry.bundled_preset_version, 1);
        assert_eq!(registry.slots.len(), BACKGROUND_SLOT_COUNT);
        assert_eq!(registry.assets.len(), BACKGROUND_SLOT_COUNT);
        assert_eq!(registry.active_slot_id, None);
        assert_eq!(registry.live.active_id, None);

        let first = &registry.slots[0];
        assert_eq!(first.id, "bg-01");
        assert_eq!(first.default_label, "Code Demo");
        assert_eq!(first.asset_id.as_deref(), Some("builtin-bg-01"));
        assert_eq!(first.status, IntrinsicSlotStatus::Ready);

        let last = &registry.slots[9];
        assert_eq!(last.id, "bg-10");
        assert_eq!(last.default_label, "Focus");
        assert_eq!(last.asset_id.as_deref(), Some("builtin-bg-10"));

        let json = registry.to_json();
        assert_eq!(json["version"], 2);
        assert_eq!(json["bundledPresetVersion"], 1);
        assert_eq!(json["activeSlotId"], Value::Null);
        assert_eq!(json["live"]["activeId"], Value::Null);
        assert_eq!(json["slots"].as_array().unwrap().len(), 10);
        assert_eq!(
            json["assets"]["builtin-bg-01"]["styleDefaults"]["scale"],
            json!(100)
        );
        assert_eq!(
            json["assets"]["builtin-bg-01"]["assetPath"],
            "videorc-asset://background/code-demo.webp"
        );
    }

    /// Crossover fixture: loads an Electron-written `videorc.backgroundAssets`
    /// string (with renamed built-in + edited style, removed empty slot,
    /// imported slot, orphan asset, Vite built-in URLs, live settings) and
    /// verifies exact reconciliation and round-trip.
    #[test]
    fn reconciles_electron_written_v2_registry_fixture() {
        let electron_written = r#"{
            "version": 2,
            "slots": [
                { "id": "bg-01", "defaultLabel": "Code Demo", "assetId": "builtin-bg-01", "status": "ready" },
                { "id": "bg-02", "defaultLabel": "Product Launch", "assetId": "builtin-bg-02", "status": "ready" },
                { "id": "bg-03", "defaultLabel": "Tutorial", "assetId": null, "status": "empty" },
                { "id": "bg-04", "defaultLabel": "Livestream", "assetId": "builtin-bg-04", "status": "ready" },
                { "id": "bg-05", "defaultLabel": "Minimal Desk", "assetId": "imp-studio-wall", "status": "ready" },
                { "id": "bg-06", "defaultLabel": "Podcast", "assetId": "builtin-bg-06", "status": "ready" },
                { "id": "bg-07", "defaultLabel": "Webinar", "assetId": "builtin-bg-07", "status": "ready" },
                { "id": "bg-08", "defaultLabel": "Dark Mode", "assetId": "builtin-bg-08", "status": "ready" },
                { "id": "bg-09", "defaultLabel": "Light Mode", "assetId": "builtin-bg-09", "status": "ready" },
                { "id": "bg-10", "defaultLabel": "Focus", "assetId": "builtin-bg-10", "status": "ready" }
            ],
            "assets": {
                "builtin-bg-01": {
                    "id": "builtin-bg-01",
                    "name": "Morning Code",
                    "kind": "builtin",
                    "assetPath": "/assets/code-demo-AbC123.webp",
                    "thumbnailPath": "/assets/code-demo-AbC123.webp",
                    "status": "ready",
                    "styleDefaults": {
                        "fit": "fit",
                        "scale": 125,
                        "offsetX": -10,
                        "offsetY": 15,
                        "blurPx": 6,
                        "dimPercent": 25,
                        "saturationPercent": 110,
                        "vignettePercent": 30,
                        "visibilityPercent": 28
                    },
                    "createdAt": "2026-06-15T00:00:00.000Z",
                    "updatedAt": "2026-06-15T00:00:00.000Z"
                },
                "imp-studio-wall": {
                    "id": "imp-studio-wall",
                    "name": "Studio Wall",
                    "kind": "imported",
                    "assetPath": "videorc-asset://background/imp-studio-wall.png",
                    "thumbnailPath": "videorc-asset://background/imp-studio-wall.thumb.webp",
                    "status": "ready",
                    "styleDefaults": {
                        "fit": "fill",
                        "scale": 100,
                        "offsetX": 0,
                        "offsetY": 0,
                        "blurPx": 4,
                        "dimPercent": 10,
                        "saturationPercent": 100,
                        "vignettePercent": 0,
                        "visibilityPercent": 20
                    },
                    "createdAt": "2026-11-28T10:00:00.000Z",
                    "updatedAt": "2026-11-28T10:00:00.000Z"
                },
                "imp-orphan": {
                    "id": "imp-orphan",
                    "name": "Orphaned Upload",
                    "kind": "imported",
                    "assetPath": "videorc-asset://background/imp-orphan.png",
                    "status": "ready",
                    "styleDefaults": {},
                    "createdAt": "2026-11-20T10:00:00.000Z",
                    "updatedAt": "2026-11-20T10:00:00.000Z"
                }
            },
            "activeSlotId": "bg-05",
            "bundledPresetVersion": 1,
            "live": {
                "activeId": null,
                "settings": {
                    "silk": {
                        "look": "midnight",
                        "motion": "normal",
                        "dimPercent": 18,
                        "visibilityPercent": 30
                    }
                }
            }
        }"#;

        let stored = Value::String(electron_written.to_string());
        let registry = load_background_registry(Some(&stored));

        assert_eq!(registry.version, 2);
        assert_eq!(registry.slots.len(), 10);
        // Renamed built-in and its style survive; hashed Vite URL refreshes to managed URL.
        let bg01 = registry.assets.get("builtin-bg-01").unwrap();
        assert_eq!(bg01.name, "Morning Code");
        assert_eq!(
            bg01.asset_path.as_deref(),
            Some("videorc-asset://background/code-demo.webp")
        );
        assert_eq!(bg01.style_defaults.fit, BackgroundFit::Fit);
        assert_eq!(bg01.style_defaults.scale, 125.0);
        assert_eq!(bg01.style_defaults.blur_px, 6.0);
        assert_eq!(bg01.style_defaults.visibility_percent, 28.0);

        // Explicit v2 null slot stays empty.
        let bg03 = registry.slot("bg-03").unwrap();
        assert_eq!(bg03.asset_id, None);
        assert_eq!(bg03.status, IntrinsicSlotStatus::Empty);

        // Imported slot survives and is active.
        let bg05 = registry.slot("bg-05").unwrap();
        assert_eq!(bg05.asset_id.as_deref(), Some("imp-studio-wall"));
        assert_eq!(registry.active_slot_id.as_deref(), Some("bg-05"));
        assert_eq!(
            slot_display_status(bg05, &registry),
            BackgroundAssetSlotStatus::Active
        );
        assert_eq!(slot_name(bg05, &registry), "Studio Wall");

        // Orphan imported asset was pruned; unreferenced builtin-bg-03 remains available for Restore.
        assert!(!registry.assets.contains_key("imp-orphan"));
        assert!(registry.assets.contains_key("builtin-bg-03"));

        // Live settings survive normalization.
        let silk = live_background_settings(&registry, "silk");
        assert_eq!(silk.look, "midnight");
        assert_eq!(silk.motion, LiveBackgroundMotion::Normal);
        assert_eq!(silk.dim_percent, 18.0);
        assert_eq!(silk.visibility_percent, 30.0);

        // Effective scene background resolves to the active imported slot.
        let effective = effective_scene_background(&registry).unwrap();
        assert_eq!(effective["assetId"], "imp-studio-wall");
        assert_eq!(
            effective["managedAssetPath"],
            "videorc-asset://background/imp-studio-wall.png"
        );
        assert_eq!(effective["blurPx"], 4);

        // Round-trip back through JSON text preserves everything identically.
        let encoded = Value::String(serde_json::to_string(&registry.to_json()).unwrap());
        let reloaded = load_background_registry(Some(&encoded));
        assert_eq!(reloaded, registry);
    }

    #[test]
    fn remove_restore_import_and_replace_targets_match_electron() {
        let base = create_default_registry();
        // Full fresh profile -> Replace dialog preselecting last slot (bg-10).
        assert_eq!(
            background_import_target(&base),
            Some(BackgroundImportTarget::Replace {
                preselected_slot_id: "bg-10".into(),
            })
        );
        // When bg-04 is active, Replace preselects bg-04.
        let active = apply_slot(&base, "bg-04");
        assert_eq!(
            background_import_target(&active),
            Some(BackgroundImportTarget::Replace {
                preselected_slot_id: "bg-04".into(),
            })
        );
        // Removing an unapplied builtin does not need confirmation; active does.
        assert!(!remove_slot_needs_confirm(&active, "bg-03", None));
        assert!(remove_slot_needs_confirm(&active, "bg-04", None));
        assert!(remove_slot_needs_confirm(
            &active,
            "bg-02",
            Some("builtin-bg-02")
        ));

        // Remove bg-03 -> empty slot becomes first import target.
        let removed = remove_slot_asset(&active, "bg-03");
        assert_eq!(first_empty_slot_id(&removed).as_deref(), Some("bg-03"));
        assert_eq!(
            background_import_target(&removed),
            Some(BackgroundImportTarget::Slot {
                slot_id: "bg-03".into(),
            })
        );

        // Restore default brings builtin-bg-03 back.
        let restored = restore_slot_default(&removed, "bg-03");
        assert_eq!(
            restored.slot("bg-03").unwrap().asset_id.as_deref(),
            Some("builtin-bg-03")
        );
        assert_eq!(
            restored.slot("bg-03").unwrap().status,
            IntrinsicSlotStatus::Ready
        );

        // Import into bg-03, then verify imported removal needs confirmation.
        let imported_asset = create_imported_asset(
            "custom-1",
            "Brick Wall",
            "videorc-asset://background/custom-1.png",
            None,
            "2026-11-29T00:00:00Z",
        );
        let with_import = import_into_slot(&removed, "bg-03", imported_asset);
        assert!(remove_slot_needs_confirm(&with_import, "bg-03", None));
        assert_eq!(
            slot_name(with_import.slot("bg-03").unwrap(), &with_import),
            "Brick Wall"
        );
    }

    #[test]
    fn obs_background_library_trait_picks_slot_and_applies() {
        let mut registry = create_default_registry();
        // Full registry -> unattended picks last builtin (bg-10) and names it.
        let target = BackgroundLibrary::unattended_import_slot(&registry).unwrap();
        assert_eq!(target.slot_id, "bg-10");
        assert_eq!(target.replaces.as_deref(), Some("Focus"));

        let picture =
            ManagedBackground::from_files("obs-bg", "OBS Backdrop", "obs-bg.png", "obs-bg.webp");
        let plan = ObsImportPlan {
            sources: Map::new(),
            layout_preset: "screen_only",
            camera_transform: None,
            camera_aspect: None,
            video: (1920.0, 1080.0, 30.0),
            microphone_gain_db: None,
            microphone_muted: None,
            system_audio_enabled: None,
            output_directory: None,
            stream: None,
            background_asset: Some(picture),
            background_slot_id: Some("bg-10".into()),
            report: Vec::new(),
        };
        assert!(with_obs_background(
            &mut registry,
            &plan,
            "2026-11-29T09:00:00Z"
        ));
        assert_eq!(registry.active_slot_id.as_deref(), Some("bg-10"));
        assert_eq!(
            registry.slot("bg-10").unwrap().asset_id.as_deref(),
            Some("obs-bg")
        );
        assert_eq!(registry.live.active_id, None);
    }

    #[test]
    fn live_and_committed_background_sync_keeps_one_background_active() {
        let base = create_default_registry();
        let with_live = apply_live_background(&base, "silk");
        assert_eq!(with_live.active_slot_id, None);
        assert_eq!(with_live.live.active_id.as_deref(), Some("silk"));

        let live_bg = effective_scene_background(&with_live).unwrap();
        assert_eq!(live_bg["assetId"], "live-silk-satin");
        assert_eq!(live_bg["live"]["id"], "silk");

        // Committing a picture slot switches activeSlotId and clears live.
        let pic_bg = json!({
            "assetId": "builtin-bg-02",
            "managedAssetPath": "videorc-asset://background/product-launch.webp",
            "fit": "fill",
            "scale": 100
        });
        let synced = registry_for_committed_background(&with_live, Some(&pic_bg)).unwrap();
        assert_eq!(synced.active_slot_id.as_deref(), Some("bg-02"));
        assert_eq!(synced.live.active_id, None);

        // Committing the same picture again is a no-op.
        assert_eq!(
            registry_for_committed_background(&synced, Some(&pic_bg)),
            None
        );

        // Committing null clears activeSlotId.
        let cleared = registry_for_committed_background(&synced, None).unwrap();
        assert_eq!(cleared.active_slot_id, None);
        assert_eq!(cleared.live.active_id, None);
    }
}
