//! The Program card's state around its picture (`show-stage.tsx`
//! ProgramMonitor; P386, P387, P392, P393): the program page's report on the
//! stage it draws and the takeover's "Muted for takeover" badge beside the
//! title, and under the frame the lines that keep news in
//! words (the avatar's and the graphics' refusals, the scene's line) and
//! the room's opt-in chips, which take the host to Guests (their one home).
//!
//! A node show's return draws none of these: its picture is the encoded
//! program, which already carries the takeover, the avatar and the graphics.

use std::path::PathBuf;

use gpui::{AnyElement, Context, ObjectFit, Role, SharedString, div, img, prelude::*, px};
use serde_json::Value;
use tokio::sync::broadcast::error::RecvError;
use videorc_app_core::BackendEvent;
use videorc_app_core::guests::presentation::managed_program_preview_of;
use videorc_app_core::guests::program::{
    OptInChip, ProgramMonitorView, ProgramPreviewState, ProgramStateClock, StageMonitorState,
    is_managed_show, program_state_badge, room_program_chips, room_program_summary,
};
use videorc_app_core::guests::view::{self as guests_view, output_profile_chips};
use videorc_app_core::livestream::talk_show_outputs;
use videorc_app_core::studio::StudioBackend;
use videorc_app_core::studio::room_presentation::{RoomPresentation, program_lines};
use videorc_app_core::studio::takeover_microphone::{
    TAKEOVER_MUTED_LABEL, TakeoverMicrophoneHold, takeover_muted_hint,
};
use videorc_app_core::studio::takeover_mute::ACTIVE_CHANGED_EVENT;
use videorc_kit::badge::{Badge, BadgeVariant};
use videorc_kit::button::{Button, ButtonSize, ButtonVariant};
use videorc_kit::icon::{IconName, icon};
use videorc_kit::theme::{TypeScale, hsla};
use videorc_kit::tokens::{Theme, text};
use videorc_kit::tooltip::tooltip;

use super::ShowStage;

/// `show-stage-program-state`: the Program state badge's ui-driver id (P386).
pub(super) const PROGRAM_STATE_ID: &str = "show-stage-program-state";
/// `show-stage-program-muted`: the badge's ui-driver id.
pub(super) const PROGRAM_MUTED_ID: &str = "show-stage-program-muted";
/// `show-stage-program-opt-ins`: the chips' ui-driver id.
pub(super) const PROGRAM_OPT_INS_ID: &str = "show-stage-program-opt-ins";

/// The takeover covers the managed program and silences every voice (the
/// program page's rule), so the badge shows while the stage is drawn and a
/// takeover is on air. A node show's return already carries it.
pub(super) fn takeover_mutes_program(view: ProgramMonitorView, takeover_on_air: bool) -> bool {
    takeover_on_air && view == ProgramMonitorView::Stage(StageMonitorState::Shown)
}

/// The managed program's words and chips show whatever its state (Electron
/// `view.source === 'stage'`); a node show's return shows none.
pub(super) fn program_reports(view: ProgramMonitorView) -> bool {
    matches!(view, ProgramMonitorView::Stage(_))
}

/// The chips' accessible name: the summary, then where the button goes
/// (`${roomProgramSummary(avatar, graphics)}. Open Guests`).
pub(super) fn opt_ins_label(presentation: &RoomPresentation) -> String {
    format!(
        "{}. Open Guests",
        room_program_summary(presentation.avatar.as_ref(), presentation.graphics.as_ref())
    )
}

/// The wall clock in milliseconds, as the page dates its reports.
fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| {
            i64::try_from(since.as_millis()).unwrap_or(i64::MAX)
        })
}

impl ShowStage {
    /// The show is live or recording, as Electron's `live`
    /// (`room.live || recording.active`) from the cloud facts.
    pub(super) fn program_running(&self) -> bool {
        self.facts.as_ref().is_some_and(|facts| {
            facts.room.as_ref().is_some_and(|room| room.live)
                || facts
                    .recording
                    .as_ref()
                    .is_some_and(|recording| recording.active)
        })
    }

