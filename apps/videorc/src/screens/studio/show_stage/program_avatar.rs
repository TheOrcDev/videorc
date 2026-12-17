//! The avatar over a managed show's Program preview (E1 part 2,
//! `show-stage.tsx` ProgramAvatar): the pet and its bubble as the room sends
//! them to its program pages, read from `cloud.room.avatar.get` once a
//! second (the publisher's refresh), and only while the Studio page is
//! shown, the show is managed and its room is open; parked, with no timer at
//! all, otherwise. An answer identical to the last one costs no layout,
//! decode or redraw ([`AvatarPoll`]). Each picture is checked against its
//! hash and decoded once off the main thread; an atlas draws its neutral
//! cell at rest. The bubble's end is one redraw timed to its `expiresAt`.
//! Closing hands every texture back (`release_render_image`). Content a page would
//! refuse says "Avatar preview failed" under the frame, as Electron's does.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use gpui::{AnyElement, Context, ObjectFit, RenderImage, Task, div, img, prelude::*, relative};
use serde_json::json;
use videorc_app_core::studio::program_avatar::{
    AVATAR_GET, AVATAR_POLL_MS, AVATAR_PREVIEW_FAILED, AvatarPoll, AvatarPreviewLayer, AvatarRead,
    avatar_layer_png, avatar_layer_shown, next_avatar_wait,
};
use videorc_kit::theme::{TypeScale, hsla};
use videorc_kit::tokens::{Theme, text};

use super::ShowStage;
use super::program_graphics::now_ms;
use crate::screens::chat_media::release_render_image;

/// A layer's PNG as GPUI draws it: decoded, its stated size checked, an
/// atlas's cell cut out, RGBA swapped to the BGRA a `RenderImage` holds.
fn decode_avatar_layer(layer: &AvatarPreviewLayer) -> Option<Arc<RenderImage>> {
    let png = avatar_layer_png(layer)?;
    let pixels = image::load_from_memory_with_format(&png, image::ImageFormat::Png)
        .ok()?
        .into_rgba8();
    if pixels.width() != layer.width || pixels.height() != layer.height {
        return None;
    }
    let mut pixels = match layer.cell {
        Some(cell) => {
            let [x, y, w, h] = cell.rect;
            image::imageops::crop_imm(&pixels, x, y, w, h).to_image()
        }
        None => pixels,
    };
    for pixel in pixels.pixels_mut() {
        pixel.0.swap(0, 2);
    }
    Some(Arc::new(RenderImage::new(vec![image::Frame::new(pixels)])))
}

/// What the Program's avatar holds between polls.
#[derive(Default)]
pub(super) struct ProgramAvatar {
    /// The show the answers were for; a new show starts over.
    show: Option<String>,
    poll: AvatarPoll,
    /// The layers drawn now, the avatar under its bubble.
    layers: Vec<AvatarPreviewLayer>,
    /// Each picture, by its key ([`AvatarPreviewLayer::image_key`]).
    images: HashMap<String, Arc<RenderImage>>,
    decoding: HashSet<String>,
    failed: bool,
    in_flight: bool,
    /// A request's answer counts only for the generation it was asked in
    /// (a close in between drops it).
    generation: u64,
    /// The backend refused the read: said in the log once, not every poll.
    refused: bool,
    /// The redraw at the bubble's end.
    expiry: Option<Task<()>>,
    /// Parks the poll while the avatar isn't shown: no wakeups when idle.
    active: Option<tokio::sync::watch::Sender<bool>>,
}

impl ProgramAvatar {
    fn wanted_keys(&self) -> HashSet<String> {
        self.layers
            .iter()
            .map(AvatarPreviewLayer::image_key)
            .collect()
    }

    /// Whether anything is held: a closed avatar holds no texture.
    fn holds(&self) -> bool {
        !self.layers.is_empty() || !self.images.is_empty() || self.failed
    }
}

