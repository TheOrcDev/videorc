use super::*;
use videorc_app_core::protocol::{
    RecordingFinalizationState, ReplayBufferState, ReplaySaveFailedEvent, ReplaySavedEvent,
    ReplayStateEvent,
};

impl Hub {
    pub(super) fn backend(&mut self, state: BackendState) {
        use sources::app::BackendLifecycle as B;
        let state = match state {
            BackendState::Ready { .. } => B::Running,
            BackendState::Restarting { attempt, .. }
            | BackendState::Starting {
                attempt: Some(attempt),
                ..
            } => B::Restarting {
                attempt: Some(attempt),
            },
            BackendState::Failed { .. } => B::Failed,
            // B8: Windows ended the engine for a sign-out or shutdown; it
            // is not recovering, and Cancel brings it back fresh.
            BackendState::SessionEnding { .. } => B::EndedByWindows,
            _ => return,
        };
        sources::app::publish_backend_lifecycle(&mut self.store, state, now());
    }
    pub(super) fn session(&mut self, effect: SessionEffect) {
        match effect {
            SessionEffect::SessionStarted { .. } => {
                let session = self.studio.snapshot().session;
                if !session_is_replay_only(&session.status) {
                    self.store.set_pressed();
                }
            }
            SessionEffect::SessionFinished {
                session_id,
                activity,
            } => {
                sources::session::session_finished(
                    &mut self.store,
                    activity.into(),
                    session_id.as_deref(),
                    self.microphone.as_ref(),
                    now(),
                );
                self.targets.clear();
            }
            SessionEffect::RecordingFailed(notice) => self
                .store
                .publish(sources::health::recording_failure(&notice), now()),
            SessionEffect::SessionEnded => {
                let live = self.studio.snapshot().session.activity.is_live();
                sources::health::session_ended_notifications(&mut self.store, live, now());
                self.targets.clear();
            }
            _ => {}
        }
    }
    pub(super) fn event(&mut self, event: BackendEvent, cx: &mut Context<Self>) {
        match event {
            BackendEvent::HealthEvent(event) => {
                let snapshot = self.studio.snapshot();
                let status = &snapshot.session.status;
                let current = status.session_id.as_ref().or(self.last_session.as_ref());
                if event
                    .session_id
                    .as_ref()
                    .is_some_and(|id| Some(id) != current)
                {
                    return;
                }
                let state = serde_json::to_value(&status.state)
                    .ok()
                    .and_then(|s| s.as_str().map(str::to_owned));
                let running = sources::session::RunningSession {
                    session_id: current.cloned(),
                    state,
                    replay_only: session_is_replay_only(status),
                };
                let quality_key = event.session_id.as_ref().unwrap_or(&event.message);
                match sources::session::route_session_health_event(
                    &mut self.store,
                    &event,
                    self.quality.contains(quality_key),
                    Some(&running),
                    now(),
                ) {
                    sources::session::SessionHealthOutcome::QualityShown(key) => {
                        self.quality.insert(key);
                    }
                    // The legacy stream supplies the same refused-start id,
                    // including Retry and its close callback. Do not race it.
                    sources::session::SessionHealthOutcome::Toast(_)
                    | sources::session::SessionHealthOutcome::Listed => {}
                }
            }
            BackendEvent::RecordingFinalization(event) => {
                let input = match event.state {
                    RecordingFinalizationState::Finalizing => sources::work::mp4_finalizing(
                        &event.session_id,
                        &n::finalizing_label(event.progress_percent),
                    ),
                    RecordingFinalizationState::Finalized => {
                        sources::work::mp4_ready(&event.session_id)
                    }
                    RecordingFinalizationState::Failed => {
                        sources::work::mp4_export_failed(&event.session_id, event.error.as_deref())
                    }
                    RecordingFinalizationState::None => return,
                };
                self.store.publish(input, now());
            }
            BackendEvent::Untyped { event, payload } => match event.as_str() {
                // Plan 266 D2: an agent waits for the streamer's Allow.
                sources::app::AGENT_CONFIRM_EVENT => {
                    if let Some(ask) = sources::app::agent_ask(&payload) {
                        self.ask_for_agent(ask, cx);
                    }
                }
                sources::app::AGENT_CONFIRM_CLOSED_EVENT => {
                    for id in sources::app::agent_asks_closed(&payload) {
                        cx.emit(Delivery::Dismiss(sources::app::agent_ask_toast_id(&id)));
                    }
                }
                "cloud.state" => {
                    if let Ok(next) = serde_json::from_value::<CloudStatus>(payload) {
                        sources::cloud::publish_cloud_status(
                            &mut self.store,
                            self.cloud_status.as_ref(),
                            &next,
                            now(),
                            &mut self.cloud_cap_warned,
                        );
                        self.cloud_status = Some(next);
                    }
                }
                "stream.targets" => {
                    if let Ok(snapshot) =
                        serde_json::from_value::<n::StreamTargetsSnapshot>(payload)
                    {
                        let notices = sources::stream_targets::stream_target_notices(
                            &self.targets,
                            &snapshot.targets,
                        );
                        sources::stream_targets::publish_stream_target_notices(
                            &mut self.store,
                            &notices,
                            now(),
                        );
                        self.targets = snapshot
                            .targets
                            .into_iter()
                            .map(|t| (t.target_id, t.state))
                            .collect();
                    }
                }
                "replay.saved" => {
                    if let Ok(saved) = serde_json::from_value::<ReplaySavedEvent>(payload) {
                        if !saved.path.is_empty() {
                            self.clip_paths
                                .insert(format!("clip:{}", saved.save_id), saved.path.clone());
                        }
                        self.store.publish(
                            sources::work::clip_saved(
                                &saved.save_id,
                                saved.complete,
                                &videorc_app_core::studio::timecode::format_timecode(
                                    (saved.covered_seconds * 1000.) as i64,
                                ),
                            ),
                            now(),
                        );
                    }
                }
                "replay.saveFailed" => {
                    if let Ok(failed) = serde_json::from_value::<ReplaySaveFailedEvent>(payload) {
                        self.store.publish(
                            sources::work::clip_save_failed(&failed.save_id, &failed.message),
                            now(),
                        );
                    }
                }
                "replay.state" => {
                    if let Ok(state) = serde_json::from_value::<ReplayStateEvent>(payload) {
                        if state.state == ReplayBufferState::Error {
                            self.store.publish(
                                sources::work::clips_stopped(state.reason.as_deref().unwrap_or("")),
                                now(),
                            );
                        } else if state.state == ReplayBufferState::On {
                            self.store
                                .resolve("clips", sources::work::clips_on_again(), now());
                        }
                    }
                }
                // `announceCleanCutReady`: a finished cut, once per job and
                // cut-list revision, with Review. Work done waits behind the
                // bell; it never pops a toast.
                videorc_app_core::library::CLEAN_CUT_STATUS_EVENT => {
                    if let Ok(job) =
                        serde_json::from_value::<videorc_app_core::protocol::CleanCutJob>(payload)
                    {
                        self.clean_cut_ready(&job);
                    }
                }
                // Issue #3115: a finished check found the chosen output too heavy.
                videorc_app_core::studio::performance_check::COMPLETED_EVENT => {
                    self.output_too_heavy(payload);
                }
                // Plan 083: a Broadcast info thumbnail YouTube didn't take
                // (bug hunt 2026-12-19 #12). The stream isn't affected, so it
                // waits behind the bell, with Retry while one can help.
                sources::platforms::YOUTUBE_THUMBNAIL_EVENT => {
                    if let Some(input) = sources::platforms::youtube_thumbnail_failure_of(&payload)
                    {
                        self.store.publish(input, now());
                    }
                }
                // P1443 (`AgentsWatcher`): an agent's on-air action, named.
                sources::app::AGENTS_ACTIVITY_EVENT => {
                    if let Some(input) = sources::app::agent_activity_notice(&payload) {
                        self.store.publish(input, now());
                    }
                }
                _ => {}
            },
            BackendEvent::EventsLagged(_) | BackendEvent::ClientLagged { .. } => {
                self.store.publish(sources::app::backend_error(), now())
            }
            _ => {}
        }
        let _ = cx;
    }
    fn clean_cut_ready(&mut self, job: &videorc_app_core::protocol::CleanCutJob) {
        use videorc_app_core::studio::families;
        let settings = self.studio.snapshot().settings;
        let stored = &settings.families.clean_cut_announced;
        let said = families::merge_clean_cut_announced(stored, &self.clean_cut_announced);
        let Some(ready) = sources::work::clean_cut_ready_announcement(job, &said) else {
            return;
        };
        self.clean_cut_announced = families::merge_clean_cut_announced(
            &self.clean_cut_announced,
            std::slice::from_ref(&ready.announced),
        );
        self.clean_cut_reviews
            .insert(ready.input.key.clone(), ready.review);
        self.store.publish(ready.input, now());
        // Remembered across launches (`videorc.cleanCutAnnounced`): the
        // stored list merged with everything this window said, staged at
        // once so writes land in the order they were made and none drops
        // another's key; only the send waits. Before the store's snapshot is
        // in, nothing is written (it would replace what is stored with this
        // window's keys alone): the next announcement writes them all.
        if settings.hydrated {
            let write =
                families::write_clean_cut_announced_merged(stored, &self.clean_cut_announced);
            if self.studio.stage_settings(&[write]).is_ok() {
                let studio = self.studio.clone();
                self.runtime.spawn(async move {
                    let _ = studio.flush_settings().await;
                });
            }
        }
    }
    pub(super) fn legacy(&mut self, command: NoticeCommand, cx: &mut Context<Self>) {
        let notice = match command {
            NoticeCommand::Dismiss(id) => {
                cx.emit(Delivery::Dismiss(id));
                return;
            }
            NoticeCommand::Show(notice) => notice,
        };
        let id = notice.id.as_deref().unwrap_or("");
        // Explicit answers only. No "recent click" heuristic can turn an
        // unrelated background warning into a press's answer.
        if id == videorc_app_core::studio::session::SESSION_START_FAILED_TOAST_ID {
            let session = self.studio.snapshot().session;
            if let Some(failure) = &session.start_failure
                && !session_is_replay_only(&session.status)
            {
                // The refusal's health event can raise the same toast again.
                if self.start_refused_at.replace(failure.at) != Some(failure.at) {
                    self.store
                        .publish(sources::session::start_refused(failure), now());
                }
                cx.emit(Delivery::Press(notice));
            }
            return;
        }
        // W189: a press's own handler marked it (`Studio::post_press_answers`):
        // the press's answer, a toast, with no per-id list. The mark is the
        // press itself, so the launch's quiet minute is over for the store
        // too (`press_toast`, Electron's `notePressed`).
        if notice.answers_press {
            self.pressed();
            cx.emit(Delivery::Press(notice));
            return;
        }
        // The ids below answer presses and predate the mark; kept so an
        // unmarked producer of them still pops.
        if id == n::ids::END_LIVESTREAM_ARMED
            || id == n::ids::CLIP_MARKED
            || id == "account-callback-retry"
            || id == "global-shortcut-system-audio"
            || id == "permission-relaunch-refused"
            || refused_drop_answer(id)
            || refused_layout_answer(id)
            || account_connect_answer(id)
            || library_work_answer(id)
        {
            cx.emit(Delivery::Press(notice));
            return;
        }
        if id == n::ids::CLIPS {
            match notice.title.as_str() {
                "Clips stopped" => return, // replay.state is the typed owner.
                "Clips couldn't start" => {
                    self.store.publish(
                        sources::work::clips_could_not_start(
                            notice.description.as_deref().unwrap_or(""),
                        ),
                        now(),
                    );
                    return;
                }
                "Clips are off on this computer"
                | "Clips are off"
                | "Clips are still starting"
                | "Nothing to clip yet" => {
                    cx.emit(Delivery::Press(notice));
                    return;
                }
                _ => {}
            }
        }
        if typed_legacy(&notice) {
            return;
        }
        // W131: held settings, behind the bell and counted there, with no
        // Open Health (the generic background problem's door).
        if id == n::ids::EARLIER_SETTINGS {
            self.store.publish(
                sources::app::earlier_settings_held(&notice.title, notice.description.as_deref()),
                now(),
            );
            return;
        }
        // Pre-bell APIs do not carry the initiating window or provenance.
        // Preserve unknown failures/news and buttons without inventing an
        // interruption. New sources should publish the typed core Input.
        let mut input = if matches!(notice.kind, NoticeKind::Warning | NoticeKind::Error) {
            sources::app::background_problem(&notice.title, notice.description.as_deref())
        } else {
            sources::app::app_news(
                &format!("legacy:{id}:{}", notice.title),
                &notice.title,
                notice.description.as_deref(),
                None,
            )
        };
        if !id.is_empty() {
            input.key = format!("legacy:{id}");
        }
        let mut actions = Vec::new();
        for (index, button) in [notice.action, notice.cancel]
            .into_iter()
            .flatten()
            .enumerate()
        {
            let action_id = format!("legacy-{index}");
            let kind = match button.action {
                NoticeAction::OpenHealth
                | NoticeAction::OpenPage(_)
                | NoticeAction::OpenSettings(_)
                | NoticeAction::OpenUrl { .. }
                | NoticeAction::OpenLibrary { .. } => ActionKind::Door,
                _ => ActionKind::Fix,
            };
            self.legacy_actions
                .insert((input.key.clone(), action_id.clone()), button.action);
            actions.push(n::Action {
                id: action_id,
                label: button.label,
                kind,
            });
        }
        if !actions.is_empty() {
            input.actions = actions;
        }
        self.store.publish(input, now());
    }
}

