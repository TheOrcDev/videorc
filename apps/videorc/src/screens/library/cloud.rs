use super::*;
use gpui::{SharedString, div, px};
use videorc_app_core::library::cloud as c;
use videorc_kit::{
    alert::Alert,
    badge::{Badge, BadgeVariant},
    button::{Button, ButtonSize, ButtonVariant},
    empty::Empty,
    kebab_context_menu::KebabContextMenu,
    kebab_menu::{KebabMenu, KebabMenuItem},
    label::static_text_with_id,
    list_row::{GroupedList, GroupedRow, ListRow},
    page_tabs::PageTabs,
    scroll_area::ScrollArea,
    spinner::Spinner,
    theme::{TypeScale, hsla},
    tokens::{Theme, text},
};

impl LibraryScreen {
    #[cfg(debug_assertions)]
    pub(super) fn apply_smoke_cloud_seed(
        &mut self,
        seed: Option<videorc_app_core::studio::cloud_clips::SmokeCloudLibrarySeed>,
        cx: &mut Context<Self>,
    ) {
        self.smoke_cloud_seed = seed.clone();
        self.smoke_cloud_downloads.clear();
        self.message = None;
        if let Some(seed) = seed {
            self.cloud_signed_in = seed.signed_in.or(Some(true));
            self.cloud_loading = seed.loading;
            self.cloud = c::CloudTab::default();
            if seed.loading {
                self.cloud.load = c::CloudLoad::Loading;
            } else if let Some(error) = &seed.error {
                self.cloud.load = c::CloudLoad::Failed(error.clone());
            } else if let Some(recordings) = &seed.recordings {
                self.cloud.refreshed(recordings);
            }
            for event in &seed.downloads {
                c::reduce_cloud_download(&mut self.smoke_cloud_downloads, event);
            }
            if let Some(archive) = &seed.archive {
                self.cloud_archive_availability =
                    videorc_app_core::library::cloud_archive::ArchiveAvailability {
                        available: archive.available,
                        reason: archive.reason.clone(),
                    };
                self.cloud_archive_jobs = archive.jobs.clone();
                self.cloud_archive_error = archive.error.clone();
            } else {
                self.cloud_archive_availability =
                    videorc_app_core::library::cloud_archive::ArchiveAvailability::no_room();
                self.cloud_archive_jobs.clear();
                self.cloud_archive_error = None;
            }
            self.cloud_archive_busy = false;
        } else {
            self.cloud_epoch += 1;
            self.cloud = c::CloudTab::default();
            self.cloud_signed_in = None;
            self.cloud_loading = false;
            self.cloud_archive_availability =
                videorc_app_core::library::cloud_archive::ArchiveAvailability::no_room();
            self.cloud_archive_jobs.clear();
            self.cloud_archive_error = None;
            self.cloud_archive_busy = false;
        }
        cx.notify();
    }

    pub(super) fn cloud_active_show_id(&self) -> Option<String> {
        #[cfg(debug_assertions)]
        if let Some(seed) = self.smoke_cloud_seed.as_ref() {
            if let Some(show_id) = seed.active_show_id.as_ref().filter(|s| !s.is_empty()) {
                return Some(show_id.clone());
            }
            if let Some(archive) = seed.archive.as_ref().filter(|a| !a.show_id.is_empty()) {
                return Some(archive.show_id.clone());
            }
        }
        if let Some(status) = self.studio.cloud_now().status
            && status
                .room
                .as_ref()
                .is_some_and(|room| room["phase"].as_str() == Some("open"))
            && let Some(show) = status.show
            && !show.id.is_empty()
        {
            return Some(show.id);
        }
        self.cloud
            .recordings
            .as_ref()
            .and_then(|rows| rows.iter().find(|r| !r.show_id.is_empty()))
            .map(|r| r.show_id.clone())
    }

    fn cloud_downloads_snapshot(&self, live: &c::CloudDownloads) -> c::CloudDownloads {
        #[cfg(debug_assertions)]
        if self.smoke_cloud_seed.is_some() {
            return self.smoke_cloud_downloads.clone();
        }
        live.clone()
    }

