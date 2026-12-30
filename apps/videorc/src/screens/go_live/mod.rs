//! Go Live dialog (plan 260 Phase 3, L4): `videorc_app_core::livestream::golive`
//! + `studio::go_live`, drawn with `videorc-kit`. Words from
//!   `livestream::go_live_copy` and Electron's Cancel / Ready.

use std::sync::Arc;

use gpui::{
    Context, Entity, FocusHandle, Focusable, KeyDownEvent, ScrollHandle, SharedString, Window, div,
    prelude::*, px,
};
use gpui_base::actions::Confirm;
use gpui_base::input::InputEvent;
use videorc_app_core::livestream::accounts::{destination_label, platform_label};
use videorc_app_core::livestream::copy as dest_copy;
use videorc_app_core::livestream::details::Privacy;
use videorc_app_core::livestream::go_live_copy as copy;
use videorc_app_core::livestream::go_live_output::{self, OutputAlert};
use videorc_app_core::livestream::go_live_privacy::{self, ConfirmCopy};
use videorc_app_core::livestream::golive::{
    self, Advice, CaptionsStatus, DialogView, PrimaryPress, RowAction, RowFix, SignInFix,
};
use videorc_app_core::livestream::lifecycle::streaming_without_targets;
use videorc_app_core::livestream::start_notices::{self, StartNotice};
use videorc_app_core::livestream::targets::{self, Target};
use videorc_app_core::livestream::x_categories::{
    self as x, X_CATEGORIES_FAILED, X_CATEGORIES_LOADING, X_CATEGORIES_RETRY,
    X_CATEGORY_ACCESSIBLE_LABEL, X_NO_CATEGORY_LABEL, XLiveCategoriesStatus, XLiveCategory,
};
use videorc_app_core::shortcuts::shortcut_accelerator;
use videorc_app_core::studio::go_live::{GoLiveState, go_live_captions_readiness};
use videorc_app_core::studio::srt_input::{self, GoOnPath, NoSignalAsk};
use videorc_app_core::{BackendClient, Studio};
use videorc_kit::StatusBadge;
use videorc_kit::alert::{Alert, AlertVariant};
use videorc_kit::badge::{Badge, BadgeVariant};
use videorc_kit::button::{Button, ButtonSize, ButtonVariant};
use videorc_kit::dialog::{Dialog, DialogHandle, DialogSize};
use videorc_kit::icon::IconName;
use videorc_kit::input::InputState;
use videorc_kit::kebab_menu::{KebabMenu, KebabMenuItem};
use videorc_kit::label::{Label, static_text, static_text_with_id};
use videorc_kit::list_row::{GroupedList, ListRow};
use videorc_kit::section_label::SectionLabel;
use videorc_kit::select::Select;
use videorc_kit::shortcut_keys::ShortcutKeys;
use videorc_kit::status_dot::StatusTone;
use videorc_kit::textarea::TextareaState;
use videorc_kit::theme::{self, TypeScale, hsla};
use videorc_kit::tokens::text;

use crate::screens::dialogs::after_open_change;

pub type AppStudio = Studio<BackendClient>;

const CANCEL: &str = "Cancel";
const READY: &str = "Ready";

/// What closing the sheet does (Escape, the backdrop, its ×).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Dismissal {
    /// Go Live is preparing or starting: the close is ignored.
    KeepOpen,
    /// Same as Cancel.
    Cancel,
}

/// Electron's `onOpenChange(false)` while `pending` ignores the close.
fn dismissal(pending: bool) -> Dismissal {
    if pending {
        Dismissal::KeepOpen
    } else {
        Dismissal::Cancel
    }
}

pub struct GoLiveDialog {
    studio: Arc<AppStudio>,
    runtime: tokio::runtime::Handle,
    dialog: DialogHandle,
    /// The kit handle was open for this Go Live (so Escape can cancel).
    was_open: bool,
    /// Escape/backdrop/X closed the kit sheet; wait for `cancel_go_live`
    /// before opening again (async cancel leaves `state.open` true briefly).
    dismissing: bool,
    state: GoLiveState,
    view: DialogView,
    gate_blocked: bool,
    confirm_label: String,
    through_cloud: bool,
    excluded: Vec<Target>,
    has_scheduled: bool,
    has_instant: bool,
    title_issue: Option<String>,
    /// The streamer left the title or pressed Go live this opening, so an
    /// empty title says so (audit U3).
    title_touched: bool,
    /// Only the empty title holds the start: the primary stays pressable.
    waits_on_title: bool,
    /// Why the primary can't be pressed.
    blocked_reason: &'static str,
    description_issue: Option<String>,
    entitlement: Option<String>,
    /// View Premium's page, only when the lock's reason sells Premium.
    entitlement_upgrade: Option<&'static str>,
    captions: CaptionsStatus,
    /// Stream details' title and description, editing the Studio's draft.
    inputs: Option<(Entity<InputState>, Entity<TextareaState>)>,
    /// The fields took the draft's words for this opening.
    seeded: bool,
    /// The instant YouTube destination's privacy, when one goes live.
    instant_youtube: Option<Privacy>,
    /// Whether an instant (unscheduled) X destination goes live (`P1562`).
    instant_x: bool,
    x_category_id: Option<String>,
    x_category_name: Option<String>,
    x_live_categories: Vec<XLiveCategory>,
    x_live_categories_status: XLiveCategoriesStatus,
    /// `nonPublicPrivacyLine` per destination row (instant YouTube only).
    privacy_lines: Vec<(String, String)>,
    title_counter: String,
    /// "Streaming both orientations" and "Publish in Live Producer", and
    /// whether the vertical leg can run here, for what this Go Live sends.
    advice: Advice,
    /// `GoLiveOutputAdvice` (P833): what this computer's measurement says
    /// about the stream as it will go out.
    output_alert: Option<OutputAlert>,
    /// "Overlays this time" (P834): the switch pairs this session can't
    /// honour.
    overlay_notices: Vec<StartNotice>,
    /// "Go live unlisted?": its words while a YouTube destination this Go
    /// Live sends isn't Public (P840).
    privacy_step: Option<ConfirmCopy>,
    /// The privacy step, nested over the dialog (layer 1), so Escape and its
    /// safe answer come back to Go Live.
    privacy_dialog: DialogHandle,
    /// Plan 255 D15: the SRT Camera's "Go live anyway?", and what it was
    /// answered for while the dialog is open.
    srt_ask: NoSignalAsk,
    /// The ask, nested over the dialog as the privacy step is.
    srt_dialog: DialogHandle,
    /// A refused sender's detail line, under the ask.
    srt_detail: Option<String>,
    /// The dialog's own focus when there is no title to take it (no
    /// destination on, a partial setup): its keys work before any click.
    body_focus: FocusHandle,
    /// The dialog's body, which follows the description's caret.
    body_scroll: ScrollHandle,
}

