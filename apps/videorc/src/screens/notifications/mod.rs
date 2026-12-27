//! One app-core notice store for both windows. Only Store effects and the
//! explicitly named press answers reach a toaster; legacy automatic notices
//! without a typed source remain behind the bell.
mod render;
mod routing;
mod smoke;
mod system;
mod watchdog;

use gpui::{
    Context, Entity, EventEmitter, FocusHandle, Global, KeyBinding, Window, actions, prelude::*,
};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    rc::Rc,
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use videorc_app_core::livestream::cloud_status::CloudStatus;
use videorc_app_core::notices::{
    self as n, ActionKind, Effect, Entry, Notice, NoticeAction, NoticeCommand, NoticeKind,
    NoticeLifetime, Store, Tone, sources,
};
use videorc_app_core::studio::go_live::ThumbnailRetry;
use videorc_app_core::studio::session::{SessionEffect, session_is_replay_only};
use videorc_app_core::{BackendClient, BackendEvent, BackendState, Studio};
use videorc_kit::toast::{ToastData, ToastKind, Toaster};

actions!(notifications, [ToggleNotifications]);
#[derive(Clone)]
pub struct Shared(pub Entity<Hub>);
impl Global for Shared {}
#[derive(Clone)]
pub enum Delivery {
    Store(Effect),
    Press(Notice),
    PressToast { id: String, toast: ToastData },
    Dismiss(String),
}
#[derive(Clone)]
pub enum Navigate {
    Action(NoticeAction),
    Settings(videorc_app_core::settings_page::SettingsTab),
    /// The cloud-controller entry's Turn on (plan 249 S24): this computer's
    /// camera and microphone go to the room after a takeover
    /// (`TalkShowRoomHost::enable_devices`).
    EnableRoomDevices,
    /// Open Audio (P172 / P180): the Studio with its Microphone strip
    /// focused and in view (`StudioPage::reveal_audio`), not only the page.
    StudioAudio,
    /// Open Destinations from a Videorc Cloud notification (`cloud-section-focus`,
    /// plan 260 S1.6c C5): Destinations on Setup with Videorc Cloud scrolled
    /// into view and focused.
    DestinationsCloud,
}
impl EventEmitter<Delivery> for Hub {}
impl EventEmitter<Navigate> for Hub {}

/// The backend's own events the notices read (the rest come typed). The
/// socket's include filter takes every one of them (`backend_events`): an
/// event left out there never reaches the bell.
pub const HUB_EVENTS: [&str; 11] = [
    "cloud.state",
    "stream.targets",
    "replay.saved",
    "replay.saveFailed",
    "replay.state",
    sources::platforms::YOUTUBE_THUMBNAIL_EVENT,
    sources::app::AGENTS_ACTIVITY_EVENT,
    sources::app::AGENT_CONFIRM_EVENT,
    sources::app::AGENT_CONFIRM_CLOSED_EVENT,
    videorc_app_core::library::CLEAN_CUT_STATUS_EVENT,
    videorc_app_core::studio::performance_check::COMPLETED_EVENT,
];

fn hub_reads(event: &str) -> bool {
    HUB_EVENTS.contains(&event)
}

pub struct Hub {
    store: Store,
    studio: Arc<Studio<BackendClient>>,
    runtime: tokio::runtime::Handle,
    quality: HashSet<String>,
    /// The refused start the bell already lists.
    start_refused_at: Option<std::time::Instant>,
    targets: BTreeMap<String, videorc_app_core::protocol::streaming::StreamTargetState>,
    legacy_actions: HashMap<(String, String), NoticeAction>,
    /// A saved clip's file by its entry key (`clip:<saveId>`), for the
    /// entry's Show in Explorer (`publishClipSaved`'s reveal).
    clip_paths: HashMap<String, String>,
    microphone: Option<n::MicrophoneNotice>,
    last_session: Option<String>,
    busy: HashSet<String>,
    shown: Vec<Entry>,
    watchdog: Vec<sources::watchdog::WatchdogAlert>,
    cloud_status: Option<CloudStatus>,
    cloud_cap_warned: BTreeSet<String>,
    /// A "cut is ready" entry's Review (`openCleanCut({ review: true })`),
    /// by the entry's key, while the entry is there.
    clean_cut_reviews: HashMap<String, NoticeAction>,
    /// Cut revisions announced in this window (`announcedInWindow`), in the
    /// order they were said, newest last; every write stores them merged
    /// with what was stored.
    clean_cut_announced: Vec<String>,
    /// "Videorc Cloud is on" showed in this run (`cloudAnnounceShownRef`).
    cloud_announced: bool,
    /// What the "too heavy" entry's button applies, while the entry is
    /// there (`publishOutputTooHeavy`'s `apply`).
    too_heavy: TooHeavySlot,
}

/// The bell's one "too heavy" entry. Each saying of it has its own number,
/// so a press answers only the saying it was made on (review of #3118): a
/// later notice for another output or check can offer the same preset under
/// the same key, and an earlier press must not clear it.
#[derive(Default)]
struct TooHeavySlot {
    said: u64,
    offer: Option<videorc_app_core::studio::performance_check::TooHeavyOffer>,
}

impl TooHeavySlot {
    fn say(&mut self, offer: videorc_app_core::studio::performance_check::TooHeavyOffer) {
        self.said += 1;
        self.offer = Some(offer);
    }
    fn retire(&mut self) {
        self.said += 1;
        self.offer = None;
    }
    /// What a press carries: which saying it answers, and its offer.
    fn pressed(
        &self,
    ) -> Option<(
        u64,
        videorc_app_core::studio::performance_check::TooHeavyOffer,
    )> {
        self.offer.clone().map(|offer| (self.said, offer))
    }
    /// The Studio staged a press's write. True when the entry is still the
    /// saying that press was made on: it is then done and may be cleared.
    fn answered(&mut self, said: u64) -> bool {
        let same = self.offer.is_some() && self.said == said;
        if same {
            self.offer = None;
        }
        same
    }
}

impl Hub {
    /// Plan 266 M8: the bell's entries for an agent, newest first: title,
    /// detail, tone and state; nothing else of the store.
    pub fn agent_list(&self) -> serde_json::Value {
        let mut entries: Vec<&Entry> = self.store.snapshot().iter().collect();
        entries.sort_by_key(|entry| std::cmp::Reverse(entry.updated_at));
        serde_json::Value::Array(
            entries
                .into_iter()
                .take(50)
                .map(|entry| {
                    serde_json::json!({
                        "title": entry.title,
                        "detail": entry.detail,
                        "tone": entry.tone,
                        "state": entry.state,
                    })
                })
                .collect(),
        )
    }

