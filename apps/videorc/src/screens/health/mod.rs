//! Health projects app-core's verdict, checks and metric groups. Reads are
//! bounded and refresh on entry/session changes (the compositor's frame
//! pipeline also every few seconds while shown); telemetry stays core-owned.
mod actions;
mod render;

use crate::app::{
    camera::{Camera, VIRTUAL_CAMERA_CHANGED},
    permissions::Permissions,
};
use crate::screens::linux_setup;
use gpui::{Context, Task};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashSet},
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};
use videorc_app_core::client::methods::{
    CompositorStatusGet, SessionHealthEventsList, SessionLogsList, SessionsList,
};
use videorc_app_core::notices::SESSION_DETAIL_BUFFER_LIMIT;
use videorc_app_core::protocol::{
    CompositorFramePipelineStatus, HealthEvent, SessionDetailListParams, SessionListParams,
    SessionLogEntry, VirtualCameraStatus,
};
use videorc_app_core::studio::cloud_program_health::{self as cloud_health, ProgramHealthRow};
use videorc_app_core::studio::health_page::{
    self as h, CameraGroupInputs, Fields, PageInputs, RecordingLog,
};
use videorc_app_core::studio::linux_desktop::{
    GRAPHICS_CARD, LinuxKeyringStatus, graphics_card_copy,
};
use videorc_app_core::studio::screen_views::talk_show_room;
use videorc_app_core::{
    AppPaths, BackendClient, BackendEvent, Logger, Studio,
    crash_log::{self, CrashRecord},
};
use videorc_kit::dialog::DialogHandle;

/// How often Health asks for the compositor's frame pipeline while it shows:
/// the pace the backend's own `compositor.status` keeps at idle.
const COMPOSITOR_POLL: Duration = Duration::from_secs(2);

/// Which of several reads in flight may land: each read takes a ticket when
/// it is asked, and an answer lands only if no newer read landed first, so
/// the newest read wins whichever answer comes back first. `void` drops
/// every read still in flight (the session changed).
#[derive(Debug, Default)]
struct ReadOrder {
    asked: u64,
    shown: u64,
}

impl ReadOrder {
    /// A new read's ticket.
    fn ask(&mut self) -> u64 {
        self.asked += 1;
        self.asked
    }

    /// Whether the read with `ticket` may show its answer (it is then the
    /// one shown).
    fn land(&mut self, ticket: u64) -> bool {
        if ticket > self.shown {
            self.shown = ticket;
            true
        } else {
            false
        }
    }

    /// Every read asked so far can no longer land.
    fn void(&mut self) {
        self.shown = self.asked;
    }
}

pub struct HealthScreen {
    studio: Arc<Studio<BackendClient>>,
    runtime: tokio::runtime::Handle,
    logger: Logger,
    paths: AppPaths,
    /// The backend's folders: its support bundles are beside its database
    /// (`~/.videorc/support-bundles` on Linux).
    folders: crate::app::managed_folders::ManagedFolders,
    permissions: Arc<Permissions>,
    camera: Arc<Camera>,
    active: bool,
    reading: bool,
    read_again: bool,
    view: h::HealthPageView,
    warning_events: Vec<String>,
    connected: bool,
    recording_log: RecordingLog,
    crash: Option<CrashRecord>,
    camera_status: Option<VirtualCameraStatus>,
    camera_revision: u64,
    compositor: Option<CompositorFramePipelineStatus>,
    /// Which `compositor.status` read (`refresh`'s or the poll's) may land.
    compositor_reads: ReadOrder,
    /// Asks the compositor for its frame pipeline while the page shows
    /// (`set_active` starts and drops it).
    compositor_poll: Option<Task<()>>,
    error: Option<String>,
    show_all: bool,
    details: bool,
    groups: BTreeMap<String, bool>,
    dismissed: HashSet<String>,
    permission_pending: Option<videorc_app_core::desktop::permissions::SystemPermissionPane>,
    export_pending: bool,
    exported: Option<PathBuf>,
    /// U7: "Copied" on Copy details, for 2 s after a press.
    pub(super) risk_copied: bool,
    removing: bool,
    confirm: DialogHandle,
    confirm_graphics_card: DialogHandle,
    trying_graphics_card: bool,
    /// Plan 257 / P1489: Linux desktop diagnostics + keyring probe.
    linux_keyring: Option<LinuxKeyringStatus>,
    linux_desktop: Option<Value>,
    /// P070: Cloud room program-health while a room is open (`None` when closed).
    cloud_room: Option<Vec<ProgramHealthRow>>,
}

