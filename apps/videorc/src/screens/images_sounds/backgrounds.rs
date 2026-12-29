//! Background-slot gallery tiles, Adjust-style popover, and "Replace which
//! background?" dialog (issue #2681; parity P588, P1293, P1294).

use std::collections::BTreeSet;
use std::path::Path;

use gpui::{
    Anchor, AnyElement, Context, Entity, KeyDownEvent, ObjectFit, SharedString, Window, div, img,
    linear_color_stop, linear_gradient, prelude::*, px,
};
use serde_json::Value;
use videorc_app_core::assets::{
    self, BACKGROUND_STYLE_FIELDS, BackgroundAsset, BackgroundAssetKind, BackgroundAssetRegistry,
    BackgroundAssetSlot, BackgroundAssetSlotStatus, BackgroundFit, BackgroundStyle,
    BackgroundStylePatch, LIVE_BACKGROUND_MOTION_OPTIONS, LiveBackgroundMotion,
    LiveBackgroundSettings, LiveBackgroundSettingsPatch, NumericStyleField,
    default_background_style, live_background_has_motion, live_background_looks,
    live_background_shown_look, live_background_style_fields, normalize_live_settings,
    resolve_asset_disk_path, slot_asset, slot_display_status, slot_name,
};
use videorc_app_core::studio::camera_background_view::{
    CAMERA_PICTURE_TURNS_OFF, ChoiceId, ON_CAMERA_BADGE, PICTURE_UNAVAILABLE,
    USE_AS_CAMERA_BACKGROUND, choice_id, picture_file, picture_leaving_with_slot,
    use_as_camera_background_reason,
};
use videorc_kit::badge::{Badge, BadgeVariant};
use videorc_kit::button::{Button, ButtonSize, ButtonVariant};
use videorc_kit::dialog::{Dialog, DialogSize};
use videorc_kit::icon::{IconName, icon};
use videorc_kit::kebab_menu::{KEBAB_HOST, KebabMenu, KebabMenuItem, KebabReveal};
use videorc_kit::label::{Label, static_text_with_id};
use videorc_kit::media_card::MediaCard;
use videorc_kit::page::Gallery;
use videorc_kit::popover::Popover;
use videorc_kit::power_slider::PowerSlider;
use videorc_kit::segmented_control::{Segment, SegmentedControl};
use videorc_kit::select::Select;
use videorc_kit::slider::{SliderEvent, SliderState};
use videorc_kit::theme::{Appearance, hsla, with_alpha};
use videorc_kit::tokens::{Theme, radius};

use super::images::ImagesPanel;
use crate::app::thumbnails::{TILE_EDGE, thumbnail};

/// An imported image waiting for the streamer to choose which full slot it
/// replaces (`PendingBackgroundReplace` in `background-replace-dialog.tsx`).
#[derive(Debug, Clone)]
pub(super) struct PendingBackgroundReplace {
    pub asset: BackgroundAsset,
    pub chosen_slot_id: String,
}

/// Plan 264 C1: what Images' camera door ("Use as camera background" in a
/// picture tile's ⋯, and the "On camera" badge) knows about the selected
/// camera: whether there is one, its Background, why it can't get an effect
/// now and the platform (the stage runs on macOS first).
#[derive(Debug, Clone, Default, PartialEq)]
pub(super) struct CameraDoor {
    pub camera_selected: bool,
    pub background: Value,
    pub effects_lock: Option<&'static str>,
    pub platform: &'static str,
    /// Plan 264 C2: the pictures any camera shows (not only the selected
    /// one), so Remove and Replace can warn before turning them off.
    pub pictures_in_use: BTreeSet<String>,
}

impl CameraDoor {
    /// Plan 264 C2: some camera shows this picture as its Background.
    pub fn in_use(&self, asset_id: &str) -> bool {
        self.pictures_in_use.contains(asset_id)
    }

    /// The selected camera's Background is this picture.
    pub fn on_camera(&self, asset_id: &str) -> bool {
        self.camera_selected
            && choice_id(&self.background) == Some(ChoiceId::Image(asset_id.to_string()))
    }

    /// Why "Use as camera background" waits for this picture, or none.
    pub fn reason(&self, asset_id: &str) -> Option<&'static str> {
        use_as_camera_background_reason(
            &self.background,
            asset_id,
            self.camera_selected,
            self.effects_lock,
            Some(self.platform),
        )
    }
}

/// Which background the Adjust-style popover is currently editing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum StyleTarget {
    Asset(String),
    WorkingScene,
}

/// Radio-group arrow keys (`radioStep` in `background-replace-dialog.tsx:28`).
pub(super) fn radio_step(index: usize, count: usize, key: &str) -> Option<usize> {
    if count == 0 {
        return None;
    }
    match key {
        "right" | "down" => Some((index + 1) % count),
        "left" | "up" => Some((index + count - 1) % count),
        "home" => Some(0),
        "end" => Some(count - 1),
        _ => None,
    }
}

/// Exact Electron copy for the P1293 remove confirmation dialog
/// (`tabs/assets-tab.tsx:310-323`).
/// Plan 264 C2: `builtin` (a curated picture, asked only when a camera
/// shows it) says nothing is deleted from the computer.
pub(super) fn remove_background_confirm_copy(
    applied: bool,
    builtin: bool,
    name: &str,
) -> (String, &'static str) {
    if applied {
        (
            assets::REMOVE_APPLIED_TITLE.to_string(),
            assets::REMOVE_APPLIED_DESCRIPTION,
        )
    } else {
        let label = if name.trim().is_empty() {
            "this background"
        } else {
            name
        };
        (
            format!("{}{label}?", assets::REMOVE_TITLE_PREFIX),
            if builtin {
                assets::REMOVE_BUILTIN_SLOT_DESCRIPTION
            } else {
                assets::REMOVE_SLOT_DESCRIPTION
            },
        )
    }
}

/// Exact Electron description for the P588 / P1294 Replace dialog
/// (`background-replace-dialog.tsx:108-111`).
pub(super) fn replace_dialog_description(asset_name: &str) -> String {
    format!("All ten slots are in use, so \"{asset_name}\" takes the place of the one you pick.")
}

