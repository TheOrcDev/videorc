use super::*;
use gpui::{AnyElement, SharedString};
use serde::Deserialize;
use std::path::Path;
use videorc_app_core::StudioBackend;
use videorc_app_core::settings_page::obs_import::{self as o, copy as c};
use videorc_app_core::studio::{
    recordings_folder::StoredFolder,
    settings::{SettingWrite, keys},
};
use videorc_kit::{
    alert::{Alert, AlertVariant},
    button::{Button, ButtonSize, ButtonVariant},
    dialog::{Dialog, DialogSize},
    icon::{IconName, icon},
    label::static_text,
    scroll_area::ScrollArea,
    select::Select,
};

use crate::screens::dialogs::after_open_change;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ObsBackgroundImportAnswer {
    id: String,
    asset_file_name: String,
    thumbnail_file_name: Option<String>,
}

fn is_supported_background_file(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            matches!(
                ext.to_ascii_lowercase().as_str(),
                "png" | "jpg" | "jpeg" | "webp"
            )
        })
}

pub(super) struct ObsImport {
    pub state: o::ObsDialogState,
    pub dialog: DialogHandle,
    error: Option<String>,
}
impl Default for ObsImport {
    fn default() -> Self {
        Self {
            state: o::ObsDialogState::default(),
            dialog: DialogHandle::new(false),
            error: None,
        }
    }
}
struct Quality;
impl o::QualityLabel for Quality {
    fn video_quality_full(&self, width: u32, height: u32, fps: u32) -> String {
        videorc_app_core::account::entitlements::format_video_quality_full(width, height, fps, None)
    }
}
impl SettingsScreen {
    fn obs_plan(&self) -> Option<o::ObsImportPlan> {
        let setup = self.obs.state.setup()?;
        let snapshot = self.studio.snapshot();
        let target = o::BackgroundLibrary::unattended_import_slot(&snapshot.background_registry);
        Some(o::map_obs_setup(
            setup,
            &snapshot.sources.devices.devices,
            target.as_ref(),
            &Quality,
        ))
    }

