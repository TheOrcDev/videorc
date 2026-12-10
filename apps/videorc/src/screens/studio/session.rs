//! The Session section (`session-panel.tsx`'s `SessionPanel`): the facts
//! that go to their pages, then the notices under them. It has no title
//! (plan 235 D3): the rows name themselves.
//!
//! The runtime alert's Open Audio asks the page for the Microphone strip
//! (`StudioRequest::FocusAudio`), and its Show in Finder reveals the saved
//! file.
//!
//! The rows are `SessionPanel`'s: Livestream, Output, the live rows, then
//! the talk-show room's Guests row (`GuestsSessionSlot`) and the agents line
//! with its Stop (`AgentsSessionRow`), which this section reads itself
//! (`cloud.status` through the Studio, `agents.status`).
//!
//! The watchdog's cards (`alerts::WatchdogCards`) sit under the facts and
//! above the refused start, as `SessionNotices` draws them.

use std::sync::Arc;
use std::time::Instant;

use chrono::Utc;
use gpui::{
    AnyElement, ClickEvent, Context, Entity, EventEmitter, Hsla, Window, div, prelude::*, px,
};
use serde_json::json;
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::watch;
use videorc_app_core::library::page::reveal_in_file_manager_label;
use videorc_app_core::livestream::cloud_status::CloudStatus;
use videorc_app_core::livestream::watchdog::{top_watchdog_alert, watchdog_chip_label};
use videorc_app_core::nav::PageId;
use videorc_app_core::stream_manager::buddy::{CohostState, apply_cohost_state};
use videorc_app_core::studio::inspector::{
    AgentsState, FactRow, RuntimeAlertView, SessionInputs, SessionSectionView, SidekickFact,
    StartFailureAlert,
    copy::{CAMERA_SHARED_TITLE, DISMISS, OPEN_AUDIO, OPEN_LIBRARY, RETRY},
    session_cloud_show,
};
use videorc_app_core::studio::screen_views::{GUESTS_ROW_LABEL, guests_session_row};
use videorc_app_core::studio::session::session_is_live;
use videorc_app_core::studio::watchdog_alerts::WatchdogState;
use videorc_app_core::studio::{HealthTelemetry, StudioBackend};
use videorc_app_core::user_error::{UserErrorContext, backend_error_toast};
use videorc_app_core::{BackendEvent, StudioSnapshot};
use videorc_kit::label::static_text_with_id;

/// `agents.status`: the answer and the event (`useAgents`).
const AGENTS_STATUS: &str = "agents.status";
/// Sidekick's state, pushed (P164, `useStudioChat().cohostState`).
const COHOST_STATE: &str = "cohost.state";
/// Sidekick's state, read on every connection (`cohost.status`).
const COHOST_STATUS: &str = "cohost.status";
/// How often the Sidekick row reads its ages and expiries again
/// (`CohostSessionRow`'s 5 s clock).
const SIDEKICK_TICK: std::time::Duration = std::time::Duration::from_secs(5);
/// The backend events the session section reads, for the app's event filter.
pub const EVENTS: [&str; 2] = [AGENTS_STATUS, COHOST_STATE];
/// The agents line's button and its name (`agents-session-row.tsx:50`,
/// `STOP_AGENTS_COMMAND` in `lib/agents-view.ts:43`).
const STOP_LABEL: &str = "Stop";
const STOP_AGENTS_COMMAND: &str = "Stop agents";
use videorc_kit::icon::{IconName, icon};
use videorc_kit::theme::{self, hsla};
use videorc_kit::{
    Alert, AlertVariant, Button, ButtonSize, ButtonVariant, GroupedList, GroupedRow, NavigableRow,
    PanelSection, StatusDot, StatusTone,
};

use super::alerts::{StudioRequest, WatchdogCards};
use super::transport::{AppStudio, OpenPage};

/// The Sidekick row's 5 s clock runs while the row can show (on air) and
/// the Studio is on screen; a recording alone has no Sidekick row.
fn sidekick_tick_runs(live: bool, shown: bool) -> bool {
    live && shown
}

/// The Electron row's `pl-9.5`: a destination under the Destinations row.
const NESTED_INDENT_PX: f32 = 38.;

