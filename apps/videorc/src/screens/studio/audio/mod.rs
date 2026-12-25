//! Studio microphone and System audio controls, driven by app-core state.
//! Command/Control + Up/Down moves focus between the channel strips.

pub mod meter;

use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, Context, Entity, EventEmitter, FocusHandle, Focusable, KeyBinding,
    SharedString, Window, actions, div, prelude::*, px,
};
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::watch;
use videorc_app_core::settings_page::SettingsTab;
use videorc_app_core::studio::StudioBackend;
use videorc_app_core::studio::audio_levels::MicLevels;
use videorc_app_core::studio::audio_mixer::{
    MICROPHONE_GAIN_DEFAULT, MICROPHONE_GAIN_RANGE, SYSTEM_AUDIO_GAIN_DEFAULT,
    SYSTEM_AUDIO_GAIN_RANGE, copy as words,
};
use videorc_app_core::studio::audio_section::{
    AudioInputs, AudioMeters, AudioMetersView, AudioSectionView, IssueAction, STUDIO_AUDIO_FOCUS,
    SystemAudioRowView,
};
use videorc_app_core::studio::cloud::CloudState;
use videorc_app_core::studio::screen_views::talk_show_room;
use videorc_app_core::studio::source_selection::{PICKER_NONE_VALUE, PickerView, SourceKind};
use videorc_app_core::studio::takeover_mute::ACTIVE_CHANGED_EVENT;
use videorc_app_core::{BackendEvent, StudioSnapshot};
use videorc_kit::alert::{Alert, AlertVariant};
use videorc_kit::badge::{Badge, BadgeVariant};
use videorc_kit::button::{Button, ButtonSize, ButtonVariant};
use videorc_kit::channel_toggle::{ChannelToggleSize, mute_toggle};
use videorc_kit::icon::{IconName, icon};
use videorc_kit::list_row::{GroupedList, GroupedRow, ListRow};
use videorc_kit::panel_section::PanelSection;
use videorc_kit::select::Select;
use videorc_kit::shortcut_keys::ShortcutKeys;
use videorc_kit::slider::{Slider, SliderEvent, SliderState};
use videorc_kit::switch::Switch;
use videorc_kit::tabular_nums::TabularNums;
use videorc_kit::theme::{self, TypeScale, hsla};
use videorc_kit::tokens::{Theme, text};

use super::transport::{AppStudio, OpenPage};

use meter::{DrawnMeter, meta_line, meta_line_with_id, segmented_meter};
use videorc_app_core::studio::live_sources::SwitchStatusLine;

/// The microphone picker's reason line: only when it says something its
/// status line (which already carries the switch reason) does not.
fn mic_reason_line<'a>(
    status: Option<&SwitchStatusLine>,
    reason: Option<&'a str>,
) -> Option<&'a str> {
    reason.filter(|reason| status.is_none_or(|status| status.message != *reason))
}

actions!(studio_audio, [FocusPreviousStrip, FocusNextStrip]);

/// Key context while focus is inside the Audio Mixer (P218).
pub const KEY_CONTEXT: &str = "StudioAudio";

/// How often a falling meter moves while nothing new arrives.
const METER_TICK: Duration = Duration::from_millis(33);

/// Binds ⌘/Ctrl+↑/↓ for the Audio section; call once at start.
pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new(secondary!("up"), FocusPreviousStrip, Some(KEY_CONTEXT)),
        KeyBinding::new(secondary!("down"), FocusNextStrip, Some(KEY_CONTEXT)),
    ]);
}

pub struct AudioSection {
    studio: Arc<AppStudio>,
    runtime: tokio::runtime::Handle,
    view: AudioSectionView,
    meters: AudioMeters,
    meters_view: AudioMetersView,
    mic_drawn: DrawnMeter,
    sys_drawn: DrawnMeter,
    takeover_active: bool,
    room_open: bool,
    mic_gain: Entity<SliderState>,
    sys_gain: Entity<SliderState>,
    mic_gain_live: bool,
    sys_gain_live: bool,
    settling: bool,
    /// Focus target for the Microphone channel strip (P218).
    mic_focus: FocusHandle,
    /// Focus target for the System audio channel strip (P218).
    sys_focus: FocusHandle,
    /// The microphone picker's trigger, where "Open Audio" lands (P219).
    mic_picker_focus: FocusHandle,
}

impl EventEmitter<OpenPage> for AudioSection {}

impl Focusable for AudioSection {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.mic_focus.clone()
    }
}

