//! The player's picture: on macOS the native element (IOSurface frames on
//! a layer of the player's own view), on Windows and Linux the CPU-ring
//! element (`videorc_preview::cpu_playback`: the backend's playback ring,
//! put on the screen by the live preview's presenter: Linux's child above
//! GPUI's drawing, Windows' GPUI image in the slot, gap B5). They have the
//! same API, so the open, resume and visibility rules below are one.

use super::*;
#[cfg(target_os = "macos")]
use crate::preview::macos::{HostView, ViewHost, tune_video_layer};
#[cfg(not(any(target_os = "macos", target_os = "linux")))]
use crate::preview::{PreviewImage, WakeGate, render_image};
#[cfg(not(target_os = "macos"))]
use videorc_preview::cpu_playback::{PlaybackElement, PlaybackView};
#[cfg(target_os = "macos")]
use videorc_preview::playback::{PlaybackElement, PlaybackView};

pub(super) struct Native {
    pub element: Option<PlaybackElement>,
    #[cfg(target_os = "macos")]
    pub host: HostView,
    /// Windows: the recording's newest frame as a GPUI image, in its own
    /// entity so only it redraws per frame.
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    pub image: Entity<PreviewImage>,
    pub before_frame: u64,
    last_status: Option<PlaybackStatus>,
}
/// The frames that reached the picture: on macOS the layer's presented
/// count (a hidden layer still presents); on Windows and Linux the frames the
/// presenter took, since a hidden presenter only acknowledges them and its
/// presented count would wait for the show that waits for it.
#[cfg(target_os = "macos")]
fn reached_frames(view: &PlaybackView) -> u64 {
    view.presented_frames
}
#[cfg(not(target_os = "macos"))]
fn reached_frames(view: &PlaybackView) -> u64 {
    view.delivered_frames
}

