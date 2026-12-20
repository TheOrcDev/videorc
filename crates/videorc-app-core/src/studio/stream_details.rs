//! S3.5b: Stream details and Discord as the Studio runs them (use-studio's
//! metadata drafts ~3993–4030, `patchStreamMetadataDraft`,
//! `patchStreamTargetMetadataDraft`, `saveStreamMetadataDraft`,
//! `searchTwitchCategories`, `searchKickCategories`; `useDiscordAnnounce`).
//!
//! Both live apart from the snapshot (`DetailsState` on its own watch): a
//! keystroke in the title redraws the page, never the Studio.

use std::path::Path;

use serde_json::{Value, json};

use super::{Studio, StudioBackend};
use crate::client::RpcError;
use crate::livestream::details::{MetadataDraft, TargetDraft, Validation};
use crate::livestream::discord::{self, Preview, Snapshot};
use crate::livestream::ready::Topology;
use crate::livestream::{DetailsState, copy, methods};
use crate::notices::{NoticeAction, NoticeCommand, ToastRequest};
use crate::process::BackendBootstrap;
use crate::resources::capability::{IssueOptions, ResourceKind};
use crate::resources::issue_capability;
use crate::user_error::UserErrorContext;

/// `streamTargets.metadata.changed`.
pub const METADATA_CHANGED_EVENT: &str = "streamTargets.metadata.changed";

/// The Discord failure's one entry (`publishDiscordFailure`'s key).
pub const DISCORD_FAILURE_ID: &str = "discord-announce";

/// `scheduledThumbnail.import`.
pub const SCHEDULED_THUMBNAIL_IMPORT: &str = "scheduledThumbnail.import";

/// `scheduledThumbnail.import`'s params: the picked file's `input-file`
/// capability, never its path (the backend refuses a path on the Studio's
/// credential with `resource-capability-rejected`).
pub fn scheduled_thumbnail_import_params(source_capability: &str) -> Value {
    json!({ "sourceCapability": source_capability })
}

/// The words under Thumbnail for a refused import. The backend's
/// `thumbnail-import-failed` answers are written for people (JPEG or PNG,
/// 2 MB, 20 megapixels) and show as they are; anything else (a used or
/// expired capability, a restarted backend, bad params) asks for the image
/// again and never shows the backend's own words.
pub fn thumbnail_import_error_message(error: &RpcError) -> String {
    let message = error.message.trim();
    if error.code == "thumbnail-import-failed" && !message.is_empty() {
        return message.to_string();
    }
    copy::THUMBNAIL_IMPORT_FAILED.to_string()
}

impl<B: StudioBackend> Studio<B> {
    /// S3.5b: Stream details and Discord, as they change.
    pub fn details(&self) -> tokio::sync::watch::Receiver<DetailsState> {
        self.details_tx.subscribe()
    }

    pub fn details_now(&self) -> DetailsState {
        self.details_tx.borrow().clone()
    }

    fn edit_details(&self, edit: impl FnOnce(&mut DetailsState)) {
        let changed = self.details_tx.send_if_modified(|state| {
            let before = state.clone();
            edit(state);
            *state != before
        });
        if changed {
            let snapshot = self.snapshot();
            self.note_agent_surface(&snapshot);
        }
    }

    /// Updates the Studio's cached metadata draft and validation after an
    /// external save (`update_stream_info`).
    pub(super) fn apply_saved_metadata_draft(
        &self,
        saved: MetadataDraft,
        validation: Option<Validation>,
    ) {
        self.edit_details(|state| {
            state.draft = Some(saved);
            state.validation = validation;
        });
    }

    async fn validate_draft(&self, draft: &MetadataDraft) -> Option<Validation> {
        let value = serde_json::to_value(draft).ok()?;
        let answer = self
            .backend
            .livestream_request(methods::METADATA_VALIDATE, value)
            .await
            .ok()?;
        serde_json::from_value(answer).ok()
    }

    /// The bootstrap's `streamTargets.metadata.get` and its validation, and
    /// the Discord settings.
    pub(super) async fn read_details(&self) {
        // A new connection checks the output path again.
        self.edit_details(|state| state.topology = Topology::NotRequested);
        if let Ok(value) = self
            .backend
            .livestream_request(methods::METADATA_GET, Value::Null)
            .await
            && let Ok(draft) = serde_json::from_value::<MetadataDraft>(value)
        {
            let validation = self.validate_draft(&draft).await;
            self.edit_details(|state| {
                state.draft = Some(draft);
                state.validation = validation;
            });
        }
        self.read_discord().await;
    }

