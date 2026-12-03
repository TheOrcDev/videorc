//! S3.5d: Upcoming as the Studio runs it (`hooks/use-scheduled-streams.ts`):
//! the saved streams and what each platform can do, read on each connection
//! (with a check of every published event on its platform) and on
//! `scheduledStreams.changed`; every change runs as an operation followed
//! to its end (`runScheduledOperation`), one event pending at a time. A
//! window focus reads the list again, and asks the platforms again at most
//! every five minutes (`FOCUS_PROVIDER_REFRESH_MS`).

use std::time::Duration;

use serde_json::{Value, json};

use super::{Studio, StudioBackend};
use crate::client::RpcError;
use crate::livestream::scheduled::{self, Capabilities, Event};
use crate::livestream::{methods, scheduled_copy as copy};
use crate::user_error::{Failure, UserError, UserErrorContext, user_error_message};

/// `scheduledStreams.changed`.
pub const CHANGED_EVENT: &str = "scheduledStreams.changed";
/// How many published events a provider check reads at most.
const REFRESH_LIMIT: usize = 100;
/// A focus asks the platforms again at most this often: every provider
/// check re-reads each saved event, which spends YouTube quota.
pub const FOCUS_PROVIDER_REFRESH_MS: i64 = 5 * 60_000;
/// A failed operation's code: Electron throws its message alone, so no code
/// maps it to a known sentence.
const OPERATION_FAILED_CODE: &str = "scheduled-operation";

/// `focusRefreshesProviders`.
pub fn focus_refreshes_providers(last_provider_refresh_ms: i64, now_ms: i64) -> bool {
    now_ms - last_provider_refresh_ms >= FOCUS_PROVIDER_REFRESH_MS
}

/// `userErrorMessage(...).text`.
fn error_text(copy: &UserError) -> String {
    format!("{}. {}", copy.title, copy.description)
}

/// `inlineUserError` / `toastUserError`'s words for a failed `verb object`.
pub fn scheduled_user_error(error: &RpcError, verb: &'static str, object: &'static str) -> String {
    error_text(&user_error_message(
        Failure::Rpc(error),
        Some(UserErrorContext {
            action: verb,
            object,
        }),
    ))
}

/// What the Schedule dialog sends. A new event gets its id when the dialog
/// opens, so a retry after a failed schedule saves the same draft again.
#[derive(Debug, Clone, PartialEq)]
pub struct ScheduleSubmission {
    pub provider: String,
    pub account_id: String,
    pub event_id: String,
    pub expected_revision: u64,
    pub published: bool,
    /// `true` publishes/updates on the platform; `false` saves a local draft.
    pub publish: bool,
    pub metadata: scheduled::Requested,
}

/// A failed Schedule dialog submit (`schedule-stream-dialog.tsx:339-353`).
#[derive(Debug, Clone, PartialEq)]
pub struct ScheduleSubmitFailure {
    pub message: String,
    /// Another session or provider update changed the event while editing.
    pub conflict: bool,
    /// When the operation itself failed (not a revision conflict), the latest
    /// backend event so a retry carries forward the saved draft revision and
    /// any `watch_url` already created on the platform.
    pub latest: Option<Box<Event>>,
}

/// Upcoming's state.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ScheduledState {
    pub events: Vec<Event>,
    pub capabilities: Option<Capabilities>,
    pub error: Option<String>,
    /// Nothing read yet on this connection.
    pub loaded: bool,
    pub refreshing: bool,
    /// The events a change is running on, each once.
    pub pending: Vec<String>,
    pub last_checked_at: Option<String>,
    /// How many changes run on each pending event (`pending`'s counted map).
    pending_counts: Vec<(String, u32)>,
    /// When the platforms were last asked (`lastProviderRefresh`, epoch ms).
    last_provider_refresh_ms: i64,
}

impl ScheduledState {
    fn start_pending(&mut self, event_id: &str) {
        match self
            .pending_counts
            .iter_mut()
            .find(|(id, _)| id == event_id)
        {
            Some((_, count)) => *count += 1,
            None => self.pending_counts.push((event_id.to_string(), 1)),
        }
        self.pending = self
            .pending_counts
            .iter()
            .map(|(id, _)| id.clone())
            .collect();
    }