impl Drop for Native {
    fn drop(&mut self) {
        if let Some(element) = self.element.take() {
            element.stop();
        }
    }
}
impl Player {
    #[cfg(target_os = "macos")]
    pub(super) fn start_native(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let host = HostView::new(window, cx)?;
        let mut element = PlaybackElement::start(
            &self.runtime,
            self.files.backend.clone(),
            self.logger.clone(),
        )?;
        if element.attach(&ViewHost::of(&host.view)).is_err() {
            element.stop();
            return Err("Playback isn't available in this window.".into());
        }
        tune_video_layer(&host.view, 0.);
        element.set_visible(false);
        let mut watch = element
            .view_watch()
            .ok_or("Playback isn't available in this window.")?;
        self.native = Some(Native {
            element: Some(element),
            host,
            before_frame: 0,
            last_status: None,
        });
        cx.spawn(async move |entity, cx| {
            loop {
                let view = watch.borrow_and_update().clone();
                if entity
                    .update(cx, |this, cx| this.note_playback(view, cx))
                    .is_err()
                {
                    break;
                }
                if watch.changed().await.is_err() {
                    break;
                }
            }
        })
        .detach();
        Ok(())
    }
    /// Windows and Linux: the CPU-ring element, hidden until the first
    /// frame of the recording reached its presenter. On Linux the
    /// presenter's child goes into this window, above GPUI's drawing; on
    /// Windows the reader's frames wait in the image presenter's mailbox and
    /// this player paints the newest in its slot on each wake.
    #[cfg(not(target_os = "macos"))]
    pub(super) fn start_native(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let mut element = PlaybackElement::start(
            &self.runtime,
            self.files.backend.clone(),
            self.logger.clone(),
        )?;
        element.set_visible(false);
        // The waker before the attach, so the first frame finds it.
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        let mut wakes = {
            let gate = Arc::new(WakeGate::default());
            let (wake_tx, wake_rx) = tokio::sync::mpsc::unbounded_channel::<()>();
            let arming = gate.clone();
            element.image_presenter().set_waker(Some(Arc::new(move || {
                if arming.arm() {
                    let _ = wake_tx.send(());
                }
            })));
            (gate, wake_rx)
        };
        if let Err(error) = element.attach(&*window) {
            self.logger.log(
                videorc_app_core::Level::Error,
                &format!("[player] the presenter did not attach: {error}"),
            );
            element.stop();
            return Err("Playback isn't available in this window.".into());
        }
        #[cfg(target_os = "linux")]
        {
            let parent_window = window.window_handle();
            let (redraw_parent, mut redraw_requests) = tokio::sync::mpsc::channel(1);
            element.watch_wayland_parent_redraw(redraw_parent);
            cx.spawn(async move |entity, cx| {
                while redraw_requests.recv().await.is_some() {
                    if entity.upgrade().is_none()
                        || parent_window
                            .update(cx, |_, window, _| window.refresh())
                            .is_err()
                    {
                        break;
                    }
                }
            })
            .detach();
        }
        let mut watch = element
            .view_watch()
            .ok_or("Playback isn't available in this window.")?;
        self.native = Some(Native {
            element: Some(element),
            #[cfg(not(any(target_os = "macos", target_os = "linux")))]
            image: cx.new(|cx| PreviewImage::new(videorc_kit::tokens::radius::ROW, cx)),
            before_frame: 0,
            last_status: None,
        });
        cx.spawn(async move |entity, cx| {
            loop {
                let view = watch.borrow_and_update().clone();
                if entity
                    .update(cx, |this, cx| this.note_playback(view, cx))
                    .is_err()
                {
                    break;
                }
                if watch.changed().await.is_err() {
                    break;
                }
            }
        })
        .detach();
        // The reader's wakes: paint the mailbox's newest frame. The channel
        // closes when the element's presenter goes (stop), and the loop
        // with it.
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        cx.spawn(async move |entity, cx| {
            while wakes.1.recv().await.is_some() {
                wakes.0.clear();
                if entity.update(cx, |this, cx| this.paint_latest(cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        Ok(())
    }

    /// Windows: the mailbox's newest frame becomes the slot's image; only
    /// the image's entity redraws. A wake that lands after the player closed
    /// or hid (one queued before `stop_playback`) takes nothing: the frame
    /// stays in the mailbox, where latest-wins and the show's kick handle it,
    /// instead of the image holding a frame no one shows (#3160 review).
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    fn paint_latest(&mut self, cx: &mut Context<Self>) {
        if !self.active {
            return;
        }
        let Some(native) = self.native.as_ref() else {
            return;
        };
        let Some(element) = native.element.as_ref() else {
            return;
        };
        if !element.visible() {
            return;
        }
        let image = native.image.clone();
        let Some(frame) = element.image_presenter().take_latest() else {
            // A kick with nothing new: draw the image held again.
            image.update(cx, |_, cx| cx.notify());
            return;
        };
        let (frame_id, width, height) = (frame.frame_id, frame.width, frame.height);
        match render_image(frame) {
            Some(next) => image.update(cx, |image, cx| image.show(Some(next), cx)),
            None => self.logger.log(
                videorc_app_core::Level::Warn,
                &format!("[player] frame {frame_id} ({width}x{height}) doesn't make an image"),
            ),
        }
    }

    /// Windows: a hidden player (a recording opening, the player stopped)
    /// lets its held frame go, so the next recording never shows the last
    /// one's picture before its own first frame.
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    pub(super) fn sync_picture(&mut self, cx: &mut Context<Self>) {
        let Some(native) = self.native.as_ref() else {
            return;
        };
        let shown = native
            .element
            .as_ref()
            .is_some_and(PlaybackElement::visible);
        if !shown && native.image.read(cx).holds_image() {
            native.image.update(cx, |image, cx| image.show(None, cx));
        }
    }

    /// macOS and Linux: the presenter draws the picture outside GPUI.
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub(super) fn sync_picture(&mut self, _cx: &mut Context<Self>) {}

    /// Windows: the player entity's release lets its last frame leave
    /// GPUI's atlas, as `stop` does through `stop_playback`, for a player
    /// released while still open (#3160 review).
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    pub(super) fn release_picture(&mut self, cx: &mut gpui::App) {
        if let Some(native) = self.native.as_ref() {
            native.image.update(cx, |image, cx| image.show(None, cx));
        }
    }

    /// macOS and Linux: GPUI holds no frame of the recording.
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub(super) fn release_picture(&mut self, _cx: &mut gpui::App) {}

    pub(super) fn open_native(&mut self) {
        if !self.active || !self.playable || !self.need_open {
            return;
        }
        let Some(native) = self.native.as_mut() else {
            return;
        };
        let Some(element) = native.element.as_mut() else {
            return;
        };
        let view = element.view();
        if !view.connected {
            return;
        }
        let Some(session) = &self.session else {
            return;
        };
        native.before_frame = reached_frames(&view);
        element.set_visible(false);
        self.opening_from = view.status.playback_id;
        self.need_open = false;
        self.resume_in_flight = None;
        #[cfg(debug_assertions)]
        let seeded_ready = self
            .smoke_seed
            .as_ref()
            .is_some_and(|seed| seed.ready == Some(true));
        #[cfg(not(debug_assertions))]
        let seeded_ready = false;
        if !seeded_ready {
            self.status = PlaybackStatus::closed(String::new());
        }
        element.open(&session.session_id, Some(1920), Some(1080));
    }
    fn note_playback(&mut self, view: PlaybackView, cx: &mut Context<Self>) {
        // Frame notifications can repeat an unchanged failure/open reply.
        // Only a new status may consume the one automatic retry or update
        // remembered resume state (especially before a queued seek answers).
        let new_status = self.native.as_mut().is_some_and(|native| {
            let changed = native.last_status.as_ref() != Some(&view.status);
            native.last_status = Some(view.status.clone());
            changed
        });
        #[cfg(debug_assertions)]
        let seeded_ready = self
            .smoke_seed
            .as_ref()
            .is_some_and(|seed| seed.ready == Some(true));
        #[cfg(not(debug_assertions))]
        let seeded_ready = false;
        let was_connected = self.connected;
        self.connected = seeded_ready || view.connected;
        if !self.active {
            return;
        }
        if !was_connected && view.connected && self.playable {
            self.need_open = true;
            self.resume = self.session.as_mut().map(p::PlayerSession::retry);
        }
        if self.need_open {
            self.open_native();
            self.sync_picture(cx);
            cx.notify();
            return;
        }
        let belongs = self
            .session
            .as_ref()
            .is_some_and(|p| view.status.session_id.as_deref() == Some(p.session_id.as_str()));
        let fresh = belongs
            && view.status.playback_id.is_some()
            && view.status.playback_id != self.opening_from;
        let ready = fresh
            && matches!(
                view.status.state,
                PlaybackState::Paused | PlaybackState::Playing | PlaybackState::Ended
            );
        let mut shown_changed = false;
        if let Some(native) = self.native.as_mut()
            && let Some(element) = native.element.as_mut()
        {
            let shown = ready && reached_frames(&view) > native.before_frame;
            shown_changed = shown != element.visible();
            element.set_visible(shown);
        }
        self.sync_picture(cx);
        // Windows draws the picture in the slot: a show or hide redraws it.
        if shown_changed {
            cx.notify();
        }

        let resuming = ready && self.resume.is_some();
        if ready && let Some(mut resume) = self.resume.take() {
            resume.at_ms = resume.at_ms.min(view.status.duration_ms);
            self.resume_in_flight = Some(resume);
            if let Some(element) = self.native.as_ref().and_then(|n| n.element.as_ref()) {
                element.set_muted(self.desired_muted);
                if resume.at_ms > 0 {
                    element.seek(resume.at_ms.min(view.status.duration_ms));
                }
                if resume.playing {
                    element.play();
                }
            }
        }

        if let Some(resume) = self.resume_in_flight {
            let positioned = if resume.playing {
                view.status.position_ms >= resume.at_ms.saturating_sub(100)
            } else {
                view.status.position_ms.abs_diff(resume.at_ms) <= 100
            };
            let playing = (view.status.state == PlaybackState::Playing) == resume.playing
                || view.status.state == PlaybackState::Ended;
            if ready && positioned && playing && !resuming {
                self.resume_in_flight = None;
            }
        }
        if (!resuming
            && (self.resume_in_flight.is_none() || view.status.state == PlaybackState::Failed)
            && new_status
            && (fresh
                || (view.status.state == PlaybackState::Failed
                    && (belongs || view.status.session_id.is_none()))))
            && let Some(resume) = self.session.as_mut().and_then(|p| p.note(&view.status))
        {
            self.resume = Some(resume);
            self.need_open = true;
            self.open_native();
            self.sync_picture(cx);
            cx.notify();
            return;
        }

        let changed = self.status.state != view.status.state
            || self.status.position_ms / 100 != view.status.position_ms / 100
            || self.status.duration_ms != view.status.duration_ms
            || self.status.muted != view.status.muted
            || self.status.refusal != view.status.refusal
            || self.connected != was_connected;
        if !seeded_ready
            && (fresh
                || (new_status
                    && matches!(
                        view.status.state,
                        PlaybackState::Failed | PlaybackState::Closed
                    )))
        {
            self.status = view.status;
        }
        self.after_status(cx);
        let failed = view.last_error.is_some();
        let had_error = self.error.is_some();
        if failed {
            self.error = Some(p::media_error_copy(None).into());
        } else if ready && self.error.as_deref() == Some(p::media_error_copy(None)) {
            self.error = None;
        }
        if changed || failed != had_error {
            cx.notify();
        }
    }
    #[cfg(target_os = "macos")]
    pub(super) fn slot(&self, cx: &Context<Self>) -> gpui::AnyElement {
        let mut slot = gpui::div()
            .relative()
            .w_full()
            .h(gpui::px(self.slot_height))
            .overflow_hidden();
        if self.active
            && let Some(native) = self.native.as_ref()
        {
            let weak = cx.entity().downgrade();
            slot = slot.child(native.host.native.clone()).child(
                gpui::canvas(
                    move |bounds, _, cx| {
                        let _ = weak.update(cx, |this, _| {
                            this.smoke_slot = Some(bounds);
                            if let Some(native) = this.native.as_mut()
                                && let Some(element) = native.element.as_mut()
                            {
                                element.place(videorc_preview::LayerRect {
                                    x: 0.,
                                    y: 0.,
                                    width: f64::from(bounds.size.width),
                                    height: f64::from(bounds.size.height),
                                });
                                tune_video_layer(&native.host.view, 0.);
                            }
                        });
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .top_0()
                .left_0()
                .size_full(),
            );
        }

        slot.into_any_element()
    }

    /// Windows and Linux: the slot the presenter follows. On Linux GPUI
    /// draws nothing under the child but the video ground; on Windows GPUI
    /// draws the recording's image on that ground once its first frame
    /// reached the presenter.
    #[cfg(not(target_os = "macos"))]
    pub(super) fn slot(&self, cx: &Context<Self>) -> gpui::AnyElement {
        let t = videorc_kit::tokens::DARK;
        let mut slot = gpui::div()
            .relative()
            .w_full()
            .h(gpui::px(self.slot_height))
            .overflow_hidden()
            .rounded(gpui::px(videorc_kit::tokens::radius::ROW))
            .bg(videorc_kit::theme::hsla(t.video_ground));
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        if self.active
            && let Some(native) = self.native.as_ref()
            && native
                .element
                .as_ref()
                .is_some_and(PlaybackElement::visible)
        {
            slot = slot.child(native.image.clone());
        }
        if self.active && self.native.is_some() {
            let weak = cx.entity().downgrade();
            slot = slot.child(
                gpui::canvas(
                    move |bounds, window, cx| {
                        let scale = f64::from(window.scale_factor());
                        let _ = weak.update(cx, |this, _| {
                            // The slot in window points, for the smokes'
                            // picture read (`session-player-sample`).
                            this.smoke_slot = Some(bounds);
                            if let Some(element) =
                                this.native.as_mut().and_then(|n| n.element.as_mut())
                            {
                                // The presenter places in the window's own
                                // logical points.
                                element.place(
                                    videorc_preview::LayerRect {
                                        x: f64::from(bounds.origin.x),
                                        y: f64::from(bounds.origin.y),
                                        width: f64::from(bounds.size.width),
                                        height: f64::from(bounds.size.height),
                                    },
                                    scale,
                                );
                            }
                        });
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .top_0()
                .left_0()
                .size_full(),
            );
        }
        slot.into_any_element()
    }
}
