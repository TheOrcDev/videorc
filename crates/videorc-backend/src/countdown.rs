//! Plan 268 C1: the "Starting soon" countdown.
//!
//! A countdown is a takeover with a clock drawn on it. Start puts a
//! synthetic takeover ([`COUNTDOWN_SCREEN_ID`]) on the output whose still is
//! the background (the designed "Starting soon still" or a picture
//! takeover), and draws the title and the time onto that background once a
//! second into the compositor's takeover slot (the same slot a video
//! takeover's frames use), so every render path and leg shows it.
//!
//! The backend owns the clock: it runs whatever window is in front, and the
//! deck, the phone and agents see one state. At 0:00 with a scene chosen the
//! backend takes the takeover off and says `countdown.finished`; the Studio
//! puts that scene on stream (scenes are the app's).
//!
//! Refusals are plain `anyhow` errors whose message is the sentence the
//! Studio shows.

use std::sync::Mutex as StdMutex;
use std::time::{Duration, Instant};

use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};
use tiny_skia::Pixmap;

use crate::overlay_raster::canvas::Rgba;
use crate::overlay_raster::text::{Align, Baseline, Font, TextPlacement, fill_text};

/// The synthetic takeover a countdown puts on the output.
pub(crate) const COUNTDOWN_SCREEN_ID: &str = "builtin-countdown";
/// Its name where a takeover's name shows.
pub(crate) const COUNTDOWN_SCREEN_NAME: &str = "Countdown";
/// `countdown.changed`, once a second while one runs and at every change.
pub(crate) const COUNTDOWN_CHANGED_EVENT: &str = "countdown.changed";
/// `countdown.finished {thenSceneId}`: 0:00 with a scene to show.
pub(crate) const COUNTDOWN_FINISHED_EVENT: &str = "countdown.finished";

pub(crate) const MIN_DURATION_MS: u64 = 10_000;
pub(crate) const MAX_DURATION_MS: u64 = (59 * 60 + 59) * 1000;
pub(crate) const MAX_TITLE_CHARS: usize = 40;
pub(crate) const DEFAULT_TITLE: &str = "Starting soon";

pub(crate) const REFUSAL_LENGTH: &str = "Choose a length from 0:10 to 59:59.";
pub(crate) const REFUSAL_TITLE: &str = "Keep the title to 40 characters.";
pub(crate) const REFUSAL_BACKGROUND: &str =
    "Choose a picture takeover to show behind the countdown.";
pub(crate) const REFUSAL_NOT_RUNNING: &str = "No countdown is running.";

/// `countdown.start`.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CountdownStartParams {
    #[serde(default)]
    pub title: Option<String>,
    pub duration_ms: u64,
    #[serde(default)]
    pub background_screen_id: Option<String>,
    #[serde(default)]
    pub then_scene_id: Option<String>,
}

/// `countdown.extend`.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CountdownExtendParams {
    pub delta_ms: i64,
}

/// `countdown.changed` and every countdown RPC's answer.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CountdownStatus {
    pub running: bool,
    pub title: String,
    pub remaining_ms: u64,
    pub duration_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub background_screen_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub then_scene_id: Option<String>,
}

/// `countdown.finished`.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CountdownFinished {
    pub then_scene_id: String,
}

/// The start, checked: the title trimmed (empty shows none), the length in
/// range.
pub(crate) fn validate_start(params: &CountdownStartParams) -> Result<String> {
    if !(MIN_DURATION_MS..=MAX_DURATION_MS).contains(&params.duration_ms) {
        bail!(REFUSAL_LENGTH);
    }
    let title = params
        .title
        .as_deref()
        .map(str::trim)
        .unwrap_or(DEFAULT_TITLE)
        .to_string();
    if title.chars().count() > MAX_TITLE_CHARS {
        bail!(REFUSAL_TITLE);
    }
    Ok(title)
}

/// The clock: "4:59", "10:00", "0:00".
pub(crate) fn format_clock(seconds: u64) -> String {
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

/// The whole seconds shown with `remaining` left: rounded up, so the clock
/// reads 5:00 for the first second and 0:01 for the last.
pub(crate) fn shown_seconds(remaining: Duration) -> u64 {
    remaining.as_millis().div_ceil(1000) as u64
}

/// One countdown's clock.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct CountdownBook {
    pub title: String,
    pub ends_at: Instant,
    pub duration_ms: u64,
    pub background_screen_id: Option<String>,
    pub then_scene_id: Option<String>,
    /// The play this countdown's frames land under.
    pub generation: u64,
}

