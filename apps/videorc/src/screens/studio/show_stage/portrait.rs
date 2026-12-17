//! A portrait camera on the Show stage (plan 254 S2, P365; `show-stage.tsx`
//! StageTileView's `isPortrait` / `personFit`, `lib/portrait-fill.ts`): a
//! phone held upright is drawn whole over a blurred, darkened fill of
//! itself, as the program page draws it, never cropped to its middle third.
//!
//! Each person keeps whether their picture is portrait (with the shared
//! rule's hysteresis) and their fill, drawn again about once a second from
//! the frame already decoded for the tile: no second decode, nothing per
//! frame. A replaced fill's texture is handed back on the next render
//! (`cx.drop_image`), so the GPU never keeps one.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::screens::chat_media::release_render_image;
use gpui::{App, ImageId, RenderImage, Window};
use videorc_app_core::guests::layout::StageTileKind;
use videorc_app_core::guests::picture_fit::{
    PORTRAIT_FILL_INTERVAL_MS, Size, TileFit, is_portrait, person_fit, portrait_fill,
};

const FILL_INTERVAL: Duration = Duration::from_millis(PORTRAIT_FILL_INTERVAL_MS);

/// How a tile draws its picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TileDraw {
    /// A landscape camera: it covers the tile, as ever.
    Cover,
    /// A shared screen, or a portrait camera: drawn whole (letterboxed).
    Contain,
}

/// `tileFit(kind) === 'contain' || personFit(portrait).fit === 'contain'`:
/// screens are contained (their edges carry text), people cover unless
/// portrait.
pub(super) fn tile_draw(kind: StageTileKind, portrait: bool) -> TileDraw {
    let person_contained =
        kind == StageTileKind::Person && person_fit(portrait).1 == TileFit::Contain;
    if kind == StageTileKind::Screen || person_contained {
        TileDraw::Contain
    } else {
        TileDraw::Cover
    }
}

struct Fill {
    drawn_at: Instant,
    /// The frame it was drawn from: an unchanged frame is never redrawn.
    frame: ImageId,
    /// The tile's shape it was cut for (canvas units).
    tile: (u32, u32),
    image: Arc<RenderImage>,
}

/// A fill is drawn again once a second while the camera flows, or at once
/// when the tile changes shape (a new layout).
fn fill_is_stale(
    drawn: Option<(Instant, ImageId, (u32, u32))>,
    now: Instant,
    frame: ImageId,
    tile: (u32, u32),
) -> bool {
    match drawn {
        None => true,
        Some((at, drawn_frame, drawn_tile)) => {
            drawn_tile != tile || (drawn_frame != frame && now.duration_since(at) >= FILL_INTERVAL)
        }
    }
}

#[derive(Default)]
struct Person {
    portrait: bool,
    fill: Option<Fill>,
}

/// Every tile's portrait state and fill, keyed by identity. Interior
/// mutability: tiles are drawn from `&self`.
#[derive(Default)]
pub(super) struct PortraitFills {
    people: RefCell<HashMap<String, Person>>,
    /// Identities drawn since the last render began.
    seen: RefCell<HashSet<String>>,
    /// Fills replaced or no longer drawn, for `drop_image` on the next render.
    retired: RefCell<Vec<Arc<RenderImage>>>,
}

impl PortraitFills {
    /// The room closed (or the stage stops drawing): every fill's texture
    /// goes now, since no next render will hand them back.
    pub(super) fn clear(&self, cx: &mut App) {
        self.seen.borrow_mut().clear();
        let mut images: Vec<Arc<RenderImage>> = self
            .people
            .borrow_mut()
            .drain()
            .filter_map(|(_, person)| person.fill.map(|fill| fill.image))
            .collect();
        images.append(&mut self.retired.borrow_mut());
        for image in images {
            release_render_image(image, cx);
        }
    }

    /// Whether any fill or retired texture is still held.
    pub(super) fn holds_textures(&self) -> bool {
        !self.retired.borrow().is_empty()
            || self
                .people
                .borrow()
                .values()
                .any(|person| person.fill.is_some())
    }