impl HealthScreen {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        studio: Arc<Studio<BackendClient>>,
        runtime: tokio::runtime::Handle,
        logger: Logger,
        paths: AppPaths,
        folders: crate::app::managed_folders::ManagedFolders,
        permissions: Arc<Permissions>,
        camera: Arc<Camera>,
        cx: &mut Context<Self>,
    ) -> Self {
        let recording_log = RecordingLog::default();
        let view = page_view(
            &studio,
            &recording_log,
            &logger,
            None,
            None,
            None,
            false,
            None,
            None,
            false,
        );
        let mut snapshots = studio.watch();
        let mut telemetry = studio.telemetry();
        let mut cloud = studio.cloud();
        let mut events = studio.backend().subscribe();
        let check_logger = logger.clone();
        cx.spawn(async move |entity, cx| {
            let mut identity = None;
            let mut log_identity = None;
            let mut check_log = h::HealthCheckLog::default();
            let mut checked_stats = 0;
            loop {
                let event = tokio::select! {
                    changed = snapshots.changed() => { if changed.is_err() { break; } None },
                    changed = telemetry.changed() => { if changed.is_err() { break; } None },
                    changed = cloud.changed() => { if changed.is_err() { break; } None },
                    event = events.recv() => match event { Ok(event) => Some(event), Err(tokio::sync::broadcast::error::RecvError::Closed) => break, Err(tokio::sync::broadcast::error::RecvError::Lagged(skipped)) => Some(BackendEvent::ClientLagged { skipped }) },
                };
                // Health receives diagnostics.stats through the Studio telemetry
                // watch. Only events read directly below also wake this loop.
                if let Some(event) = &event
                    && !matches!(event, BackendEvent::HealthEvent(_))
                    && !crate::app::backend_events::wants(event, &[VIRTUAL_CAMERA_CHANGED, "session.log"])
                {
                    continue;
                }
                // Every backend event lands here (~70 a second with a live
                // preview): read only what the log bookkeeping needs, not a
                // clone of the whole snapshot; the page itself rebuilds only
                // while it shows (`set_active` reads it afresh).
                let mut check_lines = Vec::new();
                let (generation, session_id, phase) = {
                    let snapshot = snapshots.borrow_and_update();
                    let current = telemetry.borrow_and_update();
                    // #2786: the checks are judged once per new stats, page
                    // shown or not, and a check turning amber or red goes to
                    // the app log with its numbers: a blip lasts one stats
                    // tick and otherwise leaves no trace.
                    if current.diagnostics_revision() != checked_stats {
                        checked_stats = current.diagnostics_revision();
                        let now = Instant::now();
                        let capture_sources = sources_in_use(&snapshot.settings.capture_doc);
                        let checks = h::page_checks(
                            &current,
                            Fields::of(Some(&capture_sources)),
                            cfg!(target_os = "macos"),
                            h::current_platform(),
                            now,
                        );
                        check_lines = check_log.observe(&checks, Fields::of(current.diagnostics.as_ref()), now);
                    }
                    (snapshot.connection_generation, snapshot.session.status.session_id.clone(), snapshot.session.phase)
                };
                // Written after the watch borrows are released.
                for line in check_lines {
                    check_logger.info(line);
                }
                cloud.borrow_and_update();
                let next = (generation, session_id.clone(), phase);
                let next_log = (generation, session_id.clone());
                let log_changed = log_identity.as_ref() != Some(&next_log);
                log_identity = Some(next_log);
                let changed = identity.as_ref() != Some(&next);
                identity = Some(next);
                if entity.update(cx, |this, cx| {
                    if this.active {
                        this.read_cloud_room();
                    }
                    if log_changed {
                        this.recording_log = RecordingLog {
                            session_id: session_id.clone(),
                            current: session_id.is_some(),
                            ..Default::default()
                        };
                        this.camera_status = None;
                        this.compositor = None;
                        this.compositor_reads.void();
                        this.camera_revision = this.camera_revision.wrapping_add(1);
                    }
                    let mut reread = changed;
                    match event {
                        Some(BackendEvent::Untyped { event, payload }) if event == VIRTUAL_CAMERA_CHANGED => {
                            this.camera_revision = this.camera_revision.wrapping_add(1);
                            this.camera_status = serde_json::from_value(payload).ok();
                        }
                        Some(BackendEvent::Untyped { event, payload }) if event == "session.log" => {
                            if let Ok(entry) = serde_json::from_value::<SessionLogEntry>(payload) {
                                if this.recording_log.session_id.as_ref() == Some(&entry.session_id)
                                    && !this.recording_log.entries.iter().any(|old| old.id == entry.id)
                                {
                                    this.recording_log.log_count = this.recording_log.log_count.saturating_add(1);
                                    this.recording_log.entries.push(entry);
                                    trim_log(&mut this.recording_log.entries);
                                } else if this.recording_log.session_id.is_none()
                                    && session_id.is_none() {
                                    // The last recording may still be finalizing
                                    // while its first log read is in flight.
                                    reread = true;
                                }
                            }
                        }
                        // P082: a watchdog alert of the log's session joins
                        // the Alerts group as it opens or clears.
                        Some(BackendEvent::HealthEvent(event)) => {
                            if event.code.starts_with("watchdog-")
                                && event.session_id.is_some()
                                && event.session_id == this.recording_log.session_id
                            {
                                this.recording_log.health_events.push(*event);
                                trim_health_events(&mut this.recording_log.health_events);
                            }
                        }
                        Some(BackendEvent::EventsLagged(_) | BackendEvent::ClientLagged { .. }) => reread = true,
                        _ => {}
                    }
                    if this.active {
                        if reread { this.refresh(cx); }
                        this.rebuild(cx);
                    }
                }).is_err() { break; }
            }
        }).detach();
        Self {
            studio,
            runtime,
            logger,
            paths,
            folders,
            permissions,
            camera,
            active: false,
            reading: false,
            read_again: false,
            view,
            warning_events: Vec::new(),
            connected: false,
            recording_log,
            crash: None,
            camera_status: None,
            camera_revision: 0,
            compositor: None,
            compositor_reads: ReadOrder::default(),
            compositor_poll: None,
            error: None,
            show_all: false,
            details: false,
            groups: BTreeMap::new(),
            dismissed: HashSet::new(),
            permission_pending: None,
            export_pending: false,
            exported: None,
            risk_copied: false,
            removing: false,
            confirm: DialogHandle::new(false),
            confirm_graphics_card: DialogHandle::new(false),
            trying_graphics_card: false,
            linux_keyring: None,
            linux_desktop: None,
            cloud_room: None,
        }
    }
    /// The Videorc Cloud rows, from the Studio's cloud state now.
    fn read_cloud_room(&mut self) {
        self.cloud_room = self
            .studio
            .cloud_now()
            .status
            .as_ref()
            .and_then(|status| cloud_health::ProgramHealthInput::from_cloud(status, None))
            .map(|input| cloud_health::program_health_rows(&input));
    }

    pub fn set_active(&mut self, active: bool, cx: &mut Context<Self>) {
        self.active = active;
        if active {
            self.read_cloud_room();
            self.permissions.recheck();
            // B11: a recorder that read as missing is asked again here.
            let studio = self.studio.clone();
            self.runtime
                .spawn(async move { studio.recheck_ffmpeg_if_unavailable().await });
            self.refresh(cx);
            self.rebuild(cx);
            self.start_compositor_poll(cx);
        } else {
            // Dropping the task stops the questions.
            self.compositor_poll = None;
        }
    }

    /// The compositor's frame pipeline (Videorc Camera's pushed and repeated
    /// frames, its slowest fit), kept current while the page shows. The
    /// app's socket doesn't hear `compositor.status` (main.rs
    /// `backend_events` leaves it out: one every 2 s, ~2.3 KB each, to every
    /// page), so `refresh` reads it once on entry and this asks again
    /// every [`COMPOSITOR_POLL`] while the backend is there. Redraws only
    /// when the counters change.
    fn start_compositor_poll(&mut self, cx: &mut Context<Self>) {
        if self.compositor_poll.is_some() {
            return;
        }
        let client = self.studio.backend().clone();
        let runtime = self.runtime.clone();
        self.compositor_poll = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(COMPOSITOR_POLL).await;
                let Ok(asked) = this.update(cx, |this, _| {
                    this.studio
                        .is_connected()
                        .then(|| this.compositor_reads.ask())
                }) else {
                    break;
                };
                let Some(ticket) = asked else {
                    continue;
                };
                let call = client.clone();
                let Ok(Ok(status)) = runtime
                    .spawn(async move { call.call::<CompositorStatusGet>(&()).await })
                    .await
                else {
                    continue;
                };
                let alive = this.update(cx, |this, cx| {
                    // A newer read (or a session change) landed meanwhile:
                    // its answer stands.
                    if !this.compositor_reads.land(ticket) {
                        return;
                    }
                    let pipeline = Some(status.frame_pipeline);
                    if this.compositor != pipeline {
                        this.compositor = pipeline;
                        if this.active {
                            this.rebuild(cx);
                        }
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        }));
    }
    fn rebuild(&mut self, cx: &mut Context<Self>) {
        let next = page_view(
            &self.studio,
            &self.recording_log,
            &self.logger,
            self.crash.as_ref(),
            self.camera_status.as_ref(),
            self.compositor.as_ref(),
            self.removing,
            self.linux_keyring.as_ref(),
            self.linux_desktop.as_ref(),
            self.trying_graphics_card,
        );
        let warning_events: Vec<_> = self
            .studio
            .snapshot()
            .health
            .events
            .iter()
            .filter(|event| event.permission_pane.is_some())
            .map(|event| event.id.clone())
            .collect();
        let connected = self.studio.is_connected();
        if next != self.view || warning_events != self.warning_events || connected != self.connected
        {
            self.warning_events = warning_events;
            self.connected = connected;
            self.view = next;
            cx.notify();
        }
    }
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.reading {
            self.read_again = true;
            return;
        }
        if !self.studio.is_connected() {
            cx.notify();
            return;
        }
        self.reading = true;
        self.read_again = false;
        self.recording_log.loading = true;
        self.rebuild(cx);
        let camera_revision = self.camera_revision;
        let compositor_ticket = self.compositor_reads.ask();
        let snapshot = self.studio.snapshot();
        let generation = snapshot.connection_generation;
        let wanted = snapshot.session.status.session_id;
        let requested_session = wanted.clone();
        let client = self.studio.backend().clone();
        let crash_path = self.paths.backend_crash_log_file();
        let job = self.runtime.spawn(async move {
            let linux_client = client.clone();
            let (sessions, camera, compositor, linux_desktop) = tokio::join!(
                client.call::<SessionsList>(&SessionListParams {
                    cursor: None,
                    limit: 50
                }),
                client.request("virtualCamera.status", json!({})),
                client.call::<CompositorStatusGet>(&()),
                async move {
                    if cfg!(target_os = "linux") {
                        linux_client
                            .request("diagnostics.linuxDesktop", Value::Null)
                            .await
                            .ok()
                    } else {
                        None
                    }
                }
            );
            let linux_keyring = if cfg!(target_os = "linux") {
                tokio::task::spawn_blocking(linux_setup::probe_keyring_status)
                    .await
                    .ok()
                    .flatten()
            } else {
                None
            };
            let mut log = RecordingLog::default();
            match sessions {
                Ok(page) => {
                    let selected = page
                        .items
                        .iter()
                        .find(|s| Some(&s.id) == wanted.as_ref())
                        .or_else(|| page.items.first());
                    // An active session may not be in the newest page; never
                    // substitute an older recording's log for that session.
                    let id = wanted.clone().or_else(|| selected.map(|s| s.id.clone()));
                    if let Some(id) = id {
                        let matching = selected.filter(|s| s.id == id);
                        log.current = wanted.as_ref() == Some(&id);
                        log.session_id = Some(id.clone());
                        log.title = matching.map(|s| s.title.clone());
                        log.log_count = matching.map_or(0, |s| s.session_log_count);
                        // P082: the session's health events, for the Alerts
                        // group (`sessions.healthEvents.list`, as the
                        // Library's details read them); a failed read
                        // leaves the group out.
                        let logs_params = SessionDetailListParams {
                            session_id: id.clone(),
                            cursor: None,
                            limit: h::RECORDING_LOG_LIMIT,
                        };
                        let health_params = SessionDetailListParams {
                            session_id: id,
                            cursor: None,
                            limit: SESSION_DETAIL_BUFFER_LIMIT,
                        };
                        let (logs, health) = tokio::join!(
                            client.call::<SessionLogsList>(&logs_params),
                            client.call::<SessionHealthEventsList>(&health_params)
                        );
                        if let Ok(page) = health {
                            log.health_events = page.events;
                        }
                        match logs {
                            // The backend selects the newest 120 DESC, then
                            // reverses that page for display. Its cursor is for
                            // older entries; do not walk it for the live tail.
                            Ok(page) => log.entries = page.entries,
                            Err(_) => log.failed = true,
                        }
                    }
                }
                Err(_) => log.failed = true,
            }
            let crash = tokio::task::spawn_blocking(move || {
                crash_log::read_crash_log(&crash_path).into_iter().next()
            })
            .await
            .ok()
            .flatten();
            (
                log,
                camera
                    .ok()
                    .and_then(|v| serde_json::from_value::<VirtualCameraStatus>(v).ok()),
                compositor.ok().map(|v| v.frame_pipeline),
                crash,
                linux_keyring,
                linux_desktop,
            )
        });
        cx.spawn(async move |entity, cx| {
            let result = job.await;
            let _ = entity.update(cx, |this, cx| {
                this.reading = false;
                if this.studio.snapshot().connection_generation == generation
                    && this.studio.snapshot().session.status.session_id == requested_session
                {
                    if let Ok((mut log, camera, compositor, crash, linux_keyring, linux_desktop)) =
                        result
                    {
                        if log.session_id == this.recording_log.session_id {
                            log.log_count = log.log_count.max(this.recording_log.log_count);
                            // Pushed lines may arrive after the snapshot was
                            // read. Keep them, deduplicate and bound the tail.
                            log.entries
                                .extend(this.recording_log.entries.iter().cloned());
                            trim_log(&mut log.entries);
                            log.health_events
                                .extend(this.recording_log.health_events.iter().cloned());
                            trim_health_events(&mut log.health_events);
                        }
                        this.recording_log = log;
                        if this.camera_revision == camera_revision {
                            this.camera_status = camera;
                        }
                        if this.compositor_reads.land(compositor_ticket) {
                            this.compositor = compositor;
                        }
                        this.crash = crash;
                        this.linux_keyring = linux_keyring;
                        this.linux_desktop = linux_desktop;
                    } else {
                        this.recording_log.loading = false;
                        this.recording_log.failed = true;
                    }
                } else {
                    this.read_again = true;
                }
                this.rebuild(cx);
                if this.read_again && this.active {
                    this.refresh(cx);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

#[cfg(debug_assertions)]
impl HealthScreen {
    /// `health-alerts-parity-seed` (P082): fake `watchdog-*` health events
    /// for the log's session (`smoke-alerts-session` when there is none), as
    /// `sessions.healthEvents.list` would answer them. `{events: [{code,
    /// message, createdAt}], title?}`; `{clear: true}` empties them. Answers
    /// the Alerts group as the page shows it.
    pub fn smoke_seed_alerts(
        &mut self,
        params: &serde_json::Map<String, Value>,
        cx: &mut Context<Self>,
    ) -> Result<Value, String> {
        if params.get("clear") == Some(&Value::Bool(true)) {
            self.recording_log.health_events.clear();
        }
        if let Some(events) = params.get("events") {
            let events = events
                .as_array()
                .ok_or("health-alerts-parity-seed: events must be an array.")?;
            let session_id = self
                .recording_log
                .session_id
                .get_or_insert_with(|| "smoke-alerts-session".to_string())
                .clone();
            for (index, event) in events.iter().enumerate() {
                let text = |key: &str| {
                    event
                        .get(key)
                        .and_then(Value::as_str)
                        .map(str::to_string)
                        .ok_or(format!(
                            "health-alerts-parity-seed: events[{index}].{key} must be a string."
                        ))
                };
                self.recording_log.health_events.push(HealthEvent {
                    id: format!("smoke-alert-{index}-{}", text("createdAt")?),
                    session_id: Some(session_id.clone()),
                    level: videorc_app_core::protocol::HealthLevel::Warn,
                    code: text("code")?,
                    message: text("message")?,
                    permission_pane: None,
                    created_at: text("createdAt")?,
                });
            }
            trim_health_events(&mut self.recording_log.health_events);
        }
        if let Some(title) = params.get("title").and_then(Value::as_str) {
            self.recording_log.title = Some(title.to_string());
        }
        self.rebuild(cx);
        cx.notify();
        let group = self.view.groups.iter().find(|group| group.id == "alerts");
        Ok(json!({
            "sessionId": self.recording_log.session_id,
            "alerts": group.map(|group| json!({
                "title": group.title,
                "meta": group.meta,
                "rows": group.history.iter().map(|(title, span)| json!({
                    "title": title,
                    "span": span,
                })).collect::<Vec<_>>(),
            })),
        }))
    }
}

#[allow(
    clippy::too_many_arguments,
    reason = "Explicit screen assembly inputs keep independent view state and callbacks visible"
)]
fn page_view(
    studio: &Studio<BackendClient>,
    log: &RecordingLog,
    logger: &Logger,
    crash: Option<&CrashRecord>,
    camera: Option<&VirtualCameraStatus>,
    compositor: Option<&CompositorFramePipelineStatus>,
    removing: bool,
    linux_keyring: Option<&LinuxKeyringStatus>,
    linux_desktop: Option<&Value>,
    trying_graphics_card: bool,
) -> h::HealthPageView {
    let snapshot = studio.snapshot();
    let telemetry = studio.telemetry_now();
    let capture_sources = sources_in_use(&snapshot.settings.capture_doc);
    h::health_page(&PageInputs {
        telemetry: &telemetry,
        summary: &snapshot.health,
        capture_sources: Fields::of(Some(&capture_sources)),
        native_preview_surface_enabled: cfg!(target_os = "macos"),
        platform: h::current_platform(),
        // B11: a packaged build never shows the development hint.
        development: cfg!(debug_assertions),
        pipeline: snapshot.session.status.pipeline.as_ref(),
        device_warnings: &snapshot.sources.devices.warnings,
        recording_log: log,
        app_log: &logger.recent(),
        crash,
        record_latency: &snapshot.record_latency,
        camera: CameraGroupInputs {
            status: camera,
            pipeline: compositor,
            connected: studio.is_connected(),
            removing,
        },
        linux_keyring,
        linux_desktop,
        session_runs: snapshot.session.is_session_active()
            || talk_show_room(studio.cloud_now().status.as_ref()).open,
        trying_graphics_card,
        now: Instant::now(),
    })
}

/// The capture config's sources, a screen its scene hides as Off.
fn sources_in_use(capture: &Value) -> Value {
    videorc_app_core::scenes::v2::sources_in_use(&capture["sources"], &capture["layout"])
}

/// A session's health events in (created_at, id) order, each once, the
/// newest [`SESSION_DETAIL_BUFFER_LIMIT`] kept (`capSessionDetailBuffer`).
fn trim_health_events(events: &mut Vec<HealthEvent>) {
    events.sort_by(|a, b| (&a.created_at, &a.id).cmp(&(&b.created_at, &b.id)));
    events.dedup_by(|a, b| a.id == b.id);
    let discard = events.len().saturating_sub(SESSION_DETAIL_BUFFER_LIMIT);
    events.drain(..discard);
}

/// Match the database's (created_at, id) ordering and retain only the tail.
fn trim_log(entries: &mut Vec<SessionLogEntry>) {
    entries.sort_by(|a, b| (&a.created_at, &a.id).cmp(&(&b.created_at, &b.id)));
    entries.dedup_by(|a, b| a.id == b.id);
    let discard = entries.len().saturating_sub(h::RECORDING_LOG_LIMIT);
    entries.drain(..discard);
}

#[cfg(test)]
mod read_order_tests {
    use super::ReadOrder;

    /// #3079 review: an entry or lag `refresh` read that lands while an
    /// older poll is still in flight must not be overwritten by the poll's
    /// older answer, and the other way round.
    #[test]
    fn the_newest_read_wins_whichever_answer_comes_back_first() {
        let mut reads = ReadOrder::default();
        let poll = reads.ask();
        let refresh = reads.ask();
        assert!(reads.land(refresh), "the newer read shows");
        assert!(!reads.land(poll), "the older poll's answer is dropped");

        let refresh = reads.ask();
        let poll = reads.ask();
        assert!(reads.land(poll), "the newer poll shows");
        assert!(
            !reads.land(refresh),
            "the older refresh's answer is dropped"
        );
    }

    /// A session change drops every read in flight; the next one lands.
    #[test]
    fn a_session_change_drops_the_reads_in_flight() {
        let mut reads = ReadOrder::default();
        let before = reads.ask();
        reads.void();
        assert!(!reads.land(before));
        let after = reads.ask();
        assert!(reads.land(after));
    }
}
