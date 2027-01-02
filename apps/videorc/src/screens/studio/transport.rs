//! The Studio's session controls (P147–P157; `session-panel.tsx`
//! `SessionTransport`), moved here from S2.4's `app/session.rs`. The view
//! reads the Studio driver's snapshot through the store bridge and calls the
//! driver on the core's runtime; it decides nothing itself. The words, the
//! states and what each click does are the core's (`studio::transport`,
//! `Studio::start_recording`, `Studio::start_livestream`,
//! `Studio::request_stop`).
//!
//! While a talk-show room is open (P123, P151), Record and Go Live follow
//! `talkShowOutputs`: cloud recording and the room's live legs. Stop recording
//! stops the cloud recording (`Studio::stop_cloud_recording`).
//!
//! No state word or clock here (plan 235 D1): those are the status bar's.
//! Go Live opens the confirmation dialog (`studio::go_live::open_go_live`);
//! End livestream is the shell's dialog (`screens::dialogs`, P1436–P1439).

use std::fmt;
use std::sync::Arc;
use std::time::Instant;

use gpui::{
    AnyElement, ClickEvent, Context, Entity, EventEmitter, KeyboardButton, Window, div, prelude::*,
    px,
};
use videorc_app_core::nav::PageId;
use videorc_app_core::settings_page::SettingsTab;
use videorc_app_core::studio::cloud::CloudState;
use videorc_app_core::studio::inspector::StartGates;
use videorc_app_core::studio::screen_views::{
    STOP_CLOUD_RECORDING_LABEL, STOPPING_LABEL, TalkShowOutputs, TalkShowRoomView,
    talk_show_room_in,
};
use videorc_app_core::studio::session::{END_LIVESTREAM_LABEL, StopConfirmation};
use videorc_app_core::studio::transport::{RecordButtonState, TransportView, stop_overrun_copy};
use videorc_app_core::{BackendClient, StartOutcome, StopOrigin, Studio, StudioSnapshot};
use videorc_kit::icon::{IconName, icon};
use videorc_kit::label::static_text_with_id;
use videorc_kit::theme::{self, TypeScale, faded_over, hsla};
use videorc_kit::tokens::{size, text};
use videorc_kit::{Alert, AlertVariant, Button, ButtonSize, ButtonVariant, ShortcutKeys};

use super::space::SPACE;
use crate::app::bridge::Mirror;

/// The Studio the app drives: the core's driver on the typed client.
pub type AppStudio = Studio<BackendClient>;

/// What the transport draws, mapped from one snapshot (pure, so the bridge
/// notifies only when one of these changed).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionControls {
    pub transport: TransportView,
    /// The End livestream question, while it waits.
    pub stop_question: Option<StopConfirmation>,
}

impl SessionControls {
    pub fn of(snapshot: &StudioSnapshot) -> Self {
        Self {
            // The destination and entitlement gates come from the saved
            // settings and the plan the Studio holds (Basic until one is
            // read); the topology verdict is Go Live's to settle.
            transport: TransportView::from_snapshot(
                snapshot,
                &StartGates::of_snapshot(snapshot),
                false,
            ),
            stop_question: snapshot.session.stop_confirmation.clone(),
        }
    }
}

/// The talk-show room as the transport and the Preview stage read it.
pub fn talk_show_of(cloud: &CloudState) -> TalkShowRoomView {
    talk_show_room_in(cloud)
}

/// Record's face: its words, whether it is lit, and why it is off.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordFace {
    pub label: &'static str,
    /// Space's chip beside the words, at idle and while it starts.
    pub shortcut: bool,
    /// Lit from the click that starts a session until it has stopped.
    pub lit: bool,
    pub disabled: bool,
    /// A click stops the session instead of starting one.
    pub stops: bool,
    /// A click stops the talk-show cloud recording.
    pub stops_cloud: bool,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GoLiveFace {
    pub label: &'static str,
    pub disabled: bool,
    pub reason: Option<String>,
    /// The room is live: a click ends the livestream (P151).
    pub ends_livestream: bool,
}