    fn cloud_iso_for_item(
        &self,
        item: &c::CloudRecordingItem,
        takes: &std::collections::BTreeMap<
            String,
            videorc_app_core::library::cloud_iso::CloudIsoTake,
        >,
        imports: &videorc_app_core::guests::iso::IsoImports,
    ) -> Option<cloud_iso::IsoTakeView> {
        #[cfg(debug_assertions)]
        if let Some(seed) = self.smoke_cloud_seed.as_ref() {
            let take_key = item.take_id.as_deref().unwrap_or(item.id.as_str());
            return seed
                .iso_takes
                .iter()
                .find(|take| take.take_id == take_key || take.take_id == item.id)
                .map(cloud_iso::from_seed);
        }
        takes
            .get(&item.id)
            .map(|take| cloud_iso::take_view(take, imports))
    }

    /// `PageTabs`: Local | Cloud in the strip under the toolbar, and the
    /// region under it.
    pub(super) fn tabs(&self, cx: &mut Context<Self>) -> PageTabs {
        let entity = cx.entity();
        PageTabs::new("library-tabs", videorc_app_core::library::copy::VIEW_LABEL)
            .tab(c::LOCAL_VIEW)
            .tab(c::CLOUD_VIEW)
            .selected(usize::from(self.cloud_shown))
            .on_select(move |index, _, cx| {
                entity.update(cx, |this, cx| {
                    let shown = index == 1;
                    if this.cloud_shown != shown {
                        this.cloud_shown = shown;
                        this.core.cloud_view_shown(this.active && shown);
                        if shown {
                            this.refresh_cloud(cx);
                            this.refresh_cloud_archive(cx);
                        }
                        cx.notify();
                    }
                })
            })
    }

    pub fn set_active(&mut self, active: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.active = active;
        if !active {
            self.player
                .update(cx, |player, cx| player.dismiss(window, cx));
        }
        self.core.cloud_view_shown(active && self.cloud_shown);
        if active && self.cloud_shown {
            self.refresh_cloud(cx);
            self.refresh_cloud_archive(cx);
        }
        cx.notify();
    }

    pub(super) fn refresh_cloud(&mut self, cx: &mut Context<Self>) {
        self.refresh_cloud_quiet(false, cx);
    }

    pub(super) fn refresh_cloud_quiet(&mut self, quiet: bool, cx: &mut Context<Self>) {
        #[cfg(debug_assertions)]
        if let Some(seed) = self.smoke_cloud_seed.clone() {
            if !quiet && matches!(self.cloud.load, c::CloudLoad::Failed(_)) {
                self.cloud.load = c::CloudLoad::Idle;
                if let Some(recordings) = &seed.recordings {
                    self.cloud.refreshed(recordings);
                } else {
                    self.cloud.refreshed(&[]);
                }
            }
            cx.notify();
            return;
        }
        if self.cloud_loading || !self.core.data().online {
            return;
        }
        self.cloud_loading = true;
        self.cloud.begin_refresh(quiet);
        let epoch = self.cloud_epoch;
        let backend = self.studio.backend().clone();
        self.task(
            async move {
                let raw = backend
                    .request("account.get", serde_json::json!({}))
                    .await
                    .map_err(|_| "Couldn't load your cloud recordings.".to_string())?;
                let account: videorc_protocol::VideorcAccountSnapshot = serde_json::from_value(raw)
                    .map_err(|_| "Couldn't read your account.".to_string())?;
                let signed_in = account.status == videorc_protocol::AccountStatus::SignedIn;
                let rows = if signed_in {
                    c::list_cloud_recordings(backend.as_ref())
                        .await
                        .map_err(|_| "Couldn't load your cloud recordings.".to_string())?
                } else {
                    Vec::new()
                };
                Ok((signed_in, rows))
            },
            move |this, result, cx| {
                this.cloud_loading = false;
                if epoch != this.cloud_epoch {
                    if this.active && this.cloud_shown {
                        this.refresh_cloud(cx);
                    }
                    return;
                }
                match result {
                    Ok((signed_in, rows)) => {
                        this.cloud_signed_in = Some(signed_in);
                        this.cloud.refreshed(&rows);
                        this.load_cloud_iso(&rows, !quiet);
                    }
                    Err(error) => this.cloud.refresh_failed(quiet, &error),
                }
                this.ensure_cloud_poll(cx);
            },
            cx,
        );
    }