    fn finish_pending(&mut self, event_id: &str) {
        if let Some(index) = self
            .pending_counts
            .iter()
            .position(|(id, _)| id == event_id)
        {
            self.pending_counts[index].1 -= 1;
            if self.pending_counts[index].1 == 0 {
                self.pending_counts.remove(index);
            }
        }
        self.pending = self
            .pending_counts
            .iter()
            .map(|(id, _)| id.clone())
            .collect();
    }
}

/// `scheduledStreams.{method}`: the requests and operations Upcoming and the
/// Go Live dialog run.
pub(crate) fn scheduled_method(name: &str) -> Option<&'static str> {
    Some(match name {
        "list" => "scheduledStreams.list",
        "capabilities" => "scheduledStreams.capabilities",
        "get" => methods::SCHEDULED_GET,
        "operation" => methods::SCHEDULED_OPERATION,
        "candidates" => "scheduledStreams.candidates",
        "resolveTime" => "scheduledStreams.resolveTime",
        "zoneOffsets" => "scheduledStreams.zoneOffsets",
        "saveDraft" => "scheduledStreams.saveDraft",
        "update" => "scheduledStreams.update",
        "schedule" => "scheduledStreams.schedule",
        "refresh" => "scheduledStreams.refresh",
        "duplicate" => "scheduledStreams.duplicate",
        "cancel" => "scheduledStreams.cancel",
        "recover" => "scheduledStreams.recover",
        "prepareForGoLive" => "scheduledStreams.prepareForGoLive",
        "activate" => "scheduledStreams.activate",
        "releasePreparation" => "scheduledStreams.releasePreparation",
        // The Go Live dialog's (S3.5c) and the lifecycle's.
        "create" => "scheduledStreams.create",
        "retry" => "scheduledStreams.retry",
        "reconcile" => "scheduledStreams.reconcile",
        "markEnded" => "scheduledStreams.markEnded",
        "delete" => "scheduledStreams.delete",
        _ => return None,
    })
}

/// `ACTION_VERBS`: the verb a failed change names.
fn action_verb(action: &str) -> &'static str {
    match action {
        "cancel" => "cancel",
        "schedule" => "schedule",
        "duplicate" => "duplicate",
        "refresh" => "refresh",
        "recover" => "recover",
        _ => "update",
    }
}

fn unknown(name: &str) -> RpcError {
    RpcError::new(
        methods::SCHEDULED_OPERATION,
        "unknown-operation",
        name.to_string(),
    )
}

impl<B: StudioBackend> Studio<B> {
    pub fn scheduled(&self) -> tokio::sync::watch::Receiver<ScheduledState> {
        self.scheduled_tx.subscribe()
    }

    pub fn scheduled_now(&self) -> ScheduledState {
        self.scheduled_tx.borrow().clone()
    }

    fn edit_scheduled(&self, edit: impl FnOnce(&mut ScheduledState)) {
        self.scheduled_tx.send_if_modified(|state| {
            let before = state.clone();
            edit(state);
            *state != before
        });
    }

    /// Electron's hook throws "Videorc is reconnecting." for a read or a
    /// change while the backend is away; the same sentence here.
    fn reconnecting(method: &str) -> RpcError {
        RpcError::new(method, "reconnecting", copy::RECONNECTING.to_string())
    }

    /// `request(method, params)`: one of Upcoming's reads.
    pub async fn scheduled_request(&self, method: &str, params: Value) -> Result<Value, RpcError> {
        let method = scheduled_method(method).ok_or_else(|| unknown(method))?;
        if !self.is_connected() {
            return Err(Self::reconnecting(method));
        }
        self.backend.livestream_request(method, params).await
    }

