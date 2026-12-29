//! First-run setup's pictures, shipped in the binary as Electron's renderer
//! ships them: the app icon beside the Welcome title, the Liquid Chrome
//! poster behind the card (`welcome-backdrop.tsx`), and each live
//! background's thumbnails: first run's tiles show the first look
//! (`liveBackgroundThumbnail(id, LIVE_BACKGROUND_DEFAULT_LOOKS[id])`), the
//! Images page's tiles the look each one is set to.

use std::io::Cursor;
use std::sync::{Arc, OnceLock};

use gpui::{Image, ImageFormat};
use image::{ExtendedColorType, ImageEncoder, ImageReader};

const LOGO: &[u8] = include_bytes!("../../../../desktop/src/renderer/src/assets/videorc-logo.png");

/// `WELCOME_BACKDROP.look` is `polished`: its poster is the still the
/// backdrop paints first and keeps whenever it can't move.
const POSTER: &[u8] = include_bytes!(
    "../../../../desktop/src/renderer/src/assets/backgrounds/live-liquid-chrome-polished.webp"
);

/// One look's thumbnail (`live-thumbs/live-<id>-<look>.webp`, the poster
/// scaled down: the first frame a click shows).
macro_rules! thumb {
    ($id:literal, $look:literal) => {
        (
            $id,
            $look,
            include_bytes!(concat!(
                "../../../../desktop/src/renderer/src/assets/backgrounds/live-thumbs/live-",
                $id,
                "-",
                $look,
                ".webp"
            )) as &[u8],
        )
    };
}

/// Every live background's every look (`LIVE_BACKGROUND_THUMBNAILS`), in
/// `LIVE_BACKGROUND_IDS` order with each id's looks in catalogue order.
const THUMBS: &[(&str, &str, &[u8])] = &[
    thumb!("silk", "satin"),
    thumb!("silk", "champagne"),
    thumb!("silk", "midnight"),
    thumb!("side-rays", "sunbeam"),
    thumb!("side-rays", "moonlight"),
    thumb!("side-rays", "spotlight"),
    thumb!("plasma-wave", "plasma"),
    thumb!("plasma-wave", "ember"),
    thumb!("plasma-wave", "glacier"),
    thumb!("liquid-chrome", "polished"),
    thumb!("liquid-chrome", "gold"),
    thumb!("liquid-chrome", "mercury"),
    thumb!("line-waves", "silk"),
    thumb!("line-waves", "gold"),
    thumb!("line-waves", "aurora"),
    thumb!("beams", "studio"),
    thumb!("beams", "chrome"),
    thumb!("beams", "ember"),
    thumb!("color-bends", "default"),
    thumb!("color-bends", "ember"),
    thumb!("color-bends", "ocean"),
    thumb!("dither", "classic"),
    thumb!("dither", "amber"),
    thumb!("dither", "blueprint"),
    thumb!("ferrofluid", "studio"),
    thumb!("ferrofluid", "ember"),
    thumb!("ferrofluid", "frost"),
    thumb!("ghost-fibers", "violet"),
    thumb!("ghost-fibers", "fiber"),
    thumb!("ghost-fibers", "ember"),
    thumb!("veils", "cold-veil"),
    thumb!("veils", "ember"),
    thumb!("veils", "paper"),
    thumb!("smoke", "wisps"),
    thumb!("smoke", "low-fog"),
    thumb!("smoke", "incense"),
    thumb!("topography", "night-lines"),
    thumb!("topography", "guide-glow"),
    thumb!("topography", "graphite"),
    thumb!("dot-field", "night-relief"),
    thumb!("dot-field", "reeds"),
    thumb!("dot-field", "drum-skin"),
    thumb!("pixel-valley", "dusk"),
    thumb!("rainy-window", "evening"),
    thumb!("canyon", "sandstone"),
    thumb!("cloudbank", "storm-light"),
    thumb!("frost", "blue-ice"),
    thumb!("sea-villa", "daylight"),
    thumb!("robot-room", "neon"),
];

/// The app icon (`assets/videorc-logo.png`).
pub fn logo() -> Arc<Image> {
    static IMAGE: OnceLock<Arc<Image>> = OnceLock::new();
    IMAGE
        .get_or_init(|| Arc::new(Image::from_bytes(ImageFormat::Png, LOGO.to_vec())))
        .clone()
}

/// The Liquid Chrome poster as it is, for the dark backdrop.
pub fn poster() -> Arc<Image> {
    static IMAGE: OnceLock<Arc<Image>> = OnceLock::new();
    IMAGE
        .get_or_init(|| Arc::new(Image::from_bytes(ImageFormat::Webp, POSTER.to_vec())))
        .clone()
}

/// The poster turned around (`invert(1)`, plan 208 D3), PNG-encoded: white
/// liquid with black reflections, for the light backdrop. Slow enough to run
/// off the main thread, once.
pub fn inverted_poster_png() -> Option<Vec<u8>> {
    let mut picture = ImageReader::new(Cursor::new(POSTER))
        .with_guessed_format()
        .ok()?
        .decode()
        .ok()?;
    picture.invert();
    let rgba = picture.to_rgba8();
    let mut out = Vec::new();
    image::codecs::png::PngEncoder::new(&mut out)
        .write_image(
            rgba.as_raw(),
            rgba.width(),
            rgba.height(),
            ExtendedColorType::Rgba8,
        )
        .ok()?;
    Some(out)
}

/// A live background's thumbnail in its first look (first run's tiles).
pub fn live_thumb(id: &str) -> Option<Arc<Image>> {
    live_look_thumb(id, "")
}

/// `liveBackgroundThumbnail(id, look)`: the thumbnail of the look a live
/// background shows, its first look when `look` isn't one of its own.
/// Each is decoded once.
pub fn live_look_thumb(id: &str, look: &str) -> Option<Arc<Image>> {
    static IMAGES: OnceLock<Vec<(&'static str, &'static str, Arc<Image>)>> = OnceLock::new();
    let images = IMAGES.get_or_init(|| {
        THUMBS
            .iter()
            .map(|(id, look, bytes)| {
                (
                    *id,
                    *look,
                    Arc::new(Image::from_bytes(ImageFormat::Webp, bytes.to_vec())),
                )
            })
            .collect()
    });
    let shown = videorc_app_core::assets::live_background_shown_look(id, look)?;
    images
        .iter()
        .find(|(known, known_look, _)| *known == id && *known_look == shown)
        .map(|(_, _, image)| image.clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use videorc_app_core::assets::{live_background_looks, live_backgrounds_offered};

    #[test]
    fn every_catalogue_look_has_its_own_thumbnail() {
        let mut looks = 0;
        for id in live_backgrounds_offered() {
            for (look, _) in live_background_looks(id) {
                assert!(
                    THUMBS.iter().any(|(i, l, _)| i == id && l == look),
                    "{id} {look}"
                );
                looks += 1;
            }
        }
        assert_eq!(THUMBS.len(), looks);
    }

    #[test]
    fn a_tile_shows_its_chosen_look_and_falls_back_to_the_first() {
        let midnight = live_look_thumb("silk", "midnight").expect("a thumb");
        let satin = live_look_thumb("silk", "satin").expect("a thumb");
        assert_ne!(midnight.bytes(), satin.bytes());
        // An unknown look shows the first look, as Electron's liveBackgroundLook.
        assert_eq!(
            live_look_thumb("silk", "gone").unwrap().bytes(),
            satin.bytes()
        );
        assert_eq!(live_thumb("silk").unwrap().bytes(), satin.bytes());
        assert!(live_look_thumb("nope", "x").is_none());
    }
}