impl GoLiveDialog {
    pub fn new(
        studio: Arc<AppStudio>,
        runtime: tokio::runtime::Handle,
        cx: &mut Context<Self>,
    ) -> Self {
        // Before the first look ([`Studio::watch`] says why).
        let mut go_live_rx = studio.go_live();
        let mut details_rx = studio.details();
        let mut platforms_rx = studio.platforms();
        let mut studio_rx = studio.watch();
        cx.spawn(async move |this, cx| {
            loop {
                tokio::select! {
                    changed = go_live_rx.changed() => if changed.is_err() { break },
                    changed = details_rx.changed() => if changed.is_err() { break },
                    changed = platforms_rx.changed() => if changed.is_err() { break },
                    changed = studio_rx.changed() => if changed.is_err() { break },
                }
                let _ = this.update(cx, |panel, cx| {
                    panel.rebuild(cx);
                });
            }
        })
        .detach();
        let mut panel = Self {
            studio,
            runtime,
            dialog: DialogHandle::new(false),
            was_open: false,
            dismissing: false,
            state: GoLiveState::default(),
            view: DialogView::default(),
            gate_blocked: true,
            confirm_label: copy::GO_LIVE.to_string(),
            through_cloud: false,
            excluded: Vec::new(),
            has_scheduled: false,
            has_instant: false,
            title_issue: None,
            title_touched: false,
            waits_on_title: false,
            blocked_reason: copy::GO_LIVE_BLOCKED_REASON,
            description_issue: None,
            entitlement: None,
            entitlement_upgrade: None,
            captions: CaptionsStatus::Hidden,
            inputs: None,
            seeded: false,
            instant_youtube: None,
            instant_x: false,
            x_category_id: None,
            x_category_name: None,
            x_live_categories: Vec::new(),
            x_live_categories_status: XLiveCategoriesStatus::Idle,
            privacy_lines: Vec::new(),
            title_counter: String::new(),
            advice: Advice::default(),
            output_alert: None,
            overlay_notices: Vec::new(),
            privacy_step: None,
            privacy_dialog: DialogHandle::new(false),
            srt_ask: NoSignalAsk::default(),
            srt_dialog: DialogHandle::new(false),
            srt_detail: None,
            body_focus: cx.focus_handle(),
            body_scroll: ScrollHandle::new(),
        };
        panel.rebuild(cx);
        panel
    }

