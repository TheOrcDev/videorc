//! The Cameras strip under the Preview (plan 279 M3): one card per ready
//! camera, in the ready list's order, then one per close-up (M11). A click cuts to it; the one on stream
//! wears the chrome plate. A camera that can't be cut to says why. Under them,
//! with two or more cameras, the scene's layout, the ones that show two, and
//! which camera is the second one.

use std::collections::HashMap;
use std::sync::Arc;

use gpui::{
    AnyElement, App, Context, Entity, FontWeight, IntoElement, ObjectFit, ParentElement, Render,
    RenderImage, Role, SharedString, Styled, Subscription, Task, Window, canvas, div, img,
    prelude::*, px,
};
use tokio::task::JoinHandle;
use videorc_app_core::cameras::close_up::{CameraCloseUp, view};
use videorc_app_core::cameras::options::is_mirrored;
use videorc_app_core::cameras::pictures::{MAX_BYTES, POLL_INTERVAL, picture_path};
use videorc_app_core::cameras::{StripCamera, StripView, copy};
use videorc_app_core::client::ConnectionState;
use videorc_app_core::editor::inspector::PresetOptionView;
use videorc_app_core::studio::camera_background_frames::read_camera_poll;
use videorc_app_core::studio::cameras::camera_ids;
use videorc_app_core::studio::room_frames::{FrameCursor, POLL_DEADLINE};
use videorc_app_core::studio::scene_on_stream::copy::LAYOUT;
use videorc_kit::icon::{IconName, icon};
use videorc_kit::label::static_text_with_id;
use videorc_kit::media_card::MediaCard;
use videorc_kit::segmented_control::SegmentedControl;
use videorc_kit::shortcut_keys::ShortcutKeys;
use videorc_kit::spinner::Spinner;
use videorc_kit::theme::{self, TypeScale, hsla, with_alpha};
use videorc_kit::tokens::{Theme, radius, text};
use videorc_kit::tooltip::tooltip;

use super::{CamerasController, picture_key};
use crate::screens::chat_media::release_render_image;
use crate::screens::scene::layout::layout_segment;
use crate::screens::studio::quick_settings::{ViewerPoll, viewer_poll};
use crate::screens::studio::room_tile_http::{tile_client, tile_get};

/// A card's picture, 16:9.
const PICTURE_WIDTH: f32 = 80.;
const PICTURE_HEIGHT: f32 = 45.;
/// Under this a card's name has no room beside its picture.
const CARD_MIN_WIDTH: f32 = 196.;
const GAP: f32 = 8.;
/// The polls between two checks that the strip is still drawn (about 2 s).
const SEEN_TICKS: u32 = 4;
/// The segment of the scene's own layout.
const OWN: &str = "own";

/// The part of a camera's picture its close-up shows. Cut here: GPUI can't
/// round the corners of a picture it draws only a part of.
pub(super) fn close_picture(
    still: &RenderImage,
    close_up: &CameraCloseUp,
) -> Option<Arc<RenderImage>> {
    let size = still.size(0);
    let (width, height) = (size.width.0 as u32, size.height.0 as u32);
    let whole = image::RgbaImage::from_raw(width, height, still.as_bytes(0)?.to_vec())?;
    let (left, top, part) = view(close_up);
    let at = |share: f32, whole: u32| (share * whole as f32).round() as u32;
    let close = image::imageops::crop_imm(
        &whole,
        at(left, width),
        at(top, height),
        at(part, width).max(1),
        at(part, height).max(1),
    )
    .to_image();
    Some(Arc::new(RenderImage::new(vec![image::Frame::new(close)])))
}

pub struct Strip {
    controller: Entity<CamerasController>,
    /// The row's width at the last paint.
    width: f32,
    client: reqwest::Client,
    /// Asks for the pictures; none while no window draws the strip.
    feed: Option<Task<()>>,
    /// Drawn since the feed last checked.
    seen: bool,
    _observe: Subscription,
}

impl Strip {
    pub(super) fn new(controller: Entity<CamerasController>, cx: &mut Context<Self>) -> Self {
        let observe = cx.observe(&controller, |_, _, cx| cx.notify());
        Self {
            controller,
            width: 0.,
            client: tile_client().unwrap_or_default(),
            feed: None,
            seen: false,
            _observe: observe,
        }
    }

