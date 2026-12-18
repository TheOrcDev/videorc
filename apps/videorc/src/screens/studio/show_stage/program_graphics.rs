//! The graphics over a managed show's Program preview (P391,
//! `show-stage.tsx` ProgramGraphics): banners, the caption, the chat box and
//! the comment card, as the room sends them to its program pages. Read from
//! `cloud.graphics.snapshot` every 500 ms while a managed room is open (the
//! renderer's pace), narrowed by the room's Graphics switch, each PNG decoded
//! once off the main thread and drawn at its fraction of the frame. A poll
//! whose answer and switch stand changes nothing and draws nothing; a layer's
//! end is one redraw timed to its `expiresAt`. A replaced picture's texture
//! is handed back (`release_render_image`). A broken
//! answer or picture says "Graphics preview failed" under the frame, as
//! Electron's does; nothing is ever drawn from a half-read answer.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use gpui::{
    AnyElement, Context, ObjectFit, RenderImage, Task, Window, div, img, prelude::*, relative,
};
use videorc_app_core::studio::program_graphics::{
    GRAPHICS_POLL_MS, GRAPHICS_PREVIEW_FAILED, GRAPHICS_SNAPSHOT, GraphicsContent, GraphicsKind,
    PreviewLayer, SnapshotAnswer, expiry_wait, fading, graphics_opacity, layer_png, next_expiry,
    preview_layers, read_snapshot_answer, room_graphics_content, snapshot_params,
};
use videorc_kit::theme::{TypeScale, hsla};
use videorc_kit::tokens::{Theme, text};

use super::ShowStage;
use crate::screens::chat_media::release_render_image;

pub(super) fn now_ms() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as f64)
        .unwrap_or(0.)
}

/// A PNG as GPUI draws it: decoded, its stated size checked, RGBA swapped
/// to the BGRA a `RenderImage` holds.
fn decode_layer(png: &[u8], width: u32, height: u32) -> Option<Arc<RenderImage>> {
    let mut pixels = image::load_from_memory_with_format(png, image::ImageFormat::Png)
        .ok()?
        .into_rgba8();
    if pixels.width() != width || pixels.height() != height {
        return None;
    }
    for pixel in pixels.pixels_mut() {
        pixel.0.swap(0, 2);
    }
    Some(Arc::new(RenderImage::new(vec![image::Frame::new(pixels)])))
}

/// What the Program's graphics hold between polls.
#[derive(Default)]
pub(super) struct ProgramGraphics {
    /// The show the answers were for; a new show starts over.
    show: Option<String>,
    known: Option<String>,
    content: Option<GraphicsContent>,
    /// The room's Graphics switch the layers were narrowed by.
    enabled: bool,
    /// The layers drawn now (narrowed by the switch, in the native order).
    layers: Vec<PreviewLayer>,
    /// The redraw at the next layer's `expiresAt`; replacing it cancels the
    /// one before.
    expiry: Option<Task<()>>,
    /// Each picture, by its hash, decoded once.
    images: HashMap<String, Arc<RenderImage>>,
    decoding: HashSet<String>,
    failed: bool,
    in_flight: bool,
    /// Parks the poll while no managed room is open: no wakeups when idle.
    active: Option<tokio::sync::watch::Sender<bool>>,
}

impl ProgramGraphics {
    fn wanted_hashes(&self) -> HashSet<String> {
        self.layers.iter().map(|layer| layer.hash.clone()).collect()
    }
}