impl RecordFace {
    pub fn of(view: &TransportView, talk_show: Option<&TalkShowOutputs>) -> Self {
        if let Some(outputs) = talk_show
            && outputs.recording
        {
            // Room open + cloud recording: "Stop recording", lit, and
            // "Stopping…" while its request is out (Electron keeps it
            // clickable; the core ignores a second click).
            return Self {
                label: if outputs.stopping {
                    STOPPING_LABEL
                } else {
                    STOP_CLOUD_RECORDING_LABEL
                },
                shortcut: false,
                lit: true,
                disabled: false,
                stops: false,
                stops_cloud: true,
                reason: None,
            };
        }

        let starting = matches!(
            view.record_state,
            RecordButtonState::Idle | RecordButtonState::Starting
        );
        Self {
            label: if starting {
                view.record_label
            } else {
                view.stop_label
            },
            shortcut: starting,
            lit: view.record_state != RecordButtonState::Idle,
            disabled: !view.record_enabled,
            stops: view.active,
            stops_cloud: false,
            reason: (!view.active)
                .then(|| view.record_blocked.clone())
                .flatten(),
        }
    }
}

impl GoLiveFace {
    /// Hidden while a local session holds the transport (P152), unless a
    /// talk-show room is open (P123): then Go Live stays for the room's live
    /// legs, and reads "End livestream" while they run (P151).
    pub fn of(view: &TransportView, talk_show: Option<&TalkShowOutputs>) -> Option<Self> {
        if view.active && talk_show.is_none() {
            return None;
        }
        if let Some(outputs) = talk_show.filter(|outputs| outputs.live) {
            let _ = outputs;
            return Some(Self {
                label: END_LIVESTREAM_LABEL,
                // Electron: `liveActive ? !canStop : …`. Approximate canStop
                // with the transport's stop enablement while a session runs,
                // else leave it on while the connection is ready for Go Live.
                disabled: if view.active {
                    !view.record_enabled
                } else {
                    false
                },
                reason: None,
                ends_livestream: true,
            });
        }
        view.go_live_shown.then(|| Self {
            label: view.go_live_label,
            disabled: !view.go_live_enabled,
            reason: view.go_live_blocked.clone(),
            ends_livestream: false,
        })
    }
}

/// A row of the transport asks the shell to open a page (the blocked line's
/// jump). `settings_tab` opens Settings on that tab (Permissions, …);
/// `scene_background` opens Scene on the camera's Background (P575).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OpenPage {
    pub page: PageId,
    pub settings_tab: Option<SettingsTab>,
    pub scene_background: bool,
}

impl OpenPage {
    pub const fn of(page: PageId) -> Self {
        Self {
            page,
            settings_tab: None,
            scene_background: false,
        }
    }

    /// Background settings (Electron `openSceneBackground`): Scene, the
    /// camera selected and its Background in view.
    pub const fn scene_background() -> Self {
        Self {
            page: PageId::Layouts,
            settings_tab: None,
            scene_background: true,
        }
    }

    pub const fn settings(tab: SettingsTab) -> Self {
        Self {
            page: PageId::Settings,
            settings_tab: Some(tab),
            scene_background: false,
        }
    }
}

pub struct Transport {
    studio: Arc<AppStudio>,
    runtime: tokio::runtime::Handle,
    controls: Entity<Mirror<SessionControls>>,
    talk_show: Entity<Mirror<TalkShowRoomView>>,
    /// Go Live's checks running (`goLiveConfirmationPending`): Go Live reads
    /// "Checking…" and Record waits (P150).
    go_live_pending: Entity<Mirror<bool>>,
    /// Record was pressed here and its start has not answered yet.
    record_pressed: bool,
    /// Audit U20: the reason the docked Preview's empty state says now; the
    /// line under the buttons leaves out that same reason (Record keeps it
    /// on its hover and focus).
    reason_in_preview: Option<String>,
}

