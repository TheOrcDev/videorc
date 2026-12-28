//! The Sources page (plan 260 Phase 3, L4): video and audio capture homes,
//! permission alerts, and Refresh. Words and state come from
//! `videorc_app_core::studio::{sources_page, sources_audio}`; this module
//! draws them with `videorc_kit` and calls the Studio and Permissions.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, Context, Entity, FocusHandle, Focusable, KeyBinding, SharedString, WeakEntity,
    Window, actions, div, prelude::*, px,
};
use serde_json::json;
use tokio::sync::oneshot;
use videorc_app_core::desktop::permissions::{
    MediaAccessSnapshot, PermissionPlatform, SystemPermissionPane,
};
use videorc_app_core::desktop::system_access::{
    SystemAccessAction, SystemAccessContext, SystemAccessInput, SystemAccessRow, SystemAccessRowId,
    SystemAccessState, is_media_access_snapshot_ready, row_action, system_access_rows,
    system_access_visible_detail,
};
use videorc_app_core::nav::PageId;
use videorc_app_core::protocol::SoundboardSettingsParams;
use videorc_app_core::studio::StudioBackend;
use videorc_app_core::studio::audio_levels::MicLevels;
use videorc_app_core::studio::audio_mixer;
use videorc_app_core::studio::audio_section::{
    AudioInputs, AudioMeters, AudioMetersView, IssueAction,
};
use videorc_app_core::studio::health::HealthTelemetry;
use videorc_app_core::studio::health_page::OPEN_HEALTH_LABEL;
use videorc_app_core::studio::screen_views::talk_show_room;
use videorc_app_core::studio::source_selection::{
    PICKER_NONE_VALUE, PickerView, SourceKind, picker_copy,
};
use videorc_app_core::studio::sources;
use videorc_app_core::studio::sources_audio::{
    SOUNDS_VOLUME_DEFAULT, SOUNDS_VOLUME_RANGE, SoundsBoard, SourcesAudioInputs, SourcesAudioView,
    copy as audio_copy,
};
use videorc_app_core::studio::sources_page::{
    ChipTone, GrantAction, GrantRow, GrantState, PermissionInputs, SourcePermissionAlert,
    SourcesPageInput, SourcesPageView, SyntheticView, VideoSourceView, copy as page_copy,
    sources_page_view,
};
use videorc_app_core::studio::sources_section::copy as section_copy;
use videorc_app_core::studio::ui_local::UiLocal;
use videorc_app_core::{BackendClient, BackendEvent, Studio, StudioSnapshot};
use videorc_kit::alert::{Alert, AlertVariant};
use videorc_kit::badge::{Badge, BadgeVariant};
use videorc_kit::button::{Button, ButtonSize, ButtonVariant};
use videorc_kit::channel_toggle::{ChannelToggle, ChannelToggleSize, mute_toggle};
use videorc_kit::icon::{IconName, icon};
use videorc_kit::label::{static_text, static_text_with_id};
use videorc_kit::list_row::{GroupedList, ListRow};
use videorc_kit::panel_section::PanelSection;
use videorc_kit::scroll_area::ScrollArea;
use videorc_kit::select::{Select, SelectOption};
use videorc_kit::settings_row::SettingsRow;
use videorc_kit::slider::{Slider, SliderEvent, SliderState};
use videorc_kit::status_dot::{StatusDot, StatusTone};
use videorc_kit::switch::Switch;
use videorc_kit::tabular_nums::TabularNums;
use videorc_kit::theme::{self, FONT, TypeScale, hsla};
use videorc_kit::tokens::{Theme, size, text};

use crate::app::permissions::Permissions;
use crate::app::shell::Shell;
use crate::screens::studio::audio::meter::{DrawnMeter, segmented_meter};

mod srt_camera;

pub type AppStudio = Studio<BackendClient>;

actions!(sources_audio, [FocusPreviousStrip, FocusNextStrip]);

/// Key context while focus is inside the Sources Audio mixer (P429).
pub const KEY_CONTEXT: &str = "SourcesAudio";

/// The "Room microphone" Alert's element id (P427), found by `ui-find`
/// through its title.
const ROOM_MICROPHONE_ALERT_ID: &str = "sources-room-microphone";

/// How often a falling meter moves while nothing new arrives.
const METER_TICK: Duration = Duration::from_millis(33);

/// Binds ⌘/Ctrl+↑/↓ for the Sources Audio column; call once at start.
pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new(secondary!("up"), FocusPreviousStrip, Some(KEY_CONTEXT)),
        KeyBinding::new(secondary!("down"), FocusNextStrip, Some(KEY_CONTEXT)),
    ]);
}

fn runtime_platform() -> &'static str {
    match PermissionPlatform::current() {
        PermissionPlatform::MacOs => "darwin",
        PermissionPlatform::Windows => "win32",
        PermissionPlatform::Other => "linux",
    }
}

fn grant_state(state: SystemAccessState) -> GrantState {
    match state {
        SystemAccessState::Granted => GrantState::Granted,
        SystemAccessState::NotGranted => GrantState::NotGranted,
        SystemAccessState::FirstUse => GrantState::FirstUse,
        SystemAccessState::DeviceIssue => GrantState::DeviceIssue,
        SystemAccessState::Waiting => GrantState::Waiting,
        SystemAccessState::NeedsRelaunch => GrantState::NeedsRelaunch,
        SystemAccessState::NotRequired => GrantState::NotRequired,
        SystemAccessState::Unavailable => GrantState::Unavailable,
    }
}

fn grant_action(action: SystemAccessAction) -> GrantAction {
    match action {
        SystemAccessAction::RequestMediaAccess => GrantAction::RequestMediaAccess,
        SystemAccessAction::OpenSettings => GrantAction::OpenSettings,
        SystemAccessAction::Relaunch => GrantAction::Relaunch,
    }
}

fn grant_row(row: &SystemAccessRow, action: Option<SystemAccessAction>) -> GrantRow {
    GrantRow {
        state: grant_state(row.state),
        checking: row.checking,
        detail: system_access_visible_detail(row).unwrap_or("").to_string(),
        action: action.map(grant_action),
    }
}

fn permission_inputs<'a>(
    snapshot: &'a StudioSnapshot,
    media: Option<&'a MediaAccessSnapshot>,
) -> PermissionInputs<'a> {
    let platform = runtime_platform();
    let perm = PermissionPlatform::current();
    let rows = system_access_rows(&SystemAccessInput {
        devices: &snapshot.sources.devices.devices,
        audio_meter: None,
        platform: perm,
        os_release: None,
        permission_target_name: "Videorc",
        media_access: media,
        context: SystemAccessContext::default(),
    });
    let one = |id: SystemAccessRowId| {
        rows.iter()
            .find(|row| row.id == id)
            .map(|row| grant_row(row, row_action(row, perm, media)))
    };
    PermissionInputs {
        platform,
        target_name: "Videorc",
        screen: one(SystemAccessRowId::ScreenRecording),
        camera: one(SystemAccessRowId::Camera),
        microphone: one(SystemAccessRowId::Microphone),
        media_known: is_media_access_snapshot_ready(media),
    }
}

fn chip_tone(tone: ChipTone) -> StatusTone {
    match tone {
        ChipTone::Neutral => StatusTone::Neutral,
        ChipTone::Good => StatusTone::Good,
        ChipTone::Warn => StatusTone::Warn,
        ChipTone::Error => StatusTone::Error,
    }
}

/// Source status words use StatusDot (the second kit batch): ambient tone,
/// monochrome label. Sync tags stay a Badge — a tag, not a status.
fn status_chip(
    id: impl Into<gpui::ElementId>,
    label: impl Into<SharedString>,
    tone: ChipTone,
) -> StatusDot {
    let label = label.into();
    let live = label.as_ref().eq_ignore_ascii_case("Live")
        || label.as_ref().eq_ignore_ascii_case("Receiving");
    StatusDot::new(id)
        .tone(if live {
            StatusTone::Live
        } else {
            chip_tone(tone)
        })
        .label(label)
        .pulse(live)
}

/// The header's small outline tag after the title (`<Badge variant="outline">`).
fn tag_badge(label: impl Into<SharedString>) -> Badge {
    Badge::new(label).variant(BadgeVariant::Outline)
}

/// `SourceItem`'s body indent (`pl-10.5`): the row's 12 px padding, the
/// 20 px icon tile and the 10 px gap, so the body starts under the title.
pub(crate) const ITEM_INDENT: f32 = 42.0;

/// `SourceItem`'s header: the ListRow at `h-auto min-h-10 py-1.5`, so the
/// row (and its hover) is the whole 40 px header.
fn item_header(row: ListRow) -> gpui::Div {
    div().child(row.auto_height(true).min_height(40.))
}

/// A header with a More (P423): Electron stretches the More trigger over
/// the header (`after:absolute after:inset-0`), so a click anywhere on it
/// but its controls opens or shuts More. Pointer only, as the `::after` is:
/// no Tab stop and no node of its own; the More button stays the named
/// control. Its controls sit in [`header_control`], which keeps their
/// clicks to themselves.
pub(crate) fn item_header_more(
    row: ListRow,
    id: impl Into<gpui::ElementId>,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
) -> gpui::Div {
    div()
        .relative()
        .child(
            div()
                .id(id)
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .cursor_pointer()
                .on_click(on_click),
        )
        .child(row.auto_height(true).min_height(40.))
}

/// A control in an [`item_header_more`] header: on top of the header's
/// click, which never hears it (Electron's `relative` control slot).
pub(crate) fn header_control(
    id: impl Into<gpui::ElementId>,
    control: impl IntoElement,
) -> gpui::Stateful<gpui::Div> {
    div().id(id).flex().items_center().occlude().child(control)
}

