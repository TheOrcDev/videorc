//! The Studio page (plan 260 Phase 3: preview and session;
//! `studio-tab.tsx`). Owns this file, `transport.rs`, `space.rs`, the
//! preview stage, session, audio and takeover; `scenes/` and `chat/` fill
//! their slots as they land.
//!
//! The grid follows the page's own width (P113): from 720 px the preview
//! column spans the left and the transport heads the inspector on the
//! right; narrower, the transport leads, then the preview, then the
//! inspector. The page scrolls as one (`PaneBody`, `pane.tsx:80`), and a
//! narrow page keeps its transport pinned unless the preview is docked
//! (`studioTransportRowClass`). Doors bring Scenes (P283) and Audio
//! (P172 / P180) into view on that scroll.

pub mod alerts;
pub mod audio;
pub mod background;
pub mod chat;
pub mod layout;
pub mod preview_empty;
pub mod quick_settings;
pub mod room_picture;
pub(crate) mod room_tile_http;
pub mod scenes;
pub mod session;
pub mod show_stage;
pub mod soundboard;
pub mod space;
pub mod takeover;
pub mod talk_show_host;
pub mod transport;
pub mod vertical_stream;

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;

use gpui::{
    AnyElement, App, Bounds, Context, Div, Entity, EventEmitter, FocusHandle, Focusable,
    FontWeight, KeyBinding, KeyDownEvent, KeyUpEvent, Pixels, Role, ScrollHandle, Task, Window,
    canvas, div, point, prelude::*, px, relative,
};
use videorc_app_core::StopOrigin;
use videorc_app_core::desktop::permissions::{PermissionPlatform, SystemPermissionPane};
use videorc_app_core::desktop::system_access::{
    SystemAccessAction, SystemAccessContext, SystemAccessInput, SystemAccessRowId,
    media_access_status_for_pane, system_access_action, system_access_action_label,
    system_access_rows,
};
use videorc_app_core::livestream::plan;
use videorc_app_core::nav::PageId;
use videorc_app_core::studio::preview_startup::{
    OPEN_SOURCES_LABEL, PREVIEW_STARTUP_STEPS, PreviewStartupAction, PreviewStartupInputs,
    StallClock, preview_startup_segment_state, step_words,
};
use videorc_app_core::studio::screen_views::KEEP_ON_TOP_LABEL;
use videorc_app_core::studio::screen_views::{
    BRING_TO_FRONT_LABEL, ButtonLook, CLOSE_PREVIEW_LABEL, PREVIEW_RUNS_ON_CPU_DETAIL,
    PREVIEW_RUNS_ON_CPU_TITLE, PreviewAction, PreviewMode, PreviewStageView, PreviewWindowState,
    RETRY_PREVIEW_LABEL, SHOW_HERE_LABEL, preview_stage,
};
use videorc_kit::icon::{IconName, icon};
use videorc_kit::label::static_text_with_id;
use videorc_kit::page::page_width;
use videorc_kit::scroll_area::ScrollArea;
use videorc_kit::theme::{self, Appearance, TypeScale, hsla, is_forced};
use videorc_kit::tokens::{Color, Theme, radius, size, text};
use videorc_kit::{Button, ButtonVariant, Progress, ShortcutKeys, ShortcutStyle, Spinner};
use videorc_preview::element::Phase;
use videorc_preview::lifecycle::{PermissionStatus, WindowMode};
use videorc_preview::words;

use crate::app::menus::TogglePreview;
use crate::app::permissions::PermissionsGlobal;
use crate::preview::Preview;

use alerts::{CloudResumeSlot, PreviewNotes, StudioRequest};
use audio::AudioSection;
use chat::ChatSection;
use layout::{
    INSPECTOR_MAX_PX, StageFit, StudioLayout, StudioSection, reveal_offset, stage_fit,
    stage_footprint, stage_slot_aspect, stage_slot_share,
};
use preview_empty::PreviewEmpty;
use quick_settings::QuickSettingsSection;
use scenes::ScenesSection;
use session::SessionSection;
use show_stage::ShowStage;
use soundboard::SoundboardSection;
use space::{KEY_CONTEXT, SPACE, SpaceAction, SpacePress, ToggleRecord, space_action};
use takeover::TakeoverSection;
use talk_show_host::TalkShowRoomHost;
use transport::{AppStudio, OpenPage, RecordOrigin, Transport};
use vertical_stream::VerticalStreamSection;

/// Binds the page's keys; call once at start.
pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([KeyBinding::new(SPACE, ToggleRecord, Some(KEY_CONTEXT))]);
    audio::bind_keys(cx);
}

pub struct StudioPage {
    focus: FocusHandle,
    transport: Entity<Transport>,
    preview: Entity<Preview>,
    /// The degraded preview's alert under the stage (P117/P118) and the
    /// performance check's line on the docked row (P138).
    preview_notes: Entity<PreviewNotes>,
    /// The docked slot's startup card (P135), over the slot until the first
    /// frame.
    preview_startup: Entity<PreviewStartup>,
    /// Audit U20: the docked slot's empty state, over the slot while the
    /// scene shows nothing that is on.
    preview_empty: Entity<PreviewEmpty>,
    /// The cloud's Resume notice above Session; draws nothing until a show
    /// waits.
    cloud_resume: Entity<CloudResumeSlot>,
    session: Entity<SessionSection>,
    /// Chat in Studio (P188): draws nothing until it shows.
    chat: Entity<ChatSection>,
    audio: Entity<AudioSection>,
    /// Camera / Captions / Chat mirrors (P248–P263).
    quick_settings: Entity<QuickSettingsSection>,
    takeover: Entity<TakeoverSection>,
    /// The Scenes section under the preview (P273: Scenes first in the
    /// bottom row; Soundboard and the vertical leg fill in after it).
    scenes: Entity<ScenesSection>,
    /// Soundboard under Scenes (P273 / P340–P350).
    soundboard: Entity<SoundboardSection>,
    /// Vertical stream panel (P273 / P334–P339); draws nothing until armed.
    vertical_stream: Entity<VerticalStreamSection>,
    /// Show stage (P357–P394): replaces the Preview while the room is open.
    show_stage: Entity<ShowStage>,
    /// Talk-show room host (P395–P399): no chrome; recording watch + retire.
    talk_show_host: Entity<TalkShowRoomHost>,
    /// Audit U19: the stage's box at the last paint, written by its canvas.
    stage_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    /// Audit U19: what the stage's height cap reads, from the last paint.
    stage_measure: Option<StageMeasure>,
    /// The Space now dispatching is a held key's repeat.
    space_held: bool,
    /// The preview's permission fix (P133) is asking the OS or reopening.
    permission_pending: bool,
    /// The page's scroll, so a door can bring its section into view.
    scroll: ScrollHandle,
    /// The section a door asked for, brought into view at its next paint
    /// (the page may open first).
    reveal: Rc<Cell<Option<StudioSection>>>,
}

impl EventEmitter<OpenPage> for StudioPage {}