impl EventEmitter<OpenPage> for Transport {}

impl Transport {
    pub fn new(
        studio: Arc<AppStudio>,
        runtime: tokio::runtime::Handle,
        controls: Entity<Mirror<SessionControls>>,
        talk_show: Entity<Mirror<TalkShowRoomView>>,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe(&controls, |_, _, cx| cx.notify()).detach();
        cx.observe(&talk_show, |_, _, cx| cx.notify()).detach();
        let go_live_pending =
            crate::app::bridge::mirror(cx, studio.go_live(), |state| state.pending);
        cx.observe(&go_live_pending, |_, _, cx| cx.notify())
            .detach();
        Self {
            studio,
            runtime,
            controls,
            talk_show,
            go_live_pending,
            record_pressed: false,
            reason_in_preview: None,
        }
    }

    /// Audit U20: the Preview's empty state shows `reason` (or nothing now).
    pub fn set_reason_in_preview(&mut self, reason: Option<String>, cx: &mut Context<Self>) {
        if self.reason_in_preview != reason {
            self.reason_in_preview = reason;
            cx.notify();
        }
    }

    pub fn view(&self, cx: &gpui::App) -> TransportView {
        // The mirrored view knows nothing of Go Live's checks or the
        // talk-show room; while either applies the view is read again with
        // them (as the Destinations page does). In an open room the room's
        // reasons gate Record and Go Live, never the local scene's sources
        // (plan 224 C-G6).
        let pending = *self.go_live_pending.read(cx).value();
        let room_open = self.talk_show.read(cx).value().open;
        if pending || room_open {
            let snapshot = self.studio.snapshot();
            let gates = StartGates::of_snapshot(&snapshot);
            if room_open {
                return self.studio.with_cloud(|cloud| {
                    TransportView::from_snapshot_in_room(&snapshot, &gates, pending, cloud)
                });
            }
            return TransportView::from_snapshot(&snapshot, &gates, true);
        }
        let view = self.controls.read(cx).value().transport.clone();
        if self.record_pressed {
            view.with_record_pressed()
        } else {
            view
        }
    }

    pub fn talk_show(&self, cx: &gpui::App) -> TalkShowRoomView {
        self.talk_show.read(cx).value().clone()
    }

    /// The Studio the transport drives, for the page's own watchers (the
    /// preview's health alert and the check's line).
    pub fn studio(&self) -> Arc<AppStudio> {
        self.studio.clone()
    }

    /// Starts a recording. The log line names what pressed Record, so a
    /// recording nobody meant to start says where it came from (#2512 item 2).
    ///
    /// The button answers the press before the Studio does (W259): on a busy
    /// computer the start itself can take seconds to begin, and a Record that
    /// still reads idle looks like a press that was lost.
    pub fn record(&mut self, origin: RecordOrigin, cx: &mut Context<Self>) {
        if self.record_pressed {
            return;
        }
        let pressed = Instant::now();
        let studio = self.studio.clone();
        let start = self.runtime.spawn(async move {
            let outcome = studio.record_pressed(pressed).await;
            eprintln!("[videorc-app] Record: {outcome:?} (from {origin})");
        });
        self.record_pressed = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            // However it ended, a panic included, the button is free again.
            let _ = start.await;
            let _ = this.update(cx, |this, cx| {
                this.record_pressed = false;
                cx.notify();
            });
        })
        .detach();
    }

    fn go_live(&self) {
        let studio = self.studio.clone();
        self.runtime.spawn(async move {
            studio.open_go_live().await;
            eprintln!("[videorc-app] Go Live: open confirmation");
        });
    }

    /// A stop from `origin`; while live, the core asks End livestream first.
    pub fn stop(&self, origin: StopOrigin) {
        let studio = self.studio.clone();
        self.runtime.spawn(async move {
            let outcome = studio.request_stop(origin).await;
            eprintln!("[videorc-app] Stop: {outcome:?}");
        });
    }

    /// `talkShow.stopCloudRecording`: `cloud.recording.stop`; a stop that
    /// did not happen is the core's toast.
    fn stop_cloud_recording(&self) {
        let studio = self.studio.clone();
        self.runtime.spawn(async move {
            let stopped = studio.stop_cloud_recording().await;
            eprintln!("[videorc-app] Stop cloud recording: stopped={stopped}");
        });
    }
}