impl AudioSection {
    pub fn new(
        studio: Arc<AppStudio>,
        runtime: tokio::runtime::Handle,
        mut snapshot: watch::Receiver<StudioSnapshot>,
        mut levels: watch::Receiver<MicLevels>,
        mut cloud: watch::Receiver<CloudState>,
        cx: &mut Context<Self>,
    ) -> Self {
        let snap = snapshot.borrow().clone();
        let levels_now = levels.borrow().clone();
        let room_open = talk_show_room(cloud.borrow().status.as_ref()).open;
        let inputs = AudioInputs {
            takeover_active: false,
            room_open,
        };
        let view = AudioSectionView::from_snapshot(&snap, &levels_now, Instant::now(), inputs);
        let mut meters = AudioMeters::default();
        let meters_view = meters.step(&snap, &levels_now, Instant::now());
        let mic_gain = cx.new(|_| {
            SliderState::new()
                .min(MICROPHONE_GAIN_RANGE.0)
                .max(MICROPHONE_GAIN_RANGE.1)
                .step(1.0)
                .default_value(view.microphone.gain_db as f32)
        });
        let sys_gain = cx.new(|_| {
            let gain = view
                .system_audio
                .as_ref()
                .map(|row| row.gain_db as f32)
                .unwrap_or(SYSTEM_AUDIO_GAIN_DEFAULT);
            SliderState::new()
                .min(SYSTEM_AUDIO_GAIN_RANGE.0)
                .max(SYSTEM_AUDIO_GAIN_RANGE.1)
                .step(1.0)
                .default_value(gain)
        });

        cx.subscribe(&mic_gain, |this, _, event: &SliderEvent, cx| {
            let value = match event {
                SliderEvent::Change(v) | SliderEvent::Release(v) => v.end(),
            };
            this.mic_gain_live = matches!(event, SliderEvent::Change(_));
            let studio = this.studio.clone();
            this.runtime.spawn(async move {
                studio.set_microphone_gain(value).await;
            });
            cx.notify();
        })
        .detach();
        cx.subscribe(&sys_gain, |this, _, event: &SliderEvent, cx| {
            let value = match event {
                SliderEvent::Change(v) | SliderEvent::Release(v) => v.end(),
            };
            this.sys_gain_live = matches!(event, SliderEvent::Change(_));
            let studio = this.studio.clone();
            this.runtime.spawn(async move {
                studio.set_system_audio_gain(value).await;
            });
            cx.notify();
        })
        .detach();

        let mut section = Self {
            studio: studio.clone(),
            runtime: runtime.clone(),
            view,
            meters,
            meters_view,
            mic_drawn: DrawnMeter::default(),
            sys_drawn: DrawnMeter::default(),
            takeover_active: false,
            room_open,
            mic_gain,
            sys_gain,
            mic_gain_live: false,
            sys_gain_live: false,
            settling: false,
            mic_focus: cx.focus_handle(),
            sys_focus: cx.focus_handle(),
            mic_picker_focus: cx.focus_handle(),
        };

        cx.spawn(async move |this, cx| {
            loop {
                let open = tokio::select! {
                    changed = snapshot.changed() => changed.is_ok(),
                    changed = levels.changed() => changed.is_ok(),
                    changed = cloud.changed() => changed.is_ok(),
                };
                if !open {
                    break;
                }
                let alive = this.update(cx, |section, cx| {
                    section.room_open =
                        talk_show_room(cloud.borrow_and_update().status.as_ref()).open;
                    // `audio.levels` wakes this ~20 times a second: borrows,
                    // not deep clones of the snapshot.
                    section.apply_snapshot(
                        &snapshot.borrow_and_update(),
                        &levels.borrow_and_update(),
                        cx,
                    );
                });
                if alive.is_err() {
                    break;
                }
            }
        })
        .detach();

        let mut connection = studio.watch();
        let mut last_generation = connection.borrow().connection_generation;
        cx.spawn(async move |this, cx| {
            loop {
                if connection.changed().await.is_err() {
                    break;
                }
                let generation = connection.borrow_and_update().connection_generation;
                if generation == last_generation {
                    continue;
                }
                last_generation = generation;
                let alive = this.update(cx, |section, cx| section.refresh_takeover(cx));
                if alive.is_err() {
                    break;
                }
            }
        })
        .detach();

        // P206: a takeover that goes on air or ends while the Studio is open,
        // as it is heard (Electron's `activeScreen`); the read above covers
        // only a launch and a reconnect.
        let mut events = studio.backend().subscribe();
        cx.spawn(async move |this, cx| {
            loop {
                let active = match events.recv().await {
                    Ok(event) => match takeover_news(&event) {
                        TakeoverNews::Active(active) => Some(active),
                        TakeoverNews::Reread => None,
                        TakeoverNews::Ignore => continue,
                    },
                    // Some news was missed: read the takeover again.
                    Err(RecvError::Lagged(_)) => None,
                    Err(RecvError::Closed) => break,
                };
                let alive = this.update(cx, |section, cx| match active {
                    Some(active) => section.set_takeover_active(active, cx),
                    None => section.refresh_takeover(cx),
                });
                if alive.is_err() {
                    break;
                }
            }
        })
        .detach();

        section.refresh_takeover(cx);
        section
    }