impl Focusable for StudioPage {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl StudioPage {
    /// The page holds the focus from the start, so Space reaches it before
    /// anything else is clicked.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        transport: Entity<Transport>,
        preview: Entity<Preview>,
        cloud_resume: Entity<CloudResumeSlot>,
        session: Entity<SessionSection>,
        chat: Entity<ChatSection>,
        audio: Entity<AudioSection>,
        quick_settings: Entity<QuickSettingsSection>,
        takeover: Entity<TakeoverSection>,
        scenes: Entity<ScenesSection>,
        soundboard: Entity<SoundboardSection>,
        vertical_stream: Entity<VerticalStreamSection>,
        show_stage: Entity<ShowStage>,
        talk_show_host: Entity<TalkShowRoomHost>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.subscribe(&transport, |_, _, open: &OpenPage, cx| cx.emit(*open))
            .detach();
        cx.subscribe(&session, |_, _, open: &OpenPage, cx| cx.emit(*open))
            .detach();
        // A watchdog fix's doors on this page: the Microphone strip, and the
        // Takeover section after End takeover.
        cx.subscribe_in(
            &session,
            window,
            |page, _, request: &StudioRequest, window, cx| match request {
                StudioRequest::FocusAudio => page.reveal_audio(window, cx),
                StudioRequest::TakeoverEnded => page
                    .takeover
                    .update(cx, |takeover, cx| takeover.refresh(cx)),
            },
        )
        .detach();
        cx.subscribe(&audio, |_, _, open: &OpenPage, cx| cx.emit(*open))
            .detach();
        cx.subscribe(&quick_settings, |_, _, open: &OpenPage, cx| cx.emit(*open))
            .detach();
        cx.subscribe(&takeover, |_, _, open: &OpenPage, cx| cx.emit(*open))
            .detach();
        cx.subscribe(&scenes, |_, _, open: &OpenPage, cx| cx.emit(*open))
            .detach();
        cx.subscribe(&soundboard, |_, _, open: &OpenPage, cx| cx.emit(*open))
            .detach();
        cx.subscribe(&show_stage, |_, _, open: &OpenPage, cx| cx.emit(*open))
            .detach();
        // The preview notifies only when its slot's words or its window
        // change, never per video frame. The transport also carries the
        // talk-show room (P122): the Preview yields to the Show stage.
        cx.observe(&preview, |_, _, cx| cx.notify()).detach();
        cx.observe(&transport, |_, _, cx| cx.notify()).detach();
        cx.observe(&vertical_stream, |_, _, cx| cx.notify())
            .detach();
        cx.observe(&show_stage, |_, _, cx| cx.notify()).detach();
        cx.observe(&talk_show_host, |_, _, cx| cx.notify()).detach();
        // C3: Scenes room-open line toggles TalkShowRoomHost::scenes_enabled.
        scenes.update(cx, |scenes, cx| {
            scenes.bind_room_host(talk_show_host.clone(), cx);
        });
        // L1 / R4: Show stage tiles, Screens, layouts and Program + Listen.
        show_stage.update(cx, |stage, cx| {
            stage.bind_room_host(talk_show_host.clone(), cx);
        });
        // The preview's notes: Open Health goes through the page's door, and
        // the check's line redraws the docked row.
        let studio = transport.read(cx).studio();
        let startup_studio = studio.clone();
        let notes_preview = preview.clone();
        let preview_notes = cx.new(|cx| PreviewNotes::new(studio, notes_preview, cx));
        cx.subscribe(&preview_notes, |_, _, open: &OpenPage, cx| cx.emit(*open))
            .detach();
        cx.observe(&preview_notes, |_, _, cx| cx.notify()).detach();
        // P135: the startup card's Open Sources goes through the page's door.
        let startup_preview = preview.clone();
        let empty_studio = startup_studio.clone();
        let preview_startup = cx.new(|cx| PreviewStartup::new(startup_studio, startup_preview, cx));
        cx.subscribe(&preview_startup, |_, _, open: &OpenPage, cx| cx.emit(*open))
            .detach();
        // Audit U20: the empty state's Open Sources goes through the page's
        // door too.
        let empty_preview = preview.clone();
        let empty_transport = transport.clone();
        let preview_empty =
            cx.new(|cx| PreviewEmpty::new(empty_studio, empty_preview, empty_transport, cx));
        cx.subscribe(&preview_empty, |_, _, open: &OpenPage, cx| cx.emit(*open))
            .detach();
        // Release While held pads when the window blurs (P343).
        cx.observe_window_activation(window, |page, window, cx| {
            if !window.is_window_active() {
                soundboard::release_held(&page.soundboard, cx);
            }
        })
        .detach();
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        Self {
            focus,
            transport,
            preview,
            preview_notes,
            preview_startup,
            preview_empty,
            cloud_resume,
            session,
            chat,
            audio,
            quick_settings,
            takeover,
            scenes,
            soundboard,
            vertical_stream,
            show_stage,
            talk_show_host,
            stage_bounds: Rc::new(Cell::new(None)),
            stage_measure: None,
            space_held: false,
            permission_pending: false,
            scroll: ScrollHandle::new(),
            reveal: Rc::new(Cell::new(None)),
        }
    }

    /// ⌘K's Add scene… (P283): the Scenes section's picker.
    pub fn open_add_scene(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.scenes
            .update(cx, |scenes, cx| scenes.open_add(window, cx));
    }

    /// The Shell's page switch, as the other pages' `set_active`: the Show
    /// stage's Program state clock and the Session's Sidekick clock run only
    /// while the Studio is shown.
    pub fn set_active(&mut self, active: bool, cx: &mut Context<Self>) {
        // The standing-by microphone feeds the Studio's meter while it shows
        // (`StudioMicVisualProvider`); the grant is the one the Studio holds.
        self.transport.read(cx).studio().set_microphone_meter_shown(
            videorc_app_core::studio::warm_microphone::MeterPage::Studio,
            active,
        );
        self.show_stage
            .update(cx, |stage, cx| stage.set_page_shown(active, cx));
        // Review of #3227: the empty state (and Linux's cover under it) only
        // while the Studio shows it, never on the Scene page's docked Preview.
        self.preview_empty
            .update(cx, |card, cx| card.set_studio_shown(active, cx));
        self.session
            .update(cx, |session, cx| session.set_shown(active, cx));
    }

    /// Sources' Open Scenes (P283): the Scenes section in view once the
    /// page shows (`scene-presets.tsx:98-105`).
    pub fn reveal_scenes(&mut self, cx: &mut Context<Self>) {
        self.reveal_section(StudioSection::Scenes, cx);
    }

    /// Open Audio (P172 / P180, P219), from the session's door or the bell:
    /// the Microphone picker focused and its row in view.
    pub fn reveal_audio(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picker = self.audio.read(cx).open_audio_focus();
        picker.focus(window, cx);
        self.reveal_section(StudioSection::Audio, cx);
    }

    /// Brings `section` (`layout::StudioSection`) into view at the page's
    /// next paint.
    pub fn reveal_section(&mut self, section: StudioSection, cx: &mut Context<Self>) {
        self.reveal.set(Some(section));
        cx.notify();
    }

