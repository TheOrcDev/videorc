//! Quick settings (`quick-settings.tsx`, P248–P263): the Studio inspector's
//! Camera / Captions / Chat mirrors. Words and state come from app-core
//! `sources_section` and `camera_background_view` (the same Background
//! rules Scene ⌘3 already draws). This module draws them and calls the
//! Studio; the Background popover body lives in [`super::background`].

use std::sync::Arc;

use crate::app::bundled_backgrounds::camera_images;
use gpui::{
    AnyElement, Context, EventEmitter, RenderImage, Role, SharedString, Task, Window, div,
    prelude::*, px,
};
use tokio::sync::watch;
use videorc_app_core::chat::LiveChat;
use videorc_app_core::chat::view::{ChatSeenMark, chat_new_since_seen};
use videorc_app_core::desktop::permissions::PermissionPlatform;
use videorc_app_core::nav::PageId;
use videorc_app_core::studio::HealthTelemetry;
use videorc_app_core::studio::camera_background_art::current_art;
use videorc_app_core::studio::camera_background_frames::{
    POLL_INTERVAL, bgra_from_bmp, poll_camera_frame,
};
use videorc_app_core::studio::camera_background_view::{
    CHOOSE_IMAGE_DESCRIPTION, CHOOSE_IMAGE_EMPTY, CHOOSE_IMAGE_TITLE, ChoiceId, ChoicesInput,
    DONE_LABEL, LABEL as BACKGROUND_LABEL, OPEN_IMAGES_LABEL, POPOVER_IMAGES, background_for,
    background_for_choice, choices, effects_lock, images_picked_first,
};
use videorc_app_core::studio::live_sources::{SwitchStatusLine, copy as live_copy};
use videorc_app_core::studio::room_frames::{FrameCursor, FramePoll};
use videorc_app_core::studio::session::session_is_live;
use videorc_app_core::studio::source_selection::{PICKER_NONE_VALUE, PickerView, SourceKind};
use videorc_app_core::studio::sources_section::{
    SourcesExtras, SourcesSectionView, copy as section_copy,
};
use videorc_app_core::{ConnectionState, StudioSnapshot};
use videorc_kit::alert::{Alert, AlertVariant};
use videorc_kit::button::{Button, ButtonSize, ButtonVariant};
use videorc_kit::dialog::{Dialog, DialogHandle, DialogSize};
use videorc_kit::empty::Empty;
use videorc_kit::icon::{IconName, icon};
use videorc_kit::label::static_text_with_id;
use videorc_kit::list_row::GroupedList;
use videorc_kit::navigable_row::NavigableRow;
use videorc_kit::panel_section::PanelSection;
use videorc_kit::popover::Popover;
use videorc_kit::select::Select;
use videorc_kit::shortcut_keys::ShortcutKeys;
use videorc_kit::theme::{self, TypeScale, hsla};
use videorc_kit::tokens::{Theme, size, text};

use super::background::{image_tiles, picker_body, thumbnail};
use super::transport::{AppStudio, OpenPage};
use crate::app::shell::until_next_clock_tick;
use crate::screens::chat_media::release_render_image;
use crate::screens::stream_manager::window as stream_manager;

/// Indent under the Camera row (`pl-9.5` ≈ 38 px).
const FOOTER_INDENT_PX: f32 = 38.;

/// `InspectorRow`'s label column (`w-22`).
const ROW_LABEL_PX: f32 = 88.;

fn runtime_platform() -> &'static str {
    match PermissionPlatform::current() {
        PermissionPlatform::MacOs => "darwin",
        PermissionPlatform::Windows => "win32",
        PermissionPlatform::Other => "linux",
    }
}

fn fill_select(id: &'static str, picker: &PickerView, disabled: bool) -> Select {
    let selected = picker
        .items
        .iter()
        .find(|item| item.selected && item.heading.is_empty())
        .map(|item| item.value.clone());
    let mut select = Select::new(id)
        .placeholder(if picker.placeholder {
            picker.label.clone()
        } else {
            "Choose…".to_string()
        })
        .disabled(disabled)
        .accessibility_label(section_copy::CAMERA)
        .value(selected.map(SharedString::from));
    for item in &picker.items {
        if !item.heading.is_empty() {
            continue;
        }
        if item.disabled && !item.selected {
            continue;
        }
        select = select.option(item.value.clone(), item.label.clone());
    }
    select
}

/// What the Chat row reads of the chat. The chat itself is never kept here:
/// a second holder makes every message copy the whole list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ChatDoor {
    has_chat: bool,
    new_count: usize,
}

impl ChatDoor {
    /// `useChatNewCount`: nothing is new while the Stream Manager shows it.
    fn of(chat: &LiveChat, seen: Option<&ChatSeenMark>, showing: bool) -> Self {
        Self {
            has_chat: chat.session_id.is_some() && !chat.providers.is_empty(),
            new_count: if showing {
                0
            } else {
                chat_new_since_seen(chat, seen)
            },
        }
    }

