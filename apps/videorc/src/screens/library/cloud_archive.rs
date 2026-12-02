//! Library -> Cloud -> Local program archive (P1373-P1374, from Electron's
//! `library-cloud-archive.tsx`): opt-in local copy of the cloud show's
//! program with orientation toggle ("Horizontal"/"Vertical"),
//! "Enable local archive", and job lifecycle controls ("Stop archive",
//! "Cancel archive", "Resume archive", "Discard staging files").

use gpui::{AnyElement, Context, SharedString, div, prelude::*, px};
use videorc_app_core::library::cloud_archive::{self as a, ArchiveAvailability, ArchiveCommand};
#[cfg(debug_assertions)]
use videorc_app_core::library::cloud_archive::{ArchiveState, CloudArchiveView};
use videorc_kit::{
    alert::Alert,
    button::{Button, ButtonSize, ButtonVariant},
    label::static_text_with_id,
    panel_section::PanelSection,
    theme::{TypeScale, hsla},
    toggle_group::{ToggleGroup, ToggleItem},
    tokens::{radius, text},
};

use super::LibraryScreen;

pub(super) fn archive_orientation_value(vertical: bool) -> &'static str {
    if vertical { "v" } else { "h" }
}

pub(super) fn parse_archive_orientation(value: &str) -> Option<bool> {
    match value {
        "h" => Some(false),
        "v" => Some(true),
        _ => None,
    }
}

#[cfg(debug_assertions)]
pub(super) fn apply_smoke_archive_command(
    jobs: &mut Vec<CloudArchiveView>,
    command: ArchiveCommand,
    job_id: &str,
) {
    match command {
        ArchiveCommand::Stop => {
            if let Some(job) = jobs.iter_mut().find(|job| job.id == job_id) {
                job.state = ArchiveState::Complete;
                job.reason = "Archive stopped.".into();
            }
        }
        ArchiveCommand::Cancel => {
            if let Some(job) = jobs.iter_mut().find(|job| job.id == job_id) {
                job.state = ArchiveState::Cancelled;
                job.reason = "Archive cancelled.".into();
            }
        }
        ArchiveCommand::Resume => {
            if let Some(job) = jobs.iter_mut().find(|job| job.id == job_id) {
                job.state = ArchiveState::Copying;
                job.reason = "Resumed copying.".into();
            }
        }
        ArchiveCommand::Discard => {
            jobs.retain(|job| job.id != job_id);
        }
    }
}

impl LibraryScreen {
    pub(super) fn refresh_cloud_archive(&mut self, cx: &mut Context<Self>) {
        #[cfg(debug_assertions)]
        if self.smoke_cloud_seed.is_some() {
            return;
        }
        if !self.core.data().online {
            return;
        }
        let show_id = self.cloud_active_show_id();
        let backend = self.studio.backend().clone();
        self.task(
            async move {
                let jobs = a::archive_status(backend.as_ref()).await.ok();
                let availability = match show_id {
                    Some(show_id) => {
                        Some(a::archive_availability(backend.as_ref(), &show_id).await)
                    }
                    None => Some(ArchiveAvailability::no_room()),
                };
                Ok((jobs, availability))
            },
            |this, result, _| {
                if let Ok((jobs, availability)) = result {
                    if let Some(jobs) = jobs {
                        this.cloud_archive_jobs = jobs;
                    }
                    if let Some(availability) = availability {
                        this.cloud_archive_availability = availability;
                    }
                }
            },
            cx,
        );
    }