    /// Scrolls the page so the painted section comes into view, once per
    /// request; drawn over the section's wrapper (the Audio section is not
    /// this file's, so its bounds are the wrapper's).
    fn reveal_probe(&self, section: StudioSection) -> impl IntoElement {
        let reveal = self.reveal.clone();
        let scroll = self.scroll.clone();
        canvas(
            move |bounds, window, _| {
                if reveal.get() != Some(section) {
                    return;
                }
                reveal.set(None);
                let view = scroll.bounds();
                let offset = scroll.offset();
                let Some(y) = reveal_offset(
                    section,
                    (f32::from(view.top()), f32::from(view.bottom())),
                    (f32::from(bounds.top()), f32::from(bounds.bottom())),
                    f32::from(offset.y),
                    f32::from(scroll.max_offset().y),
                ) else {
                    return;
                };
                scroll.set_offset(point(offset.x, px(y)));
                window.refresh();
            },
            |_, _, _, _| {},
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full()
    }

    /// Audit U19: after the stage and the Scenes cards have painted (it sits
    /// over the Scenes wrapper, after the section), reads what the stage's
    /// cap needs and asks for a frame when it changed.
    fn stage_probe(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let page = cx.entity().downgrade();
        canvas(
            move |bounds, window, cx| {
                let scenes_top = f32::from(bounds.top());
                let changed = page.update(cx, |page, cx| page.stage_measured(scenes_top, cx));
                if matches!(changed, Ok(true)) {
                    window.request_animation_frame();
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full()
    }

    /// The stage's footprint (`previewFootprintRatio`), its slot's real
    /// aspect (`previewSlotRatio`) and the slot's share of the footprint's
    /// width, for the recording profile (`captureConfig.video`).
    fn stage_aspect(&self, cx: &App) -> (f32, f32, f32) {
        let watch = self.transport.read(cx).studio().watch();
        let snapshot = watch.borrow();
        let video = plan::recording_video(&snapshot.settings.capture_doc);
        (
            stage_footprint(video.width, video.height),
            stage_slot_aspect(video.width, video.height),
            stage_slot_share(video.width, video.height),
        )
    }

    /// Audit U19: what the stage's cap reads now, from the stage's box, the
    /// first scene row's bottom (or the Scenes section's top while it has no
    /// cards) and the page scroll. Asks for one more frame when it changed.
    fn stage_measured(&mut self, scenes_top: f32, cx: &mut Context<Self>) -> bool {
        let Some(stage) = self.stage_bounds.get() else {
            return false;
        };
        let view = self.scroll.bounds();
        let view_height = f32::from(view.size.height);
        if view_height <= 0. {
            return false;
        }
        let content_top = f32::from(view.top()) + f32::from(self.scroll.offset().y);
        let fold = self.scenes.read(cx).fold_mark().get().unwrap_or(scenes_top);
        let measure = StageMeasure {
            width: f32::from(stage.size.width),
            view_height,
            above: f32::from(stage.top()) - content_top,
            below: fold - f32::from(stage.bottom()),
        };
        if self
            .stage_measure
            .is_some_and(|last| last.approx_eq(&measure))
        {
            return false;
        }
        self.stage_measure = Some(measure);
        cx.notify();
        true
    }

    fn toggle_record(&mut self, _: &ToggleRecord, window: &mut Window, cx: &mut Context<Self>) {
        let press = SpacePress {
            held: self.space_held,
            page_focused: self.focus.is_focused(window),
            // The preview stage's drag and pending phases join with the stage.
            stage_gesture: false,
        };
        let view = self.transport.read(cx).view(cx);
        match space_action(press, &view) {
            SpaceAction::Pass => cx.propagate(),
            SpaceAction::Swallow => {}
            SpaceAction::Stop => self.transport.read(cx).stop(StopOrigin::Space),
            SpaceAction::Record => self.transport.update(cx, |transport, cx| {
                transport.record(RecordOrigin::Space, cx);
            }),
        }
    }
}

/// `StudioPreviewPanel`'s stage as app-core reads it (`preview_stage`):
/// docked while the native surface is open in the Studio, else the section
/// titled "Preview" (P116, `studio-tab.tsx:480`). A closed Preview reads the
/// mode it opens in again.
fn stage_view(preview: &Preview) -> PreviewStageView {
    let reopens_floating = preview.reopens_floating();
    let always_on_top = preview.keep_on_top();
    let open = !preview.is_closed();
    let floating = if open {
        preview.mode() == WindowMode::Floating
    } else {
        reopens_floating
    };
    preview_stage(
        PreviewWindowState {
            open,
            mode: if floating {
                PreviewMode::Floating
            } else {
                PreviewMode::Docked
            },
            always_on_top,
        },
        preview.can_float(),
        // The no-surface path's Retry preview: only while there is a native
        // path to re-arm (none without the surface today).
        preview.can_retry(),
    )
}

/// What a detached card's button does (`DetachedPreviewCard`'s handlers).
fn run_stage_action(preview: &mut Preview, action: PreviewAction, cx: &mut Context<Preview>) {
    match action {
        PreviewAction::Stick => preview.show_docked(cx),
        PreviewAction::BringToFront => preview.bring_to_front(cx),
        PreviewAction::Close => preview.close(cx),
        PreviewAction::OpenDocked => preview.open_docked(cx),
        PreviewAction::OpenFloating => preview.open_floating(cx),
        // `openPreviewWindow`: a closed Preview opens where it was.
        PreviewAction::Open => preview.open_or_show(cx),
        PreviewAction::Retry => {
            let _ = preview.retry(cx);
        }
    }
}

/// A detached card button's id.
fn stage_button_id(action: PreviewAction) -> &'static str {
    match action {
        PreviewAction::Stick => "preview-stick",
        PreviewAction::BringToFront => "preview-bring-to-front",
        PreviewAction::Close => "preview-close",
        PreviewAction::OpenDocked => "preview-open-docked",
        PreviewAction::OpenFloating => "preview-open-floating",
        PreviewAction::Open => "preview-open",
        PreviewAction::Retry => "preview-retry",
    }
}

/// `previewPermissionPane` (`preview-stage.tsx:789`): the pane the
/// preview's missing grant lives in.
fn permission_pane(status: PermissionStatus) -> Option<SystemPermissionPane> {
    match status {
        PermissionStatus::CameraRequired => Some(SystemPermissionPane::Camera),
        PermissionStatus::ScreenRecordingRequired => Some(SystemPermissionPane::ScreenRecording),
        PermissionStatus::Unknown => Some(SystemPermissionPane::Privacy),
        PermissionStatus::Ok => None,
    }
}

/// P133: the preview's permission fix, the Permissions list's one action
/// for the pane (`preview-stage.tsx:81-96`), in that list's words
/// (`permissionActionLabel`, `system-access-view.ts:44`).
#[derive(Debug, Clone, PartialEq, Eq)]
struct PermissionFix {
    pane: SystemPermissionPane,
    action: SystemAccessAction,
    label: String,
}

/// The Wide page's two columns: the preview column takes what the inspector
/// leaves, less the hairline between them
/// ([`layout::preview_content_width`] counts on both).
fn wide_grid<E: Styled + ParentElement + IntoElement>(preview_column: E, inspector: Div) -> Div {
    div()
        .flex()
        .flex_row()
        .w_full()
        .min_h_full()
        .child(preview_column.flex_1().border_r_1())
        .child(
            inspector
                .flex()
                .flex_col()
                .w(px(INSPECTOR_MAX_PX))
                .flex_shrink(0.)
                .min_w_0(),
        )
}

/// The docked frame's Close (`preview-stage.tsx:417`).
const DOCKED_CLOSE_LABEL: &str = "Close";

/// Audit U19: what the stage's height cap reads at a paint (see
/// [`layout::stage_fit`]): the stage's width, the scroll's visible height,
/// from the scrolled content's top to the stage's top, and from the stage's
/// bottom to the bottom of Scenes' first card row.
#[derive(Debug, Clone, Copy, PartialEq)]
struct StageMeasure {
    width: f32,
    view_height: f32,
    above: f32,
    below: f32,
}

impl StageMeasure {
    /// Within half a pixel everywhere: no new frame for subpixel noise.
    fn approx_eq(&self, other: &Self) -> bool {
        (self.width - other.width).abs() < 0.5
            && (self.view_height - other.view_height).abs() < 0.5
            && (self.above - other.above).abs() < 0.5
            && (self.below - other.below).abs() < 0.5
    }

    fn fit(&self, footprint: f32, slot_aspect: f32) -> StageFit {
        stage_fit(
            self.width,
            footprint,
            slot_aspect,
            self.view_height,
            self.above,
            self.below,
            size::GUTTER,
        )
    }
}

/// P135: the docked slot shows the startup card where it would say
/// "Opening preview…": docked, open, the native path up, no grant to wait
/// for and no frame yet (`dockedStageShowsStartup`, `preview-stage.tsx:336`:
/// a normal-toned status; a hidden dock, a failure and a permission wait keep
/// their own words).
fn startup_shows(preview: &Preview) -> bool {
    preview.mode() == WindowMode::Docked && preview.docked_words() == Some(words::OPENING)
}

/// P135 (`DockedPreviewStartup` and `PreviewStartupCard`,
/// `preview-startup-card.tsx:56-124`): what the docked slot says until the
/// first real frame. A title, the step in plain words, three short segments
/// and, when a step is stuck, Open Sources. Every word and state is
/// app-core's (`studio::preview_startup`); it follows the snapshot and the
/// preview statuses and redraws only when what it waits for changes, or
/// when the step's stall clock runs out.
pub struct PreviewStartup {
    inputs: PreviewStartupInputs,
    clock: StallClock,
    /// The slot shows the card; the stall clock and telemetry watch run only
    /// while it does.
    shown: bool,
    shown_tx: tokio::sync::watch::Sender<bool>,
    /// Wakes the card when the running step stalls.
    _stall: Option<Task<()>>,
}

impl EventEmitter<OpenPage> for PreviewStartup {}

impl PreviewStartup {
    fn new(studio: Arc<AppStudio>, preview: Entity<Preview>, cx: &mut Context<Self>) -> Self {
        cx.observe(&preview, |card, preview, cx| {
            let shown = startup_shows(preview.read(cx));
            card.set_shown(shown, cx);
        })
        .detach();
        let mut telemetry = studio.telemetry();
        let mut snapshot = studio.watch();
        let inputs = PreviewStartupInputs::of(&snapshot.borrow(), &telemetry.borrow());
        let initial_shown = startup_shows(preview.read(cx));
        let (shown_tx, mut shown_rx) = tokio::sync::watch::channel(initial_shown);
        cx.spawn(async move |this, cx| {
            loop {
                if !*shown_rx.borrow_and_update() {
                    if shown_rx.changed().await.is_err() {
                        break;
                    }
                    continue;
                }
                let inputs = PreviewStartupInputs::of(
                    &snapshot.borrow_and_update(),
                    &telemetry.borrow_and_update(),
                );
                let alive = this.update(cx, |card, cx| {
                    if card.inputs != inputs {
                        card.inputs = inputs;
                        card.arm(cx);
                        cx.notify();
                    }
                });
                if alive.is_err() {
                    break;
                }
                let open = tokio::select! {
                    changed = shown_rx.changed() => changed.is_ok(),
                    changed = telemetry.changed() => changed.is_ok(),
                    changed = snapshot.changed() => changed.is_ok(),
                };
                if !open {
                    break;
                }
            }
        })
        .detach();
        let mut card = Self {
            inputs,
            clock: StallClock::default(),
            shown: initial_shown,
            shown_tx,
            _stall: None,
        };
        card.arm(cx);
        card
    }

    fn set_shown(&mut self, shown: bool, cx: &mut Context<Self>) {
        if self.shown == shown {
            return;
        }
        self.shown = shown;
        let _ = self.shown_tx.send(shown);
        // Each showing gives its step a full budget
        // (`usePreviewStartupStalled` runs while the card is mounted).
        self.clock.reset();
        self.arm(cx);
        cx.notify();
    }

    /// Notes the step now running and wakes the card when it stalls.
    fn arm(&mut self, cx: &mut Context<Self>) {
        if !self.shown {
            self.clock.reset();
            self._stall = None;
            return;
        }
        let now = Instant::now();
        let stalled = self.clock.observe(self.inputs.step(), now);
        self._stall = match self.clock.deadline() {
            Some(deadline) if !stalled => Some(cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(deadline.saturating_duration_since(now))
                    .await;
                let _ = this.update(cx, |_, cx| cx.notify());
            })),
            _ => None,
        };
    }
}

impl Render for PreviewStartup {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.shown {
            return div().id("preview-startup").absolute().into_any_element();
        }
        let stalled = self.clock.observe(self.inputs.step(), Instant::now());
        let view = self.inputs.view(stalled);
        // The stage is a dark video ground in both themes, so the card scopes
        // the dark tokens to itself (`className="dark …"`).
        let dark = Appearance {
            dark: true,
            ..theme::current(window, cx)
        };
        let t = dark.theme();
        // `w-10` segments, full or empty (`value={state === 'next' ? 0 : 100}`).
        let segments: Vec<_> = PREVIEW_STARTUP_STEPS
            .iter()
            .enumerate()
            .map(|(index, segment)| {
                let state = preview_startup_segment_state(*segment, &view);
                div().w(px(40.)).child(
                    Progress::new(state.value())
                        .id(("preview-startup-segment", index))
                        .appearance(dark),
                )
            })
            .collect();
        let open_sources = (view.action == Some(PreviewStartupAction::OpenSources)).then(|| {
            Button::new("preview-startup-open-sources")
                .label(OPEN_SOURCES_LABEL)
                .variant(ButtonVariant::Outline)
                .appearance(dark)
                .on_click(cx.listener(|_, _, _, cx| cx.emit(OpenPage::of(PageId::Sources))))
        });
        div()
            .id("preview-startup")
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .rounded(px(radius::PANEL))
            .bg(hsla(t.video_ground))
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .max_w_full()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(12.))
                    .px(px(24.))
                    .child(
                        // `role="status"`, with the sr-only "Step n of 3".
                        div()
                            .id("preview-startup-status")
                            .role(Role::Status)
                            .aria_description(step_words(view.step))
                            .max_w_full()
                            .flex()
                            .flex_col()
                            .items_center()
                            .gap(px(4.))
                            .child(
                                div()
                                    .text_size(px(14.))
                                    .line_height(px(20.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(hsla(t.video_ground_foreground))
                                    .child(static_text_with_id(
                                        "preview-startup-title",
                                        view.title,
                                    )),
                            )
                            .child(
                                div()
                                    .max_w_full()
                                    .truncate()
                                    .type_scale(text::META)
                                    .text_color(hsla(t.video_ground_muted))
                                    .child(static_text_with_id(
                                        "preview-startup-detail",
                                        view.detail,
                                    )),
                            ),
                    )
                    .child(div().flex().items_center().gap(px(6.)).children(segments))
                    .children(open_sources),
            )
            .into_any_element()
    }
}