/// A fact's tone (`live`, `good`, `warn`, `error`, `neutral`), or none for a
/// plain value.
pub fn fact_tone(tone: &str) -> Option<StatusTone> {
    match tone {
        "live" => Some(StatusTone::Live),
        "good" => Some(StatusTone::Good),
        "warn" => Some(StatusTone::Warn),
        "error" => Some(StatusTone::Error),
        "neutral" => Some(StatusTone::Neutral),
        _ => None,
    }
}

/// The section's view now. The Stream row names the watchdog's top alert
/// (`watchdogChipLabel(topWatchdogAlert(watchdogAlerts))`) and the cloud
/// show carrying this session (`useSessionCloud`); the Sidekick row (P164)
/// reads Sidekick's state as the Stream Manager's pane does; the on-air
/// encode joins as its lane hands it over. The agents line and the Guests
/// row are the section's own (see [`SessionSection`]).
pub fn section_view(
    snapshot: &StudioSnapshot,
    telemetry: &HealthTelemetry,
    watchdog: &WatchdogState,
    cloud: Option<&CloudStatus>,
    cohost: Option<&CohostState>,
) -> SessionSectionView {
    let now = Utc::now();
    let inputs = SessionInputs {
        watchdog_chip: top_watchdog_alert(&watchdog.alerts).map(watchdog_chip_label),
        cloud: session_cloud_show(cloud, snapshot.session.status.session_id.as_deref()),
        sidekick: Some(SidekickFact::of(cohost, now)),
        ..SessionInputs::default()
    };
    SessionSectionView::from_snapshot(snapshot, telemetry, &inputs, now, Instant::now())
}

/// The Guests row (P165) as a fact: it opens the Guests page, the room's one
/// home (`guests-session-row.tsx:18`).
fn guests_fact(value: String) -> FactRow {
    FactRow {
        id: "guests",
        label: GUESTS_ROW_LABEL.to_string(),
        value,
        tone: "",
        nested: false,
        opens: Some(PageId::Guests),
    }
}

pub struct SessionSection {
    studio: Arc<AppStudio>,
    runtime: tokio::runtime::Handle,
    view: SessionSectionView,
    /// The watchdog's cards; drawn only while there is one.
    watchdog: Entity<WatchdogCards>,
    /// P165: the Guests row's value while the talk-show room is open.
    guests: Option<String>,
    /// P166: `agents.status` (answer and event), for the agents line.
    agents: AgentsState,
    /// Stop's request is out (`stopping`).
    agents_stopping: bool,
    /// P164: Sidekick's state (`cohost.status`, then `cohost.state`).
    cohost: Option<CohostState>,
    /// Reads the view again every 5 s while on air (ages, alert expiry).
    _sidekick_tick: Option<gpui::Task<()>>,
    /// The session is on air (the Sidekick row's own condition).
    live: bool,
    /// The Studio is the page on screen.
    shown: bool,
}

impl EventEmitter<OpenPage> for SessionSection {}
impl EventEmitter<StudioRequest> for SessionSection {}