fn record_glyph(face: &RecordFace) -> IconName {
    if face.shortcut {
        IconName::RecordFill
    } else {
        IconName::StopFill
    }
}

fn go_live_glyph(face: &GoLiveFace) -> IconName {
    if face.ends_livestream {
        IconName::StopFill
    } else {
        IconName::BroadcastFill
    }
}

/// Space's chip on Record. The page binds [`SPACE`] to `ToggleRecord` in its
/// own key context, which the keymap only reports while the page holds the
/// focus, so the chip reads the same constant the binding is made from.
fn space_keys() -> ShortcutKeys {
    ShortcutKeys::keystrokes(SPACE)
}

impl Transport {
    fn render_default(
        &self,
        theme: &videorc_kit::tokens::Theme,
        view: &TransportView,
        outputs: Option<&TalkShowOutputs>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let muted = hsla(theme.muted_foreground);
        let record = RecordFace::of(view, outputs);
        let stops = record.stops;
        let stops_cloud = record.stops_cloud;
        // The glyph takes the metal's ink, pre-blended like the words when
        // the button is off.
        let ink = |color, disabled: bool| {
            hsla(if disabled {
                faded_over(color, theme.glass_solid, 0.5)
            } else {
                color
            })
        };
        // Lit under a contrast theme, Record's plate is `Highlight` and its
        // ink `HighlightText`: the glyph and keycap take what the words do.
        let record_ink = videorc_kit::button::record_ink(theme, record.lit);
        let record_button = Button::new("session-record")
            .variant(ButtonVariant::Record)
            .size(ButtonSize::Lg)
            .lit(record.lit)
            .disabled(record.disabled)
            .accessibility_label(record.label)
            .child(icon(
                record_glyph(&record),
                16.,
                ink(record_ink, record.disabled),
            ))
            .child(record.label)
            // `ml-0.5` beside the words.
            .when(record.shortcut, |button| {
                button.child(div().ml(px(2.)).child(space_keys().on_filled(record_ink)))
            })
            // The reason on hover and, for assistive technology, as the
            // button's description (P153: hover or focus tells why).
            .when_some(record.reason.clone(), |button, reason| {
                button
                    .tooltip(reason.clone())
                    .accessibility_description(reason)
            })
            .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                if stops_cloud {
                    this.stop_cloud_recording();
                } else if stops {
                    this.stop(StopOrigin::Button);
                } else {
                    this.record(RecordOrigin::of_click(event), cx);
                }
            }));
        let mut buttons = div()
            .flex()
            .flex_row()
            .gap(px(8.))
            .child(div().flex_1().min_w_0().child(record_button));
        if let Some(go_live) = GoLiveFace::of(view, outputs) {
            let ends = go_live.ends_livestream;
            let glyph = go_live_glyph(&go_live);
            buttons = buttons.child(
                div().flex_1().min_w_0().child(
                    Button::new("go-live-button")
                        .variant(ButtonVariant::GoLive)
                        .size(ButtonSize::Lg)
                        .disabled(go_live.disabled)
                        .accessibility_label(go_live.label)
                        .child(icon(
                            glyph,
                            16.,
                            ink(theme.chrome_copper_ink, go_live.disabled),
                        ))
                        .child(go_live.label)
                        .when_some(go_live.reason, |button, reason| {
                            button
                                .tooltip(reason.clone())
                                .accessibility_description(reason)
                        })
                        .on_click(cx.listener(move |this, _, _, _| {
                            if ends {
                                this.stop(StopOrigin::Button);
                            } else {
                                this.go_live();
                            }
                        })),
                ),
            );
        }
        let local_active = view.active;
        div()
            .id("session-transport")
            .flex()
            .flex_col()
            .gap(px(12.))
            .p(px(size::GUTTER))
            .border_b_1()
            .border_color(hsla(theme.border))
            .child(buttons)
            .when_some(view.stop_note.filter(|_| local_active), |section, note| {
                section.child(
                    div()
                        .id("session-stop-note")
                        .type_scale(text::META)
                        .text_color(muted)
                        .child(static_text_with_id("session-stop-note-text", note)),
                )
            })
            .when_some(
                shown_blocked_reason(view, self.reason_in_preview.as_deref())
                    .filter(|_| !local_active),
                |section, reason| {
                    let jump = view.blocked_jump;
                    // A reason with a jump is one step from its fix, so the
                    // row is the step itself (owner calls, 2026-11-27 and
                    // 11-28): one kit button across the row ("Open
                    // Destinations", "Open Health"), the reason on its hover
                    // and as its description. Buttons, not links.
                    if let Some(jump) = jump {
                        // A block wrapper: the button fills it, as Record
                        // and Go Live fill their columns.
                        return section.child(
                            div().id("session-blocked-reason").child(
                                Button::new("session-blocked-jump")
                                    .size(ButtonSize::Lg)
                                    .label(jump.label)
                                    .tooltip(reason.clone())
                                    .accessibility_description(reason)
                                    .on_click(cx.listener(move |_, _, _, cx| {
                                        cx.emit(OpenPage::of(jump.page))
                                    })),
                            ),
                        );
                    }
                    section.child(
                        div()
                            .id("session-blocked-reason")
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .type_scale(text::META)
                            .text_color(muted)
                            .child(icon(IconName::Info, 14., muted))
                            .child(
                                div().min_w_0().child(static_text_with_id(
                                    "session-blocked-reason-text",
                                    reason,
                                )),
                            ),
                    )
                },
            )
            .when(view.stop_overrun, |section| {
                section.child(
                    Alert::new("session-stop-overrun")
                        .variant(AlertVariant::Warning)
                        .title(stop_overrun_copy::TITLE)
                        .description(static_text_with_id(
                            "session-stop-overrun-text",
                            view.stop_overrun_description
                                .unwrap_or(stop_overrun_copy::CLEANING_UP),
                        )),
                )
            })
            .into_any_element()
    }
}