    /// `streamTargets.metadata.changed` (the draft, then its validation) and
    /// `discord.announce.changed`. True when the event was theirs.
    pub(super) async fn handle_details_event(&self, event: &str, payload: &Value) -> bool {
        if event == METADATA_CHANGED_EVENT {
            if let Ok(draft) = serde_json::from_value::<MetadataDraft>(payload.clone()) {
                self.edit_details(|state| state.draft = Some(draft.clone()));
                let validation = self.validate_draft(&draft).await;
                self.edit_details(|state| state.validation = validation);
            }
            return true;
        }
        if event == discord::CHANGED_EVENT {
            if let Ok(snapshot) = serde_json::from_value::<Snapshot>(payload.clone()) {
                self.toast_discord_failure(&snapshot);
                self.edit_details(|state| state.discord = Some(snapshot));
                self.refresh_discord_preview().await;
            }
            return true;
        }
        false
    }

    /// `showDiscordAnnounceFailure`: a go-live post that failed, one notice
    /// per failure wherever the streamer is, with the way to fix it
    /// (`publishDiscordFailure`; a toast until the notification centre lands
    /// with S1.6e).
    fn toast_discord_failure(&self, snapshot: &Snapshot) {
        let last = self.details_now().discord_toasted_at;
        let now = chrono::Utc::now().timestamp_millis();
        let Some(failure) = discord::failure_toast(last.as_deref(), snapshot, now) else {
            return;
        };
        self.edit_details(|state| state.discord_toasted_at = Some(failure.at.clone()));
        let toast = if failure.error {
            ToastRequest::error(failure.title)
        } else {
            ToastRequest::warning(failure.title)
        };
        self.post(vec![NoticeCommand::Show(
            toast
                .id(DISCORD_FAILURE_ID)
                .description(failure.description)
                .action(
                    copy::OPEN_DISCORD_SETTINGS,
                    NoticeAction::OpenPage(crate::nav::PageId::Live),
                )
                .finish(),
        )]);
    }

    /// S3.5c: Go Live's draft, saved and validated without a toast
    /// (`runGoLivePreflight`).
    pub(super) async fn save_draft_for_go_live(&self) -> Result<(), RpcError> {
        let Some(draft) = self.details_now().draft else {
            return Ok(());
        };
        let value = serde_json::to_value(&draft).unwrap_or(Value::Null);
        let saved = super::backend::read_json::<MetadataDraft>(
            methods::METADATA_UPDATE,
            self.backend
                .livestream_request(methods::METADATA_UPDATE, value)
                .await?,
        )?;
        let validation = self.validate_draft(&saved).await;
        self.edit_details(|state| {
            state.draft = Some(saved);
            state.validation = validation;
        });
        Ok(())
    }

    /// `patchStreamMetadataDraft`: the edit is local until Save; the last
    /// validation goes.
    pub fn patch_metadata_draft(&self, edit: impl FnOnce(&mut MetadataDraft)) {
        self.edit_details(|state| {
            if let Some(draft) = state.draft.as_mut() {
                edit(draft);
                state.validation = None;
            }
        });
    }

    /// `patchStreamTargetMetadataDraft`.
    pub fn patch_target_metadata_draft(&self, platform: &str, edit: impl FnOnce(&mut TargetDraft)) {
        self.patch_metadata_draft(|draft| {
            crate::livestream::details::patch_target(draft, platform, edit)
        });
    }

    /// `saveStreamMetadataDraft`: validate, then save; only what still needs
    /// work toasts (the form is the confirmation).
    pub async fn save_metadata_draft(&self) {
        let ctx = UserErrorContext {
            action: "save",
            object: "the stream details",
        };
        if !self.is_connected() {
            self.post(vec![crate::user_error::toast_offline(ctx)]);
            return;
        }
        let Some(draft) = self.details_now().draft else {
            self.post(vec![NoticeCommand::Show(
                ToastRequest::warning(crate::user_error::DETAILS_STILL_LOADING)
                    .description(crate::user_error::OFFLINE_NEXT_STEP)
                    .finish(),
            )]);
            return;
        };
        self.edit_details(|state| state.save_pending = true);
        let result: Result<(Validation, MetadataDraft), RpcError> = async {
            let value = serde_json::to_value(&draft).unwrap_or(Value::Null);
            let validation = super::backend::read_json::<Validation>(
                methods::METADATA_VALIDATE,
                self.backend
                    .livestream_request(methods::METADATA_VALIDATE, value.clone())
                    .await?,
            )?;
            self.edit_details(|state| state.validation = Some(validation.clone()));
            let saved = super::backend::read_json::<MetadataDraft>(
                methods::METADATA_UPDATE,
                self.backend
                    .livestream_request(methods::METADATA_UPDATE, value)
                    .await?,
            )?;
            Ok((validation, saved))
        }
        .await;
        self.edit_details(|state| state.save_pending = false);
        match result {
            Ok((validation, saved)) => {
                self.edit_details(|state| state.draft = Some(saved));
                if !validation.valid {
                    let count = validation.issues.len();
                    self.post(vec![NoticeCommand::Show(
                        ToastRequest::warning(crate::user_error::saved_needs_attention(count))
                            .id("stream-details-saved")
                            .finish(),
                    )]);
                }
            }
            Err(error) => self.report_error(&error, ctx),
        }
    }