    /// The confirmation is up. Linux's docked Preview hides under it (its
    /// child sits above the window's drawing), and the dialog opens from
    /// render, so focus, which tells the Preview about other dialogs, isn't
    /// inside it yet.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub fn is_showing(&self) -> bool {
        self.state.open
    }

    /// Opens the confirmation as the Studio's Go Live button does (the
    /// smokes' `open-tab {dialog: "go-live"}`, the screen gallery).
    pub fn open(&self) {
        let studio = self.studio.clone();
        self.runtime
            .spawn(async move { studio.open_go_live().await });
    }

    fn rebuild(&mut self, cx: &mut Context<Self>) {
        let state = self.studio.go_live_now();
        let snapshot = self.studio.snapshot();
        let details = self.studio.details_now();
        let platforms = self.studio.platforms_now();
        let capture = &snapshot.settings.capture_doc;
        let all_targets = targets::targets(capture);
        let excluded: Vec<Target> = all_targets
            .iter()
            .filter(|t| state.excluded.iter().any(|id| id == &t.id))
            .cloned()
            .collect();
        let sent: Vec<Target> = all_targets
            .into_iter()
            .filter(|t| t.enabled && !state.excluded.iter().any(|id| id == &t.id))
            .collect();
        let through_cloud = capture
            .get("streaming")
            .and_then(|s| s.get("throughVideorcCloud"))
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        // The captions as the agent's `go_live` judges them too: the
        // preflight's capabilities and "Go live without captions", which the
        // Studio keeps for the start and the session it begins.
        let readiness = go_live_captions_readiness(
            capture,
            snapshot.captions_suppressed_for_session,
            state.ai_capabilities.as_ref(),
        );
        let captions = golive::captions_status(&readiness);
        // The livestream this Go Live sends: the saved destinations minus the
        // ones left out of it (B-8), so the advice never names a left-out
        // vertical or Instagram destination.
        let mut sent_capture = capture.clone();
        sent_capture["streaming"] =
            streaming_without_targets(&capture["streaming"], &state.excluded);
        let advice = golive::advice(&sent_capture, state.output_check.as_ref());
        // The plan's lock over the saved destinations (P828).
        let lock = golive::entitlement_lock(snapshot.entitlements.as_ref(), &capture["streaming"]);
        let entitlement_upgrade = lock.as_ref().and_then(|lock| lock.upgrade_url);
        let gate = golive::confirm_gate(
            state.preflight.as_ref(),
            details.draft.as_ref(),
            &sent,
            readiness.blocks_start,
            lock.map(|lock| lock.reason),
            advice.vertical_leg_unsupported,
        );
        let privacy_step = go_live_privacy::confirm_step(&gate.non_public_youtube);
        // What the output check and this computer's measurement say about the
        // stream as configured, before anything starts (P833), and every
        // overlay switch pair this session can't honour (P834). The
        // auxiliary leg is the topology's: the vertical leg when both
        // orientations stream, a proven stream leg, else one shared encode.
        let record_enabled = snapshot.settings.capture.record_enabled;
        let simulcast = videorc_app_core::studio::capture_config::simulcast_armed(&sent_capture);
        // The step-down and the shared encode are what the settled session
        // takes (`session_output`), so the dialog says what the start does.
        let session = state.session_output.as_ref();
        let output_alert = go_live_output::go_live_alert(
            go_live_output::go_live_advice(
                state.output_check.as_ref(),
                simulcast,
                &sent_capture["streaming"],
                snapshot.performance.state.as_ref(),
            )
            .as_ref(),
            session.and_then(|output| output.stepped_down.as_ref()),
            session.and_then(|output| output.shared_fallback.as_ref()),
            record_enabled,
        );
        let overlay_notices = start_notices::start_notices(
            start_notices::go_live_shape(record_enabled, simulcast, state.output_check.as_ref()),
            state.overlay_layout.as_ref(),
            &state.banners,
        );
        let confirm_label = if state.pending {
            golive::pending_label(state.phase.as_ref(), through_cloud)
        } else if let Some(partial) = &state.partial {
            copy::go_live_on_ready_label(&partial.ready_labels)
        } else {
            // Only the ready destinations, as the "N of M ready" chip counts.
            golive::ready_confirm_label(&gate.view)
        };
        let blocked_reason = golive::blocked_reason(&gate.view, !excluded.is_empty());
        // What YouTube gets: its customised override, else the draft's
        // privacy (`effectiveInstantYouTubePrivacy`), while an instant
        // YouTube destination goes live.
        let instant_youtube = sent
            .iter()
            .any(|t| {
                t.platform == "youtube" && t.scheduled_event_id.as_deref().is_none_or(str::is_empty)
            })
            .then(|| go_live_privacy::effective_instant_youtube_privacy(details.draft.as_ref()));
        let instant_x = sent.iter().any(|t| {
            t.platform == "x" && t.scheduled_event_id.as_deref().is_none_or(str::is_empty)
        });
        let x_target = details
            .draft
            .as_ref()
            .and_then(|d| d.target_overrides.iter().find(|t| t.platform == "x"));
        let x_category_id = x_target.and_then(|t| t.x_category_id.clone());
        let x_category_name = x_target.and_then(|t| t.x_category_name.clone());
        let x_live_categories = platforms.x_live_categories.clone();
        let x_live_categories_status = platforms.x_live_categories_status;
        let sent_refs: Vec<&Target> = sent.iter().collect();
        let privacy_lines: Vec<(String, String)> = go_live_privacy::non_public_youtube(
            &sent_refs,
            state
                .preflight
                .as_ref()
                .map(|p| p.destinations.as_slice())
                .unwrap_or_default(),
            details.draft.as_ref(),
        )
        .into_iter()
        .filter(|row| !row.scheduled)
        .map(|row| {
            (
                row.target_id,
                go_live_privacy::non_public_privacy_line(row.privacy),
            )
        })
        .collect();
        let title_counter = videorc_app_core::livestream::details::title_counter(
            &details
                .draft
                .as_ref()
                .map(|d| d.title.clone())
                .unwrap_or_default(),
        );
        let srt_detail =
            srt_input::ask_detail(snapshot.srt_input.state.as_ref()).map(str::to_string);
        // Nothing left to ask while the ask was up (the signal came back, or
        // the camera no longer streams): back to the dialog without going
        // live; the next Go live goes straight through.
        let srt_path = self.srt_ask.path;
        if let Some(path) = srt_path {
            self.srt_ask
                .follow(self.studio.go_live_srt_ask(path).as_ref());
        }
        let changed = self.state != state
            || self.srt_detail != srt_detail
            || self.srt_ask.path != srt_path
            || self.instant_youtube != instant_youtube
            || self.instant_x != instant_x
            || self.x_category_id != x_category_id
            || self.x_category_name != x_category_name
            || self.x_live_categories != x_live_categories
            || self.x_live_categories_status != x_live_categories_status
            || self.privacy_lines != privacy_lines
            || self.title_counter != title_counter
            || self.view != gate.view
            || self.gate_blocked != gate.blocked
            || self.confirm_label != confirm_label
            || self.through_cloud != through_cloud
            || self.excluded != excluded
            || self.has_scheduled != gate.has_scheduled
            || self.has_instant != gate.has_instant
            || self.title_issue != gate.title_issue
            || self.waits_on_title != gate.waits_on_title
            || self.blocked_reason != blocked_reason
            || self.description_issue != gate.description_issue
            || self.entitlement != gate.entitlement
            || self.entitlement_upgrade != entitlement_upgrade
            || self.captions != captions
            || self.advice != advice
            || self.privacy_step != privacy_step
            || self.output_alert != output_alert
            || self.overlay_notices != overlay_notices;
        self.state = state;
        self.srt_detail = srt_detail;
        self.advice = advice;
        self.output_alert = output_alert;
        self.overlay_notices = overlay_notices;
        self.privacy_step = privacy_step;
        self.view = gate.view;
        self.gate_blocked = gate.blocked;
        self.confirm_label = confirm_label;
        self.through_cloud = through_cloud;
        self.excluded = excluded;
        self.has_scheduled = gate.has_scheduled;
        self.has_instant = gate.has_instant;
        self.title_issue = gate.title_issue;
        self.waits_on_title = gate.waits_on_title;
        self.blocked_reason = blocked_reason;
        self.description_issue = gate.description_issue;
        self.entitlement = gate.entitlement;
        self.entitlement_upgrade = entitlement_upgrade;
        self.captions = captions;
        self.instant_youtube = instant_youtube;
        self.instant_x = instant_x;
        self.x_category_id = x_category_id;
        self.x_category_name = x_category_name;
        self.x_live_categories = x_live_categories;
        self.x_live_categories_status = x_live_categories_status;
        self.privacy_lines = privacy_lines;
        self.title_counter = title_counter;
        if !self.state.open {
            self.seeded = false;
            self.title_touched = false;
        }
        if changed {
            cx.notify();
        }
    }

    /// The title and description fields, editing the Studio's draft as
    /// Destinations' Stream details does.
    fn ensure_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.inputs.is_some() {
            return;
        }
        let title = cx.new(|cx| InputState::new(window, cx).placeholder(dest_copy::UNTITLED));
        let description =
            cx.new(|cx| TextareaState::new(window, cx).placeholder(dest_copy::OPTIONAL));
        cx.subscribe(&title, |this, state, event: &InputEvent, cx| match event {
            InputEvent::Change => {
                let value = state.read(cx).value().to_string();
                this.studio
                    .patch_metadata_draft(|draft| draft.title = value);
                cx.notify();
            }
            // Leaving the title shows its error (audit U3).
            InputEvent::Blur if this.seeded && !this.title_touched => {
                this.title_touched = true;
                cx.notify();
            }
            _ => {}
        })
        .detach();
        cx.subscribe(&description, |this, state, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                let value = state.read(cx).value().to_string();
                this.studio
                    .patch_metadata_draft(|draft| draft.description = value);
                cx.notify();
            }
        })
        .detach();
        self.inputs = Some((title, description));
    }

    /// Each opening starts from the draft's words.
    fn seed_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.seeded || !self.state.open {
            return;
        }
        let Some((title, description)) = self.inputs.clone() else {
            return;
        };
        let details = self.studio.details_now();
        let Some(draft) = details.draft.as_ref() else {
            return;
        };
        title.update(cx, |input, cx| {
            input.set_value(draft.title.clone(), window, cx)
        });
        description.update(cx, |input, cx| {
            input.set_value(draft.description.clone(), window, cx)
        });
        self.body_scroll.set_offset(gpui::point(px(0.), px(0.)));
        // Electron's dialog opens with the title focused (`titleRef`, its
        // initial focus). An empty title says so only after a blur or a
        // press (audit U3).
        let focus = title.read(cx).focus_handle(cx);
        cx.on_next_frame(window, move |_, window, cx| focus.focus(window, cx));
        // A blur from the last closing never carries into this opening.
        self.title_touched = false;
        self.seeded = true;
    }

    /// `instantYouTubePrivacyPatch`: a customised YouTube override takes it,
    /// else the draft's default.
    fn set_instant_privacy(&self, privacy: Privacy) {
        self.studio.patch_metadata_draft(|draft| {
            let mut customised = false;
            for target in draft
                .target_overrides
                .iter_mut()
                .filter(|target| target.platform == "youtube" && target.customize)
            {
                target.privacy = privacy;
                customised = true;
            }
            if !customised {
                draft.default_privacy = privacy;
            }
        });
    }

    fn set_x_category(&self, value: String, items: Vec<x::XCategoryItem>) {
        self.studio.patch_target_metadata_draft("x", |draft| {
            x::apply_x_category(draft, &value, &items);
        });
    }

    /// `XCategoryField` inside Go Live's Stream details when an instant X
    /// destination is going live (`P1562`).
    fn x_category_field(
        &self,
        t: &videorc_kit::tokens::Theme,
        disabled: bool,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let id = "go-live-x-category";
        let status = self.x_live_categories_status;
        let pick = x::x_category_pick(
            &self.x_live_categories,
            status,
            self.x_category_id.as_deref(),
            self.x_category_name.as_deref(),
        );
        let select_disabled = disabled || pick.unavailable;
        let loading_empty =
            status == XLiveCategoriesStatus::Loading && self.x_category_id.is_none();
        let mut select = Select::new(id)
            .accessibility_label(X_CATEGORY_ACCESSIBLE_LABEL)
            .full_width(true)
            .disabled(select_disabled)
            .placeholder(if status == XLiveCategoriesStatus::Loading {
                X_CATEGORIES_LOADING
            } else {
                X_NO_CATEGORY_LABEL
            })
            .value((!loading_empty).then(|| SharedString::from(pick.value.clone())));
        for item in &pick.items {
            select = select.option(item.value.clone(), item.label.clone());
        }
        let items = pick.items.clone();
        let entity = cx.entity();
        let select = select.on_change(move |value, _, cx| {
            let value = value.to_string();
            let items = items.clone();
            entity.update(cx, |this, cx| {
                this.set_x_category(value, items);
                this.rebuild(cx);
            });
        });

        let mut field = div()
            .id(SharedString::from(format!("{id}-field")))
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(Label::new(x::X_CATEGORY_LABEL).disabled(select_disabled))
            .child(select);
        if let Some(note) = pick.note {
            let failed = note == X_CATEGORIES_FAILED;
            let mut line = div()
                .flex()
                .flex_wrap()
                .items_baseline()
                .gap(px(4.))
                .type_scale(text::META)
                .text_color(hsla(t.muted_foreground))
                .child(static_text_with_id(
                    SharedString::from(format!("{id}-note")),
                    note,
                ));
            if failed {
                let studio = self.studio.clone();
                let runtime = self.runtime.clone();
                line = line.child(
                    Button::new(SharedString::from(format!("{id}-retry")))
                        .label(X_CATEGORIES_RETRY)
                        .variant(ButtonVariant::Outline)
                        .size(ButtonSize::Xs)
                        .disabled(disabled)
                        .on_click(move |_, _, _| {
                            let studio = studio.clone();
                            runtime.spawn(async move {
                                studio.load_x_live_categories(true).await;
                            });
                        }),
                );
            }
            field = field.child(line);
        }
        field
    }

    fn sync_handle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // The privacy step stands only while Go Live is open, asks, and the
        // primary would take a click (`privacyConfirmOpen && canConfirm`).
        if self.privacy_dialog.is_open()
            && (!self.state.open || self.privacy_step.is_none() || !self.can_confirm())
        {
            self.privacy_dialog.close(window, cx);
        }
        // The SRT Camera's ask likewise, and a closed dialog forgets it.
        if !self.state.open || !self.can_confirm() {
            self.srt_ask.path = None;
        }
        if !self.state.open {
            self.srt_ask = NoSignalAsk::default();
        }
        if self.srt_dialog.is_open() && self.srt_ask.path.is_none() {
            self.srt_dialog.close(window, cx);
        }
        if self.state.open {
            if self.dismissing {
                // Kit already closed; studio cancel is in flight.
                return;
            }
            if !self.dialog.is_open() {
                if self.was_open {
                    // Escape / backdrop / X — same as Cancel (Electron
                    // `onOpenChange` → `cancelGoLiveConfirmation`).
                    if self.state.pending {
                        // Keep the sheet while Go Live is starting.
                        self.dialog.open(window, cx);
                        self.was_open = true;
                    } else {
                        self.dismissing = true;
                        self.cancel(cx);
                    }
                } else {
                    self.dialog.open(window, cx);
                    self.was_open = true;
                    self.focus_on_open(window, cx);
                }
            } else {
                self.was_open = true;
            }
        } else {
            if self.dialog.is_open() {
                self.dialog.close(window, cx);
            }
            self.was_open = false;
            self.dismissing = false;
        }
    }

    /// Electron's first focus (B-14): the title, else the dialog itself, so
    /// Escape cancels and ⌘↵ goes live before any click. The kit dialog
    /// opens from render, before its own focus handler is registered, so
    /// nothing else moves focus in; this waits a frame for the fields.
    fn focus_on_open(&self, window: &mut Window, cx: &mut Context<Self>) {
        cx.on_next_frame(window, |this, window, cx| {
            let title = this
                .has_instant
                .then(|| {
                    this.inputs
                        .as_ref()
                        .map(|(title, _)| title.read(cx).focus_handle(cx))
                })
                .flatten();
            match title {
                Some(title) => title.focus(window, cx),
                None => this.body_focus.focus(window, cx),
            }
        });
    }

    /// The primary's click and ⌘↵ (Electron's `confirm` and `onKeyDown`),
    /// wherever focus is in the dialog, only when the button would take a
    /// click. A YouTube destination going live Unlisted or Private asks once
    /// more first (P840); while that step is up, its keys are its own.
    fn press_primary(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match golive::primary_press(
            self.can_confirm(),
            self.state.partial.is_some(),
            self.privacy_step.is_some(),
            self.privacy_dialog.is_open() || self.srt_dialog.is_open(),
            self.waits_on_title && !self.state.pending,
        ) {
            PrimaryPress::Nothing => {}
            PrimaryPress::ShowTitleIssue => {
                self.title_touched = true;
                if let Some((title, _)) = &self.inputs {
                    title.read(cx).focus_handle(cx).focus(window, cx);
                }
                cx.notify();
            }
            PrimaryPress::AskPrivacy => {
                self.privacy_dialog.open(window, cx);
                cx.notify();
            }
            PrimaryPress::ContinuePartial => self.go_on(GoOnPath::Partial, window, cx),
            PrimaryPress::GoLive => self.go_on(GoOnPath::Confirm, window, cx),
        }
    }

    /// `goOn` (plan 255 D15): the one place the dialog goes on, after every
    /// other step. The SRT Camera's ask wraps it while what this path
    /// streams shows the camera without a signal, unless "Go live anyway"
    /// was said for these same facts while the dialog is open.
    fn go_on(&mut self, path: GoOnPath, window: &mut Window, cx: &mut Context<Self>) {
        let facts = self.studio.go_live_srt_ask(path);
        match self.srt_ask.go_on(path, facts) {
            Some(go_live_anyway) => self.confirm(path, go_live_anyway),
            None => self.srt_dialog.open(window, cx),
        }
        cx.notify();
    }

    /// "Go live anyway", for the facts as they are now.
    fn go_live_anyway(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = self.srt_ask.path else {
            return;
        };
        if let Some((path, go_live_anyway)) = self
            .srt_ask
            .go_live_anyway(self.studio.go_live_srt_ask(path))
        {
            self.confirm(path, go_live_anyway);
        }
        self.close_srt_ask(window, cx);
    }

    /// "Go back" (and Escape): back to the dialog.
    fn close_srt_ask(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.srt_ask.path = None;
        if self.srt_dialog.is_open() {
            self.srt_dialog.close(window, cx);
        }
        cx.notify();
    }

    /// The privacy step's "Change privacy" / "Go back" (and Escape): back to
    /// the dialog.
    fn close_privacy_step(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.privacy_dialog.is_open() {
            self.privacy_dialog.close(window, cx);
        }
        cx.notify();
    }

    fn can_confirm(&self) -> bool {
        let pending = self.state.pending;
        match &self.state.partial {
            Some(partial) => !pending && !partial.ready_labels.is_empty(),
            None => !pending && !self.gate_blocked,
        }
    }

    /// Cancel. A cancel the Studio ignored (Go Live started preparing
    /// meanwhile) ends the dismissal: the sheet shows again over the open
    /// dialog instead of leaving it open unseen, with Go Live and
    /// Destinations' Setup locked behind it.
    fn cancel(&self, cx: &mut Context<Self>) {
        let studio = self.studio.clone();
        let task = self
            .runtime
            .spawn(async move { studio.cancel_go_live().await });
        cx.spawn(async move |this, cx| {
            if !task.await.unwrap_or(false) {
                let _ = this.update(cx, |this, cx| {
                    this.dismissing = false;
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// The sheet closed by Escape, the backdrop or its ×
    /// (`onOpenChange(false)`). While Go Live prepares or starts, the close
    /// is ignored and the sheet stays up, as in Electron; otherwise it is
    /// Cancel. The Studio's state is read now: the dialog's copy may lag a
    /// press that just started.
    fn dismissed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match dismissal(self.studio.go_live_now().pending) {
            Dismissal::KeepOpen => {
                if !self.dialog.is_open() {
                    self.dialog.open(window, cx);
                }
                self.was_open = true;
            }
            Dismissal::Cancel => {
                self.dismissing = true;
                self.cancel(cx);
            }
        }
        cx.notify();
    }

    fn confirm(&self, path: GoOnPath, go_live_anyway: bool) {
        let studio = self.studio.clone();
        self.runtime.spawn(async move {
            match path {
                GoOnPath::Partial => studio.continue_go_live_partial(go_live_anyway).await,
                GoOnPath::Confirm => studio.confirm_go_live(go_live_anyway).await,
            }
        });
    }

    fn resolve(&self, target_id: String, resolution: &'static str) {
        let studio = self.studio.clone();
        self.runtime.spawn(async move {
            studio.resolve_go_live_blocker(&target_id, resolution).await;
        });
    }

    fn recheck(&self) {
        let studio = self.studio.clone();
        self.runtime.spawn(async move {
            studio.recheck_go_live().await;
        });
    }

    /// "Connect/Reconnect {platform}…" (`onReconnect`): the platform signs
    /// in again in the browser (`connectPlatformAccount` with its connect
    /// options; a toast keeps the link), and the row offers Check again.
    fn reconnect(&self, target_id: &str, platform: &str, cx: &mut Context<Self>) {
        let scopes = videorc_app_core::accounts::connect_scopes(platform);
        crate::app::accounts::connect_provider(cx, platform, scopes, false, |_, _| {});
        self.studio.note_go_live_reconnect(target_id);
    }

    /// One row per destination (audit U22): icon, name, the account it
    /// signs in with, one state word, its one fix and the rest in ⋯; what
    /// the platform said (and a scheduled event or a non-public privacy)
    /// on a quiet line under it. Problems lead.
    fn destination_rows(
        &self,
        t: &videorc_kit::tokens::Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let pending = self.state.pending;
        let entity = cx.entity();
        let mut rows: Vec<_> = self
            .view
            .destinations
            .iter()
            .map(|row| {
                let reconnected = self
                    .state
                    .reconnected
                    .iter()
                    .any(|r| r == &row.destination.target_id);
                (row, golive::row_state(row, reconnected))
            })
            .collect();
        rows.sort_by_key(|(_, state)| state.rank);

        let meta_line = |id: String, line: String| {
            div()
                .type_scale(text::META)
                .text_color(hsla(t.muted_foreground))
                .child(static_text_with_id(SharedString::from(id), line))
        };

        let mut list = GroupedList::new();
        for (row, state) in rows {
            let dest = &row.destination;
            let id = dest.target_id.clone();
            let label = destination_label(&dest.label);

            let mut lines: Vec<gpui::Div> = Vec::new();
            if let Some(detail) = state.detail.clone() {
                lines.push(meta_line(format!("go-live-problem-{id}"), detail));
            }
            if let Some(scheduled) = &dest.scheduled {
                let title = scheduled
                    .get("title")
                    .and_then(|v| v.as_str())
                    .unwrap_or_default();
                let line = if title.is_empty() {
                    copy::SCHEDULED_EVENT.to_string()
                } else {
                    copy::scheduled_title(title)
                };
                lines.push(meta_line(format!("go-live-scheduled-{id}"), line));
            }
            // A scheduled row already names its event's privacy above.
            if let Some((_, line)) = self.privacy_lines.iter().find(|(target, _)| target == &id) {
                lines.push(meta_line(format!("go-live-privacy-{id}"), line.clone()));
            }

            let fix = state.fix.as_ref().map(|fix| match fix {
                RowFix::SignIn(SignInFix::CheckAgain) => {
                    Button::new(format!("go-live-recheck-{id}"))
                        .label(dest_copy::CHECK_AGAIN)
                        .on_click({
                            let entity = entity.clone();
                            move |_, _, cx| entity.update(cx, |this, _| this.recheck())
                        })
                }
                RowFix::SignIn(SignInFix::Connect(label)) => {
                    Button::new(format!("go-live-reconnect-{id}"))
                        .label(label.clone())
                        .on_click({
                            let entity = entity.clone();
                            let id = id.clone();
                            let platform = dest.platform.clone();
                            move |_, _, cx| {
                                entity.update(cx, |this, cx| this.reconnect(&id, &platform, cx))
                            }
                        })
                }
                RowFix::VideorcSignIn => Button::new(format!("go-live-sign-in-{id}"))
                    .label(copy::SIGN_IN_TO_VIDEORC)
                    .on_click(|_, _, cx| crate::app::accounts::sign_in(cx)),
                RowFix::LeaveOut => Button::new(format!("go-live-exclude-{id}"))
                    .label(golive::without_label(&dest.label))
                    .on_click({
                        let entity = entity.clone();
                        let id = id.clone();
                        move |_, _, cx| {
                            entity.update(cx, |this, _| this.resolve(id.clone(), "exclude"))
                        }
                    }),
            });

            let more: Vec<KebabMenuItem> = state
                .more
                .iter()
                .map(|action| {
                    let entity = entity.clone();
                    let target = id.clone();
                    match action {
                        RowAction::UseStreamKey => KebabMenuItem::new(
                            format!("go-live-manual-{id}"),
                            dest_copy::USE_STREAM_KEY,
                            move |_, cx| {
                                entity.update(cx, |this, _| {
                                    this.resolve(target.clone(), "manual-rtmp")
                                })
                            },
                        ),
                        RowAction::LeaveOut => KebabMenuItem::new(
                            format!("go-live-exclude-{id}"),
                            golive::without_label(&dest.label),
                            move |_, cx| {
                                entity.update(cx, |this, _| this.resolve(target.clone(), "exclude"))
                            },
                        ),
                    }
                })
                .collect();

            let mut list_row = ListRow::new(format!("go-live-dest-{id}"), label.clone())
                .icon(crate::screens::platform_glyph(&dest.platform))
                .min_height(40.)
                .child(
                    StatusBadge::new(state.word)
                        .id(SharedString::from(format!("go-live-state-{id}")))
                        .tone(chat_tone(state.tone)),
                );
            if let Some(account) = dest
                .account_label
                .clone()
                .filter(|account| dest.auth_mode == "oauth" && !account.is_empty())
            {
                list_row = list_row.context(account);
            }
            if let Some(fix) = fix {
                list_row = list_row.child(
                    fix.variant(ButtonVariant::Outline)
                        .size(ButtonSize::Xs)
                        .disabled(pending),
                );
            }
            if !more.is_empty() {
                list_row = list_row.child(
                    KebabMenu::new(format!("go-live-more-{id}"), more)
                        .label(copy::more_for(&label))
                        .disabled(pending),
                );
            }
            let item = div().child(list_row).when(!lines.is_empty(), |item| {
                // Under the name (`pl-13`), 12 px below.
                item.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .pl(px(52.))
                        .pr(px(12.))
                        .pb(px(10.))
                        .children(lines),
                )
            });
            list = list.item(item);
        }
        for target in &self.excluded {
            let id = target.id.clone();
            let entity = entity.clone();
            list = list.item(
                div()
                    .child(
                        ListRow::new(
                            format!("go-live-excluded-{id}"),
                            destination_label(&target.label),
                        )
                        .icon(crate::screens::platform_glyph(&target.platform))
                        .min_height(40.)
                        .child(StatusBadge::new(copy::LEFT_OUT).tone(StatusTone::Neutral))
                        .child(
                            Button::new(format!("go-live-include-{id}"))
                                .label(copy::ADD_BACK)
                                .variant(ButtonVariant::Outline)
                                .size(ButtonSize::Xs)
                                .disabled(pending)
                                .on_click(move |_, _, cx| {
                                    entity.update(cx, |this, _| this.resolve(id.clone(), "include"))
                                }),
                        ),
                    )
                    .child(div().pl(px(52.)).pr(px(12.)).pb(px(10.)).child(meta_line(
                        format!("go-live-excluded-note-{}", target.id),
                        copy::GO_LIVE_EXCLUDED_NOTE.to_string(),
                    ))),
            );
        }
        list
    }
}

/// An alert's lines, one text node each (`whitespace-pre-line` in Electron).
fn alert_lines(id: &str, lines: &[String]) -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .children(lines.iter().enumerate().map(|(index, line)| {
            static_text_with_id(
                SharedString::from(format!("{id}-line-{index}")),
                line.clone(),
            )
        }))
}

fn chat_tone(tone: &str) -> StatusTone {
    match tone {
        "good" => StatusTone::Good,
        "warn" => StatusTone::Warn,
        "error" => StatusTone::Error,
        _ => StatusTone::Neutral,
    }
}

impl Render for GoLiveDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_handle(window, cx);
        if !self.state.open && !self.dialog.is_open() {
            return div().into_any_element();
        }
        self.ensure_inputs(window, cx);
        self.seed_inputs(window, cx);
        let t = theme::current(window, cx).theme();
        let pending = self.state.pending;
        let entity = cx.entity();
        // Sections 20 px apart (`gap-5`).
        let mut body = div().flex().flex_col().gap(px(20.));

        // `LockAlert` (P828): the plan's reason; View Premium only when the
        // gate sells Premium (a destination cap locks with its reason alone).
        if let Some(entitlement) = &self.entitlement {
            let mut alert = Alert::new("go-live-entitlement")
                .variant(AlertVariant::Locked)
                .title(entitlement.clone());
            if let Some(url) = self.entitlement_upgrade {
                alert = alert.action(
                    Button::new("go-live-view-premium")
                        .label(dest_copy::VIEW_PREMIUM)
                        .variant(ButtonVariant::Outline)
                        .on_click(move |_, _, cx| crate::app::accounts::open_videorc_page(url, cx)),
                );
            }
            body = body.child(alert);
        }

        if self.has_scheduled {
            let others = if self.has_instant {
                copy::SCHEDULED_OTHERS
            } else {
                ""
            };
            body = body.child(
                Alert::new("go-live-scheduled")
                    .variant(AlertVariant::Warning)
                    .title(copy::scheduled_starts_now(others)),
            );
        }

        // Stream details while an instant destination goes live: the
        // title's and description's errors sit under their fields.
        if let (true, Some((title, description))) = (self.has_instant, self.inputs.as_ref()) {
            let entity = cx.entity();
            let fields_disabled = pending || self.studio.details_now().draft.is_none();
            body = body.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(SectionLabel::new(dest_copy::STREAM_DETAILS))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(16.))
                            .child(crate::screens::broadcast_fields::broadcast_info_fields(
                                t,
                                crate::screens::broadcast_fields::Fields {
                                    id: "go-live",
                                    title,
                                    title_counter: self.title_counter.clone(),
                                    title_error: golive::shown_title_issue(
                                        self.title_issue.as_deref(),
                                        self.title_touched,
                                    ),
                                    description,
                                    description_error: self.description_issue.clone(),
                                    page: &self.body_scroll,
                                    privacy: self.instant_youtube,
                                    disabled: fields_disabled,
                                },
                                move |privacy, _, cx| {
                                    entity.update(cx, |this, cx| {
                                        this.set_instant_privacy(privacy);
                                        cx.notify();
                                    })
                                },
                            ))
                            .when(self.instant_x, |fields| {
                                fields.child(self.x_category_field(t, fields_disabled, cx))
                            }),
                    ),
            );
        } else {
            if let Some(issue) =
                golive::shown_title_issue(self.title_issue.as_deref(), self.title_touched)
            {
                body = body.child(
                    Alert::new("go-live-title")
                        .variant(AlertVariant::Destructive)
                        .title(issue),
                );
            }
            if let Some(issue) = &self.description_issue {
                body = body.child(
                    Alert::new("go-live-description")
                        .variant(AlertVariant::Destructive)
                        .title(issue.clone()),
                );
            }
        }

        match &self.captions {
            CaptionsStatus::Blocked { description } => {
                let entity = cx.entity();
                body = body.child(
                    Alert::new("go-live-captions-blocked")
                        .variant(AlertVariant::Destructive)
                        .title(copy::CAPTIONS_CANT_START)
                        .description(static_text_with_id(
                            "go-live-captions-blocked-description",
                            description.clone(),
                        ))
                        .action(
                            Button::new("go-live-without-captions")
                                .label(copy::GO_LIVE_WITHOUT_CAPTIONS)
                                .variant(ButtonVariant::Outline)
                                .on_click(move |_, _, cx| {
                                    entity.update(cx, |this, cx| {
                                        this.studio.set_captions_suppressed_for_session(true);
                                        this.rebuild(cx);
                                    })
                                }),
                        ),
                );
            }
            CaptionsStatus::Skipped { description } => {
                body = body.child(
                    Alert::new("go-live-captions-skipped")
                        .variant(AlertVariant::Warning)
                        .title(copy::NO_CAPTIONS_THIS_TIME)
                        .description(static_text_with_id(
                            "go-live-captions-skipped-description",
                            description.clone(),
                        )),
                );
            }
            CaptionsStatus::Row { good, description } => {
                body = body.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.))
                        .child(
                            div()
                                .type_scale(text::LABEL)
                                .text_color(hsla(t.muted_foreground))
                                .child(static_text_with_id(
                                    "go-live-captions-label",
                                    copy::CAPTIONS,
                                )),
                        )
                        .child(
                            Badge::new(if *good {
                                READY.to_string()
                            } else {
                                copy::CAPTIONS_NOT_READY.to_string()
                            })
                            .variant(if *good {
                                BadgeVariant::Success
                            } else {
                                BadgeVariant::Warning
                            }),
                        )
                        .child(
                            div()
                                .type_scale(text::META)
                                .text_color(hsla(t.muted_foreground))
                                .child(static_text_with_id(
                                    "go-live-captions-description",
                                    description.clone(),
                                )),
                        ),
                );
            }
            CaptionsStatus::Hidden => {}
        }

        body = body.child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.))
                .child(SectionLabel::new(dest_copy::DESTINATIONS))
                .children(self.view.summary.as_ref().map(|summary| {
                    StatusBadge::new(summary.clone()).tone(if self.view.destinations_ready {
                        StatusTone::Good
                    } else {
                        StatusTone::Warn
                    })
                })),
        );

        if self.view.destinations.is_empty() && self.excluded.is_empty() {
            body = body.child(
                div()
                    .type_scale(text::META)
                    .text_color(hsla(t.muted_foreground))
                    .child(static_text(copy::NO_DESTINATION_ON)),
            );
        } else {
            body = body.child(self.destination_rows(t, cx));
        }

        if !self.view.general_errors.is_empty() {
            body = body.child(
                Alert::new("go-live-fix")
                    .variant(AlertVariant::Destructive)
                    .title(copy::FIX_BEFORE_GOING_LIVE)
                    .description(alert_lines("go-live-fix", &self.view.general_errors)),
            );
        }
        if !self.view.warnings.is_empty() {
            body = body.child(
                Alert::new("go-live-chat-limits")
                    .variant(AlertVariant::Warning)
                    .title(copy::CHAT_LIMITS)
                    .description(alert_lines("go-live-chat-limits", &self.view.warnings)),
            );
        }
        // Both orientations double the encodes and the upload: advice, never
        // a block (P831).
        if let Some(advice) = &self.advice.simulcast {
            body = body.child(
                Alert::new("go-live-simulcast")
                    .title(copy::STREAMING_BOTH)
                    .description(static_text_with_id(
                        "go-live-simulcast-advice",
                        advice.clone(),
                    )),
            );
        }
        // Facebook (with a stream key) and Instagram publish from their Live
        // Producer, not from Videorc (P832).
        if !self.advice.producer_steps.is_empty() {
            body = body.child(
                Alert::new("go-live-producer-reminder")
                    .title(copy::PUBLISH_IN_LIVE_PRODUCER)
                    .description(
                        div().flex().flex_col().gap(px(4.)).children(
                            self.advice
                                .producer_steps
                                .iter()
                                .enumerate()
                                .map(|(i, step)| {
                                    static_text_with_id(
                                        SharedString::from(format!("go-live-producer-step-{i}")),
                                        *step,
                                    )
                                }),
                        ),
                    ),
            );
        }

        // `GoLiveOutputAdvice` (P833): quiet when the stream goes out as it
        // holds.
        if let Some(alert) = &self.output_alert {
            body = body.child(
                Alert::new("go-live-output-advice")
                    .variant(if alert.warning {
                        AlertVariant::Warning
                    } else {
                        AlertVariant::Default
                    })
                    .title(alert.title.clone())
                    .description(static_text_with_id(
                        "go-live-output-advice-description",
                        alert.description.clone(),
                    )),
            );
        }

        // "Overlays this time" (P834): one line per item, its lead word
        // first ("Chat · Both the stream and the recording will include…").
        if !self.overlay_notices.is_empty() {
            body = body.child(
                Alert::new("go-live-overlay-notices")
                    .title(start_notices::OVERLAYS_THIS_TIME)
                    .description(
                        div().flex().flex_col().gap(px(4.)).children(
                            self.overlay_notices
                                .iter()
                                .enumerate()
                                .map(|(index, notice)| {
                                    let id =
                                        format!("go-live-overlay-notice-{}-{index}", notice.item);
                                    div()
                                        .flex()
                                        .items_start()
                                        .gap(px(4.))
                                        .child(
                                            div()
                                                .flex_none()
                                                .font_weight(gpui::FontWeight::MEDIUM)
                                                .text_color(hsla(t.foreground))
                                                .child(static_text_with_id(
                                                    SharedString::from(format!("{id}-lead")),
                                                    notice.lead,
                                                )),
                                        )
                                        // The sentence wraps in its own column, never under the lead.
                                        .child(div().flex_1().min_w_0().child(static_text_with_id(
                                            SharedString::from(id),
                                            format!("· {}", notice.notice),
                                        )))
                                }),
                        ),
                    ),
            );
        }

        if let Some(partial) = &self.state.partial {
            // Each failure's line; YouTube's paused API (plan 094, G5) adds
            // "Use stream key" (the destination flips to its stream key, a
            // saved change) and the link to where the key is (P835).
            let mut description = div().flex().flex_col().gap(px(6.));
            for (index, failure) in partial.failures.iter().enumerate() {
                let line = copy::setup_failure(
                    platform_label(&failure.platform),
                    &destination_label(&failure.label),
                    &failure.message,
                );
                description = description.child(static_text_with_id(
                    SharedString::from(format!("go-live-partial-line-{index}")),
                    line,
                ));
                if failure.manual_fallback {
                    let id = failure.target_id.clone();
                    description = description.child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                Button::new(format!("go-live-partial-manual-{id}"))
                                    .label(dest_copy::USE_STREAM_KEY)
                                    .variant(ButtonVariant::Outline)
                                    .disabled(pending)
                                    .on_click({
                                        let entity = entity.clone();
                                        move |_, _, cx| {
                                            entity.update(cx, |this, _| {
                                                this.resolve(id.clone(), "manual-rtmp")
                                            })
                                        }
                                    }),
                            )
                            .child(
                                Button::new(format!(
                                    "go-live-partial-studio-{}",
                                    failure.target_id
                                ))
                                .label(dest_copy::YOUTUBE_STREAM_KEY_LINK_LABEL)
                                .variant(ButtonVariant::Link)
                                .size(ButtonSize::Xs)
                                .on_click(|_, _, cx| {
                                    crate::app::menus::open_url_or_capture(
                                        dest_copy::YOUTUBE_STREAM_KEY_URL,
                                        cx,
                                    )
                                }),
                            ),
                    );
                }
            }
            description = description.child(static_text_with_id(
                SharedString::from(format!("go-live-partial-line-{}", partial.failures.len())),
                copy::ready_list(&partial.ready_labels.join(", ")),
            ));
            body = body.child(
                Alert::new("go-live-partial")
                    .variant(AlertVariant::Warning)
                    .title(copy::SOME_COULDNT_BE_SET_UP)
                    .description(description),
            );
        }

        let can_confirm = self.can_confirm();
        // A press with only the empty title in the way shows its error.
        let can_press =
            can_confirm || (self.waits_on_title && !pending && self.state.partial.is_none());
        // The dialog's keys, as Electron's: ⌘↵ is the primary from anywhere
        // in it; a plain Enter does nothing (the kit dialog's Enter would
        // close it, and a close is Cancel here). The body holds the focus
        // when there is no title to take it.
        let keys = entity.clone();
        let body = body
            .track_focus(&self.body_focus)
            .on_action(|_: &Confirm, _, cx| cx.stop_propagation())
            .on_key_down(move |event: &KeyDownEvent, window, cx| {
                let stroke = &event.keystroke;
                if stroke.key == "enter" && (stroke.modifiers.platform || stroke.modifiers.control)
                {
                    cx.stop_propagation();
                    if !event.is_held {
                        keys.update(cx, |this, cx| this.press_primary(window, cx));
                    }
                }
            });

        let owner = entity.downgrade();
        let dialog = Dialog::new("go-live-dialog", &self.dialog, copy::GO_LIVE)
            .size(DialogSize::Xl)
            .scroll_handle(&self.body_scroll)
            .hold_top()
            .description(copy::GO_LIVE_DESCRIPTION)
            // No × while Go Live prepares or starts: a close then is ignored.
            .close_button(!pending)
            .on_open_change(move |open, _, window, cx| {
                if !open {
                    after_open_change(&owner, window, cx, |this, window, cx| {
                        this.dismissed(window, cx);
                    });
                }
            })
            .child(body)
            .footer(
                Button::new("go-live-cancel")
                    .label(CANCEL)
                    .variant(ButtonVariant::Ghost)
                    .disabled(pending)
                    .on_click({
                        let entity = entity.clone();
                        move |_, _, cx| entity.update(cx, |this, cx| this.cancel(cx))
                    }),
            )
            .footer(
                Button::new("go-live-confirm")
                    .label(self.confirm_label.clone())
                    .variant(ButtonVariant::GoLive)
                    .icon(IconName::Broadcast)
                    // The confirm key after the label, not while pending.
                    .when_some(
                        shortcut_accelerator("go-live-confirm").filter(|_| !pending),
                        |button, accelerator| {
                            button.child(
                                ShortcutKeys::accelerator(accelerator)
                                    .on_filled(t.chrome_copper_ink),
                            )
                        },
                    )
                    .disabled(!can_press)
                    .when(
                        !pending && !can_press && self.state.partial.is_none(),
                        // The reason is the button's description too, so a
                        // screen reader hears why it can't be pressed.
                        |b| {
                            b.tooltip(self.blocked_reason)
                                .accessibility_description(self.blocked_reason)
                        },
                    )
                    .on_click({
                        let entity = entity.clone();
                        move |_, window, cx| {
                            entity.update(cx, |this, cx| this.press_primary(window, cx))
                        }
                    }),
            );
        div()
            .child(dialog)
            .child(self.privacy_step_dialog(cx))
            .child(self.srt_ask_dialog(t, cx))
            .into_any_element()
    }
}