    fn picture(&self, camera: &StripCamera, t: &Theme, cx: &App) -> AnyElement {
        let pictures = &self.controller.read(cx).pictures;
        let still = pictures.get(&key_of(camera)).cloned();
        let shown = still.filter(|_| camera.running);
        div()
            .flex_none()
            .w(px(PICTURE_WIDTH))
            .h(px(PICTURE_HEIGHT))
            .rounded(px(radius::CHIP))
            .overflow_hidden()
            .bg(hsla(with_alpha(t.foreground, 0.06)))
            .flex()
            .items_center()
            .justify_center()
            .map(|well| match shown {
                Some(still) => well.child(
                    img(still)
                        .size_full()
                        .rounded(px(radius::CHIP))
                        .object_fit(ObjectFit::Cover),
                ),
                None if camera.starting => well.child(
                    Spinner::new(SharedString::from(format!(
                        "camera-starting-{}",
                        key_of(camera)
                    )))
                    .size(14.)
                    .hidden(true),
                ),
                None => well.child(icon(IconName::VideoCamera, 16., hsla(t.muted_foreground))),
            })
            .into_any_element()
    }

    /// The second line: the note, or the key when there is nothing to say.
    fn note(&self, camera: &StripCamera, t: &Theme, cx: &App) -> AnyElement {
        let key = self.controller.read(cx).key(camera.position);
        div()
            .flex()
            .items_center()
            .gap(px(6.))
            .min_w_0()
            .h(px(20.))
            .type_scale(text::META)
            .text_color(hsla(t.muted_foreground))
            .when(camera.warn, |row| {
                row.child(icon(IconName::Warning, 14., hsla(t.warning)))
            })
            .children(camera.note.clone().map(|note| {
                div().min_w_0().truncate().child(static_text_with_id(
                    SharedString::from(format!("camera-note-{}", key_of(camera))),
                    note,
                ))
            }))
            .children(key.map(|key| {
                div()
                    .flex_none()
                    .child(ShortcutKeys::accelerator(key.to_string()))
            }))
            .into_any_element()
    }

    fn card(&self, camera: &StripCamera, width: f32, t: &Theme, cx: &App) -> AnyElement {
        // A name that is cut short still says it is the close-up.
        let suffix = match camera.close_up {
            Some(_) => copy::CLOSE_UP_SUFFIX,
            None => "",
        };
        let name = camera.name.strip_suffix(suffix).unwrap_or(&camera.name);
        let body = div()
            .flex()
            .items_center()
            .gap(px(10.))
            .min_w_0()
            .p(px(6.))
            .child(self.picture(camera, t, cx))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .flex()
                            .text_size(px(14.))
                            .line_height(px(20.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(hsla(t.foreground))
                            .child(div().min_w_0().truncate().child(name.to_string()))
                            .child(div().flex_none().child(suffix)),
                    )
                    .child(self.note(camera, t, cx)),
            );
        let id = SharedString::from(format!("camera-cut-{}", key_of(camera)));
        // A camera that can't be cut to is no button: its note says why.
        let pressable = camera.can_cut || camera.on_stream;
        let mut card = MediaCard::new(id)
            .selected(camera.on_stream)
            .accessibility_label(if camera.can_cut {
                copy::cut_to(&camera.name)
            } else {
                camera.name.clone()
            });
        if pressable {
            let (controller, id) = (self.controller.clone(), camera.id.clone());
            let close_up = camera.close_up.is_some();
            card = card.on_click(move |_, _, cx| controller.read(cx).cut(&id, close_up));
        }
        div()
            .id(SharedString::from(format!(
                "camera-card-{}",
                key_of(camera)
            )))
            .flex_none()
            .w(px(width))
            // A card that can't be pressed is no button: the reason is read
            // out with the camera's name.
            .when_some(camera.detail.clone(), |card, detail| {
                card.role(Role::Group)
                    .aria_label(camera.name.clone())
                    .aria_description(detail.clone())
                    .tooltip(tooltip(detail))
            })
            .child(card.child(body))
            .into_any_element()
    }