/// Plan 264 C2: `description`, with the camera line after it when a camera
/// shows the picture that goes.
pub(super) fn replace_with_camera_line(description: String, camera: bool) -> String {
    if camera {
        format!("{description} {CAMERA_PICTURE_TURNS_OFF}")
    } else {
        description
    }
}

/// Exact Electron confirm button label (`background-replace-dialog.tsx:163`).
pub(super) fn replace_confirm_label(slot_name: Option<&str>) -> String {
    format!(
        "{}{}",
        assets::REPLACE_PREFIX,
        slot_name.unwrap_or("background")
    )
}

/// Owned `SliderState` entities for the 8 numeric background-style fields.
pub(super) struct BackgroundStyleSliders {
    entries: Vec<(NumericStyleField, Entity<SliderState>, bool)>,
    pub target: StyleTarget,
}

impl BackgroundStyleSliders {
    pub fn new(cx: &mut Context<ImagesPanel>) -> Self {
        let defaults = default_background_style();
        let mut entries = Vec::with_capacity(BACKGROUND_STYLE_FIELDS.len());
        for (idx, spec) in BACKGROUND_STYLE_FIELDS.iter().enumerate() {
            let default_value = defaults.get(spec.field) as f32;
            let slider = cx.new(|_| {
                SliderState::new()
                    .min(spec.min as f32)
                    .max(spec.max as f32)
                    .step(1.0)
                    .default_value(default_value)
            });
            let field = spec.field;
            cx.subscribe(&slider, move |panel, _, event: &SliderEvent, cx| {
                let value = match event {
                    SliderEvent::Change(v) | SliderEvent::Release(v) => f64::from(v.end()),
                };
                let dragging = matches!(event, SliderEvent::Change(_));
                if let Some(sliders) = panel.style_sliders.as_mut()
                    && let Some(entry) = sliders.entries.get_mut(idx)
                {
                    entry.2 = dragging;
                }
                if matches!(event, SliderEvent::Release(_)) {
                    let target = panel
                        .style_sliders
                        .as_ref()
                        .map(|sliders| sliders.target.clone());
                    if let Some(target) = target {
                        panel.apply_style_patch(
                            target,
                            BackgroundStylePatch::field(field, value),
                            cx,
                        );
                    }
                }
                cx.notify();
            })
            .detach();
            entries.push((field, slider, false));
        }
        Self {
            entries,
            target: StyleTarget::WorkingScene,
        }
    }

    pub fn sync(
        &mut self,
        target: StyleTarget,
        style: BackgroundStyle,
        window: &mut Window,
        cx: &mut Context<ImagesPanel>,
    ) {
        let switched = self.target != target;
        self.target = target;
        for (field, slider, dragging) in &mut self.entries {
            if switched {
                *dragging = false;
            }
            if !*dragging {
                let wanted = style.get(*field) as f32;
                slider.update(cx, |state, cx| {
                    if (state.value().end() - wanted).abs() >= 0.5 {
                        state.set_value(wanted, window, cx);
                    }
                });
            }
        }
    }

    pub fn state_for(&self, field: NumericStyleField) -> Option<&Entity<SliderState>> {
        self.entries
            .iter()
            .find(|(entry_field, _, _)| *entry_field == field)
            .map(|(_, state, _)| state)
    }
}

/// One live background's Visibility or Dim, as stored.
pub(super) fn live_field(settings: &LiveBackgroundSettings, field: NumericStyleField) -> f64 {
    match field {
        NumericStyleField::VisibilityPercent => settings.visibility_percent,
        NumericStyleField::DimPercent => settings.dim_percent,
        _ => 0.0,
    }
}

/// The patch a Visibility or Dim slider sends (`onChange({ [field.key]: next })`).
pub(super) fn live_field_patch(
    field: NumericStyleField,
    value: f64,
) -> LiveBackgroundSettingsPatch {
    match field {
        NumericStyleField::VisibilityPercent => LiveBackgroundSettingsPatch {
            visibility_percent: Some(value),
            ..Default::default()
        },
        NumericStyleField::DimPercent => LiveBackgroundSettingsPatch {
            dim_percent: Some(value),
            ..Default::default()
        },
        _ => LiveBackgroundSettingsPatch::default(),
    }
}

/// Motion's segment value to the stored choice.
pub(super) fn live_motion(value: &str) -> Option<LiveBackgroundMotion> {
    match value {
        "calm" => Some(LiveBackgroundMotion::Calm),
        "normal" => Some(LiveBackgroundMotion::Normal),
        _ => None,
    }
}

/// The Visibility and Dim sliders of one live background's Adjust style
/// (plan 190 D8). Each live background keeps its own, so an edit to one
/// that isn't on the scene is only remembered for its next click.
pub(super) struct LiveStyleSliders {
    entries: Vec<(NumericStyleField, Entity<SliderState>, bool)>,
}

impl LiveStyleSliders {
    pub fn new(live_id: &'static str, cx: &mut Context<ImagesPanel>) -> Self {
        let defaults = normalize_live_settings(live_id, None);
        let mut entries = Vec::new();
        for (idx, spec) in live_background_style_fields().into_iter().enumerate() {
            let default_value = live_field(&defaults, spec.field) as f32;
            let slider = cx.new(|_| {
                SliderState::new()
                    .min(spec.min as f32)
                    .max(spec.max as f32)
                    .step(1.0)
                    .default_value(default_value)
            });
            let field = spec.field;
            cx.subscribe(&slider, move |panel, _, event: &SliderEvent, cx| {
                let value = match event {
                    SliderEvent::Change(v) | SliderEvent::Release(v) => f64::from(v.end()),
                };
                if let Some(sliders) = panel.live_style.get_mut(live_id)
                    && let Some(entry) = sliders.entries.get_mut(idx)
                {
                    entry.2 = matches!(event, SliderEvent::Change(_));
                }
                if matches!(event, SliderEvent::Release(_)) {
                    panel.apply_live_style_patch(live_id, live_field_patch(field, value), cx);
                }
                cx.notify();
            })
            .detach();
            entries.push((field, slider, false));
        }
        Self { entries }
    }