/// The header's source icon: 16 px, muted, subtle while the source is off.
fn source_icon(name: IconName, disabled: bool, t: &Theme) -> impl IntoElement {
    let ink = if disabled {
        t.subtle
    } else {
        t.muted_foreground
    };
    // Duotone, as `source-item.tsx:113-116` draws them.
    icon(
        crate::screens::studio::audio::duotone(name),
        16.0,
        hsla(ink),
    )
}

/// `source-item-body`: `flex min-w-0 flex-col gap-2 pr-3 pb-3 pl-10.5`.
fn item_body() -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .min_w(px(0.))
        .gap(px(8.))
        .pl(px(ITEM_INDENT))
        .pr(px(12.))
        .pb(px(12.))
}

/// `source-item-more`: `flex min-w-0 flex-col gap-3 border-t py-3 pr-3 pl-10.5`.
pub(crate) fn item_more(t: &Theme) -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .min_w(px(0.))
        .gap(px(12.))
        .border_t_1()
        .border_color(hsla(t.border))
        .py(px(12.))
        .pr(px(12.))
        .pl(px(ITEM_INDENT))
}

/// `SourceFacts`: `text-xs text-muted-foreground tabular-nums`.
fn facts_line(t: &Theme, words: impl Into<SharedString>) -> gpui::Div {
    div()
        .type_scale(text::META)
        .text_color(hsla(t.muted_foreground))
        .tabular_nums()
        .child(static_text(words))
}

/// The status hint under the body: `text-xs text-foreground`.
/// A row's hint line. Its own a11y id: the Screen and Camera rows can show the
/// same hint in one section, and two `text:{words}` nodes there would clash.
fn hint_line(t: &Theme, id: SharedString, words: impl Into<SharedString>) -> gpui::Div {
    div()
        .type_scale(text::META)
        .text_color(hsla(t.foreground))
        .child(static_text_with_id(id, words))
}

/// The Synthetic and Low-light rows in a body: an `text-xs font-medium`
/// title over its `text-xs` muted line, the small switch at the end.
fn labelled_switch(
    t: &Theme,
    title: &'static str,
    description: &'static str,
    switch: Switch,
) -> gpui::Div {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(12.))
        .child(
            div()
                .flex()
                .flex_col()
                .min_w(px(0.))
                .child(
                    div()
                        .type_scale(text::META)
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(hsla(t.foreground))
                        .child(title),
                )
                .child(facts_line(t, description)),
        )
        .child(switch.small(true))
}

/// A control row's readout: `font-mono text-xs text-muted-foreground
/// tabular-nums`.
pub(crate) fn value_text(t: &Theme, words: impl Into<SharedString>) -> gpui::Div {
    div()
        .font_family(videorc_kit::FONT_MONO)
        .type_scale(text::META)
        .tabular_nums()
        .whitespace_nowrap()
        .text_color(hsla(t.muted_foreground))
        .child(words.into())
}

/// The readout off its default: a ghost xs button that puts it back, the
/// reset's words in its tooltip (`SourceControlRow`'s `reset`).
fn reset_value(
    id: &'static str,
    value: String,
    reset: String,
    t: &Theme,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    div()
        .mr(px(-8.))
        .child(
            Button::new(id)
                .size(ButtonSize::Xs)
                .variant(ButtonVariant::Ghost)
                .accessibility_label(format!("{value}. {reset}"))
                .tooltip(reset)
                .child(value_text(t, value))
                .on_click(on_click),
        )
        .into_any_element()
}

/// `SourceControlRow`: `Gain [——●——] 0.0 dB`. The label is `w-9 text-xs`
/// muted, the control fills the line, and the readout column is `8ch` wide
/// so a drag never resizes the row.
fn control_row(
    t: &Theme,
    label: &'static str,
    control: impl IntoElement,
    value: AnyElement,
) -> gpui::Div {
    div()
        .flex()
        .min_w(px(0.))
        .items_center()
        .gap(px(12.))
        .child(
            div()
                .flex_none()
                .w(px(36.))
                .type_scale(text::META)
                .text_color(hsla(t.muted_foreground))
                .child(label),
        )
        .child(
            div()
                .flex()
                .flex_1()
                .min_w(px(0.))
                .items_center()
                .child(control),
        )
        .child(
            div()
                .flex_none()
                .min_w(px(58.))
                .flex()
                .justify_end()
                .child(value),
        )
}

/// The Microphone header's Mute (`MuteToggle size="icon"`): the kit's
/// 28 px toggle with the microphone (struck while muted), the mute tone's
/// wash and ink while muted.
fn mute_button(
    muted: bool,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
) -> ChannelToggle {
    mute_toggle("mute-mic")
        .size(ChannelToggleSize::Icon)
        .icons(
            IconName::MicrophoneDuotone,
            IconName::MicrophoneSlashDuotone,
        )
        .pressed(muted)
        .accessibility_label(if muted {
            audio_mixer::copy::UNMUTE_MICROPHONE
        } else {
            audio_mixer::copy::MUTE_MICROPHONE
        })
        .tooltip(audio_mixer::copy::MUTE_MICROPHONE)
        .on_change(move |_, event, window, cx| on_click(event, window, cx))
}

/// A strip's More toggle. Its name stays the same open or shut, as
/// Electron's `aria-label={moreLabel}` (P438, P447); the tooltip says which.
pub(crate) fn more_button(
    id: impl Into<gpui::ElementId>,
    label: &'static str,
    open: bool,
    t: &videorc_kit::tokens::Theme,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> Button {
    Button::new(id)
        .size(ButtonSize::IconXs)
        .variant(ButtonVariant::Ghost)
        .accessibility_label(label)
        .tooltip(if open {
            "Less settings"
        } else {
            "More settings"
        })
        .child(icon(IconName::CaretDown, 12.0, hsla(t.muted_foreground)))
        .on_click(on_click)
}

fn picker_accessibility_label(kind: SourceKind) -> &'static str {
    match kind {
        SourceKind::Capture => page_copy::SCREEN_PICKER,
        SourceKind::Camera => section_copy::CAMERA,
        SourceKind::Microphone => audio_mixer::copy::MICROPHONE,
    }
}

/// `DevicePicker`: its options under their group headings (`groupByKind`:
/// Screens, then Windows), with a search field and its kind's placeholder
/// when `search` is given (the Screen / window picker, as Electron's is).
fn fill_select(
    id: impl Into<gpui::ElementId>,
    label: &'static str,
    picker: &PickerView,
    disabled: bool,
    search: Option<&'static str>,
) -> Select {
    let selected = picker
        .items
        .iter()
        .find(|item| item.selected && item.heading.is_empty())
        .map(|item| item.value.clone());
    let mut select = Select::new(id)
        .accessibility_label(label)
        .placeholder(if picker.placeholder {
            picker.label.clone()
        } else {
            "Choose…".to_string()
        })
        .disabled(disabled)
        // The device picker's `w-full min-w-0`: it fills its column.
        .full_width(true)
        .searchable(search.is_some())
        .value(selected.map(SharedString::from));
    if let Some(placeholder) = search {
        select = select.search_placeholder(placeholder);
    }
    // A heading item starts a group; the options after it are under it.
    let mut group: Option<&str> = None;
    for item in &picker.items {
        if !item.heading.is_empty() {
            group = Some(item.heading.as_str());
            continue;
        }
        if item.disabled && !item.selected {
            continue;
        }
        let mut option = SelectOption::new(item.value.clone(), item.label.clone());
        if let Some(group) = group {
            option = option.group(group.to_string());
        }
        select = select.option_item(option);
    }
    select
}

#[derive(Debug, Clone, PartialEq)]
struct SourcesModel {
    page: SourcesPageView,
    audio: SourcesAudioView,
}

impl SourcesModel {
    fn of(
        snapshot: &StudioSnapshot,
        telemetry: &HealthTelemetry,
        levels: &MicLevels,
        media: &MediaAccessSnapshot,
        refreshing: bool,
        board: Option<SoundsBoard>,
        room_open: bool,
    ) -> Self {
        let permissions = permission_inputs(snapshot, Some(media));
        Self {
            page: sources_page_view(&SourcesPageInput {
                snapshot,
                telemetry,
                permissions,
                development: cfg!(debug_assertions),
                refreshing,
            }),
            audio: SourcesAudioView::from_snapshot(
                snapshot,
                levels,
                Instant::now(),
                &SourcesAudioInputs {
                    platform: runtime_platform(),
                    // The takeover isn't known here yet; the room is
                    // (`cloudStatus.room.phase === 'open'`).
                    audio: AudioInputs {
                        takeover_active: false,
                        room_open,
                    },
                    board,
                    // The standing-by microphone's last answer (P436).
                    warm_microphone_armed: snapshot.warm_microphone.as_ref().map(|warm| warm.armed),
                    warm_microphone_open_failed: snapshot.warm_microphone.as_ref().is_some_and(
                        |warm| {
                            !warm.armed
                                && warm.reason.as_deref()
                                    == Some(videorc_app_core::studio::warm_microphone::OPEN_FAILED)
                        },
                    ),
                },
            ),
        }
    }
}

#[derive(Default)]
struct SourcesUi {
    more: HashSet<&'static str>,
    pending_alert: Option<SystemPermissionPane>,
    mic_gain_live: bool,
    sys_gain_live: bool,
    sounds_gain_live: bool,
    sync_live: bool,
}

/// The strips with a More, by their key here and Electron's `SourceItem`
/// id, under which `readMoreOpen` remembers each open or shut.
const MORE_IDS: [(&str, &str); 2] = [("mic", "microphone"), ("system", "system-audio")];