impl CountdownBook {
    pub(crate) fn remaining(&self, now: Instant) -> Duration {
        self.ends_at.saturating_duration_since(now)
    }

    /// +1 min (or any change), keeping the time left within 0:00 to 59:59.
    pub(crate) fn extend(&mut self, now: Instant, delta_ms: i64) {
        let remaining = self.remaining(now).as_millis() as i64;
        let next = (remaining + delta_ms).clamp(0, MAX_DURATION_MS as i64) as u64;
        self.ends_at = now + Duration::from_millis(next);
        self.duration_ms = self.duration_ms.max(next);
    }

    pub(crate) fn status(&self, now: Instant) -> CountdownStatus {
        CountdownStatus {
            running: true,
            title: self.title.clone(),
            remaining_ms: self.remaining(now).as_millis() as u64,
            duration_ms: self.duration_ms,
            background_screen_id: self.background_screen_id.clone(),
            then_scene_id: self.then_scene_id.clone(),
        }
    }
}

/// The countdown running, if any (one at a time).
#[derive(Default)]
pub(crate) struct CountdownService {
    book: StdMutex<Option<CountdownBook>>,
}

impl CountdownService {
    fn lock(&self) -> std::sync::MutexGuard<'_, Option<CountdownBook>> {
        self.book
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub(crate) fn start(&self, book: CountdownBook) {
        *self.lock() = Some(book);
    }

    /// The running countdown, if it is still `generation`.
    pub(crate) fn current(&self, generation: u64) -> Option<CountdownBook> {
        self.lock()
            .as_ref()
            .filter(|book| book.generation == generation)
            .cloned()
    }

    pub(crate) fn extend(&self, delta_ms: i64) -> Result<CountdownStatus> {
        let mut book = self.lock();
        let Some(book) = book.as_mut() else {
            bail!(REFUSAL_NOT_RUNNING);
        };
        let now = Instant::now();
        book.extend(now, delta_ms);
        Ok(book.status(now))
    }

    /// Ends the countdown; whether one was running.
    pub(crate) fn stop(&self) -> Option<CountdownBook> {
        self.lock().take()
    }

    pub(crate) fn status(&self) -> CountdownStatus {
        self.lock()
            .as_ref()
            .map(|book| book.status(Instant::now()))
            .unwrap_or_default()
    }
}

/// The designed "Starting soon still": a calm navy-to-violet diagonal with a
/// soft lift in the middle, opaque, straight RGBA. On-stream pixels: it does
/// not follow the app theme.
pub(crate) fn starting_soon_still_rgba(width: u32, height: u32) -> Vec<u8> {
    let (from, to) = ([0x1b_u8, 0x23, 0x40], [0x3a_u8, 0x2a, 0x5c]);
    let (w, h) = (width.max(1) as f32, height.max(1) as f32);
    let mut rgba = Vec::with_capacity(width as usize * height as usize * 4);
    for y in 0..height {
        for x in 0..width {
            let (u, v) = (x as f32 / w, y as f32 / h);
            let t = ((u + v) / 2.0).clamp(0.0, 1.0);
            let (dx, dy) = (u - 0.5, v - 0.5);
            let lift = (1.0 - (dx * dx + dy * dy) * 2.5).clamp(0.0, 1.0) * 18.0;
            for channel in 0..3 {
                let base = f32::from(from[channel])
                    + (f32::from(to[channel]) - f32::from(from[channel])) * t;
                rgba.push((base + lift).round().clamp(0.0, 255.0) as u8);
            }
            rgba.push(255);
        }
    }
    rgba
}