    /// Where "Open Audio" lands: the microphone picker, never the mute in
    /// the strip's header (`data-section-focus-control`, P219).
    pub fn open_audio_focus(&self) -> FocusHandle {
        self.mic_picker_focus.clone()
    }

    fn set_takeover_active(&mut self, active: bool, cx: &mut Context<Self>) {
        if self.takeover_active == active {
            return;
        }
        self.takeover_active = active;
        let snapshot = self.studio.watch().borrow().clone();
        let levels = self.studio.mic_levels().borrow().clone();
        self.apply_snapshot(&snapshot, &levels, cx);
    }

    fn inputs(&self) -> AudioInputs {
        AudioInputs {
            takeover_active: self.takeover_active,
            room_open: self.room_open,
        }
    }

    fn apply_snapshot(
        &mut self,
        snapshot: &StudioSnapshot,
        levels: &MicLevels,
        cx: &mut Context<Self>,
    ) {
        let now = Instant::now();
        let view = AudioSectionView::from_snapshot(snapshot, levels, now, self.inputs());
        let meters_view = self.meters.step(snapshot, levels, now);
        // `audio.levels` arrives about 20 times a second, also with the
        // microphone Off; the whole window redraws on a notify, so only a
        // section that looks different notifies.
        let changed = view != self.view;
        self.view = view;
        self.ensure_meter_ticks(cx);
        if changed {
            self.meters_view = meters_view;
            cx.notify();
        } else if !self.show_levels(meters_view, cx) {
            cx.notify();
        }
    }

    /// Puts new levels into the meters the window already shows. False: the
    /// section has to be drawn for them.
    fn show_levels(&mut self, levels: AudioMetersView, cx: &mut Context<Self>) -> bool {
        if levels == self.meters_view {
            return true;
        }
        let shown = self.mic_drawn.show(levels.microphone, cx)
            && self.sys_drawn.show(levels.system_audio, cx);
        self.meters_view = levels;
        shown
    }