impl ShowStage {
    /// The poll: once a second while the avatar is shown; parked otherwise.
    pub(super) fn watch_program_avatar(&mut self, cx: &mut Context<Self>) {
        let (active, mut parked) = tokio::sync::watch::channel(false);
        self.avatar.active = Some(active);
        cx.spawn(async move |this, cx| {
            loop {
                if !*parked.borrow_and_update() {
                    // Once more to hand back what was drawn, then wait.
                    if this
                        .update(cx, |stage, cx| stage.poll_program_avatar(cx))
                        .is_err()
                        || parked.changed().await.is_err()
                    {
                        break;
                    }
                    continue;
                }
                if this
                    .update(cx, |stage, cx| stage.poll_program_avatar(cx))
                    .is_err()
                {
                    break;
                }
                cx.background_executor()
                    .timer(Duration::from_millis(AVATAR_POLL_MS))
                    .await;
            }
        })
        .detach();
        self.sync_program_avatar();
    }

    /// Wakes or parks the poll as the page, the room and the show change.
    pub(super) fn sync_program_avatar(&self) {
        let wanted = self.avatar_show().is_some();
        if let Some(active) = &self.avatar.active {
            active.send_if_modified(|current| {
                let changed = *current != wanted;
                *current = wanted;
                changed
            });
        }
    }

    /// The show whose avatar the Program draws: the Studio page shown, a
    /// managed show, its room open.
    fn avatar_show(&self) -> Option<String> {
        self.page_shown.then(|| self.graphics_show()).flatten()
    }

    fn poll_program_avatar(&mut self, cx: &mut Context<Self>) {
        let show = self.avatar_show();
        if show != self.avatar.show {
            self.clear_program_avatar(cx);
            self.avatar.show = show.clone();
        }
        if show.is_none() {
            return;
        }
        // The gallery seed hands its content directly (the backend answers
        // only while it holds a real room).
        let gallery = {
            let cloud = self.studio.cloud();
            let state = cloud.borrow();
            state.gallery_room_avatar.clone()
        };
        if let Some(content) = gallery {
            let read = self
                .avatar
                .poll
                .read(json!({ "held": true, "content": content }), now_ms());
            self.apply_avatar_read(read, cx);
            return;
        }
        if self.avatar.in_flight {
            return;
        }
        self.avatar.in_flight = true;
        let generation = self.avatar.generation;
        let studio = self.studio.clone();
        let job = self
            .runtime
            .spawn(async move { studio.backend().request(AVATAR_GET, json!({})).await });
        cx.spawn(async move |this, cx| {
            let answer = job.await;
            this.update(cx, |stage, cx| {
                stage.avatar.in_flight = false;
                if stage.avatar.generation != generation {
                    return;
                }
                match answer {
                    Ok(Ok(value)) => {
                        stage.avatar.refused = false;
                        let read = stage.avatar.poll.read(value, now_ms());
                        stage.apply_avatar_read(read, cx);
                    }
                    // Kept as drawn; asked again at the next poll.
                    Ok(Err(error)) => {
                        if !stage.avatar.refused {
                            stage.avatar.refused = true;
                            eprintln!("[videorc-app] Program avatar: {AVATAR_GET}: {error}");
                        }
                    }
                    Err(_) => {}
                }
            })
            .ok();
        })
        .detach();
    }