impl StudioPage {
    /// P133: the fix for the grant the open Preview waits for, while it
    /// waits (`previewPermissionPane`, `preview-stage.tsx:81-96`); none once
    /// the Permissions list has nothing to do, or without the app's
    /// permission controller.
    fn permission_fix(&self, cx: &App) -> Option<PermissionFix> {
        let preview = self.preview.read(cx);
        if preview.is_closed() {
            return None;
        }
        let pane = permission_pane(preview.permission_wait()?)?;
        let media = cx.try_global::<PermissionsGlobal>()?.0.snapshot();
        let platform = PermissionPlatform::current();
        let watch = self.transport.read(cx).studio().watch();
        let snapshot = watch.borrow();
        let rows = system_access_rows(&SystemAccessInput {
            devices: &snapshot.sources.devices.devices,
            audio_meter: None,
            platform,
            os_release: None,
            permission_target_name: "Videorc",
            media_access: Some(&media),
            context: SystemAccessContext::default(),
        });
        // `accessRows.find(candidate => candidate.id === permissionPane)`:
        // System audio rides the screen's pane but is not its row.
        let row = rows
            .iter()
            .find(|row| row.id != SystemAccessRowId::SystemAudio && row.id.pane() == pane);
        let action = system_access_action(
            Some(pane),
            row.map(|row| row.state),
            platform,
            media_access_status_for_pane(Some(&media), pane),
            row.is_some_and(|row| row.checking),
        )?;
        let label = system_access_action_label(Some(action), platform)?;
        Some(PermissionFix {
            pane,
            action,
            label,
        })
    }