    fn sync_gains_on_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mic = self.view.microphone.gain_db as f32;
        if !self.mic_gain_live {
            self.mic_gain.update(cx, |state, cx| {
                if (state.value().end() - mic).abs() >= 0.5 {
                    state.set_value(mic, window, cx);
                }
            });
        }
        if let Some(system) = &self.view.system_audio {
            let gain = system.gain_db as f32;
            if !self.sys_gain_live {
                self.sys_gain.update(cx, |state, cx| {
                    if (state.value().end() - gain).abs() >= 0.5 {
                        state.set_value(gain, window, cx);
                    }
                });
            }
        }
    }

    fn ensure_meter_ticks(&mut self, cx: &mut Context<Self>) {
        if self.meters.settled() || self.settling {
            return;
        }
        self.settling = true;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(METER_TICK).await;
                let cont = this.update(cx, |section, cx| {
                    // Every 33 ms while a meter moves, and a steady level
                    // never settles: read through borrows (no snapshot
                    // clone).
                    let snapshot = section.studio.watch();
                    let levels = section.studio.mic_levels();
                    let view =
                        section
                            .meters
                            .step(&snapshot.borrow(), &levels.borrow(), Instant::now());
                    let done = section.meters.settled();
                    if done {
                        section.settling = false;
                    }
                    if !section.show_levels(view, cx) {
                        cx.notify();
                    }
                    !done
                });
                if !cont.unwrap_or(false) {
                    break;
                }
            }
        })
        .detach();
    }

    fn refresh_takeover(&mut self, cx: &mut Context<Self>) {
        let backend = self.studio.backend().clone();
        let read = self
            .runtime
            .spawn(async move { backend.screens_active().await });
        cx.spawn(async move |this, cx| {
            let Ok(answer) = read.await else {
                return;
            };
            this.update(cx, |section, cx| {
                section.set_takeover_active(matches!(answer, Ok(Some(_))), cx);
            })
            .ok();
        })
        .detach();
    }

    fn mute_toggle(&self) {
        let studio = self.studio.clone();
        let muted = !self.view.microphone.muted;
        self.runtime.spawn(async move {
            let ok = studio.request_microphone_mute(muted).await;
            eprintln!("[videorc-app] Studio mute: {ok}");
        });
    }

    fn select_microphone(&self, value: String) {
        let studio = self.studio.clone();
        let picked = (value != PICKER_NONE_VALUE).then_some(value);
        self.runtime.spawn(async move {
            let result = studio
                .select_source_device(SourceKind::Microphone, picked.as_deref())
                .await;
            eprintln!("[videorc-app] Studio mic pick: {result:?}");
        });
    }

    fn set_system_audio(&self, enabled: bool) {
        let studio = self.studio.clone();
        self.runtime.spawn(async move {
            studio.set_system_audio_enabled(enabled).await;
        });
    }

    fn resume_system_audio(&self) {
        let studio = self.studio.clone();
        self.runtime.spawn(async move {
            studio.resume_system_audio().await;
        });
    }

    fn reset_mic_gain(&self) {
        let studio = self.studio.clone();
        self.runtime.spawn(async move {
            studio.set_microphone_gain(MICROPHONE_GAIN_DEFAULT).await;
        });
    }

    fn reset_sys_gain(&self) {
        let studio = self.studio.clone();
        self.runtime.spawn(async move {
            studio
                .set_system_audio_gain(SYSTEM_AUDIO_GAIN_DEFAULT)
                .await;
        });
    }

    /// ⌘/Ctrl+↑: move focus to the previous channel strip (P218).
    fn focus_previous_strip(
        &mut self,
        _: &FocusPreviousStrip,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.move_strip_focus(-1, window, cx);
    }

    /// ⌘/Ctrl+↓: move focus to the next channel strip (P218).
    fn focus_next_strip(
        &mut self,
        _: &FocusNextStrip,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.move_strip_focus(1, window, cx);
    }

    fn move_strip_focus(&mut self, direction: i8, window: &mut Window, cx: &mut Context<Self>) {
        let has_system = self.view.system_audio.is_some();
        let mic_here = self.mic_focus.contains_focused(window, cx);
        let sys_here = self.sys_focus.contains_focused(window, cx);
        let index = if sys_here {
            1
        } else if mic_here || direction > 0 {
            0
        } else if has_system {
            1
        } else {
            0
        };
        let next = index + direction as isize;
        let target = match (next, has_system) {
            (0, _) => Some(self.mic_focus.clone()),
            (1, true) => Some(self.sys_focus.clone()),
            _ => None,
        };
        if let Some(handle) = target {
            handle.focus(window, cx);
        }
    }
}

fn fill_select(id: &'static str, picker: &PickerView, disabled: bool) -> Select {
    let selected = picker
        .items
        .iter()
        .find(|item| item.selected && item.heading.is_empty())
        .map(|item| item.value.clone());
    let mut select = Select::new(id)
        .placeholder(if picker.placeholder {
            picker.label.clone()
        } else {
            "Choose…".to_string()
        })
        .disabled(disabled)
        .value(selected.map(SharedString::from));
    for item in &picker.items {
        if !item.heading.is_empty() {
            continue;
        }
        if item.disabled && !item.selected {
            continue;
        }
        select = select.option(item.value.clone(), item.label.clone());
    }
    select
}

fn chip_badge(label: &str, tone: &str) -> Badge {
    let variant = match tone {
        "good" => BadgeVariant::Success,
        "warn" => BadgeVariant::Warning,
        _ => BadgeVariant::Neutral,
    };
    Badge::new(label.to_string()).variant(variant)
}

/// `SourceControlRow`'s value column: `min-w-[8ch]` of the 12 px mono.
const GAIN_VALUE_MIN_PX: f32 = 58.;