    /// `scheduledThumbnail.import`: copy the picked file into the managed
    /// thumbnail root. Answers the asset id, or `None` when refused.
    pub async fn import_scheduled_thumbnail(&self, source_capability: &str) -> Option<String> {
        self.import_scheduled_thumbnail_result(source_capability)
            .await
            .ok()
    }

    /// `scheduledThumbnail.import` with the `input-file` capability the app
    /// issued for the picked file (plan 260 S1.5b: the backend refuses a raw
    /// `path` on the Studio's credential). Answers the asset id, or the
    /// words the field shows under Thumbnail.
    pub async fn import_scheduled_thumbnail_result(
        &self,
        source_capability: &str,
    ) -> Result<String, String> {
        match self
            .backend
            .livestream_request(
                SCHEDULED_THUMBNAIL_IMPORT,
                scheduled_thumbnail_import_params(source_capability),
            )
            .await
        {
            Ok(value) => value
                .get("id")
                .or_else(|| value.get("assetId"))
                .and_then(Value::as_str)
                .map(str::to_string)
                .ok_or_else(|| copy::THUMBNAIL_IMPORT_FAILED.to_string()),
            Err(error) => {
                self.config.logger.warn(format!(
                    "Studio: scheduledThumbnail.import did not import ({error})."
                ));
                Err(thumbnail_import_error_message(&error))
            }
        }
    }

    /// Choose thumbnail… (Stream details and Schedule): the picked file's
    /// single-use `input-file` capability, issued on `bootstrap`'s admin
    /// credential, then [`Self::import_scheduled_thumbnail_result`] with it,
    /// as Images, Sounds and the Library import theirs. Answers the stored
    /// asset id, or the words the field shows under Thumbnail.
    pub async fn import_scheduled_thumbnail_file(
        &self,
        bootstrap: &BackendBootstrap,
        path: &Path,
    ) -> Result<String, String> {
        let (_, issued) = issue_capability(
            bootstrap,
            path,
            ResourceKind::InputFile,
            IssueOptions::default(),
        )
        .await
        .map_err(|error| {
            self.config.logger.warn(format!(
                "Studio: Choose thumbnail has no file capability ({error})."
            ));
            copy::THUMBNAIL_IMPORT_FAILED.to_string()
        })?;
        self.import_scheduled_thumbnail_result(&issued.capability_id)
            .await
    }

    /// `searchTwitchCategories` / `searchKickCategories`.
    pub async fn search_categories(&self, platform: &str, query: &str) {
        let trimmed = query.trim().to_string();
        let kick = platform == "kick";
        if trimmed.chars().count() < 2 {
            self.edit_details(|state| {
                state.category_results.clear();
                state.category_pending = false;
                state.category_searched = None;
            });
            return;
        }
        #[cfg(debug_assertions)]
        if let Some(seed) = self.details_now().smoke_category_search {
            if seed.pending {
                self.edit_details(|state| {
                    state.category_results.clear();
                    state.category_pending = true;
                    state.category_searched = None;
                });
                return;
            }
            let needle = trimmed.to_lowercase();
            let filtered: Vec<(String, String)> = seed
                .results
                .into_iter()
                .filter(|(_, name)| name.to_lowercase().contains(&needle))
                .collect();
            self.edit_details(|state| {
                state.category_results = filtered;
                state.category_pending = false;
                state.category_searched = Some(trimmed.clone());
            });
            return;
        }
        let account = self
            .platforms_now()
            .account(platform)
            .map(|a| a.account_id.clone());
        self.edit_details(|state| state.category_pending = true);
        let (method, params) = if kick {
            (
                methods::KICK_SEARCH_CATEGORIES,
                json!({ "accountId": account, "query": trimmed, "limit": 10 }),
            )
        } else {
            (
                methods::TWITCH_SEARCH_CATEGORIES,
                json!({ "accountId": account, "query": trimmed, "first": 10 }),
            )
        };
        let answer = self.backend.livestream_request(method, params).await;
        let results: Vec<(String, String)> = answer
            .as_ref()
            .ok()
            .and_then(|v| v.get("categories"))
            .and_then(Value::as_array)
            .map(|list| {
                list.iter()
                    .filter_map(|c| {
                        let id = match c.get("id")? {
                            Value::String(id) => id.clone(),
                            Value::Number(id) => id.to_string(),
                            _ => return None,
                        };
                        Some((id, c.get("name")?.as_str()?.to_string()))
                    })
                    .collect()
            })
            .unwrap_or_default();
        self.edit_details(|state| {
            state.category_results = results;
            state.category_pending = false;
            state.category_searched = Some(trimmed.clone());
        });
        if let Err(error) = answer {
            let object = if kick {
                "Kick categories"
            } else {
                "Twitch categories"
            };
            self.report_error(
                &error,
                UserErrorContext {
                    action: "search",
                    object,
                },
            );
        }
    }