    /// `runScheduledOperation`: the operation, followed until it settles
    /// (500 ms apart, three minutes at most); its result, or why it failed.
    pub(crate) async fn run_scheduled_operation(
        &self,
        action: &str,
        mut params: Value,
    ) -> Result<Value, RpcError> {
        let method = scheduled_method(action).ok_or_else(|| unknown(action))?;
        if !self.is_connected() {
            return Err(Self::reconnecting(method));
        }
        if params.get("operationId").and_then(Value::as_str).is_none() {
            params["operationId"] = Value::String(uuid::Uuid::new_v4().to_string());
        }
        let operation_id = params["operationId"].clone();
        let mut operation = self.backend.livestream_request(method, params).await?;
        let deadline = std::time::Instant::now() + Duration::from_secs(180);
        while operation.get("state").and_then(Value::as_str) == Some("pending")
            && std::time::Instant::now() < deadline
        {
            tokio::time::sleep(Duration::from_millis(500)).await;
            operation = self
                .backend
                .livestream_request(
                    methods::SCHEDULED_OPERATION,
                    json!({ "operationId": operation_id }),
                )
                .await?;
        }
        if operation.get("state").and_then(Value::as_str) != Some("complete") {
            let message = operation
                .pointer("/error/message")
                .and_then(Value::as_str)
                .map(str::to_string)
                .unwrap_or_else(|| {
                    if operation.get("state").and_then(Value::as_str) == Some("pending") {
                        copy::OPERATION_STILL_RUNNING.to_string()
                    } else {
                        copy::OPERATION_DID_NOT_FINISH.to_string()
                    }
                });
            return Err(RpcError::new(method, OPERATION_FAILED_CODE, message));
        }
        Ok(operation.get("result").cloned().unwrap_or(Value::Null))
    }

    /// `reload(refreshProvider)`: the list and the capabilities; with a
    /// provider check, every published event is read again on its platform.
    pub async fn reload_scheduled(&self, refresh_provider: bool) -> Result<(), RpcError> {
        let list = self.scheduled_request("list", json!({})).await?;
        let capabilities = self.scheduled_request("capabilities", json!({})).await?;
        let events: Vec<Event> = serde_json::from_value(list).unwrap_or_default();
        let capabilities: Capabilities = serde_json::from_value(capabilities).unwrap_or_default();
        let available = capabilities.available;
        self.edit_scheduled(|state| {
            state.events = events.clone();
            state.capabilities = Some(capabilities);
            state.loaded = true;
        });
        if refresh_provider && available {
            self.ask_providers(&events, None).await?;
        }
        Ok(())
    }

    /// Every published event read again on its platform (up to 180 s each),
    /// then the list. With a connection `generation`, a reconnect since
    /// makes it stop and write nothing.
    async fn ask_providers(
        &self,
        events: &[Event],
        generation: Option<u64>,
    ) -> Result<(), RpcError> {
        let current =
            || generation.is_none_or(|generation| self.lock().bootstrap_generation == generation);
        let started = chrono::Utc::now().timestamp_millis();
        self.edit_scheduled(|state| state.last_provider_refresh_ms = started);
        for event in events
            .iter()
            .filter(|e| {
                e.provider_event_id.is_some()
                    && e.operation_state.as_deref() != Some("pending")
                    && e.lifecycle != "canceled"
            })
            .take(REFRESH_LIMIT)
        {
            if !current() {
                return Ok(());
            }
            let refreshed = self
                .run_scheduled_operation(
                    "refresh",
                    json!({ "eventId": event.id, "expectedRevision": event.revision }),
                )
                .await;
            if refreshed.is_err() && current() {
                self.edit_scheduled(|state| {
                    state.error = Some(copy::REFRESH_FAILED.to_string());
                });
            }
        }
        if !current() {
            return Ok(());
        }
        let list = self.scheduled_request("list", json!({})).await?;
        let events: Vec<Event> = serde_json::from_value(list).unwrap_or_default();
        let now = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
        if current() {
            self.edit_scheduled(|state| {
                state.events = events;
                state.last_checked_at = Some(now);
            });
        }
        Ok(())
    }