/// One countdown frame: the background (straight RGBA, opaque, `width ×
/// height`) with the title and the clock centred on it, in white with a soft
/// shadow. Answers straight BGRA for the takeover slot.
pub(crate) fn render_frame(
    background_rgba: &[u8],
    width: u32,
    height: u32,
    title: &str,
    clock: &str,
) -> Option<Vec<u8>> {
    let mut pixmap = Pixmap::new(width, height)?;
    // The background is opaque, so straight and premultiplied agree.
    pixmap.data_mut().copy_from_slice(background_rgba);
    let short = width.min(height) as f32;
    let tall = height as f32;
    let clock_px = (tall * 0.16).min(short * 0.28).max(12.0);
    let title_px = (tall * 0.05).min(short * 0.09).max(11.0);
    let centre_x = width as f32 / 2.0;
    let centre_y = height as f32 / 2.0;
    let shadow = Rgba::new(0, 0, 0, 0.35);
    let white = Rgba::new(255, 255, 255, 1.0);
    let max_width = Some(width as f32 * 0.9);
    let clock_y = if title.is_empty() {
        centre_y
    } else {
        centre_y + title_px * 0.9
    };
    let offset = (short / 360.0).max(1.0);
    if !title.is_empty() {
        let place = TextPlacement {
            x: centre_x,
            y: clock_y - clock_px * 0.55 - title_px * 0.6,
            align: Align::Center,
            baseline: Baseline::Middle,
            max_width,
        };
        let font = Font::new(title_px, 600);
        fill_text(&mut pixmap, title, font, place, shadow, 0.0, offset * 2.0);
        fill_text(&mut pixmap, title, font, place, white, 0.0, 0.0);
    }
    let place = TextPlacement {
        x: centre_x,
        y: clock_y,
        align: Align::Center,
        baseline: Baseline::Middle,
        max_width,
    };
    let font = Font::new(clock_px, 700);
    fill_text(&mut pixmap, clock, font, place, shadow, 0.0, offset * 3.0);
    fill_text(&mut pixmap, clock, font, place, white, 0.0, 0.0);
    let mut bgra = pixmap.take();
    for pixel in bgra.chunks_exact_mut(4) {
        pixel.swap(0, 2);
        pixel[3] = 255;
    }
    Some(bgra)
}