    /// Only the number grew: that can wait for the clock.
    fn only_more_than(self, before: Self) -> bool {
        self.has_chat == before.has_chat && self.new_count > before.new_count
    }
}

fn section_view(
    snapshot: &StudioSnapshot,
    telemetry: &HealthTelemetry,
    door: ChatDoor,
) -> SourcesSectionView {
    SourcesSectionView::from_snapshot(
        snapshot,
        telemetry,
        &SourcesExtras {
            chat_on_air: session_is_live(&snapshot.session.status) && door.has_chat,
            chat_new_count: door.new_count,
            images: &camera_images(&snapshot.background_registry),
            platform: Some(runtime_platform()),
        },
    )
}

/// The Chat row's value and its hint (plan 213 B1, `ChatDoorRow`): "3 new"
/// while a livestream with chat is on air; else where chat is, "In Stream
/// Manager", with its key as a chip after the words (`chat_row`, the UI
/// audit's U14: never the window's name and key glued as one value). The
/// hint, on hover, says what a press does, "Open Stream Manager". It never
/// repeats the chip's key: GPUI opens a tooltip at the pointer, so in the
/// inspector's right-hand column it opened over the chip that already said
/// it (the keycap sweep after the Scene section's Hide screen, 2026-12-20).
/// The bool says whether the row shows the key chip.
fn chat_door_value(new_label: Option<&str>) -> (String, String, bool) {
    let open = section_copy::OPEN_STREAM_MANAGER.to_string();
    match new_label {
        Some(new_label) => (new_label.to_string(), open, false),
        None => (section_copy::IN_STREAM_MANAGER.to_string(), open, true),
    }
}

/// The Chat row (`ChatDoorRow`): a text value with the key as the row's own
/// chip, so the row's rule holds: "Chat" and the chip keep their width and
/// the words give way with an ellipsis (W200: as a composed control it kept
/// its width and "Chat" read ".." beside Windows' longer "Ctrl+Shift+J" in
/// the 320 px inspector). The accelerator is `door.accelerator`, as
/// Electron prints it: the menu's binding sits behind the shell's modal
/// gate, which the keymap only reports to a focused view.
fn chat_door_row(
    new_label: Option<&str>,
    accelerator: &'static str,
    ink: gpui::Hsla,
) -> NavigableRow {
    let (value, hint, keys) = chat_door_value(new_label);
    NavigableRow::new("quick-settings-chat", section_copy::CHAT, value)
        .when(keys, |row| {
            row.keys(
                div()
                    .flex_none()
                    .debug_selector(|| "quick-settings-chat-keys".into())
                    .child(ShortcutKeys::accelerator(accelerator).id("quick-settings-chat-keys")),
            )
        })
        .hint([hint])
        .icon(icon(IconName::ChatCircle, 16., ink))
}

/// The polls between two checks that the popover is still drawn (about 2 s).
const VIEWER_SEEN_TICKS: u32 = 13;

/// The Background popover's "What viewers see" while it is open: the
/// camera's newest processed frame and the task that polls for it.
struct ViewerFeed {
    /// The frame shown, with its place in the stream; none until one arrives
    /// and after the camera has none.
    frame: Option<(FrameCursor, Arc<RenderImage>)>,
    /// Dropped with the feed, which stops the polling.
    task: Task<()>,
}

/// One poll, read off the main thread: a new frame is decoded there.
pub(crate) enum ViewerPoll {
    Frame(FrameCursor, Arc<RenderImage>),
    /// No camera frame: back to the pick's picture.
    Empty,
    Unchanged,
}

/// The poll's BMP as a picture GPUI draws (BGRA, mirrored like the outputs).
pub(crate) fn viewer_poll(poll: FramePoll, mirror: bool) -> ViewerPoll {
    match poll {
        FramePoll::Frame { cursor, bmp } => bgra_from_bmp(&bmp, mirror)
            .and_then(|frame| image::RgbaImage::from_raw(frame.width, frame.height, frame.pixels))
            .map_or(ViewerPoll::Unchanged, |pixels| {
                ViewerPoll::Frame(
                    cursor,
                    Arc::new(RenderImage::new(vec![image::Frame::new(pixels)])),
                )
            }),
        FramePoll::Empty => ViewerPoll::Empty,
        // A refused poll keeps the last frame, and is asked again.
        FramePoll::Unchanged | FramePoll::Refused { .. } => ViewerPoll::Unchanged,
    }
}

/// The Studio inspector's Quick settings (no heading: the rows name themselves).
pub struct QuickSettingsSection {
    studio: Arc<AppStudio>,
    runtime: tokio::runtime::Handle,
    view: SourcesSectionView,
    door: ChatDoor,
    /// The newest message when the Stream Manager last came or went; none
    /// before that.
    seen: Option<ChatSeenMark>,
    /// The Stream Manager is on screen.
    showing: bool,
    popover_open: bool,
    /// The popover's live picture: there only while the popover is drawn.
    viewer: Option<ViewerFeed>,
    /// The popover's body was drawn since the feed last checked.
    viewer_seen: bool,
    choose_image: DialogHandle,
}