    pub fn new(
        studio: Arc<Studio<BackendClient>>,
        runtime: tokio::runtime::Handle,
        mut backend: tokio::sync::watch::Receiver<BackendState>,
        previous_app_crash: Option<videorc_app_core::app_crash_log::AppCrashRecord>,
        cx: &mut Context<Self>,
    ) -> Self {
        let initial_backend = backend.borrow().clone();
        let mut snapshots = studio.watch();
        let mut events = studio.backend().subscribe();
        let mut effects = studio.effects();
        let mut legacy = studio.notices();
        let mut watchdog = studio.watchdog();
        cx.spawn(async move |entity, cx| {
            loop {
                enum Incoming { Snapshot, Watchdog, Backend, Event(BackendEvent), Session(SessionEffect), Legacy(NoticeCommand), Lagged }
                let incoming = tokio::select! {
                    changed = watchdog.changed() => { if changed.is_err() { break; } watchdog.borrow_and_update(); Incoming::Watchdog },
                    changed = snapshots.changed() => { if changed.is_err() { break; } snapshots.borrow_and_update(); Incoming::Snapshot },
                    changed = backend.changed() => { if changed.is_err() { break; } Incoming::Backend },
                    next = events.recv() => match next { Ok(e) => Incoming::Event(e), Err(tokio::sync::broadcast::error::RecvError::Closed) => break, Err(_) => Incoming::Lagged },
                    next = effects.recv() => match next { Ok(e) => Incoming::Session(e), Err(tokio::sync::broadcast::error::RecvError::Closed) => break, Err(_) => Incoming::Lagged },
                    next = legacy.recv() => match next { Ok(e) => Incoming::Legacy(e), Err(tokio::sync::broadcast::error::RecvError::Closed) => break, Err(_) => Incoming::Lagged },
                };
                if let Incoming::Event(event) = &incoming {
                    let relevant = match event {
                        BackendEvent::HealthEvent(_) | BackendEvent::RecordingFinalization(_) | BackendEvent::EventsLagged(_) | BackendEvent::ClientLagged {..} => true,
                        BackendEvent::Untyped {event, ..} => hub_reads(event),
                        _ => false,
                    };
                    if !relevant { continue; }
                }
                let state = backend.borrow().clone();
                if matches!(&incoming, Incoming::Backend) { backend.borrow_and_update(); }
                if entity.update(cx, |this, cx| {
                    this.refresh();
                    match incoming {
                        Incoming::Snapshot => {},
                        Incoming::Watchdog => this.sync_watchdog(),
                        Incoming::Backend => this.backend(state),
                        Incoming::Event(event) => this.event(event, cx),
                        Incoming::Session(effect) => this.session(effect),
                        Incoming::Legacy(notice) => this.legacy(notice, cx),
                        Incoming::Lagged => this.store.publish(sources::app::backend_error(), now()),
                    }
                    this.announce_cloud();
                    this.flush(cx);
                }).is_err() { break; }
            }
        }).detach();
        let mut this = Self {
            store: Store::new(now(), n::LAUNCH_QUIET_MS),
            studio,
            runtime,
            quality: HashSet::new(),
            start_refused_at: None,
            targets: BTreeMap::new(),
            legacy_actions: HashMap::new(),
            clip_paths: HashMap::new(),
            microphone: None,
            last_session: None,
            busy: HashSet::new(),
            shown: Vec::new(),
            watchdog: Vec::new(),
            cloud_status: None,
            cloud_cap_warned: BTreeSet::new(),
            clean_cut_reviews: HashMap::new(),
            clean_cut_announced: Vec::new(),
            cloud_announced: false,
            too_heavy: TooHeavySlot::default(),
        };
        this.backend(initial_backend);
        this.refresh();
        this.sync_watchdog();
        if let Some(failure) = this.studio.snapshot().session.notice {
            this.store
                .publish(sources::health::recording_failure(&failure), now());
        }
        if let Some(crash) = previous_app_crash {
            this.store
                .publish(sources::app::app_crashed_previously(&crash), now());
        }
        this.store.take_effects(); // Launch state is bell-only.
        this.shown = this.store.snapshot().to_vec();
        this
    }
    /// Plan 222 U1 (`use-studio.tsx`' announce effect): "Videorc Cloud is
    /// on" once the cloud status says it is due, never during a session,
    /// once in this run; the backend is told it showed.
    fn announce_cloud(&mut self) {
        if self.cloud_announced {
            return;
        }
        let due = |status: Option<&CloudStatus>| status.and_then(|s| s.announce) == Some(true);
        let due = due(self.cloud_status.as_ref())
            || self.studio.with_cloud(|cloud| due(cloud.status.as_ref()));
        if !due || self.studio.snapshot().session.is_session_active() {
            return;
        }
        self.cloud_announced = true;
        self.store.publish(sources::cloud::cloud_announce(), now());
        let studio = self.studio.clone();
        self.runtime
            .spawn(async move { studio.cloud_announce_seen().await });
    }

    fn refresh(&mut self) {
        let snapshot = self.studio.snapshot();
        let status = &snapshot.session.status;
        if status.session_id.is_some() {
            self.last_session = status.session_id.clone();
        }
        let active = matches!(
            status.state,
            videorc_app_core::protocol::RecordingState::Recording
                | videorc_app_core::protocol::RecordingState::Streaming
        ) && !session_is_replay_only(status);
        self.store.set_live(active);
        if snapshot.session.microphone_notice != self.microphone {
            if let Some(notice) = &snapshot.session.microphone_notice
                && notice.phase != n::MicrophonePhase::Ended
                && let Some(input) = sources::devices::microphone_loss(notice)
            {
                self.store.publish(input, now());
            }

            // Only the typed health recovery clears a loss. A start attempt
            // also clears the legacy snapshot; that is not a recovered mic.
            self.microphone = snapshot.session.microphone_notice.clone();
        }
    }
    fn flush(&mut self, cx: &mut Context<Self>) {
        for effect in self.store.take_effects() {
            if let Effect::Cleared { key } = &effect {
                self.acknowledge(key);
            }
            cx.emit(Delivery::Store(effect));
        }
        // Forget action payloads (including Copy details) when their entry leaves.
        let keys: HashSet<_> = self
            .store
            .snapshot()
            .iter()
            .map(|e| e.key.clone())
            .collect();
        self.legacy_actions.retain(|(key, _), _| keys.contains(key));
        self.clip_paths.retain(|key, _| keys.contains(key));
        self.clean_cut_reviews.retain(|key, _| keys.contains(key));
        if self.shown != self.store.snapshot() {
            self.shown = self.store.snapshot().to_vec();
            cx.notify();
        }
    }