/// A picture takeover's still, covered over `width × height` (cropped,
/// never letterboxed, like the takeover layer), as straight opaque RGBA.
pub(crate) fn cover_background(path: &std::path::Path, width: u32, height: u32) -> Result<Vec<u8>> {
    let image = image::open(path)?.to_rgba8();
    let (sw, sh) = (image.width().max(1) as f32, image.height().max(1) as f32);
    let scale = (width as f32 / sw).max(height as f32 / sh);
    let (rw, rh) = (
        ((sw * scale).round() as u32).max(width),
        ((sh * scale).round() as u32).max(height),
    );
    let resized = image::imageops::resize(&image, rw, rh, image::imageops::FilterType::Triangle);
    let (x, y) = ((rw - width) / 2, (rh - height) / 2);
    let cropped = image::imageops::crop_imm(&resized, x, y, width, height).to_image();
    let mut rgba = cropped.into_raw();
    for pixel in rgba.chunks_exact_mut(4) {
        pixel[3] = 255;
    }
    Ok(rgba)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn params(duration_ms: u64, title: Option<&str>) -> CountdownStartParams {
        CountdownStartParams {
            title: title.map(str::to_string),
            duration_ms,
            background_screen_id: None,
            then_scene_id: None,
        }
    }

    #[test]
    fn a_start_is_checked_with_the_plans_sentences() {
        assert_eq!(
            validate_start(&params(300_000, None)).unwrap(),
            DEFAULT_TITLE
        );
        assert_eq!(
            validate_start(&params(300_000, Some("  Back soon "))).unwrap(),
            "Back soon"
        );
        assert_eq!(validate_start(&params(300_000, Some(""))).unwrap(), "");
        assert_eq!(
            validate_start(&params(9_999, None))
                .unwrap_err()
                .to_string(),
            REFUSAL_LENGTH
        );
        assert_eq!(
            validate_start(&params(MAX_DURATION_MS + 1, None))
                .unwrap_err()
                .to_string(),
            REFUSAL_LENGTH
        );
        assert!(validate_start(&params(MAX_DURATION_MS, None)).is_ok());
        let long = "x".repeat(41);
        assert_eq!(
            validate_start(&params(60_000, Some(&long)))
                .unwrap_err()
                .to_string(),
            REFUSAL_TITLE
        );
    }

    #[test]
    fn the_clock_reads_whole_seconds_rounded_up() {
        assert_eq!(format_clock(299), "4:59");
        assert_eq!(format_clock(600), "10:00");
        assert_eq!(format_clock(0), "0:00");
        assert_eq!(shown_seconds(Duration::from_millis(300_000)), 300);
        assert_eq!(shown_seconds(Duration::from_millis(299_001)), 300);
        assert_eq!(shown_seconds(Duration::from_millis(299_000)), 299);
        assert_eq!(shown_seconds(Duration::from_millis(1)), 1);
        assert_eq!(shown_seconds(Duration::ZERO), 0);
    }

    #[test]
    fn extend_adds_time_within_the_limits() {
        let now = Instant::now();
        let mut book = CountdownBook {
            title: DEFAULT_TITLE.into(),
            ends_at: now + Duration::from_secs(30),
            duration_ms: 300_000,
            background_screen_id: None,
            then_scene_id: Some("scene-main".into()),
            generation: 1,
        };
        book.extend(now, 60_000);
        assert_eq!(book.remaining(now), Duration::from_secs(90));
        book.extend(now, -120_000);
        assert_eq!(book.remaining(now), Duration::ZERO);
        book.extend(now, 99 * 60_000);
        assert_eq!(book.remaining(now), Duration::from_millis(MAX_DURATION_MS));
        let status = book.status(now);
        assert!(status.running);
        assert_eq!(status.then_scene_id.as_deref(), Some("scene-main"));
    }

    #[test]
    fn the_service_runs_one_countdown() {
        let service = CountdownService::default();
        assert!(!service.status().running);
        assert_eq!(
            service.extend(60_000).unwrap_err().to_string(),
            REFUSAL_NOT_RUNNING
        );
        let now = Instant::now();
        service.start(CountdownBook {
            title: "Starting soon".into(),
            ends_at: now + Duration::from_secs(10),
            duration_ms: 10_000,
            background_screen_id: None,
            then_scene_id: None,
            generation: 7,
        });
        assert!(service.current(7).is_some());
        assert!(service.current(6).is_none());
        assert!(service.status().running);
        assert!(service.extend(60_000).unwrap().remaining_ms > 60_000);
        assert!(service.stop().is_some());
        assert!(!service.status().running);
    }

    fn mean_luma_in(bgra: &[u8], width: u32, rect: (u32, u32, u32, u32)) -> f32 {
        let (x0, y0, x1, y1) = rect;
        let mut sum = 0.0;
        let mut count = 0.0;
        for y in y0..y1 {
            for x in x0..x1 {
                let i = ((y * width + x) * 4) as usize;
                sum += 0.0722 * f32::from(bgra[i])
                    + 0.7152 * f32::from(bgra[i + 1])
                    + 0.2126 * f32::from(bgra[i + 2]);
                count += 1.0;
            }
        }
        sum / count
    }

    /// The clock is drawn in the middle of the frame on 16:9 and 9:16, the
    /// corners stay the background, and the picture changes as the time
    /// does.
    #[test]
    fn a_frame_draws_the_clock_in_the_middle_on_both_shapes() {
        for (width, height) in [(320u32, 180u32), (180, 320)] {
            let background = starting_soon_still_rgba(width, height);
            let at_five =
                render_frame(&background, width, height, "Starting soon", "5:00").unwrap();
            let at_four =
                render_frame(&background, width, height, "Starting soon", "4:59").unwrap();
            assert_eq!(at_five.len(), (width * height * 4) as usize);
            assert!(
                at_five.chunks_exact(4).all(|pixel| pixel[3] == 255),
                "opaque"
            );
            let middle = (width / 4, height * 2 / 5, width * 3 / 4, height * 3 / 5);
            let corner = (0, 0, width / 10, height / 10);
            assert!(
                mean_luma_in(&at_five, width, middle) > mean_luma_in(&at_five, width, corner) + 8.0,
                "{width}x{height}: white text lifts the middle"
            );
            assert_ne!(
                at_five, at_four,
                "{width}x{height}: the frame follows the time"
            );
            // The corner is untouched background.
            let corner_bg: Vec<u8> = background[..4].to_vec();
            assert_eq!(
                [at_five[2], at_five[1], at_five[0]],
                [corner_bg[0], corner_bg[1], corner_bg[2]]
            );
        }
    }
}