impl EventEmitter<OpenPage> for QuickSettingsSection {}

impl QuickSettingsSection {
    pub fn new(
        studio: Arc<AppStudio>,
        runtime: tokio::runtime::Handle,
        mut snapshot: watch::Receiver<StudioSnapshot>,
        mut telemetry: watch::Receiver<HealthTelemetry>,
        mut live_chat: watch::Receiver<LiveChat>,
        cx: &mut Context<Self>,
    ) -> Self {
        let health = telemetry.borrow().clone();
        let showing = stream_manager::showing(cx);
        let door = ChatDoor::of(&live_chat.borrow_and_update(), None, showing);
        stream_manager::on_showing(cx, |section, cx| {
            let showing = stream_manager::showing(cx);
            if section.showing != showing {
                section.showing = showing;
                section.mark_seen(cx);
            }
        });
        let snap = snapshot.borrow().clone();
        let view = section_view(&snap, &health, door);
        crate::cameras::on_background_limits(cx, |_, cx| cx.notify());
        cx.spawn(async move |this, cx| {
            // A number that grew moves with the on-air clock, which draws the
            // window once a second anyway: moved with every message, a busy
            // chat drew it ten times a second.
            let mut clock: Option<Task<()>> = None;
            loop {
                let clock_turns = async {
                    match clock.as_mut() {
                        Some(turn) => turn.await,
                        None => std::future::pending().await,
                    }
                };
                let (open, chat_changed, turned) = tokio::select! {
                    changed = snapshot.changed() => (changed.is_ok(), false, false),
                    changed = telemetry.changed() => (changed.is_ok(), false, false),
                    changed = live_chat.changed() => (changed.is_ok(), true, false),
                    () = clock_turns => (true, true, true),
                };
                if !open {
                    break;
                }
                if turned {
                    clock = None;
                }
                // The telemetry wakes this ~12 times a second at idle: read
                // the snapshot and the telemetry through borrows (no deep
                // clones; nothing awaits while they are held), and count the
                // chat only when it is what changed.
                let alive = this.update(cx, |section, cx| {
                    if chat_changed {
                        let chat = live_chat.borrow_and_update();
                        let door = ChatDoor::of(&chat, section.seen.as_ref(), section.showing);
                        if turned || !door.only_more_than(section.door) {
                            section.door = door;
                        } else if clock.is_none() {
                            let started_at = snapshot.borrow().session.status.started_at.clone();
                            let wait =
                                until_next_clock_tick(started_at.as_deref(), chrono::Utc::now());
                            clock = Some(cx.background_executor().timer(wait));
                        }
                    }
                    let next = section_view(
                        &snapshot.borrow_and_update(),
                        &telemetry.borrow_and_update(),
                        section.door,
                    );
                    if section.view != next {
                        if next.camera.background.is_none() && section.popover_open {
                            section.popover_open = false;
                            if let Some(feed) = section.viewer.take()
                                && let Some((_, frame)) = feed.frame
                            {
                                release_render_image(frame, cx);
                            }
                        }
                        section.view = next;
                        cx.notify();
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        })
        .detach();
        Self {
            studio,
            runtime,
            view,
            door,
            seen: None,
            showing,
            popover_open: false,
            viewer: None,
            viewer_seen: false,
            choose_image: DialogHandle::new(false),
        }
    }

    /// Opens or closes the Background popover. Closing it stops the live
    /// picture's polling and drops its frame.
    fn set_popover_open(&mut self, open: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.popover_open = open;
        // The taken feed drops with its `task` either way: the polling stops.
        if !open
            && let Some(feed) = self.viewer.take()
            && let Some((_, frame)) = feed.frame
        {
            cx.drop_image(frame, Some(window));
        }
        cx.notify();
    }

    /// Starts the live picture's polling when the popover's body is drawn
    /// (`CameraBackgroundViewer` polls only while mounted): one poll every
    /// 150 ms, the newest frame kept. A failed poll is asked again on the
    /// next tick and the last frame stays; no toast, no error. It stops when
    /// the popover closes ([`Self::set_popover_open`]) and, about 2 s after
    /// the body was last drawn, by itself (the page left with it open).
    fn ensure_viewer(&mut self, cx: &mut Context<Self>) {
        self.viewer_seen = true;
        if self.viewer.is_some() {
            return;
        }
        let studio = self.studio.clone();
        let runtime = self.runtime.clone();
        let task = cx.spawn(async move |this, cx| {
            let mut ticks = 0;
            loop {
                // What to ask after, and which way round the camera is.
                let Ok(Some((after, mirror))) = this.update(cx, |section, _| {
                    let feed = section.viewer.as_ref().filter(|_| section.popover_open)?;
                    let after = feed.frame.as_ref().map(|(cursor, _)| cursor.clone());
                    let mirror = section
                        .studio
                        .watch()
                        .borrow()
                        .settings
                        .capture
                        .layout
                        .camera_mirror;
                    Some((after, mirror))
                }) else {
                    break;
                };
                if let ConnectionState::Connected { ready, .. } = studio.backend().current_state() {
                    let (port, token) = (ready.port, ready.token.clone());
                    let job = runtime.spawn(async move {
                        poll_camera_frame(port, &token, after.as_ref())
                            .await
                            .map(|poll| viewer_poll(poll, mirror))
                    });
                    if let Ok(Ok(poll)) = job.await
                        && this
                            .update(cx, |section, cx| section.take_viewer_poll(poll, cx))
                            .is_err()
                    {
                        return;
                    }
                }
                cx.background_executor().timer(POLL_INTERVAL).await;
                ticks += 1;
                if ticks % VIEWER_SEEN_TICKS == 0 {
                    // Ask for a draw; a popover still on screen answers
                    // (`viewer_seen`) before the next check.
                    let Ok(seen) = this.update(cx, |section, cx| {
                        let seen = std::mem::take(&mut section.viewer_seen);
                        cx.notify();
                        seen
                    }) else {
                        return;
                    };
                    if !seen {
                        break;
                    }
                }
            }
            // The popover is closed or no longer drawn: the feed and its
            // frame go. This task is the feed's own, so it is let go of
            // rather than cancelled from inside itself.
            let _ = this.update(cx, |section, cx| {
                if let Some(feed) = section.viewer.take() {
                    if let Some((_, frame)) = feed.frame {
                        release_render_image(frame, cx);
                    }
                    feed.task.detach();
                    cx.notify();
                }
            });
        });
        self.viewer = Some(ViewerFeed { frame: None, task });
    }

    /// Keeps a poll's answer: the newer frame (the one before it leaves the
    /// GPU), or none when the camera has no frame.
    fn take_viewer_poll(&mut self, poll: ViewerPoll, cx: &mut Context<Self>) {
        let Some(feed) = self.viewer.as_mut() else {
            return;
        };
        let before = match poll {
            ViewerPoll::Frame(cursor, frame) => feed.frame.replace((cursor, frame)),
            ViewerPoll::Empty => match feed.frame.take() {
                Some(before) => Some(before),
                None => return,
            },
            ViewerPoll::Unchanged => return,
        };
        if let Some((_, before)) = before {
            release_render_image(before, cx);
        }
        cx.notify();
    }

    fn select_camera(&self, value: String) {
        let studio = self.studio.clone();
        let picked = (value != PICKER_NONE_VALUE).then_some(value);
        self.runtime.spawn(async move {
            let result = studio
                .select_source_device(SourceKind::Camera, picked.as_deref())
                .await;
            eprintln!("[videorc-app] Quick settings camera: {result:?}");
        });
    }

    fn choose_background(&self, choice: ChoiceId) {
        let snapshot = self.studio.watch().borrow().clone();
        let camera_id = snapshot.settings.capture.sources.camera_id.clone();
        let current = background_for(
            snapshot.settings.studio.get("cameraBackgrounds"),
            camera_id.as_deref(),
            snapshot.settings.capture.camera_name.as_deref(),
            &snapshot.sources.devices.devices,
        );
        let next = background_for_choice(&current, &choice);
        let studio = self.studio.clone();
        self.runtime.spawn(async move {
            let ok = studio.apply_camera_background(&next).await;
            eprintln!("[videorc-app] Quick settings background: {ok}");
        });
    }

    fn open_stream_manager(&mut self, cx: &mut Context<Self>) {
        self.mark_seen(cx);
        stream_manager::show(cx);
    }

    /// The Stream Manager came or went: what is in the chat now is seen.
    fn mark_seen(&mut self, cx: &mut Context<Self>) {
        {
            let live_chat = self.studio.live_chat();
            let chat = live_chat.borrow();
            self.seen = Some(ChatSeenMark::of(&chat));
            self.door = ChatDoor::of(&chat, self.seen.as_ref(), self.showing);
        }
        let snap = self.studio.watch().borrow().clone();
        let telemetry = self.studio.telemetry_now();
        self.view = section_view(&snap, &telemetry, self.door);
        cx.notify();
    }

    fn retry_camera_status(&self) {
        let studio = self.studio.clone();
        self.runtime.spawn(async move {
            studio.refresh_live_sources().await;
        });
    }

    fn camera_status_line(
        &self,
        status: &SwitchStatusLine,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let muted = hsla(t.muted_foreground);
        div()
            .id("quick-settings-camera-status")
            .role(Role::Status)
            .px(px(12.))
            .pb(px(8.))
            .pl(px(FOOTER_INDENT_PX))
            .flex()
            .flex_col()
            .items_start()
            .gap(px(4.))
            .type_scale(text::META)
            .text_color(muted)
            .child(div().min_w_0().child(static_text_with_id(
                "quick-settings-camera-status-text",
                status.message.clone(),
            )))
            .when(status.check_again, |row| {
                row.child(
                    Button::new("quick-settings-camera-check-again")
                        .variant(ButtonVariant::Outline)
                        .size(ButtonSize::Xs)
                        .label(live_copy::CHECK_AGAIN)
                        .on_click(cx.listener(|section, _, _, _| section.retry_camera_status())),
                )
            })
            .into_any_element()
    }

    fn footer_line(
        &self,
        id: &'static str,
        mark: Option<(IconName, bool)>,
        words: String,
        t: &Theme,
    ) -> AnyElement {
        let muted = hsla(t.muted_foreground);
        let mut row = div()
            .px(px(12.))
            .pb(px(8.))
            .pl(px(FOOTER_INDENT_PX))
            .flex()
            .items_start()
            .gap(px(6.))
            .type_scale(text::META)
            .text_color(muted);
        if let Some((name, warning)) = mark {
            let color = if warning { hsla(t.warning) } else { muted };
            row = row.child(icon(name, 14., color));
        }
        row.child(div().min_w_0().child(static_text_with_id(id, words)))
            .into_any_element()
    }

    fn camera_block(&self, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let camera = &self.view.camera;
        let muted = hsla(t.muted_foreground);
        let ghost = hsla(t.foreground);
        let disabled = camera.row.disabled_reason.is_some();
        let entity = cx.entity().downgrade();

        // `trigger="inline"` (`quick-settings.tsx:92-111`): the row's value,
        // borderless and right-aligned, its list 288 px at the end.
        let picker = fill_select("quick-settings-camera", &camera.row.picker, disabled)
            .inline(true)
            .on_change(move |value, _, cx| {
                let _ = entity.update(cx, |section, _| {
                    section.select_camera(value.to_string());
                });
            });

        let open = cx.listener(|_, _, _, cx| cx.emit(OpenPage::of(PageId::Sources)));
        // `InspectorRow`: `min-h-row py-0.5 pr-1 pl-3 gap-2.5`, the label
        // `text-sm text-muted-foreground` in its `w-22` column.
        let mut column = div().flex().flex_col().child(
            div()
                .flex()
                .min_h(px(size::ROW))
                .items_center()
                .gap(px(10.))
                .py(px(2.))
                .pl(px(12.))
                .pr(px(4.))
                .child(icon(IconName::VideoCamera, 16., muted))
                .child(
                    div()
                        .w(px(ROW_LABEL_PX))
                        .flex_none()
                        .truncate()
                        .text_size(px(14.))
                        .line_height(px(20.))
                        .text_color(muted)
                        .child(section_copy::CAMERA),
                )
                .child(div().min_w_0().flex_1().flex().justify_end().child(picker))
                .child(
                    Button::new("quick-settings-open-sources")
                        .variant(ButtonVariant::Ghost)
                        .size(ButtonSize::IconXs)
                        .accessibility_label(camera.open_label)
                        .tooltip(camera.open_label)
                        .child(icon(IconName::GearSix, 16., ghost))
                        .on_click(open),
                ),
        );
        if let Some(status) = &camera.row.status {
            column = column.child(self.camera_status_line(status, t, cx));
        }
        if let Some(stand_in) = &camera.row.stand_in {
            column = column.child(self.footer_line(
                "quick-settings-camera-stand-in",
                None,
                stand_in.clone(),
                t,
            ));
        }
        if camera.background.is_some() {
            column = column.child(self.background_line(t, cx));
        }
        if let Some(notice) = camera.background_cover {
            column = column.child(
                div().px(px(12.)).pt(px(6.)).pb(px(4.)).child(
                    Alert::new("quick-settings-camera-background-cover")
                        .variant(AlertVariant::Warning)
                        .title(notice.title)
                        .description(notice.description)
                        .action(
                            Button::new("quick-settings-camera-background-turn-off")
                                .label(notice.action_label)
                                .size(ButtonSize::Xs)
                                .variant(ButtonVariant::Outline)
                                .on_click(cx.listener(|section, _, _, cx| {
                                    section.choose_background(ChoiceId::Off);
                                    cx.notify();
                                })),
                        ),
                ),
            );
        }
        if let Some(stage) = &camera.background_stage {
            column = column.child(self.footer_line(
                "quick-settings-camera-background-stage",
                Some((IconName::Warning, true)),
                stage.clone(),
                t,
            ));
        }
        if let Some(effect) = camera.system_effect {
            column = column.child(self.footer_line(
                "quick-settings-camera-system-effect",
                Some((IconName::Info, false)),
                effect.to_string(),
                t,
            ));
        }
        column.into_any_element()
    }

    fn background_line(&self, _t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let Some(line) = self.view.camera.background.clone() else {
            return div().into_any_element();
        };
        let open = self.popover_open;
        let trigger_value = SharedString::from(line.value_label.clone());
        let entity = cx.entity().downgrade();
        let content_entity = entity.clone();
        let background = line.background.clone();
        let choice = line.choice.clone();
        // The trigger's picture: the Orc over the current pick.
        let art = current_art(line.choice.as_ref(), || {
            camera_images(&self.studio.background_registry())
        });

        Popover::new("quick-settings-background")
            .open(open)
            .width(320.)
            .on_open_change(move |now, window, cx| {
                let _ = entity.update(cx, |section, cx| {
                    section.set_popover_open(now, window, cx);
                });
            })
            .trigger_with(move |_expanded, window, app| {
                let theme = theme::resolve(None, window, app);
                NavigableRow::new(
                    "quick-settings-background-trigger",
                    BACKGROUND_LABEL,
                    trigger_value.clone(),
                )
                .leading(thumbnail(&art, theme))
                .on_navigate(|_, _, _| {})
            })
            .content(move |window, cx| {
                content_entity
                    .update(cx, |section, cx| {
                        section.popover_content(&background, choice.as_ref(), window, cx)
                    })
                    .unwrap_or_else(|_| div().into_any_element())
            })
            .into_any_element()
    }

    fn popover_content(
        &mut self,
        background: &serde_json::Value,
        selected: Option<&ChoiceId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = theme::resolve(None, window, cx);
        // P257: the live "What viewers see", only while this body is drawn.
        if self.popover_open {
            self.ensure_viewer(cx);
        }
        let frame = self
            .viewer
            .as_ref()
            .and_then(|feed| feed.frame.as_ref())
            .map(|(_, frame)| frame.clone());
        let (camera_selected, effects_lock) = self.background_state();
        let images = camera_images(&self.studio.background_registry());
        let picked = match selected {
            Some(ChoiceId::Image(id)) => Some(id.as_str()),
            _ => None,
        };
        let shown = images_picked_first(&images, picked);
        let tiles = choices(&ChoicesInput {
            images: &shown,
            camera_selected,
            effects_lock,
            platform: Some(runtime_platform()),
            image_limit: Some(POPOVER_IMAGES),
        });
        let choose_entity = cx.entity().downgrade();
        let image_entity = choose_entity.clone();
        let settings_entity = choose_entity.clone();
        picker_body(
            background,
            &tiles,
            selected,
            frame,
            t,
            move |choice, _, cx| {
                let _ = choose_entity.update(cx, |section, cx| {
                    // Stays open, as in Electron: "What viewers see" shows the
                    // new pick at once and a second tile can follow.
                    section.choose_background(choice);
                    cx.notify();
                });
            },
            move |window, cx| {
                let _ = image_entity.update(cx, |section, cx| {
                    section.set_popover_open(false, window, cx);
                    section.choose_image.open(window, cx);
                    cx.notify();
                });
            },
            move |window, cx| {
                let _ = settings_entity.update(cx, |section, cx| {
                    section.set_popover_open(false, window, cx);
                    // Scene page is Background's home (Electron
                    // `openSceneBackground`, P575).
                    cx.emit(OpenPage::scene_background());
                });
            },
        )
    }

    /// Whether a camera is selected, and why it can't get an effect now.
    fn background_state(&self) -> (bool, Option<&'static str>) {
        let camera = self
            .studio
            .watch()
            .borrow()
            .settings
            .capture
            .sources
            .camera_id
            .clone();
        let room = videorc_app_core::studio::screen_views::talk_show_room(
            self.studio.cloud_now().status.as_ref(),
        );
        let limit = crate::cameras::background_limit(camera.as_deref());
        (camera.is_some(), effects_lock(room.open, limit))
    }

    fn choose_image_dialog(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        if !self.choose_image.is_open() {
            return div().into_any_element();
        }
        let t = theme::resolve(None, window, cx);
        let (camera_selected, effects_lock) = self.background_state();
        let image_choices = choices(&ChoicesInput {
            images: &camera_images(&self.studio.background_registry()),
            camera_selected,
            effects_lock,
            platform: Some(runtime_platform()),
            image_limit: None,
        })
        .into_iter()
        .filter(|choice| matches!(choice.id, ChoiceId::Image(_)))
        .collect::<Vec<_>>();
        let selected = self
            .view
            .camera
            .background
            .as_ref()
            .and_then(|line| line.choice.clone());
        let body: AnyElement = if image_choices.is_empty() {
            Empty::new()
                .description(CHOOSE_IMAGE_EMPTY)
                .into_any_element()
        } else {
            let entity = cx.entity().downgrade();
            image_tiles(
                &image_choices,
                selected.as_ref(),
                t,
                move |choice, window, cx| {
                    let _ = entity.update(cx, |section, cx| {
                        section.choose_background(choice);
                        section.choose_image.close(window, cx);
                        cx.notify();
                    });
                },
            )
        };
        Dialog::new(
            "quick-settings-choose-image",
            &self.choose_image,
            CHOOSE_IMAGE_TITLE,
        )
        .size(DialogSize::Lg)
        .description(CHOOSE_IMAGE_DESCRIPTION)
        .child(body)
        .footer(
            Button::new("quick-settings-open-images")
                .label(OPEN_IMAGES_LABEL)
                .variant(ButtonVariant::Outline)
                .on_click(cx.listener(|section, _, window, cx| {
                    section.choose_image.close(window, cx);
                    cx.emit(OpenPage::of(PageId::Assets));
                    cx.notify();
                })),
        )
        .footer(
            Button::new("quick-settings-choose-image-done")
                .label(DONE_LABEL)
                .variant(ButtonVariant::Secondary)
                .on_click(cx.listener(|section, _, window, cx| {
                    section.choose_image.close(window, cx);
                    cx.notify();
                })),
        )
        .into_any_element()
    }

    fn captions_row(&self, t: &Theme, cx: &mut Context<Self>) -> NavigableRow {
        NavigableRow::new(
            "quick-settings-captions",
            section_copy::CAPTIONS,
            self.view.captions.clone(),
        )
        .icon(icon(
            IconName::ClosedCaptioning,
            16.,
            hsla(t.muted_foreground),
        ))
        .on_navigate(cx.listener(|_, _, _, cx| cx.emit(OpenPage::of(PageId::Captions))))
    }

    fn chat_row(&self, t: &Theme, cx: &mut Context<Self>) -> NavigableRow {
        chat_door_row(
            self.view.chat.new_label.as_deref(),
            self.view.chat.accelerator,
            hsla(t.muted_foreground),
        )
        .on_navigate(cx.listener(|section, _, _, cx| {
            section.open_stream_manager(cx);
        }))
    }
}

impl Render for QuickSettingsSection {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme::resolve(None, window, cx);
        // No "Sources" heading (plan 235 D3): group_label is for screen
        // readers only; GroupedList's visible label stays off.
        let _ = self.view.group_label;

        let sources = PanelSection::new("quick-settings-sources")
            .child(GroupedList::new().item(self.camera_block(t, cx)));
        let doors = PanelSection::new("quick-settings-doors").child(
            GroupedList::new()
                .row(self.captions_row(t, cx))
                .row(self.chat_row(t, cx)),
        );
        div()
            .id("quick-settings")
            .flex()
            .flex_col()
            .child(sources)
            .child(doors)
            .child(self.choose_image_dialog(window, cx))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{chat_door_row, chat_door_value};
    use gpui::{
        Context, IntoElement, Modifiers, Render, TestAppContext, VisualTestContext, Window, div,
        point, prelude::*, px,
    };
    use videorc_app_core::smoke::{
        gpui_tree::parse_gpui_tree,
        ui_tree::{UiNode, UiSelector},
    };

    /// W200: the door reads as one text value, so the row keeps "Chat" and
    /// cuts the value with an ellipsis. U14: the value says where chat is,
    /// and the key is its own chip (never "Stream Manager · ⇧⌘J" glued as one
    /// value). The hint says what a press does, without the chip's key.
    #[test]
    fn the_chat_door_says_where_chat_is_with_its_key_apart() {
        assert_eq!(
            chat_door_value(None),
            (
                "In Stream Manager".to_string(),
                "Open Stream Manager".to_string(),
                true
            )
        );
    }

    #[test]
    fn new_messages_on_air_read_their_count() {
        assert_eq!(
            chat_door_value(Some("3 new")),
            (
                "3 new".to_string(),
                "Open Stream Manager".to_string(),
                false
            )
        );
    }

    /// The row said "0 new" for a whole livestream, unless it was pressed
    /// during it. It counts from the livestream's start, or from when the
    /// Stream Manager last came or went, and moves once a second. It never
    /// keeps the chat: a second holder made every message copy the list.
    #[gpui::test]
    fn the_chat_row_counts_the_livestream_once_a_second(cx: &mut TestAppContext) {
        use std::cell::Cell;
        use std::rc::Rc;
        use std::sync::Arc;
        use std::time::Duration;

        use serde_json::json;
        use videorc_app_core::BackendEvent;

        use super::QuickSettingsSection;
        use crate::test_backend;

        let runtime = test_backend::runtime();
        let _entered = runtime.enter();
        let (_backend, studio) = test_backend::studio_alone();
        studio.seed_chat_for_smoke(serde_json::from_value(json!({ "onAir": true })).unwrap());
        let section = cx.new(|cx| {
            QuickSettingsSection::new(
                studio.clone(),
                runtime.handle().clone(),
                studio.watch(),
                studio.telemetry(),
                studio.live_chat(),
                cx,
            )
        });
        let redraws = Rc::new(Cell::new(0));
        cx.update(|cx| {
            let redraws = redraws.clone();
            cx.observe(&section, move |_, _| redraws.set(redraws.get() + 1))
                .detach();
        });
        let event = |event: &str, payload, cx: &mut TestAppContext| {
            let event = BackendEvent::Untyped {
                event: event.into(),
                payload,
            };
            test_backend::land(&studio, event);
            cx.run_until_parked();
        };
        let livestream = |id: &str, cx: &mut TestAppContext| {
            let twitch = json!({ "id": "tw", "platform": "twitch" });
            event(
                "liveChat.snapshot",
                json!({ "sessionId": id, "providers": [twitch], "messages": [] }),
                cx,
            );
        };
        let arrives = |id: usize, kind: &str, cx: &mut TestAppContext| {
            event(
                "liveChat.message",
                json!({
                    "id": format!("m{id}"),
                    "platform": "twitch",
                    "sessionId": "s",
                    "authorName": "Ada",
                    "messageText": "hello",
                    "eventType": kind,
                    "receivedAt": format!("2026-12-25T10:00:{id:02}Z"),
                }),
                cx,
            );
        };
        let label = |cx: &mut TestAppContext| {
            section.read_with(cx, |section, _| section.view.chat.new_label.clone())
        };
        let second = |cx: &mut TestAppContext| {
            cx.executor().advance_clock(Duration::from_secs(1));
            cx.run_until_parked();
        };

        livestream("s", cx);
        assert_eq!(label(cx).as_deref(), Some("0 new"));
        redraws.set(0);
        for id in 0..10 {
            arrives(id, "message", cx);
        }
        // A repeat and a follow are no new chat.
        arrives(9, "message", cx);
        arrives(10, "follow", cx);
        assert_eq!(redraws.get(), 0, "the number waits for the clock");
        second(cx);
        assert_eq!(label(cx).as_deref(), Some("10 new"));
        assert_eq!(redraws.get(), 1);
        second(cx);
        assert_eq!(redraws.get(), 1, "nothing new, nothing drawn");
        let live = studio.live_chat();
        assert_eq!(Arc::strong_count(&live.borrow().messages), 1);

        // The Stream Manager shows it: nothing is new, then only what came
        // after it went.
        let shows = |showing: bool, cx: &mut TestAppContext| {
            section.update(cx, |section, cx| {
                section.showing = showing;
                section.mark_seen(cx);
            });
        };
        shows(true, cx);
        assert_eq!(label(cx).as_deref(), Some("0 new"));
        arrives(11, "message", cx);
        second(cx);
        assert_eq!(label(cx).as_deref(), Some("0 new"));
        shows(false, cx);
        arrives(12, "message", cx);
        second(cx);
        assert_eq!(label(cx).as_deref(), Some("1 new"));

        // The next livestream starts at nothing, at once.
        livestream("t", cx);
        assert_eq!(label(cx).as_deref(), Some("0 new"));
        arrives(13, "message", cx);
        second(cx);
        assert_eq!(label(cx).as_deref(), Some("1 new"));
    }

    /// The row in the inspector's 320 px column at the window's right edge.
    struct Inspector;

    impl Render for Inspector {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full().flex().justify_end().child(
                div().w(px(320.)).p(px(8.)).child(
                    chat_door_row(
                        None,
                        "CommandOrControl+Shift+J",
                        gpui::hsla(0., 0., 0.5, 1.),
                    )
                    .on_navigate(|_, _, _| {}),
                ),
            )
        }
    }

    fn tree(window: &mut VisualTestContext) -> UiNode {
        window.run_until_parked();
        window.update(|window, _| parse_gpui_tree(&window.debug_a11y_tree_json().unwrap()).unwrap())
    }

    fn bounds(node: &UiNode) -> (f64, f64, f64, f64) {
        let b = node.bounds.as_ref().expect("laid out");
        (b.x, b.y, b.x + b.width, b.y + b.height)
    }

    /// Keycap sweep (2026-12-20): GPUI opens the row's hint at the pointer,
    /// in this column to its left, over the ⇧⌘J chip. The hint said the key
    /// again ("Open Stream Manager · ⇧⌘J"); now the key shows on the chip
    /// alone, and hovering the chip or the words opens only what a press
    /// does.
    #[gpui::test]
    fn the_chat_rows_hint_never_repeats_its_chips_key(cx: &mut TestAppContext) {
        cx.update(videorc_kit::init);
        let (_, window) = cx.add_window_view(|_, _| Inspector);
        window.update(|window, _| window.activate_a11y_in_process());
        let root = tree(window);
        let chip = window
            .debug_bounds("quick-settings-chat-keys")
            .map(|b| {
                (
                    f64::from(f32::from(b.left())),
                    f64::from(f32::from(b.top())),
                    f64::from(f32::from(b.right())),
                    f64::from(f32::from(b.bottom())),
                )
            })
            .expect("the key chip");
        let row = UiSelector {
            role: Some("button".to_string()),
            label: Some("Chat, In Stream Manager".to_string()),
            ..UiSelector::default()
        }
        .find(&root)
        .map(bounds)
        .expect("the Chat row");
        assert!(
            chip.0 > row.0 + (row.2 - row.0) / 2. && chip.2 <= row.2,
            "the chip {chip:?} closes the row {row:?}"
        );
        for at in [
            ((chip.0 + chip.2) / 2., (chip.1 + chip.3) / 2.),
            (row.0 + (row.2 - row.0) / 3., (row.1 + row.3) / 2.),
        ] {
            window.simulate_mouse_move(
                point(px(at.0 as f32), px(at.1 as f32)),
                None,
                Modifiers::none(),
            );
            window
                .executor()
                .advance_clock(std::time::Duration::from_secs(2));
            let root = tree(window);
            let tips: Vec<String> = UiSelector {
                role: Some("tooltip".to_string()),
                ..UiSelector::default()
            }
            .find_all(&root)
            .into_iter()
            .map(|tip| tip.label.clone())
            .collect();
            assert_eq!(tips, ["Open Stream Manager"], "hovering {at:?}");
        }
    }
}