impl GoLiveDialog {
    /// "Go live unlisted?" (`ConfirmDialog` nested in the Go Live dialog,
    /// P840): names each YouTube destination that isn't Public and what its
    /// privacy means. "Change privacy" (or "Go back" when only scheduled
    /// events ask) and Escape return to the dialog; a plain Enter presses
    /// the focused button, and a backdrop press does nothing (an
    /// AlertDialog). Up only while the primary would take a click.
    fn privacy_step_dialog(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let Some(step) = self
            .privacy_step
            .clone()
            .filter(|_| self.privacy_dialog.is_open())
        else {
            return div().into_any_element();
        };
        let entity = cx.entity();
        let owner = entity.downgrade();
        Dialog::new("go-live-privacy", &self.privacy_dialog, step.title)
            .layer(1)
            .alert()
            .description(step.description)
            .on_open_change(move |open, _, window, cx| {
                if !open {
                    after_open_change(&owner, window, cx, |_, _, cx| cx.notify());
                }
            })
            .footer(
                Button::new("go-live-privacy-cancel")
                    .label(step.cancel_label)
                    .variant(ButtonVariant::Ghost)
                    .on_click({
                        let entity = entity.clone();
                        move |_, window, cx| {
                            entity.update(cx, |this, cx| this.close_privacy_step(window, cx))
                        }
                    }),
            )
            .footer(
                Button::new("go-live-privacy-confirm")
                    .label(step.confirm_label)
                    .variant(ButtonVariant::Default)
                    .on_click(move |_, window, cx| {
                        entity.update(cx, |this, cx| {
                            this.close_privacy_step(window, cx);
                            if this.can_confirm() {
                                this.go_on(GoOnPath::Confirm, window, cx);
                            }
                        })
                    }),
            )
            .into_any_element()
    }