    /// Debug-only smoke/parity seam (`studio-destinations-parity-seed`):
    /// seeds or clears synthetic Destinations platform accounts/credentials,
    /// category search results/pending state, and thumbnail state.
    #[cfg(debug_assertions)]
    pub fn seed_destinations_parity_for_smoke(&self, seed: SmokeDestinationsParitySeed) {
        if seed.clear
            || seed.accounts.is_some()
            || seed.credentials.is_some()
            || seed.x_live_categories.is_some()
            || seed.x_live_categories_status.is_some()
            || seed.x_capability.is_some()
        {
            self.edit_platforms(|state| {
                if seed.clear {
                    state.accounts.clear();
                    state.credentials.clear();
                    state.x_live_categories.clear();
                    state.x_live_categories_status =
                        crate::livestream::x_categories::XLiveCategoriesStatus::Idle;
                }
                if let Some(accounts) = seed.accounts {
                    state.accounts = accounts;
                    state.loaded = true;
                }
                if let Some(credentials) = seed.credentials {
                    state.credentials = credentials;
                }
                if let Some(categories) = seed.x_live_categories {
                    state.x_live_categories = categories;
                }
                if let Some(status) = seed.x_live_categories_status {
                    state.x_live_categories_status = status;
                }
                if let Some(capability) = seed.x_capability {
                    state.x_capability = capability;
                    state.x_capability_loading = false;
                }
            });
        }
        self.edit_details(|state| {
            if seed.clear {
                state.category_results.clear();
                state.category_pending = false;
                state.category_searched = None;
                state.smoke_category_search = None;
                state.smoke_thumbnail_error = None;
                state.smoke_x_live = None;
                state.smoke_entitlements = None;
                state.smoke_oauth_url = None;
                if let Some(draft) = state.draft.as_mut() {
                    draft.thumbnail_asset_id = None;
                    if let Some(twitch) = draft
                        .target_overrides
                        .iter_mut()
                        .find(|t| t.platform == "twitch")
                    {
                        twitch.twitch_category_id = None;
                        twitch.twitch_category_name = None;
                    }
                    if let Some(x) = draft
                        .target_overrides
                        .iter_mut()
                        .find(|t| t.platform == "x")
                    {
                        x.x_category_id = None;
                        x.x_category_name = None;
                    }
                }
            }
            if let Some(topology) = seed.output_check.clone() {
                state.topology = topology;
            }
            if let Some(locked) = seed.livestreaming_locked.clone() {
                state.smoke_entitlements = locked.map(|reason| {
                    use videorc_protocol::{EntitlementState, FeatureId};
                    let mut plan = crate::account::entitlements::default_basic_entitlements();
                    for capability in &mut plan.capabilities {
                        if capability.feature_id == FeatureId::Livestreaming {
                            capability.state = EntitlementState::Disabled;
                            capability.reason = Some(reason.clone());
                        }
                    }
                    plan
                });
            }
            if let Some(category_search) = seed.category_search {
                state.category_results.clear();
                state.category_pending = false;
                state.category_searched = None;
                state.smoke_category_search = category_search;
            }
            if let Some(twitch_category) = seed.twitch_category {
                let draft = state.draft.get_or_insert_with(MetadataDraft::default);
                let target = if let Some(existing) = draft
                    .target_overrides
                    .iter_mut()
                    .find(|t| t.platform == "twitch")
                {
                    existing
                } else {
                    draft.target_overrides.push(TargetDraft {
                        platform: "twitch".to_string(),
                        ..TargetDraft::default()
                    });
                    draft
                        .target_overrides
                        .last_mut()
                        .expect("pushed twitch override")
                };
                match twitch_category {
                    Some((id, name)) => {
                        target.twitch_category_id = Some(id);
                        target.twitch_category_name = Some(name);
                    }
                    None => {
                        target.twitch_category_id = None;
                        target.twitch_category_name = None;
                    }
                }
            }
            if let Some(x_category) = seed.x_category {
                let draft = state.draft.get_or_insert_with(MetadataDraft::default);
                let target = if let Some(existing) = draft
                    .target_overrides
                    .iter_mut()
                    .find(|t| t.platform == "x")
                {
                    existing
                } else {
                    draft.target_overrides.push(TargetDraft {
                        platform: "x".to_string(),
                        ..TargetDraft::default()
                    });
                    draft
                        .target_overrides
                        .last_mut()
                        .expect("pushed x override")
                };
                match x_category {
                    Some((id, name)) => {
                        target.x_category_id = Some(id);
                        target.x_category_name = Some(name);
                    }
                    None => {
                        target.x_category_id = None;
                        target.x_category_name = None;
                    }
                }
            }
            if let Some(draft_title) = seed.draft_title {
                let draft = state.draft.get_or_insert_with(MetadataDraft::default);
                draft.title = draft_title;
            }
            if let Some(x_live) = seed.x_live {
                state.smoke_x_live = x_live;
            }
            if let Some(url) = seed.oauth_start_url {
                state.smoke_oauth_url = url;
            }
            if let Some(asset_id) = seed.thumbnail_asset_id {
                let draft = state.draft.get_or_insert_with(MetadataDraft::default);
                draft.thumbnail_asset_id = asset_id;
            }
            if let Some(error) = seed.thumbnail_error {
                state.smoke_thumbnail_error = error;
            }
        });
    }