    pub(super) fn enable_cloud_archive(&mut self, cx: &mut Context<Self>) {
        if a::enable_disabled(
            &self.cloud_archive_availability,
            self.cloud_archive_busy,
            &self.cloud_archive_jobs,
        ) {
            return;
        }
        let Some(show_id) = self.cloud_active_show_id() else {
            return;
        };
        #[cfg(debug_assertions)]
        if self.smoke_cloud_seed.is_some() {
            self.cloud_archive_error = None;
            let next_id = format!("smoke-archive-{}", self.cloud_archive_jobs.len() + 1);
            self.cloud_archive_jobs.insert(
                0,
                CloudArchiveView {
                    id: next_id,
                    show_id,
                    state: ArchiveState::Waiting,
                    reason: format!(
                        "Waiting for cloud Record ({}).",
                        if self.cloud_archive_vertical {
                            a::VERTICAL
                        } else {
                            a::HORIZONTAL
                        }
                    ),
                    bytes: 0.0,
                    segments: 0,
                    local_session_id: None,
                },
            );
            cx.notify();
            return;
        }
        if !self.core.data().online {
            return;
        }
        let vertical = self.cloud_archive_vertical;
        let backend = self.studio.backend().clone();
        let files = self.files.clone();
        let folder = self
            .studio
            .snapshot()
            .recordings_folder
            .folder
            .map(|f| f.path);
        self.cloud_archive_busy = true;
        self.cloud_archive_error = None;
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
                a::start_archive(
                    backend.as_ref(),
                    &show_id,
                    vertical,
                    output.as_ref().map(|cap| cap.capability_id.as_str()),
                )
                .await
                .map_err(|error| a::action_error(&error))
            },
            |this, result, cx| {
                this.cloud_archive_busy = false;
                this.cloud_archive_error = result.err();
                this.refresh_cloud_archive(cx);
            },
            cx,
        );
        cx.notify();
    }

    pub(super) fn run_cloud_archive_command(
        &mut self,
        command: ArchiveCommand,
        job_id: String,
        cx: &mut Context<Self>,
    ) {
        if self.cloud_archive_busy {
            return;
        }
        #[cfg(debug_assertions)]
        if self.smoke_cloud_seed.is_some() {
            self.cloud_archive_error = None;
            apply_smoke_archive_command(&mut self.cloud_archive_jobs, command, &job_id);
            cx.notify();
            return;
        }
        if !self.core.data().online {
            return;
        }
        let backend = self.studio.backend().clone();
        self.cloud_archive_busy = true;
        self.cloud_archive_error = None;
        self.task(
            async move {
                a::run_archive_command(backend.as_ref(), command, &job_id)
                    .await
                    .map_err(|error| a::action_error(&error))
            },
            |this, result, cx| {
                this.cloud_archive_busy = false;
                this.cloud_archive_error = result.err();
                this.refresh_cloud_archive(cx);
            },
            cx,
        );
        cx.notify();
    }

    pub(super) fn archive_section(
        &self,
        online: bool,
        t: &videorc_kit::tokens::Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let entity = cx.entity();
        let orientation = ToggleGroup::new("cloud-archive-orientation")
            .accessibility_label(a::ORIENTATION_LABEL)
            .value([archive_orientation_value(self.cloud_archive_vertical)])
            .item(ToggleItem::new("h", a::HORIZONTAL))
            .item(ToggleItem::new("v", a::VERTICAL))
            .on_change(move |values, _, cx| {
                let Some(next) = values
                    .first()
                    .and_then(|value| parse_archive_orientation(value.as_ref()))
                else {
                    return;
                };
                entity.update(cx, |this, cx| {
                    this.cloud_archive_vertical = next;
                    cx.notify();
                });
            });

        let enable_disabled = !online
            || a::enable_disabled(
                &self.cloud_archive_availability,
                self.cloud_archive_busy,
                &self.cloud_archive_jobs,
            );

        let mut body: Vec<AnyElement> = vec![
            div()
                .type_scale(text::META)
                .text_color(hsla(t.muted_foreground))
                .child(static_text_with_id(
                    "cloud-archive-availability",
                    self.cloud_archive_availability.reason.clone(),
                ))
                .into_any_element(),
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(8.))
                .child(orientation)
                .child(
                    Button::new("cloud-archive-enable")
                        .label(a::ENABLE)
                        .variant(ButtonVariant::Outline)
                        .disabled(enable_disabled)
                        .on_click(cx.listener(|this, _, _, cx| this.enable_cloud_archive(cx))),
                )
                .into_any_element(),
        ];

        if let Some(error) = &self.cloud_archive_error {
            body.push(
                Alert::new("cloud-archive-error")
                    .title(error.clone())
                    .into_any_element(),
            );
        }

        for job in &self.cloud_archive_jobs {
            let line = a::job_line(job);
            let mut actions = div().flex().flex_wrap().gap(px(8.));
            for command in a::job_commands(job) {
                let job_id = job.id.clone();
                let label = command.label();
                actions = actions.child(
                    Button::new(SharedString::from(format!(
                        "cloud-archive-{}-{label}",
                        job.id
                    )))
                    .label(label)
                    .variant(ButtonVariant::Outline)
                    .size(ButtonSize::Xs)
                    .disabled(!online || self.cloud_archive_busy)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.run_cloud_archive_command(command, job_id.clone(), cx);
                    })),
                );
            }
            let mut row = div()
                .id(SharedString::from(format!("cloud-archive-job-{}", job.id)))
                .role(gpui::Role::Group)
                .aria_label(line.clone())
                .flex()
                .flex_col()
                .gap(px(6.))
                .p(px(10.))
                .rounded(px(radius::ROW))
                .border_1()
                .border_color(hsla(t.border))
                .child(
                    div()
                        .type_scale(text::LABEL)
                        .text_color(hsla(t.foreground))
                        .child(static_text_with_id(
                            SharedString::from(format!("cloud-archive-job-line-{}", job.id)),
                            line,
                        )),
                );
            if !job.reason.is_empty() {
                row = row.child(
                    div()
                        .type_scale(text::META)
                        .text_color(hsla(t.muted_foreground))
                        .child(static_text_with_id(
                            SharedString::from(format!("cloud-archive-job-reason-{}", job.id)),
                            job.reason.clone(),
                        )),
                );
            }
            row = row.child(actions);
            body.push(row.into_any_element());
        }

        PanelSection::new("cloud-archive-section")
            .title(a::TITLE)
            .description(a::DESCRIPTION)
            .last(true)
            .children(body)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn orientation_wire_round_trip() {
        assert_eq!(archive_orientation_value(false), "h");
        assert_eq!(archive_orientation_value(true), "v");
        assert_eq!(parse_archive_orientation("h"), Some(false));
        assert_eq!(parse_archive_orientation("v"), Some(true));
        assert_eq!(parse_archive_orientation("other"), None);
    }

    #[cfg(debug_assertions)]
    #[test]
    fn smoke_archive_commands_update_lifecycle() {
        let mut jobs = vec![
            CloudArchiveView {
                id: "a1".into(),
                show_id: "show-1".into(),
                state: ArchiveState::Copying,
                reason: String::new(),
                bytes: 2_097_152.0,
                segments: 8,
                local_session_id: None,
            },
            CloudArchiveView {
                id: "a2".into(),
                show_id: "show-1".into(),
                state: ArchiveState::Interrupted,
                reason: String::new(),
                bytes: 1_048_576.0,
                segments: 4,
                local_session_id: None,
            },
        ];
        apply_smoke_archive_command(&mut jobs, ArchiveCommand::Stop, "a1");
        assert_eq!(jobs[0].state, ArchiveState::Complete);
        apply_smoke_archive_command(&mut jobs, ArchiveCommand::Resume, "a2");
        assert_eq!(jobs[1].state, ArchiveState::Copying);
        apply_smoke_archive_command(&mut jobs, ArchiveCommand::Cancel, "a2");
        assert_eq!(jobs[1].state, ArchiveState::Cancelled);
        apply_smoke_archive_command(&mut jobs, ArchiveCommand::Discard, "a1");
        assert_eq!(jobs.len(), 1);
        assert_eq!(jobs[0].id, "a2");
    }
}