    /// Follows the stored choices, except a slider being dragged.
    pub fn sync(
        &mut self,
        settings: &LiveBackgroundSettings,
        window: &mut Window,
        cx: &mut Context<ImagesPanel>,
    ) {
        for (field, slider, dragging) in &mut self.entries {
            if *dragging {
                continue;
            }
            let wanted = live_field(settings, *field) as f32;
            slider.update(cx, |state, cx| {
                if (state.value().end() - wanted).abs() >= 0.5 {
                    state.set_value(wanted, window, cx);
                }
            });
        }
    }
}

/// "Adjust style" for one live background (`LiveBackgroundStylePopover`,
/// `live-backgrounds-group.tsx:208`): Look, Motion, Visibility and Dim, and
/// why the one on the scene shows a still frame. On a tile and in the "In
/// this scene" row, while live or not.
#[allow(clippy::too_many_arguments)]
pub(super) fn live_background_style_popover(
    popover_id: SharedString,
    live_id: &'static str,
    name: SharedString,
    settings: &LiveBackgroundSettings,
    still_line: Option<&'static str>,
    disabled: bool,
    t: &Theme,
    panel: Entity<ImagesPanel>,
    sliders: &LiveStyleSliders,
) -> Popover {
    let trigger = Button::new(SharedString::from(format!("{popover_id}-trigger")))
        .variant(ButtonVariant::Ghost)
        .size(ButtonSize::Icon)
        .disabled(disabled)
        .accessibility_label(format!("Adjust style for {name}"))
        .tooltip(assets::ADJUST_STYLE)
        .child(icon(IconName::SlidersHorizontal, 16., hsla(t.foreground)));
    let look = live_background_shown_look(live_id, &settings.look).unwrap_or_default();
    let motion = settings.motion.as_str();
    let defaults = normalize_live_settings(live_id, None);
    let slider_states: Vec<(NumericStyleField, Entity<SliderState>)> = sliders
        .entries
        .iter()
        .map(|(field, state, _)| (*field, state.clone()))
        .collect();
    let id_prefix = popover_id.clone();
    let muted = hsla(t.muted_foreground);

    Popover::new(popover_id)
        .trigger(trigger)
        .anchor(Anchor::TopRight)
        .width(320.)
        .content(move |_, _| {
            let look_panel = panel.clone();
            let mut look_select = Select::new(SharedString::from(format!("{id_prefix}-look")))
                .accessibility_label(assets::LIVE_LOOK)
                .full_width(true)
                .disabled(disabled)
                .value(Some(SharedString::from(look)))
                .on_change(move |value, _, cx| {
                    let look = value.to_string();
                    look_panel.update(cx, |panel, cx| {
                        panel.apply_live_style_patch(
                            live_id,
                            LiveBackgroundSettingsPatch {
                                look: Some(look),
                                ..Default::default()
                            },
                            cx,
                        );
                    });
                });
            let looks = live_background_looks(live_id);
            for (value, label) in looks {
                look_select = look_select.option(*value, *label);
            }

            let motion_panel = panel.clone();
            let mut motion_control =
                SegmentedControl::new(SharedString::from(format!("{id_prefix}-motion")))
                    .accessibility_label(assets::LIVE_MOTION)
                    .full(true)
                    .disabled(disabled)
                    .value(Some(motion))
                    .on_change(move |value, _, cx| {
                        if let Some(motion) = live_motion(value.as_ref()) {
                            motion_panel.update(cx, |panel, cx| {
                                panel.apply_live_style_patch(
                                    live_id,
                                    LiveBackgroundSettingsPatch {
                                        motion: Some(motion),
                                        ..Default::default()
                                    },
                                    cx,
                                );
                            });
                        }
                    });
            for (value, label) in LIVE_BACKGROUND_MOTION_OPTIONS {
                motion_control = motion_control.option(Segment::new(value, label));
            }

            let mut body = div()
                .flex()
                .flex_col()
                .gap(px(12.))
                // A single look leaves nothing to choose.
                .when(looks.len() > 1, |body| {
                    body.child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(6.))
                            .child(Label::new(assets::LIVE_LOOK))
                            .child(look_select),
                    )
                })
                .when(live_background_has_motion(live_id), |body| {
                    body.child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(6.))
                            .child(Label::new(assets::LIVE_MOTION))
                            .child(motion_control),
                    )
                });
            for (spec, (field, state)) in live_background_style_fields()
                .iter()
                .zip(slider_states.iter())
            {
                let panel = panel.clone();
                let field = *field;
                let mut slider = PowerSlider::new(
                    SharedString::from(format!("{id_prefix}-slider-{}", spec.label)),
                    spec.label,
                    state,
                )
                .step(1.0)
                .default_value(live_field(&defaults, field) as f32)
                .disabled(disabled)
                .on_reset(move |reset_value, _, cx| {
                    panel.update(cx, |panel, cx| {
                        panel.apply_live_style_patch(
                            live_id,
                            live_field_patch(field, f64::from(reset_value)),
                            cx,
                        );
                    });
                });
                if let Some(suffix) = spec.suffix {
                    slider = slider.suffix(suffix);
                }
                body = body.child(slider);
            }
            if let Some(line) = still_line {
                // `text-meta text-muted-foreground`, an accessible node.
                body = body.child(
                    div()
                        .text_size(px(12.))
                        .line_height(px(16.))
                        .text_color(muted)
                        .child(static_text_with_id(
                            SharedString::from(format!("{id_prefix}-still")),
                            line,
                        )),
                );
            }
            body
        })
}

pub(super) fn status_badge(status: BackgroundAssetSlotStatus) -> (&'static str, BadgeVariant) {
    match status {
        BackgroundAssetSlotStatus::Empty => (assets::STATUS_EMPTY, BadgeVariant::Outline),
        BackgroundAssetSlotStatus::Ready => (assets::STATUS_READY, BadgeVariant::Default),
        BackgroundAssetSlotStatus::Active => (assets::STATUS_ACTIVE, BadgeVariant::Default),
        BackgroundAssetSlotStatus::MissingFile => (assets::STATUS_MISSING, BadgeVariant::Warning),
        BackgroundAssetSlotStatus::Unsupported => {
            (assets::STATUS_UNSUPPORTED, BadgeVariant::Destructive)
        }
    }
}