    /// P133's click (`handleSystemPermission`), as the Sources page runs a
    /// grant: the OS's own prompt, Reopen Videorc, or the settings pane.
    fn run_permission_fix(&mut self, fix: PermissionFix, cx: &mut Context<Self>) {
        let Some(permissions) = cx
            .try_global::<PermissionsGlobal>()
            .map(|global| global.0.clone())
        else {
            return;
        };
        let task = match fix.action {
            SystemAccessAction::OpenSettings => {
                if let Err(error) = permissions.open_settings(cx, fix.pane) {
                    eprintln!("[videorc-app] Studio preview: {}: {error}", fix.label);
                }
                return;
            }
            SystemAccessAction::RequestMediaAccess => permissions.request(cx, fix.pane),
            SystemAccessAction::Relaunch => permissions.relaunch(cx),
        };
        self.permission_pending = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            if let Err(error) = task.await {
                eprintln!("[videorc-app] Studio preview: {}: {error}", fix.label);
            }
            let _ = this.update(cx, |page, cx| {
                page.permission_pending = false;
                cx.notify();
            });
        })
        .detach();
    }

    /// The detached card's buttons, from app-core's `preview_stage`: a
    /// closed Preview's "Show here" and "Open in its own window"
    /// (`preview-stage.tsx:618-638`, P124–P126), with the Preview shortcut's
    /// keys on the mode it opens in again; without the native surface, "Open
    /// preview" and "Retry preview" (`preview-stage.tsx:648-664`). Every
    /// platform: Open in its own window only where the Preview can float.
    fn stage_buttons(
        &self,
        centred: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let view = stage_view(self.preview.read(cx));
        if view.docked || view.buttons.is_empty() {
            return None;
        }
        let theme = theme::resolve(None, window, cx);
        // Each look's ink (`button.rs`): Default's is the chrome fill's ink,
        // Secondary's `secondary_foreground`, Outline's the foreground.
        let default_ink = hsla(theme.chrome_fill_ink);
        let secondary_ink = hsla(theme.secondary_foreground);
        let outline_ink = hsla(theme.foreground);
        let buttons: Vec<Button> = view
            .buttons
            .into_iter()
            .map(|spec| {
                let (variant, ink) = match spec.look {
                    ButtonLook::Primary => (ButtonVariant::Default, default_ink),
                    ButtonLook::Secondary => (ButtonVariant::Secondary, secondary_ink),
                    ButtonLook::Outline => (ButtonVariant::Outline, outline_ink),
                };
                // `PinIcon` and `ExternalLinkIcon` lead the two homes.
                let lead = match spec.action {
                    PreviewAction::OpenDocked => Some(IconName::PushPin),
                    PreviewAction::OpenFloating => Some(IconName::ArrowSquareOut),
                    _ => None,
                };
                let preview = self.preview.clone();
                let action = spec.action;
                Button::new(stage_button_id(action))
                    .variant(variant)
                    .accessibility_label(spec.label)
                    .when_some(lead, |button, name| button.child(icon(name, 16., ink)))
                    .child(spec.label)
                    // The shortcut opens the remembered mode, so its keys
                    // ride on that button (`preview-stage.tsx:616-637`).
                    .when(spec.shortcut, |button| {
                        let keys = ShortcutKeys::for_action(&TogglePreview);
                        let keys = match stage_shortcut_look(spec.look, theme, is_forced(theme)) {
                            StageShortcut::Keycap => div().child(keys),
                            StageShortcut::OnFilled(ink) => div().child(keys.on_filled(ink)),
                            StageShortcut::Text(ink) => div()
                                .text_color(hsla(ink))
                                .child(keys.style(ShortcutStyle::Text)),
                        };
                        button.child(keys.ml(px(4.)))
                    })
                    .on_click(move |_, _, cx| {
                        preview.update(cx, |preview, cx| run_stage_action(preview, action, cx))
                    })
            })
            .collect();
        Some(
            div()
                .flex()
                .flex_wrap()
                .map(|row| {
                    if centred {
                        row.justify_center()
                    } else {
                        row.justify_end()
                    }
                })
                .items_center()
                .gap(px(8.))
                .children(buttons)
                .into_any_element(),
        )
    }

    /// Whether the closed Preview's card is the stage (`DetachedPreviewCard`,
    /// closed, with the native surface): its two homes, Show here and Open
    /// in its own window.
    fn closed_card_shown(&self, cx: &App) -> bool {
        let preview = self.preview.read(cx);
        preview.is_closed()
            && stage_view(preview)
                .buttons
                .iter()
                .any(|button| button.action == PreviewAction::OpenDocked)
    }

    /// `DetachedPreviewCard` while the Preview is closed
    /// (`preview-stage.tsx:557-637`): over the whole stage, a `bg-inset`
    /// panel with the camera glyph (`CameraIcon size-8 duotone`, muted), the
    /// closed words (`PREVIEW_CLOSED_COPY`: `text-sm font-medium`, then the
    /// detail in `text-xs` muted), and both homes centred under them
    /// (`gap-3` between the three, `gap-2` between the buttons). The
    /// native surface is hidden while closed, so the card covers the slot.
    fn closed_card(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.closed_card_shown(cx) {
            return None;
        }
        let theme = theme::resolve(None, window, cx);
        let copy = words::LIVES_IN_ITS_OWN_WINDOW;
        let buttons = self.stage_buttons(true, window, cx);
        Some(
            div()
                .id("studio-preview-closed-card")
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .rounded(px(radius::PANEL))
                // `bg-inset` is a 3 % wash: Electron's card lays it on the
                // page. The page colour is translucent here (the glass
                // window), so it goes under the wash fully opaque: Electron's
                // #0e0e0e dark and #f2f2f2 light, and the slot's own words
                // never show through.
                .bg(hsla(theme.background | 0xff))
                .child(self.closed_card_face(theme, copy, buttons))
                .into_any_element(),
        )
    }

    /// The closed card's face: the inset wash, the glyph, the words and
    /// both homes.
    fn closed_card_face(
        &self,
        theme: &videorc_kit::tokens::Theme,
        copy: videorc_preview::words::PreviewWords,
        buttons: Option<AnyElement>,
    ) -> impl IntoElement {
        div()
            .size_full()
            .rounded(px(radius::PANEL))
            .bg(hsla(theme.inset))
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(12.))
            .px(px(24.))
            .child(icon(
                IconName::VideoCameraDuotone,
                32.,
                hsla(theme.muted_foreground),
            ))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(4.))
                    .child(
                        div()
                            .text_size(px(14.))
                            .line_height(px(20.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(hsla(theme.foreground))
                            .child(videorc_kit::label::static_text(copy.title)),
                    )
                    .child(
                        div()
                            .type_scale(text::META)
                            .text_color(hsla(theme.muted_foreground))
                            .child(videorc_kit::label::static_text(copy.detail)),
                    ),
            )
            .children(buttons)
    }

    /// `preview-stage.tsx`'s dock control under the video: "Pop out" and
    /// Close while docked; "Show here", Bring to front, Close Preview and
    /// (macOS) Keep on top while the Preview floats; the detached card's
    /// buttons while it is closed or has no native surface (P131). Retry
    /// preview while the open Preview failed (P146) and the permission fix
    /// while it waits for a grant (P133) join the row.
    /// Plan 263 R4: the row under the stage in every Preview state: the
    /// Ring light control at its start, then whatever the dock row (or the
    /// stage buttons) draws, pushed to the end. With the closed card or the
    /// Show stage it holds the Ring light control alone; the Show stage's
    /// column has no gutter, so the row carries its own there.
    fn stage_foot(
        &self,
        preview_replaced: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let end = (!preview_replaced)
            .then(|| self.dock_row(window, cx))
            .flatten();
        div()
            .id("studio-stage-foot")
            .relative()
            .flex()
            .items_center()
            .gap(px(8.))
            .when(preview_replaced, |row| {
                row.px(px(size::GUTTER)).pb(px(size::GUTTER))
            })
            .children(crate::ring_light::studio_control(cx))
            // Plan 269 S2: Focus zoom beside it.
            .children(crate::focus_zoom::studio_control(cx))
            // Plan 274 S2: Point beside them.
            .children(crate::point::studio_control(cx))
            // Plan 283: Blind spots beside them, where it can be drawn.
            .children(crate::blind_spots::studio_control(cx))
            .child(div().flex_1().min_w_0().children(end))
            .children(crate::point::missed_line(cx))
            .into_any_element()
    }

    fn dock_row(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (closed, can_float) = {
            let preview = self.preview.read(cx);
            (preview.is_closed(), preview.can_float())
        };
        if closed && self.closed_card_shown(cx) {
            // The closed card holds its own buttons (`closed_card`).
            return None;
        }
        if closed || !can_float {
            return self.stage_buttons(false, window, cx);
        }
        let fix = self.permission_fix(cx);
        let preview = self.preview.read(cx);
        let theme = theme::resolve(None, window, cx);
        // Secondary's ink (`button.rs`): `secondary_foreground`.
        let secondary_ink = hsla(theme.secondary_foreground);
        let button = match preview.mode() {
            WindowMode::Docked => Button::new("preview-pop-out")
                .variant(ButtonVariant::Secondary)
                .accessibility_label("Pop out")
                // Leading ExternalLinkIcon, then the words (label would draw
                // first, so the icon and the words are both children).
                .child(icon(IconName::ArrowSquareOut, 16., secondary_ink))
                .child("Pop out"),
            WindowMode::Floating => Button::new("preview-stick")
                .label(SHOW_HERE_LABEL)
                .variant(ButtonVariant::Default),
        };
        let floating = preview.mode() == WindowMode::Floating;
        let keep_on_top = preview.keep_on_top();
        let muted = hsla(theme.muted_foreground);
        // P138: while the performance check runs the docked Preview keeps
        // its picture, and the row's start says so (`preview-stage.tsx:397`).
        let checking = (!floating)
            .then(|| self.preview_notes.read(cx).checking())
            .flatten()
            .map(|label| {
                div()
                    .id("preview-checking")
                    .role(Role::Status)
                    .aria_label(label.clone())
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .type_scale(text::META)
                    .text_color(muted)
                    .child(
                        Spinner::new("preview-checking-spinner")
                            .size(14.)
                            .color(theme.muted_foreground)
                            .hidden(true),
                    )
                    .child(div().min_w_0().truncate().child(label))
            });
        // P143: Linux draws this Preview on the CPU (no child surface took
        // it): Electron's Linux words at the row's start, the detail for
        // screen readers (its "Open Preview" is the closed card's advice).
        let on_cpu = (checking.is_none() && preview.runs_on_cpu()).then(|| {
            div()
                .id("preview-runs-on-cpu")
                .role(Role::Status)
                .aria_label(PREVIEW_RUNS_ON_CPU_TITLE)
                .aria_description(PREVIEW_RUNS_ON_CPU_DETAIL)
                .flex_1()
                .min_w_0()
                .type_scale(text::META)
                .text_color(muted)
                .child(div().min_w_0().truncate().child(PREVIEW_RUNS_ON_CPU_TITLE))
        });
        // P146: the open Preview failed ("Preview failed" in the slot) and
        // its native path can be re-armed: Retry preview, outlined as the
        // card's (`preview-stage.tsx:660-663`).
        let failed = matches!(preview.phase(), Phase::Fallback | Phase::Stalled);
        let retry = (failed && preview.can_retry()).then(|| {
            let again = self.preview.clone();
            Button::new("preview-retry")
                .label(RETRY_PREVIEW_LABEL)
                .variant(ButtonVariant::Outline)
                .on_click(move |_, _, cx| {
                    let _ = again.update(cx, |preview, cx| preview.retry(cx));
                })
        });
        // P133: the permission fix, outlined, in the Permissions list's
        // words (`preview-stage.tsx:407-411`, `:599-603`).
        let fix = fix.map(|fix| {
            Button::new("preview-permission-fix")
                .label(fix.label.clone())
                .variant(ButtonVariant::Outline)
                .disabled(self.permission_pending)
                .on_click(
                    cx.listener(move |page, _, _, cx| page.run_permission_fix(fix.clone(), cx)),
                )
        });
        let extras: Vec<Button> = retry.into_iter().chain(fix).collect();
        let entity = self.preview.clone();
        let button = button.on_click(move |_, _, cx| {
            entity.update(cx, |preview, cx| preview.toggle_floating(cx));
        });
        let row = div()
            .flex()
            .flex_wrap()
            .justify_end()
            .items_center()
            .gap(px(8.))
            .children(checking)
            .children(on_cpu);
        let row = if floating {
            // `preview-stage.tsx`'s floating card: Show here, Bring to front
            // (P130), Close Preview (P131), the fix; then "Keep on top of
            // other apps" (P132), on every platform as in Electron. On
            // Wayland, where no app can keep a window on top, it stays off
            // and says why.
            let front = self.preview.clone();
            let shut = self.preview.clone();
            let pin_row = {
                let pin = self.preview.clone();
                let unavailable = crate::platform::current().keep_on_top_unavailable();
                Some(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .child(
                                    videorc_kit::switch::Switch::new("preview-keep-on-top")
                                        .small(true)
                                        .accessibility_label(KEEP_ON_TOP_LABEL)
                                        .checked(keep_on_top && unavailable.is_none())
                                        .disabled(unavailable.is_some())
                                        .on_change(move |on, _, cx| {
                                            pin.update(cx, |preview, cx| {
                                                preview.set_keep_on_top(on, cx)
                                            });
                                        }),
                                )
                                .child(
                                    div()
                                        .type_scale(text::META)
                                        .text_color(muted)
                                        .child(KEEP_ON_TOP_LABEL),
                                ),
                        )
                        .children(unavailable.map(|why| {
                            div()
                                .id("preview-keep-on-top-unavailable")
                                .type_scale(text::META)
                                .text_color(muted)
                                .child(videorc_kit::label::static_text(why))
                        })),
                )
            };
            row.child(button)
                .child(
                    Button::new("preview-bring-to-front")
                        .label(BRING_TO_FRONT_LABEL)
                        .variant(ButtonVariant::Secondary)
                        .on_click(move |_, _, cx| {
                            front.update(cx, |preview, cx| preview.bring_to_front(cx))
                        }),
                )
                .child(
                    Button::new("preview-close")
                        .label(CLOSE_PREVIEW_LABEL)
                        .variant(ButtonVariant::Outline)
                        .on_click(move |_, _, cx| shut.update(cx, |preview, cx| preview.close(cx))),
                )
                .children(extras)
                .children(pin_row)
        } else {
            // The docked frame's row: the fix before Pop out, then Close
            // (P140, `preview-stage.tsx:407-418`): the Preview closes where
            // it is.
            let shut = self.preview.clone();
            row.children(extras).child(button).child(
                Button::new("preview-close-docked")
                    .label(DOCKED_CLOSE_LABEL)
                    .variant(ButtonVariant::Secondary)
                    .on_click(move |_, _, cx| shut.update(cx, |preview, cx| preview.close(cx))),
            )
        };
        Some(row.into_any_element())
    }
}