pub struct SourcesPanel {
    studio: Arc<AppStudio>,
    /// The profile's folder: each strip's More is remembered there.
    local_dir: PathBuf,
    permissions: Arc<Permissions>,
    runtime: tokio::runtime::Handle,
    model: SourcesModel,
    shell: Option<WeakEntity<Shell>>,
    ui: SourcesUi,
    srt: srt_camera::SrtUi,
    refreshing: bool,
    board: Option<SoundsBoard>,
    board_loading: bool,
    /// The talk-show room is open: the Audio column leads with the "Room
    /// microphone" Alert.
    room_open: bool,
    meters: AudioMeters,
    meters_view: AudioMetersView,
    mic_drawn: DrawnMeter,
    sys_drawn: DrawnMeter,
    sounds_drawn: DrawnMeter,
    settling: bool,
    mic_gain: Entity<SliderState>,
    sys_gain: Entity<SliderState>,
    sounds_gain: Entity<SliderState>,
    sync_ms: Entity<SliderState>,
    mic_focus: FocusHandle,
    sys_focus: FocusHandle,
    sounds_focus: FocusHandle,
    /// The page shows ([`Self::set_active`]). Hidden, it neither rebuilds
    /// nor steps its meters: the telemetry (~12 a second) and a live
    /// microphone's `audio.levels` (~20) would rebuild a page nobody sees,
    /// and the Shell redraws the whole window on its notify.
    active: bool,
}

impl Focusable for SourcesPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.mic_focus.clone()
    }
}

impl SourcesPanel {
    pub fn new(
        studio: Arc<AppStudio>,
        permissions: Arc<Permissions>,
        runtime: tokio::runtime::Handle,
        local_dir: PathBuf,
        cx: &mut Context<Self>,
    ) -> Self {
        // Before the first look ([`Studio::watch`] says why).
        let mut studio_rx = studio.watch();
        let mut telemetry_rx = studio.telemetry();
        let mut levels_rx = studio.mic_levels();
        let mut cloud_rx = studio.cloud();
        let snap = studio.watch().borrow().clone();
        let levels_now = studio.mic_levels().borrow().clone();
        let room_open = talk_show_room(studio.cloud_now().status.as_ref()).open;
        let model = SourcesModel::of(
            &snap,
            &studio.telemetry_now(),
            &levels_now,
            &permissions.snapshot(),
            false,
            None,
            room_open,
        );
        let mut meters = AudioMeters::default();
        let meters_view = meters.step(&snap, &levels_now, Instant::now());
        let mic_gain = cx.new(|_| {
            SliderState::new()
                .min(-24.0)
                .max(24.0)
                .step(1.0)
                .default_value(model.audio.microphone.row.gain_db as f32)
        });
        let sys_gain = cx.new(|_| {
            let gain = model
                .audio
                .system_audio
                .as_ref()
                .map(|s| s.row.gain_db as f32)
                .unwrap_or(-6.0);
            SliderState::new()
                .min(-24.0)
                .max(12.0)
                .step(1.0)
                .default_value(gain)
        });
        let sounds_gain = cx.new(|_| {
            SliderState::new()
                .min(SOUNDS_VOLUME_RANGE.0 as f32)
                .max(SOUNDS_VOLUME_RANGE.1 as f32)
                .step(1.0)
                .default_value(model.audio.sounds.volume_db as f32)
        });
        let sync_ms = cx.new(|_| {
            SliderState::new()
                .min(-1000.0)
                .max(1000.0)
                .step(10.0)
                .default_value(model.audio.microphone.sync_ms as f32)
        });

        cx.subscribe(&mic_gain, |this, state, event: &SliderEvent, cx| {
            let value = match event {
                SliderEvent::Change(v) | SliderEvent::Release(v) => v.end(),
            };
            this.ui.mic_gain_live = matches!(event, SliderEvent::Change(_));
            let studio = this.studio.clone();
            this.run_studio(async move {
                studio.set_microphone_gain(value).await;
            });
            let _ = state;
            cx.notify();
        })
        .detach();
        cx.subscribe(&sys_gain, |this, state, event: &SliderEvent, cx| {
            let value = match event {
                SliderEvent::Change(v) | SliderEvent::Release(v) => v.end(),
            };
            this.ui.sys_gain_live = matches!(event, SliderEvent::Change(_));
            let studio = this.studio.clone();
            this.run_studio(async move {
                studio.set_system_audio_gain(value).await;
            });
            let _ = state;
            cx.notify();
        })
        .detach();
        cx.subscribe(&sounds_gain, |this, state, event: &SliderEvent, cx| {
            let value = match event {
                SliderEvent::Change(v) | SliderEvent::Release(v) => v.end() as i32,
            };
            match event {
                SliderEvent::Change(_) => {
                    this.ui.sounds_gain_live = true;
                    if let Some(board) = this.board.as_mut() {
                        board.volume_db = value;
                    }
                }
                SliderEvent::Release(_) => {
                    this.ui.sounds_gain_live = false;
                    match this.board.as_mut() {
                        Some(board) => board.volume_db = value,
                        None => {
                            this.board = Some(SoundsBoard {
                                volume_db: value,
                                monitor: true,
                            });
                        }
                    }
                    // Push before the next paint so sync_sliders does not snap
                    // the fader back to the previous model value.
                    this.push_model(cx);
                    this.apply_sounds_settings(
                        SoundboardSettingsParams {
                            volume_db: Some(value),
                            ..Default::default()
                        },
                        cx,
                    );
                }
            }
            let _ = state;
            cx.notify();
        })
        .detach();
        cx.subscribe(&sync_ms, |this, state, event: &SliderEvent, cx| {
            // The Sync check set it while it was still under the finger.
            if this.model.audio.microphone.sync_locked {
                this.ui.sync_live = false;
                return;
            }
            let value = match event {
                SliderEvent::Change(v) | SliderEvent::Release(v) => v.end() as i32,
            };
            this.ui.sync_live = matches!(event, SliderEvent::Change(_));
            let studio = this.studio.clone();
            let reset = value == 0;
            this.run_studio(async move {
                studio.set_microphone_sync_offset(value, reset).await;
            });
            let _ = state;
            cx.notify();
        })
        .detach();

        cx.spawn(async move |this, cx| {
            loop {
                tokio::select! {
                    changed = studio_rx.changed() => if changed.is_err() { break },
                    changed = telemetry_rx.changed() => if changed.is_err() { break },
                    changed = levels_rx.changed() => if changed.is_err() { break },
                    changed = cloud_rx.changed() => if changed.is_err() { break },
                }
                let room_open = talk_show_room(cloud_rx.borrow_and_update().status.as_ref()).open;
                // Hidden, the page waits: `set_active` rebuilds it from the
                // Studio as it shows.
                let _ = this.update(cx, |panel, cx| {
                    panel.room_open = room_open;
                    if panel.active {
                        panel.push_model(cx);
                    }
                });
            }
        })
        .detach();
        // The Sounds strip follows the board wherever it changes (Studio's
        // Soundboard, a remote, an agent), and reads it again on a new
        // connection.
        let mut events = studio.backend().subscribe();
        cx.spawn(async move |this, cx| {
            loop {
                let event = match events.recv().await {
                    Ok(event) => event,
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                };
                let alive = match event {
                    BackendEvent::Ready(_) => this.update(cx, |panel, cx| panel.load_board(cx)),
                    BackendEvent::Untyped { event, payload } if event == SOUNDS_CHANGED_EVENT => {
                        this.update(cx, |panel, cx| {
                            let Some(board) = sounds_board_after_change(
                                payload,
                                panel.board,
                                panel.ui.sounds_gain_live,
                            ) else {
                                return;
                            };
                            if panel.board != Some(board) {
                                panel.board = Some(board);
                                if panel.active {
                                    panel.push_model(cx);
                                }
                            }
                        })
                    }
                    _ => continue,
                };
                if alive.is_err() {
                    break;
                }
            }
        })
        .detach();
        // Each More opens as it was left, launch to launch (`readMoreOpen`).
        let local = UiLocal::in_dir(&local_dir);
        let ui = SourcesUi {
            more: MORE_IDS
                .into_iter()
                .filter(|(_, id)| local.source_more_open(id))
                .map(|(key, _)| key)
                .collect(),
            ..SourcesUi::default()
        };
        let mut panel = Self {
            studio,
            local_dir,
            permissions,
            runtime,
            model,
            shell: None,
            ui,
            srt: srt_camera::SrtUi::default(),
            refreshing: false,
            board: None,
            board_loading: false,
            room_open,
            meters,
            meters_view,
            mic_drawn: DrawnMeter::default(),
            sys_drawn: DrawnMeter::default(),
            sounds_drawn: DrawnMeter::default(),
            settling: false,
            mic_gain,
            sys_gain,
            sounds_gain,
            sync_ms,
            mic_focus: cx.focus_handle(),
            sys_focus: cx.focus_handle(),
            sounds_focus: cx.focus_handle(),
            active: false,
        };
        panel.load_board(cx);
        panel
    }

    pub fn bind_shell(&mut self, shell: WeakEntity<Shell>) {
        self.shell = Some(shell);
    }

    /// The Shell says whether the page shows. Shown, it reads the Studio
    /// afresh (it skipped every change while hidden).
    pub fn set_active(&mut self, active: bool, cx: &mut Context<Self>) {
        // The standing-by microphone feeds this page's meter while it shows
        // (`StudioMicVisualProvider`); the grant is the one the Studio holds.
        self.report_meter_shown(active);
        if self.active == active {
            return;
        }
        self.active = active;
        if active {
            self.push_model(cx);
        }
    }

    fn load_board(&mut self, cx: &mut Context<Self>) {
        if self.board_loading {
            return;
        }
        self.board_loading = true;
        let studio = self.studio.clone();
        let runtime = self.runtime.clone();
        cx.spawn(async move |this, cx| {
            let result = runtime
                .spawn(async move { studio.backend().sounds_list().await })
                .await;
            let _ = this.update(cx, |panel, cx| {
                panel.board_loading = false;
                match result {
                    Ok(Ok(board)) => {
                        panel.board = Some(SoundsBoard {
                            volume_db: board.volume_db,
                            monitor: board.monitor,
                        });
                        panel.push_model(cx);
                    }
                    Ok(Err(err)) => {
                        eprintln!("[videorc-app] Sources sounds.list: {err}");
                        panel.schedule_board_retry(cx);
                    }
                    Err(err) => {
                        eprintln!("[videorc-app] Sources sounds.list join: {err}");
                        panel.schedule_board_retry(cx);
                    }
                }
            });
        })
        .detach();
    }