impl Render for Transport {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = theme::resolve(None, window, cx);
        let view = self.view(cx);
        let outputs = self.talk_show.read(cx).value().transport_outputs();
        self.render_default(theme, &view, outputs.as_ref(), cx)
    }
}

/// The line under the buttons: the view's blocked reason, unless the docked
/// Preview's empty state already says it (audit U20). A reason with a jump
/// keeps its row: the jump is its fix.
fn shown_blocked_reason(view: &TransportView, in_preview: Option<&str>) -> Option<String> {
    let reason = view.blocked_reason.clone()?;
    if view.blocked_jump.is_none() && in_preview == Some(reason.as_str()) {
        return None;
    }
    Some(reason)
}

/// What pressed Record, as the log names it (#2512 item 2: recordings that
/// nobody started, seen after a UI Automation Invoke).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum RecordOrigin {
    /// Space on the Studio page itself (`space::space_action`).
    Space,
    /// The Record button, pressed and released by a pointer at these window
    /// points. An assistive Invoke arrives this way too: GPUI clicks the
    /// centre of the button's accessibility node, so down and up match
    /// exactly and `first_mouse` is false.
    Pointer {
        down: (f32, f32),
        up: (f32, f32),
        clicks: usize,
        first_mouse: bool,
    },
    /// The Record button, from the keyboard while it has focus.
    Keyboard(KeyboardButton),
    /// The Record button, tapped on a touch screen.
    Touch { at: (f32, f32) },
    /// The menu bar item's Start recording (`app::status_item`, plan 265).
    MenuBar,
}