    // --- Discord -------------------------------------------------------

    async fn read_discord(&self) {
        match self
            .backend
            .livestream_request(discord::methods::GET, Value::Null)
            .await
            .and_then(|v| super::backend::read_json::<Snapshot>(discord::methods::GET, v))
        {
            Ok(snapshot) => {
                self.edit_details(|state| {
                    state.discord = Some(snapshot);
                    state.discord_error = None;
                });
                self.refresh_discord_preview().await;
            }
            Err(_) => self.edit_details(|state| {
                state.discord_error = Some(copy::DISCORD_UNREADABLE.to_string());
            }),
        }
    }

    /// `discord.links.preview` for the destinations as they are now.
    pub async fn refresh_discord_preview(&self) {
        let capture = self.snapshot().settings.capture_doc;
        let targets = crate::livestream::targets::targets(&capture);
        let params = json!({ "targets": discord::link_targets(&targets, &capture) });
        if let Ok(value) = self
            .backend
            .livestream_request(discord::methods::LINKS_PREVIEW, params)
            .await
            && let Ok(preview) = serde_json::from_value::<Preview>(value)
        {
            self.edit_details(|state| state.discord_preview = Some(preview));
        }
    }

    /// The refusal's words (`discordRefusal`): the backend's own for a
    /// Discord refusal, else the user-error sentence.
    fn discord_refusal(
        &self,
        error: &RpcError,
        action: &'static str,
        object: &'static str,
    ) -> String {
        if error.code.starts_with("discord-") {
            return error.message.clone();
        }
        let copy = crate::user_error::user_error_message(
            crate::user_error::Failure::Rpc(error),
            Some(UserErrorContext { action, object }),
        );
        format!("{} {}", copy.title, copy.description)
    }

    /// `update(patch)`: `None` when saved, else the refusal (also shown
    /// under the section).
    pub async fn discord_update(&self, patch: Value) -> Option<String> {
        #[cfg(debug_assertions)]
        if self
            .details_now()
            .smoke_discord
            .as_ref()
            .is_some_and(|s| s.mock_actions)
        {
            return self.smoke_discord_update(patch);
        }
        match self
            .backend
            .livestream_request(discord::methods::UPDATE, patch)
            .await
            .and_then(|v| super::backend::read_json::<Snapshot>(discord::methods::UPDATE, v))
        {
            Ok(snapshot) => {
                self.edit_details(|state| {
                    state.discord = Some(snapshot);
                    state.discord_error = None;
                });
                self.refresh_discord_preview().await;
                None
            }
            Err(error) => {
                let message = self.discord_refusal(&error, "save", "the Discord settings");
                self.edit_details(|state| state.discord_error = Some(message.clone()));
                Some(message)
            }
        }
    }

    /// `saveWebhook(url)`: `None` when saved (the URL is never kept).
    pub async fn discord_save_webhook(&self, url: &str) -> Option<String> {
        #[cfg(debug_assertions)]
        if self
            .details_now()
            .smoke_discord
            .as_ref()
            .is_some_and(|s| s.mock_actions)
        {
            if let Some(err) = discord::webhook_format_error(url) {
                return Some(err.to_string());
            }
            self.edit_details(|state| {
                let snap = state.discord.get_or_insert_with(Snapshot::default);
                let next = snap.webhooks.len() + 1;
                snap.webhooks.push(discord::Webhook {
                    id: format!("smoke-wh-added-{next}"),
                    name: Some("Added Webhook".to_string()),
                    hint: "…added".to_string(),
                    last_post: None,
                    last_error: None,
                });
                state.discord_error = None;
            });
            return None;
        }
        match self
            .backend
            .livestream_request(discord::methods::WEBHOOK_SAVE, json!({ "url": url }))
            .await
            .and_then(|v| super::backend::read_json::<Snapshot>(discord::methods::WEBHOOK_SAVE, v))
        {
            Ok(snapshot) => {
                self.edit_details(|state| state.discord = Some(snapshot));
                self.refresh_discord_preview().await;
                None
            }
            Err(error) => Some(self.discord_refusal(&error, "connect", "the webhook")),
        }
    }