impl Render for StudioPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = theme::resolve(None, window, cx);
        let border = hsla(theme.border);
        // Known before any layout: a measured width made the first drawing
        // Narrow, and the stage's cap it left behind drew the first picture
        // on screen with a Preview that was too short.
        let layout = StudioLayout::for_width(page_width(window));

        let preview_replaced = self.transport.read(cx).talk_show(cx).preview_replaced;
        // P116: "Preview" heads the stage while it isn't docked (in its own
        // window, closed, or without the native surface); docked, the video
        // is the pane, with no title (`studio-tab.tsx:466-485`).
        let stage_shape = (!preview_replaced).then(|| stage_view(self.preview.read(cx)));
        let preview_docked = stage_shape.as_ref().is_some_and(|view| view.docked);
        let stage = if preview_replaced {
            // P122 / P357: the Show stage replaces the Preview while the room
            // is open; its well keeps its own aspect.
            div()
                .w_full()
                .child(self.show_stage.clone())
                .into_any_element()
        } else {
            // The stage keeps the canvas's footprint at the column's width
            // (`previewFootprintRatio`, `preview-stage.tsx:360`), so the page
            // scrolls under a stage of a known height. It is never taller
            // than the scroll view leaves under the column's gutters, so the
            // docked slot fits whole at the top (Linux hides its child while
            // the slot is not wholly in view). The slot holding the native
            // surface takes the canvas's real aspect at the footprint's full
            // height, centred on the video ground (`preview-stage.tsx:357-370`):
            // a portrait canvas gets a true 9:16 slot, never a squeezed one.
            // Not docked, the stage's card keeps the whole footprint.
            let (aspect, slot_aspect, slot_share) = self.stage_aspect(cx);
            let (slot_aspect, slot_share) = if preview_docked {
                (slot_aspect, slot_share)
            } else {
                (aspect, 1.)
            };
            // Audit U19: once measured, the stage's height is capped so
            // Scenes' first row of cards stays in view under it, and the slot
            // is letterboxed on the video ground. Until then (the first
            // paint) it keeps the footprint, never taller than the view.
            let fit = self
                .stage_measure
                .map(|measure| (measure.width, measure.fit(aspect, slot_aspect)));
            let view_height = f32::from(self.scroll.bounds().size.height);
            let widest =
                (view_height > 0.).then(|| (view_height - 2. * size::GUTTER).max(120.) * aspect);
            let closed_card = self.closed_card(window, cx);
            let has_closed_card = closed_card.is_some();
            let share = match fit {
                Some((width, fit)) if width > 0. => fit.slot_width / width,
                _ => slot_share,
            };
            let corner_ground = stage_corner_ground(share, theme.glass_solid, theme.video_ground);
            let stage_bounds = self.stage_bounds.clone();
            div()
                .flex()
                .justify_center()
                .child(
                    div()
                        .id("studio-preview-stage")
                        .relative()
                        .w_full()
                        .map(|stage| match fit {
                            Some((_, fit)) => stage.h(px(fit.height)),
                            None => stage
                                .when_some(widest, |stage, widest| stage.max_w(px(widest)))
                                .aspect_ratio(aspect),
                        })
                        .flex()
                        .justify_center()
                        .rounded(px(radius::PANEL))
                        // While the closed card owns the stage, skip the dark
                        // video ground and docked slot beneath it so neither
                        // black antialiasing fringes nor a native-view cutout
                        // leak around its rounded corners.
                        .when(!has_closed_card, |stage| {
                            let slot = div().relative().flex_none().map(|slot| match fit {
                                Some((_, fit)) => slot.w(px(fit.slot_width)).h(px(fit.height)),
                                None => slot.w(relative(slot_share)).aspect_ratio(slot_aspect),
                            });
                            stage.bg(hsla(theme.video_ground)).child(
                                slot.child(Preview::docked_slot(&self.preview, corner_ground, cx)),
                            )
                        })
                        // P135: over the slot's "Opening preview…" until the
                        // first frame (`preview-stage.tsx:373-380`).
                        .child(self.preview_startup.clone())
                        // Audit U20: why the scene shows nothing, over the
                        // slot and the startup card, while it does.
                        .child(self.preview_empty.clone())
                        .children(closed_card)
                        // Audit U19: the stage's box, for its cap.
                        .child(
                            canvas(
                                move |bounds, _, _| stage_bounds.set(Some(bounds)),
                                |_, _, _, _| {},
                            )
                            .absolute()
                            .top_0()
                            .left_0()
                            .size_full(),
                        ),
                )
                .into_any_element()
        };
        let title = stage_shape
            .and_then(|view| view.section_title)
            .map(|title| {
                div()
                    .id("studio-preview-title")
                    .role(Role::Heading)
                    .aria_level(2)
                    .aria_label(title)
                    .pb(px(4.))
                    .type_scale(text::SECTION)
                    .text_color(hsla(theme.foreground))
                    .child(title)
            });
        // P117/P118: the degraded preview's alert under the stage, in both
        // shapes; the Show stage has none.
        let health = (!preview_replaced && self.preview_notes.read(cx).has_alert()).then(|| {
            // Below Point's private line, which reaches 16 px down.
            div()
                .when(crate::point::missed_shows(cx), |it| it.pt(px(8.)))
                .child(self.preview_notes.clone())
        });
        let stage_column = div()
            .id("studio-preview-column")
            .flex()
            .flex_col()
            .gap(px(8.))
            // ShowStage is already a padded PanelSection, as in Electron's
            // StudioStagePanel. A second gutter narrows its people rows and
            // truncates guest names beside their badges and controls.
            .when(!preview_replaced, |column| column.p(px(size::GUTTER)))
            .min_w_0()
            .children(title)
            .child(stage)
            // Plan 279 M3: the cameras to cut between, right under the picture.
            .children(
                (!preview_replaced)
                    .then(|| crate::cameras::studio_strip(cx))
                    .flatten(),
            )
            .child(self.stage_foot(preview_replaced, window, cx))
            .children(health);
        // "Session inspector" (P114): cloud resume, the session section,
        // chat, audio, quick settings and takeover, in that order. Open Audio
        // (P172 / P180) brings the Audio section into view: its wrapper
        // carries the probe, the section being another lane's.
        let inspector = div()
            .id("studio-session-inspector")
            // Electron's `<aside aria-label="Session inspector">`.
            .role(Role::Complementary)
            .aria_label("Session inspector")
            .flex()
            .flex_col()
            .min_w_0()
            .child(self.cloud_resume.clone())
            .child(self.session.clone())
            .child(self.chat.clone())
            .child(
                div()
                    .id("studio-audio-reveal")
                    .relative()
                    .child(self.audio.clone())
                    .child(self.reveal_probe(StudioSection::Audio)),
            )
            .child(self.quick_settings.clone())
            .child(self.takeover.clone());
        let transport = self.transport.clone();
        // `StudioDashboardBottomRow` (P273): Scenes, then Soundboard (C3),
        // then Vertical stream, right under the stage. Open Scenes (P283)
        // brings Scenes into view.
        let bottom_row = div()
            .id("studio-dashboard-bottom-row")
            .flex()
            .flex_col()
            .flex_none()
            .child(
                div()
                    .id("studio-scenes-reveal")
                    .relative()
                    .child(self.scenes.clone())
                    .child(self.reveal_probe(StudioSection::Scenes))
                    .children((!preview_replaced).then(|| self.stage_probe(cx))),
            )
            .child(self.soundboard.clone())
            .child(
                div()
                    .id("studio-vertical-stream-reveal")
                    .relative()
                    .child(self.vertical_stream.clone())
                    .child(self.reveal_probe(StudioSection::VerticalStream)),
            );
        let preview_column = div()
            .id("studio-preview-and-scenes")
            .flex()
            .flex_col()
            .min_w_0()
            .child(stage_column)
            .child(bottom_row);

        // The grid is at least the page's height (`min-h-full`,
        // `studio-layout.ts:22`) and grows with its sections; the page
        // scrolls it. Narrow, the transport stays pinned above the scroll
        // unless the preview is docked (`studioTransportRowClass`).
        let pinned = layout.transport_sticky(preview_docked);
        let (pinned_transport, grid) = match layout {
            StudioLayout::Wide => (
                None,
                wide_grid(
                    preview_column.border_color(border),
                    div().child(transport).child(inspector),
                ),
            ),
            StudioLayout::Narrow => {
                let (pinned_transport, scrolled_transport) = if pinned {
                    (Some(transport), None)
                } else {
                    (None, Some(transport))
                };
                (
                    pinned_transport,
                    div()
                        .flex()
                        .flex_col()
                        .w_full()
                        .min_h_full()
                        .children(scrolled_transport)
                        .child(preview_column)
                        .child(inspector.border_t_1().border_color(border)),
                )
            }
        };
        let body = div().flex_1().min_h_0().child(
            ScrollArea::new("studio-scroll")
                .handle(self.scroll.clone())
                .child(grid),
        );

        div()
            .id("studio-page")
            .key_context(KEY_CONTEXT)
            .track_focus(&self.focus)
            .on_action(cx.listener(Self::toggle_record))
            .capture_key_down(cx.listener(|page, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == SPACE {
                    page.space_held = event.is_held;
                }
                let _ = soundboard::handle_key_down(&page.soundboard, event, window, cx);
            }))
            .capture_key_up(cx.listener(|page, event: &KeyUpEvent, _, cx| {
                let _ = soundboard::handle_key_up(&page.soundboard, event, cx);
            }))
            .relative()
            .size_full()
            .flex()
            .flex_col()
            // P395: talk-show host draws nothing; keep it mounted for watches.
            .child(self.talk_show_host.clone())
            .children(pinned_transport)
            .child(body)
    }
}

