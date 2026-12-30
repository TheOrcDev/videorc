//! Schedule / Edit dialog (`ScheduleStreamDialog`, P860–P876).

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use gpui::{
    AnyElement, Context, Entity, FocusHandle, Focusable, KeyDownEvent, ObjectFit,
    PathPromptOptions, ScrollHandle, SharedString, Window, div, img, prelude::*, px,
};
use gpui_base::input::InputEvent;
use videorc_app_core::livestream::copy as page_copy;
use videorc_app_core::livestream::details::{self, Privacy, ThumbnailField};
use videorc_app_core::livestream::scheduled::{
    self, Event, Requested, ScheduleForm, TimeResolution,
};
use videorc_app_core::livestream::scheduled_copy as copy;
use videorc_app_core::studio::scheduled::{ScheduleSubmission, ScheduleSubmitFailure};
use videorc_kit::alert::{Alert, AlertVariant};
use videorc_kit::button::{Button, ButtonSize, ButtonVariant};
use videorc_kit::dialog::{Dialog, DialogHandle, DialogSize};
use videorc_kit::field::{Field as KitField, FieldError};
use videorc_kit::icon::{IconName, icon};
use videorc_kit::input::{Input, InputState};
use videorc_kit::label::static_text_with_id;
use videorc_kit::list_row::ListRow;
use videorc_kit::popover::Popover;
use videorc_kit::section_label::SectionLabel;
use videorc_kit::segmented_control::{Segment, SegmentedControl};
use videorc_kit::select::Select;
use videorc_kit::shortcut_keys::ShortcutKeys;
use videorc_kit::switch::Switch;
use videorc_kit::tabular_nums::TabularNums;
use videorc_kit::textarea::TextareaState;
use videorc_kit::theme::{self, TypeScale, hsla};
use videorc_kit::tokens::{Color, Theme, radius, text};
use videorc_kit::tooltip::tooltip;

use super::thumbnail::{ThumbnailProbe, fit_preview_box, scheduled_thumbnail_path};
use super::{DestinationsPanel, DestinationsTab};
use crate::screens::broadcast_fields::{description_box, privacy_from_value, privacy_value};
use crate::screens::dialogs::{after_open_change, hold_on_enter, submit_on_enter};

/// Debounce before asking the backend to confirm a wall time (`150 ms`).
const RESOLVE_TIME_DEBOUNCE: Duration = Duration::from_millis(150);

/// One row of the Time zone list: left aligned across the list, as every
/// other dropdown's options are, and marked while it is the zone chosen. A
/// Ghost button centred its words (release check e24c).
fn time_zone_option(index: usize, label: impl Into<SharedString>, selected: bool) -> ListRow {
    ListRow::new(
        SharedString::from(format!("schedule-timezone-opt-{index}")),
        label,
    )
    .compact(true)
    .selected(selected)
}

/// The ink of the submit button's shortcut chip: the filled Default button's
/// own. `primary_foreground` is the same colour in the stock looks, but under
/// a Windows contrast theme it is `HighlightText`, which all but vanishes on
/// the button's `ButtonFace` plate.
fn submit_chip_ink(t: &Theme) -> Color {
    t.chrome_fill_ink
}

/// Maximum time zone rows rendered at once when the search box is empty.
const ZONE_LIST_IDLE_LIMIT: usize = 80;

/// Each submit's token, unique for the process: a finished save answers only
/// the editor still waiting on that token, even after the same event was
/// closed and opened again.
static SUBMISSIONS: AtomicU64 = AtomicU64::new(1);

/// Each opened editor's instance token, unique for the process: async time
/// resolutions, thumbnail imports, and conflict reloads answer only the editor
/// that started them.
static EDITOR_INSTANCES: AtomicU64 = AtomicU64::new(1);

/// `AUDIENCE_ITEMS`: YouTube's made-for-kids answer, matching Electron.
const AUDIENCE_ITEMS: [(&str, &str); 2] = [("false", copy::NOT_FOR_KIDS), ("true", copy::FOR_KIDS)];

/// What a finished submit does to the dialog.
#[derive(Debug, PartialEq)]
enum SubmitOutcome {
    /// Its dialog closed, or a newer submit or dialog took its place.
    Stale,
    /// Saved (and published when requested): the dialog closes.
    Saved,
    /// Failed with the form's sentence, optional revision conflict, and any
    /// latest backend event to carry forward on retry.
    Failed(ScheduleSubmitFailure),
}

fn submit_outcome(
    waiting: Option<u64>,
    token: u64,
    result: Result<Result<(), ScheduleSubmitFailure>, ()>,
) -> SubmitOutcome {
    if waiting != Some(token) {
        return SubmitOutcome::Stale;
    }
    match result {
        Ok(Ok(())) => SubmitOutcome::Saved,
        Ok(Err(failure)) => SubmitOutcome::Failed(failure),
        Err(()) => SubmitOutcome::Failed(ScheduleSubmitFailure {
            message: copy::RECONNECTING.to_string(),
            conflict: false,
            latest: None,
        }),
    }
}

pub(super) struct ScheduleEditor {
    /// Process-unique token binding async responses to this editor instance.
    pub instance: u64,
    pub provider: String,
    /// Opened from an existing event (Edit), not Schedule.
    pub editing: bool,
    /// Stable id generated when opening a new form so retries reuse one draft.
    pub event_id: String,
    pub revision: u64,
    /// Already published on the platform: saves become updates.
    pub published: bool,
    pub watch_url: Option<String>,
    pub account_id: String,
    pub privacy: Privacy,
    /// `None` until explicitly chosen for a new YouTube event.
    pub made_for_kids: Option<bool>,
    pub time_zone: String,
    pub offset_choice: Option<String>,
    pub available_for_replay: bool,
    pub thumbnail_asset_id: Option<String>,
    pub thumbnail_field: ThumbnailField,
    pub thumbnail_probe: Option<ThumbnailProbe>,
    pub thumbnail_import_epoch: u64,
    pub title: Entity<InputState>,
    pub description: Entity<TextareaState>,
    /// The dialog's body, which follows the description's caret.
    pub scroll: ScrollHandle,
    pub start: Entity<InputState>,
    pub planned_end: Entity<InputState>,
    pub zone_search: Entity<InputState>,
    pub zone_open: bool,
    pub zone_query: String,
    pub zone_catalog: Vec<(String, String)>,
    pub title_touched: bool,
    pub dirty: bool,
    pub pending_open_setup: bool,
    pub syncing: bool,
    pub resolution: Option<TimeResolution>,
    pub time_error: Option<String>,
    pub resolve_epoch: u64,
    pub conflict: bool,
    pub saving: bool,
    pub submission: Option<u64>,
    pub error: Option<String>,
    pub dialog: DialogHandle,
    pub discard_dialog: DialogHandle,
    pub return_focus: Option<FocusHandle>,
}

impl ScheduleEditor {
    fn sync_thumbnail_preview(&mut self, user_data_dir: &std::path::Path) {
        let Some(id) = self
            .thumbnail_asset_id
            .as_deref()
            .filter(|id| !id.is_empty())
        else {
            self.thumbnail_probe = None;
            return;
        };
        if self
            .thumbnail_probe
            .as_ref()
            .is_some_and(|probe| probe.asset_id == id)
        {
            return;
        }
        #[cfg(debug_assertions)]
        super::thumbnail::ensure_smoke_thumbnail_fixture(user_data_dir, id);

        let loaded = scheduled_thumbnail_path(user_data_dir, id).and_then(|path| {
            let (width, height) = image::image_dimensions(&path).ok()?;
            Some((path, width, height))
        });
        match &loaded {
            Some((_, width, height)) => {
                self.thumbnail_field.picked();
                self.thumbnail_field.preview_loaded(id, *width, *height);
            }
            None => {
                self.thumbnail_field.preview_failed(id);
            }
        }
        self.thumbnail_probe = Some(ThumbnailProbe {
            asset_id: id.to_string(),
            loaded,
        });
    }