/// "Adjust style" popover for the active slot or the "In this scene" row
/// (`BackgroundStylePopover` in `tabs/assets-tab.tsx:532-588`).
#[allow(clippy::too_many_arguments)]
pub(super) fn background_style_popover(
    popover_id: SharedString,
    name: SharedString,
    style: BackgroundStyle,
    target: StyleTarget,
    disabled: bool,
    t: &Theme,
    panel: Entity<ImagesPanel>,
    sliders: &BackgroundStyleSliders,
) -> Popover {
    let trigger = Button::new(SharedString::from(format!("{popover_id}-trigger")))
        .variant(ButtonVariant::Ghost)
        .size(ButtonSize::Icon)
        .disabled(disabled)
        .accessibility_label(format!("Adjust style for {name}"))
        .tooltip(assets::ADJUST_STYLE)
        .child(icon(IconName::SlidersHorizontal, 16., hsla(t.foreground)));

    let slider_states: Vec<(NumericStyleField, Entity<SliderState>)> = BACKGROUND_STYLE_FIELDS
        .iter()
        .filter_map(|spec| {
            sliders
                .state_for(spec.field)
                .map(|state| (spec.field, state.clone()))
        })
        .collect();
    let defaults = default_background_style();
    let fit_value = style.fit;
    let id_prefix = popover_id.clone();

    Popover::new(popover_id)
        .trigger(trigger)
        .anchor(Anchor::TopRight)
        .width(320.)
        .content(move |_, _| {
            let fit_panel = panel.clone();
            let fit_target = target.clone();
            let fit_control = SegmentedControl::new(SharedString::from(format!("{id_prefix}-fit")))
                .accessibility_label(assets::FIT)
                .full(true)
                .disabled(disabled)
                .value(Some(fit_value.as_str()))
                .option(Segment::new("fill", assets::FIT_FILL))
                .option(Segment::new("fit", assets::FIT_FIT))
                .option(Segment::new("stretch", assets::FIT_STRETCH))
                .on_change(move |value, _, cx| {
                    if let Some(fit) = BackgroundFit::parse(value.as_ref()) {
                        let target = fit_target.clone();
                        fit_panel.update(cx, |panel, cx| {
                            panel.apply_style_patch(target, BackgroundStylePatch::fit(fit), cx);
                        });
                    }
                });

            let mut body = div().flex().flex_col().gap(px(12.)).child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(Label::new(assets::FIT))
                    .child(fit_control),
            );

            for (spec, (_, state)) in BACKGROUND_STYLE_FIELDS.iter().zip(slider_states.iter()) {
                let panel = panel.clone();
                let target = target.clone();
                let field = spec.field;
                let default_value = defaults.get(field) as f32;
                let mut slider = PowerSlider::new(
                    SharedString::from(format!("{id_prefix}-slider-{}", spec.label)),
                    spec.label,
                    state,
                )
                .step(1.0)
                .bipolar(spec.bipolar)
                .default_value(default_value)
                .disabled(disabled)
                .on_reset(move |reset_value, _, cx| {
                    let target = target.clone();
                    panel.update(cx, |panel, cx| {
                        panel.apply_style_patch(
                            target,
                            BackgroundStylePatch::field(field, f64::from(reset_value)),
                            cx,
                        );
                    });
                });
                if let Some(suffix) = spec.suffix {
                    slider = slider.suffix(suffix);
                }
                body = body.child(slider);
            }
            body
        })
}