#[allow(clippy::too_many_arguments)]
fn gain_row(
    id: &'static str,
    text_value: &str,
    reset: Option<&str>,
    slider: &Entity<SliderState>,
    aria: &'static str,
    disabled: bool,
    theme: &Theme,
    on_reset: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> AnyElement {
    let (label_ink, value_ink) = (hsla(theme.muted_foreground), hsla(theme.muted_foreground));
    let shown = || -> AnyElement { SharedString::from(text_value.to_string()).into_any_element() };
    let value: AnyElement = match reset {
        Some(reset) => div()
            .mr(px(-8.))
            .child(
                Button::new(id)
                    .variant(ButtonVariant::Ghost)
                    .size(ButtonSize::Xs)
                    .accessibility_label(format!("{text_value}. {reset}"))
                    .tooltip(reset.to_string())
                    .child(
                        div()
                            .font_family(videorc_kit::FONT_MONO)
                            .text_color(value_ink)
                            .child(shown()),
                    )
                    .on_click(on_reset),
            )
            .into_any_element(),
        None => div().child(shown()).into_any_element(),
    };
    let label = div()
        .flex_none()
        .type_scale(text::META)
        .text_color(label_ink)
        .child(SharedString::from(words::GAIN).into_any_element());
    div()
        .flex()
        .min_w_0()
        .items_center()
        .gap(px(12.))
        .child(label.w(px(36.)))
        .child(
            div().flex().flex_1().min_w_0().items_center().child(
                Slider::new(slider)
                    .accessibility_label(aria)
                    .disabled(disabled),
            ),
        )
        .child(
            div()
                .flex()
                .flex_none()
                .justify_end()
                .min_w(px(GAIN_VALUE_MIN_PX))
                .whitespace_nowrap()
                .font_family(videorc_kit::FONT_MONO)
                .type_scale(text::META)
                .tabular_nums()
                .text_color(value_ink)
                .child(value),
        )
        .into_any_element()
}

/// A source's header (`SourceItem`'s `ListRow`): the duotone icon in the
/// muted ink, the title, then its chip and its one control.
fn source_header(id: &'static str, glyph: IconName, title: &'static str, theme: &Theme) -> ListRow {
    ListRow::new(id, title)
        .icon(icon(duotone(glyph), 16., hsla(theme.muted_foreground)))
        // `h-auto min-h-10 py-1.5` (`source-item.tsx:110`).
        .auto_height(true)
        .min_height(40.)
        .grouped()
}

/// The source glyphs at Phosphor's duotone weight (`source-item.tsx:113-116`,
/// the MuteToggle's speakers).
pub(crate) fn duotone(glyph: IconName) -> IconName {
    match glyph {
        IconName::Monitor => IconName::MonitorDuotone,
        IconName::VideoCamera => IconName::VideoCameraDuotone,
        IconName::Microphone => IconName::MicrophoneDuotone,
        IconName::Desktop => IconName::DesktopDuotone,
        IconName::SpeakerHigh => IconName::SpeakerHighDuotone,
        IconName::SpeakerSlash => IconName::SpeakerSlashDuotone,
        other => other,
    }
}

/// `SourceItem`'s body: `flex flex-col gap-2 pr-3 pb-3 pl-3` (the Studio's
/// `AUDIO_ROW_BODY` spans the inspector, never indented to the title).
fn source_body(id: &'static str) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .relative()
        .flex()
        .flex_col()
        .gap(px(8.))
        .px(px(12.))
        .pb(px(12.))
}

impl AudioSection {
    fn microphone_standard(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let mic = &self.view.microphone;
        let muted = mic.muted;
        // D16: the chip, the bound key, then the mute (`MuteToggle`, an icon
        // toggle: the microphone, struck while muted, never the word).
        let mut header = source_header(
            "studio-microphone-header",
            IconName::Microphone,
            words::MICROPHONE,
            theme,
        );
        if let Some(chip) = mic.mute_chip {
            header = header.child(chip_badge(chip, "neutral"));
        }
        if let Some(accel) = mic.mute_accelerator.as_ref() {
            header = header.child(ShortcutKeys::accelerator(accel.clone()));
        }
        let mute_label = if muted {
            words::UNMUTE_MICROPHONE
        } else {
            words::MUTE_MICROPHONE
        };
        // `MuteToggle size="icon"` (`audio-section.tsx:346-359`): the mute
        // tone's wash and ink while muted.
        header = header.child(
            mute_toggle("studio-mic-mute")
                .size(ChannelToggleSize::Icon)
                .icons(
                    IconName::MicrophoneDuotone,
                    IconName::MicrophoneSlashDuotone,
                )
                .pressed(muted)
                .accessibility_label(words::MUTE_MICROPHONE)
                .tooltip(mute_label)
                .on_change({
                    let entity = cx.entity();
                    move |_, _, _, cx| entity.update(cx, |this, _| this.mute_toggle())
                }),
        );

        let disabled = mic.disabled_reason.is_some();
        let entity = cx.entity();
        let mut body = source_body("studio-microphone").child(
            fill_select("studio-mic-picker", &mic.picker, disabled)
                .track_focus(&self.mic_picker_focus)
                // P204: the picker's own name is the field's (`DevicePicker label="Microphone"`); its words are the
                // selected device, which is not a name.
                .accessibility_label("Microphone")
                // `DevicePicker`'s field trigger is `w-full`.
                .full_width(true)
                .on_change(move |value, _, cx| {
                    entity.update(cx, |section, _| {
                        section.select_microphone(value.to_string());
                    });
                }),
        );
        // The picker's description (the live switch status) under it, as
        // Electron's `DevicePicker description`. The status already carries
        // the switch reason, so the reason gets its own line only when it says
        // something else ("Checking the current session…" twice was one a11y
        // node twice: a debug panic on the first Studio frame, 2026-12-03).
        if let Some(status) = mic.status.as_ref() {
            body = body.child(meta_line_with_id(
                theme,
                "studio-mic-status",
                status.message.clone(),
            ));
        }
        if let Some(reason) = mic_reason_line(mic.status.as_ref(), mic.disabled_reason.as_deref()) {
            body = body.child(meta_line_with_id(theme, "studio-mic-reason", reason));
        }
        body = body.child(segmented_meter(
            &self.mic_drawn,
            words::MICROPHONE_LEVEL,
            self.meters_view.microphone,
            muted || mic.takeover_hold.is_some(),
            theme,
        ));
        if let Some(hint) = mic.takeover_hint {
            body = body.child(meta_line(theme, hint));
        }
        let reset = mic.gain_reset.clone();
        body = body.child(gain_row(
            "studio-mic-gain-reset",
            &mic.gain_text,
            reset.as_deref(),
            &self.mic_gain,
            words::MICROPHONE_GAIN,
            false,
            theme,
            cx.listener(|this, _, _, _| this.reset_mic_gain()),
        ));
        if mic.level_unavailable {
            body = body.child(meta_line(theme, words::SESSION_LEVEL_UNAVAILABLE));
        }
        // Screen-reader signal word (Receiving / Muted / …).
        body = body.child(
            div()
                .absolute()
                .size(px(1.))
                .overflow_hidden()
                .opacity(0.)
                .child(mic.signal),
        );
        div()
            .flex()
            .flex_col()
            .child(header)
            .child(body)
            .into_any_element()
    }

    fn system_standard(
        &self,
        row: &SystemAudioRowView,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut header = source_header(
            "studio-system-audio-header",
            IconName::Desktop,
            words::SYSTEM_AUDIO,
            theme,
        );
        // Without the permission the row's own warning says what is missing:
        // "Needs permission" beside the name would cut it to "System…".
        if let Some(chip) = row.chip.filter(|_| !row.permission_required) {
            header = header.child(chip_badge(chip.label, chip.tone));
        }
        let checked = row.checked;
        let entity = cx.entity();
        let mut switch = Switch::new("studio-system-audio")
            .accessibility_label(words::SYSTEM_AUDIO)
            .checked(checked)
            .disabled(row.disabled)
            .small(true);
        // Electron keeps System audio's key in the switch's tooltip
        // (`ShortcutTooltip`, `audio-section.tsx:496`), not on the row.
        if let Some(accel) = row.toggle_accelerator.as_ref() {
            switch = switch.tooltip_with_accelerator(words::SYSTEM_AUDIO, accel.clone());
        }
        header = header.child(switch.on_change(move |value, _, cx| {
            entity.update(cx, |section, _| section.set_system_audio(value));
        }));

        // `SystemAudioRow`'s order: the level and D6's line while On, Gain,
        // then the issue with its one action.
        let mut body = source_body("studio-system-audio-row");
        if row.show_level {
            body = body.child(segmented_meter(
                &self.sys_drawn,
                words::SYSTEM_AUDIO_LEVEL,
                self.meters_view.system_audio,
                false,
                theme,
            ));
        }
        if row.idle_line {
            body = body.child(meta_line(theme, words::IDLE_LINE));
        }
        if row.show_gain {
            let reset = row.gain_reset.clone();
            body = body.child(gain_row(
                "studio-sys-gain-reset",
                &row.gain_text,
                reset.as_deref(),
                &self.sys_gain,
                words::SYSTEM_AUDIO_GAIN,
                row.permission_required,
                theme,
                cx.listener(|this, _, _, _| this.reset_sys_gain()),
            ));
        }
        if let Some(issue) = row.issue.as_ref() {
            // The action is a real button under the words (owner,
            // 2026-11-27: an app's actions are buttons, never text links).
            // `Alert::action` pins its control over the top right and keeps
            // 72 px for it, which "Open Permissions" overran onto the text.
            let button = match row.issue_action {
                Some(IssueAction::OpenPermissions) => Some(
                    Button::new("studio-open-permissions")
                        .variant(ButtonVariant::Outline)
                        .size(ButtonSize::Xs)
                        .label(words::OPEN_PERMISSIONS)
                        .on_click(cx.listener(|_, _, _, cx| {
                            cx.emit(OpenPage::settings(SettingsTab::Permissions));
                        })),
                ),
                Some(IssueAction::Resume) => Some(
                    Button::new("studio-system-audio-resume")
                        .variant(ButtonVariant::Outline)
                        .size(ButtonSize::Xs)
                        .label(words::RESUME)
                        .on_click(cx.listener(|this, _, _, _| this.resume_system_audio())),
                ),
                None => None,
            };
            let mut alert = Alert::new("studio-system-audio-issue")
                .variant(AlertVariant::Warning)
                .title(issue.clone());
            if let Some(button) = button {
                alert = alert.description(div().flex().pt(px(6.)).child(button));
            }
            body = body.child(alert);
        }
        let has_body = row.show_level || row.idle_line || row.show_gain || row.issue.is_some();
        div()
            .flex()
            .flex_col()
            .child(header)
            .when(has_body, |column| column.child(body))
            .into_any_element()
    }
}

impl Render for AudioSection {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.mic_drawn.forget();
        self.sys_drawn.forget();
        self.sync_gains_on_window(window, cx);
        let theme = theme::resolve(None, window, cx);
        let mic = self.microphone_standard(theme, cx);
        let system = self
            .view
            .system_audio
            .clone()
            .map(|row| self.system_standard(&row, theme, cx));
        // No "Audio" heading (plan 235 D3); the Mixer keeps the name for
        // screen readers via aria-label on the channels column. Each strip
        // is a focus target so ⌘/Ctrl+↑/↓ can move between them (P218). In
        // the default look the strips are one GroupedList (`AudioSectionView`),
        // split by its hairline; on the screen, by the dotted rule.
        let mic_strip = div()
            .id("studio-channel-strip-microphone")
            .role(gpui::Role::Group)
            .aria_label("Microphone")
            .track_focus(&self.mic_focus)
            .tab_index(0)
            .child(mic);
        let sys_strip = system.map(|row| {
            div()
                .id("studio-channel-strip-system-audio")
                .role(gpui::Role::Group)
                .aria_label("System audio")
                .track_focus(&self.sys_focus)
                .tab_index(0)
                .child(row)
        });
        let channels = div()
            .id("studio-audio-channels")
            .key_context(KEY_CONTEXT)
            .on_action(cx.listener(Self::focus_previous_strip))
            .on_action(cx.listener(Self::focus_next_strip))
            .flex()
            .flex_col()
            .aria_label(words::AUDIO);
        let body = {
            let mut list = GroupedList::new().item(mic_strip);
            if let Some(strip) = sys_strip {
                list = list.item(strip);
            }
            channels.child(list).into_any_element()
        };
        PanelSection::new(STUDIO_AUDIO_FOCUS).child(body)
    }
}