    /// "Go live anyway?" (plan 255 D15, `ConfirmDialog` nested in the Go
    /// Live dialog): the SRT Camera has no signal. "Go back" and Escape
    /// return to the dialog; a sender refused just now says why.
    fn srt_ask_dialog(
        &self,
        t: &videorc_kit::tokens::Theme,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        if !self.srt_dialog.is_open() {
            return div().into_any_element();
        }
        let entity = cx.entity();
        let owner = entity.downgrade();
        Dialog::new(
            "go-live-srt-no-signal",
            &self.srt_dialog,
            srt_input::copy::NO_SIGNAL_TITLE,
        )
        .layer(1)
        .alert()
        .description(srt_input::copy::NO_SIGNAL)
        .on_open_change(move |open, _, window, cx| {
            if !open {
                after_open_change(&owner, window, cx, |this, window, cx| {
                    this.close_srt_ask(window, cx)
                });
            }
        })
        .when_some(self.srt_detail.clone(), |dialog, detail| {
            dialog.child(
                div()
                    .type_scale(text::META)
                    .text_color(hsla(t.muted_foreground))
                    .child(static_text_with_id("go-live-srt-no-signal-detail", detail)),
            )
        })
        .footer(
            Button::new("go-live-srt-no-signal-cancel")
                .label(srt_input::copy::GO_BACK)
                .variant(ButtonVariant::Ghost)
                .on_click({
                    let entity = entity.clone();
                    move |_, window, cx| {
                        entity.update(cx, |this, cx| this.close_srt_ask(window, cx))
                    }
                }),
        )
        .footer(
            Button::new("go-live-srt-no-signal-confirm")
                .label(srt_input::copy::GO_LIVE_ANYWAY)
                .variant(ButtonVariant::Default)
                .on_click(move |_, window, cx| {
                    entity.update(cx, |this, cx| this.go_live_anyway(window, cx))
                }),
        )
        .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{Dismissal, GoLiveDialog, dismissal};
    use gpui::AppContext as _;

    /// Bug hunt 2026-12-19 #3: Escape, the backdrop or × while Go Live
    /// prepares is ignored (the sheet stays up), never a cancel the Studio
    /// drops while the sheet is gone.
    #[test]
    fn a_close_while_go_live_prepares_keeps_the_sheet() {
        assert_eq!(dismissal(true), Dismissal::KeepOpen);
        assert_eq!(dismissal(false), Dismissal::Cancel);
    }

    /// A change before the dialog's task had a turn, with nothing after it.
    /// `through_cloud` is set by hand to what no read would give: it is gone
    /// once the dialog has read again.
    #[gpui::test]
    fn a_change_before_the_dialog_listened_is_read(cx: &mut gpui::TestAppContext) {
        use crate::test_backend;

        let runtime = test_backend::runtime();
        let _entered = runtime.enter();
        let (_backend, studio) = test_backend::studio_alone();
        let dialog = cx.new(|cx| {
            let mut dialog = GoLiveDialog::new(studio.clone(), runtime.handle().clone(), cx);
            dialog.through_cloud = true;
            test_backend::land(&studio, test_backend::ready());
            assert!(studio.is_connected());
            dialog
        });
        cx.run_until_parked();
        assert!(!dialog.read_with(cx, |dialog, _| dialog.through_cloud));
    }
}