/// Renders one slot tile in the 10-slot Images gallery (`PresetTile` in
/// `tabs/assets-tab.tsx:350-528`).
#[allow(clippy::too_many_arguments)]
pub(super) fn background_slot_tile(
    slot: &BackgroundAssetSlot,
    registry: &BackgroundAssetRegistry,
    bundled_dir: &Path,
    imported_dir: &Path,
    offline: bool,
    importing: bool,
    pending_slot_or_asset: Option<&str>,
    t: &Theme,
    panel: Entity<ImagesPanel>,
    sliders: Option<&BackgroundStyleSliders>,
    camera: &CameraDoor,
) -> AnyElement {
    let asset = slot_asset(slot, registry);
    let status = slot_display_status(slot, registry);
    let name = slot_name(slot, registry).to_string();
    let active = status == BackgroundAssetSlotStatus::Active;
    let slot_id = slot.id.clone();
    let pending = pending_slot_or_asset.is_some_and(|pending| {
        pending == slot.id || asset.is_some_and(|asset| asset.id == pending)
    });

    let disk_path =
        asset.and_then(|asset| resolve_asset_disk_path(asset, bundled_dir, imported_dir));
    let picture = disk_path
        .as_ref()
        .filter(|path| path.is_file() && status != BackgroundAssetSlotStatus::MissingFile)
        .cloned()
        .map(|path| thumbnail(path, TILE_EDGE));
    let pictured = picture.is_some();

    let tile_label = match status {
        BackgroundAssetSlotStatus::Empty => format!("Import into {name}"),
        BackgroundAssetSlotStatus::Active => format!("Remove {name} from the scene"),
        _ => format!("Apply {name} to the scene"),
    };

    let click_panel = panel.clone();
    let click_slot_id = slot_id.clone();
    let click_empty = status == BackgroundAssetSlotStatus::Empty;
    let card_disabled = offline || pending_slot_or_asset.is_some() || (click_empty && importing);

    let mut card = MediaCard::new(SharedString::from(format!("bg-slot-{slot_id}")))
        .relative()
        .size_full()
        .overflow_hidden()
        .rounded(px(radius::ROW))
        .bg(hsla(t.muted))
        .selected(active)
        .disabled(card_disabled)
        .accessibility_label(tile_label)
        .on_click(move |_, window, cx| {
            let slot_id = click_slot_id.clone();
            click_panel.update(cx, |panel, cx| {
                if click_empty {
                    panel.import_background(Some(slot_id), window, cx);
                } else if active {
                    panel.apply_background_slot(None, cx);
                } else {
                    panel.apply_background_slot(Some(slot_id), cx);
                }
            });
        });

    if let Some(picture) = picture {
        card = card.child(
            img(picture)
                .absolute()
                .inset_0()
                .size_full()
                .object_fit(ObjectFit::Cover),
        );
    } else if status == BackgroundAssetSlotStatus::Empty {
        card = card.child(div().absolute().top(px(8.)).left(px(8.)).child(icon(
            IconName::UploadSimple,
            18.,
            hsla(with_alpha(t.muted_foreground, 0.45)),
        )));
    } else {
        let fallback_icon = match status {
            BackgroundAssetSlotStatus::MissingFile => icon(IconName::Warning, 24., hsla(t.warning)),
            _ => icon(
                IconName::ImageSquare,
                24.,
                hsla(with_alpha(t.muted_foreground, 0.45)),
            ),
        };
        card = card.child(
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .child(fallback_icon),
        );
    }

    let mut strip = picture_name_strip(name.clone(), pictured, NAME_FEATHER_PX, t)
        .absolute()
        .left_0()
        .right_0()
        .bottom_0()
        .gap(px(4.))
        .px(px(8.));

    // The status badge goes last, after the actions: hidden, the ⋯ is only
    // transparent and keeps its width, so a badge placed before it would
    // sit in from the band's end. Last, it sits flush at the strip's 8 px inset,
    // where a Live tile's tag sits, and the actions show to its left.
    let status_tag = (!matches!(
        status,
        BackgroundAssetSlotStatus::Ready | BackgroundAssetSlotStatus::Active
    ))
    .then(|| {
        let (badge_label, badge_variant) = status_badge(status);
        div().flex_none().child(
            Badge::new(badge_label)
                .variant(badge_variant)
                .when(pictured, |badge| badge.appearance(picture_chrome())),
        )
    });

    if let Some(asset) = asset {
        // Shown with the actions: always while the slot is in use, else on
        // hover.
        let chip = strip_control_chip(t);
        let mut actions = div()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(2.))
            .rounded(px(radius::CHIP))
            .when(pictured && active, |actions| actions.bg(chip))
            .when(pictured && !active, |actions| {
                actions.group_hover(KEBAB_HOST, move |style| style.bg(chip))
            });
        if active && let Some(sliders) = sliders {
            actions = actions.child(background_style_popover(
                SharedString::from(format!("bg-style-{slot_id}")),
                SharedString::from(name.clone()),
                asset.style_defaults,
                StyleTarget::Asset(asset.id.clone()),
                offline,
                t,
                panel.clone(),
                sliders,
            ));
        }

        let asset_id = asset.id.clone();
        let asset_name = asset.name.clone();
        let reveal_path = (asset.kind == BackgroundAssetKind::Imported)
            .then(|| disk_path.filter(|path| path.is_file()))
            .flatten();

        // Plan 264 C1: the picture behind the person on the camera only;
        // the scene's background (and so the screen) stays as it is.
        // The slot's status is not enough: a reloaded registry reads every
        // filled slot as ready, so the copy itself must be on disk.
        let camera_reason = if matches!(
            status,
            BackgroundAssetSlotStatus::Ready | BackgroundAssetSlotStatus::Active
        ) && picture_file(asset, bundled_dir, imported_dir).is_some()
        {
            camera.reason(&asset_id)
        } else {
            Some(PICTURE_UNAVAILABLE)
        };
        let mut camera_item = KebabMenuItem::new("use-on-camera", USE_AS_CAMERA_BACKGROUND, {
            let panel = panel.clone();
            let asset_id = asset_id.clone();
            move |_, cx| {
                let asset_id = asset_id.clone();
                panel.update(cx, |panel, cx| {
                    panel.use_as_camera_background(asset_id, cx);
                });
            }
        })
        .icon(|color| icon(IconName::VideoCamera, 14., color))
        .disabled(offline || camera_reason.is_some());
        if let Some(reason) = camera_reason {
            camera_item = camera_item.disabled_reason(reason);
        }
        let rename_item = KebabMenuItem::new("rename", assets::RENAME_ELLIPSIS, {
            let panel = panel.clone();
            let asset_id = asset_id.clone();
            let asset_name = asset_name.clone();
            move |window, cx| {
                let asset_id = asset_id.clone();
                let asset_name = asset_name.clone();
                panel.update(cx, |panel, cx| {
                    panel.open_rename_background(asset_id, asset_name, window, cx);
                });
            }
        })
        .icon(|color| icon(IconName::PencilSimple, 14., color))
        .disabled(offline);
        let replace_item = KebabMenuItem::new("replace", "Replace image…", {
            let panel = panel.clone();
            let slot_id = slot_id.clone();
            move |window, cx| {
                let slot_id = slot_id.clone();
                panel.update(cx, |panel, cx| {
                    panel.request_replace_background_image(slot_id, window, cx);
                });
            }
        })
        .icon(|color| icon(IconName::ArrowsClockwise, 14., color))
        .disabled(offline || importing);
        let reveal_disabled = reveal_path.is_none();
        let reveal_item = KebabMenuItem::new(
            "reveal",
            videorc_app_core::notices::reveal_in_file_manager_label(),
            move |_, cx| {
                if let Some(path) = &reveal_path {
                    cx.reveal_path(path);
                }
            },
        )
        .icon(|color| icon(IconName::FolderOpen, 14., color))
        .disabled(reveal_disabled);
        let reset_item = KebabMenuItem::new("reset-style", "Reset style to defaults", {
            let panel = panel.clone();
            let asset_id = asset_id.clone();
            move |_, cx| {
                let asset_id = asset_id.clone();
                panel.update(cx, |panel, cx| {
                    panel.reset_background_style(asset_id, cx);
                });
            }
        })
        .icon(|color| icon(IconName::ArrowCounterClockwise, 14., color))
        .disabled(offline);
        let remove_item = KebabMenuItem::new("remove", "Remove", {
            let panel = panel.clone();
            let slot_id = slot_id.clone();
            move |window, cx| {
                let slot_id = slot_id.clone();
                panel.update(cx, |panel, cx| {
                    panel.request_remove_background_slot(slot_id, window, cx);
                });
            }
        })
        .icon(|color| icon(IconName::Trash, 14., color))
        .destructive(true)
        .disabled(offline);

        actions = actions.child(
            KebabMenu::new(
                SharedString::from(format!("bg-actions-{slot_id}")),
                vec![
                    camera_item,
                    rename_item,
                    replace_item,
                    reveal_item,
                    reset_item,
                    remove_item,
                ],
            )
            .label(format!("Actions for {name}"))
            .disabled(offline)
            .reveal(if active {
                KebabReveal::Always
            } else {
                KebabReveal::Hover
            }),
        );
        strip = strip.child(actions);
    }
    let strip = strip.children(status_tag);

    let mut wrapper = div()
        .group(KEBAB_HOST)
        .relative()
        .w_full()
        .min_w(px(0.))
        .aspect_ratio(16. / 9.)
        .overflow_hidden()
        .rounded(px(radius::ROW))
        .child(card);

    let on_camera = asset.is_some_and(|asset| camera.on_camera(&asset.id));
    if active || pending || on_camera {
        let mut badges = div()
            .absolute()
            .top(px(6.))
            .left(px(6.))
            .flex()
            .items_center()
            .gap(px(4.));
        if active || pending {
            badges = badges.child(
                Badge::new(if pending {
                    "Applying…"
                } else {
                    assets::STATUS_ACTIVE
                })
                .variant(if pending {
                    BadgeVariant::Outline
                } else {
                    BadgeVariant::Default
                }),
            );
        }
        if on_camera {
            badges = badges.child(Badge::new(ON_CAMERA_BADGE).variant(BadgeVariant::Outline));
        }
        wrapper = wrapper.child(badges);
    }

    if asset.is_none() {
        let add_panel = panel.clone();
        let add_slot = slot_id.clone();
        let restore_panel = panel.clone();
        let restore_slot = slot_id.clone();
        wrapper = wrapper.child(
            div()
                .absolute()
                .top(px(4.))
                .left(px(4.))
                .right(px(4.))
                .flex()
                .flex_wrap()
                .items_center()
                .justify_end()
                .gap(px(4.))
                .child(
                    Button::new(SharedString::from(format!("bg-add-{slot_id}")))
                        .label(assets::ADD_IMAGE)
                        .size(ButtonSize::Xs)
                        .variant(ButtonVariant::Outline)
                        .disabled(offline || importing)
                        .on_click(move |_, window, cx| {
                            let slot_id = add_slot.clone();
                            add_panel.update(cx, |panel, cx| {
                                panel.import_background(Some(slot_id), window, cx);
                            });
                        }),
                )
                .child(
                    Button::new(SharedString::from(format!("bg-restore-{slot_id}")))
                        .label(assets::RESTORE_DEFAULT)
                        .size(ButtonSize::Xs)
                        .variant(ButtonVariant::Outline)
                        .disabled(offline)
                        .on_click(move |_, _, cx| {
                            let slot_id = restore_slot.clone();
                            restore_panel.update(cx, |panel, cx| {
                                panel.restore_background_slot(slot_id, cx);
                            });
                        }),
                ),
        );
    }

    wrapper.child(strip).into_any_element()
}