    fn schedule_board_retry(&mut self, cx: &mut Context<Self>) {
        if self.board.is_some() || self.board_loading {
            return;
        }
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(3)).await;
            let _ = this.update(cx, |panel, cx| {
                if panel.board.is_none() {
                    panel.load_board(cx);
                }
            });
        })
        .detach();
    }

    fn apply_sounds_settings(
        &mut self,
        settings: SoundboardSettingsParams,
        cx: &mut Context<Self>,
    ) {
        if let Some(board) = self.board.as_mut() {
            if let Some(volume_db) = settings.volume_db {
                board.volume_db = volume_db;
            }
            if let Some(monitor) = settings.monitor {
                board.monitor = monitor;
            }
        }
        let studio = self.studio.clone();
        let runtime = self.runtime.clone();
        cx.spawn(async move |this, cx| {
            let result = runtime
                .spawn(async move {
                    studio
                        .backend()
                        .sounds_request("sounds.settings", json!(settings))
                        .await
                })
                .await;
            let _ = this.update(cx, |panel, cx| {
                match result {
                    Ok(Ok(value)) => {
                        if let Ok(board) = serde_json::from_value::<
                            videorc_app_core::protocol::SoundboardState,
                        >(value)
                        {
                            panel.board = Some(SoundsBoard {
                                volume_db: board.volume_db,
                                monitor: board.monitor,
                            });
                        }
                        panel.push_model(cx);
                    }
                    Ok(Err(err)) => {
                        eprintln!("[videorc-app] Sources sounds.settings: {err}");
                        // Drop the optimistic value and reload the board.
                        panel.board = None;
                        panel.load_board(cx);
                    }
                    Err(err) => {
                        eprintln!("[videorc-app] Sources sounds.settings join: {err}");
                        panel.board = None;
                        panel.load_board(cx);
                    }
                }
            });
        })
        .detach();
    }

    fn rebuild(
        &mut self,
        snapshot: &StudioSnapshot,
        telemetry: &HealthTelemetry,
        levels: &MicLevels,
        media: &MediaAccessSnapshot,
        cx: &mut Context<Self>,
    ) {
        let meters_view = self.meters.step(snapshot, levels, Instant::now());
        self.ensure_meter_ticks(cx);
        if self.board.is_none() {
            self.load_board(cx);
        }
        let next = SourcesModel::of(
            snapshot,
            telemetry,
            levels,
            media,
            self.refreshing,
            self.board,
            self.room_open,
        );
        // The telemetry (about 12 a second) and `audio.levels` (about 20)
        // land here even while the page is hidden, and the Shell redraws the
        // whole window on this panel's notify: only a page that looks
        // different notifies, and a meter alone moves in the window's picture.
        let changed = self.model != next;
        self.model = next;
        if changed {
            self.meters_view = meters_view;
            cx.notify();
        } else if !self.show_levels(meters_view, cx) {
            cx.notify();
        }
    }

    /// As the Studio's: false when the page has to be drawn for the levels.
    fn show_levels(&mut self, levels: AudioMetersView, cx: &mut Context<Self>) -> bool {
        if levels == self.meters_view {
            return true;
        }
        let shown = self.mic_drawn.show(levels.microphone, cx)
            && self.sys_drawn.show(levels.system_audio, cx)
            && self.sounds_drawn.show(levels.sounds, cx);
        self.meters_view = levels;
        shown
    }

    fn ensure_meter_ticks(&mut self, cx: &mut Context<Self>) {
        if self.meters.settled() || self.settling {
            return;
        }
        self.settling = true;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(METER_TICK).await;
                let done = this
                    .update(cx, |panel, cx| {
                        if !panel.active {
                            return true;
                        }
                        // As the Studio's meters: borrows, and no draw.
                        let snapshot = panel.studio.watch();
                        let levels = panel.studio.mic_levels();
                        let view =
                            panel
                                .meters
                                .step(&snapshot.borrow(), &levels.borrow(), Instant::now());
                        let done = panel.meters.settled();
                        if !panel.show_levels(view, cx) {
                            cx.notify();
                        }
                        done
                    })
                    .ok()
                    .unwrap_or(true);
                if done {
                    let _ = this.update(cx, |panel, _| panel.settling = false);
                    break;
                }
            }
        })
        .detach();
    }

    fn focus_previous_strip(
        &mut self,
        _: &FocusPreviousStrip,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.move_strip_focus(-1, window, cx);
    }

    fn focus_next_strip(
        &mut self,
        _: &FocusNextStrip,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.move_strip_focus(1, window, cx);
    }

    fn move_strip_focus(&mut self, direction: i8, window: &mut Window, cx: &mut Context<Self>) {
        let has_system = self.model.audio.system_audio.is_some();
        let strips: Vec<FocusHandle> = if has_system {
            vec![
                self.mic_focus.clone(),
                self.sys_focus.clone(),
                self.sounds_focus.clone(),
            ]
        } else {
            vec![self.mic_focus.clone(), self.sounds_focus.clone()]
        };
        let current = strips
            .iter()
            .position(|handle| handle.contains_focused(window, cx));
        let index = match current {
            Some(i) => i as isize,
            None if direction > 0 => -1,
            None => strips.len() as isize,
        };
        let next = index + direction as isize;
        if next >= 0 && (next as usize) < strips.len() {
            window.focus(&strips[next as usize], cx);
        }
    }

    fn level_meter(
        &self,
        drawn: &DrawnMeter,
        label: &'static str,
        meter: videorc_app_core::studio::audio_mixer::MeterView,
        muted: bool,
        theme: &videorc_kit::tokens::Theme,
    ) -> AnyElement {
        segmented_meter(drawn, label, meter, muted, theme).into_any_element()
    }

    fn report_meter_shown(&self, shown: bool) {
        self.studio.set_microphone_meter_shown(
            videorc_app_core::studio::warm_microphone::MeterPage::Sources,
            shown,
        );
    }

    fn push_model(&mut self, cx: &mut Context<Self>) {
        self.rebuild(
            &self.studio.watch().borrow(),
            &self.studio.telemetry_now(),
            &self.studio.mic_levels().borrow(),
            &self.permissions.snapshot(),
            cx,
        );
    }

    fn sync_sliders(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mic = self.model.audio.microphone.row.gain_db as f32;
        if !self.ui.mic_gain_live {
            self.mic_gain.update(cx, |state, cx| {
                if (state.value().end() - mic).abs() >= 0.5 {
                    state.set_value(mic, window, cx);
                }
            });
        }
        if let Some(system) = self.model.audio.system_audio.as_ref() {
            let gain = system.row.gain_db as f32;
            if !self.ui.sys_gain_live {
                self.sys_gain.update(cx, |state, cx| {
                    if (state.value().end() - gain).abs() >= 0.5 {
                        state.set_value(gain, window, cx);
                    }
                });
            }
        }
        let sync = self.model.audio.microphone.sync_ms as f32;
        if !self.ui.sync_live {
            self.sync_ms.update(cx, |state, cx| {
                // A measured one lies between the slider's steps, up to half
                // a step from where the slider puts it.
                if (state.value().end() - sync).abs() > 5.0 {
                    state.set_value(sync, window, cx);
                }
            });
        }
        let sounds = self.model.audio.sounds.volume_db as f32;
        if !self.ui.sounds_gain_live {
            self.sounds_gain.update(cx, |state, cx| {
                if (state.value().end() - sounds).abs() >= 0.5 {
                    state.set_value(sounds, window, cx);
                }
            });
        }
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.refreshing {
            return;
        }
        self.refreshing = true;
        self.push_model(cx);
        let studio = self.studio.clone();
        let (tx, rx) = oneshot::channel();
        self.runtime.spawn(async move {
            let result = studio.refresh_sources().await;
            eprintln!("[videorc-app] Sources Refresh: {result:?}");
            let _ = tx.send(());
        });
        cx.spawn(async move |this, cx| {
            let _ = rx.await;
            let _ = this.update(cx, |panel, cx| {
                panel.refreshing = false;
                panel.push_model(cx);
            });
        })
        .detach();
    }

    fn select_device(&mut self, kind: SourceKind, value: String, cx: &mut Context<Self>) {
        cx.notify();
        let studio = self.studio.clone();
        let picked = (value != PICKER_NONE_VALUE).then_some(value);
        self.runtime.spawn(async move {
            let result = studio.select_source_device(kind, picked.as_deref()).await;
            eprintln!("[videorc-app] Sources select {kind:?}: {result:?}");
        });
    }

    fn mute_toggle(&mut self) {
        let studio = self.studio.clone();
        let muted = !studio
            .watch()
            .borrow()
            .settings
            .capture
            .audio
            .microphone_muted;
        self.runtime.spawn(async move {
            let ok = studio.request_microphone_mute(muted).await;
            eprintln!("[videorc-app] Sources mute: {ok}");
        });
    }

    fn run_studio(&self, job: impl std::future::Future<Output = ()> + Send + 'static) {
        self.runtime.spawn(job);
    }

    fn run_alert(&mut self, pane: SystemPermissionPane, cx: &mut Context<Self>) {
        let media = self.permissions.snapshot();
        let snapshot = self.studio.watch().borrow().clone();
        let inputs = permission_inputs(&snapshot, Some(&media));
        let row = match pane {
            SystemPermissionPane::ScreenRecording => inputs.screen.as_ref(),
            SystemPermissionPane::Camera => inputs.camera.as_ref(),
            SystemPermissionPane::Microphone => inputs.microphone.as_ref(),
            SystemPermissionPane::Privacy => None,
        };
        let Some(action) = row.and_then(|row| row.action) else {
            return;
        };
        self.ui.pending_alert = Some(pane);
        cx.notify();
        match action {
            GrantAction::RequestMediaAccess => {
                let task = self.permissions.request(cx, pane);
                cx.spawn(async move |this, cx| {
                    let _ = task.await;
                    let _ = this.update(cx, |panel, cx| {
                        panel.ui.pending_alert = None;
                        panel.push_model(cx);
                    });
                })
                .detach();
            }
            GrantAction::OpenSettings => {
                let _ = self.permissions.open_settings(cx, pane);
                self.ui.pending_alert = None;
                cx.notify();
            }
            GrantAction::Relaunch => {
                let task = self.permissions.relaunch(cx);
                cx.spawn(async move |this, cx| {
                    let _ = task.await;
                    let _ = this.update(cx, |panel, cx| {
                        panel.ui.pending_alert = None;
                        cx.notify();
                    });
                })
                .detach();
            }
        }
    }

    /// Runs `go` on the shell once this panel's own update is over. A page
    /// change tells this panel it left (`set_active`), which would update it
    /// again while the click that asked is still updating it (a panic).
    fn with_shell(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
        go: impl FnOnce(&mut Shell, &mut Window, &mut Context<Shell>) + 'static,
    ) {
        let Some(shell) = self.shell.clone() else {
            return;
        };
        window.defer(cx, move |window, cx| {
            let _ = shell.update(cx, |shell, cx| go(shell, window, cx));
        });
    }

    fn open_page(&mut self, page: PageId, window: &mut Window, cx: &mut Context<Self>) {
        self.with_shell(window, cx, move |shell, window, cx| {
            shell.open_page(page, window, cx)
        });
    }

    /// The System audio issue's "Open Permissions": Settings on its
    /// Permissions tab, as the Studio's row opens it.
    fn open_permissions(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.with_shell(window, cx, |shell, window, cx| {
            shell.open_settings(
                Some(videorc_app_core::settings_page::SettingsTab::Permissions),
                window,
                cx,
            );
        });
    }

    /// Ready cameras' Set keys (plan 279).
    fn open_shortcuts(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.with_shell(window, cx, |shell, window, cx| {
            shell.open_settings(
                Some(videorc_app_core::settings_page::SettingsTab::Shortcuts),
                window,
                cx,
            );
        });
    }

    /// P283: Open Scenes brings the Studio's Scenes section into view.
    fn open_studio_scenes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.with_shell(window, cx, |shell, window, cx| {
            shell.open_studio_scenes(window, cx)
        });
    }

    fn toggle_more(&mut self, key: &'static str, cx: &mut Context<Self>) {
        let open = self.ui.more.insert(key);
        if !open {
            self.ui.more.remove(key);
        }
        // `writeMoreOpen`: a store that can't be written only means More
        // opens shut next time.
        if let Some((_, id)) = MORE_IDS.into_iter().find(|(more, _)| *more == key) {
            let _ = UiLocal::in_dir(&self.local_dir).set_source_more_open(id, open);
        }
        cx.notify();
    }

    /// A picker's line under its trigger, with an id of its own: a text's
    /// default id is made from its words, so two lines that say the same
    /// were one accessibility node twice.
    fn picker_line(
        &self,
        t: &videorc_kit::tokens::Theme,
        id: String,
        text_value: impl Into<SharedString>,
    ) -> impl IntoElement {
        div()
            .type_scale(text::META)
            .text_color(hsla(t.muted_foreground))
            .child(static_text_with_id(id, text_value))
    }
}