/// A refused file drop on Takeovers or Sounds: the answer to the drop the
/// person just made, a toast like the Import button's own refusals. Behind
/// the bell only, the refused drop said nothing where it happened.
fn refused_drop_answer(id: &str) -> bool {
    id == videorc_app_core::assets::copy::TAKEOVER_DROP_REFUSED_ID
        || id == videorc_app_core::soundboard::copy::DROP_REFUSED_ID
}

/// A layout change refused before it was asked of the backend: the answer
/// to the layout the user chose, a warning toast in Electron
/// (`requestCameraPresetTransaction`, `use-studio.tsx`: `toast.warning(…,
/// { id: 'layout-source-unavailable' })` when a source it needs is missing,
/// `'scene-layout-no-screen'` when the scene shows no screen). Behind the
/// bell only, the refused press said nothing (L6, 2026-11-26).
fn refused_layout_answer(id: &str) -> bool {
    use videorc_app_core::studio::scene_switch::copy;
    id == copy::SOURCE_UNAVAILABLE_ID || id == copy::NO_SCREEN_ID
}

/// A provider connect's result (`platforms.rs`'s `handle_oauth_callback`:
/// Connected, X Live is on, or why it couldn't finish). The person pressed
/// Connect and approved in the browser, so the result is that press's answer:
/// Electron toasts it (`showOAuthCallbackResult`), and so does this app.
fn account_connect_answer(id: &str) -> bool {
    id.starts_with("oauth-callback:")
}