/// "Replace which background?" dialog (parity P588 / P1294,
/// `components/background-replace-dialog.tsx:104-167`).
#[allow(clippy::too_many_arguments)]
pub(super) fn replace_background_dialog(
    panel: &ImagesPanel,
    bundled_dir: &Path,
    imported_dir: &Path,
    t: &Theme,
    entity: Entity<ImagesPanel>,
) -> Dialog {
    let pending = panel.pending_replace.as_ref();
    let chosen_slot = pending.and_then(|pending| panel.registry.slot(&pending.chosen_slot_id));
    let chosen_name = chosen_slot.map(|slot| slot_name(slot, &panel.registry));
    // Plan 264 C2: the slot picked holds a picture a camera shows, and no
    // other slot holds it, so it leaves the library.
    let camera_line = pending
        .and_then(|pending| picture_leaving_with_slot(&panel.registry, &pending.chosen_slot_id))
        .is_some_and(|asset_id| panel.camera_door.in_use(asset_id));
    let description = pending
        .map(|pending| {
            replace_with_camera_line(replace_dialog_description(&pending.asset.name), camera_line)
        })
        .unwrap_or_default();

    let mut grid = Gallery::new("images-replace-grid").rows_of_five(true);
    let slot_ids: Vec<String> = panel.registry.slots.iter().map(|s| s.id.clone()).collect();
    for slot in &panel.registry.slots {
        let asset = slot_asset(slot, &panel.registry);
        let status = slot_display_status(slot, &panel.registry);
        let name = slot_name(slot, &panel.registry).to_string();
        let checked = pending.is_some_and(|pending| pending.chosen_slot_id == slot.id);
        let picture = asset
            .filter(|_| status != BackgroundAssetSlotStatus::MissingFile)
            .and_then(|asset| resolve_asset_disk_path(asset, bundled_dir, imported_dir))
            .filter(|path| path.is_file())
            .map(|path| thumbnail(path, TILE_EDGE));
        let pictured = picture.is_some();
        let pick_entity = entity.clone();
        let pick_slot_id = slot.id.clone();

        let mut tile = MediaCard::new(SharedString::from(format!("bg-replace-tile-{}", slot.id)))
            .relative()
            .w_full()
            .min_w(px(0.))
            .aspect_ratio(16. / 9.)
            .flex()
            .justify_end()
            .items_end()
            .overflow_hidden()
            .rounded(px(radius::ROW))
            .bg(hsla(t.muted))
            .selected(checked)
            .accessibility_label(name.clone())
            .on_click(move |_, _, cx| {
                let slot_id = pick_slot_id.clone();
                pick_entity.update(cx, |panel, cx| {
                    panel.choose_replace_slot(slot_id, cx);
                });
            });
        if let Some(picture) = picture {
            tile = tile.child(
                img(picture)
                    .absolute()
                    .inset_0()
                    .size_full()
                    .object_fit(ObjectFit::Cover),
            );
        }
        tile = tile.child(
            picture_name_strip(name, pictured, NAME_FEATHER_PX / 2., t)
                .relative()
                .w_full()
                .min_w(px(0.))
                .px(px(6.)),
        );
        grid = grid.child(tile);
    }

    let key_entity = entity.clone();
    let grid_wrap = div()
        .w_full()
        .on_key_down(move |event: &KeyDownEvent, _, cx| {
            let key = event.keystroke.key.as_str();
            key_entity.update(cx, |panel, cx| {
                let Some(pending) = panel.pending_replace.as_ref() else {
                    return;
                };
                let Some(index) = slot_ids.iter().position(|id| id == &pending.chosen_slot_id)
                else {
                    return;
                };
                if let Some(next_index) = radio_step(index, slot_ids.len(), key)
                    && let Some(next_id) = slot_ids.get(next_index)
                {
                    panel.choose_replace_slot(next_id.clone(), cx);
                    cx.stop_propagation();
                }
            });
        })
        .child(grid);

    let weak_close = entity.downgrade();
    let cancel_entity = entity.clone();
    let confirm_entity = entity.clone();

    Dialog::new(
        "images-bg-replace",
        &panel.replace_dialog,
        assets::REPLACE_WHICH,
    )
    .size(DialogSize::Xl)
    .description(description)
    .on_open_change(move |open, _, _, cx| {
        if !open {
            let weak = weak_close.clone();
            cx.defer(move |cx| {
                let _ = weak.update(cx, |panel, cx| {
                    if !panel.replace_dialog.is_open() {
                        panel.pending_replace = None;
                        cx.notify();
                    }
                });
            });
        }
    })
    .child(grid_wrap)
    .footer(
        Button::new("images-bg-replace-cancel")
            .label(assets::CANCEL)
            .variant(ButtonVariant::Ghost)
            .on_click(move |_, window, cx| {
                cancel_entity.update(cx, |panel, cx| {
                    panel.cancel_replace_background(window, cx);
                });
            }),
    )
    .footer(
        Button::new("images-bg-replace-confirm")
            .label(replace_confirm_label(chosen_name))
            .disabled(chosen_slot.is_none())
            .on_click(move |_, window, cx| {
                confirm_entity.update(cx, |panel, cx| {
                    panel.confirm_replace_background(window, cx);
                });
            }),
    )
}