    /// What the program page reports about the managed stage (plan 249 S6),
    /// or `None` for a node show's return, which has no report.
    pub(super) fn program_state(&self, view: ProgramMonitorView) -> Option<ProgramPreviewState> {
        program_reports(view).then(|| {
            managed_program_preview_of(self.room(), self.program_running(), now_ms()).state
        })
    }

    /// `show-stage-program-state` (P386): the report's state as one word
    /// beside the title, the sentence on hover. "Confirmed" is the success
    /// tone; every other report a warning. Nothing before a report: the
    /// frame says "Waiting for the program…" itself.
    pub(super) fn program_state_badge(
        &self,
        state: Option<ProgramPreviewState>,
    ) -> Option<AnyElement> {
        let badge = program_state_badge(state?)?;
        Some(
            div()
                .id(PROGRAM_STATE_ID)
                .role(Role::Status)
                .aria_label(SharedString::from(format!(
                    "{}. {}",
                    badge.label, badge.detail
                )))
                .flex_shrink_0()
                .child(Badge::new(badge.label).variant(if badge.confirmed {
                    BadgeVariant::Success
                } else {
                    BadgeVariant::Warning
                }))
                .tooltip(tooltip(badge.detail))
                .into_any_element(),
        )
    }

    /// The Shell's page switch: the Program state clock runs only while the
    /// Studio page (and so the Show stage) is shown.
    pub fn set_page_shown(&mut self, shown: bool, cx: &mut Context<Self>) {
        if self.page_shown != shown {
            self.page_shown = shown;
            self.sync_program_clock(cx);
            self.sync_program_avatar();
        }
    }

    /// Starts or stops the Program state clock ([`ProgramStateClock`]): it
    /// exists only while the Show stage is shown on a managed show that is
    /// live or recording, ticks every 5 s, and redraws only when the badge's
    /// state changed (a report that ages past 25 s turns "Out of date" with
    /// no new event). Cloud and talk-show changes redraw on their own.
    pub(super) fn sync_program_clock(&mut self, cx: &mut Context<Self>) {
        let runs = ProgramStateClock::runs(
            self.page_shown,
            is_managed_show(self.show_node_id.as_deref()),
            self.program_running(),
        );
        match (runs, self.program_clock.is_some()) {
            (true, false) => {
                let drawn = self.program_state(self.program_view(cx));
                self.program_clock_state = ProgramStateClock::seeing(drawn);
                self.program_clock = Some(cx.spawn(async move |this, cx| {
                    loop {
                        cx.background_executor()
                            .timer(ProgramStateClock::INTERVAL)
                            .await;
                        let alive = this.update(cx, |stage, cx| {
                            let view = stage.program_view(cx);
                            let state = stage.program_state(view);
                            if stage.program_clock_state.tick(state) {
                                cx.notify();
                            }
                        });
                        if alive.is_err() {
                            break;
                        }
                    }
                }));
            }
            // Dropping the task stops it.
            (false, true) => self.program_clock = None,
            _ => {}
        }
    }

    /// The takeover on air, read now and on every connection, heard on every
    /// change (`screens.active`, `screens.active.changed`): the Studio's
    /// `activeScreen`.
    pub(super) fn watch_takeover(&mut self, cx: &mut Context<Self>) {
        let mut events = self.studio.backend().subscribe();
        cx.spawn(async move |this, cx| {
            loop {
                let event = match events.recv().await {
                    Ok(event) => Some(event),
                    Err(RecvError::Lagged(_)) => None,
                    Err(RecvError::Closed) => break,
                };
                // Only what the match below reads hops to the UI thread.
                if let Some(event) = &event
                    && !crate::app::backend_events::wants(event, &[ACTIVE_CHANGED_EVENT])
                {
                    continue;
                }
                let alive = this.update(cx, |stage, cx| match event {
                    None
                    | Some(BackendEvent::Ready(_))
                    | Some(BackendEvent::EventsLagged(_))
                    | Some(BackendEvent::ClientLagged { .. }) => stage.read_takeover(cx),
                    Some(BackendEvent::Untyped { event, payload })
                        if event == ACTIVE_CHANGED_EVENT =>
                    {
                        // A change heard wins over a read still on its way.
                        stage.takeover_revision += 1;
                        stage.set_takeover(takeover_image(&payload), cx);
                    }
                    Some(_) => {}
                });
                if alive.is_err() {
                    break;
                }
            }
        })
        .detach();
        self.read_takeover(cx);
    }