    /// Separate files (`useCloudIsoLibrary`): the newest shows are asked
    /// again when the list's shows change (or on a Refresh the user asked
    /// for), and the journal with them.
    fn load_cloud_iso(&mut self, rows: &[c::CloudRecordingItem], force: bool) {
        let now_ms = chrono::Utc::now().timestamp_millis();
        let shows = videorc_app_core::library::cloud_iso::shows_to_ask(rows, now_ms);
        if !force && shows == self.cloud_iso_shows {
            return;
        }
        self.cloud_iso_shows = shows.clone();
        let core = self.core.clone();
        self.runtime.spawn(async move {
            if !shows.is_empty() {
                core.load_cloud_iso_shows(&shows, now_ms).await;
            }
            core.reconcile_cloud_iso_imports().await;
        });
    }

    pub(super) fn ensure_cloud_poll(&mut self, cx: &mut Context<Self>) {
        #[cfg(debug_assertions)]
        if self.smoke_cloud_seed.is_some() {
            return;
        }
        let now_ms = chrono::Utc::now().timestamp_millis();
        if self.cloud_poll_running
            || !self.active
            || !self.cloud_shown
            || !self.cloud.should_poll(
                self.cloud_signed_in == Some(true),
                self.core.data().online,
                now_ms,
            )
        {
            return;
        }
        self.cloud_poll_running = true;
        let runtime = self.runtime.clone();
        cx.spawn(async move |entity, cx| {
            loop {
                let delay = runtime.spawn(async {
                    tokio::time::sleep(std::time::Duration::from_millis(
                        c::CLOUD_RECORDING_POLL_MS as u64,
                    ))
                    .await;
                });
                let _ = delay.await;
                let keep_going = entity
                    .update(cx, |this, cx| {
                        let now_ms = chrono::Utc::now().timestamp_millis();
                        let should = this.active
                            && this.cloud_shown
                            && this.cloud.should_poll(
                                this.cloud_signed_in == Some(true),
                                this.core.data().online,
                                now_ms,
                            );
                        if should {
                            this.refresh_cloud_quiet(true, cx);
                        } else {
                            this.cloud_poll_running = false;
                        }
                        should
                    })
                    .unwrap_or(false);
                if !keep_going {
                    break;
                }
            }
        })
        .detach();
    }