/// A press on a recording's work (W187): the Library's Reduce noise and
/// Cancel cleanup (Cancel's "Noise cleanup canceled", or why Start or Cancel
/// was refused), and the Clean cut card's refused Make, Retry or Cancel.
/// Electron toasts each (`runNoiseCleanupAction`, `clean-cut-card.tsx`), and
/// so does this app: behind the bell only, the press said nothing where it
/// happened.
fn library_work_answer(id: &str) -> bool {
    videorc_app_core::library::noise::is_press_answer(id)
        || videorc_app_core::buddy::clean_cut_view::is_press_answer(id)
}

/// These old producers are replaced above (or by the microphone snapshot).
/// Filtering is by their stable ids, never timing or a last-click guess.
fn typed_legacy(notice: &Notice) -> bool {
    let id = notice.id.as_deref().unwrap_or("");
    matches!(
        id,
        n::ids::BACKEND_LIFECYCLE
            | n::ids::MICROPHONE_INPUT_LOST
            | n::ids::STREAM_OUTPUT
            | n::ids::STREAM_DELIVERY
            | n::ids::STREAM_UPLINK
            | n::ids::SCREEN_CAPTURE
            | n::ids::HOST_OVERLOADED
            | n::ids::DISK_SPACE_LOW
            | n::ids::SYSTEM_AUDIO_ECHO
            | n::ids::RECORDING_STARTUP_UNSTEADY
            | videorc_app_core::studio::session::RECORDING_STOPPED_UNEXPECTEDLY_TOAST_ID
    ) || [
        "finalization-",
        "stream-target:",
        "separate-file:",
        "separate-files-shed:",
        "clips-saved-",
        "clips-failed-",
        "microphone-noise-reduction-silenced",
        "audio-output-stalled",
        "microphone-timeline-recovered",
        "microphone-input-recovered",
        "microphone-signal-recovered",
        "microphone-capture-worker-unavailable",
    ]
    .iter()
    .any(|prefix| id.starts_with(prefix))
        || matches!(
            notice.title.as_str(),
            n::copy::RECORDING_SAVED
                | n::copy::DROPPED_FRAMES
                | n::copy::NO_SOUND
                | n::copy::MICROPHONE_SILENT
        )
}