    /// The bootstrap's provider check, which the driver runs beside the
    /// event receiver (`drive`): the platforms can take minutes, and the
    /// session, health and cloud events keep landing meanwhile. Electron's
    /// Upcoming hook runs it on its own client path the same way.
    pub(super) async fn refresh_upcoming_providers(&self, generation: u64) {
        let state = self.scheduled_now();
        let available = state
            .capabilities
            .as_ref()
            .is_some_and(|capabilities| capabilities.available);
        if available && self.is_connected() {
            let _ = self.ask_providers(&state.events, Some(generation)).await;
        }
    }

    /// The bootstrap's read: the list and the capabilities; the provider
    /// check is the driver's ([`Self::refresh_upcoming_providers`]).
    pub(super) async fn read_scheduled(&self) {
        if !self.is_connected() {
            self.edit_scheduled(|state| {
                state.error = Some(copy::RECONNECTING_REOPEN.to_string());
                state.loaded = true;
            });
            return;
        }
        match self.reload_scheduled(false).await {
            Ok(()) => self.provider_refresh.notify_one(),
            Err(error) => {
                let copy = user_error_message(
                    Failure::Rpc(&error),
                    Some(UserErrorContext {
                        action: "load",
                        object: "upcoming streams",
                    }),
                );
                self.edit_scheduled(|state| {
                    state.error = Some(error_text(&copy));
                    state.loaded = true;
                });
            }
        }
    }

    /// Refresh: the provider check again. A failed reload sets no line; a
    /// failed event check says so (`REFRESH_FAILED`).
    pub async fn refresh_scheduled(&self) {
        self.edit_scheduled(|state| state.refreshing = true);
        let _ = self.reload_scheduled(true).await;
        self.edit_scheduled(|state| state.refreshing = false);
    }

    /// The window's focus: the list again, and the platforms too once five
    /// minutes have passed since they were last asked.
    pub async fn scheduled_focus(&self) {
        let last = self.scheduled_now().last_provider_refresh_ms;
        let providers = focus_refreshes_providers(last, chrono::Utc::now().timestamp_millis());
        if self.reload_scheduled(providers).await.is_err() {
            self.edit_scheduled(|state| state.error = Some(copy::SHOWING_LOADED_LAST.to_string()));
        }
    }

    /// `scheduledStreams.changed`.
    pub(super) async fn handle_scheduled_event(&self, event: &str) -> bool {
        if event != CHANGED_EVENT {
            return false;
        }
        let _ = self.reload_scheduled(false).await;
        true
    }

    /// `mutate(action, params)`: one change on one event, its failure in the
    /// streamer's words, the list read again either way.
    pub async fn scheduled_mutate(&self, action: &str, params: Value) -> Result<Value, RpcError> {
        self.scheduled_mutate_in(action, params, None).await
    }

    /// `mutate(action, params, { inline: true })`: the caller shows the
    /// failure itself, so the page's alert stays clear. `Err` carries the
    /// streamer's words for `object` ("fix" "the time").
    pub async fn scheduled_mutate_inline(
        &self,
        action: &str,
        params: Value,
        verb: &'static str,
        object: &'static str,
    ) -> Result<Value, String> {
        self.scheduled_mutate_in(action, params, Some((verb, object)))
            .await
            .map_err(|error| scheduled_user_error(&error, verb, object))
    }

    async fn scheduled_mutate_in(
        &self,
        action: &str,
        params: Value,
        inline: Option<(&'static str, &'static str)>,
    ) -> Result<Value, RpcError> {
        if !self.is_connected() {
            let method = scheduled_method(action).unwrap_or(methods::SCHEDULED_OPERATION);
            return Err(Self::reconnecting(method));
        }
        let event_id = params
            .get("eventId")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        self.edit_scheduled(|state| {
            state.start_pending(&event_id);
            state.error = None;
        });
        let result = self.run_scheduled_operation(action, params).await;
        if let (Err(error), None) = (&result, inline) {
            let copy = user_error_message(
                Failure::Rpc(error),
                Some(UserErrorContext {
                    action: action_verb(action),
                    object: "the event",
                }),
            );
            self.edit_scheduled(|state| state.error = Some(error_text(&copy)));
        }
        let _ = self.reload_scheduled(false).await;
        self.edit_scheduled(|state| state.finish_pending(&event_id));
        result
    }