impl SessionSection {
    /// Follows the snapshot, the telemetry, the watchdog and the cloud; it
    /// redraws only when the view they make changes.
    pub fn new(
        studio: Arc<AppStudio>,
        runtime: tokio::runtime::Handle,
        mut snapshot: watch::Receiver<StudioSnapshot>,
        mut telemetry: watch::Receiver<HealthTelemetry>,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut alerts = studio.watchdog();
        let mut cloud = studio.cloud();
        let snap = snapshot.borrow().clone();
        let cloud_status = cloud.borrow().status.clone();
        let view = section_view(
            &snap,
            &telemetry.borrow(),
            &alerts.borrow(),
            cloud_status.as_ref(),
            None,
        );
        let guests = guests_session_row(cloud_status.as_ref());
        let watchdog = cx.new(|cx| WatchdogCards::new(studio.clone(), runtime.clone(), cx));
        cx.observe(&watchdog, |_, _, cx| cx.notify()).detach();
        cx.subscribe(&watchdog, |_, _, open: &OpenPage, cx| cx.emit(*open))
            .detach();
        cx.subscribe(&watchdog, |_, _, request: &StudioRequest, cx| {
            cx.emit(*request)
        })
        .detach();
        cx.spawn(async move |this, cx| {
            loop {
                let open = tokio::select! {
                    changed = snapshot.changed() => changed.is_ok(),
                    changed = telemetry.changed() => changed.is_ok(),
                    changed = alerts.changed() => changed.is_ok(),
                    changed = cloud.changed() => changed.is_ok(),
                };
                if !open {
                    break;
                }
                // The telemetry wakes this ~12 times a second at idle: the
                // snapshot is read through a borrow, not deep-cloned.
                let cloud_status = cloud.borrow_and_update().status.clone();
                let guests = guests_session_row(cloud_status.as_ref());
                let alive = this.update(cx, |section, cx| {
                    // The borrows end before anything else runs on the section.
                    let (next, live) = {
                        let snap = snapshot.borrow_and_update();
                        let next = section_view(
                            &snap,
                            &telemetry.borrow_and_update(),
                            &alerts.borrow_and_update(),
                            cloud_status.as_ref(),
                            section.cohost.as_ref(),
                        );
                        (next, session_is_live(&snap.session.status))
                    };
                    section.live = live;
                    section.arm_sidekick_tick(cx);
                    if section.view != next || section.guests != guests {
                        section.view = next;
                        section.guests = guests;
                        cx.notify();
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        })
        .detach();
        // `useAgents`: the status on every connection, then its events.
        let mut events = studio.backend().subscribe();
        cx.spawn(async move |this, cx| {
            loop {
                let event = match events.recv().await {
                    Ok(event) => event,
                    Err(RecvError::Lagged(skipped)) => BackendEvent::ClientLagged { skipped },
                    Err(RecvError::Closed) => break,
                };
                // Only what `on_event` reads hops to the UI thread.
                if !crate::app::backend_events::wants(&event, &EVENTS) {
                    continue;
                }
                if this
                    .update(cx, |section, cx| section.on_event(event, cx))
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        let mut section = Self {
            studio,
            runtime,
            view,
            watchdog,

            guests,
            agents: AgentsState::default(),
            agents_stopping: false,
            cohost: None,
            _sidekick_tick: None,
            live: session_is_live(&snap.session.status),
            shown: true,
        };
        section.read_agents(cx);
        section.read_cohost(cx);
        section.arm_sidekick_tick(cx);
        section
    }

    /// The view again from the Studio's latest, with Sidekick's state.
    fn reread_view(&mut self, cx: &mut Context<Self>) {
        let snap = self.studio.snapshot();
        let cloud_status = self.studio.cloud_now().status;
        let next = section_view(
            &snap,
            &self.studio.telemetry_now(),
            &self.studio.watchdog().borrow(),
            cloud_status.as_ref(),
            self.cohost.as_ref(),
        );
        if self.view != next {
            self.view = next;
            cx.notify();
        }
    }

    /// The Studio page is on screen (`StudioPage::set_active`): the
    /// Sidekick row's clock runs only while someone can see it.
    pub fn set_shown(&mut self, shown: bool, cx: &mut Context<Self>) {
        if self.shown != shown {
            self.shown = shown;
            self.arm_sidekick_tick(cx);
            if shown {
                self.reread_view(cx);
            }
        }
    }

    /// `CohostSessionRow`'s 5 s clock, only while its row shows (on air, not
    /// a recording alone) and the Studio is the page on screen.
    fn arm_sidekick_tick(&mut self, cx: &mut Context<Self>) {
        if !sidekick_tick_runs(self.live, self.shown) {
            self._sidekick_tick = None;
            return;
        }
        if self._sidekick_tick.is_some() {
            return;
        }
        self._sidekick_tick = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(SIDEKICK_TICK).await;
                if this
                    .update(cx, |section, cx| section.reread_view(cx))
                    .is_err()
                {
                    break;
                }
            }
        }));
    }

    /// A `cohost.state`, pushed or read: an older tick never wins
    /// (`applyCohostState`).
    fn set_cohost(&mut self, next: CohostState, cx: &mut Context<Self>) {
        let merged = apply_cohost_state(self.cohost.as_ref(), next);
        if self.cohost.as_ref() != Some(&merged) {
            self.cohost = Some(merged);
            self.reread_view(cx);
        }
    }

    /// `cohost.status` on every connection; a failed read leaves the row.
    fn read_cohost(&mut self, cx: &mut Context<Self>) {
        let client = self.studio.backend().clone();
        let job = self
            .runtime
            .spawn(async move { client.request(COHOST_STATUS, json!({})).await });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(status)) = job.await else {
                return;
            };
            let Ok(state) = serde_json::from_value::<CohostState>(status) else {
                return;
            };
            let _ = this.update(cx, |section, cx| section.set_cohost(state, cx));
        })
        .detach();
    }