impl StudioPage {
    /// `room-switch-set` (the cloud-parity smokes): the open room's sounds
    /// through the Soundboard row's toggle; its scenes opt-in, graphics,
    /// avatar and the avatar for guests through the room host, as their
    /// controls switch them.
    pub(crate) fn smoke_room_switch(
        &mut self,
        switch: &str,
        enabled: bool,
        cx: &mut Context<Self>,
    ) -> Result<serde_json::Value, String> {
        match switch {
            "sounds" => self.soundboard.update(cx, |soundboard, cx| {
                soundboard.smoke_set_room_sounds(enabled, cx)
            }),
            "scenes" => Ok(self.talk_show_host.update(cx, |host, cx| {
                host.set_scenes_enabled(enabled, cx);
                serde_json::json!({ "enabled": host.scenes_enabled() })
            })),
            "graphics" | "avatar" => Ok(self.talk_show_host.update(cx, |host, cx| {
                let graphics = (switch == "graphics").then_some(enabled);
                let avatar = (switch == "avatar").then_some(enabled);
                host.set_room_presentation(graphics, avatar, cx);
                serde_json::json!({ "enabled": enabled })
            })),
            "avatarGuests" => Ok(self.talk_show_host.update(cx, |host, cx| {
                host.set_avatar_guests(enabled, cx);
                serde_json::json!({ "enabled": enabled })
            })),
            other => Err(format!("No room switch is called {other:?}.")),
        }
    }

    /// Debug-only parity seed (`studio-room-picker-parity-seed`): seeds or
    /// clears synthetic Room sounds and Room audio routing controls.
    #[cfg(debug_assertions)]
    pub(crate) fn smoke_seed_room_audio(
        &mut self,
        aux: Option<videorc_app_core::soundboard::RoomAux>,
        routing: Option<videorc_app_core::soundboard::RoomAudioRouting>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.soundboard.update(cx, |soundboard, cx| {
            soundboard.smoke_seed_room_audio(aux, routing, window, cx);
        });
    }