    /// Whether Use for Go Live is locked now: a take, a start or stop in
    /// flight, or a Show's room (never the Clips ring alone).
    pub fn scheduled_go_live_locked(&self) -> bool {
        scheduled::use_for_go_live_locked(&self.snapshot().session, self.talk_show_room_open())
    }

    /// Use for Go Live: the event on its signed-in destination, saved.
    pub async fn use_scheduled_for_go_live(
        &self,
        target_id: &str,
        event: &Event,
    ) -> Result<(), String> {
        let config = self.snapshot().settings.capture_doc;
        let mut probe = config.clone();
        let now = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
        scheduled::select_for_target(&mut probe, target_id, event, &now).map_err(str::to_string)?;
        let target = target_id.to_string();
        let event = event.clone();
        self.update_capture_config(move |config| {
            let _ = scheduled::select_for_target(config, &target, &event, &now);
            crate::livestream::targets::bridge_streaming_to_legacy(config);
        })
        .await
        .map_err(|error| error.message)
    }

    /// `request('get', { eventId })`: one saved event.
    pub async fn scheduled_event(&self, event_id: &str) -> Result<Event, RpcError> {
        let value = self
            .scheduled_request("get", json!({ "eventId": event_id }))
            .await?;
        serde_json::from_value(value).map_err(|error| {
            RpcError::new(methods::SCHEDULED_GET, "invalid-event", error.to_string())
        })
    }

    /// `request('resolveTime', ...)`: backend authoritative time resolution.
    pub async fn scheduled_resolve_time(
        &self,
        local_start: &str,
        time_zone: &str,
        offset_choice: Option<&str>,
        planned_end_local: Option<&str>,
    ) -> Result<scheduled::TimeResolution, RpcError> {
        let value = self
            .scheduled_request(
                "resolveTime",
                json!({
                    "localStart": local_start,
                    "timeZone": time_zone,
                    "offsetChoice": offset_choice,
                    "plannedEndLocal": planned_end_local,
                }),
            )
            .await?;
        serde_json::from_value(value).map_err(|error| {
            RpcError::new(
                "scheduledStreams.resolveTime",
                "invalid-time-resolution",
                error.to_string(),
            )
        })
    }

    /// `ScheduleStreamDialog.submit(publish)`: saves a draft (or updates a
    /// published event), reads it back, and when `publish` is true schedules it
    /// on the platform if not yet published. On failure, checks `get` and
    /// `operation` to distinguish a revision conflict from an owned failure.
    pub async fn scheduled_submit(
        &self,
        submission: ScheduleSubmission,
    ) -> Result<(), ScheduleSubmitFailure> {
        let ScheduleSubmission {
            provider,
            account_id,
            event_id,
            expected_revision,
            published,
            publish,
            metadata,
        } = submission;
        let (action, mut params) = scheduled::save_params(
            &provider,
            &account_id,
            &event_id,
            expected_revision,
            published,
            scheduled::submission_metadata(&provider, &metadata),
        );
        let mut operation_id = uuid::Uuid::new_v4().to_string();
        params["operationId"] = Value::String(operation_id.clone());
        let save_revision = expected_revision.saturating_add(1);
        let mut active_expected_revision = expected_revision;
        let mut save_committed_revision: Option<u64> = None;

        let result: Result<(), RpcError> = async {
            self.scheduled_mutate(action, params).await?;
            save_committed_revision = Some(save_revision);
            let saved = self.scheduled_event(&event_id).await?;
            if saved.revision.as_u64() != Some(save_revision) {
                return Err(RpcError::new(
                    scheduled_method("schedule").unwrap_or(methods::SCHEDULED_OPERATION),
                    "external-change",
                    "Event changed. Reload before editing.",
                ));
            }
            if publish && !published && saved.provider_event_id.is_none() {
                operation_id = uuid::Uuid::new_v4().to_string();
                active_expected_revision = save_revision;
                self.scheduled_mutate(
                    "schedule",
                    json!({
                        "operationId": operation_id,
                        "eventId": saved.id,
                        "expectedRevision": save_revision,
                    }),
                )
                .await?;
            }
            Ok(())
        }
        .await;

        match result {
            Ok(()) => Ok(()),
            Err(error) => {
                let latest = self.scheduled_event(&event_id).await.ok();
                let operation = self
                    .scheduled_request("operation", json!({ "operationId": operation_id }))
                    .await
                    .ok()
                    .filter(|value| !value.is_null());
                let (conflict, adopt) = classify_submit_failure(
                    &event_id,
                    active_expected_revision,
                    save_committed_revision,
                    error.code == "external-change",
                    latest,
                    operation.as_ref(),
                );
                Err(ScheduleSubmitFailure {
                    message: scheduled_user_error(
                        &error,
                        if published { "update" } else { "save" },
                        "the event",
                    ),
                    conflict,
                    latest: adopt.map(Box::new),
                })
            }
        }
    }