    pub async fn discord_remove_webhook(&self, webhook_id: &str) {
        #[cfg(debug_assertions)]
        if self
            .details_now()
            .smoke_discord
            .as_ref()
            .is_some_and(|s| s.mock_actions)
        {
            let target = webhook_id.to_string();
            self.edit_details(|state| {
                if let Some(snap) = state.discord.as_mut() {
                    snap.webhooks.retain(|w| w.id != target);
                }
            });
            return;
        }
        match self
            .backend
            .livestream_request(
                discord::methods::WEBHOOK_REMOVE,
                json!({ "webhookId": webhook_id }),
            )
            .await
            .and_then(|v| {
                super::backend::read_json::<Snapshot>(discord::methods::WEBHOOK_REMOVE, v)
            }) {
            Ok(snapshot) => self.edit_details(|state| state.discord = Some(snapshot)),
            Err(error) => {
                let message = self.discord_refusal(&error, "remove", "the webhook");
                self.edit_details(|state| state.discord_error = Some(message));
            }
        }
    }

    /// `sendTest(webhookId)`: `Ok(messageUrl)` or the refusal.
    pub async fn discord_send_test(&self, webhook_id: &str) -> Result<Option<String>, String> {
        #[cfg(debug_assertions)]
        if self
            .details_now()
            .smoke_discord
            .as_ref()
            .is_some_and(|s| s.mock_actions)
        {
            let _ = webhook_id;
            return Ok(Some(
                "https://discord.com/channels/100000000000000000/200000000000000000/300000000000000000"
                    .to_string(),
            ));
        }
        let capture = self.snapshot().settings.capture_doc;
        let targets = crate::livestream::targets::targets(&capture);
        let params = json!({
            "targets": discord::link_targets(&targets, &capture),
            "webhookId": webhook_id,
        });
        match self
            .backend
            .livestream_request(discord::methods::WEBHOOK_SEND_TEST, params)
            .await
        {
            Ok(result) => Ok(result
                .get("messageUrl")
                .and_then(Value::as_str)
                .map(str::to_string)),
            Err(error) => Err(self.discord_refusal(&error, "send", "the test message")),
        }
    }

    #[cfg(debug_assertions)]
    fn smoke_discord_update(&self, patch: Value) -> Option<String> {
        if let Some(link_override) = patch.get("linkOverride").and_then(Value::as_object) {
            let target_id = link_override
                .get("targetId")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            let raw_link = link_override
                .get("link")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            if let Some(ref url) = raw_link
                && !(url.starts_with("https://") || url.starts_with("http://"))
            {
                return Some("Use a link starting with https://.".to_string());
            }
            self.edit_details(|state| {
                if let Some(preview) = state.discord_preview.as_mut()
                    && let Some(row) = preview.links.iter_mut().find(|r| r.target_id == target_id)
                {
                    match raw_link {
                        Some(url) => {
                            row.link_kind = "typed".to_string();
                            row.link = Some(url);
                            row.included = true;
                        }
                        None => {
                            row.link_kind = "none".to_string();
                            row.link = None;
                            row.included = false;
                        }
                    }
                }
            });
            return None;
        }
        self.edit_details(|state| {
            let Some(snap) = state.discord.as_mut() else {
                return;
            };
            if let Some(enabled) = patch.get("enabled").and_then(Value::as_bool) {
                snap.enabled = enabled;
            }
            if let Some(post_as) = patch.get("postAs") {
                snap.post_as = post_as.clone();
            }
            if let Some(ping) = patch.get("ping").and_then(Value::as_str) {
                snap.ping = ping.to_string();
            }
            if let Some(branding) = patch.get("branding").and_then(Value::as_bool) {
                snap.branding = branding;
            }
            if let Some(excluded) = patch.get("excludedTargetIds").and_then(Value::as_array) {
                let ids: Vec<String> = excluded
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect();
                snap.excluded_target_ids = ids.clone();
                if let Some(preview) = state.discord_preview.as_mut() {
                    for row in &mut preview.links {
                        if row.link_kind != "none" {
                            row.included = !ids.contains(&row.target_id);
                        }
                    }
                }
            }
        });
        None
    }