impl RecordOrigin {
    pub fn of_click(event: &ClickEvent) -> Self {
        let point = |p: gpui::Point<gpui::Pixels>| (f32::from(p.x), f32::from(p.y));
        match event {
            ClickEvent::Mouse(click) => Self::Pointer {
                down: point(click.down.position),
                up: point(click.up.position),
                clicks: click.down.click_count,
                first_mouse: click.down.first_mouse,
            },
            ClickEvent::Keyboard(key) => Self::Keyboard(key.button),
            ClickEvent::Touch(tap) => Self::Touch {
                at: point(tap.position),
            },
        }
    }
}

impl fmt::Display for RecordOrigin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Space => write!(f, "Space on the Studio page"),
            Self::MenuBar => write!(f, "the menu bar"),
            Self::Pointer {
                down,
                up,
                clicks,
                first_mouse,
            } => write!(
                f,
                "the Record button: pointer down at ({:.1}, {:.1}), up at ({:.1}, {:.1}), click {clicks}{}",
                down.0,
                down.1,
                up.0,
                up.1,
                if *first_mouse { ", first mouse" } else { "" }
            ),
            Self::Keyboard(key) => write!(f, "the Record button: {key:?} key"),
            Self::Touch { at } => write!(f, "the Record button: tap at ({:.1}, {:.1})", at.0, at.1),
        }
    }
}

/// Where a refused Record from ⌘K or the menu bar says why (plan 265): once,
/// in the main window's start-blocked dialog when the caller has it bound,
/// else in the Studio's own "Couldn't start" card and toast.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefusalShown {
    /// `Studio::start_recording_for_dialog`: no card or toast as well.
    InDialog,
    /// `Studio::start_recording`: no dialog to show it in, so the card and
    /// toast do.
    CardAndToast,
}

impl RefusalShown {
    /// Pure, so both branches are pinned by a test.
    pub fn with_dialog(bound: bool) -> Self {
        if bound {
            Self::InDialog
        } else {
            Self::CardAndToast
        }
    }
}