/// How far the name strip's scrim feathers up into the picture.
pub(super) const NAME_FEATHER_PX: f32 = 16.;

/// The name strip over a picture (UI audit U15): picture chrome, not theme
/// chrome, so it is the same fixed dark band in both themes (the video
/// ground at 85%, about 13:1 for its 12 px words over the brightest art),
/// with a feather above it into the picture. The old fade ran from 95% to
/// nothing across the words, so white text sat on half-clear ground over
/// bright art.
fn name_scrim(t: &Theme) -> (gpui::Hsla, gpui::Background) {
    let band = with_alpha(t.video_ground, NAME_BAND_ALPHA);
    (
        hsla(band),
        linear_gradient(
            0.,
            linear_color_stop(hsla(band), 0.),
            linear_color_stop(hsla(with_alpha(t.video_ground, 0.)), 1.),
        ),
    )
}

/// How much of the video ground the name band paints.
const NAME_BAND_ALPHA: f32 = 0.85;

/// The dark column the band's badges draw in, whatever the app's theme.
pub(super) fn picture_chrome() -> Appearance {
    Appearance::of(gpui::WindowAppearance::Dark, false)
}

/// The feather above the band: decoration, never a hit target.
fn name_feather(feather: gpui::Background, height: f32) -> gpui::Div {
    div()
        .absolute()
        .left_0()
        .right_0()
        .top(px(-height))
        .h(px(height))
        .bg(feather)
}

/// The ground of a strip's controls over a picture. They keep the app's
/// theme (their menus and popovers do), so over the dark band they sit on
/// a chip of the theme's ground (`rounded-chip`).
pub(super) fn strip_control_chip(t: &Theme) -> gpui::Hsla {
    hsla(t.background)
}

/// The words of a name strip: white in the band over a picture, the
/// theme's foreground on a tile with no picture.
fn name_strip_text(t: &Theme, pictured: bool) -> gpui::Hsla {
    hsla(if pictured {
        t.video_ground_foreground
    } else {
        t.foreground
    })
}

/// The name strip every picture tile on the Images page shares (a slot,
/// a live background, the Replace dialog's tiles; UI audit U15): over a
/// picture the fixed dark band ([`name_scrim`]) with its feather, and the
/// name (12 px medium, truncated) in its words' colour. Callers place it
/// and set its side padding and gap, then add their badges (drawn in
/// [`picture_chrome`] while `pictured`) and controls after the name.
pub(super) fn picture_name_strip(
    name: impl Into<SharedString>,
    pictured: bool,
    feather_px: f32,
    t: &Theme,
) -> gpui::Div {
    let (scrim, feather) = name_scrim(t);
    div()
        .flex()
        .items_center()
        .pt(px(4.))
        .pb(px(4.))
        .when(pictured, |strip| {
            strip.bg(scrim).child(name_feather(feather, feather_px))
        })
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .truncate()
                .text_size(px(12.))
                .line_height(px(16.))
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(name_strip_text(t, pictured))
                .child(name.into()),
        )
}

#[cfg(test)]
mod tests {

    /// U15 review: the name band is picture chrome, the same in every theme,
    /// and its words keep AA over the brightest art (pure white).
    #[test]
    fn the_name_band_keeps_aa_over_white_art_in_every_theme() {
        use videorc_kit::theme::{contrast_ratio, faded_over};
        use videorc_kit::tokens::{DARK, DARK_INCREASE_CONTRAST, LIGHT, LIGHT_INCREASE_CONTRAST};
        for theme in [
            &DARK,
            &LIGHT,
            &DARK_INCREASE_CONTRAST,
            &LIGHT_INCREASE_CONTRAST,
        ] {
            let band = faded_over(theme.video_ground, 0xffffffff, super::NAME_BAND_ALPHA);
            let ratio = contrast_ratio(theme.video_ground_foreground, band);
            assert!(ratio >= 4.5, "{ratio:.2}:1 over white");
            // Fixed: the light column's band is as dark as the dark one's.
            assert_eq!(theme.video_ground, DARK.video_ground);
        }
    }