impl ShowStage {
    /// The poll: every 500 ms, only while a managed show's room is open;
    /// parked (no timer at all) otherwise.
    pub(super) fn watch_program_graphics(&mut self, cx: &mut Context<Self>) {
        let (active, mut parked) = tokio::sync::watch::channel(false);
        self.graphics.active = Some(active);
        cx.spawn(async move |this, cx| {
            loop {
                if !*parked.borrow_and_update() {
                    // Once more to drop what was drawn, then wait.
                    if this
                        .update(cx, |stage, cx| stage.poll_program_graphics(cx))
                        .is_err()
                        || parked.changed().await.is_err()
                    {
                        break;
                    }
                    continue;
                }
                cx.background_executor()
                    .timer(Duration::from_millis(GRAPHICS_POLL_MS))
                    .await;
                if this
                    .update(cx, |stage, cx| stage.poll_program_graphics(cx))
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        self.sync_program_graphics();
    }

    /// Wakes or parks the poll as the room and the show change.
    pub(super) fn sync_program_graphics(&self) {
        let wanted = self.graphics_show().is_some();
        if let Some(active) = &self.graphics.active {
            active.send_if_modified(|current| {
                let changed = *current != wanted;
                *current = wanted;
                changed
            });
        }
    }

    /// The show whose graphics the Program draws: a managed show with its
    /// room open. `None` drops everything drawn.
    pub(super) fn graphics_show(&self) -> Option<String> {
        let managed =
            videorc_app_core::guests::program::is_managed_show(self.show_node_id.as_deref());
        let open = self
            .room()
            .is_some_and(|room| room.phase == videorc_app_core::guests::wire::RoomPhase::Open);
        // Read in place: the whole cloud state isn't cloned every poll.
        (managed && open)
            .then(|| {
                let cloud = self.studio.cloud();
                let state = cloud.borrow();
                state
                    .status
                    .as_ref()?
                    .show
                    .as_ref()
                    .map(|show| show.id.clone())
            })
            .flatten()
    }

    fn graphics_enabled(&self, cx: &gpui::App) -> bool {
        self.room_host.as_ref().is_some_and(|host| {
            host.read(cx)
                .room_presentation()
                .graphics
                .as_ref()
                .is_some_and(|graphics| graphics.enabled)
        })
    }

    fn poll_program_graphics(&mut self, cx: &mut Context<Self>) {
        let show = self.graphics_show();
        if show != self.graphics.show {
            self.clear_program_graphics(cx);
            self.graphics.show = show.clone();
        }
        let Some(show) = show else {
            return;
        };
        // The switch can turn while the answer stands; only then is there
        // anything to lay out again.
        if self.graphics_enabled(cx) != self.graphics.enabled {
            self.relayer_program_graphics(cx);
        }
        // The gallery seed hands its content directly (the backend answers
        // only while it holds a real room); copied only when it changed.
        let gallery = {
            let cloud = self.studio.cloud();
            let state = cloud.borrow();
            state.gallery_room_graphics.as_ref().map(|content| {
                (self.graphics.content.as_ref() != Some(content)).then(|| content.clone())
            })
        };
        if let Some(changed) = gallery {
            if let Some(content) = changed {
                self.graphics.content = Some(content);
                self.graphics.failed = false;
                self.relayer_program_graphics(cx);
            }
            return;
        }
        if self.graphics.in_flight {
            return;
        }
        self.graphics.in_flight = true;
        let known = self.graphics.known.clone();
        let studio = self.studio.clone();
        let params = snapshot_params(&show, known.as_deref());
        let job = self
            .runtime
            .spawn(async move { studio.backend().request(GRAPHICS_SNAPSHOT, params).await });
        cx.spawn(async move |this, cx| {
            let answer = job.await;
            this.update(cx, |stage, cx| {
                stage.graphics.in_flight = false;
                if stage.graphics.show.as_deref() != Some(show.as_str()) {
                    return;
                }
                let read = match answer {
                    Ok(Ok(value)) => read_snapshot_answer(&value, known.as_deref()),
                    Ok(Err(error)) => {
                        eprintln!("[videorc-app] Program graphics: {GRAPHICS_SNAPSHOT}: {error}");
                        None
                    }
                    Err(_) => None,
                };
                match read {
                    Some(SnapshotAnswer::Unchanged { .. }) => {}
                    Some(SnapshotAnswer::Content { signature, content }) => {
                        stage.graphics.known = Some(signature);
                        stage.graphics.content = content;
                        stage.graphics.failed = false;
                        stage.relayer_program_graphics(cx);
                    }
                    // `failGraphics`: nothing is drawn, and the next answer
                    // comes whole. Only a picture that won't draw says
                    // "Graphics preview failed" (Electron's `accept` failing).
                    None => {
                        stage.graphics.known = None;
                        stage.graphics.content = None;
                        stage.relayer_program_graphics(cx);
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    /// The layers from the content and the room's switch; pictures no longer
    /// drawn go, new ones are decoded.
    fn relayer_program_graphics(&mut self, cx: &mut Context<Self>) {
        self.graphics.enabled = self.graphics_enabled(cx);
        let narrowed = room_graphics_content(self.graphics.content.as_ref(), self.graphics.enabled);
        let layers = match preview_layers(narrowed.as_ref()) {
            Ok(layers) => layers,
            Err(why) => {
                // "Graphics preview failed" is drawn at once, even when the
                // layers were already empty; said in the log once, not on
                // every poll.
                if !self.graphics.failed {
                    eprintln!("[videorc-app] Program graphics: {why}");
                    self.graphics.failed = true;
                    cx.notify();
                }
                Vec::new()
            }
        };
        if layers == self.graphics.layers {
            return;
        }
        self.graphics.layers = layers;
        self.schedule_graphics_expiry(cx);
        let wanted = self.graphics.wanted_hashes();
        let gone: Vec<String> = self
            .graphics
            .images
            .keys()
            .filter(|hash| !wanted.contains(*hash))
            .cloned()
            .collect();
        for hash in gone {
            if let Some(image) = self.graphics.images.remove(&hash) {
                release_render_image(image, cx);
            }
        }
        // Only the pictures not yet decoded are copied out for decoding.
        let new: Vec<PreviewLayer> = self
            .graphics
            .layers
            .iter()
            .filter(|layer| {
                !self.graphics.images.contains_key(&layer.hash)
                    && !self.graphics.decoding.contains(&layer.hash)
            })
            .cloned()
            .collect();
        for layer in new {
            if !self.graphics.decoding.insert(layer.hash.clone()) {
                continue;
            }
            let decode = cx.background_executor().spawn(async move {
                let image =
                    layer_png(&layer).and_then(|png| decode_layer(&png, layer.width, layer.height));
                (layer.hash, image)
            });
            cx.spawn(async move |this, cx| {
                let (hash, image) = decode.await;
                this.update(cx, |stage, cx| {
                    stage.graphics.decoding.remove(&hash);
                    let wanted = stage.graphics.wanted_hashes().contains(&hash);
                    match image {
                        Some(image) if wanted => {
                            stage.graphics.images.insert(hash, image);
                        }
                        Some(image) => release_render_image(image, cx),
                        None => {
                            eprintln!("[videorc-app] Program graphics: a picture didn't decode");
                            stage.graphics.failed = true;
                        }
                    }
                    cx.notify();
                })
                .ok();
            })
            .detach();
        }
        cx.notify();
    }

    /// One redraw when the next layer expires (a caption's or the card's
    /// `expiresAt`), instead of a redraw on every poll while any layer can
    /// expire. Each firing schedules the one after.
    fn schedule_graphics_expiry(&mut self, cx: &mut Context<Self>) {
        let now = now_ms();
        self.graphics.expiry = next_expiry(&self.graphics.layers, now).map(|at| {
            // Clamped: a far-off expiry fires at the bound and waits again.
            let wait = expiry_wait(at, now);
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(wait).await;
                this.update(cx, |stage, cx| {
                    stage.schedule_graphics_expiry(cx);
                    cx.notify();
                })
                .ok();
            })
        });
    }

    fn clear_program_graphics(&mut self, cx: &mut Context<Self>) {
        for (_, image) in self.graphics.images.drain() {
            release_render_image(image, cx);
        }
        self.graphics.known = None;
        self.graphics.content = None;
        self.graphics.layers.clear();
        self.graphics.expiry = None;
        self.graphics.failed = false;
        cx.notify();
    }

    /// The graphics over the Program's picture with `avatar` nested among
    /// them (below the comment card, above the rest: `createGraphicsView`'s
    /// slots), and the failure line. Fades redraw every frame only while
    /// one runs.
    pub(super) fn program_graphics_layers(&self, t: &Theme, avatar: AnyElement) -> Vec<AnyElement> {
        let now = now_ms();
        let mut avatar = Some(avatar);
        let mut out: Vec<AnyElement> = Vec::new();
        for layer in &self.graphics.layers {
            if layer.kind == GraphicsKind::Highlight
                && let Some(avatar) = avatar.take()
            {
                out.push(avatar);
            }
            let Some(image) = self.graphics.images.get(&layer.hash) else {
                continue;
            };
            let opacity = graphics_opacity(layer, now);
            if opacity > 0. {
                out.push(
                    div()
                        .absolute()
                        .left(relative(layer.rect.x as f32))
                        .top(relative(layer.rect.y as f32))
                        .w(relative(layer.rect.w as f32))
                        .h(relative(layer.rect.h as f32))
                        .opacity(opacity as f32)
                        .child(img(image.clone()).size_full().object_fit(ObjectFit::Fill))
                        .into_any_element(),
                );
            }
        }
        out.extend(avatar);
        if self.graphics.failed {
            out.push(
                div()
                    .id("show-stage-graphics-failed")
                    .role(gpui::Role::Status)
                    .aria_label(GRAPHICS_PREVIEW_FAILED)
                    .absolute()
                    .left_0()
                    .right_0()
                    .bottom_0()
                    .type_scale(text::META)
                    .text_color(hsla(t.video_ground_muted))
                    .child(GRAPHICS_PREVIEW_FAILED)
                    .into_any_element(),
            );
        }
        out
    }

    /// A banner is fading: the next frame is drawn at once.
    pub(super) fn request_graphics_frame(&self, window: &mut Window) {
        if fading(&self.graphics.layers, now_ms()) {
            window.request_animation_frame();
        }
    }

    /// How many graphics layers the Program draws now (the proof's label).
    pub(super) fn program_graphics_count(&self) -> usize {
        self.graphics
            .layers
            .iter()
            .filter(|layer| self.graphics.images.contains_key(&layer.hash))
            .count()
    }
}