    /// Debug-only smoke/parity seam (`studio-discord-parity-seed`): seeds or
    /// clears synthetic Destinations Discord announcements state (`P877`-`P895`).
    #[cfg(debug_assertions)]
    pub fn seed_discord_parity_for_smoke(&self, seed: SmokeDiscordParitySeed) {
        self.edit_details(|state| {
            if seed.clear {
                state.smoke_discord = None;
                state.discord = None;
                state.discord_preview = None;
                state.discord_error = None;
                return;
            }
            state.smoke_discord = Some(crate::livestream::SmokeDiscordParityOverride {
                mock_actions: seed.mock_actions,
                session_active: seed.session_active,
                connecting: seed.connecting,
            });
            if seed.loading {
                state.discord = None;
                state.discord_preview = None;
                state.discord_error = None;
                return;
            }
            if let Some(error) = seed.error {
                state.discord = None;
                state.discord_preview = None;
                state.discord_error = error;
                return;
            }
            state.discord_error = None;
            if let Some(snapshot) = seed.snapshot {
                state.discord = Some(snapshot);
            }
            if let Some(preview) = seed.preview {
                state.discord_preview = Some(preview);
            }
        });
    }

    /// Debug-only helper to reload real Discord settings after clearing a seed.
    #[cfg(debug_assertions)]
    pub async fn refresh_discord_for_smoke(&self) {
        self.read_discord().await;
    }

    // --- The output check ---------------------------------------------

    /// Nothing to check (no ready destination, no FFmpeg, no backend): the
    /// check forgets its answer.
    pub fn reset_stream_output_check(&self) {
        self.edit_details(|state| state.topology = Topology::NotRequested);
    }

    /// `probeStreamOutputTopology`: asks the backend once per request (a
    /// settled answer for the same request stands unless `force`, and a
    /// check already running for it is joined); the last request wins.
    /// Answers this request's settled check (`Ready` or `Failed`), or
    /// `None` when it couldn't settle: offline, superseded by another
    /// request, or reset. Go Live reads `None` as a check that didn't pass.
    pub async fn check_stream_output(&self, params: Value, force: bool) -> Option<Topology> {
        // An explicit re-check asks for the separate encode from scratch: a
        // rejection isn't remembered past it (P833).
        if force {
            self.forget_session_output_checks(true);
        }
        let key = crate::livestream::ready::probe_key(&params);
        let current = self.details_now().topology;
        let in_flight = matches!(&current, Topology::Pending { key: pending } if *pending == key);
        if !force && in_flight {
            return self.join_output_check(&key).await;
        }
        if !force && current.key() == Some(key.as_str()) {
            return Some(current);
        }
        if !self.is_connected() {
            return None;
        }
        self.edit_details(|state| {
            state.topology = Topology::Pending { key: key.clone() };
        });
        let mut running = RunningCheck {
            studio: self,
            key: key.clone(),
            settled: false,
        };
        let answer = self
            .backend
            .livestream_request(methods::TOPOLOGY_PROBE, params)
            .await;
        running.settled = true;
        self.edit_details(|state| {
            if state.topology.key() != Some(key.as_str()) {
                return;
            }
            state.topology = match answer {
                Ok(result) => Topology::Ready {
                    key: key.clone(),
                    result,
                },
                Err(error) => Topology::Failed {
                    key: key.clone(),
                    message: error.message,
                },
            };
        });
        settled_check(&self.details_now().topology, &key)
    }

    /// The check running for `key`, waited for.
    async fn join_output_check(&self, key: &str) -> Option<Topology> {
        let mut details = self.details();
        let state = details
            .wait_for(|state| {
                !matches!(&state.topology, Topology::Pending { key: pending } if pending == key)
            })
            .await
            .ok()?
            .clone();
        settled_check(&state.topology, key)
    }
}

/// `topology` when it is `key`'s settled check.
fn settled_check(topology: &Topology, key: &str) -> Option<Topology> {
    match topology {
        Topology::Ready { key: settled, .. } | Topology::Failed { key: settled, .. }
            if settled == key =>
        {
            Some(topology.clone())
        }
        _ => None,
    }
}

/// A check in flight; dropped before its answer (its caller went away), it
/// takes its `Pending` back, so whoever joined it stops waiting.
struct RunningCheck<'a, B: StudioBackend> {
    studio: &'a Studio<B>,
    key: String,
    settled: bool,
}

impl<B: StudioBackend> Drop for RunningCheck<'_, B> {
    fn drop(&mut self) {
        if self.settled {
            return;
        }
        let key = &self.key;
        self.studio.edit_details(|state| {
            if matches!(&state.topology, Topology::Pending { key: pending } if pending == key) {
                state.topology = Topology::NotRequested;
            }
        });
    }
}