/// Record, with its refusal shown where `shown` says.
pub async fn start_recording_shown(studio: &AppStudio, shown: RefusalShown) -> StartOutcome {
    match shown {
        RefusalShown::InDialog => studio.start_recording_for_dialog().await,
        RefusalShown::CardAndToast => studio.start_recording().await,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use videorc_app_core::studio::transport::GoLiveButtonState;

    #[test]
    fn a_refusal_reads_in_the_dialog_only_when_one_is_bound() {
        assert_eq!(RefusalShown::with_dialog(true), RefusalShown::InDialog);
        assert_eq!(RefusalShown::with_dialog(false), RefusalShown::CardAndToast);
    }

    fn idle() -> TransportView {
        TransportView {
            active: false,
            record_state: RecordButtonState::Idle,
            record_label: "Record",
            stop_label: "Stop recording",
            stop_note: None,
            record_enabled: true,
            record_blocked: None,
            go_live_shown: true,
            go_live_state: GoLiveButtonState::Idle,
            go_live_label: "Go Live",
            go_live_enabled: true,
            go_live_blocked: None,
            blocked_reason: None,
            blocked_jump: None,
            stop_overrun: false,
            stop_overrun_description: None,
            starts_busy: false,
        }
    }

    /// Audit U20: the line under the buttons leaves out the reason the
    /// Preview's empty state says, and only that one.
    #[test]
    fn the_blocked_line_leaves_out_the_reason_the_preview_shows() {
        const BOTH: &str =
            "This scene shows a screen and a camera, but both are off. Choose them in Sources.";
        let blocked = TransportView {
            record_enabled: false,
            record_blocked: Some(BOTH.to_string()),
            blocked_reason: Some(BOTH.to_string()),
            ..idle()
        };
        assert_eq!(shown_blocked_reason(&blocked, None).as_deref(), Some(BOTH));
        assert_eq!(shown_blocked_reason(&blocked, Some(BOTH)), None);
        // Another reason in the Preview: the line keeps its own.
        assert_eq!(
            shown_blocked_reason(&blocked, Some("Something else.")).as_deref(),
            Some(BOTH)
        );
        // A reason with a jump keeps its row (the jump is the fix).
        let jump = TransportView {
            blocked_jump: Some(videorc_app_core::studio::inspector::BlockedJump {
                label: "Open Health",
                page: videorc_app_core::nav::PageId::Diagnostics,
            }),
            ..blocked
        };
        assert_eq!(
            shown_blocked_reason(&jump, Some(BOTH)).as_deref(),
            Some(BOTH)
        );
        assert_eq!(shown_blocked_reason(&idle(), Some(BOTH)), None);
    }

    #[test]
    fn idle_record_reads_record_with_space_and_go_live_shows() {
        let face = RecordFace::of(&idle(), None);
        assert_eq!(face.label, "Record");
        assert!(face.shortcut && !face.lit && !face.disabled && !face.stops && !face.stops_cloud);
        assert_eq!(
            GoLiveFace::of(&idle(), None),
            Some(GoLiveFace {
                label: "Go Live",
                disabled: false,
                reason: None,
                ends_livestream: false,
            })
        );
    }

    #[test]
    fn a_starting_record_is_lit_and_busy_with_its_record_words() {
        let view = TransportView {
            record_state: RecordButtonState::Starting,
            record_enabled: false,
            go_live_enabled: false,
            ..idle()
        };
        let face = RecordFace::of(&view, None);
        assert_eq!(face.label, "Record");
        assert!(face.shortcut && face.lit && face.disabled && !face.stops);
    }

    /// W259: on a busy computer the button read "Record", idle, for seconds
    /// after the press.
    #[gpui::test]
    fn record_is_lit_from_the_press_until_its_start_answered(cx: &mut gpui::TestAppContext) {
        // Runs nothing by itself, so the start stays on its way.
        let runtime = crate::test_backend::runtime();
        let transport = {
            let _entered = runtime.enter();
            let (_state, studio) = crate::test_backend::studio_alone();
            let handle = runtime.handle().clone();
            cx.update(|cx| {
                let controls = crate::app::bridge::mirror(cx, studio.watch(), SessionControls::of);
                let talk_show = crate::app::bridge::mirror(cx, studio.cloud(), talk_show_of);
                cx.new(|cx| Transport::new(studio, handle, controls, talk_show, cx))
            })
        };
        let face = |cx: &mut gpui::TestAppContext| {
            transport.read_with(cx, |transport, cx| {
                RecordFace::of(&transport.view(cx), None)
            })
        };
        assert!(!face(cx).lit);
        transport.update(cx, |transport, cx| {
            transport.record(RecordOrigin::Space, cx);
        });
        let pressed = face(cx);
        assert!(pressed.lit && pressed.disabled && !pressed.stops);
        assert_eq!(pressed.label, "Record");
        // The start ends without a session (here its runtime goes away).
        drop(runtime);
        cx.run_until_parked();
        assert!(!face(cx).lit, "Record is free again");
    }

    #[test]
    fn a_running_session_shows_the_core_stop_words_and_hides_go_live() {
        for label in [
            "Stop recording",
            "End livestream",
            "Cancel livestream",
            "Force stop",
            "Stopping…",
        ] {
            let view = TransportView {
                active: true,
                record_state: if label == "Stopping…" {
                    RecordButtonState::Stopping
                } else {
                    RecordButtonState::Running
                },
                stop_label: label,
                go_live_shown: false,
                record_blocked: Some("A recording or livestream is already running.".into()),
                ..idle()
            };
            let face = RecordFace::of(&view, None);
            assert_eq!(face.label, label);
            assert!(!face.shortcut && face.lit && face.stops);
            assert_eq!(face.reason, None, "no tooltip while a session runs");
            assert_eq!(GoLiveFace::of(&view, None), None);
        }
    }

    #[test]
    fn blocked_reasons_ride_on_their_buttons() {
        let reason = "Turn on a destination in Destinations before you go live.";
        let view = TransportView {
            go_live_enabled: false,
            go_live_blocked: Some(reason.into()),
            ..idle()
        };
        let go_live = GoLiveFace::of(&view, None).unwrap();
        assert!(go_live.disabled);
        assert_eq!(go_live.reason.as_deref(), Some(reason));
    }

    #[test]
    fn a_talk_show_room_keeps_go_live_and_ends_it_while_live() {
        let running = TransportView {
            active: true,
            record_state: RecordButtonState::Running,
            go_live_shown: false,
            ..idle()
        };
        let outputs = TalkShowOutputs {
            recording: true,
            live: true,
            stopping: false,
        };
        let record = RecordFace::of(&running, Some(&outputs));
        assert_eq!(record.label, "Stop recording");
        assert!(record.lit && record.stops_cloud && !record.stops && !record.disabled);
        assert_eq!(record.reason, None);
        let stopping = RecordFace::of(
            &running,
            Some(&TalkShowOutputs {
                stopping: true,
                ..outputs.clone()
            }),
        );
        assert_eq!(stopping.label, STOPPING_LABEL);
        assert!(stopping.lit && stopping.stops_cloud && !stopping.disabled);
        let go_live = GoLiveFace::of(&running, Some(&outputs)).unwrap();
        assert_eq!(go_live.label, END_LIVESTREAM_LABEL);
        assert!(go_live.ends_livestream);
    }

    #[test]
    fn an_open_room_that_is_not_live_still_shows_go_live() {
        let outputs = TalkShowOutputs {
            recording: false,
            live: false,
            stopping: false,
        };
        let go_live = GoLiveFace::of(&idle(), Some(&outputs)).unwrap();
        assert_eq!(go_live.label, "Go Live");
        assert!(!go_live.ends_livestream);
    }

    #[test]
    fn a_pointer_press_on_record_names_where_it_landed() {
        let event = ClickEvent::Mouse(gpui::MouseClickEvent {
            down: gpui::MouseDownEvent {
                button: gpui::MouseButton::Left,
                position: gpui::point(px(1130.), px(122.5)),
                click_count: 1,
                ..Default::default()
            },
            up: gpui::MouseUpEvent {
                button: gpui::MouseButton::Left,
                position: gpui::point(px(1130.), px(122.5)),
                click_count: 1,
                ..Default::default()
            },
        });
        let origin = RecordOrigin::of_click(&event);
        assert_eq!(
            origin,
            RecordOrigin::Pointer {
                down: (1130.0, 122.5),
                up: (1130.0, 122.5),
                clicks: 1,
                first_mouse: false,
            }
        );
        assert_eq!(
            origin.to_string(),
            "the Record button: pointer down at (1130.0, 122.5), up at (1130.0, 122.5), click 1"
        );
    }

    #[test]
    fn space_and_the_keyboard_are_told_apart() {
        let key = ClickEvent::Keyboard(gpui::KeyboardClickEvent {
            button: KeyboardButton::Enter,
            bounds: Default::default(),
        });
        assert_eq!(
            RecordOrigin::of_click(&key).to_string(),
            "the Record button: Enter key"
        );
        assert_eq!(RecordOrigin::Space.to_string(), "Space on the Studio page");
        assert_eq!(RecordOrigin::MenuBar.to_string(), "the menu bar");
    }
}