/// The lines under a device picker, in order: the list's status, why it is
/// off, then the live switch status. A line that repeats one above it is left
/// out: while a session runs on Linux, the reason a source can't change is
/// also the switch status, and it showed twice (Electron's `DevicePicker`
/// shows the switch status alone). Each line is named by its role.
fn picker_lines<'a>(
    list_status: &'a str,
    disabled_reason: Option<&'a str>,
    switch_line: Option<&'a str>,
) -> Vec<(&'static str, &'a str)> {
    let mut lines: Vec<(&'static str, &'a str)> = Vec::new();
    for (role, words) in [
        ("list-status", Some(list_status)),
        ("disabled-reason", disabled_reason),
        ("switch-status", switch_line),
    ] {
        let Some(words) = words.filter(|words| !words.is_empty()) else {
            continue;
        };
        if lines.iter().all(|(_, shown)| *shown != words) {
            lines.push((role, words));
        }
    }
    lines
}

impl SourcesPanel {
    /// `SourcePermissionAlertsView`: `flex flex-col gap-2 px-gutter pt-3`.
    fn render_alerts(
        &self,
        alerts: &[SourcePermissionAlert],
        device_problem: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut column = div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .px(px(size::GUTTER))
            .pt(px(12.));
        for alert in alerts {
            let pane = alert.pane;
            let pending = self.ui.pending_alert == Some(pane);
            let entity = cx.entity();
            column = column.child(
                Alert::new(format!("alert-{}", pane.as_str()))
                    .variant(AlertVariant::Warning)
                    .title(alert.title.clone())
                    .description(static_text_with_id(
                        format!("alert-{}-description", pane.as_str()),
                        alert.description.clone(),
                    ))
                    .action(
                        Button::new(format!("alert-action-{}", pane.as_str()))
                            .label(if pending {
                                SharedString::from("…")
                            } else {
                                alert.action_label.clone().into()
                            })
                            .variant(ButtonVariant::Outline)
                            .disabled(pending)
                            .on_click(move |_, _, cx| {
                                entity.update(cx, |panel, cx| panel.run_alert(pane, cx));
                            }),
                    ),
            );
        }
        if device_problem {
            let entity = cx.entity();
            column = column.child(
                Alert::new("device-problem")
                    .variant(AlertVariant::Quiet)
                    .title(page_copy::DEVICE_PROBLEM)
                    // Under the words, in flow, as Electron's sits
                    // (`AlertDescription`).
                    .description(
                        div().flex().pt(px(6.)).child(
                            Button::new("open-health")
                                .label(OPEN_HEALTH_LABEL)
                                .size(ButtonSize::Xs)
                                // A real button (owner, 2026-11-27): an app's
                                // actions are never text links.
                                .variant(ButtonVariant::Outline)
                                .on_click(move |_, window, cx| {
                                    entity.update(cx, |panel, cx| {
                                        panel.open_page(PageId::Diagnostics, window, cx);
                                    });
                                }),
                        ),
                    ),
            );
        }
        column.into_any_element()
    }

    /// The device picker with its lines under the trigger (the list's
    /// status, why it is off, and `SourceSwitchStatus`), as the React
    /// `DevicePicker`'s description sits under it.
    #[allow(clippy::too_many_arguments)]
    fn render_picker(
        &self,
        id: &'static str,
        kind: SourceKind,
        picker: &PickerView,
        disabled: bool,
        disabled_reason: Option<&str>,
        switch_line: Option<String>,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let entity = cx.entity();
        let mut block = div().flex().flex_col().min_w(px(0.)).gap(px(6.)).child(
            fill_select(
                id,
                picker_accessibility_label(kind),
                picker,
                disabled,
                (kind == SourceKind::Capture).then(|| picker_copy(kind).search),
            )
            .on_change(move |value, _, cx| {
                entity.update(cx, |panel, cx| {
                    panel.select_device(kind, value.to_string(), cx);
                });
            }),
        );
        for (role, words) in
            picker_lines(&picker.list_status, disabled_reason, switch_line.as_deref())
        {
            block = block.child(self.picker_line(t, format!("{id}-{role}"), words.to_string()));
        }
        block.into_any_element()
    }

    /// One Video `SourceItem` (`video-sources.tsx`): the header row with its
    /// icon and status, then the body under the title: picker, facts (or
    /// the camera's shortfall), the scene line with Open Scenes, the
    /// Synthetic or Low-light switch, the SRT Camera's fields, and the
    /// status hint last.
    #[allow(clippy::too_many_arguments)]
    fn render_video_row(
        &self,
        title: &'static str,
        icon_name: IconName,
        kind: SourceKind,
        picker_id: &'static str,
        video: &VideoSourceView,
        synthetic: Option<SyntheticView>,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let disabled = video.disabled || video.row.disabled_reason.is_some();
        let mut row = ListRow::new(format!("{picker_id}-title"), title).icon(source_icon(
            icon_name,
            video.disabled,
            t,
        ));
        if let Some(status) = video.status.as_ref() {
            row = row.child(status_chip(
                format!("{picker_id}-status"),
                status.label.clone(),
                status.tone,
            ));
        }
        let mut body = item_body().child(self.render_picker(
            picker_id,
            kind,
            &video.row.picker,
            disabled,
            video.row.disabled_reason.as_deref(),
            video.row.status.as_ref().map(|line| line.message.clone()),
            t,
            cx,
        ));
        if let Some(shortfall) = video.shortfall.as_ref() {
            body = body.child(
                Alert::new(format!("{picker_id}-shortfall"))
                    .variant(AlertVariant::Warning)
                    .title(shortfall.clone()),
            );
        } else if let Some(facts) = video.facts.as_ref() {
            body = body.child(facts_line(t, facts.clone()));
        }
        if let Some(scene) = video.scene.as_ref() {
            let entity = cx.entity();
            // The action keeps the line's end, however the words wrap.
            body = body.child(
                div()
                    .flex()
                    // GPUI's baseline follows a wrapped line's last row; the
                    // action sits on the first, as Electron's does.
                    .items_start()
                    .justify_between()
                    .gap(px(12.))
                    .type_scale(text::META)
                    .text_color(hsla(t.muted_foreground))
                    .child(div().min_w(px(0.)).child(static_text(scene.line.clone())))
                    .child(
                        // The 24 px Xs button centred on the 16 px first
                        // line: a real button, never a text link (owner,
                        // 2026-11-27), so its edge is the column's.
                        div().flex_none().mt(px(-4.)).child(
                            Button::new(format!("{picker_id}-open-scenes"))
                                .label(scene.open_label)
                                .size(ButtonSize::Xs)
                                .variant(ButtonVariant::Outline)
                                .on_click(move |_, window, cx| {
                                    entity.update(cx, |panel, cx| {
                                        panel.open_studio_scenes(window, cx);
                                    });
                                }),
                        ),
                    ),
            );
        }
        if let Some(synthetic) = synthetic {
            let entity = cx.entity();
            body = body.child(labelled_switch(
                t,
                page_copy::SYNTHETIC,
                page_copy::SYNTHETIC_DESCRIPTION,
                Switch::new("synthetic-switch")
                    .accessibility_label(page_copy::SYNTHETIC)
                    .checked(synthetic.checked)
                    .disabled(synthetic.disabled)
                    .on_change(move |value, _, cx| {
                        entity.update(cx, |panel, _| {
                            let studio = panel.studio.clone();
                            panel.run_studio(async move {
                                let _ = studio.set_test_pattern(value).await;
                            });
                        });
                    }),
            ));
        }
        if let Some(low_light) = video.low_light.as_ref() {
            let entity = cx.entity();
            body = body.child(labelled_switch(
                t,
                low_light.label,
                low_light.description,
                Switch::new("low-light-switch")
                    .accessibility_label(low_light.label)
                    .checked(low_light.checked)
                    .disabled(low_light.disabled)
                    .on_change(move |value, _, cx| {
                        entity.update(cx, |panel, _| {
                            let studio = panel.studio.clone();
                            panel.run_studio(async move {
                                let _ = studio.set_camera_low_light(value).await;
                            });
                        });
                    }),
            ));
        }
        if let Some(srt) = video.srt.as_ref() {
            body = body.child(self.render_srt_fields(srt, t, cx));
        }
        if let Some(hint) = video.status.as_ref().and_then(|s| s.hint.as_ref()) {
            body = body.child(hint_line(
                t,
                SharedString::from(format!("{picker_id}-hint")),
                hint.clone(),
            ));
        }
        div()
            .flex()
            .flex_col()
            .child(item_header(row))
            .child(body)
            .into_any_element()
    }