/// Debug-only smoke seed payload for Destinations parity scenarios
/// (`studio-destinations-parity-seed`).
#[cfg(debug_assertions)]
#[derive(Debug, Clone, Default)]
pub struct SmokeDestinationsParitySeed {
    pub clear: bool,
    pub accounts: Option<Vec<crate::livestream::accounts::PlatformAccount>>,
    pub credentials: Option<Vec<crate::livestream::accounts::ProviderCredentials>>,
    pub category_search: Option<Option<crate::livestream::SmokeCategorySearchSeed>>,
    pub twitch_category: Option<Option<(String, String)>>,
    pub x_category: Option<Option<(String, String)>>,
    pub x_live_categories: Option<Vec<crate::livestream::x_categories::XLiveCategory>>,
    pub x_live_categories_status: Option<crate::livestream::x_categories::XLiveCategoriesStatus>,
    /// X Live's capability as `x.capability` would answer it (first run's
    /// Authorize X Live…, P1483); `Some(None)` clears it.
    pub x_capability: Option<Option<crate::livestream::accounts::XCapability>>,
    /// A fake sign-in page for every platform (P1484); `Some(None)` clears it.
    pub oauth_start_url: Option<Option<String>>,
    pub draft_title: Option<String>,
    pub x_live: Option<Option<crate::livestream::SmokeXLiveParityOverride>>,
    pub thumbnail_asset_id: Option<Option<String>>,
    pub thumbnail_error: Option<Option<String>>,
    /// `Some(Some(reason))`: Livestreaming off on the plan with that reason;
    /// `Some(None)`: the real plan again.
    pub livestreaming_locked: Option<Option<String>>,
    /// The Go Live panel's output check as it would settle (`outputCheck`).
    pub output_check: Option<crate::livestream::ready::Topology>,
}

/// Debug-only smoke seed payload for Destinations Discord parity scenarios
/// (`studio-discord-parity-seed`).
#[cfg(debug_assertions)]
#[derive(Debug, Clone, Default)]
pub struct SmokeDiscordParitySeed {
    pub clear: bool,
    pub loading: bool,
    pub error: Option<Option<String>>,
    pub snapshot: Option<Snapshot>,
    pub preview: Option<Preview>,
    pub session_active: bool,
    pub connecting: bool,
    pub mock_actions: bool,
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use serde_json::json;

    use super::*;
    use crate::studio::StudioConfig;
    use crate::studio::test_support::RecordingLivestream;

    /// The backend refuses a raw `path` on the Studio's credential (plan 260
    /// S1.5b), so Choose thumbnail… sends the picked file's capability.
    #[tokio::test]
    async fn a_thumbnail_import_sends_the_capability_never_a_path() {
        let backend = Arc::new(RecordingLivestream::answering(Ok(
            json!({ "id": "thumb-1", "width": 1280, "height": 720 }),
        )));
        let studio = Studio::new(backend.clone(), StudioConfig::default());

        let imported = studio
            .import_scheduled_thumbnail_result("resource:0b8f0f0e-1d6c-4f55-9c1a-6d8d2c1e1a11")
            .await;

        assert_eq!(imported.as_deref(), Ok("thumb-1"));
        let requests = backend.requests();
        assert_eq!(requests.len(), 1);
        let (method, params) = &requests[0];
        assert_eq!(method, SCHEDULED_THUMBNAIL_IMPORT);
        assert_eq!(
            params,
            &json!({ "sourceCapability": "resource:0b8f0f0e-1d6c-4f55-9c1a-6d8d2c1e1a11" })
        );
        assert!(params.get("path").is_none(), "no raw path: {params}");
    }

    /// A capability refusal never shows the backend's words under Thumbnail.
    #[tokio::test]
    async fn a_capability_refusal_asks_for_the_image_again_in_plain_words() {
        let backend = Arc::new(RecordingLivestream::answering(Err(RpcError::new(
            SCHEDULED_THUMBNAIL_IMPORT,
            "resource-capability-rejected",
            "sourceCapability is required; raw path is not accepted.",
        ))));
        let studio = Studio::new(backend, StudioConfig::default());

        let refused = studio
            .import_scheduled_thumbnail_result("resource:used")
            .await
            .expect_err("refused");

        assert_eq!(refused, copy::THUMBNAIL_IMPORT_FAILED);
        assert!(!refused.contains("sourceCapability"));
        assert!(!refused.contains("raw path"));
    }

    #[test]
    fn the_image_s_own_refusal_shows_as_the_backend_wrote_it() {
        let too_big = RpcError::new(
            SCHEDULED_THUMBNAIL_IMPORT,
            "thumbnail-import-failed",
            "Thumbnail exceeds 20 megapixels.",
        );
        assert_eq!(
            thumbnail_import_error_message(&too_big),
            "Thumbnail exceeds 20 megapixels."
        );
        for (code, message) in [
            (
                "resource-capability-rejected",
                "Resource capability expired.",
            ),
            ("invalid-params", "missing field `path`"),
            ("not-connected", ""),
            ("thumbnail-import-failed", "   "),
        ] {
            let error = RpcError::new(SCHEDULED_THUMBNAIL_IMPORT, code, message);
            assert_eq!(
                thumbnail_import_error_message(&error),
                copy::THUMBNAIL_IMPORT_FAILED,
                "{code}"
            );
        }
    }
}