    /// U15 follow-up: in every theme a pictured strip writes the band's
    /// light words (never the light theme's dark ones), and a tile with no
    /// picture keeps the theme's foreground on its muted ground.
    #[test]
    fn the_name_strip_writes_band_words_over_a_picture_in_every_theme() {
        use videorc_kit::tokens::{DARK, DARK_INCREASE_CONTRAST, LIGHT, LIGHT_INCREASE_CONTRAST};
        for theme in [
            &DARK,
            &LIGHT,
            &DARK_INCREASE_CONTRAST,
            &LIGHT_INCREASE_CONTRAST,
        ] {
            assert_eq!(
                super::name_strip_text(theme, true),
                hsla(theme.video_ground_foreground)
            );
            assert_eq!(super::name_strip_text(theme, false), hsla(theme.foreground));
        }
    }

    /// U15 follow-up: the Live tiles kept the old fade after the picture
    /// tiles moved to the band. Every Images tile now takes its strip from
    /// `picture_name_strip`, so the one gradient left is the band's feather.
    #[test]
    fn every_images_tile_strip_is_the_shared_band() {
        // Split so this test's own text never matches.
        let fade = concat!("linear_", "gradient(");
        let images = include_str!("images.rs");
        let backgrounds = include_str!("backgrounds.rs");
        assert!(
            !images.contains(fade),
            "images.rs draws its own fade; use picture_name_strip"
        );
        assert_eq!(
            backgrounds.matches(fade).count(),
            1,
            "backgrounds.rs draws a fade besides name_scrim's; use picture_name_strip"
        );
        assert!(images.contains("picture_name_strip("));
    }

    use super::*;

    #[test]
    fn live_adjust_style_reads_and_patches_its_four_choices() {
        let settings = normalize_live_settings("silk", None);
        // A live background's defaults: its first look, Calm, no Dim, 20 %.
        assert_eq!(settings.look, "satin");
        assert_eq!(settings.motion, LiveBackgroundMotion::Calm);
        assert_eq!(
            live_field(&settings, NumericStyleField::VisibilityPercent),
            20.0
        );
        assert_eq!(live_field(&settings, NumericStyleField::DimPercent), 0.0);
        assert_eq!(
            live_field_patch(NumericStyleField::DimPercent, 35.0),
            LiveBackgroundSettingsPatch {
                dim_percent: Some(35.0),
                ..Default::default()
            }
        );
        assert_eq!(
            live_field_patch(NumericStyleField::VisibilityPercent, 12.0),
            LiveBackgroundSettingsPatch {
                visibility_percent: Some(12.0),
                ..Default::default()
            }
        );
        assert_eq!(
            live_field_patch(NumericStyleField::Scale, 1.0),
            LiveBackgroundSettingsPatch::default(),
            "a live background has no Scale"
        );
        assert_eq!(live_motion("calm"), Some(LiveBackgroundMotion::Calm));
        assert_eq!(live_motion("normal"), Some(LiveBackgroundMotion::Normal));
        assert_eq!(live_motion("fast"), None);
    }

    #[test]
    fn radio_step_matches_electron_arrow_home_end_navigation() {
        assert_eq!(radio_step(0, 0, "right"), None);
        assert_eq!(radio_step(0, 10, "right"), Some(1));
        assert_eq!(radio_step(9, 10, "right"), Some(0));
        assert_eq!(radio_step(9, 10, "down"), Some(0));
        assert_eq!(radio_step(0, 10, "left"), Some(9));
        assert_eq!(radio_step(0, 10, "up"), Some(9));
        assert_eq!(radio_step(5, 10, "home"), Some(0));
        assert_eq!(radio_step(5, 10, "end"), Some(9));
        assert_eq!(radio_step(5, 10, "enter"), None);
    }

    #[test]
    fn confirm_and_replace_dialog_copy_matches_electron_parity_lines() {
        let (applied_title, applied_desc) =
            remove_background_confirm_copy(true, false, "Code Demo");
        assert_eq!(applied_title, "Remove applied background?");
        assert_eq!(applied_desc, assets::REMOVE_APPLIED_DESCRIPTION);

        let (imported_title, imported_desc) =
            remove_background_confirm_copy(false, false, "Brick Wall");
        assert_eq!(imported_title, "Remove Brick Wall?");
        assert_eq!(imported_desc, assets::REMOVE_SLOT_DESCRIPTION);
        // Plan 264 C2: a built-in a camera shows: nothing is deleted.
        let (builtin_title, builtin_desc) = remove_background_confirm_copy(false, true, "Focus");
        assert_eq!(builtin_title, "Remove Focus?");
        assert_eq!(builtin_desc, assets::REMOVE_BUILTIN_SLOT_DESCRIPTION);
        assert!(!builtin_desc.contains("deleted"));
        // Applied wins, whatever the kind.
        assert_eq!(
            remove_background_confirm_copy(true, true, "Focus").1,
            assets::REMOVE_APPLIED_DESCRIPTION
        );

        assert_eq!(
            replace_dialog_description("Studio Wall"),
            "All ten slots are in use, so \"Studio Wall\" takes the place of the one you pick."
        );
        assert_eq!(replace_confirm_label(Some("Focus")), "Replace Focus");
        // Plan 264 C2: the camera line rides after the description.
        assert_eq!(
            replace_with_camera_line("Pick one.".to_string(), true),
            format!("Pick one. {CAMERA_PICTURE_TURNS_OFF}")
        );
        assert_eq!(
            replace_with_camera_line("Pick one.".to_string(), false),
            "Pick one."
        );
        assert_eq!(replace_confirm_label(None), "Replace background");
    }
}