    #[cfg(debug_assertions)]
    pub fn smoke_emit_agent_activity(
        &mut self,
        id: String,
        notice: String,
        cx: &mut Context<Self>,
    ) {
        self.event(
            BackendEvent::Untyped {
                event: sources::app::AGENTS_ACTIVITY_EVENT.to_string(),
                payload: serde_json::json!({
                    "id": id,
                    "notice": notice,
                }),
            },
            cx,
        );
        self.flush(cx);
    }

    #[cfg(debug_assertions)]
    pub fn smoke_clear_agent_notices(&mut self, cx: &mut Context<Self>) {
        let keys: Vec<String> = self
            .store
            .snapshot()
            .iter()
            .filter(|entry| entry.key.starts_with("agent:"))
            .map(|entry| entry.key.clone())
            .collect();
        for key in keys {
            self.store.clear(&key, now());
        }
        self.flush(cx);
    }
    /// P1536: the global shortcuts' registration, behind the bell
    /// (Electron's `publishGlobalShortcutsProblem` / `resolveGlobalShortcuts`
    /// / `withdrawGlobalShortcuts`): a key another app holds, or no keys at
    /// all, is said with Open Shortcuts until a later apply takes every key.
    pub fn attach_shortcuts(
        &mut self,
        mut notices: tokio::sync::mpsc::UnboundedReceiver<
            videorc_app_core::desktop::global_shortcuts::RegistrationNotice,
        >,
        cx: &mut Context<Self>,
    ) {
        cx.spawn(async move |entity, cx| {
            while let Some(notice) = notices.recv().await {
                let gone = entity
                    .update(cx, |this, cx| {
                        use videorc_app_core::desktop::global_shortcuts::RegistrationNotice;
                        match notice {
                            RegistrationNotice::Problem { title, description } => {
                                this.store.publish(
                                    sources::app::global_shortcuts_problem(&title, &description),
                                    now(),
                                )
                            }
                            RegistrationNotice::Resolve => this.store.resolve(
                                sources::app::GLOBAL_SHORTCUTS_KEY,
                                sources::app::global_shortcuts_registered(),
                                now(),
                            ),
                            RegistrationNotice::Withdraw => {
                                this.store
                                    .withdraw(sources::app::GLOBAL_SHORTCUTS_KEY, None, now())
                            }
                        }
                        this.flush(cx);
                    })
                    .is_err();
                if gone {
                    break;
                }
            }
        })
        .detach();
    }
    pub fn attach_library(
        &mut self,
        mut notices: tokio::sync::broadcast::Receiver<videorc_app_core::library::LibraryNotice>,
        cx: &mut Context<Self>,
    ) {
        cx.spawn(async move |entity, cx| {
            loop {
                let notice = match notices.recv().await {
                    Ok(notice) => notice,
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(_) => break,
                };
                if entity
                    .update(cx, |this, cx| {
                        use videorc_app_core::library::{
                            LibraryNotice, cloud::CloudDownloadNotice,
                        };
                        let input = match notice {
                            LibraryNotice::NoiseCleanupCompleted(done) => {
                                sources::session::noise_cleanup_completed(
                                    &done.job_id,
                                    &done.output_session_id,
                                )
                            }
                            LibraryNotice::CloudDownload(CloudDownloadNotice::Saved {
                                recording_id,
                                ..
                            }) => sources::work::cloud_download_saved(&recording_id),
                            LibraryNotice::CloudDownload(CloudDownloadNotice::Failed {
                                recording_id,
                                known,
                                ..
                            }) => sources::work::cloud_download_failed(
                                &recording_id,
                                "Couldn't download the cloud recording.",
                                known.as_deref(),
                            ),
                        };
                        this.store.publish(input, now());
                        this.flush(cx);
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
    }
    /// A toast belonging to an explicit press (for example marker delete/Undo).
    /// Automatic work uses the typed notice store instead.
    /// Plan 249 S24 (`publishCloudController` / `withdrawCloudController`):
    /// while this computer's devices are held after a takeover, the entry
    /// that turns them on, naming what else stays off; `None` withdraws it.
    pub fn set_cloud_controller(&mut self, needs: Option<Vec<String>>, cx: &mut Context<Self>) {
        use videorc_app_core::notices::sources::cloud::{CLOUD_CONTROLLER_KEY, cloud_controller};
        match needs {
            Some(needs) => {
                let needs: Vec<&str> = needs.iter().map(String::as_str).collect();
                self.store.publish(cloud_controller(&needs), now());
            }
            None if self.store.has(CLOUD_CONTROLLER_KEY) => {
                self.store.withdraw(CLOUD_CONTROLLER_KEY, None, now());
            }
            None => return,
        }
        self.flush(cx);
    }

    /// Plan 266 D2: an agent's call waits for the streamer. The card is a
    /// kit toast that waits (no timer of its own: the backend closes it at
    /// its deadline with `agent.confirm.closed`); Allow runs the call, Deny
    /// or closing the card refuses it. It is the streamer's answer to a
    /// question, so it pops up whatever the quiet rule says.
    pub(super) fn ask_for_agent(&mut self, ask: sources::app::AgentAsk, cx: &mut Context<Self>) {
        use sources::app::agent_ask_copy as copy;
        let answer = {
            let studio = self.studio.clone();
            let runtime = self.runtime.clone();
            let confirm_id = ask.confirm_id.clone();
            move |allow: bool| {
                let studio = studio.clone();
                let confirm_id = confirm_id.clone();
                runtime.spawn(async move {
                    let _ = studio.answer_agent_ask(confirm_id, allow).await;
                });
            }
        };
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|elapsed| i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX))
            .unwrap_or(0);
        let deny = answer.clone();
        let close = answer.clone();
        let mut toast = ToastData::new(ToastKind::Info, ask.sentence.clone())
            .description(copy::description(ask.seconds_left(now_ms)))
            .cancel(copy::DENY, move |_, _| deny(false))
            .action(copy::ALLOW, move |_, _| answer(true));
        toast.timeout = Some(None);
        toast.on_close = Some(Rc::new(move |_, _| close(false)));
        cx.emit(Delivery::PressToast {
            id: ask.toast_id(),
            toast,
        });
    }

    pub fn press_toast(&mut self, id: String, toast: ToastData, cx: &mut Context<Self>) {
        self.pressed();
        cx.emit(Delivery::PressToast {
            id,
            toast: with_error_copy(toast),
        });
    }
    pub fn pressed(&mut self) {
        self.store.set_pressed();
    }
    fn set_open(&mut self, who: &str, open: bool, cx: &mut Context<Self>) {
        self.store.set_list_open(open, who);
        if !open {
            self.store.mark_all_read(now());
        }
        self.flush(cx);
    }
    fn clear(&mut self, key: Option<&str>, cx: &mut Context<Self>) {
        match key {
            Some(key) => self.store.clear(key, now()),
            None => self.store.clear_all(now()),
        }
        self.flush(cx);
    }
    fn read(&mut self, key: &str, cx: &mut Context<Self>) {
        self.store.mark_read(key, now());
        self.flush(cx);
    }
    fn action(&self, key: &str, id: &str) -> Option<NoticeAction> {
        if let Some(action) = self.legacy_actions.get(&(key.to_owned(), id.to_owned())) {
            return Some(action.clone());
        }
        // Clean cut's doors: Open Clean cut, and a ready cut's Review.
        if let Some(action) =
            sources::work::clean_cut_action(key, id, self.clean_cut_reviews.get(key))
        {
            return Some(action);
        }
        // A take's Play and Show in Finder (Open in Library when it has
        // no id), a cleaned copy's Play and reveal (`session_press`).
        if let Some(action) = sources::session::session_action(key, id)
            .or_else(|| sources::work::reveal_action(key, id))
        {
            return Some(action);
        }
        use videorc_app_core::nav::PageId;
        match id.strip_prefix("fix:").unwrap_or(id) {
            "open-health" => Some(NoticeAction::OpenHealth),
            "open-sources" => Some(NoticeAction::OpenPage(PageId::Sources)),
            "open-studio" | "open-audio" => Some(NoticeAction::OpenPage(PageId::Studio)),
            "open-destinations" => Some(NoticeAction::OpenPage(PageId::Live)),
            "open-output" => Some(NoticeAction::OpenPage(PageId::Recording)),
            "open-permissions" | "open-shortcuts" => None,
            "resume-system-audio" | "resume" if key == sources::devices::SYSTEM_AUDIO_ECHO_KEY => {
                Some(NoticeAction::ResumeSystemAudio)
            }
            _ => None,
        }
    }
    fn can_run(&self, key: &str, id: &str) -> bool {
        matches!(id, "open-permissions" | "open-shortcuts" | "open-settings")
            || (id == "reveal" && self.clip_paths.contains_key(key))
            || (self.too_heavy_press(key, id) && self.too_heavy.offer.is_some())
            || Self::update_press(key, id)
            || thumbnail_retry(key, id).is_some()
            || self.watchdog_job(key, id).is_some()
            || self.action(key, id).as_ref().is_some_and(Self::supported)
    }
    fn supported(action: &NoticeAction) -> bool {
        use videorc_app_core::nav::PageId;
        matches!(
            action,
            NoticeAction::RetryStart
                | NoticeAction::SignIn
                | NoticeAction::OpenSettings(_)
                | NoticeAction::OpenLibrary { .. }
                | NoticeAction::PlayRecording { .. }
                | NoticeAction::RevealSession { .. }
                | NoticeAction::Copy { .. }
                | NoticeAction::OpenHealth
                | NoticeAction::ResumeSystemAudio
                | NoticeAction::OpenUrl { .. }
                | NoticeAction::OpenCleanCut { .. }
                | NoticeAction::ReviewCleanCut(_)
                | NoticeAction::OpenPage(
                    PageId::Studio
                        | PageId::Live
                        | PageId::Library
                        | PageId::Sources
                        | PageId::Recording
                        | PageId::Settings
                        | PageId::Diagnostics
                )
        )
    }
    fn run(&mut self, key: &str, id: &str, cx: &mut Context<Self>) -> Option<ActionKind> {
        if self.busy.contains(key) {
            return None;
        }
        if !self.can_run(key, id) {
            return None;
        }
        let kind = self.store.run_action(key, id, now())?.kind;
        match id {
            "reveal" if self.clip_paths.contains_key(key) => {
                if let Some(path) = self.clip_paths.get(key) {
                    cx.reveal_path(std::path::Path::new(path));
                }
            }
            _ if self.too_heavy_press(key, id) => self.use_lighter_preset(key, cx),
            _ if Self::update_press(key, id) => Self::try_update_again(cx),
            _ if thumbnail_retry(key, id).is_some() => {
                if let Some(retry) = thumbnail_retry(key, id) {
                    self.retry_thumbnail(key, retry, cx);
                }
            }
            "open-permissions" => cx.emit(Navigate::Settings(
                videorc_app_core::settings_page::SettingsTab::Permissions,
            )),
            "open-shortcuts" => cx.emit(Navigate::Settings(
                videorc_app_core::settings_page::SettingsTab::Shortcuts,
            )),
            // An agent's notice: where agents are set up (`openSettingsTab('remote')`).
            "open-settings" => cx.emit(Navigate::Settings(
                videorc_app_core::settings_page::SettingsTab::Remote,
            )),
            _ if matches!(
                videorc_app_core::notices::sources::cloud::cloud_press(key, id),
                Some(videorc_app_core::notices::sources::cloud::CloudPress::TurnOn)
            ) =>
            {
                cx.emit(Navigate::EnableRoomDevices)
            }
            _ if matches!(
                videorc_app_core::notices::sources::cloud::cloud_press(key, id),
                Some(videorc_app_core::notices::sources::cloud::CloudPress::OpenCloud)
            ) =>
            {
                cx.emit(Navigate::DestinationsCloud)
            }
            _ => {
                if let Some(job) = self.watchdog_job(key, id) {
                    self.run_watchdog(job, key, cx);
                } else if let Some(action) = self.action(key, id) {
                    if opens_studio_audio(id, &action) {
                        cx.emit(Navigate::StudioAudio);
                    } else {
                        self.perform(action, Some(key.to_owned()), cx);
                    }
                }
            }
        }
        self.flush(cx);
        Some(kind)
    }
    /// "Thumbnail not set on YouTube"'s Retry (plan 083): the upload again;
    /// one that works resolves the entry, one that doesn't says it again
    /// with the answer's words. The entry waits while the request is out.
    fn retry_thumbnail(&mut self, key: &str, retry: ThumbnailRetryPress, cx: &mut Context<Self>) {
        self.busy.insert(key.to_owned());
        cx.notify();
        let studio = self.studio.clone();
        let task = self.runtime.spawn(async move {
            studio
                .retry_youtube_thumbnail(
                    &retry.broadcast_id,
                    retry.account_id.as_deref(),
                    retry.target_id.as_deref(),
                )
                .await
        });
        let key = key.to_owned();
        cx.spawn(async move |entity, cx| {
            let outcome = task.await;
            let _ = entity.update(cx, |this, cx| {
                this.busy.remove(&key);
                match outcome {
                    Ok(ThumbnailRetry::Set) => {
                        this.store
                            .resolve(&key, sources::platforms::youtube_thumbnail_set(), now())
                    }
                    Ok(ThumbnailRetry::Failed(again)) => this.store.publish(again, now()),
                    Err(_) => {}
                }
                this.flush(cx);
                cx.notify();
            });
        })
        .detach();
    }
    /// The last update did not install (Windows and macOS, W118): its bell
    /// entry.
    #[cfg(any(target_os = "windows", target_os = "macos", test))]
    pub fn update_not_installed(
        &mut self,
        failed: &videorc_app_core::updater::rules::kept::FailedUpdate,
        cx: &mut Context<Self>,
    ) {
        self.store
            .publish(sources::app::update_not_installed(failed), now());
        self.flush(cx);
    }
    /// Its Try again: installs the update when it is downloaded and nothing
    /// records or streams; else looks for it, where About shows how far it is.
    fn try_update_again(cx: &mut Context<Self>) {
        use crate::app::updater;
        if videorc_app_core::updater::is_update_installable(
            &updater::status(cx),
            updater::capture_active(cx),
        ) {
            updater::install_update(cx);
        } else {
            updater::check(cx);
            cx.emit(Navigate::Settings(
                videorc_app_core::settings_page::SettingsTab::About,
            ));
        }
    }
    fn update_press(key: &str, id: &str) -> bool {
        sources::app::app_press(key, id) == Some(sources::app::AppPress::TryUpdateAgain)
    }
    /// The "too heavy" entry's "Use …" (`AppPress::UseLighterPreset`).
    fn too_heavy_press(&self, key: &str, id: &str) -> bool {
        sources::app::app_press(key, id) == Some(sources::app::AppPress::UseLighterPreset)
    }
    /// `publishOutputTooHeavy`'s `run`: the lighter output is chosen
    /// (`applyVideoPreset`), and nothing is left to say. The Studio judges
    /// the press where it stages the write (`use_lighter_output`: no active
    /// session, Record on, and the output and check the notice was said
    /// about still current), so the entry is cleared only once that write is
    /// staged. A press that changes nothing (Record began, a newer check, an
    /// output picked meanwhile) leaves it.
    fn use_lighter_preset(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some((said, offer)) = self.too_heavy.pressed() else {
            return;
        };
        self.busy.insert(key.to_owned());
        cx.notify();
        let studio = self.studio.clone();
        let task = self
            .runtime
            .spawn(async move { studio.use_lighter_output(&offer).await });
        let key = key.to_owned();
        cx.spawn(async move |entity, cx| {
            let staged = matches!(task.await, Ok(Ok(true)));
            let _ = entity.update(cx, |this, cx| {
                this.busy.remove(&key);
                // The entry may have been said again meanwhile, for another
                // output or check: only the saying this press answered is
                // cleared.
                if staged && this.too_heavy.answered(said) {
                    this.store.clear(&key, now());
                    this.flush(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }
    /// `performanceCheckTooHeavyToast` on `performance.check.completed`:
    /// said once per finished check, for a chosen output this computer
    /// measurably cannot hold.
    pub(super) fn output_too_heavy(&mut self, payload: serde_json::Value) {
        use videorc_app_core::studio::performance_check::{TooHeavyEntry, too_heavy_entry};
        let Ok(state) =
            serde_json::from_value::<videorc_app_core::protocol::PerformanceCheckState>(payload)
        else {
            return;
        };
        let chosen = self.studio.snapshot().settings.capture.video;
        let notice = match too_heavy_entry(&chosen, &state) {
            TooHeavyEntry::Unchanged => return,
            // A later check verified the chosen output, names nothing
            // lighter, or is stale: an earlier suggestion is superseded.
            TooHeavyEntry::Retire => {
                self.too_heavy.retire();
                self.store.clear(sources::app::OUTPUT_TOO_HEAVY_KEY, now());
                return;
            }
            TooHeavyEntry::Say(notice, offer) => {
                self.too_heavy.say(offer);
                notice
            }
        };
        self.store.publish(
            sources::app::output_too_heavy(
                &notice.title,
                &notice.description,
                &notice.action_label,
            ),
            now(),
        );
    }
    fn perform(&mut self, action: NoticeAction, key: Option<String>, cx: &mut Context<Self>) {
        match action {
            NoticeAction::RetryStart | NoticeAction::ResumeSystemAudio => {
                if let Some(key) = &key {
                    self.busy.insert(key.clone());
                    cx.notify();
                }
                let studio = self.studio.clone();
                let task = self.runtime.spawn(async move {
                    match action {
                        NoticeAction::RetryStart => {
                            studio.retry_start().await;
                        }
                        _ => studio.set_system_audio_enabled(true).await,
                    }
                });
                cx.spawn(async move |entity, cx| {
                    let _ = task.await;
                    let _ = entity.update(cx, |this, cx| {
                        if let Some(key) = key {
                            this.busy.remove(&key);
                        }
                        cx.notify();
                    });
                })
                .detach();
            }
            _ => cx.emit(Navigate::Action(action)),
        }
    }
}

pub struct Centre {
    hub: Entity<Hub>,
    who: &'static str,
    open: bool,
    ticking: bool,
    /// The bell's last drawn count/tone so closed-popover live clock updates
    /// on open watchdog entries do not redraw the whole window (plan 261 S1).
    bell_count: n::Count,
    toaster: Entity<Toaster>,
    /// Titles delivered to this window, retained only while the toaster holds the id.
    smoke_toasts: HashMap<String, String>,
    focuses: HashMap<String, FocusHandle>,
    /// The main window's watchdog system notifications (`system.rs`).
    watchdog_notices: Option<system::WatchdogNotices>,
}
impl Centre {
    pub fn new(
        hub: Entity<Hub>,
        who: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let toaster = cx.new(Toaster::new);
        let bell_count = hub.read(cx).store.count();
        cx.observe(&hub, |this, hub, cx| {
            let count = hub.read(cx).store.count();
            if this.open || this.bell_count != count {
                this.bell_count = count;
                cx.notify();
            }
        })
        .detach();
        cx.subscribe_in(&hub, window, |this, _, delivery: &Delivery, window, cx| {
            // Automatic pops have one home, even with both windows open.
            if this.who == "main" {
                this.deliver(delivery.clone(), window, cx);
            }
        })
        .detach();
        // The watchdog's system notifications have one home: the window
        // whose focus and toasts they read.
        if who == "main" {
            cx.defer_in(window, |this, window, cx| {
                this.start_watchdog_notices(window, cx)
            });
        }
        let closing = hub.clone();
        cx.on_release(move |this, cx| {
            if this.open {
                closing.update(cx, |hub, cx| hub.set_open(this.who, false, cx));
            }
        })
        .detach();
        Self {
            hub,
            who,
            open: false,
            ticking: false,
            bell_count,
            toaster,
            smoke_toasts: HashMap::new(),
            focuses: HashMap::new(),
            watchdog_notices: None,
        }
    }
    pub fn toggle(&mut self, cx: &mut Context<Self>) {
        self.set_open(!self.open, cx);
    }
    /// Whether the list is open (the accessibility tests).
    #[cfg(test)]
    pub(crate) fn is_open(&self) -> bool {
        self.open
    }
    fn set_open(&mut self, open: bool, cx: &mut Context<Self>) {
        if self.open == open {
            return;
        }
        self.open = open;
        self.hub.update(cx, |hub, cx| {
            hub.pressed();
            hub.set_open(self.who, open, cx);
        });
        self.bell_count = self.hub.read(cx).store.count();
        if open && !self.ticking {
            self.ticking = true;
            cx.spawn(async move |entity, cx| {
                loop {
                    cx.background_executor().timer(Duration::from_secs(1)).await;
                    if !entity
                        .update(cx, |this, cx| {
                            if this.open {
                                cx.notify();
                            } else {
                                this.ticking = false;
                            }
                            this.open
                        })
                        .unwrap_or(false)
                    {
                        break;
                    }
                }
            })
            .detach();
        }
        cx.notify();
    }
    pub fn toasts(&self) -> Entity<Toaster> {
        self.toaster.clone()
    }
    fn act(&mut self, key: &str, id: &str, cx: &mut Context<Self>) {
        if self.hub.update(cx, |hub, cx| hub.run(key, id, cx)) == Some(ActionKind::Door) {
            self.set_open(false, cx);
        }
    }
    fn deliver(&mut self, delivery: Delivery, window: &mut Window, cx: &mut Context<Self>) {
        match delivery {
            Delivery::Store(Effect::Show {
                entry, duration_ms, ..
            }) => self.popup(entry, duration_ms, window, cx),
            Delivery::Store(Effect::Recovered { entry }) => {
                if self.toaster.read(cx).contains(&entry.key.clone().into()) {
                    self.popup(entry, 8_000, window, cx);
                }
            }
            Delivery::Store(Effect::Dismiss { key }) | Delivery::Dismiss(key) => self
                .toaster
                .update(cx, |toaster, cx| toaster.dismiss(&key.into(), window, cx)),
            Delivery::PressToast { id, toast } => self.show_toast(id, toast, window, cx),
            Delivery::Press(notice) => {
                let id = notice
                    .id
                    .clone()
                    .unwrap_or_else(|| format!("press:{}", notice.title));
                let mut data = ToastData::new(
                    match notice.kind {
                        NoticeKind::Error => ToastKind::Error,
                        NoticeKind::Warning => ToastKind::Warning,
                        NoticeKind::Success => ToastKind::Success,
                        NoticeKind::Info => ToastKind::Info,
                        _ => ToastKind::Plain,
                    },
                    notice.title,
                );
                data.description = notice.description.map(Into::into);
                data.timeout = Some(match notice.lifetime {
                    NoticeLifetime::For(duration) => Some(duration),
                    NoticeLifetime::UntilClosed => None,
                });
                if let Some(button) = notice.action.filter(|b| Hub::supported(&b.action)) {
                    let hub = self.hub.clone();
                    data = data.action(button.label, move |_, cx| {
                        hub.update(cx, |hub, cx| hub.perform(button.action.clone(), None, cx))
                    });
                }
                // Sonner's cancel slot, drawn before the action: app-core's
                // `ToastRequest` puts Copy there beside a toast's own action.
                if let Some(button) = notice.cancel.filter(|b| Hub::supported(&b.action)) {
                    let hub = self.hub.clone();
                    data = data.cancel(button.label, move |_, cx| {
                        hub.update(cx, |hub, cx| hub.perform(button.action.clone(), None, cx))
                    });
                }
                if notice.on_close == Some(n::NoticeClose::DismissStartFailure) {
                    let studio = self.hub.read(cx).studio.clone();
                    data.on_close = Some(Rc::new(move |_, _| studio.dismiss_start_failure()));
                }
                self.show_toast(id, data, window, cx);
            }
            _ => {}
        }
    }
    fn popup(
        &mut self,
        entry: Entry,
        duration_ms: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut data = ToastData::new(
            match entry.tone {
                Tone::Urgent => ToastKind::Error,
                Tone::Warning => ToastKind::Warning,
                Tone::News => ToastKind::Info,
                Tone::Done => ToastKind::Success,
            },
            entry.title,
        );
        data.description = entry.detail.map(Into::into);
        data.timeout = Some(Some(Duration::from_millis(duration_ms)));
        let hub = self.hub.clone();
        let key = entry.key.clone();
        data.on_close = Some(Rc::new(move |_, cx| {
            hub.update(cx, |hub, cx| hub.read(&key, cx))
        }));
        if let Some(action) = entry
            .actions
            .first()
            .filter(|a| self.hub.read(cx).can_run(&entry.key, &a.id))
        {
            let hub = self.hub.clone();
            let key = entry.key.clone();
            let id = action.id.clone();
            data = data.action(action.label.clone(), move |_, cx| {
                hub.update(cx, |hub, cx| {
                    hub.run(&key, &id, cx);
                });
            });
        }
        self.show_toast(entry.key, data, window, cx);
    }
}
pub fn install_keys(cx: &mut gpui::App) {
    cx.bind_keys([KeyBinding::new(
        secondary!("shift-b"),
        ToggleNotifications,
        Some("!Dialog && !Menu && !SelectContent"),
    )]);
}
/// `toast.error`'s Copy (`lib/toast.ts`, as `ToastRequest::finish` ports it):
/// an error toast a press raises offers its words on the clipboard, and
/// clicking it closes the toast. The duration is settled first, so Copy
/// alone never keeps an error up. Beside the toast's own action (Retry) Copy
/// takes the cancel slot, drawn before the action; with both taken there is
/// no Copy.
fn with_error_copy(mut toast: ToastData) -> ToastData {
    if toast.kind != ToastKind::Error || (toast.action.is_some() && toast.cancel.is_some()) {
        return toast;
    }
    let text = n::error_copy_text(&toast.title, toast.description.as_deref(), &[]);
    if text.is_empty() {
        return toast;
    }
    let copy = move |_: &mut gpui::Window, cx: &mut gpui::App| {
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(text.clone()))
    };
    if toast.action.is_some() {
        return toast.cancel(n::copy::COPY_ERROR, copy);
    }
    if toast.timeout.is_none() {
        toast.timeout = Some(Some(if toast.description.is_some() {
            n::WITH_DESCRIPTION
        } else {
            n::ONE_LINE
        }));
    }
    toast.action(n::copy::COPY_ERROR, copy)
}
fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}
/// A thumbnail entry's Retry press (`PlatformPress::RetryThumbnail`).
struct ThumbnailRetryPress {
    broadcast_id: String,
    account_id: Option<String>,
    target_id: Option<String>,
}

fn thumbnail_retry(key: &str, id: &str) -> Option<ThumbnailRetryPress> {
    match sources::platforms::platform_press(key, id)? {
        sources::platforms::PlatformPress::RetryThumbnail {
            broadcast_id,
            account_id,
            target_id,
        } => Some(ThumbnailRetryPress {
            broadcast_id,
            account_id,
            target_id,
        }),
        _ => None,
    }
}

/// The bell's Open Audio (a device, health or watchdog `fix:` press) goes to
/// the Microphone strip, not only the Studio (`use-section-focus.ts`).
fn opens_studio_audio(id: &str, action: &NoticeAction) -> bool {
    id.strip_prefix("fix:").unwrap_or(id) == "open-audio"
        && matches!(
            action,
            NoticeAction::OpenPage(videorc_app_core::nav::PageId::Studio)
        )
}

#[cfg(test)]
mod long_text_tests;
#[cfg(test)]
mod tests {
    use super::{hub_reads, opens_studio_audio, thumbnail_retry, with_error_copy};
    use std::time::Duration;
    use videorc_app_core::nav::PageId;
    use videorc_app_core::notices::NoticeAction;
    use videorc_kit::toast::{ToastData, ToastKind};

    /// W259: a refused start said so in a toast that the next press took
    /// away, and the bell knew nothing of it.
    #[gpui::test]
    fn a_refused_start_is_one_toast_and_stays_in_the_bell(cx: &mut gpui::TestAppContext) {
        use super::{Delivery, Hub};
        use gpui::AppContext as _;
        use std::{cell::RefCell, rc::Rc};
        use videorc_app_core::StartOutcome;
        use videorc_app_core::notices::Effect;
        use videorc_app_core::studio::session::SESSION_START_FAILED_TOAST_ID as REFUSED;

        // The backend answers on threads of its own.
        cx.executor().allow_parking();
        // Refuses `session.start`, as everything else.
        let backend = crate::test_backend::Counting::start("session.start", "none");
        let hub = {
            let _entered = backend.runtime.enter();
            let handle = backend.runtime.handle().clone();
            let (studio, state) = (backend.studio.clone(), backend.state.subscribe());
            cx.new(|cx| Hub::new(studio, handle, state, None, cx))
        };
        let toasts = Rc::new(RefCell::new((0, 0)));
        let counted = toasts.clone();
        cx.update(|cx| {
            cx.subscribe(&hub, move |_, delivery: &Delivery, _| match delivery {
                Delivery::Press(notice) if notice.id.as_deref() == Some(REFUSED) => {
                    counted.borrow_mut().0 += 1;
                }
                Delivery::Store(Effect::Show { entry, .. }) if entry.key == REFUSED => {
                    counted.borrow_mut().1 += 1;
                }
                _ => {}
            })
            .detach();
        });
        cx.run_until_parked();
        for tries in 1..=2 {
            let outcome = backend
                .runtime
                .block_on(backend.studio.start_livestream(None));
            assert!(matches!(outcome, StartOutcome::Refused { .. }));
            cx.run_until_parked();
            assert_eq!(
                *toasts.borrow(),
                (tries, 0),
                "one toast a try, from the press"
            );
        }
        backend.studio.dismiss_start_failure();
        cx.run_until_parked();
        hub.read_with(cx, |hub, _| {
            let listed: Vec<_> = hub
                .store
                .snapshot()
                .iter()
                .map(|entry| entry.title.as_str())
                .filter(|title| title.starts_with("Couldn't"))
                .collect();
            assert_eq!(listed, ["Couldn't go live"]);
        });
    }

    /// Bug hunt 2026-12-19 #12: the bell hears a failed thumbnail upload,
    /// and its entry's Retry is a press the bell runs.
    #[test]
    fn a_failed_thumbnail_reaches_the_bell_with_a_retry_it_runs() {
        use videorc_app_core::notices::sources::platforms::{
            YOUTUBE_THUMBNAIL_EVENT, youtube_thumbnail_failure_of,
        };
        assert!(hub_reads(YOUTUBE_THUMBNAIL_EVENT));
        let input = youtube_thumbnail_failure_of(&serde_json::json!({
            "accountId": "acct-1",
            "broadcastId": "bc-9",
            "targetId": "youtube",
            "state": "error",
            "message": "YouTube didn't take the thumbnail.",
            "retryable": true
        }))
        .expect("a failure");
        let retry = thumbnail_retry(&input.key, &input.actions[0].id).expect("its Retry");
        assert_eq!(retry.broadcast_id, "bc-9");
        assert_eq!(retry.account_id.as_deref(), Some("acct-1"));
        assert_eq!(retry.target_id.as_deref(), Some("youtube"));
        assert!(thumbnail_retry(&input.key, "open-destinations").is_none());
    }

    fn action_label(toast: &ToastData) -> Option<&str> {
        toast.action.as_ref().map(|(label, _)| &**label)
    }

    fn cancel_label(toast: &ToastData) -> Option<&str> {
        toast.cancel.as_ref().map(|(label, _)| &**label)
    }

    /// Review of #3118: a press answers the saying it was made on. A later
    /// notice under the same key, even with the same output, check and
    /// preset, is another saying and stays.
    #[test]
    fn a_press_clears_only_the_too_heavy_notice_it_was_made_on() {
        use videorc_app_core::studio::performance_check::TooHeavyOffer;
        let offer = |width: u32, fps: u32| TooHeavyOffer {
            chosen: serde_json::from_value(serde_json::json!({
                "preset": "custom",
                "width": width,
                "height": width * 9 / 16,
                "fps": fps,
                "bitrateKbps": 30000
            }))
            .unwrap(),
            checked_at: "2026-12-16T00:00:00Z".into(),
            preset: serde_json::from_value(serde_json::json!("tutorial-720p30")).unwrap(),
        };
        let mut slot = super::TooHeavySlot::default();
        assert!(slot.pressed().is_none(), "no entry, nothing to press");

        // The press's write is staged while its entry still stands.
        slot.say(offer(3840, 30));
        let (said, carried) = slot.pressed().unwrap();
        assert_eq!(carried, offer(3840, 30));
        assert!(slot.answered(said));
        assert!(slot.pressed().is_none());
        assert!(!slot.answered(said), "answered once");

        // 4K60 was picked and a notice with the same suggestion replaced
        // the entry before the first press's write came back.
        slot.say(offer(3840, 30));
        let (first, _) = slot.pressed().unwrap();
        slot.say(offer(3840, 60));
        assert!(!slot.answered(first));
        assert_eq!(slot.pressed().unwrap().1, offer(3840, 60));
        // The same notice said again is still another saying.
        let (second, _) = slot.pressed().unwrap();
        slot.say(offer(3840, 60));
        assert!(!slot.answered(second));
        assert!(slot.pressed().is_some());

        // A check that retired the entry leaves an earlier press nothing.
        let (third, _) = slot.pressed().unwrap();
        slot.retire();
        assert!(!slot.answered(third));
        assert!(slot.pressed().is_none());
    }

    #[test]
    fn a_pressed_error_offers_copy_like_toast_error() {
        let error = with_error_copy(
            ToastData::new(ToastKind::Error, "A error toast")
                .description("What happened, in one sentence."),
        );
        assert_eq!(action_label(&error), Some("Copy"));
        // Settled before Copy: Copy alone never keeps an error up.
        assert_eq!(error.timeout, Some(Some(Duration::from_secs(8))));
        let short = with_error_copy(ToastData::new(ToastKind::Error, "It failed"));
        assert_eq!(short.timeout, Some(Some(Duration::from_secs(4))));
        let explicit = {
            let mut toast = ToastData::new(ToastKind::Error, "It failed");
            toast.timeout = Some(Some(Duration::from_millis(2_500)));
            with_error_copy(toast)
        };
        assert_eq!(action_label(&explicit), Some("Copy"));
        assert_eq!(explicit.timeout, Some(Some(Duration::from_millis(2_500))));
    }

    #[test]
    fn copy_never_replaces_an_action_or_joins_another_kind() {
        let retry = with_error_copy(
            ToastData::new(ToastKind::Error, "It failed").action("Retry", |_, _| {}),
        );
        assert_eq!(action_label(&retry), Some("Retry"));
        // Beside an own action, Copy takes the cancel slot (`lib/toast.ts`);
        // the action still keeps the toast up.
        assert_eq!(cancel_label(&retry), Some("Copy"));
        assert_eq!(retry.timeout, None);
        let full = with_error_copy(
            ToastData::new(ToastKind::Error, "It failed")
                .action("Retry", |_, _| {})
                .cancel("Later", |_, _| {}),
        );
        assert_eq!(cancel_label(&full), Some("Later"));
        let success = with_error_copy(ToastData::new(ToastKind::Success, "Saved"));
        assert_eq!(action_label(&success), None);
        assert_eq!(success.timeout, None);
    }

    #[test]
    fn open_audio_reaches_the_microphone_strip() {
        let studio = NoticeAction::OpenPage(PageId::Studio);
        assert!(opens_studio_audio("open-audio", &studio));
        assert!(opens_studio_audio("fix:open-audio", &studio));
        assert!(!opens_studio_audio("open-sources", &studio));
        assert!(!opens_studio_audio(
            "open-audio",
            &NoticeAction::OpenPage(PageId::Sources)
        ));
    }

    #[test]
    fn open_destinations_on_cloud_notice_targets_cloud_section() {
        use videorc_app_core::notices::sources::cloud::{CloudPress, cloud_press};
        assert_eq!(
            cloud_press("cloud-status", "open-destinations"),
            Some(CloudPress::OpenCloud)
        );
        assert_eq!(
            cloud_press("cloud-announce", "open-destinations"),
            Some(CloudPress::OpenCloud)
        );
        assert_eq!(cloud_press("stream-target:tw", "open-destinations"), None);
    }
}

#[cfg(test)]
mod clean_cut_door_tests {
    use super::{Hub, hub_reads};
    use videorc_app_core::notices::{CleanCutReviewAsk, NoticeAction};

    /// W185: a finished cut reaches the notices, and both of Clean cut's
    /// doors run (the shell opens Sidekick, then Clean cut or the review).
    #[test]
    fn clean_cut_status_is_read_and_its_doors_run() {
        assert!(hub_reads(videorc_app_core::library::CLEAN_CUT_STATUS_EVENT));
        assert!(Hub::supported(&NoticeAction::OpenCleanCut {
            session_id: "take-1".into()
        }));
        assert!(Hub::supported(&NoticeAction::ReviewCleanCut(Box::new(
            CleanCutReviewAsk {
                session_id: "take-1".into(),
                job_id: "job-1".into(),
                condensed: false,
            }
        ))));
    }
}