    /// The Microphone `SourceItem` (`MicrophoneChannel`): Mute in the
    /// header; the picker, the level, Gain and Noise reduction in the body
    /// (whether or not a microphone is chosen); Sync and Keep microphone
    /// ready folded into More.
    fn render_microphone(
        &self,
        mic: &videorc_app_core::studio::sources_audio::MicrophoneChannelView,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let more = self.ui.more.contains("mic");
        let muted = mic.row.muted;
        let mut row = ListRow::new("mic-title", audio_mixer::copy::MICROPHONE).icon(source_icon(
            IconName::Microphone,
            false,
            t,
        ));
        if let Some(tag) = mic.sync_tag.as_ref() {
            row = row.alias(tag_badge(tag.clone()));
        }
        if let Some(chip) = mic.chip.as_ref() {
            row = row.child(status_chip("mic-chip", chip.label.clone(), chip.tone));
        }
        let entity = cx.entity();
        row = row.child(header_control(
            "mic-mute-slot",
            mute_button(muted, move |_, _, cx| {
                entity.update(cx, |panel, _| panel.mute_toggle());
            }),
        ));
        let entity = cx.entity();
        row = row.child(header_control(
            "mic-more-slot",
            more_button(
                "more-mic",
                audio_copy::MORE_MICROPHONE,
                more,
                t,
                move |_, _, cx| {
                    entity.update(cx, |panel, cx| panel.toggle_more("mic", cx));
                },
            ),
        ));
        let entity = cx.entity();
        let header = item_header_more(row, "mic-header-more", move |_, _, cx| {
            entity.update(cx, |panel, cx| panel.toggle_more("mic", cx));
        });

        let mut body = item_body().child(self.render_picker(
            "mic-picker",
            SourceKind::Microphone,
            &mic.row.picker,
            mic.row.disabled_reason.is_some(),
            mic.row.disabled_reason.as_deref(),
            mic.row.status.as_ref().map(|line| line.message.clone()),
            t,
            cx,
        ));
        if !mic.selected {
            body = body.child(facts_line(t, audio_copy::NO_MICROPHONE));
        }
        body = body.child(self.level_meter(
            &self.mic_drawn,
            audio_mixer::copy::MICROPHONE_LEVEL,
            self.meters_view.microphone,
            muted || !mic.selected,
            t,
        ));
        let gain_value = match mic.row.gain_reset.clone() {
            Some(reset) => {
                let entity = cx.entity();
                reset_value(
                    "mic-gain-reset",
                    mic.row.gain_text.clone(),
                    reset,
                    t,
                    move |_, _, cx| {
                        entity.update(cx, |panel, _| {
                            let studio = panel.studio.clone();
                            panel.run_studio(async move {
                                studio.set_microphone_gain(0.0).await;
                            });
                        });
                    },
                )
            }
            None => value_text(t, mic.row.gain_text.clone()).into_any_element(),
        };
        body = body.child(control_row(
            t,
            audio_mixer::copy::GAIN,
            Slider::new(&self.mic_gain).accessibility_label(audio_mixer::copy::MICROPHONE_GAIN),
            gain_value,
        ));
        if let Some(line) = mic.level_line {
            body = body.child(facts_line(t, line));
        }
        let entity = cx.entity();
        body = body.child(
            SettingsRow::new("noise-reduction", audio_copy::NOISE_REDUCTION)
                // Electron: a bare horizontal Field inside the strip, no inset.
                .flush(true)
                .description_balanced(mic.noise_reduction.description.clone())
                .child(
                    Switch::new("noise-reduction-switch")
                        .accessibility_label(audio_copy::NOISE_REDUCTION)
                        .small(true)
                        .checked(mic.noise_reduction.checked)
                        .disabled(mic.noise_reduction.disabled)
                        .on_change(move |value, _, cx| {
                            entity.update(cx, |panel, _| {
                                let studio = panel.studio.clone();
                                panel.run_studio(async move {
                                    studio.set_microphone_noise_suppression(value).await;
                                });
                            });
                        }),
                ),
        );

        let more_area = more.then(|| {
            let sync = mic.sync_ms;
            let mut readout = div().flex().items_center().gap(px(4.));
            if sync != 0 && !mic.sync_locked {
                let entity = cx.entity();
                readout = readout.child(
                    Button::new("sync-reset")
                        .label("Reset")
                        .size(ButtonSize::Xs)
                        .variant(ButtonVariant::Outline)
                        .on_click(move |_, _, cx| {
                            entity.update(cx, |panel, _| {
                                let studio = panel.studio.clone();
                                panel.run_studio(async move {
                                    studio.set_microphone_sync_offset(0, true).await;
                                });
                            });
                        }),
                );
            }
            let value = if mic.sync_locked {
                videorc_app_core::cameras::sync_copy::signed_ms(sync)
            } else {
                format!("{sync:+} ms")
            };
            readout = readout.child(value_text(t, value));
            let mut area = item_more(t).child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(8.))
                            .child(
                                div()
                                    .text_size(px(14.))
                                    .line_height(px(20.))
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .child(audio_copy::MICROPHONE_SYNC),
                            )
                            .child(readout),
                    )
                    .child(
                        Slider::new(&self.sync_ms)
                            .accessibility_label(audio_copy::MICROPHONE_SYNC)
                            .disabled(mic.sync_locked),
                    )
                    .child(facts_line(t, mic.sync_description.clone())),
            );
            if let Some(keep) = mic.keep_ready.as_ref() {
                let entity = cx.entity();
                area = area.child(
                    SettingsRow::new("keep-ready", audio_copy::KEEP_READY)
                        .description_balanced(keep.description.clone())
                        .child(
                            Switch::new("keep-ready-switch")
                                .accessibility_label(audio_copy::KEEP_READY)
                                .small(true)
                                .checked(keep.checked)
                                .on_change(move |value, _, cx| {
                                    entity.update(cx, |panel, _| {
                                        let studio = panel.studio.clone();
                                        panel.run_studio(async move {
                                            studio.set_keep_microphone_warm(value).await;
                                        });
                                    });
                                }),
                        ),
                );
            }
            area
        });

        div()
            .id("sources-channel-strip-microphone")
            .role(gpui::Role::Group)
            .aria_label(audio_mixer::copy::MICROPHONE)
            .track_focus(&self.mic_focus)
            .tab_index(0)
            .child(
                div()
                    .id(mic.focus)
                    .flex()
                    .flex_col()
                    .child(header)
                    .child(body)
                    .children(more_area),
            )
            .into_any_element()
    }

    /// The System audio `SourceItem` (`SystemAudioSettings`): the switch in
    /// the header; what it captures; while on, its level and Gain; then any
    /// issue. The echo guard and the notes sit in More.
    fn render_system_audio(
        &self,
        system: &videorc_app_core::studio::sources_audio::SystemAudioChannelView,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let more = self.ui.more.contains("system");
        // Off is the row alone, with or without the permission; turned on
        // without it, the row dims under its "Needs permission" chip.
        let off = system.row.permission_required && system.row.checked;
        let mut row = ListRow::new("system-title", audio_mixer::copy::SYSTEM_AUDIO)
            .icon(source_icon(IconName::Desktop, off, t));
        if let Some(chip) = system.chip.as_ref() {
            row = row.child(status_chip("system-chip", chip.label.clone(), chip.tone));
        } else if let Some(chip) = system.row.chip.as_ref() {
            row = row.child(status_chip(
                "system-row-chip",
                chip.label,
                ChipTone::Neutral,
            ));
        }
        let entity = cx.entity();
        row = row.child(header_control(
            "system-switch-slot",
            Switch::new("system-audio-toggle")
                .accessibility_label(audio_mixer::copy::SYSTEM_AUDIO)
                .small(true)
                .checked(system.row.checked)
                .disabled(system.row.disabled)
                .on_change(move |value, _, cx| {
                    entity.update(cx, |panel, _| {
                        let studio = panel.studio.clone();
                        panel.run_studio(async move {
                            studio.set_system_audio_enabled(value).await;
                        });
                    });
                }),
        ));
        let entity = cx.entity();
        row = row.child(header_control(
            "system-more-slot",
            more_button(
                "more-system",
                audio_copy::MORE_SYSTEM_AUDIO,
                more,
                t,
                move |_, _, cx| {
                    entity.update(cx, |panel, cx| panel.toggle_more("system", cx));
                },
            ),
        ));
        let entity = cx.entity();
        let header = item_header_more(row, "system-header-more", move |_, _, cx| {
            entity.update(cx, |panel, cx| panel.toggle_more("system", cx));
        });

        let mut body = item_body().child(facts_line(t, system.facts.clone()));
        if system.row.show_level {
            body = body.child(self.level_meter(
                &self.sys_drawn,
                audio_mixer::copy::SYSTEM_AUDIO_LEVEL,
                self.meters_view.system_audio,
                false,
                t,
            ));
        } else if system.row.idle_line {
            body = body.child(facts_line(t, audio_mixer::copy::IDLE_LINE));
        }
        if system.row.show_gain {
            let gain_value = match system.row.gain_reset.clone() {
                Some(reset) if !off => {
                    let entity = cx.entity();
                    reset_value(
                        "sys-gain-reset",
                        system.row.gain_text.clone(),
                        reset,
                        t,
                        move |_, _, cx| {
                            entity.update(cx, |panel, _| {
                                let studio = panel.studio.clone();
                                panel.run_studio(async move {
                                    studio.set_system_audio_gain(-6.0).await;
                                });
                            });
                        },
                    )
                }
                _ => value_text(t, system.row.gain_text.clone()).into_any_element(),
            };
            body = body.child(control_row(
                t,
                audio_mixer::copy::GAIN,
                Slider::new(&self.sys_gain)
                    .accessibility_label(audio_mixer::copy::SYSTEM_AUDIO_GAIN)
                    .disabled(off),
                gain_value,
            ));
        }
        if let Some(issue) = system.issue.clone() {
            let mut alert = Alert::new("system-issue")
                .variant(AlertVariant::Warning)
                .title(issue);
            if let Some(action) = system.issue_action {
                let label = match action {
                    IssueAction::OpenPermissions => audio_mixer::copy::OPEN_PERMISSIONS,
                    IssueAction::Resume => audio_mixer::copy::RESUME,
                };
                let entity = cx.entity();
                // Under the words, in flow: `Alert::action` keeps 72 px for its
                // control, which "Open Permissions" overran onto the text.
                alert = alert.description(
                    div().flex().pt(px(6.)).child(
                        Button::new("system-issue-action")
                            .label(label)
                            .size(ButtonSize::Xs)
                            .variant(ButtonVariant::Outline)
                            .on_click(move |_, window, cx| {
                                entity.update(cx, |panel, cx| match action {
                                    IssueAction::OpenPermissions => {
                                        panel.open_permissions(window, cx);
                                    }
                                    IssueAction::Resume => {
                                        let studio = panel.studio.clone();
                                        panel.run_studio(async move {
                                            studio.resume_system_audio().await;
                                        });
                                    }
                                });
                            }),
                    ),
                );
            }
            body = body.child(alert);
        }

        let more_area = more.then(|| {
            let entity = cx.entity();
            item_more(t)
                .child(
                    SettingsRow::new("echo-guard", audio_copy::ECHO_GUARD)
                        .description_balanced(system.echo_guard_description.clone())
                        .child(
                            Switch::new("echo-guard-switch")
                                .accessibility_label(audio_copy::ECHO_GUARD)
                                .small(true)
                                .checked(system.echo_guard)
                                .disabled(off)
                                .on_change(move |value, _, cx| {
                                    entity.update(cx, |panel, _| {
                                        let studio = panel.studio.clone();
                                        panel.run_studio(async move {
                                            studio.set_system_audio_echo_guard(value).await;
                                        });
                                    });
                                }),
                        ),
                )
                .child(
                    div().flex().flex_col().gap(px(4.)).children(
                        system
                            .notes
                            .iter()
                            .map(|note| facts_line(t, format!("• {note}"))),
                    ),
                )
        });

        div()
            .id("sources-channel-strip-system-audio")
            .role(gpui::Role::Group)
            .aria_label(audio_mixer::copy::SYSTEM_AUDIO)
            .track_focus(&self.sys_focus)
            .tab_index(0)
            .child(
                div()
                    .id(system.focus)
                    .flex()
                    .flex_col()
                    .child(header)
                    .child(body)
                    .children(more_area),
            )
            .into_any_element()
    }

    /// The Sounds `SourceItem` (`SoundsSettings`): the level or its idle
    /// line, Level, and Hear sounds yourself.
    fn render_sounds(
        &self,
        sounds: &videorc_app_core::studio::sources_audio::SoundsChannelView,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let disabled = sounds.disabled;
        let row = ListRow::new("sounds-title", audio_copy::SOUNDS).icon(source_icon(
            IconName::SpeakerHigh,
            disabled,
            t,
        ));
        let mut body = item_body();
        if sounds.show_level {
            body = body.child(self.level_meter(
                &self.sounds_drawn,
                audio_copy::SOUNDS_LEVEL,
                self.meters_view.sounds,
                false,
                t,
            ));
        } else {
            body = body.child(facts_line(t, audio_copy::SOUNDS_IDLE));
        }
        let level_value = match sounds.volume_reset.clone() {
            Some(reset) if !disabled => {
                let entity = cx.entity();
                reset_value(
                    "sounds-level-reset",
                    sounds.volume_text.clone(),
                    reset,
                    t,
                    move |_, _, cx| {
                        entity.update(cx, |panel, cx| {
                            panel.apply_sounds_settings(
                                SoundboardSettingsParams {
                                    volume_db: Some(SOUNDS_VOLUME_DEFAULT),
                                    ..Default::default()
                                },
                                cx,
                            );
                        });
                    },
                )
            }
            _ => value_text(t, sounds.volume_text.clone()).into_any_element(),
        };
        body = body.child(control_row(
            t,
            audio_copy::LEVEL,
            Slider::new(&self.sounds_gain)
                .accessibility_label(audio_copy::SOUNDS_LEVEL)
                .disabled(disabled),
            level_value,
        ));
        let entity = cx.entity();
        body = body.child(
            SettingsRow::new("hear-sounds", audio_copy::HEAR_SOUNDS)
                // Electron: a bare horizontal Field inside the strip, no inset.
                .flush(true)
                .description_balanced(audio_copy::HEAR_SOUNDS_DESCRIPTION)
                .child(
                    Switch::new("hear-sounds-switch")
                        .accessibility_label(audio_copy::HEAR_SOUNDS)
                        .small(true)
                        .checked(sounds.monitor)
                        .disabled(disabled)
                        .on_change(move |value, _, cx| {
                            entity.update(cx, |panel, cx| {
                                panel.apply_sounds_settings(
                                    SoundboardSettingsParams {
                                        monitor: Some(value),
                                        ..Default::default()
                                    },
                                    cx,
                                );
                            });
                        }),
                ),
        );

        div()
            .id("sources-channel-strip-sounds")
            .role(gpui::Role::Group)
            .aria_label(audio_copy::SOUNDS)
            .track_focus(&self.sounds_focus)
            .tab_index(0)
            .child(div().flex().flex_col().child(item_header(row)).child(body))
            .into_any_element()
    }
}