#[cfg(test)]
mod tests {
    use super::{
        account_connect_answer, library_work_answer, refused_drop_answer, refused_layout_answer,
    };

    #[test]
    fn a_refused_drop_is_the_press_answer_the_dropped_on_section_toasts() {
        assert!(refused_drop_answer("takeover-drop-refused"));
        assert!(refused_drop_answer("sound-drop-refused"));
        assert!(!refused_drop_answer("takeover-import-failed"));
        assert!(!refused_drop_answer(""));
    }

    #[test]
    fn a_refused_layout_is_the_press_answer_electron_toasts() {
        assert!(refused_layout_answer("layout-source-unavailable"));
        assert!(refused_layout_answer("scene-layout-no-screen"));
        assert!(!refused_layout_answer("scene-delete-refused"));
        assert!(!refused_layout_answer(""));
    }

    #[test]
    fn a_provider_connect_result_is_the_press_answer_electron_toasts() {
        assert!(account_connect_answer("oauth-callback:youtube"));
        assert!(account_connect_answer("oauth-callback:provider"));
        assert!(!account_connect_answer("oauth-authorization-link"));
        assert!(!account_connect_answer(""));
    }

    #[test]
    fn a_noise_cleanup_or_clean_cut_press_result_is_the_press_answer_electron_toasts() {
        assert!(library_work_answer("noise-cleanup:session-1"));
        assert!(library_work_answer("clean-cut-start"));
        assert!(library_work_answer("clean-cut-cancel"));
        assert!(!library_work_answer("noise-cleanup:"));
        assert!(!library_work_answer("clean-cut-ready"));
        assert!(!library_work_answer(""));
    }