    /// An unchanged answer does nothing at all, nor does a changed one that
    /// draws the same (a portrait-lane change); otherwise it lays out,
    /// decodes what is new and redraws once.
    fn apply_avatar_read(&mut self, read: AvatarRead, cx: &mut Context<Self>) {
        let (layers, failed) = match read {
            AvatarRead::Unchanged => return,
            AvatarRead::Changed(Ok(layers)) => (layers, false),
            // The receiver clears and the preview says it failed.
            AvatarRead::Changed(Err(why)) => {
                eprintln!("[videorc-app] Program avatar: {why}");
                (Vec::new(), true)
            }
        };
        if layers == self.avatar.layers && failed == self.avatar.failed {
            return;
        }
        self.avatar.failed = failed;
        self.avatar.layers = layers;
        self.schedule_avatar_expiry(cx);
        let wanted = self.avatar.wanted_keys();
        let gone: Vec<String> = self
            .avatar
            .images
            .keys()
            .filter(|key| !wanted.contains(*key))
            .cloned()
            .collect();
        for key in gone {
            if let Some(image) = self.avatar.images.remove(&key) {
                release_render_image(image, cx);
            }
        }
        let new: Vec<AvatarPreviewLayer> = self
            .avatar
            .layers
            .iter()
            .filter(|layer| {
                let key = layer.image_key();
                !self.avatar.images.contains_key(&key) && !self.avatar.decoding.contains(&key)
            })
            .cloned()
            .collect();
        for layer in new {
            let key = layer.image_key();
            if !self.avatar.decoding.insert(key.clone()) {
                continue;
            }
            let decode = cx
                .background_executor()
                .spawn(async move { (key, decode_avatar_layer(&layer)) });
            cx.spawn(async move |this, cx| {
                let (key, image) = decode.await;
                this.update(cx, |stage, cx| {
                    stage.avatar.decoding.remove(&key);
                    let wanted = stage.avatar.wanted_keys().contains(&key);
                    match image {
                        Some(image) if wanted => {
                            stage.avatar.images.insert(key, image);
                        }
                        Some(image) => release_render_image(image, cx),
                        None if wanted => {
                            eprintln!("[videorc-app] Program avatar: a picture didn't decode");
                            stage.avatar.failed = true;
                        }
                        None => {}
                    }
                    cx.notify();
                })
                .ok();
            })
            .detach();
        }
        cx.notify();
    }

    /// One redraw at the bubble's end, then the one after.
    fn schedule_avatar_expiry(&mut self, cx: &mut Context<Self>) {
        // Clamped: a far-off end fires at the bound and waits again.
        self.avatar.expiry = next_avatar_wait(&self.avatar.layers, now_ms()).map(|wait| {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(wait).await;
                this.update(cx, |stage, cx| {
                    stage.schedule_avatar_expiry(cx);
                    cx.notify();
                })
                .ok();
            })
        });
    }

    /// Closing: every texture handed back, the last answer forgotten, any
    /// answer in flight dropped. Nothing held: nothing to redraw.
    fn clear_program_avatar(&mut self, cx: &mut Context<Self>) {
        self.avatar.generation += 1;
        self.avatar.poll.forget();
        self.avatar.expiry = None;
        self.avatar.refused = false;
        if !self.avatar.holds() {
            return;
        }
        for (_, image) in self.avatar.images.drain() {
            release_render_image(image, cx);
        }
        self.avatar.layers.clear();
        self.avatar.failed = false;
        cx.notify();
    }

    /// The avatar over the Program's picture (between the chat box and the
    /// comment card, as Electron nests it).
    pub(super) fn program_avatar_layer(&self) -> AnyElement {
        let now = now_ms();
        let drawn: Vec<(&AvatarPreviewLayer, Arc<RenderImage>)> = self
            .avatar
            .layers
            .iter()
            .filter(|layer| avatar_layer_shown(layer, now))
            .filter_map(|layer| Some((layer, self.avatar.images.get(&layer.image_key())?.clone())))
            .collect();
        div()
            .id("show-stage-avatar")
            .role(gpui::Role::Group)
            .aria_label(gpui::SharedString::from(format!(
                "Avatar on the program preview: {}",
                drawn.len()
            )))
            .absolute()
            .inset_0()
            .children(drawn.into_iter().map(|(layer, image)| {
                div()
                    .absolute()
                    .left(relative(layer.place.x as f32))
                    .top(relative(layer.place.y as f32))
                    .w(relative(layer.place.w as f32))
                    .h(relative(layer.place.h as f32))
                    .child(img(image).size_full().object_fit(ObjectFit::Fill))
            }))
            .into_any_element()
    }

    /// "Avatar preview failed", under the frame.
    pub(super) fn program_avatar_failure(&self, t: &Theme) -> Option<AnyElement> {
        self.avatar.failed.then(|| {
            div()
                .id("show-stage-avatar-failed")
                .role(gpui::Role::Status)
                .aria_label(AVATAR_PREVIEW_FAILED)
                .absolute()
                .left_0()
                .right_0()
                .bottom_0()
                .type_scale(text::META)
                .text_color(hsla(t.video_ground_muted))
                .child(AVATAR_PREVIEW_FAILED)
                .into_any_element()
        })
    }
}