    /// The scene's own layout, then Dual split and Picture in picture: what
    /// Scene's Two cameras does, with the way back beside it. Then the second
    /// camera, while there is a choice. None with one camera and its close-up.
    fn layouts(&self, view: &StripView, t: &Theme, cx: &App) -> Option<AnyElement> {
        if !view.has_two_cameras() {
            return None;
        }
        let layouts = &self.controller.read(cx).layouts;
        let own = PresetOptionView {
            id: OWN,
            label: layouts.own.to_string(),
            disabled: false,
            pending: layouts.own_pending,
            asks_for_screen: false,
        };
        let on = layouts.on.and_then(|on| layouts.two_cameras.get(on));
        let controller = self.controller.clone();
        let mut control = SegmentedControl::new("studio-two-cameras")
            .accessibility_label(LAYOUT)
            .manual(true)
            .fit(true)
            .value(Some(on.map_or(OWN, |option| option.id)))
            .on_change(move |value, _, cx| {
                let two_cameras = (value.as_ref() != OWN).then(|| value.to_string());
                controller.read(cx).choose_layout(two_cameras);
            });
        // The way back stays: only the layouts with two cameras are off.
        let locked = layouts.second.locked;
        control = control.option(layout_segment(&own));
        for option in &layouts.two_cameras {
            let off = option.disabled || locked.is_some();
            control = control.option(layout_segment(option).disabled(off));
        }
        let why = locked.map(|reason| {
            div()
                .type_scale(text::META)
                .text_color(hsla(t.muted_foreground))
                .child(static_text_with_id("studio-two-cameras-reason", reason))
        });
        let second = layouts.second.has_choice().then(|| {
            let controller = self.controller.clone();
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(GAP))
                .min_w_0()
                .child(
                    div()
                        .type_scale(text::META)
                        .text_color(hsla(t.muted_foreground))
                        .child(copy::SECOND_CAMERA),
                )
                .child(super::second::control(
                    "studio-second-camera",
                    &layouts.second,
                    move |camera, cx| controller.read(cx).choose_second_camera(camera),
                ))
        });
        let row = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_x(px(16.))
            .gap_y(px(GAP))
            .w_full()
            .child(control)
            .children(why)
            .children(second);
        Some(row.into_any_element())
    }

    /// Asks for the pictures while something shows them: the strip, or the
    /// close-ups in Sources. When no window draws either, it stops asking and
    /// lets the pictures go.
    pub(super) fn feed(&mut self, cx: &mut Context<Self>) {
        self.seen = true;
        if self.feed.is_some() {
            return;
        }
        self.feed = Some(cx.spawn(async move |this, cx| {
            let mut cursors: HashMap<String, FrameCursor> = HashMap::new();
            for tick in 1_u32.. {
                let Ok(asks) = this.update(cx, |strip, cx| strip.asks(&mut cursors, cx)) else {
                    return;
                };
                let mut polls = Vec::new();
                for (camera, job) in asks {
                    if let Ok(Ok(poll)) = job.await {
                        polls.push((camera, poll));
                    }
                }
                // All in one go: a new picture draws the whole window again.
                let taken = this.update(cx, |strip, cx| {
                    for (camera, poll) in polls {
                        strip.take(camera, poll, &mut cursors, cx);
                    }
                });
                if taken.is_err() {
                    return;
                }
                cx.background_executor().timer(POLL_INTERVAL).await;
                if tick % SEEN_TICKS == 0 {
                    // Ask for a draw; what is on screen answers before the
                    // next check.
                    let seen = this.update(cx, |strip, cx| {
                        strip.controller.update(cx, |_, cx| cx.notify());
                        std::mem::take(&mut strip.seen)
                    });
                    if !matches!(seen, Ok(true)) {
                        break;
                    }
                }
            }
            let _ = this.update(cx, |strip, cx| {
                // This task is the feed's own: let go of, not cancelled.
                if let Some(feed) = strip.feed.take() {
                    feed.detach();
                }
                strip.controller.update(cx, |controller, cx| {
                    for (_, still) in controller.pictures.drain() {
                        release_render_image(still, cx);
                    }
                });
            });
        }));
    }

    /// One request per camera that runs, all at once.
    fn asks(
        &self,
        cursors: &mut HashMap<String, FrameCursor>,
        cx: &mut App,
    ) -> Vec<(String, JoinHandle<anyhow::Result<ViewerPoll>>)> {
        let controller = self.controller.read(cx);
        let running: Vec<String> = controller
            .strip()
            .cameras
            .into_iter()
            .filter(|camera| camera.running && camera.close_up.is_none())
            .map(|camera| camera.id)
            .collect();
        cursors.retain(|id, _| running.contains(id));
        let ConnectionState::Connected { ready, .. } = controller.studio.backend().current_state()
        else {
            return Vec::new();
        };
        let snapshot = controller.studio.snapshot();
        let config = &snapshot.settings.capture_doc;
        let others = camera_ids(config["sources"].get("cameras"));
        running
            .into_iter()
            .map(|id| {
                let path = picture_path(&ready.token, &id, cursors.get(&id));
                let mirror = is_mirrored(&config["layout"], &others, &id);
                let (client, port) = (self.client.clone(), ready.port);
                let job = controller.runtime.spawn(async move {
                    let (status, headers, body) =
                        tile_get(&client, port, &path, MAX_BYTES, POLL_DEADLINE).await?;
                    Ok(viewer_poll(
                        read_camera_poll(status, &headers, body),
                        mirror,
                    ))
                });
                (id, job)
            })
            .collect()
    }

    fn take(
        &self,
        camera: String,
        poll: ViewerPoll,
        cursors: &mut HashMap<String, FrameCursor>,
        cx: &mut App,
    ) {
        self.controller.update(cx, |controller, cx| {
            let mut entries = controller.entries.iter();
            let close_up = entries
                .find(|entry| entry.id == camera)
                .and_then(|entry| entry.close_up);
            let close_key = picture_key(&camera, true);
            let (whole, close) = match poll {
                ViewerPoll::Frame(cursor, still) => {
                    cursors.insert(camera.clone(), cursor);
                    let close = close_up.and_then(|close_up| close_picture(&still, &close_up));
                    (Some(still), close)
                }
                ViewerPoll::Empty => {
                    cursors.remove(&camera);
                    if !controller.pictures.contains_key(&camera) {
                        return;
                    }
                    (None, None)
                }
                ViewerPoll::Unchanged => return,
            };
            for (key, next) in [(camera, whole), (close_key, close)] {
                controller.keep_picture(key, next, cx);
            }
            cx.notify();
        });
    }
}