    /// At the start of a render: hand back the textures no longer drawn, and
    /// forget the people not drawn last time.
    pub(super) fn begin_render(&self, window: &mut Window, cx: &mut App) {
        let seen = std::mem::take(&mut *self.seen.borrow_mut());
        {
            let mut people = self.people.borrow_mut();
            let mut retired = self.retired.borrow_mut();
            people.retain(|identity, person| {
                let keep = seen.contains(identity);
                if !keep && let Some(fill) = person.fill.take() {
                    retired.push(fill.image);
                }
                keep
            });
        }
        for image in self.retired.borrow_mut().drain(..) {
            cx.drop_image(image, Some(window));
        }
    }

    /// A person tile's picture: whether it is drawn whole, and its fill.
    pub(super) fn person(
        &self,
        identity: &str,
        frame: &Arc<RenderImage>,
        tile: Size,
    ) -> (bool, Option<Arc<RenderImage>>) {
        self.seen.borrow_mut().insert(identity.to_string());
        let size = frame.size(0);
        let (w, h) = (
            i32::from(size.width).max(0) as u32,
            i32::from(size.height).max(0) as u32,
        );
        let mut people = self.people.borrow_mut();
        let person = people.entry(identity.to_string()).or_default();
        person.portrait = is_portrait(
            Size {
                w: f64::from(w),
                h: f64::from(h),
            },
            person.portrait,
        );
        if !person.portrait {
            if let Some(fill) = person.fill.take() {
                self.retired.borrow_mut().push(fill.image);
            }
            return (false, None);
        }
        let key = (tile.w.round() as u32, tile.h.round() as u32);
        let drawn = person
            .fill
            .as_ref()
            .map(|fill| (fill.drawn_at, fill.frame, fill.tile));
        let now = Instant::now();
        if fill_is_stale(drawn, now, frame.id, key) {
            let next = frame
                .as_bytes(0)
                .and_then(|bytes| portrait_fill(bytes, w, h, tile))
                .and_then(|fill| image::RgbaImage::from_raw(fill.width, fill.height, fill.pixels))
                .map(|pixels| Arc::new(RenderImage::new(vec![image::Frame::new(pixels)])));
            if let Some(image) = next
                && let Some(old) = person.fill.replace(Fill {
                    drawn_at: now,
                    frame: frame.id,
                    tile: key,
                    image,
                })
            {
                self.retired.borrow_mut().push(old.image);
            }
        }
        (true, person.fill.as_ref().map(|fill| fill.image.clone()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The room closed: no render hands the fills back, so `clear` does
    /// (the review nit on #2872).
    #[gpui::test]
    fn a_closed_room_hands_back_every_fill(cx: &mut gpui::TestAppContext) {
        let fills = PortraitFills::default();
        let upright = Arc::new(RenderImage::new(vec![image::Frame::new(
            image::RgbaImage::from_pixel(90, 160, image::Rgba([200, 120, 60, 255])),
        )]));
        let (portrait, fill) = fills.person("g_ada", &upright, Size { w: 960., h: 1080. });
        assert!(portrait && fill.is_some());
        assert!(fills.holds_textures());
        cx.update(|cx| fills.clear(cx));
        assert!(!fills.holds_textures());
    }

    #[test]
    fn screens_are_contained_and_people_cover_unless_portrait() {
        assert_eq!(tile_draw(StageTileKind::Screen, false), TileDraw::Contain);
        assert_eq!(tile_draw(StageTileKind::Person, false), TileDraw::Cover);
        assert_eq!(tile_draw(StageTileKind::Person, true), TileDraw::Contain);
    }

    #[test]
    fn the_fill_is_drawn_again_once_a_second_or_when_the_tile_changes_shape() {
        let start = Instant::now();
        let id = || RenderImage::new(vec![image::Frame::new(image::RgbaImage::new(1, 1))]).id;
        let (a, b) = (id(), id());
        assert_ne!(a, b);
        let tile = (960, 1080);
        assert!(fill_is_stale(None, start, a, tile));
        let drawn = Some((start, a, tile));
        // The same frame never needs a new fill.
        assert!(!fill_is_stale(
            drawn,
            start + Duration::from_secs(5),
            a,
            tile
        ));
        // A new frame waits out the interval.
        assert!(!fill_is_stale(
            drawn,
            start + Duration::from_millis(500),
            b,
            tile
        ));
        assert!(fill_is_stale(
            drawn,
            start + Duration::from_millis(1000),
            b,
            tile
        ));
        // A new layout cuts a new window at once.
        assert!(fill_is_stale(drawn, start, a, (1920, 1080)));
    }
}