/// What a backend event means for the takeover the Audio strip follows (P206).
#[derive(Debug, PartialEq, Eq)]
enum TakeoverNews {
    /// `screens.active.changed`: a takeover went on air (`true`) or ended.
    Active(bool),
    /// Events were missed (the backend's or this client's queue lagged): the
    /// change may be among them, so read the takeover again.
    Reread,
    Ignore,
}

fn takeover_news(event: &BackendEvent) -> TakeoverNews {
    match event {
        BackendEvent::Untyped { event, payload } if event == ACTIVE_CHANGED_EVENT => {
            TakeoverNews::Active(!payload.is_null())
        }
        BackendEvent::EventsLagged(_) | BackendEvent::ClientLagged { .. } => TakeoverNews::Reread,
        _ => TakeoverNews::Ignore,
    }
}

#[cfg(test)]
mod takeover_news_tests {
    use super::*;
    use videorc_app_core::client::EventsLagged;

    #[test]
    fn lag_events_read_the_takeover_again() {
        let lagged = BackendEvent::EventsLagged(EventsLagged {
            skipped: 3,
            occurred_at: "2026-12-12T00:00:00Z".into(),
        });
        assert_eq!(takeover_news(&lagged), TakeoverNews::Reread);
        assert_eq!(
            takeover_news(&BackendEvent::ClientLagged { skipped: 2 }),
            TakeoverNews::Reread
        );
    }