fn key_of(camera: &StripCamera) -> String {
    picture_key(&camera.id, camera.close_up.is_some())
}

impl Render for Strip {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme::resolve(None, window, cx);
        let view = self.controller.read(cx).strip();
        self.feed(cx);
        let count = view.cameras.len();
        let columns = StripView::columns(count, self.width, CARD_MIN_WIDTH, GAP);
        let card_width = ((self.width - GAP * (columns - 1) as f32) / columns as f32)
            .floor()
            .max(0.);
        let strip = cx.entity().downgrade();
        let measure = canvas(
            move |bounds, window, cx| {
                let width = f32::from(bounds.size.width);
                let changed = strip.update(cx, |strip, cx| {
                    let changed = (strip.width - width).abs() >= 0.5;
                    if changed {
                        strip.width = width;
                        cx.notify();
                    }
                    changed
                });
                // A change made mid-draw needs a frame of its own.
                if matches!(changed, Ok(true)) {
                    window.request_animation_frame();
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_full();
        let row = div()
            .id("cameras-strip")
            .relative()
            .role(Role::Group)
            .aria_label(copy::STRIP_LABEL)
            .flex()
            .flex_wrap()
            .gap(px(GAP))
            .w_full()
            .child(measure);
        let row = row.children(
            view.cameras
                .iter()
                .map(|camera| self.card(camera, card_width, t, cx)),
        );
        div()
            .flex()
            .flex_col()
            .items_start()
            .gap(px(GAP))
            .w_full()
            .child(row)
            .children(self.layouts(&view, t, cx))
    }
}