    /// `ScheduleStreamDialog.reloadConflict`: reloads the latest backend event
    /// (and refreshes from the platform when already published).
    pub async fn scheduled_reload_conflict(&self, event_id: &str) -> Result<Event, String> {
        let mut latest = self
            .scheduled_event(event_id)
            .await
            .map_err(|error| scheduled_user_error(&error, "reload", "the event"))?;
        if latest.provider_event_id.is_some() {
            self.scheduled_mutate(
                "refresh",
                json!({ "eventId": latest.id, "expectedRevision": latest.revision }),
            )
            .await
            .map_err(|error| scheduled_user_error(&error, "reload", "the event"))?;
            latest = self
                .scheduled_event(event_id)
                .await
                .map_err(|error| scheduled_user_error(&error, "reload", "the event"))?;
        }
        Ok(latest)
    }
}

/// Classifies a failed `scheduled_submit` into `(conflict, adopt_latest)`.
///
/// Every backend `begin_scheduled_operation` advances `revision` by exactly 1
/// (`expected_revision + 1`). Therefore:
/// - If our failed operation was recorded and not an `external-change`, it
///   produced `owned_revision = active_expected_revision + 1`. We only adopt
///   `latest` when its revision matches `owned_revision`; if `latest` moved
///   beyond `owned_revision`, another writer intervened and we report conflict.
/// - If our operation was never recorded (`operation == None`), an unrecorded
///   failure is NOT a conflict on its own: conflict requires evidence that
///   `latest.revision != active_expected_revision`. If our earlier save step
///   already committed `active_expected_revision` and `latest` still sits at
///   that exact revision, we adopt it so a retry carries the saved revision.
fn classify_submit_failure(
    event_id: &str,
    active_expected_revision: u64,
    save_committed_revision: Option<u64>,
    explicit_conflict: bool,
    latest: Option<Event>,
    operation: Option<&Value>,
) -> (bool, Option<Event>) {
    if explicit_conflict {
        return (true, None);
    }
    let latest_rev = latest.as_ref().and_then(|e| e.revision.as_u64());
    if let Some(op) = operation.filter(|value| !value.is_null()) {
        let same_event = op.get("eventId").and_then(Value::as_str) == Some(event_id);
        let external_change =
            op.pointer("/error/code").and_then(Value::as_str) == Some("external-change");
        if same_event && !external_change {
            let owned_revision = active_expected_revision.saturating_add(1);
            return match latest {
                Some(ev) if ev.revision.as_u64() == Some(owned_revision) => (false, Some(ev)),
                Some(_) => (true, None),
                None => (false, None),
            };
        }
        return (true, None);
    }
    // No recorded operation for this attempt.
    match (latest, latest_rev) {
        (Some(ev), Some(rev)) if rev == active_expected_revision => {
            if save_committed_revision == Some(rev) {
                (false, Some(ev))
            } else {
                (false, None)
            }
        }
        (Some(_), _) => (true, None),
        (None, _) => (false, None),
    }
}