    fn read_takeover(&mut self, cx: &mut Context<Self>) {
        self.takeover_revision += 1;
        let expected = self.takeover_revision;
        let backend = self.studio.backend().clone();
        let job = self
            .runtime
            .spawn(async move { backend.screens_active().await });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(active)) = job.await else {
                return;
            };
            this.update(cx, |stage, cx| {
                if stage.takeover_revision == expected {
                    stage.set_takeover(active.map(|screen| PathBuf::from(screen.image_path)), cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// The takeover on air (its picture), or none.
    fn set_takeover(&mut self, image: Option<PathBuf>, cx: &mut Context<Self>) {
        if self.takeover_image != image {
            self.takeover_image = image;
            cx.notify();
        }
    }

    /// `show-stage-program-takeover` (P391): the takeover covers the managed
    /// program, so the preview draws its picture over the stage while it is
    /// on air and the stage is drawn. A node show's return carries it.
    pub(super) fn program_takeover_picture(
        &self,
        view: ProgramMonitorView,
        cx: &gpui::App,
    ) -> Option<AnyElement> {
        let raw = self.takeover_image.as_ref()?;
        let screens_dir = self
            .room_host
            .as_ref()
            .map(|host| host.read(cx).screens_dir())?;
        let image = takeover_file(&raw.to_string_lossy(), &screens_dir)?;
        takeover_mutes_program(view, true).then(|| {
            div()
                .id("show-stage-program-takeover")
                .role(Role::Image)
                .aria_label(TAKEOVER_ON_PROGRAM)
                .absolute()
                .inset_0()
                .child(img(image).size_full().object_fit(ObjectFit::Contain))
                .into_any_element()
        })
    }

    /// `show-stage-program-muted` (P387): one word with the microphone rows,
    /// the sentence on hover. A room is open, so the hold is the stream's.
    pub(super) fn program_muted_badge(&self, view: ProgramMonitorView) -> Option<AnyElement> {
        if !takeover_mutes_program(view, self.takeover_image.is_some()) {
            return None;
        }
        let hint = takeover_muted_hint(TakeoverMicrophoneHold::Stream);
        Some(
            div()
                .id(PROGRAM_MUTED_ID)
                .role(Role::Status)
                .aria_label(SharedString::from(format!(
                    "{TAKEOVER_MUTED_LABEL}. {hint}"
                )))
                .flex_shrink_0()
                .child(Badge::new(TAKEOVER_MUTED_LABEL).variant(BadgeVariant::Outline))
                .tooltip(tooltip(hint))
                .into_any_element(),
        )
    }

    /// Under the frame (P392, P393): the lines, then the chips.
    pub(super) fn program_footer(
        &self,
        view: ProgramMonitorView,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        if !program_reports(view) {
            return Vec::new();
        }
        let presentation = self
            .room_host
            .as_ref()
            .map(|host| host.read(cx).room_presentation().clone())
            .unwrap_or_default();
        let subtle = hsla(t.subtle);
        let mut footer: Vec<AnyElement> = program_lines(&presentation)
            .into_iter()
            .map(|(kind, line)| {
                // `text-label text-subtle`: news in words, read as status.
                div()
                    .id(kind.id())
                    .role(Role::Status)
                    .aria_label(SharedString::from(line.clone()))
                    .type_scale(text::LABEL)
                    .text_color(subtle)
                    .child(line)
                    .into_any_element()
            })
            .collect();
        footer.push(self.program_opt_ins(&presentation, cx));
        footer
    }

    /// `show-stage-program-opt-ins`: the room's opt-ins as chips; their one
    /// home is Guests → Room, so the button takes the host there.
    fn program_opt_ins(
        &self,
        presentation: &RoomPresentation,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let entity = cx.entity();
        let chips =
            room_program_chips(presentation.avatar.as_ref(), presentation.graphics.as_ref());
        let mut button = Button::new(PROGRAM_OPT_INS_ID)
            .size(ButtonSize::Xs)
            .variant(ButtonVariant::Ghost)
            .dense(true)
            .accessibility_label(opt_ins_label(presentation))
            .icon_end(IconName::CaretRight)
            .on_click(move |_, _, cx| entity.update(cx, |stage, cx| stage.open_guests(cx)));
        for (chip, label, on) in chips {
            let id = match chip {
                OptInChip::Avatar => "show-stage-program-opt-in-avatar",
                OptInChip::Graphics => "show-stage-program-opt-in-graphics",
            };
            button = button.child(
                div()
                    .id(id)
                    .flex_shrink_0()
                    .child(Badge::new(label).variant(if on {
                        BadgeVariant::Success
                    } else {
                        BadgeVariant::Neutral
                    })),
            );
        }
        // `self-start gap-1`: the chips sit at the start, not stretched.
        div().flex().gap(px(4.)).child(button).into_any_element()
    }
}

impl ShowStage {
    /// `show-stage-output-profile` (P394, plan 249 S17): what each cloud
    /// output really sends, as the room reported it: the facts as chips, the
    /// whole sentence on hover and as the group's name.
    pub(super) fn output_profile_row(&self, t: &Theme) -> Option<AnyElement> {
        let raw = self.output_profile.as_ref()?;
        let chips_profile: Option<guests_view::ManagedOutputProfile> =
            serde_json::from_value(raw.clone()).ok();
        let chips = output_profile_chips(chips_profile.as_ref());
        if chips.is_empty() {
            return None;
        }
        let full: Option<talk_show_outputs::ManagedOutputProfile> =
            serde_json::from_value(raw.clone()).ok();
        let sentence = talk_show_outputs::managed_profile_description(full.as_ref());
        let muted = hsla(t.muted_foreground);
        let mut row = div()
            .id(OUTPUT_PROFILE_ID)
            .role(Role::Group)
            .aria_label(SharedString::from(sentence.clone()))
            .flex()
            .min_w_0()
            .flex_wrap()
            .items_center()
            .gap(px(4.))
            .px(px(2.))
            .text_color(muted)
            .child(icon(IconName::Record, 14., muted));
        for chip in chips {
            row = row.child(Badge::new(chip.facts.join(" · ")).variant(if chip.differs {
                BadgeVariant::Warning
            } else {
                BadgeVariant::Outline
            }));
        }
        Some(row.tooltip(tooltip(sentence)).into_any_element())
    }
}

/// `show-stage-output-profile`: the chips' ui-driver id.
pub(super) const OUTPUT_PROFILE_ID: &str = "show-stage-output-profile";

/// The `screens.active.changed` payload: a takeover, or `null` when it ends.
fn on_air(payload: &Value) -> bool {
    !payload.is_null()
}

/// The takeover's picture from the payload (`imagePath`); `None` once it ends.
fn takeover_image(payload: &Value) -> Option<PathBuf> {
    if !on_air(payload) {
        return None;
    }
    payload
        .get("imagePath")
        .and_then(Value::as_str)
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
}

/// The takeover's picture on disk. The backend names it as Electron's
/// renderer reads it, `videorc-asset://screen/<file>` (never the absolute
/// path, `redact_managed_screen_paths`); the file lives in the backend's
/// managed `Screens` folder (its `screen_assets_dir`, beside its database:
/// `~/.videorc/Screens` on Linux, never the app's data folder). Only a bare
/// file name is taken.
fn takeover_file(image_path: &str, screens_dir: &std::path::Path) -> Option<PathBuf> {
    const SCREEN_ASSET: &str = "videorc-asset://screen/";
    if let Some(name) = image_path.strip_prefix(SCREEN_ASSET) {
        let bare = !name.is_empty()
            && name.len() <= 255
            && !name.starts_with('.')
            && !name.contains(['/', '\\', '\0', '?', '#'])
            && !name.contains("..");
        return bare.then(|| screens_dir.join(name));
    }
    let path = PathBuf::from(image_path);
    path.is_absolute().then_some(path)
}

/// The takeover picture's accessible name.
const TAKEOVER_ON_PROGRAM: &str = "Takeover on the program";

#[cfg(test)]
mod tests {
    use super::*;
    use videorc_app_core::studio::room_presentation::presentation_topics;

    const SHOWN: ProgramMonitorView = ProgramMonitorView::Stage(StageMonitorState::Shown);

    #[test]
    fn the_muted_badge_shows_only_over_a_drawn_managed_stage_with_a_takeover_on_air() {
        assert!(takeover_mutes_program(SHOWN, true));
        assert!(!takeover_mutes_program(SHOWN, false));
        // Waiting or empty: there is no program picture to cover yet.
        assert!(!takeover_mutes_program(
            ProgramMonitorView::Stage(StageMonitorState::Waiting),
            true
        ));
        assert!(!takeover_mutes_program(
            ProgramMonitorView::Stage(StageMonitorState::Empty),
            true
        ));
        // A node show's return already carries the takeover.
        assert!(!takeover_mutes_program(ProgramMonitorView::Return, true));
    }

    #[test]
    fn a_node_shows_return_draws_no_lines_or_chips() {
        assert!(!program_reports(ProgramMonitorView::Return));
        assert!(program_reports(ProgramMonitorView::Stage(
            StageMonitorState::Empty
        )));
        assert!(program_reports(SHOWN));
    }

    #[test]
    fn the_chips_are_named_by_their_summary_and_where_they_go() {
        assert_eq!(
            opt_ins_label(&RoomPresentation::default()),
            "Avatar off · Graphics off. Open Guests"
        );
        let (_, presentation) = presentation_topics(&serde_json::json!({
            "showId": "sh_1",
            "graphics": { "enabled": true, "state": "applied", "reason": null, "revision": 1, "observed": {} },
            // On here, off by its own switch: the chip says off.
            "avatar": { "enabled": true, "state": "off", "reason": null, "revision": 1, "observed": {} }
        }))
        .expect("topics");
        assert_eq!(
            opt_ins_label(&presentation),
            "Avatar off · Graphics on. Open Guests"
        );
    }

    #[test]
    fn a_takeover_payload_is_on_air_until_null() {
        assert!(on_air(&serde_json::json!({ "id": "t1" })));
        assert!(!on_air(&Value::Null));
    }

    #[test]
    fn the_takeover_file_is_the_managed_screens_file_by_its_bare_name() {
        // The backend's Screens folder as it gave it (Linux: ~/.videorc).
        let data = std::path::Path::new("/home/streamer/.videorc/Screens");
        assert_eq!(
            takeover_file("videorc-asset://screen/239f.png", data),
            Some(PathBuf::from("/home/streamer/.videorc/Screens/239f.png"))
        );
        assert_eq!(takeover_file("videorc-asset://screen/../x.png", data), None);
        assert_eq!(takeover_file("videorc-asset://screen/a/b.png", data), None);
        assert_eq!(takeover_file("videorc-asset://screen/", data), None);
        // An absolute path in this platform's form: Windows needs a drive.
        let absolute = if cfg!(windows) {
            r"C:\abs\brb.png"
        } else {
            "/abs/brb.png"
        };
        assert_eq!(takeover_file(absolute, data), Some(PathBuf::from(absolute)));
        assert_eq!(takeover_file("relative.png", data), None);
    }

    #[test]
    fn the_takeover_picture_is_its_image_path() {
        assert_eq!(
            takeover_image(&serde_json::json!({ "id": "t1", "imagePath": "/s/brb.png" })),
            Some(PathBuf::from("/s/brb.png"))
        );
        assert_eq!(
            takeover_image(&serde_json::json!({ "id": "t1", "imagePath": "" })),
            None
        );
        assert_eq!(takeover_image(&Value::Null), None);
    }
}