    /// Debug-only parity seed (`studio-room-picker-parity-seed`): seeds or
    /// clears synthetic `sources.devices` and `sources.devices_known`.
    #[cfg(debug_assertions)]
    pub(crate) fn smoke_seed_devices(
        &self,
        override_devices: Option<(bool, Vec<videorc_protocol::Device>)>,
        cx: &gpui::App,
    ) {
        self.soundboard
            .read(cx)
            .smoke_seed_devices(override_devices);
    }

    #[cfg(debug_assertions)]
    pub(crate) fn smoke_set_live_session_for_stop_test(&self, live: bool, cx: &gpui::App) {
        self.soundboard
            .read(cx)
            .smoke_set_live_session_for_stop_test(live);
    }
}

/// Colour painted around the docked slot's rounded corners on macOS: the page
/// ground when the slot fills the stage, or the stage's dark video ground when
/// a portrait slot is pillarboxed inside the 16:9 stage.
fn stage_corner_ground(
    slot_share: f32,
    page_ground: videorc_kit::tokens::Color,
    video_ground: videorc_kit::tokens::Color,
) -> videorc_kit::tokens::Color {
    if slot_share < 1.0 {
        video_ground
    } else {
        page_ground
    }
}

/// How a stage button's shortcut reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StageShortcut {
    /// The kit's grey keycap (Secondary and Outline).
    Keycap,
    /// A chip in the filled button's own ink on a faint fill of it
    /// ([`ShortcutKeys::on_filled`]).
    OnFilled(Color),
    /// Plain keys in the button's own ink, straight on its plate.
    Text(Color),
}

/// How a stage button's shortcut reads. Inside the filled Default (chrome
/// primary) button the chip takes the fill's own ink: the grey keycap's
/// `muted_foreground` reads at about 1.6:1 on the dark look's silver fill
/// (#3078). Under a Windows contrast theme the plate is `ButtonFace` and its
/// ink `ButtonText`, a pair the user may have edited down to the edge of
/// 4.5:1, and the chip's 10 % ink tint takes it under (black with a grey
/// `#777777` ink: 4.69:1 to about 4.37:1). There the keys are plain text in
/// the button's ink on the untinted plate, as Windows prints an accelerator:
/// they read exactly as well as the button's own words. Secondary and
/// Outline keep the keycap.
fn stage_shortcut_look(look: ButtonLook, theme: &Theme, forced: bool) -> StageShortcut {
    match look {
        ButtonLook::Primary if forced => StageShortcut::Text(theme.chrome_fill_ink),
        ButtonLook::Primary => StageShortcut::OnFilled(theme.chrome_fill_ink),
        ButtonLook::Secondary | ButtonLook::Outline => StageShortcut::Keycap,
    }
}

#[cfg(test)]
mod stage_shortcut_tests {
    use super::{StageShortcut, stage_shortcut_look};
    use videorc_app_core::studio::screen_views::ButtonLook;
    use videorc_kit::theme::{SystemColors, contrast_ratio, forced_theme};
    use videorc_kit::tokens::{DARK, DARK_INCREASE_CONTRAST, LIGHT, LIGHT_INCREASE_CONTRAST};

    #[test]
    fn the_filled_button_chip_takes_the_chrome_fill_ink_in_every_look() {
        for theme in [
            &DARK,
            &LIGHT,
            &DARK_INCREASE_CONTRAST,
            &LIGHT_INCREASE_CONTRAST,
        ] {
            assert_eq!(
                stage_shortcut_look(ButtonLook::Primary, theme, false),
                StageShortcut::OnFilled(theme.chrome_fill_ink)
            );
            assert_eq!(
                stage_shortcut_look(ButtonLook::Secondary, theme, false),
                StageShortcut::Keycap
            );
            assert_eq!(
                stage_shortcut_look(ButtonLook::Outline, theme, false),
                StageShortcut::Keycap
            );
        }
    }

    /// The review's palette: a black `ButtonFace` with `#777777` for both
    /// `ButtonText` and `WindowText`. The keys keep the button's ink on its
    /// untinted plate, so they hold the 4.5:1 the palette gives its words.
    #[test]
    fn a_contrast_theme_keeps_the_button_ink_on_its_untinted_plate() {
        let palette = SystemColors {
            window: 0x0000_00ff,
            window_text: 0x7777_77ff,
            highlight: 0x1aeb_ffff,
            highlight_text: 0x0000_00ff,
            hotlight: 0x8080_ffff,
            button_face: 0x0000_00ff,
            button_text: 0x7777_77ff,
        };
        let theme = forced_theme(&palette);
        let StageShortcut::Text(ink) = stage_shortcut_look(ButtonLook::Primary, &theme, true)
        else {
            panic!("a contrast theme draws the filled button's keys as text");
        };
        assert_eq!(ink, palette.button_text);
        assert_eq!(theme.chrome_fill_flat, palette.button_face);
        assert!(contrast_ratio(theme.chrome_fill_flat, ink) >= 4.5);
        for look in [ButtonLook::Secondary, ButtonLook::Outline] {
            assert_eq!(
                stage_shortcut_look(look, &theme, true),
                StageShortcut::Keycap
            );
        }
    }
}

#[cfg(test)]
mod stage_corner_tests {
    use super::stage_corner_ground;
    use videorc_kit::tokens::{DARK, LIGHT};

    #[test]
    fn landscape_slot_uses_page_ground_and_portrait_slot_uses_video_ground() {
        assert_eq!(
            stage_corner_ground(1.0, LIGHT.glass_solid, LIGHT.video_ground),
            LIGHT.glass_solid
        );
        assert_eq!(
            stage_corner_ground(1.0, DARK.glass_solid, DARK.video_ground),
            DARK.glass_solid
        );
        assert_eq!(
            stage_corner_ground(0.32, LIGHT.glass_solid, LIGHT.video_ground),
            LIGHT.video_ground
        );
    }
}

#[cfg(test)]
mod first_drawing_tests {
    use std::cell::Cell;
    use std::rc::Rc;

    use gpui::{
        Context, IntoElement, Render, TestAppContext, Window, canvas, div, prelude::*, px, size,
    };
    use videorc_kit::PanelSection;
    use videorc_kit::page::{SHELL_SIDEBAR, page_width};

    use super::layout::{StudioLayout, preview_content_width};
    use super::wide_grid;

    /// The width a section under the Preview has, per drawing: what the page
    /// expected before the layout, and what the layout gave.
    type Widths = Rc<Cell<Option<(f32, f32)>>>;

    struct Columns {
        first: Widths,
    }

    impl Render for Columns {
        fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let page = page_width(window);
            assert_eq!(StudioLayout::for_width(page), StudioLayout::Wide);
            let expected = preview_content_width(page);
            let first = self.first.clone();
            let row = div().relative().w_full().h(px(20.)).child(
                canvas(
                    move |bounds, _, _| {
                        if first.get().is_none() {
                            first.set(Some((expected, f32::from(bounds.size.width))));
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            );
            div()
                .flex()
                .size_full()
                .child(div().w(px(SHELL_SIDEBAR)).flex_none())
                .child(
                    div().flex_1().min_w_0().child(wide_grid(
                        div()
                            .flex()
                            .flex_col()
                            .min_w_0()
                            .child(PanelSection::new("row").child(row)),
                        div(),
                    )),
                )
        }
    }

    /// 25 Dec 2026: the page learned its width only from its first drawing,
    /// so that one was Narrow, and the first picture on screen had a Preview
    /// 50 px too short.
    #[gpui::test]
    fn the_first_drawing_knows_the_layout_and_the_cards_row(cx: &mut TestAppContext) {
        cx.update(videorc_kit::init);
        for width in [960., 1180., 1181., 1920.] {
            let first = Widths::default();
            let seen = first.clone();
            cx.open_window(size(px(width), px(780.)), move |_, _| Columns { first });
            let (expected, drawn) = seen.get().expect("the row was drawn");
            assert!(
                (expected - drawn).abs() < 0.5,
                "{width}: {expected}, {drawn}"
            );
        }
    }
}