    use super::super::{Delivery, Hub, Navigate};
    use gpui::AppContext as _;
    use std::{cell::RefCell, rc::Rc, sync::Arc};
    use videorc_app_core::notices::types::ActionKind;
    use videorc_app_core::notices::{Effect, NoticeCommand};
    use videorc_app_core::{BackendClient, BackendState, ClientConfig, Studio, StudioConfig};

    /// The real Hub over a Studio whose backend never starts, and what it
    /// delivers. The runtime's guard and the backend's sender are held by
    /// the caller: the Hub's loop ends when the backend's state closes.
    struct HubRig {
        studio: Arc<Studio<BackendClient>>,
        hub: gpui::Entity<Hub>,
        delivered: Rc<RefCell<Vec<Delivery>>>,
        _backend_state: tokio::sync::watch::Sender<BackendState>,
        _subscription: gpui::Subscription,
    }

    impl HubRig {
        fn new(runtime: &tokio::runtime::Runtime, cx: &mut gpui::TestAppContext) -> Self {
            let (backend_state, backend) = tokio::sync::watch::channel(BackendState::Starting {
                generation: 0,
                attempt: None,
            });
            let (client, _) = BackendClient::start(backend.clone(), ClientConfig::default());
            let studio = Arc::new(Studio::new(Arc::new(client), StudioConfig::default()));
            let handle = runtime.handle().clone();
            let hub = cx.new(|cx| Hub::new(studio.clone(), handle, backend, None, cx));
            let delivered: Rc<RefCell<Vec<Delivery>>> = Rc::default();
            let sink = delivered.clone();
            let subscription = cx.update(|cx| {
                cx.subscribe(&hub, move |_, delivery: &Delivery, _| {
                    sink.borrow_mut().push(delivery.clone());
                })
            });
            cx.run_until_parked();
            Self {
                studio,
                hub,
                delivered,
                _backend_state: backend_state,
                _subscription: subscription,
            }
        }

        /// The toasts delivered as a press's answer: (id, title).
        fn pressed(&self) -> Vec<(Option<String>, String)> {
            self.delivered
                .borrow()
                .iter()
                .filter_map(|delivery| match delivery {
                    Delivery::Press(notice) => Some((notice.id.clone(), notice.title.clone())),
                    _ => None,
                })
                .collect()
        }

        /// Everything that pops up. The bell's number and the screen
        /// reader's line come with every new entry and are not toasts.
        fn toasts(&self) -> usize {
            self.delivered
                .borrow()
                .iter()
                .filter(|delivery| {
                    matches!(
                        delivery,
                        Delivery::Store(Effect::Show { .. } | Effect::Recovered { .. })
                            | Delivery::Press(_)
                            | Delivery::PressToast { .. }
                    )
                })
                .count()
        }

        fn behind_the_bell(&self, cx: &mut gpui::TestAppContext) -> usize {
            self.hub.read_with(cx, |hub, _| hub.store.snapshot().len())
        }
    }