impl Render for SourcesPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.mic_drawn.forget();
        self.sys_drawn.forget();
        self.sounds_drawn.forget();
        self.sync_sliders(window, cx);
        self.sync_srt_port(window, cx);
        let t = theme::current(window, cx).theme();
        let page = self.model.page.clone();
        let audio = self.model.audio.clone();
        let refresh_label = if page.refreshing {
            page_copy::REFRESHING
        } else {
            page_copy::REFRESH
        };
        let entity = cx.entity();

        // `PageHeader` (`px-gutter flex items-center gap-3 py-2 border-b`):
        // the intro line with Refresh at its end. The toolbar names the page.
        let header = div()
            .flex()
            .items_center()
            .gap(px(12.))
            .px(px(size::GUTTER))
            .py(px(8.))
            .border_b_1()
            .border_color(hsla(t.border))
            .child(
                div()
                    .min_w(px(0.))
                    .flex_1()
                    .type_scale(text::META)
                    .text_color(hsla(t.muted_foreground))
                    // A text node, so a screen reader hears that changes
                    // apply live.
                    .child(static_text_with_id("sources-intro", page.description)),
            )
            .child(
                Button::new("sources-refresh")
                    .variant(ButtonVariant::Outline)
                    .accessibility_label(refresh_label)
                    .tooltip(page_copy::REFRESH_TOOLTIP)
                    .disabled(page.refreshing)
                    .child(icon(IconName::ArrowsClockwise, 16.0, hsla(t.foreground)))
                    .child(refresh_label)
                    .on_click(move |_, _, cx| {
                        entity.update(cx, |panel, cx| panel.refresh(cx));
                    }),
            );

        // The Video column: Screen and Camera, one grouped list.
        let video = PanelSection::new("sources-video")
            .title(page_copy::VIDEO)
            .description_text(page.video_description)
            .last(true)
            .child(
                GroupedList::new()
                    .item(self.render_video_row(
                        sources::copy::SCREEN,
                        IconName::Monitor,
                        SourceKind::Capture,
                        "screen-picker",
                        &page.screen,
                        page.synthetic,
                        t,
                        cx,
                    ))
                    .item(self.render_video_row(
                        section_copy::CAMERA,
                        IconName::VideoCamera,
                        SourceKind::Camera,
                        "camera-picker",
                        &page.camera,
                        None,
                        t,
                        cx,
                    )),
            );

        // Plan 279: the cameras that stay open for a cut, right under it.
        let keys_panel = cx.entity();
        let ready_cameras = crate::cameras::ready::section(
            move |window, cx| {
                keys_panel.update(cx, |panel, cx| panel.open_shortcuts(window, cx));
            },
            t,
            cx,
        );

        // Plan 279 M8: one clock for two or more of them, right under them.
        let camera_sync = crate::cameras::sync::section(t, window, cx);

        // The Audio column: Microphone, System audio, then Sounds, one
        // grouped list inside the mixer's key map.
        let mut channels =
            GroupedList::new().item(self.render_microphone(&audio.microphone, t, cx));
        if let Some(system) = audio.system_audio.as_ref() {
            channels = channels.item(self.render_system_audio(system, t, cx));
        }
        channels = channels.item(self.render_sounds(&audio.sounds, t, cx));
        let audio_col = PanelSection::new("sources-audio")
            .title(audio_copy::AUDIO)
            .description_text(audio.description)
            .last(true)
            // `microphone.processingDetail ? <Alert>…` above the mixer: the
            // room is open. A polite status line named by its title.
            .children(audio.room_microphone.as_ref().map(|room| {
                Alert::new(ROOM_MICROPHONE_ALERT_ID)
                    .title(room.title)
                    // Named words, not raw text: a screen reader reads them.
                    .description(static_text_with_id(
                        "sources-room-microphone-text",
                        room.detail,
                    ))
            }))
            .child(channels);

        let audio_mixer = div()
            .id("sources-audio-channels")
            .key_context(KEY_CONTEXT)
            .on_action(cx.listener(Self::focus_previous_strip))
            .on_action(cx.listener(Self::focus_next_strip))
            .child(audio_col);

        div()
            .id("sources-page")
            .flex()
            .flex_col()
            .size_full()
            .min_h(px(0.))
            .font_family(FONT)
            .bg(hsla(t.glass_solid))
            .text_color(hsla(t.foreground))
            .type_scale(text::META)
            .child(
                ScrollArea::new("sources-scroll").child(
                    div()
                        .flex()
                        .flex_col()
                        .min_h_full()
                        .child(header)
                        .children(
                            (!page.alerts.is_empty() || page.device_problem)
                                .then(|| self.render_alerts(&page.alerts, page.device_problem, cx)),
                        )
                        // `ConfigGrid` + `CONFIG_GRID_PAIR`: two flush columns
                        // that fill the height, a hairline between them.
                        .child(
                            div()
                                .flex()
                                .flex_1()
                                .min_w(px(0.))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w(px(0.))
                                        .border_r_1()
                                        .border_color(hsla(t.border))
                                        .child(video)
                                        .children(ready_cameras)
                                        .children(camera_sync),
                                )
                                .child(div().flex_1().min_w(px(0.)).child(audio_mixer)),
                        ),
                ),
            )
            .child(self.render_srt_renew_dialog(cx))
            .children(crate::cameras::sync::dialog(t, cx))
    }
}