    fn on_event(&mut self, event: BackendEvent, cx: &mut Context<Self>) {
        match event {
            BackendEvent::Untyped { event, payload } if event == AGENTS_STATUS => {
                self.set_agents(AgentsState::read(&payload), cx);
            }
            BackendEvent::Untyped { event, payload } if event == COHOST_STATE => {
                if let Ok(state) = serde_json::from_value::<CohostState>(payload) {
                    self.set_cohost(state, cx);
                }
            }
            BackendEvent::ConnectionClosed { .. } => {
                self.set_agents(AgentsState::default(), cx);
                self.cohost = None;
                self.reread_view(cx);
            }
            BackendEvent::Ready(_)
            | BackendEvent::EventsLagged(_)
            | BackendEvent::ClientLagged { .. } => {
                self.read_agents(cx);
                self.read_cohost(cx);
            }
            _ => {}
        }
    }

    fn set_agents(&mut self, agents: AgentsState, cx: &mut Context<Self>) {
        if self.agents != agents {
            self.agents = agents;
            cx.notify();
        }
    }

    /// `agents.status`: a failed read leaves the line as it was.
    fn read_agents(&mut self, cx: &mut Context<Self>) {
        let client = self.studio.backend().clone();
        let job = self
            .runtime
            .spawn(async move { client.request(AGENTS_STATUS, json!({})).await });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(status)) = job.await else {
                return;
            };
            let _ = this.update(cx, |section, cx| {
                section.set_agents(AgentsState::read(&status), cx)
            });
        })
        .detach();
    }

    /// The agents line's Stop (plan 209 D12): cuts every agent and turns
    /// Agents off at once, never asking. The status event clears the line.
    fn stop_agents(&mut self, cx: &mut Context<Self>) {
        if self.agents_stopping {
            return;
        }
        self.agents_stopping = true;
        cx.notify();
        let studio = self.studio.clone();
        // A failed stop is `toastUserError(error, { action: 'stop', object:
        // 'the agents' })` (`agents-session-row.tsx:27`).
        let job = self.runtime.spawn(async move {
            if let Err(error) = studio.backend().agents_stop().await {
                let context = UserErrorContext {
                    action: "stop",
                    object: "the agents",
                };
                if let Some(command) = backend_error_toast(&error, studio.is_connected(), context) {
                    studio.post_press_answers(vec![command]);
                }
            }
        });
        cx.spawn(async move |this, cx| {
            let _ = job.await;
            let _ = this.update(cx, |section, cx| {
                section.agents_stopping = false;
                cx.notify();
                section.read_agents(cx);
            });
        })
        .detach();
    }

    /// P166 (`AgentsSessionRow`): "Claude Desktop connected" with Stop, in
    /// either look; nothing while no agent is connected.
    fn agents_row(
        &self,
        theme: &videorc_kit::tokens::Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let line = self.agents.session_line()?;
        let stop = cx.listener(|section, _: &ClickEvent, _, cx| section.stop_agents(cx));

        Some(
            NavigableRow::with_control(
                "session-agents",
                line,
                Button::new("session-agents-stop")
                    .label(STOP_LABEL)
                    .accessibility_label(STOP_AGENTS_COMMAND)
                    .variant(ButtonVariant::Outline)
                    .size(ButtonSize::Xs)
                    .disabled(self.agents_stopping)
                    .on_click(stop),
            )
            // `agents-session-row.tsx:55`, `icon={TerminalIcon}`: the
            // NavigableRow's leading icon, 16 px, secondary gray.
            .icon(icon(IconName::Terminal, 16., hsla(theme.muted_foreground)))
            .grouped()
            .into_any_element(),
        )
    }

    fn row(&self, fact: &FactRow, muted: Hsla, cx: &mut Context<Self>) -> NavigableRow {
        // A toned value is the status dot and its words, at the row's own
        // size and colour (`dotClassName`: `text-sm text-foreground`).
        let mut row = match fact_tone(fact.tone) {
            Some(tone) => NavigableRow::with_control(
                fact.id,
                fact.label.clone(),
                div()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(StatusDot::new((fact.id, 0usize)).tone(tone))
                    .child(div().min_w_0().truncate().child(fact.value.clone())),
            )
            // The dot's words, said after the label as a word value is.
            .spoken_value(fact.value.clone()),
            None => NavigableRow::new(fact.id, fact.label.clone(), fact.value.clone()),
        };
        // Electron's NavigableRow leading icon: 16 px, secondary gray.
        if let Some(name) = row_icon(fact.id) {
            row = row.icon(icon(name, 16., muted));
        }
        if let Some(page) = fact.opens {
            let this = cx.entity().downgrade();
            row = row.on_navigate(move |_, _, cx| {
                this.update(cx, |_, cx| cx.emit(OpenPage::of(page))).ok();
            });
        }
        // P164: the Sidekick row is Sidekick's door, the Stream Manager
        // window (`openCommentsWindow`), and its hint says so.
        if fact.id == "sidekick" {
            let now = Utc::now();
            row = row
                .hint(SidekickFact::of(self.cohost.as_ref(), now).hint)
                .on_navigate(|_, _, cx| crate::screens::stream_manager::window::show(cx));
        }
        row
    }

    fn retry_start(&self) {
        let studio = self.studio.clone();
        self.runtime.spawn(async move {
            let outcome = studio.retry_start().await;
            eprintln!("[videorc-app] Retry start: {outcome:?}");
        });
    }

    /// The refused start (`session-start-failure`): the one place chrome
    /// shows destructive red, with the backend's reason verbatim.
    fn start_failure(&self, failure: &StartFailureAlert, cx: &mut Context<Self>) -> Alert {
        let retry = Button::new("session-start-retry")
            .label(RETRY)
            .variant(ButtonVariant::Outline)
            .size(ButtonSize::Xs)
            .disabled(!failure.retry_enabled)
            .on_click(cx.listener(|this, _, _, _| this.retry_start()));
        let dismiss = Button::new("session-start-dismiss")
            .label(DISMISS)
            .variant(ButtonVariant::Outline)
            .size(ButtonSize::Xs)
            .on_click(cx.listener(|this, _, _, _| this.studio.dismiss_start_failure()));
        Alert::new("session-start-failure")
            .variant(AlertVariant::Destructive)
            .title(failure.title)
            .description(
                notice_body("session-start-failure-message", &failure.message)
                    .child(actions().child(retry).child(dismiss)),
            )
    }

    /// `SessionRuntimeAlert`: a mid-session notice, in the destructive tone
    /// for a failed recording and the warning tone otherwise.
    fn runtime_alert(&self, alert: &RuntimeAlertView, cx: &mut Context<Self>) -> Alert {
        let mut row = actions();
        // P172: the watchdog card's door, which this notice hides while it is
        // up: the Microphone strip (`session-runtime-alert.tsx:50-58`).
        if alert.open_audio {
            row = row.child(
                Button::new("session-runtime-open-audio")
                    .label(OPEN_AUDIO)
                    .variant(ButtonVariant::Default)
                    .size(ButtonSize::Xs)
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(StudioRequest::FocusAudio))),
            );
        }
        if alert.open_library {
            row = row.child(
                Button::new("session-runtime-open-library")
                    .label(OPEN_LIBRARY)
                    .variant(ButtonVariant::Outline)
                    .size(ButtonSize::Xs)
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(OpenPage::of(PageId::Library)))),
            );
        }
        // P174: Show in Finder / Explorer / folder for the saved file
        // (`session-runtime-alert.tsx:64-68`).
        if let Some(path) = alert.reveal_path.clone() {
            row = row.child(
                Button::new("session-runtime-reveal")
                    .label(reveal_in_file_manager_label())
                    .variant(ButtonVariant::Outline)
                    .size(ButtonSize::Xs)
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.reveal_path(std::path::Path::new(&path));
                    })),
            );
        }
        row = row.child(
            Button::new("session-runtime-dismiss")
                .label(DISMISS)
                .variant(ButtonVariant::Outline)
                .size(ButtonSize::Xs)
                .on_click(cx.listener(|this, _, _, _| this.studio.dismiss_notice())),
        );
        // Assertive in both tones (`session-runtime-alert.tsx:35-40`): it
        // reports a problem with the recording or stream that is running right
        // now, so assistive technology hears it at once.
        Alert::new("session-runtime-notice")
            .variant(if alert.failed {
                AlertVariant::Destructive
            } else {
                AlertVariant::Warning
            })
            .role(gpui::Role::Alert)
            .title(alert.title.clone())
            .description(notice_body("session-runtime-message", &alert.message).child(row))
    }
}