    fn run_cloud_row_action(
        &mut self,
        id: String,
        action: c::CloudRowAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.cloud_signed_in != Some(true) || self.cloud_busy.contains(&id) {
            return;
        }
        let data = self.core.data();
        if action.needs_backend() && !data.online {
            return;
        }
        let downloads = self.cloud_downloads_snapshot(&data.cloud_downloads);
        let Some(row) = self
            .cloud
            .recordings
            .as_ref()
            .and_then(|rows| rows.iter().find(|row| row.id == id))
            .cloned()
        else {
            return;
        };
        let view = c::cloud_row_view(
            &row,
            downloads.get(&id),
            chrono::Utc::now().timestamp_millis(),
        );
        #[cfg(debug_assertions)]
        if self.smoke_cloud_seed.is_some() {
            match action {
                c::CloudRowAction::OpenLocal => {
                    if let c::CloudRowStatus::Downloaded {
                        local_session_id: Some(session),
                        ..
                    } = view.status
                    {
                        self.cloud_shown = false;
                        self.core.cloud_view_shown(false);
                        self.focus_session(Some(&session), window, cx);
                    }
                }
                c::CloudRowAction::Download | c::CloudRowAction::Retry => {
                    c::reduce_cloud_download(
                        &mut self.smoke_cloud_downloads,
                        &c::CloudRecordingDownloadEvent {
                            local_session_id: None,
                            job_id: format!("smoke-dl-{id}"),
                            recording_id: id.clone(),
                            state: c::DownloadEventState::Running,
                            done_segments: Some(2),
                            total_segments: Some(10),
                            path: None,
                            error: None,
                        },
                    );
                }
                c::CloudRowAction::Cancel => {
                    c::reduce_cloud_download(
                        &mut self.smoke_cloud_downloads,
                        &c::CloudRecordingDownloadEvent {
                            local_session_id: None,
                            job_id: format!("smoke-dl-{id}"),
                            recording_id: id.clone(),
                            state: c::DownloadEventState::Cancelled,
                            done_segments: None,
                            total_segments: None,
                            path: None,
                            error: None,
                        },
                    );
                }
                c::CloudRowAction::Reveal | c::CloudRowAction::OpenWeb => {}
            }
            cx.notify();
            return;
        }
        match action {
            c::CloudRowAction::OpenLocal => {
                if let c::CloudRowStatus::Downloaded {
                    local_session_id: Some(session),
                    ..
                } = view.status
                {
                    self.cloud_shown = false;
                    self.core.cloud_view_shown(false);
                    self.focus_session(Some(&session), window, cx);
                }
            }
            c::CloudRowAction::Download | c::CloudRowAction::Retry => {
                let core = self.core.clone();
                let files = self.files.clone();
                let folder = self
                    .studio
                    .snapshot()
                    .recordings_folder
                    .folder
                    .map(|f| f.path);
                let target = id.clone();
                self.cloud_busy.insert(id.clone());
                self.task(
                    async move {
                        let output = if let Some(folder) = folder {
                            Some(
                                videorc_app_core::resources::issue_capability(
                                    &files.bootstrap()?,
                                    &folder,
                                    videorc_app_core::resources::capability::ResourceKind::OutputDirectory,
                                    Default::default(),
                                )
                                .await?
                                .1,
                            )
                        } else {
                            None
                        };
                        core.start_cloud_download(
                            &target,
                            output.as_ref().map(|cap| cap.capability_id.as_str()),
                        )
                        .await
                        .map_err(|_| "Couldn't download the cloud recording.".into())
                    },
                    move |this, result, _| {
                        this.cloud_busy.remove(&id);
                        this.message = result.err();
                    },
                    cx,
                );
            }
            c::CloudRowAction::Cancel => {
                if let c::CloudRowStatus::Downloading { job_id, .. } = view.status {
                    let core = self.core.clone();
                    self.cloud_busy.insert(id.clone());
                    self.task(
                        async move {
                            core.cancel_cloud_download(&job_id)
                                .await
                                .map_err(|_| "Couldn't cancel the download.".into())
                        },
                        move |this, result, _| {
                            this.cloud_busy.remove(&id);
                            this.message = result.err();
                        },
                        cx,
                    );
                }
            }
            c::CloudRowAction::OpenWeb => {
                crate::app::accounts::open_videorc_page(
                    "https://videorc.com/account#cloud-recordings",
                    cx,
                );
            }
            c::CloudRowAction::Reveal => {}
        }
        cx.notify();
    }

    fn cloud_keys(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.cloud_focus.is_focused(window) {
            return;
        }
        let key = match event.keystroke.key.as_str() {
            "up" => "ArrowUp",
            "down" => "ArrowDown",
            "home" => "Home",
            "end" => "End",
            _ => return,
        };
        if self.cloud.move_active(key).is_some() {
            cx.stop_propagation();
            cx.notify();
        }
    }

    fn cloud_row_menu_items(
        &self,
        item: &c::CloudRecordingItem,
        row: &c::CloudRowView,
        online: bool,
        cx: &Context<Self>,
    ) -> Vec<KebabMenuItem> {
        let entries = c::cloud_row_menu(row, !online);
        entries
            .into_iter()
            .map(|entry| {
                let entity = cx.entity();
                let id = item.id.clone();
                let show_id = item.show_id.clone();
                let disabled = entry.disabled
                    || self.cloud_busy.contains(&item.id)
                    || (entry.command == c::CloudMenuCommand::ShowMarkers && show_id.is_empty());
                let command = entry.command;
                // "Open on videorc.com" names the site it opens now.
                let label = crate::app::accounts::videorc_words(entry.label, cx);
                KebabMenuItem::new(entry.id, label, move |window, cx| {
                    let id = id.clone();
                    let show_id = show_id.clone();
                    entity.update(cx, |this, cx| match command {
                        c::CloudMenuCommand::Run(action) => {
                            this.run_cloud_row_action(id, action, window, cx)
                        }
                        c::CloudMenuCommand::ShowMarkers => this.open_markers(show_id, window, cx),
                    });
                })
                .group(entry.group)
                .disabled(disabled)
            })
            .collect()
    }