    pub(super) fn open_obs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.disabled()
            || self.obs.state.applying
            || videorc_app_core::first_run::replay_locked(&self.studio.snapshot().session.status)
        {
            return;
        }
        self.obs.state.opened();
        self.obs.error = None;
        self.obs.dialog.open(window, cx);
        let ticket = self.obs.state.read_ticket;
        let bootstrap = self.backend.borrow().bootstrap().cloned();
        let job = self.runtime.spawn(async move {
            let bootstrap = bootstrap.ok_or(c::NO_ANSWER)?;
            let value = o::reads::discover(&bootstrap)
                .await
                .map_err(|_| c::NO_ANSWER)?;
            serde_json::from_value::<o::ObsDiscovery>(value).map_err(|_| c::NO_ANSWER)
        });
        cx.spawn(async move |entity, cx| {
            let answer = job.await.ok().and_then(Result::ok);
            let _ = entity.update(cx, |this, cx| {
                if !this.obs.dialog.is_open() || this.obs.state.read_ticket != ticket {
                    return;
                }
                if let Some(found) = answer {
                    let read = this.obs.state.discovered(found);
                    this.read_obs(read, cx);
                } else {
                    this.obs.state.discovery = o::DiscoveryState::Failed(c::NO_ANSWER.into());
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn read_obs(&mut self, read: Option<(String, String, u64)>, cx: &mut Context<Self>) {
        let Some((collection, profile, ticket)) = read else {
            return;
        };
        let bootstrap = self.backend.borrow().bootstrap().cloned();
        let studio = self.studio.clone();
        let job = self.runtime.spawn(async move {
            let bootstrap = bootstrap.ok_or(c::NO_ANSWER.to_string())?;
            studio.refresh_sources().await.ok();
            let value = o::reads::read(&bootstrap, &collection, &profile)
                .await
                .map_err(|_| c::PROFILE_UNREADABLE.to_string())?;
            let mut setup: Option<o::ObsSetup> =
                serde_json::from_value(value).map_err(|_| c::PROFILE_UNREADABLE.to_string())?;
            if let Some(setup) = &mut setup {
                if let Some(path) = setup.recording_path.take() {
                    let path = PathBuf::from(path);
                    if let Ok(selection) =
                        videorc_app_core::resources::authorize_output_directory(&bootstrap, &path)
                            .await
                    {
                        setup.recording_directory = Some(o::RecordingDirectory {
                            path,
                            display_name: selection.display_name,
                        });
                    }
                }
                for source in &mut setup.sources {
                    let Some(source_path) = source.file_path.take() else {
                        continue;
                    };
                    if source.kind != "image" {
                        continue;
                    }
                    let path = PathBuf::from(&source_path);
                    if !is_supported_background_file(&path) || !path.is_file() {
                        continue;
                    }
                    if let Ok((_, issued)) = videorc_app_core::resources::issue_capability(
                        &bootstrap,
                        &path,
                        videorc_app_core::resources::capability::ResourceKind::InputFile,
                        videorc_app_core::resources::capability::IssueOptions::default(),
                    )
                    .await
                        && let Ok(value) = studio
                            .backend()
                            .sources_request(
                                "backgrounds.import",
                                serde_json::json!({ "sourceCapability": issued.capability_id }),
                            )
                            .await
                        && let Ok(imported) =
                            serde_json::from_value::<ObsBackgroundImportAnswer>(value)
                    {
                        let name = path
                            .file_stem()
                            .and_then(|stem| stem.to_str())
                            .filter(|stem| !stem.is_empty())
                            .unwrap_or(&source.name);
                        let thumb = imported
                            .thumbnail_file_name
                            .as_deref()
                            .unwrap_or(&imported.asset_file_name);
                        source.managed_background = Some(o::ManagedBackground::from_files(
                            &imported.id,
                            name,
                            &imported.asset_file_name,
                            thumb,
                        ));
                    }
                }
            }

            Ok(setup)
        });
        cx.spawn(async move |entity, cx| {
            let answer = job
                .await
                .unwrap_or_else(|_| Err(c::PROFILE_UNREADABLE.into()));
            let _ = entity.update(cx, |this, cx| {
                if this.obs.dialog.is_open() {
                    this.obs.state.read_answered(ticket, answer);
                }
                cx.notify();
            });
        })
        .detach();
    }
}

#[cfg(debug_assertions)]
pub struct SmokeObsSeed {
    pub discovery: o::DiscoveryState,
    pub read: o::ReadState,
    pub collection: Option<String>,
    pub profile: Option<String>,
    pub open: bool,
}

impl SettingsScreen {
    #[cfg(debug_assertions)]
    pub fn smoke_seed_obs(
        &mut self,
        seed: SmokeObsSeed,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.obs.error = None;
        self.obs.state.applying = false;
        self.obs.state.open = seed.open;
        self.obs.state.discovery = seed.discovery;
        self.obs.state.collection = seed.collection;
        self.obs.state.profile = seed.profile;
        self.obs.state.read = seed.read;
        self.obs.state.read_ticket = self.obs.state.read_ticket.wrapping_add(1);
        if seed.open {
            self.obs.dialog.open(window, cx);
        } else if self.obs.dialog.is_open() {
            self.obs.dialog.close(window, cx);
        }
        cx.notify();
    }

    fn apply_obs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.disabled()
            || !self.obs.dialog.is_open()
            || self.obs.state.applying
            || self.studio.snapshot().session.is_session_active()
        {
            return;
        }
        let Some(plan) = self.obs_plan() else {
            return;
        };
        let Some(profile) = self.obs.state.profile.clone() else {
            return;
        };
        let Some(bootstrap) = self.backend.borrow().bootstrap().cloned() else {
            return;
        };
        self.obs.state.applying = true;
        self.busy = true;
        self.obs.error = None;
        let studio = self.studio.clone();
        let generation = studio.snapshot().connection_generation;
        let job = self.runtime.spawn(async move {
            // Never store or log the raw key in UI state. Fetch only on consent.
            let raw_key = if plan.stream.as_ref().is_some_and(o::StreamPlan::has_key) {
                Some(
                    o::reads::stream_key(&bootstrap, &profile)
                        .await
                        .map_err(|_| ())?,
                )
            } else {
                None
            };
            let state = studio.snapshot();
            if state.session.is_session_active()
                || state.connection_generation != generation
                || !studio.is_connected()
            {
                return Err(());
            }
            if let Some(key) = raw_key {
                let target = plan
                    .stream
                    .as_ref()
                    .and_then(o::StreamPlan::key_platform)
                    .ok_or(())?;
                if !studio.save_manual_stream_key(target, &key).await {
                    return Err(());
                }
            }
            let state = studio.snapshot();
            if state.session.is_session_active() || state.connection_generation != generation {
                return Err(());
            }
            let now = chrono::Utc::now().to_rfc3339();
            studio
                .update_capture_config(|config| {
                    o::merge_obs_import_into_config(config, &plan, &now)
                })
                .await
                .map_err(|_| ())?;
            if let (Some(picture), Some(slot_id)) =
                (&plan.background_asset, &plan.background_slot_id)
            {
                studio
                    .import_and_apply_background_slot(slot_id, picture, &now)
                    .await
                    .map_err(|_| ())?;
            }
            if let Some(directory) = plan.output_directory {
                let folder = StoredFolder {
                    path: directory.path,
                    display_name: directory.display_name,
                };
                studio
                    .write_settings(vec![SettingWrite::Put {
                        key: keys::RECORDINGS_FOLDER.into(),
                        value: serde_json::to_value(folder).map_err(|_| ())?,
                    }])
                    .await
                    .map_err(|_| ())?;
            }
            Ok::<_, ()>(())
        });
        let window_handle = window.window_handle();
        cx.spawn(async move |entity, cx| {
            let ok = matches!(job.await, Ok(Ok(())));
            let _ = cx.update_window(window_handle, |_, window, cx| {
                let _ = entity.update(cx, |this, cx| {
                    this.busy = false;
                    this.obs.state.applying = false;
                    if ok {
                        this.obs.error = None;
                        this.obs.state.closed();
                        if this.obs.dialog.is_open() {
                            this.obs.dialog.close(window, cx);
                        }
                    } else {
                        this.obs.error = Some(c::read_failed(c::NO_ANSWER));
                    }
                    cx.notify();
                });
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn obs_dialog(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        if !self.obs.dialog.is_open() {
            return div().into_any_element();
        }
        let t = theme::current(window, cx).theme();
        let plan = self.obs_plan();
        let model = o::obs_dialog_view(&self.obs.state, plan.as_ref());
        let mut body = div().flex().flex_col().gap(px(10.));
        if model.pickers {
            for (is_collection, id, label, placeholder, options, selected) in [
                (
                    true,
                    "obs-collection",
                    c::SCENE_COLLECTION,
                    c::PICK_COLLECTION,
                    model.collections,
                    self.obs.state.collection.clone(),
                ),
                (
                    false,
                    "obs-profile",
                    c::PROFILE,
                    c::PICK_PROFILE,
                    model.profiles,
                    self.obs.state.profile.clone(),
                ),
            ] {
                let mut select = Select::new(id)
                    .accessibility_label(label)
                    .placeholder(placeholder)
                    .value(selected.map(SharedString::from))
                    .disabled(model.applying);
                for name in options {
                    select = select.option(name.clone(), name);
                }
                let entity = cx.entity();
                body = body.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .child(
                            div()
                                .type_scale(text::META)
                                .text_color(hsla(t.muted_foreground))
                                .child(static_text(label)),
                        )
                        .child(select.on_change(move |value, _, cx| {
                            entity.update(cx, |this, cx| {
                                if this.obs.state.applying {
                                    return;
                                }
                                this.obs.error = None;
                                let read = if is_collection {
                                    this.obs.state.pick(Some(value.to_string()), None)
                                } else {
                                    this.obs.state.pick(None, Some(value.to_string()))
                                };
                                this.read_obs(read, cx);
                                cx.notify();
                            });
                        })),
                );
            }
        }
        if !model.status.is_empty() {
            body = body.child(
                div()
                    .type_scale(text::META)
                    .text_color(hsla(t.muted_foreground))
                    .child(static_text(model.status)),
            );
        }
        for (id, error_text) in [
            ("obs-discovery-error", model.discovery_error),
            ("obs-read-error", model.read_error),
        ]
        .into_iter()
        .filter(|(_, msg)| !msg.is_empty())
        {
            body = body.child(
                Alert::new(id)
                    .variant(AlertVariant::Destructive)
                    .title(error_text)
                    .action(
                        Button::new(format!("{id}-retry"))
                            .label(c::TRY_AGAIN)
                            .variant(ButtonVariant::Outline)
                            .size(ButtonSize::Xs)
                            .disabled(self.busy)
                            .on_click(cx.listener(|this, _, window, cx| this.open_obs(window, cx))),
                    ),
            );
        }
        if !model.groups.is_empty() {
            let mut report = div().flex().flex_col().gap(px(10.));
            for (verdict, lines) in model.groups {
                let (glyph, tint) = match verdict {
                    o::Verdict::Imported => (IconName::CheckCircleFill, t.success),
                    o::Verdict::Approximated => (IconName::WarningFill, t.warning),
                    o::Verdict::Skipped => (IconName::XCircleFill, t.muted_foreground),
                };
                let mut group = div().flex().flex_col().gap(px(4.)).child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .type_scale(text::META)
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(hsla(t.foreground))
                        .child(icon(glyph, 14., hsla(tint)))
                        .child(static_text(verdict.title())),
                );
                for line in lines {
                    group = group.child(
                        div()
                            .pl(px(20.))
                            .type_scale(text::META)
                            .text_color(hsla(t.muted_foreground))
                            .child(static_text(format!("{} · {}", line.subject, line.note))),
                    );
                }
                report = report.child(group);
            }
            body = body.child(
                div()
                    .max_h(px(260.))
                    .child(ScrollArea::new("obs-report-scroll").child(report)),
            );
        }
        if let Some(error_text) = self.obs.error.clone() {
            body = body.child(
                Alert::new("obs-apply-error")
                    .variant(AlertVariant::Destructive)
                    .title(error_text),
            );
        }
        let owner = cx.entity().downgrade();
        Dialog::new("obs-import", &self.obs.dialog, c::TITLE)
            .size(DialogSize::Lg)
            .description(c::DESCRIPTION)
            .on_open_change(move |open, _, window, cx| {
                if !open {
                    after_open_change(&owner, window, cx, |this, window, cx| {
                        if this.obs.state.applying {
                            this.obs.dialog.open(window, cx);
                        } else {
                            this.obs.state.closed();
                        }
                        cx.notify();
                    });
                }
            })
            .child(body)
            .footer(
                Button::new("obs-cancel")
                    .label(c::CANCEL)
                    .variant(ButtonVariant::Ghost)
                    .disabled(model.applying)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.obs.state.closed();
                        this.obs.dialog.close(window, cx);
                        cx.notify();
                    })),
            )
            .footer(
                Button::new("obs-apply")
                    .label(if model.applying {
                        c::IMPORTING
                    } else {
                        c::IMPORT
                    })
                    .icon(IconName::DownloadSimple)
                    .disabled(
                        !model.can_import
                            || self.disabled()
                            || self.studio.snapshot().session.is_session_active(),
                    )
                    .on_click(cx.listener(|this, _, window, cx| this.apply_obs(window, cx))),
            )
            .into_any_element()
    }
}