    fn runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
    }

    /// W186 → W187: Library ⋯ → Cancel cleanup posts its answer through the
    /// Studio, as the Library does, and the real Hub pops it as the press's
    /// toast instead of filing it behind the bell. Its Studio's backend
    /// never starts.
    #[gpui::test]
    fn the_noise_cleanup_cancel_answer_pops_as_a_toast(cx: &mut gpui::TestAppContext) {
        let runtime = runtime();
        let _entered = runtime.enter();
        let rig = HubRig::new(&runtime, cx);

        let job: videorc_app_core::protocol::NoiseCleanupJob = serde_json::from_value(
            serde_json::json!({
                "id": "job-1", "sourceSessionId": "session-1", "status": "cancelled",
                "progressPercent": 40, "preset": "speech-v1", "createdAt": "2026-12-10T10:00:00.000Z",
                "updatedAt": "2026-12-10T10:00:05.000Z"
            }),
        )
        .unwrap();
        rig.studio.post_notices(vec![NoticeCommand::Show(
            videorc_app_core::library::noise::cancellation_toast("session-1", &job),
        )]);
        cx.run_until_parked();

        let pressed = rig.pressed();
        assert_eq!(pressed.len(), 1, "one toast answers the press");
        assert_eq!(pressed[0].1, "Noise cleanup canceled");
        assert_eq!(pressed[0].0.as_deref(), Some("noise-cleanup:session-1"));
        assert_eq!(
            rig.behind_the_bell(cx),
            0,
            "the answer is not filed behind the bell"
        );
    }

    /// W118: an update that did not install is one bell entry and no toast,
    /// and its Try again opens Settings at About when no update waits.
    #[gpui::test]
    fn an_update_that_did_not_install_is_said_behind_the_bell(cx: &mut gpui::TestAppContext) {
        use videorc_app_core::updater::rules::windows_install::failed_update;
        let runtime = runtime();
        let _entered = runtime.enter();
        let rig = HubRig::new(&runtime, cx);
        let opened: Rc<RefCell<Vec<Navigate>>> = Rc::default();
        let sink = opened.clone();
        let _pages = cx.update(|cx| {
            cx.subscribe(&rig.hub, move |_, page: &Navigate, _| {
                sink.borrow_mut().push(page.clone());
            })
        });

        let failed = failed_update(Some(4), Some("0.40.2"), "0.40.1").unwrap();
        rig.hub
            .update(cx, |hub, cx| hub.update_not_installed(&failed, cx));
        cx.run_until_parked();
        assert_eq!(rig.behind_the_bell(cx), 1);
        assert_eq!(rig.toasts(), 0, "nothing pops up");
        let count = rig.hub.read_with(cx, |hub, _| hub.store.count());
        assert_eq!(count.unread, 1, "the bell counts it");

        let key = videorc_app_core::notices::sources::app::UPDATE_FAILED_KEY;
        let ran = rig
            .hub
            .update(cx, |hub, cx| hub.run(key, "try-update-again", cx));
        cx.run_until_parked();
        assert_eq!(ran, Some(ActionKind::Door));
        assert!(matches!(
            opened.borrow().as_slice(),
            [Navigate::Settings(
                videorc_app_core::settings_page::SettingsTab::About
            )]
        ));
    }

    /// B8: Windows ends the engine about 100 ms before it asks Videorc
    /// whether it may sign out, so "Videorc is recovering" is up when the
    /// state becomes `SessionEnding`. The real Hub withdraws it, and the
    /// fresh start after Cancel never says "Videorc recovered".
    #[gpui::test]
    fn a_windows_sign_out_withdraws_the_recovering_card(cx: &mut gpui::TestAppContext) {
        use std::time::Duration;
        use videorc_app_core::supervisor::ExitSummary;
        let runtime = runtime();
        let _entered = runtime.enter();
        let rig = HubRig::new(&runtime, cx);
        let titles = |cx: &mut gpui::TestAppContext| {
            rig.hub.read_with(cx, |hub, _| {
                hub.store
                    .snapshot()
                    .iter()
                    .map(|entry| entry.title.clone())
                    .collect::<Vec<_>>()
            })
        };
        let feed = |state: BackendState, cx: &mut gpui::TestAppContext| {
            rig.hub.update(cx, |hub, _| hub.backend(state));
        };

        feed(
            BackendState::Restarting {
                generation: 1,
                attempt: 1,
                delay: Duration::from_millis(500),
                exit: ExitSummary {
                    code: Some(1_073_807_364),
                    signal: None,
                },
            },
            cx,
        );
        assert_eq!(titles(cx), ["Videorc is recovering"]);
        feed(BackendState::SessionEnding { generation: 1 }, cx);
        assert!(titles(cx).is_empty(), "{:?}", titles(cx));
        // Cancel: a fresh start, then ready.
        feed(
            BackendState::Starting {
                generation: 2,
                attempt: None,
            },
            cx,
        );
        feed(
            BackendState::Ready {
                generation: 2,
                bootstrap: videorc_app_core::BackendBootstrap {
                    host: "127.0.0.1".into(),
                    port: 1,
                    token: "t".into(),
                    admin_token: "a".into(),
                    pid: 2,
                    start: None,
                    parent_pid: None,
                    managed_asset_roots: None,
                },
            },
            cx,
        );
        assert!(
            titles(cx).is_empty(),
            "no \"Videorc recovered\": {:?}",
            titles(cx)
        );
    }

    /// W189: a refused Sidekick Live switch (`buddy-live-on`, on no id list)
    /// posted by its click handler as the press's answer pops as a toast
    /// through the real Hub, and nothing is filed behind the bell.
    #[gpui::test]
    fn a_press_marked_answer_pops_as_a_toast_without_an_id_list(cx: &mut gpui::TestAppContext) {
        use videorc_app_core::client::RpcError;
        use videorc_app_core::user_error::{Failure, UserErrorContext, toast_user_error};
        let runtime = runtime();
        let _entered = runtime.enter();
        let rig = HubRig::new(&runtime, cx);

        let error = RpcError::new("cohost.settings.set", "internal", "boom");
        let context = UserErrorContext {
            action: "turn on",
            object: "Sidekick Live",
        };
        let answer = toast_user_error(Failure::Rpc(&error), context, "buddy-live-on").unwrap();
        rig.studio.post_press_answers(vec![answer]);
        cx.run_until_parked();

        let pressed = rig.pressed();
        assert_eq!(pressed.len(), 1, "one toast answers the press");
        assert_eq!(pressed[0].0.as_deref(), Some("buddy-live-on"));
        assert_eq!(pressed[0].1, "Couldn't turn on Sidekick Live");
        assert_eq!(
            rig.behind_the_bell(cx),
            0,
            "the answer is not filed behind the bell"
        );
        assert!(
            rig.hub.read_with(cx, |hub, _| hub.store.pressed()),
            "the answer's press counts as the run's press"
        );
    }

    /// W189: the same notice from the same path, posted without the press's
    /// mark (what Videorc says on its own), waits behind the bell.
    #[gpui::test]
    fn an_unmarked_notice_from_the_same_path_stays_behind_the_bell(cx: &mut gpui::TestAppContext) {
        use videorc_app_core::client::RpcError;
        use videorc_app_core::user_error::{Failure, UserErrorContext, toast_user_error};
        let runtime = runtime();
        let _entered = runtime.enter();
        let rig = HubRig::new(&runtime, cx);

        let error = RpcError::new("cohost.settings.set", "internal", "boom");
        let context = UserErrorContext {
            action: "turn on",
            object: "Sidekick Live",
        };
        let notice = toast_user_error(Failure::Rpc(&error), context, "buddy-live-on").unwrap();
        rig.studio.post_notices(vec![notice]);
        cx.run_until_parked();

        assert!(rig.pressed().is_empty(), "no toast pops on its own");
        assert_eq!(rig.behind_the_bell(cx), 1, "it waits behind the bell");
        assert!(
            !rig.hub.read_with(cx, |hub, _| hub.store.pressed()),
            "nothing was pressed"
        );
    }

    /// W189: every press producer's id from the inventory pops once marked,
    /// and none of them pops unmarked unless it is on the older id lists.
    #[gpui::test]
    fn the_inventory_press_ids_pop_only_when_marked(cx: &mut gpui::TestAppContext) {
        use videorc_app_core::notices::ToastRequest;
        let runtime = runtime();
        let _entered = runtime.enter();
        let rig = HubRig::new(&runtime, cx);
        let ids = [
            "buddy-live-on",
            "buddy-live-off",
            "buddy-voice-setting",
            "buddy-start-over",
            "buddy-say",
            "buddy-react",
            "buddy-on-stream",
            "cohost-action",
            "cohost-enable",
            "cohost-command",
            "cohost-utterance",
            "community-wave",
            "community-card",
            "community-bot",
            "community-link-undo",
            "chat-removal:message-1",
            "chat-removal-answer",
            "account-sign-in",
        ];
        for id in ids {
            rig.studio.post_notices(vec![NoticeCommand::Show(
                ToastRequest::error(format!("unmarked {id}"))
                    .id(id)
                    .finish(),
            )]);
        }
        cx.run_until_parked();
        assert!(rig.pressed().is_empty(), "unmarked, none pops");
        for id in ids {
            rig.studio.post_press_answers(vec![NoticeCommand::Show(
                ToastRequest::error(format!("marked {id}")).id(id).finish(),
            )]);
        }
        cx.run_until_parked();
        let pressed: Vec<_> = rig.pressed().into_iter().filter_map(|(id, _)| id).collect();
        assert_eq!(pressed, ids.map(String::from).to_vec(), "marked, each pops");
    }

    /// Q290, U8: after a take, its one entry, "Recording saved" (Play, Show
    /// in Finder), arrives through the real Hub with every button enabled,
    /// and each press asks the shell for the take's action (Electron's
    /// `openFinishedRecording`, `revealSession`). The MP4 export runs and
    /// finishes on the same entry: never "Recording saved" and "MP4 ready"
    /// side by side.
    #[gpui::test]
    fn a_take_is_one_recording_saved_entry_with_enabled_buttons(cx: &mut gpui::TestAppContext) {
        use super::super::Navigate;
        use videorc_app_core::BackendEvent;
        use videorc_app_core::notices::NoticeAction;
        use videorc_app_core::protocol::{RecordingFinalizationEvent, RecordingFinalizationState};
        use videorc_app_core::studio::session::{SessionActivity, SessionEffect};
        let runtime = runtime();
        let _entered = runtime.enter();
        let rig = HubRig::new(&runtime, cx);
        let asked: Rc<RefCell<Vec<NoticeAction>>> = Rc::default();
        let sink = asked.clone();
        let _navigate = cx.update(|cx| {
            cx.subscribe(&rig.hub, move |_, navigate: &Navigate, _| {
                if let Navigate::Action(action) = navigate {
                    sink.borrow_mut().push(action.clone());
                }
            })
        });

        rig.hub.update(cx, |hub, cx| {
            hub.session(SessionEffect::SessionFinished {
                session_id: Some("take-1".into()),
                activity: SessionActivity::Recording,
            });
            let finalizing: RecordingFinalizationEvent =
                serde_json::from_value(serde_json::json!({
                    "sessionId": "take-1", "state": "finalizing", "progressPercent": 40,
                    "updatedAt": "2026-12-12T17:46:00.000Z"
                }))
                .unwrap();
            hub.event(
                BackendEvent::RecordingFinalization(Box::new(finalizing)),
                cx,
            );
            hub.flush(cx);
            assert_eq!(
                hub.store.snapshot().len(),
                1,
                "the export is the take's entry"
            );
            let finalized: RecordingFinalizationEvent = serde_json::from_value(serde_json::json!({
                "sessionId": "take-1", "state": "finalized", "updatedAt": "2026-12-12T17:47:00.000Z"
            }))
            .unwrap();
            assert_eq!(finalized.state, RecordingFinalizationState::Finalized);
            hub.event(BackendEvent::RecordingFinalization(Box::new(finalized)), cx);
            hub.flush(cx);
        });

        let titles = rig.hub.read_with(cx, |hub, _| {
            hub.store
                .snapshot()
                .iter()
                .map(|entry| entry.title.clone())
                .collect::<Vec<_>>()
        });
        assert_eq!(titles, ["Recording saved"], "one entry per take");
        let buttons = rig.hub.read_with(cx, |hub, _| {
            hub.store
                .snapshot()
                .iter()
                .flat_map(|entry| {
                    entry
                        .actions
                        .iter()
                        .map(|action| (entry.key.clone(), action.id.clone(), action.label.clone()))
                        .collect::<Vec<_>>()
                })
                .collect::<Vec<_>>()
        });
        let labels: Vec<_> = buttons.iter().map(|(_, _, label)| label.as_str()).collect();
        assert_eq!(
            labels,
            ["Play", videorc_app_core::notices::sources::reveal_label()],
            "Recording saved, with Play and its file"
        );
        for (key, id, label) in &buttons {
            assert!(
                rig.hub.read_with(cx, |hub, _| hub.can_run(key, id)),
                "{label} on {key} is enabled"
            );
        }
        for (key, id, _) in &buttons {
            rig.hub.update(cx, |hub, cx| hub.run(key, id, cx));
        }
        cx.run_until_parked();
        let asked = asked.borrow();
        assert_eq!(asked.len(), 2, "each press asks the shell once");
        for action in [
            NoticeAction::PlayRecording {
                session_id: Some("take-1".into()),
            },
            NoticeAction::RevealSession {
                session_id: "take-1".into(),
            },
        ] {
            assert!(asked.contains(&action), "{action:?} was asked");
        }
    }
}