    fn apply_local_time_preview(&mut self, local_start: &str) {
        match scheduled::resolve_local_time_preview(
            local_start,
            &self.time_zone,
            self.offset_choice.as_deref(),
        ) {
            Ok(res) => {
                self.time_error = if res.start_utc.is_some() {
                    None
                } else {
                    Some(copy::OCCURS_TWICE.to_string())
                };
                self.resolution = Some(res);
            }
            Err(err) => {
                self.resolution = None;
                self.time_error = Some(err);
            }
        }
    }

    fn requested(&self, cx: &gpui::App) -> Requested {
        let planned_end = self.planned_end.read(cx).value().trim().to_string();
        Requested {
            title: self.title.read(cx).value().to_string(),
            description: self.description.read(cx).value().to_string(),
            privacy: privacy_value(self.privacy).to_string(),
            made_for_kids: if self.provider == "x" {
                false
            } else {
                self.made_for_kids.unwrap_or(false)
            },
            local_start: self.start.read(cx).value().trim().to_string(),
            time_zone: self.time_zone.clone(),
            offset_choice: self.offset_choice.clone(),
            thumbnail_asset_id: self.thumbnail_asset_id.clone(),
            planned_end_local: if self.provider == "x" {
                (!planned_end.is_empty()).then_some(planned_end)
            } else {
                None
            },
            available_for_replay: (self.provider == "x").then_some(self.available_for_replay),
        }
    }
}

impl DestinationsPanel {
    fn schedule_provider_capability(&self, provider: &str) -> scheduled::ProviderCapability {
        let state = self.effective_scheduled_state();
        if let Some(caps) = state.capabilities.as_ref() {
            let cap = caps.provider(provider);
            if !cap.accounts.is_empty() || cap.reason.is_some() || cap.available {
                return cap;
            }
        }
        let platforms = self.studio.platforms_now();
        let accounts: Vec<scheduled::Account> = platforms
            .accounts
            .iter()
            .filter(|a| a.platform == provider)
            .map(|a| scheduled::Account {
                account_id: a.account_id.clone(),
                account_label: a.account_label.clone(),
            })
            .collect();
        scheduled::ProviderCapability {
            provider: provider.to_string(),
            available: !accounts.is_empty(),
            reason: None,
            accounts,
        }
    }

    fn effective_scheduled_state(&self) -> videorc_app_core::studio::scheduled::ScheduledState {
        #[cfg(debug_assertions)]
        if let Some(ov) = &self.smoke_upcoming {
            return ov.state.clone();
        }
        self.scheduled.clone()
    }

    pub(super) fn open_schedule(
        &mut self,
        provider: String,
        event: Option<Event>,
        trigger_focus: Option<FocusHandle>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let return_focus = trigger_focus.or_else(|| window.focused(cx));
        let title = cx.new(|cx| InputState::new(window, cx).placeholder("Untitled livestream"));
        let description = cx.new(|cx| TextareaState::new(window, cx).placeholder("Optional"));
        let start = cx.new(|cx| InputState::new(window, cx).placeholder("YYYY-MM-DDTHH:MM"));
        let planned_end = cx.new(|cx| InputState::new(window, cx).placeholder("YYYY-MM-DDTHH:MM"));
        let zone_search =
            cx.new(|cx| InputState::new(window, cx).placeholder(copy::SEARCH_TIME_ZONES));

        let cap = self.schedule_provider_capability(&provider);
        let default_account = if cap.accounts.len() == 1 {
            cap.accounts[0].account_id.clone()
        } else {
            String::new()
        };

        let editing = event.is_some();
        let (event_id, revision, published, watch_url, account_id, metadata, made_for_kids) =
            if let Some(event) = event {
                (
                    event.id,
                    event.revision.as_u64().unwrap_or(0),
                    event.provider_event_id.is_some(),
                    event.watch_url,
                    event.account_id.unwrap_or(default_account),
                    event.requested.clone(),
                    Some(event.requested.made_for_kids),
                )
            } else {
                let tz = scheduled::system_time_zone();
                let meta = scheduled::fresh_metadata(&provider, chrono::Utc::now(), &tz);
                (
                    uuid::Uuid::new_v4().to_string(),
                    0,
                    false,
                    None,
                    default_account,
                    meta,
                    None,
                )
            };

        let title_value = metadata.title.clone();
        let description_value = metadata.description.clone();
        let start_value = metadata.local_start.clone();
        let planned_end_value = metadata.planned_end_local.clone().unwrap_or_default();
        let privacy = privacy_from_value(&metadata.privacy);
        let time_zone = if metadata.time_zone.is_empty() {
            scheduled::system_time_zone()
        } else {
            metadata.time_zone.clone()
        };
        let available_for_replay = metadata.available_for_replay.unwrap_or(true);
        let thumbnail_asset_id = metadata.thumbnail_asset_id.clone();

        title.update(cx, |input, cx| input.set_value(title_value, window, cx));
        description.update(cx, |input, cx| {
            input.set_value(description_value, window, cx)
        });
        start.update(cx, |input, cx| {
            input.set_value(start_value.clone(), window, cx)
        });
        planned_end.update(cx, |input, cx| {
            input.set_value(planned_end_value, window, cx)
        });

        cx.subscribe(&title, |this, _, event: &InputEvent, cx| {
            if !matches!(event, InputEvent::Change) {
                return;
            }
            if let Some(editor) = this.schedule.as_mut()
                && !editor.syncing
            {
                editor.title_touched = true;
                editor.dirty = true;
                cx.notify();
            }
        })
        .detach();

        cx.subscribe(&description, |this, _, event: &InputEvent, cx| {
            if !matches!(event, InputEvent::Change) {
                return;
            }
            if let Some(editor) = this.schedule.as_mut()
                && !editor.syncing
            {
                editor.dirty = true;
                cx.notify();
            }
        })
        .detach();

        cx.subscribe(&start, |this, state, event: &InputEvent, cx| {
            if !matches!(event, InputEvent::Change) {
                return;
            }
            let value = state.read(cx).value().trim().to_string();
            let should_resolve = if let Some(editor) = this.schedule.as_mut()
                && !editor.syncing
            {
                editor.dirty = true;
                editor.offset_choice = None;
                editor.apply_local_time_preview(&value);
                true
            } else {
                false
            };
            if should_resolve {
                this.schedule_resolve_time_debounced(cx);
                cx.notify();
            }
        })
        .detach();

        cx.subscribe(&planned_end, |this, _, event: &InputEvent, cx| {
            if !matches!(event, InputEvent::Change) {
                return;
            }
            let should_resolve = if let Some(editor) = this.schedule.as_mut()
                && !editor.syncing
            {
                editor.dirty = true;
                true
            } else {
                false
            };
            if should_resolve {
                this.schedule_resolve_time_debounced(cx);
                cx.notify();
            }
        })
        .detach();

        cx.subscribe(&zone_search, |this, state, event: &InputEvent, cx| {
            if !matches!(event, InputEvent::Change) {
                return;
            }
            let query = state.read(cx).value().to_string();
            if let Some(editor) = this.schedule.as_mut() {
                editor.zone_query = query;
                cx.notify();
            }
        })
        .detach();

        let dialog = DialogHandle::new(false);
        dialog.open(window, cx);
        let discard_dialog = DialogHandle::new(false);
        let instance = EDITOR_INSTANCES.fetch_add(1, Ordering::Relaxed);

        let mut editor = ScheduleEditor {
            instance,
            provider,
            editing,
            event_id,
            revision,
            published,
            watch_url,
            account_id,
            privacy,
            made_for_kids,
            time_zone,
            offset_choice: metadata.offset_choice,
            available_for_replay,
            thumbnail_asset_id,
            thumbnail_field: ThumbnailField::default(),
            thumbnail_probe: None,
            thumbnail_import_epoch: 0,
            title,
            description,
            scroll: ScrollHandle::new(),
            start,
            planned_end,
            zone_search,
            zone_open: false,
            zone_query: String::new(),
            zone_catalog: Vec::new(),
            title_touched: editing,
            dirty: false,
            pending_open_setup: false,
            syncing: false,
            resolution: None,
            time_error: None,
            resolve_epoch: 0,
            conflict: false,
            saving: false,
            submission: None,
            error: None,
            dialog,
            discard_dialog,
            return_focus,
        };
        editor.apply_local_time_preview(&start_value);
        editor.sync_thumbnail_preview(&self.user_data_dir);
        self.schedule = Some(editor);
        self.schedule_resolve_time_debounced(cx);
        cx.notify();
    }