    #[test]
    fn the_active_change_sets_the_takeover_and_other_news_is_ignored() {
        let on = BackendEvent::Untyped {
            event: ACTIVE_CHANGED_EVENT.into(),
            payload: serde_json::json!({ "id": "brb" }),
        };
        assert_eq!(takeover_news(&on), TakeoverNews::Active(true));
        let off = BackendEvent::Untyped {
            event: ACTIVE_CHANGED_EVENT.into(),
            payload: serde_json::Value::Null,
        };
        assert_eq!(takeover_news(&off), TakeoverNews::Active(false));
        let other = BackendEvent::Untyped {
            event: "screens.list.changed".into(),
            payload: serde_json::Value::Null,
        };
        assert_eq!(takeover_news(&other), TakeoverNews::Ignore);
    }
}

#[cfg(test)]
mod reason_line_tests {
    use super::*;

    fn status(message: &str) -> SwitchStatusLine {
        SwitchStatusLine {
            message: message.into(),
            check_again: false,
        }
    }

    #[test]
    fn the_reason_line_never_repeats_the_status_line() {
        let checking = "Checking the current session…";
        // During bootstrap both read alike: one line, one a11y node.
        assert_eq!(
            mic_reason_line(Some(&status(checking)), Some(checking)),
            None
        );
        // A reason the status doesn't carry still shows.
        assert_eq!(
            mic_reason_line(Some(&status("Switching to Studio Mic…")), Some(checking)),
            Some(checking)
        );
        assert_eq!(mic_reason_line(None, Some(checking)), Some(checking));
        assert_eq!(mic_reason_line(Some(&status(checking)), None), None);
    }
}