#[cfg(test)]
mod submit_failure_tests {
    use super::*;

    fn event_at(id: &str, rev: u64) -> Event {
        serde_json::from_value(json!({
            "id": id,
            "revision": rev,
            "provider": "youtube",
            "lifecycle": "draft",
            "requested": {
                "title": "Test",
                "localStart": "2035-01-01T12:00",
                "timeZone": "UTC"
            }
        }))
        .unwrap()
    }

    #[test]
    fn unrecorded_rpc_failure_without_revision_drift_is_not_conflict() {
        // Save failed before backend recorded op on existing rev 3.
        let (conflict, adopt) =
            classify_submit_failure("e1", 3, None, false, Some(event_at("e1", 3)), None);
        assert!(!conflict);
        assert!(adopt.is_none());

        // Save committed rev 1, then schedule RPC failed before recording.
        let (conflict, adopt) =
            classify_submit_failure("e1", 1, Some(1), false, Some(event_at("e1", 1)), None);
        assert!(!conflict);
        assert_eq!(adopt.and_then(|e| e.revision.as_u64()), Some(1));
    }

    #[test]
    fn intervening_writer_with_missing_op_reports_conflict() {
        let (conflict, adopt) =
            classify_submit_failure("e1", 1, Some(1), false, Some(event_at("e1", 2)), None);
        assert!(conflict);
        assert!(adopt.is_none());
    }

    #[test]
    fn owned_failed_publish_adopts_only_its_own_revision() {
        let op = json!({
            "id": "op-1",
            "eventId": "e1",
            "error": { "code": "provider", "message": "API down" }
        });
        // Owned publish (expected 1 -> produced 2), latest still at 2 -> adopt.
        let (conflict, adopt) =
            classify_submit_failure("e1", 1, Some(1), false, Some(event_at("e1", 2)), Some(&op));
        assert!(!conflict);
        assert_eq!(adopt.and_then(|e| e.revision.as_u64()), Some(2));

        // Another session moved event to rev 3 before failure-path get -> conflict!
        let (conflict, adopt) =
            classify_submit_failure("e1", 1, Some(1), false, Some(event_at("e1", 3)), Some(&op));
        assert!(conflict);
        assert!(adopt.is_none());
    }

    #[test]
    fn json_null_operation_is_treated_as_missing_not_conflict() {
        // New event rejected before backend records an operation: RPC returns JSON `null`.
        let (conflict, adopt) =
            classify_submit_failure("e1", 0, None, false, None, Some(&Value::Null));
        assert!(!conflict);
        assert!(adopt.is_none());

        // Existing published event at rev 3 rejected before recording: not a conflict.
        let (conflict, adopt) = classify_submit_failure(
            "e1",
            3,
            None,
            false,
            Some(event_at("e1", 3)),
            Some(&Value::Null),
        );
        assert!(!conflict);
        assert!(adopt.is_none());

        // Save committed rev 1, then schedule rejected with JSON `null` before recording.
        let (conflict, adopt) = classify_submit_failure(
            "e1",
            1,
            Some(1),
            false,
            Some(event_at("e1", 1)),
            Some(&Value::Null),
        );
        assert!(!conflict);
        assert_eq!(adopt.and_then(|e| e.revision.as_u64()), Some(1));

        // JSON `null` when another writer actually advanced rev 3 -> 4 is still a conflict.
        let (conflict, adopt) = classify_submit_failure(
            "e1",
            3,
            None,
            false,
            Some(event_at("e1", 4)),
            Some(&Value::Null),
        );
        assert!(conflict);
        assert!(adopt.is_none());
    }

    #[test]
    fn external_change_operation_reports_conflict() {
        let op = json!({
            "id": "op-2",
            "eventId": "e1",
            "error": { "code": "external-change", "message": "Changed" }
        });
        let (conflict, adopt) =
            classify_submit_failure("e1", 1, Some(1), false, Some(event_at("e1", 2)), Some(&op));
        assert!(conflict);
        assert!(adopt.is_none());
    }
}