#[cfg(test)]
mod level_tests {
    use gpui::{TestAppContext, VisualTestContext};
    use videorc_app_core::studio::StudioConfig;
    use videorc_app_core::{BackendClient, BackendState, ClientConfig, Studio};

    use super::*;
    use crate::screens::studio::audio::meter::testing::{draws, shown};

    /// As the Studio's (`a_moving_level_moves_the_meter_and_draws_nothing`).
    #[gpui::test]
    fn a_moving_level_draws_nothing_here_either(cx: &mut TestAppContext) {
        cx.update(videorc_kit::init);
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _entered = runtime.enter();
        let (_backend, state) = tokio::sync::watch::channel(BackendState::Starting {
            generation: 0,
            attempt: None,
        });
        let (client, _) = BackendClient::start(state, ClientConfig::default());
        let studio = Arc::new(Studio::new(Arc::new(client), StudioConfig::default()));
        let permissions = Permissions::for_tests(runtime.handle());
        let mut snapshot = studio.snapshot();
        snapshot.settings.capture.sources.microphone_id = Some("mic:test".into());
        let telemetry = studio.telemetry().borrow().clone();
        let media = permissions.snapshot();
        let dir = std::env::temp_dir().join(format!("videorc-w199-sources-{}", std::process::id()));
        let handle = runtime.handle().clone();
        let panel = cx.new(|cx| {
            let mut panel = SourcesPanel::new(studio, permissions, handle, dir, cx);
            panel.active = true;
            panel
        });
        let (counted, window) = shown(panel.clone(), cx);

        let hear = |peak_db: f64, window: &mut VisualTestContext| {
            std::thread::sleep(Duration::from_millis(25));
            let levels = MicLevels {
                at: Some(Instant::now()),
                microphone_peak_db: Some(peak_db),
                ..MicLevels::default()
            };
            panel.update(window, |panel, cx| {
                panel.rebuild(&snapshot, &telemetry, &levels, &media, cx)
            });
            window.run_until_parked();
            panel.read_with(window, |panel, _| panel.meters_view.microphone)
        };
        for _ in 0..6 {
            hear(-12., window);
        }
        let before = draws(&counted, window);
        let mut seen = std::collections::HashSet::new();
        for peak_db in [-50., -50., -50., -50., -50., -3., -3., -3.] {
            let meter = hear(peak_db, window);
            seen.insert(meter.lit);
            window.update(|window, cx| {
                let drawn = &panel.read(cx).mic_drawn;
                // Muted: the page's device list doesn't have the microphone.
                assert_eq!(drawn.picture(window), drawn.expected(meter, true));
            });
        }
        assert!(seen.len() > 2, "the level has to move: {seen:?}");
        assert_eq!(draws(&counted, window), before);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picker_accessibility_labels_match_electron_device_pickers() {
        assert_eq!(
            picker_accessibility_label(SourceKind::Capture),
            "Screen / window"
        );
        assert_eq!(picker_accessibility_label(SourceKind::Camera), "Camera");
        assert_eq!(
            picker_accessibility_label(SourceKind::Microphone),
            "Microphone"
        );
    }

    /// Warchief, 2026-12-04: Sources during a take on Linux drew "Changing
    /// the screen during a session isn't available on Linux yet. …" as the
    /// reason and as the switch status, one a11y node twice (a debug panic).
    #[test]
    fn a_picker_line_that_repeats_one_above_it_shows_once() {
        let blocked = "Changing the screen during a session isn't available on Linux yet. Stop, change it, then start again.";
        assert_eq!(
            picker_lines("", Some(blocked), Some(blocked)),
            vec![("disabled-reason", blocked)]
        );
        assert_eq!(
            picker_lines("2 screens", Some("Off"), Some("Switching…")),
            vec![
                ("list-status", "2 screens"),
                ("disabled-reason", "Off"),
                ("switch-status", "Switching…")
            ]
        );
        assert_eq!(picker_lines("", None, Some("")), Vec::new());
    }

    /// The room opens after the page's first look and before its task's first
    /// turn, and nothing changes after that. Showing the page doesn't read it.
    #[gpui::test]
    fn a_room_opened_before_the_page_listened_still_shows(cx: &mut gpui::TestAppContext) {
        use crate::test_backend;

        let runtime = test_backend::runtime();
        let _entered = runtime.enter();
        let (_backend, studio) = test_backend::studio_alone();
        let panel = cx.new(|cx| {
            let panel = SourcesPanel::new(
                studio.clone(),
                Permissions::for_tests(runtime.handle()),
                runtime.handle().clone(),
                std::env::temp_dir().join("videorc-sources-listen"),
                cx,
            );
            assert!(!panel.room_open);
            let status = BackendEvent::Untyped {
                event: "cloud.state".into(),
                payload: json!({ "phase": "live", "room": { "phase": "open" } }),
            };
            test_backend::land(&studio, status);
            panel
        });
        cx.run_until_parked();
        assert!(panel.read_with(cx, |panel, _| panel.room_open));
    }
}

/// The board's news (`sounds.changed` carries the whole board).
const SOUNDS_CHANGED_EVENT: &str = "sounds.changed";

/// The Sounds strip's board after a `sounds.changed`: its Level and "Hear
/// sounds yourself" as the backend now holds them. A Level being dragged
/// here keeps the drag's value until it lands. None when the payload
/// doesn't read.
fn sounds_board_after_change(
    payload: serde_json::Value,
    current: Option<SoundsBoard>,
    dragging: bool,
) -> Option<SoundsBoard> {
    let board =
        serde_json::from_value::<videorc_app_core::protocol::SoundboardState>(payload).ok()?;
    let volume_db = match current {
        Some(current) if dragging => current.volume_db,
        _ => board.volume_db,
    };
    Some(SoundsBoard {
        volume_db,
        monitor: board.monitor,
    })
}

#[cfg(test)]
mod sounds_board_tests {
    use super::*;

    fn board(volume_db: i32, monitor: bool) -> serde_json::Value {
        serde_json::to_value(videorc_app_core::protocol::SoundboardState {
            sounds: Vec::new(),
            volume_db,
            monitor,
            starters_seeded: true,
        })
        .unwrap()
    }

    #[test]
    fn a_change_made_elsewhere_reaches_the_strip() {
        let before = Some(SoundsBoard {
            volume_db: 0,
            monitor: true,
        });
        assert_eq!(
            sounds_board_after_change(board(-9, false), before, false),
            Some(SoundsBoard {
                volume_db: -9,
                monitor: false,
            })
        );
    }

    #[test]
    fn a_level_being_dragged_keeps_its_value() {
        let dragging = Some(SoundsBoard {
            volume_db: 4,
            monitor: true,
        });
        assert_eq!(
            sounds_board_after_change(board(-9, false), dragging, true),
            Some(SoundsBoard {
                volume_db: 4,
                monitor: false,
            })
        );
    }

    #[test]
    fn an_unreadable_payload_changes_nothing() {
        assert_eq!(
            sounds_board_after_change(serde_json::json!("nope"), None, false),
            None
        );
    }

    #[test]
    fn the_board_event_is_on_the_socket() {
        assert!(videorc_app_core::studio::STUDIO_EVENTS.contains(&SOUNDS_CHANGED_EVENT));
    }
}