/// A notice's message, at most three lines (`line-clamp-3`).
fn notice_body(id: &'static str, message: &str) -> gpui::Div {
    div().min_w_0().child(
        div()
            .line_clamp(3)
            .child(static_text_with_id(id, message.to_string())),
    )
}

/// The notice's buttons (`flex flex-wrap gap-1 pt-2`).
fn actions() -> gpui::Div {
    div().flex().flex_wrap().gap(px(4.)).pt(px(8.))
}

/// The Session row's leading icon (`session-panel.tsx`): Livestream and
/// Destinations share Broadcast, Output is FrameCorners, Stream is
/// WarningCircle, Sidekick is UserSound. Nested destination problems have
/// none here (Electron's problem rows have no icon).
fn row_icon(id: &str) -> Option<IconName> {
    match id {
        "livestream" | "destinations" => Some(IconName::Broadcast),
        "output" => Some(IconName::FrameCorners),
        "stream" => Some(IconName::WarningCircle),
        // `GuestsSessionRow`'s AccountIcon (Phosphor's UserCircle).
        "guests" => Some(IconName::UserCircle),
        // `CohostSessionRow`'s BuddyPageIcon (Phosphor's UserSound).
        "sidekick" => Some(IconName::UserSound),
        _ => None,
    }
}