    pub(super) fn cloud_body(&mut self, t: &Theme, cx: &mut Context<Self>) -> gpui::AnyElement {
        let data = self.core.data();
        let downloads = self.cloud_downloads_snapshot(&data.cloud_downloads);
        let now = chrono::Utc::now();
        let now_ms = now.timestamp_millis();
        let active_show_id = self.cloud_active_show_id();
        // Separate files: each take by its cloud recording (the journal,
        // then the shows' lists), read against when the shows were asked.
        let iso_takes = videorc_app_core::library::cloud_iso::cloud_iso_takes(
            &data.cloud_iso_journals,
            &data.cloud_iso_by_show,
            data.cloud_iso_checked_ms,
        );
        let view = c::cloud_tab_view(
            &self.cloud,
            &downloads,
            self.cloud_signed_in.unwrap_or(true),
            data.online,
            active_show_id.as_deref(),
            now_ms,
        );

        let mut header_actions = div().flex().items_center().gap(px(8.));
        if view.header_actions {
            if let Some(show_id) = view.markers_show.clone() {
                header_actions = header_actions.child(
                    Button::new("cloud-header-markers")
                        .label(c::SHOW_MARKERS)
                        .variant(ButtonVariant::Outline)
                        .disabled(!data.online)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.open_markers(show_id.clone(), window, cx);
                        })),
                );
            }
            header_actions = header_actions.child(
                Button::new("cloud-refresh")
                    .label(view.refresh_label)
                    .variant(ButtonVariant::Outline)
                    .disabled(!view.refresh_enabled || self.cloud_loading)
                    .on_click(cx.listener(|this, _, _, cx| this.refresh_cloud(cx))),
            );
        }

        let header = div()
            .flex()
            .items_start()
            .justify_between()
            .gap(px(12.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(
                        div()
                            .type_scale(text::SECTION)
                            .text_color(hsla(t.foreground))
                            .child(static_text_with_id("cloud-recordings-title", c::TITLE)),
                    )
                    .child(
                        div()
                            .type_scale(text::META)
                            .text_color(hsla(t.muted_foreground))
                            .child(static_text_with_id("cloud-recordings-desc", c::DESCRIPTION)),
                    ),
            )
            .child(header_actions);

        let mut body = div().flex().flex_col().gap(px(12.)).child(header);
        if let Some(message) = &self.message {
            body = body.child(Alert::new("cloud-action-error").title(message.clone()));
        }
        if view.offline_alert {
            body = body.child(Alert::new("cloud-offline").title("Videorc is reconnecting…"));
        }
        // A take that stopped a moment ago and isn't listed yet
        // (`ProcessingRow`): the list's first row while the cloud saves it.
        let processing = matches!(view.body, c::CloudBody::Rows { processing: true });
        body = match view.body {
            c::CloudBody::SignIn => body.child(
                Alert::new("cloud-sign-in").title(c::SIGN_IN_REASON).action(
                    Button::new("cloud-account")
                        .label("Sign in")
                        .on_click(cx.listener(|_, _, _, cx| {
                            cx.emit(Navigate(videorc_app_core::nav::PageId::Settings))
                        })),
                ),
            ),
            c::CloudBody::Loading => body.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .type_scale(text::META)
                    .text_color(hsla(t.muted_foreground))
                    .child(
                        videorc_kit::spinner::Spinner::new("cloud-loading")
                            .accessibility_label(c::LOADING),
                    )
                    .child(static_text_with_id("cloud-loading-text", c::LOADING)),
            ),
            c::CloudBody::Failed(error) => body.child(
                Alert::new("cloud-error").title(error).action(
                    Button::new("cloud-retry")
                        .label(c::TRY_AGAIN)
                        .on_click(cx.listener(|this, _, _, cx| this.refresh_cloud(cx))),
                ),
            ),
            c::CloudBody::Empty => body.child(
                div()
                    .id("cloud-empty")
                    .role(gpui::Role::Group)
                    .aria_label(c::EMPTY_TITLE)
                    .child(
                        Empty::new()
                            .title(c::EMPTY_TITLE)
                            .description(c::EMPTY_DESCRIPTION),
                    ),
            ),
            _ => body,
        };

        if !view.rows.is_empty() || processing {
            let active_id = view.active.clone();
            let mut rows = GroupedList::new().accessibility_label(c::TITLE);
            if processing {
                let line = ListRow::new("cloud-row-processing-inner", c::PROCESSING_TITLE)
                    .context(c::PROCESSING_DETAIL)
                    .leading(Spinner::new("cloud-processing-spinner").hidden(true))
                    .child(
                        Badge::new(c::PROCESSING_TAG)
                            .variant(BadgeVariant::Outline)
                            .icon(Spinner::new("cloud-processing-tag").size(12.).hidden(true)),
                    );
                rows = rows.item(
                    div()
                        .id("cloud-row-processing")
                        .role(gpui::Role::ListItem)
                        .aria_label(SharedString::from(format!(
                            "{} · {} · {}",
                            c::PROCESSING_TITLE,
                            c::PROCESSING_DETAIL,
                            c::PROCESSING_TAG
                        )))
                        .child(line.grouped()),
                );
            }
            for (item, row) in view.rows {
                let take_label = c::cloud_take_label(&item);
                let detail = c::cloud_row_detail(&item, &row, now);
                // "On videorc.com" and "Open on videorc.com" name the site
                // the button opens now.
                let status_label = crate::app::accounts::videorc_words(&row.status_label, cx);
                let context = format!(
                    "{} · {detail}",
                    c::cloud_orientation_label(&item.orientation)
                );
                let is_active = active_id.as_deref() == Some(item.id.as_str());
                let select_id = item.id.clone();
                let mut line = ListRow::new(
                    SharedString::from(format!("cloud-row-inner-{}", item.id)),
                    take_label.clone(),
                )
                .context(context.clone())
                .meta(status_label.clone())
                .selected(is_active)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.cloud.active = Some(select_id.clone());
                    this.cloud_focus.focus(window, cx);
                    cx.notify();
                }));

                if let Some(action) = row.action {
                    let id = item.id.clone();
                    let unavailable = matches!(action, c::CloudRowAction::Reveal);
                    let words = |text| crate::app::accounts::videorc_words(text, cx);
                    let (label, name, tooltip) = (
                        words(action.label()),
                        words(action.aria_label()),
                        words(action.tooltip()),
                    );
                    line = line.child(
                        Button::new(SharedString::from(format!("cloud-action-{id}")))
                            .label(label)
                            .accessibility_label(name)
                            .variant(ButtonVariant::Outline)
                            .size(ButtonSize::Xs)
                            .disabled(
                                unavailable
                                    || self.cloud_busy.contains(&id)
                                    || (action.needs_backend() && !data.online),
                            )
                            .tooltip(tooltip)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.run_cloud_row_action(id.clone(), action, window, cx)
                            })),
                    );
                }

                let menu_items = self.cloud_row_menu_items(&item, &row, data.online, cx);
                let context_items = self.cloud_row_menu_items(&item, &row, data.online, cx);
                line = line.child(
                    KebabMenu::new(
                        SharedString::from(format!("cloud-menu-{}", item.id)),
                        menu_items,
                    )
                    .label(c::ROW_MENU_LABEL),
                );

                let row_surface = KebabContextMenu::new(
                    SharedString::from(format!("cloud-context-{}", item.id)),
                    context_items,
                    div()
                        .id(SharedString::from(format!("cloud-row-{}", item.id)))
                        .role(gpui::Role::ListItem)
                        .aria_label(SharedString::from(format!(
                            "{take_label} · {context} · {status_label}"
                        )))
                        .child(line.grouped()),
                );

                if let Some(iso_take) =
                    self.cloud_iso_for_item(&item, &iso_takes, &data.cloud_iso_imports)
                {
                    let iso_el = self.separate_files_section(&iso_take, data.online, t, cx);
                    rows = rows.item(div().flex().flex_col().child(row_surface).child(iso_el));
                } else {
                    rows = rows.item(row_surface);
                }
            }

            let grid = div()
                .id("cloud-recordings-grid")
                .role(gpui::Role::Group)
                .aria_label(c::TITLE)
                .track_focus(&self.cloud_focus)
                .on_key_down(cx.listener(Self::cloud_keys))
                .child(rows);
            body = body.child(grid);
        }

        if let Some(footer) = view.footer {
            body = body.child(
                div()
                    .type_scale(text::META)
                    .text_color(hsla(t.muted_foreground))
                    .child(static_text_with_id("cloud-recordings-footer", footer)),
            );
        }

        if view.archive {
            body = body.child(self.archive_section(data.online, t, cx));
        }

        ScrollArea::new("cloud-library-scroll")
            .child(body)
            .into_any_element()
    }
}