#[cfg(test)]
mod level_tests {
    use gpui::{AppContext as _, TestAppContext, VisualTestContext};
    use videorc_app_core::studio::StudioConfig;
    use videorc_app_core::{BackendClient, BackendState, ClientConfig, Studio};

    use super::meter::testing::{draws, shown};
    use super::*;

    /// W199: somebody speaking drew the whole Studio window about ten times
    /// a second.
    #[gpui::test]
    fn a_moving_level_moves_the_meter_and_draws_nothing(cx: &mut TestAppContext) {
        cx.update(videorc_kit::init);
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _entered = runtime.enter();
        let (_backend, state) = watch::channel(BackendState::Starting {
            generation: 0,
            attempt: None,
        });
        let (client, _) = BackendClient::start(state, ClientConfig::default());
        let studio = Arc::new(Studio::new(Arc::new(client), StudioConfig::default()));
        let mut snapshot = studio.snapshot();
        snapshot.settings.capture.sources.microphone_id = Some("mic:test".into());
        let (_snapshots, snapshots) = watch::channel(snapshot);
        let (heard, levels) = watch::channel(MicLevels::default());
        let (_cloud, cloud) = watch::channel(CloudState::default());
        let handle = runtime.handle().clone();
        let section = cx.new(|cx| AudioSection::new(studio, handle, snapshots, levels, cloud, cx));
        let (counted, window) = shown(section.clone(), cx);

        // The meter follows the wall clock: 25 ms is more than its attack.
        let hear = |peak_db: f64, window: &mut VisualTestContext| {
            std::thread::sleep(Duration::from_millis(25));
            heard.send_replace(MicLevels {
                at: Some(Instant::now()),
                microphone_peak_db: Some(peak_db),
                ..MicLevels::default()
            });
            window.run_until_parked();
            section.read_with(window, |section, _| section.meters_view.microphone)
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
                let drawn = &section.read(cx).mic_drawn;
                assert_eq!(drawn.picture(window), drawn.expected(meter));
            });
        }
        assert!(seen.len() > 2, "the level has to move: {seen:?}");
        assert_eq!(draws(&counted, window), before);

        // A screen reader still gets each level.
        window.update(|window, _| window.activate_a11y_in_process());
        window.run_until_parked();
        let before = draws(&counted, window);
        for _ in 0..5 {
            hear(-50., window);
        }
        assert!(draws(&counted, window) > before);
    }
}