    fn schedule_resolve_time_debounced(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = self.schedule.as_mut() else {
            return;
        };
        editor.resolve_epoch = editor.resolve_epoch.wrapping_add(1);
        let instance = editor.instance;
        let epoch = editor.resolve_epoch;
        let local_start = editor.start.read(cx).value().trim().to_string();
        let time_zone = editor.time_zone.clone();
        let offset_choice = editor.offset_choice.clone();
        let planned_end_local = if editor.provider == "x" {
            let v = editor.planned_end.read(cx).value().trim().to_string();
            (!v.is_empty()).then_some(v)
        } else {
            None
        };
        let studio = self.studio.clone();
        let runtime = self.runtime.clone();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(RESOLVE_TIME_DEBOUNCE).await;
            let still_current = this
                .read_with(cx, |this, _| {
                    this.schedule
                        .as_ref()
                        .is_some_and(|e| e.instance == instance && e.resolve_epoch == epoch)
                })
                .unwrap_or(false);
            if !still_current {
                return;
            }
            let result = runtime
                .spawn(async move {
                    studio
                        .scheduled_resolve_time(
                            &local_start,
                            &time_zone,
                            offset_choice.as_deref(),
                            planned_end_local.as_deref(),
                        )
                        .await
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                let Some(editor) = this.schedule.as_mut() else {
                    return;
                };
                if editor.instance != instance || editor.resolve_epoch != epoch {
                    return;
                }
                match result {
                    Ok(Ok(resolution)) => {
                        editor.time_error = if resolution.start_utc.is_some() {
                            None
                        } else {
                            Some(copy::OCCURS_TWICE.to_string())
                        };
                        editor.resolution = Some(resolution);
                        cx.notify();
                    }
                    Ok(Err(error)) if error.code != "reconnecting" => {
                        editor.resolution = None;
                        editor.time_error = Some(error.message);
                        cx.notify();
                    }
                    _ => {}
                }
            });
        })
        .detach();
    }

    pub(super) fn request_close_schedule(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.schedule.as_mut() else {
            return;
        };
        if editor.saving {
            if !editor.dialog.is_open() {
                editor.dialog.open(window, cx);
            }
            return;
        }
        if editor.dirty {
            if !editor.dialog.is_open() {
                editor.dialog.open(window, cx);
            }
            if !editor.discard_dialog.is_open() {
                editor.discard_dialog.open(window, cx);
            }
            cx.notify();
            return;
        }
        self.close_schedule(window, cx);
    }

    pub(super) fn close_schedule(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.schedule.take() else {
            return;
        };
        if editor.discard_dialog.is_open() {
            editor.discard_dialog.close(window, cx);
        }
        if editor.dialog.is_open() {
            editor.dialog.close(window, cx);
        }
        if let Some(focus) = editor.return_focus {
            window.defer(cx, move |window, cx| focus.focus(window, cx));
        }
        cx.notify();
    }

    fn request_open_setup_from_schedule(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.schedule.as_mut() else {
            return;
        };
        if editor.saving {
            return;
        }
        if editor.dirty {
            editor.pending_open_setup = true;
            self.request_close_schedule(window, cx);
            return;
        }
        self.set_tab(DestinationsTab::Setup, cx);
        self.close_schedule(window, cx);
    }

    fn choose_schedule_thumbnail(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = self.schedule.as_mut() else {
            return;
        };
        if editor.saving {
            return;
        }
        editor.thumbnail_import_epoch = editor.thumbnail_import_epoch.wrapping_add(1);
        let instance = editor.instance;
        let thumb_epoch = editor.thumbnail_import_epoch;
        editor.thumbnail_field.choose_started();
        cx.notify();
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(page_copy::CHOOSE_THUMBNAIL.into()),
        });
        let studio = self.studio.clone();
        let backend = self.backend.clone();
        let runtime = self.runtime.clone();
        cx.spawn(async move |this, cx| {
            let paths = picked.await;
            let Ok(Ok(Some(paths))) = paths else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let result = runtime
                .spawn(super::thumbnail::import_thumbnail_file(
                    studio, backend, path,
                ))
                .await;
            let _ = this.update(cx, |this, cx| {
                let user_data_dir = this.user_data_dir.clone();
                let Some(editor) = this.schedule.as_mut() else {
                    return;
                };
                if editor.instance != instance || editor.thumbnail_import_epoch != thumb_epoch {
                    return;
                }
                match result {
                    Ok(Ok(id)) => {
                        editor.thumbnail_field.picked();
                        editor.thumbnail_probe = None;
                        editor.thumbnail_asset_id = Some(id);
                        editor.dirty = true;
                        editor.sync_thumbnail_preview(&user_data_dir);
                    }
                    Ok(Err(message)) => {
                        editor.thumbnail_field.import_failed(&message);
                        editor.error = Some(message);
                    }
                    Err(_) => {
                        editor.thumbnail_field.import_failed(copy::RECONNECTING);
                        editor.error = Some(copy::RECONNECTING.to_string());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn remove_schedule_thumbnail(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = self.schedule.as_mut() else {
            return;
        };
        editor.thumbnail_import_epoch = editor.thumbnail_import_epoch.wrapping_add(1);
        editor.thumbnail_field.removed();
        editor.thumbnail_probe = None;
        editor.thumbnail_asset_id = None;
        editor.dirty = true;
        cx.notify();
    }

    fn reload_schedule_conflict(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.schedule.as_mut() else {
            return;
        };
        if editor.saving {
            return;
        }
        let instance = editor.instance;
        let event_id = editor.event_id.clone();
        editor.saving = true;
        editor.error = None;
        cx.notify();
        let studio = self.studio.clone();
        let runtime = self.runtime.clone();
        let window_handle = window.window_handle();
        cx.spawn(async move |this, cx| {
            let result = runtime
                .spawn(async move { studio.scheduled_reload_conflict(&event_id).await })
                .await;
            let _ = window_handle.update(cx, |_, window, cx| {
                let _ = this.update(cx, |this, cx| {
                    let user_data_dir = this.user_data_dir.clone();
                    let Some(editor) = this.schedule.as_mut() else {
                        return;
                    };
                    if editor.instance != instance {
                        return;
                    }
                    editor.saving = false;
                    match result {
                        Ok(Ok(latest)) => {
                            editor.syncing = true;
                            editor.thumbnail_import_epoch =
                                editor.thumbnail_import_epoch.wrapping_add(1);
                            editor.revision = latest.revision.as_u64().unwrap_or(editor.revision);
                            editor.published = latest.provider_event_id.is_some();
                            editor.watch_url = latest.watch_url;
                            editor.privacy = privacy_from_value(&latest.requested.privacy);
                            editor.made_for_kids = Some(latest.requested.made_for_kids);
                            editor.time_zone = latest.requested.time_zone.clone();
                            editor.offset_choice = latest.requested.offset_choice.clone();
                            editor.available_for_replay =
                                latest.requested.available_for_replay.unwrap_or(true);
                            editor.thumbnail_asset_id = latest.requested.thumbnail_asset_id.clone();
                            editor.thumbnail_probe = None;
                            editor.sync_thumbnail_preview(&user_data_dir);
                            let title = latest.requested.title.clone();
                            let desc = latest.requested.description.clone();
                            let start = latest.requested.local_start.clone();
                            let end = latest
                                .requested
                                .planned_end_local
                                .clone()
                                .unwrap_or_default();
                            editor
                                .title
                                .update(cx, |input, cx| input.set_value(title, window, cx));
                            editor
                                .description
                                .update(cx, |input, cx| input.set_value(desc, window, cx));
                            editor
                                .start
                                .update(cx, |input, cx| input.set_value(start.clone(), window, cx));
                            editor
                                .planned_end
                                .update(cx, |input, cx| input.set_value(end, window, cx));
                            editor.syncing = false;
                            editor.conflict = false;
                            editor.error = None;
                            editor.dirty = false;
                            editor.apply_local_time_preview(&start);
                            this.schedule_resolve_time_debounced(cx);
                        }
                        Ok(Err(message)) => {
                            editor.error = Some(message);
                        }
                        Err(_) => {
                            editor.error = Some(copy::RECONNECTING.to_string());
                        }
                    }
                    cx.notify();
                });
            });
        })
        .detach();
    }

    pub(super) fn schedule_dialog(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(editor) = &self.schedule else {
            return div().into_any_element();
        };
        if !editor.dialog.is_open() {
            return div().into_any_element();
        }
        let t = *theme::current(window, cx).theme();
        let entity = cx.entity();
        let label = scheduled::provider_label(&editor.provider);
        let noun = scheduled::provider_noun(&editor.provider);
        let is_x = editor.provider == "x";
        let heading = if editor.published {
            copy::edit_title(label, noun)
        } else {
            copy::schedule_on(label)
        };
        let description = if is_x {
            copy::X_DESCRIPTION
        } else {
            copy::YOUTUBE_DESCRIPTION
        };

        let provider_cap = self.schedule_provider_capability(&editor.provider);
        let accounts = &provider_cap.accounts;
        let account_noun = if is_x {
            copy::X_ACCOUNT
        } else {
            copy::YOUTUBE_CHANNEL
        };

        let title_text = editor.title.read(cx).value().to_string();
        let description_text = editor.description.read(cx).value().to_string();
        let start_text = editor.start.read(cx).value().trim().to_string();
        let planned_end_text = editor.planned_end.read(cx).value().trim().to_string();
        let (title_issue, description_issue) =
            details::info_issues(&title_text, &description_text, editor.title_touched);
        let planned_end_err = scheduled::planned_end_error(
            &editor.provider,
            &start_text,
            (!planned_end_text.is_empty()).then_some(planned_end_text.as_str()),
        );
        let audience_str = match editor.made_for_kids {
            Some(true) => "true",
            Some(false) => "false",
            None => "",
        };
        let resolved_utc = editor
            .resolution
            .as_ref()
            .and_then(|r| r.start_utc.as_deref());
        let blocked_reason = scheduled::schedule_blocked_reason(&ScheduleForm {
            provider: &editor.provider,
            account_id: &editor.account_id,
            title: &title_text,
            description: &description_text,
            audience: audience_str,
            planned_end_error: planned_end_err,
            time_error: editor.time_error.as_deref(),
            resolving: resolved_utc.is_none(),
        });
        let valid = blocked_reason.is_none();

        let at_utc = resolved_utc
            .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
            .map(|dt| dt.with_timezone(&chrono::Utc))
            .unwrap_or_else(chrono::Utc::now);

        // --- Account field (P861, P862) ---
        let mut account_select = Select::new("schedule-account")
            .accessibility_label(account_noun)
            .full_width(true)
            .placeholder(if is_x {
                copy::CHOOSE_CONNECTED_ACCOUNT
            } else {
                copy::CHOOSE_CONNECTED_CHANNEL
            })
            .disabled(editor.editing || editor.revision > 0 || accounts.is_empty() || editor.saving)
            .value(
                (!editor.account_id.is_empty())
                    .then(|| SharedString::from(editor.account_id.clone())),
            )
            .on_change({
                let entity = entity.clone();
                move |value: SharedString, _, cx| {
                    entity.update(cx, |this, cx| {
                        if let Some(editor) = this.schedule.as_mut() {
                            editor.account_id = value.to_string();
                            editor.dirty = true;
                        }
                        cx.notify();
                    });
                }
            });
        for account in accounts {
            account_select =
                account_select.option(account.account_id.clone(), account.account_label.clone());
        }
        let mut account_field = KitField::new("schedule-account-field")
            .label(account_noun)
            .invalid(accounts.is_empty())
            .child(account_select);
        if accounts.is_empty() {
            account_field = account_field.footer(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(6.))
                    .type_scale(text::META)
                    .text_color(hsla(t.muted_foreground))
                    .child(static_text_with_id(
                        "schedule-sign-in-first",
                        copy::sign_in_first(label),
                    ))
                    .child(
                        Button::new("schedule-open-setup")
                            .label(copy::OPEN_SETUP)
                            .variant(ButtonVariant::Outline)
                            .size(ButtonSize::Xs)
                            .disabled(editor.saving)
                            .on_click({
                                let entity = entity.clone();
                                move |_, window, cx| {
                                    entity.update(cx, |this, cx| {
                                        this.request_open_setup_from_schedule(window, cx);
                                    });
                                }
                            }),
                    ),
            );
        }

        // --- Broadcast info fields (P863) ---
        let title_field = KitField::new("schedule-title")
            .label(page_copy::TITLE)
            .label_end(
                div()
                    .type_scale(text::META)
                    .text_color(hsla(t.muted_foreground))
                    .tabular_nums()
                    .child(details::title_counter(&title_text)),
            )
            // Enter in a field keeps the form (Ctrl+Enter sends it); left to
            // the Dialog it closed the form with all of it lost.
            .child(hold_on_enter(
                Input::new("schedule-title-input", &editor.title)
                    .accessibility_label(page_copy::TITLE)
                    .disabled(editor.saving)
                    .invalid(title_issue.is_some()),
            ))
            // On the label line, as in Stream details: nothing below moves.
            .when_some(title_issue, |field, error| {
                field.label_after(FieldError::new(error))
            });

        let description_field = KitField::new("schedule-description")
            .label(page_copy::DESCRIPTION)
            .child(
                description_box(
                    "schedule-description-input",
                    &editor.description,
                    &editor.scroll,
                )
                .accessibility_label(page_copy::DESCRIPTION)
                .disabled(editor.saving)
                .invalid(description_issue.is_some()),
            )
            .when_some(description_issue, |field, error| field.error(error));

        let privacy_field = (!is_x).then(|| {
            let mut control = SegmentedControl::new("schedule-privacy")
                .full(true)
                .accessibility_label(page_copy::PRIVACY)
                .disabled(editor.saving)
                .value(Some(SharedString::from(privacy_value(editor.privacy))))
                .on_change({
                    let entity = entity.clone();
                    move |value: SharedString, _, cx| {
                        let next = privacy_from_value(value.as_ref());
                        entity.update(cx, |this, cx| {
                            if let Some(editor) = this.schedule.as_mut() {
                                editor.privacy = next;
                                editor.dirty = true;
                            }
                            cx.notify();
                        });
                    }
                });
            for option in Privacy::ALL {
                control = control.option(Segment::new(privacy_value(option), option.label()));
            }
            KitField::new("schedule-privacy-field")
                .label(page_copy::PRIVACY)
                .description(editor.privacy.hint())
                .child(control)
        });

        // --- When section (P864, P865, P866, P867) ---
        let start_summary = resolved_utc.map(|utc| {
            scheduled::format_scheduled_start(utc, &editor.time_zone, chrono::Utc::now())
        });
        let mut start_field = KitField::new("schedule-start")
            .label(copy::DATE_AND_TIME)
            .child(hold_on_enter(
                Input::new("schedule-start-input", &editor.start)
                    .accessibility_label(copy::DATE_AND_TIME)
                    .disabled(editor.saving)
                    .invalid(editor.time_error.is_some()),
            ));
        if let Some(err) = &editor.time_error {
            start_field = start_field.error(err.clone());
        } else if let Some(summary) = start_summary.filter(|s| !s.is_empty()) {
            start_field = start_field.description(summary);
        }

        let planned_end_field = is_x.then(|| {
            let mut field = KitField::new("schedule-end")
                .label(copy::PLANNED_END)
                .child(hold_on_enter(
                    Input::new("schedule-end-input", &editor.planned_end)
                        .accessibility_label(copy::PLANNED_END)
                        .disabled(editor.saving)
                        .invalid(planned_end_err.is_some()),
                ));
            if let Some(err) = planned_end_err {
                field = field.error(err);
            } else {
                field = field.description(copy::PLANNED_LENGTH);
            }
            field
        });

        // Searchable Time zone picker (P866)
        let tz_display = scheduled::time_zone_label(&editor.time_zone, at_utc);
        let tz_query = editor.zone_query.clone();
        let tz_search = editor.zone_search.clone();
        let tz_open = editor.zone_open;
        let tz_current = editor.time_zone.clone();
        let tz_items = if tz_open {
            let filtered = scheduled::filter_time_zones(&editor.zone_catalog, &tz_query);
            if tz_query.trim().is_empty() && filtered.len() > ZONE_LIST_IDLE_LIMIT {
                filtered[..ZONE_LIST_IDLE_LIMIT].to_vec()
            } else {
                filtered
            }
        } else {
            Vec::new()
        };
        let tz_popover = Popover::new("schedule-timezone-popover")
            .open(tz_open)
            .width(320.)
            .flush()
            .on_open_change({
                let entity = entity.clone();
                let search = tz_search.clone();
                move |open, window, cx| {
                    entity.update(cx, |this, cx| {
                        if let Some(editor) = this.schedule.as_mut() {
                            editor.zone_open = open;
                            if open {
                                editor.zone_catalog = scheduled::all_time_zones(at_utc);
                                editor.zone_query.clear();
                                search.update(cx, |input, cx| {
                                    input.set_value("", window, cx);
                                });
                                let focus = search.read(cx).focus_handle(cx);
                                window.defer(cx, move |window, cx| focus.focus(window, cx));
                            }
                        }
                        cx.notify();
                    });
                }
            })
            .trigger(
                Button::new("schedule-timezone")
                    .label(tz_display)
                    .icon_end(IconName::CaretDown)
                    .variant(ButtonVariant::Outline)
                    .accessibility_label(copy::TIME_ZONE)
                    .disabled(editor.saving),
            )
            .content({
                let entity = entity.clone();
                let search = tz_search.clone();
                move |_, _| {
                    let mut list = div()
                        .id("schedule-timezone-list")
                        .max_h(px(220.))
                        .overflow_y_scroll()
                        .flex()
                        .flex_col()
                        .p(px(4.));
                    if tz_items.is_empty() {
                        list = list.child(
                            div()
                                .px(px(8.))
                                .py(px(12.))
                                .type_scale(text::META)
                                .text_color(hsla(t.muted_foreground))
                                .child(static_text_with_id(
                                    "schedule-timezone-empty",
                                    copy::NO_TIME_ZONES_FOUND,
                                )),
                        );
                    } else {
                        for (index, (zone_id, zone_label)) in tz_items.iter().enumerate() {
                            let picked = zone_id.clone();
                            let entity = entity.clone();
                            list = list.child(
                                time_zone_option(index, zone_label.clone(), *zone_id == tz_current)
                                    .on_click(move |_, _, cx| {
                                        let picked = picked.clone();
                                        entity.update(cx, |this, cx| {
                                            if let Some(editor) = this.schedule.as_mut() {
                                                let current_start = editor
                                                    .start
                                                    .read(cx)
                                                    .value()
                                                    .trim()
                                                    .to_string();
                                                editor.time_zone = picked;
                                                editor.offset_choice = None;
                                                editor.zone_open = false;
                                                editor.dirty = true;
                                                editor.apply_local_time_preview(&current_start);
                                            }
                                            this.schedule_resolve_time_debounced(cx);
                                            cx.notify();
                                        });
                                    }),
                            );
                        }
                    }
                    div()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .p(px(8.))
                                .border_b_1()
                                .border_color(hsla(t.border))
                                .child(
                                    Input::new("schedule-timezone-search", &search)
                                        .accessibility_label(copy::SEARCH_TIME_ZONES),
                                ),
                        )
                        .child(list)
                }
            });
        let timezone_field = KitField::new("schedule-timezone-field")
            .label(copy::TIME_ZONE)
            .child(tz_popover);

        // DST repeated-hour choice (P867)
        let offset_field = editor
            .resolution
            .as_ref()
            .and_then(|r| r.repeated_hour_offsets)
            .map(|[earlier, later]| {
                let first_label = copy::first_at(&scheduled::format_gmt_offset(earlier));
                let second_label = copy::second_at(&scheduled::format_gmt_offset(later));
                let select = Select::new("schedule-offset")
                    .accessibility_label(copy::HAPPENS_TWICE)
                    .full_width(true)
                    .placeholder(copy::CHOOSE_WHICH)
                    .disabled(editor.saving)
                    .value(editor.offset_choice.clone().map(SharedString::from))
                    .option("earlier", first_label)
                    .option("later", second_label)
                    .on_change({
                        let entity = entity.clone();
                        move |value: SharedString, _, cx| {
                            let choice = value.to_string();
                            entity.update(cx, |this, cx| {
                                if let Some(editor) = this.schedule.as_mut() {
                                    let current_start =
                                        editor.start.read(cx).value().trim().to_string();
                                    editor.offset_choice = Some(choice);
                                    editor.dirty = true;
                                    editor.apply_local_time_preview(&current_start);
                                }
                                this.schedule_resolve_time_debounced(cx);
                                cx.notify();
                            });
                        }
                    });
                KitField::new("schedule-offset-field")
                    .label(copy::HAPPENS_TWICE)
                    .description(copy::CLOCKS_GO_BACK)
                    .child(select)
            });

        // --- Platform settings section (P868, P869) ---
        let platform_settings = if is_x {
            let replay_field = KitField::new("schedule-replay-field")
                .horizontal()
                .label(copy::KEEP_REPLAY)
                .child(
                    Switch::new("schedule-replay")
                        .accessibility_label(copy::KEEP_REPLAY)
                        .checked(editor.available_for_replay)
                        .disabled(editor.saving)
                        .on_change({
                            let entity = entity.clone();
                            move |checked, _, cx| {
                                entity.update(cx, |this, cx| {
                                    if let Some(editor) = this.schedule.as_mut() {
                                        editor.available_for_replay = checked;
                                        editor.dirty = true;
                                    }
                                    cx.notify();
                                });
                            }
                        }),
                );
            div().child(replay_field)
        } else {
            let mut audience_select = Select::new("schedule-audience")
                .accessibility_label(copy::MADE_FOR_KIDS)
                .full_width(true)
                .placeholder(copy::CHOOSE_AUDIENCE_PLACEHOLDER)
                .disabled(editor.published || editor.saving)
                .value(
                    editor
                        .made_for_kids
                        .map(|v| SharedString::from(if v { "true" } else { "false" })),
                )
                .on_change({
                    let entity = entity.clone();
                    move |value: SharedString, _, cx| {
                        let flag = value.as_ref() == "true";
                        entity.update(cx, |this, cx| {
                            if let Some(editor) = this.schedule.as_mut() {
                                editor.made_for_kids = Some(flag);
                                editor.dirty = true;
                            }
                            cx.notify();
                        });
                    }
                });
            for (val, opt_label) in AUDIENCE_ITEMS {
                audience_select = audience_select.option(val, opt_label);
            }
            div().child(
                KitField::new("schedule-audience-field")
                    .label(copy::MADE_FOR_KIDS)
                    .description(if editor.published {
                        copy::CHANGE_AUDIENCE
                    } else {
                        copy::ASKS_KIDS
                    })
                    .child(audience_select),
            )
        };

        // --- Thumbnail field (P870) ---
        let thumbnail_field = self.schedule_thumbnail_field(editor, &t, cx);

        // --- Alerts (P871, P872, P873) ---
        let created_alert = editor.watch_url.clone().map(|url| {
            Alert::new("schedule-created-alert")
                .variant(AlertVariant::Success)
                .title(copy::EVENT_CREATED)
                .inline_action(
                    Button::new("schedule-open-event")
                        .label(copy::open_event_on(label))
                        .variant(ButtonVariant::Outline)
                        .size(ButtonSize::Xs)
                        .on_click(move |_, _, cx| {
                            crate::app::menus::open_url_or_capture(&url, cx);
                        }),
                )
        });

        let conflict_alert = editor.conflict.then(|| {
            Alert::new("schedule-conflict-alert")
                .variant(AlertVariant::Warning)
                .title(copy::CHANGED_WHILE_EDITING)
                .description(static_text_with_id(
                    "schedule-conflict-summary",
                    copy::CHANGED_DESCRIPTION,
                ))
                .action(
                    Button::new("schedule-reload-conflict")
                        .label(copy::RELOAD_LATEST)
                        .variant(ButtonVariant::Outline)
                        .size(ButtonSize::Xs)
                        .disabled(editor.saving)
                        .on_click({
                            let entity = entity.clone();
                            move |_, window, cx| {
                                entity.update(cx, |this, cx| {
                                    this.reload_schedule_conflict(window, cx);
                                });
                            }
                        }),
                )
        });

        let status_alert = if let Some(error) = &editor.error {
            Some(
                Alert::new("schedule-error-alert")
                    .variant(AlertVariant::Destructive)
                    .title(error.clone()),
            )
        } else {
            provider_cap.reason.as_ref().map(|reason| {
                Alert::new("schedule-capability-alert")
                    .variant(AlertVariant::Warning)
                    .title(reason.clone())
            })
        };

        // --- Assemble body with Cmd/Ctrl+Enter handler (P875) ---
        let form_body = div()
            .id("schedule-form-body")
            .flex()
            .flex_col()
            .gap(px(16.))
            .on_key_down({
                let entity = entity.clone();
                move |event: &KeyDownEvent, window, cx| {
                    let shortcut =
                        event.keystroke.modifiers.platform || event.keystroke.modifiers.control;
                    if shortcut && event.keystroke.key == "enter" {
                        cx.stop_propagation();
                        entity.update(cx, |this, cx| {
                            this.submit_schedule(true, window, cx);
                        });
                    }
                }
            })
            .child(account_field)
            .child(title_field)
            .child(description_field)
            .children(privacy_field)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(12.))
                    .child(SectionLabel::new(copy::WHEN))
                    .child(start_field)
                    .children(planned_end_field)
                    .child(timezone_field)
                    .children(offset_field),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(12.))
                    .child(SectionLabel::new(copy::provider_settings(label)))
                    .child(platform_settings),
            )
            .child(thumbnail_field)
            .children(created_alert)
            .children(conflict_alert)
            .children(status_alert);

        // --- Footer buttons (P874, P875) ---
        let send_label = if editor.saving {
            copy::SAVING.to_string()
        } else if editor.published {
            copy::update_noun(noun)
        } else {
            copy::schedule_on(label)
        };
        let draft_disabled = !valid || editor.saving || editor.conflict;
        let draft_tip = (!editor.saving && !editor.conflict)
            .then(|| blocked_reason.clone())
            .flatten();
        let publish_disabled =
            !valid || editor.saving || editor.conflict || !provider_cap.available;
        let publish_tip = if editor.saving || editor.conflict {
            None
        } else {
            blocked_reason.clone().or_else(|| {
                (!provider_cap.available).then(|| {
                    provider_cap
                        .reason
                        .clone()
                        .unwrap_or_else(|| copy::scheduling_unavailable(label))
                })
            })
        };

        let mut dialog = Dialog::new("schedule-stream", &editor.dialog, heading)
            .size(DialogSize::Lg)
            .scroll_handle(&editor.scroll)
            .hold_top()
            .description(description)
            .child(form_body)
            .on_open_change({
                let entity = entity.clone();
                move |open, _, window, cx| {
                    if !open {
                        after_open_change(&entity.downgrade(), window, cx, |this, window, cx| {
                            this.request_close_schedule(window, cx)
                        });
                    }
                }
            })
            .footer(
                Button::new("schedule-cancel")
                    .label(copy::CANCEL)
                    .variant(ButtonVariant::Ghost)
                    .disabled(editor.saving)
                    .on_click({
                        let entity = entity.clone();
                        move |_, window, cx| {
                            entity.update(cx, |this, cx| {
                                this.request_close_schedule(window, cx);
                            });
                        }
                    }),
            );

        if !editor.published {
            let draft_btn = Button::new("schedule-save-draft")
                .label(copy::SAVE_DRAFT)
                .variant(ButtonVariant::Outline)
                .disabled(draft_disabled)
                .on_click({
                    let entity = entity.clone();
                    move |_, window, cx| {
                        entity.update(cx, |this, cx| this.submit_schedule(false, window, cx));
                    }
                });
            let draft_el = if let Some(reason) = draft_tip {
                div()
                    .id("schedule-save-draft-tip")
                    .tooltip(tooltip(reason))
                    .child(draft_btn)
                    .into_any_element()
            } else {
                draft_btn.into_any_element()
            };
            // Enter on the focused button saves the draft (never Cancel).
            dialog = dialog.footer(submit_on_enter(
                {
                    let entity = entity.clone();
                    move |_, window, cx| {
                        entity.update(cx, |this, cx| this.submit_schedule(false, window, cx));
                    }
                },
                draft_el,
            ));
        }

        let submit_btn = Button::new("schedule-submit")
            .variant(ButtonVariant::Default)
            .accessibility_label(send_label.clone())
            .disabled(publish_disabled)
            .child(send_label)
            .child(ShortcutKeys::accelerator("CmdOrCtrl+Enter").on_filled(submit_chip_ink(&t)))
            .on_click({
                let entity = entity.clone();
                move |_, window, cx| {
                    entity.update(cx, |this, cx| this.submit_schedule(true, window, cx));
                }
            });
        let submit_el = if let Some(reason) = publish_tip {
            div()
                .id("schedule-submit-tip")
                .tooltip(tooltip(reason))
                .child(submit_btn)
                .into_any_element()
        } else {
            submit_btn.into_any_element()
        };

        // Enter on the focused button sends it, as Ctrl+Enter does.
        dialog
            .footer(submit_on_enter(
                {
                    let entity = entity.clone();
                    move |_, window, cx| {
                        entity.update(cx, |this, cx| this.submit_schedule(true, window, cx));
                    }
                },
                submit_el,
            ))
            .into_any_element()
    }

    pub(super) fn schedule_discard_dialog(
        &self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(editor) = &self.schedule else {
            return div().into_any_element();
        };
        if !editor.discard_dialog.is_open() {
            return div().into_any_element();
        }
        let entity = cx.entity();
        Dialog::new(
            "schedule-discard",
            &editor.discard_dialog,
            copy::DISCARD_TITLE,
        )
        .layer(1)
        .size(DialogSize::Sm)
        .alert()
        .description(copy::DISCARD_DESCRIPTION)
        .on_open_change({
            let entity = entity.clone();
            move |open, _, window, cx| {
                if !open {
                    after_open_change(&entity.downgrade(), window, cx, |this, _, _| {
                        if let Some(editor) = this.schedule.as_mut() {
                            editor.pending_open_setup = false;
                        }
                    });
                }
            }
        })
        .footer(
            Button::new("schedule-discard-keep")
                .label(copy::KEEP_EDITING)
                .variant(ButtonVariant::Ghost)
                .on_click({
                    let entity = entity.clone();
                    move |_, window, cx| {
                        entity.update(cx, |this, cx| {
                            if let Some(editor) = this.schedule.as_mut() {
                                editor.pending_open_setup = false;
                                editor.discard_dialog.close(window, cx);
                            }
                            cx.notify();
                        });
                    }
                }),
        )
        .footer(
            Button::new("schedule-discard-confirm")
                .label(copy::DISCARD_CHANGES)
                .variant(ButtonVariant::Destructive)
                .on_click({
                    let entity = entity.clone();
                    move |_, window, cx| {
                        entity.update(cx, |this, cx| {
                            let open_setup = this
                                .schedule
                                .as_ref()
                                .is_some_and(|editor| editor.pending_open_setup);
                            if open_setup {
                                this.set_tab(DestinationsTab::Setup, cx);
                            }
                            this.close_schedule(window, cx);
                        });
                    }
                }),
        )
        .into_any_element()
    }

    fn schedule_thumbnail_field(
        &self,
        editor: &ScheduleEditor,
        t: &videorc_kit::tokens::Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let asset_id = editor.thumbnail_asset_id.as_deref();
        let view = editor.thumbnail_field.view(asset_id, !editor.published);
        let entity = cx.entity();
        let preview_loaded = editor
            .thumbnail_probe
            .as_ref()
            .filter(|probe| Some(probe.asset_id.as_str()) == asset_id)
            .and_then(|probe| probe.loaded.clone());

        let mut body = div().flex().flex_col().gap(px(6.));
        if view.preview
            && let Some((path, width, height)) = preview_loaded
        {
            let (draw_w, draw_h) = fit_preview_box(width, height, 284., 160.);
            body = body.child(
                div()
                    .id("schedule-thumbnail-preview")
                    .role(gpui::Role::Image)
                    .aria_label(copy::THUMBNAIL_ALT)
                    .w(px(284.))
                    .h(px(160.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .overflow_hidden()
                    .rounded(px(radius::ROW))
                    .border_1()
                    .border_color(hsla(t.border))
                    .bg(hsla(t.inset))
                    .child(
                        img(path)
                            .w(px(draw_w))
                            .h(px(draw_h))
                            .object_fit(ObjectFit::Contain),
                    ),
            );
        }
        if view.missing {
            body = body.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(icon(IconName::ImageBroken, 16., hsla(t.muted_foreground)))
                    .child(
                        div()
                            .type_scale(text::META)
                            .text_color(hsla(t.muted_foreground))
                            .child(static_text_with_id(
                                "schedule-thumbnail-missing",
                                page_copy::THUMBNAIL_MISSING,
                            )),
                    ),
            );
        }
        body = body.child(
            div()
                .flex()
                .flex_wrap()
                .gap(px(6.))
                .child(
                    Button::new("schedule-thumbnail-choose")
                        .label(view.choose_label)
                        .variant(ButtonVariant::Outline)
                        .disabled(editor.saving)
                        .on_click({
                            let entity = entity.clone();
                            move |_, _, cx| {
                                entity.update(cx, |this, cx| this.choose_schedule_thumbnail(cx));
                            }
                        }),
                )
                .when(view.remove, |row| {
                    row.child(
                        Button::new("schedule-thumbnail-remove")
                            .label(page_copy::REMOVE_THUMBNAIL)
                            .variant(ButtonVariant::Outline)
                            .disabled(editor.saving)
                            .on_click({
                                let entity = entity.clone();
                                move |_, _, cx| {
                                    entity
                                        .update(cx, |this, cx| this.remove_schedule_thumbnail(cx));
                                }
                            }),
                    )
                }),
        );
        if let Some(error) = view.error {
            body = body.child(
                div()
                    .id("schedule-thumbnail-error")
                    .role(gpui::Role::Alert)
                    .aria_label(error.clone())
                    .type_scale(text::META)
                    .text_color(hsla(t.destructive))
                    .child(static_text_with_id("schedule-thumbnail-error-text", error)),
            );
        }
        if view.not_sixteen_nine {
            body = body.child(
                div()
                    .type_scale(text::META)
                    .text_color(hsla(t.muted_foreground))
                    .child(static_text_with_id(
                        "schedule-thumbnail-aspect-warning",
                        page_copy::NOT_SIXTEEN_NINE,
                    )),
            );
        }
        body = body.child(
            div()
                .type_scale(text::META)
                .text_color(hsla(t.muted_foreground))
                .child(static_text_with_id(
                    "schedule-thumbnail-hint",
                    copy::THUMBNAIL_HINT,
                )),
        );
        KitField::new("schedule-thumbnail")
            .label(page_copy::THUMBNAIL)
            .child(body)
            .into_any_element()
    }

    fn submit_schedule(&mut self, publish: bool, window: &mut Window, cx: &mut Context<Self>) {
        let provider_cap = self
            .schedule
            .as_ref()
            .map(|e| self.schedule_provider_capability(&e.provider));
        let Some(editor) = &self.schedule else {
            return;
        };
        if editor.saving || editor.conflict {
            return;
        }
        if publish && !provider_cap.as_ref().is_some_and(|c| c.available) {
            return;
        }
        let title_text = editor.title.read(cx).value().to_string();
        let description_text = editor.description.read(cx).value().to_string();
        let start_text = editor.start.read(cx).value().trim().to_string();
        let planned_end_text = editor.planned_end.read(cx).value().trim().to_string();
        let planned_end_err = scheduled::planned_end_error(
            &editor.provider,
            &start_text,
            (!planned_end_text.is_empty()).then_some(planned_end_text.as_str()),
        );
        let audience_str = match editor.made_for_kids {
            Some(true) => "true",
            Some(false) => "false",
            None => "",
        };
        let resolved_utc = editor
            .resolution
            .as_ref()
            .and_then(|r| r.start_utc.as_deref());
        let blocked = scheduled::schedule_blocked_reason(&ScheduleForm {
            provider: &editor.provider,
            account_id: &editor.account_id,
            title: &title_text,
            description: &description_text,
            audience: audience_str,
            planned_end_error: planned_end_err,
            time_error: editor.time_error.as_deref(),
            resolving: resolved_utc.is_none(),
        });
        if blocked.is_some() {
            return;
        }

        let token = SUBMISSIONS.fetch_add(1, Ordering::Relaxed);
        let submission = ScheduleSubmission {
            provider: editor.provider.clone(),
            account_id: editor.account_id.clone(),
            event_id: editor.event_id.clone(),
            expected_revision: editor.revision,
            published: editor.published,
            publish,
            metadata: editor.requested(cx),
        };
        if let Some(editor) = self.schedule.as_mut() {
            editor.saving = true;
            editor.submission = Some(token);
            editor.error = None;
        }
        cx.notify();

        let studio = self.studio.clone();
        let runtime = self.runtime.clone();
        let window_handle = window.window_handle();
        cx.spawn(async move |this, cx| {
            let result = runtime
                .spawn(async move { studio.scheduled_submit(submission).await })
                .await
                .map_err(|_| ());
            let _ = window_handle.update(cx, |_, window, cx| {
                let _ = this.update(cx, |this, cx| {
                    let waiting = this.schedule.as_ref().and_then(|e| e.submission);
                    match submit_outcome(waiting, token, result) {
                        SubmitOutcome::Stale => {}
                        SubmitOutcome::Saved => this.close_schedule(window, cx),
                        SubmitOutcome::Failed(failure) => {
                            if let Some(editor) = this.schedule.as_mut() {
                                editor.saving = false;
                                editor.submission = None;
                                editor.error = Some(failure.message);
                                if failure.conflict {
                                    editor.conflict = true;
                                } else if let Some(latest) = failure.latest {
                                    editor.revision =
                                        latest.revision.as_u64().unwrap_or(editor.revision);
                                    editor.published = latest.provider_event_id.is_some();
                                    editor.watch_url = latest.watch_url;
                                }
                            }
                            cx.notify();
                        }
                    }
                });
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    struct ZoneList;

    impl Render for ZoneList {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
                .w(px(320.))
                .flex()
                .flex_col()
                .p(px(4.))
                .child(time_zone_option(0, "London (GMT+00:00)", false).on_click(|_, _, _| {}))
                .child(time_zone_option(1, "Tokyo (GMT+09:00)", true).on_click(|_, _, _| {}))
        }
    }

    /// Release check e24c: the Time zone list's words start at the row's left
    /// edge, as every other dropdown's options do; the Ghost buttons it used
    /// centred them in the 320 px list.
    #[gpui::test]
    fn the_time_zone_list_is_left_aligned(cx: &mut gpui::TestAppContext) {
        cx.update(videorc_kit::init);
        let (_, window) = cx.add_window_view(|_, _| ZoneList);
        window.update(|window, _| window.activate_a11y_in_process());
        window.run_until_parked();
        let tree = window.update(|window, _| {
            videorc_app_core::smoke::gpui_tree::parse_gpui_tree(
                &window.debug_a11y_tree_json().unwrap(),
            )
            .unwrap()
        });
        // Tokyo is the zone chosen: the marked row reads the same way.
        for words in ["London (GMT+00:00)", "Tokyo (GMT+09:00)"] {
            let nodes: Vec<_> = tree
                .walk()
                .into_iter()
                .filter(|node| node.label == words || node.value.as_deref() == Some(words))
                .collect();
            let row = nodes
                .iter()
                .find(|node| node.role == "button")
                .unwrap_or_else(|| panic!("{words}: a row button in {nodes:?}"));
            let text = nodes
                .iter()
                .find(|node| node.role != "button")
                .unwrap_or_else(|| panic!("{words}: its words in {nodes:?}"));
            let (row, text) = (row.bounds.as_ref().unwrap(), text.bounds.as_ref().unwrap());
            assert!(
                row.width > 300.0,
                "{words}: the row spans the list: {row:?}"
            );
            assert!(
                text.x - row.x <= 16.0,
                "{words}: words start at the row's left edge, not centred: row {row:?}, words {text:?}"
            );
        }
    }

    /// The keys read on the Default button's plate in the stock looks and in
    /// Windows 11's four contrast themes. With `primary_foreground` every one
    /// of the four was under 1.5:1.
    #[test]
    fn the_submit_chip_reads_on_its_button_in_every_look() {
        use videorc_kit::theme::{SystemColors, contrast_ratio, forced_theme};
        use videorc_kit::tokens::{DARK, DARK_INCREASE_CONTRAST, LIGHT, LIGHT_INCREASE_CONTRAST};

        let palette = |window, window_text, highlight, highlight_text, hotlight, button_text| {
            forced_theme(&SystemColors {
                window,
                window_text,
                highlight,
                highlight_text,
                hotlight,
                button_face: window,
                button_text,
            })
        };
        let night_sky = palette(
            0x0000_00ff,
            0xffff_ffff,
            0xd6b4_fdff,
            0x2b2b_2bff,
            0x75e9_fcff,
            0xffee_32ff,
        );
        let desert = palette(
            0xfffa_efff,
            0x3d3d_3dff,
            0x9039_09ff,
            0xfff5_e3ff,
            0x1c5e_75ff,
            0x2020_20ff,
        );
        let aquatic = palette(
            0x2020_20ff,
            0xffff_ffff,
            0x8ee3_f0ff,
            0x263b_50ff,
            0x75e9_fcff,
            0xffff_ffff,
        );
        let dusk = palette(
            0x2d32_36ff,
            0xffff_ffff,
            0xa1bf_deff,
            0x212d_3bff,
            0x70eb_deff,
            0xb6f6_f0ff,
        );
        for (look, theme) in [
            ("dark", &DARK),
            ("light", &LIGHT),
            ("dark, increase contrast", &DARK_INCREASE_CONTRAST),
            ("light, increase contrast", &LIGHT_INCREASE_CONTRAST),
            ("Night sky", &night_sky),
            ("Desert", &desert),
            ("Aquatic", &aquatic),
            ("Dusk", &dusk),
        ] {
            let ratio = contrast_ratio(submit_chip_ink(theme), theme.chrome_fill_flat);
            assert!(ratio >= 4.5, "{look}: the keys read at {ratio:.2}:1");
        }
    }

    fn saved_event(revision: u64, published: bool) -> Event {
        serde_json::from_value(json!({
            "id": "ev-1",
            "revision": revision,
            "provider": "youtube",
            "lifecycle": if published { "scheduled" } else { "draft" },
            "providerEventId": if published { json!("yt-1") } else { json!(null) },
            "requested": {
                "title": "Launch",
                "localStart": "2035-01-01T12:00",
                "timeZone": "UTC"
            }
        }))
        .unwrap()
    }

    #[test]
    fn a_finished_submit_answers_only_the_editor_waiting_on_it() {
        let retryable = ScheduleSubmitFailure {
            message: "Couldn't save.".into(),
            conflict: false,
            latest: Some(Box::new(saved_event(3, true))),
        };
        // The same event closed and opened again, and submitted again while
        // the first save finished: the old success, old failure, and old lost
        // job all leave the newer editor alone (#2669, 5c5538f53).
        assert_eq!(submit_outcome(Some(8), 7, Ok(Ok(()))), SubmitOutcome::Stale);
        assert_eq!(
            submit_outcome(Some(8), 7, Ok(Err(retryable.clone()))),
            SubmitOutcome::Stale
        );
        assert_eq!(submit_outcome(Some(8), 7, Err(())), SubmitOutcome::Stale);

        // Dismissed, or opened again without a submit yet.
        assert_eq!(submit_outcome(None, 7, Ok(Ok(()))), SubmitOutcome::Stale);
        assert_eq!(
            submit_outcome(None, 7, Ok(Err(retryable.clone()))),
            SubmitOutcome::Stale
        );
        assert_eq!(submit_outcome(None, 7, Err(())), SubmitOutcome::Stale);

        // Matching token: success, retryable failure carrying latest event,
        // conflict failure, and lost runtime job.
        assert_eq!(submit_outcome(Some(7), 7, Ok(Ok(()))), SubmitOutcome::Saved);
        assert_eq!(
            submit_outcome(Some(7), 7, Ok(Err(retryable.clone()))),
            SubmitOutcome::Failed(retryable)
        );
        let conflict = ScheduleSubmitFailure {
            message: "Conflict".into(),
            conflict: true,
            latest: None,
        };
        assert_eq!(
            submit_outcome(Some(9), 9, Ok(Err(conflict.clone()))),
            SubmitOutcome::Failed(conflict)
        );
        assert_eq!(
            submit_outcome(Some(7), 7, Err(())),
            SubmitOutcome::Failed(ScheduleSubmitFailure {
                message: copy::RECONNECTING.to_string(),
                conflict: false,
                latest: None,
            })
        );
    }
}