impl Render for SessionSection {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = theme::resolve(None, window, cx);
        let muted = hsla(theme.muted_foreground);
        let start_failure = self
            .view
            .start_failure
            .clone()
            .map(|failure| self.start_failure(&failure, cx));
        let camera_notice = self.view.camera_notice.clone().map(|notice| {
            Alert::new("session-camera-shared")
                .variant(AlertVariant::Warning)
                .title(CAMERA_SHARED_TITLE)
                .description(notice_body("session-camera-shared-message", &notice))
        });
        let runtime_alert = self
            .view
            .runtime_alert
            .clone()
            .map(|alert| self.runtime_alert(&alert, cx));
        // `SessionPanel`'s order: the facts, the Guests row (P165), then the
        // agents line (P166).
        let mut rows = self.view.rows.clone();
        rows.extend(self.guests.clone().map(guests_fact));
        let agents = self.agents_row(theme, cx);
        let facts: AnyElement = {
            let mut list = GroupedList::new();
            for (index, fact) in rows.iter().enumerate() {
                let row = self.row(fact, muted, cx);
                list = if fact.nested {
                    // Each problem row needs its own id: several share "destination".
                    list.item(
                        div()
                            .id(("session-destination", index))
                            .pl(px(NESTED_INDENT_PX))
                            .child(row.grouped()),
                    )
                } else {
                    list.row(row)
                };
            }
            if let Some(agents) = agents {
                list = list.item(agents);
            }
            list.into_any_element()
        };
        let watchdog = (!self.watchdog.read(cx).is_empty()).then(|| self.watchdog.clone());
        PanelSection::new("studio-session")
            .child(facts)
            .children(watchdog)
            .children(start_failure)
            .children(camera_notice)
            .children(runtime_alert)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_core_tone_has_a_dot_and_a_plain_value_none() {
        assert_eq!(fact_tone("live"), Some(StatusTone::Live));
        assert_eq!(fact_tone("good"), Some(StatusTone::Good));
        assert_eq!(fact_tone("warn"), Some(StatusTone::Warn));
        assert_eq!(fact_tone("error"), Some(StatusTone::Error));
        assert_eq!(fact_tone("neutral"), Some(StatusTone::Neutral));
        assert_eq!(fact_tone(""), None);
    }

    #[test]
    fn the_sidekick_clock_runs_only_on_air_with_the_studio_shown() {
        assert!(sidekick_tick_runs(true, true));
        // A recording alone has no Sidekick row.
        assert!(!sidekick_tick_runs(false, true));
        // Another page is on screen.
        assert!(!sidekick_tick_runs(true, false));
        assert!(!sidekick_tick_runs(false, false));
    }

    #[test]
    fn the_session_rows_keep_electron_s_icons() {
        assert_eq!(row_icon("livestream"), Some(IconName::Broadcast));
        assert_eq!(row_icon("destinations"), Some(IconName::Broadcast));
        assert_eq!(row_icon("output"), Some(IconName::FrameCorners));
        assert_eq!(row_icon("stream"), Some(IconName::WarningCircle));
        assert_eq!(row_icon("guests"), Some(IconName::UserCircle));
        assert_eq!(row_icon("destination"), None);
        // P164: `CohostSessionRow`'s BuddyPageIcon.
        assert_eq!(row_icon("sidekick"), Some(IconName::UserSound));
    }
}
