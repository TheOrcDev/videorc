//! A small copy of a picture file, for a tile (plan 280).
//!
//! GPUI keeps every picture it drew, decoded and again in the window's sprite
//! atlas, for as long as the app runs. The Images page's ten bundled
//! backgrounds are 1672×941 each, so one look at that page held about 126 MB
//! for tiles a fraction of that size. [`thumbnail`] decodes the file the way
//! `img(path)` does (off the main thread, through GPUI's own loader) and
//! keeps only a copy no larger than the tile needs.

use std::path::PathBuf;
use std::sync::Arc;

use gpui::{App, Asset, ImageAssetLoader, ImageCacheError, ImageSource, RenderImage, Resource};

/// The longest side a gallery tile's picture keeps, in pixels: past the
/// widest tile of a five-across gallery at 2x, so the copy looks the same.
pub const TILE_EDGE: u32 = 960;

/// `path` as an image source whose decoded copy is at most `edge` pixels on
/// its longest side. Smaller pictures and animated ones stay as they are.
pub fn thumbnail(path: PathBuf, edge: u32) -> ImageSource {
    let source = ThumbnailSource { path, edge };
    ImageSource::from(move |window: &mut gpui::Window, cx: &mut App| {
        window.use_asset::<Thumbnail>(&source, cx)
    })
}

#[derive(Debug, Clone, Hash)]
struct ThumbnailSource {
    path: PathBuf,
    edge: u32,
}

/// The loader [`thumbnail`] caches under, one entry a file and size.
enum Thumbnail {}

impl Asset for Thumbnail {
    type Source = ThumbnailSource;
    type Output = Result<Arc<RenderImage>, ImageCacheError>;

    fn load(
        source: Self::Source,
        cx: &mut App,
    ) -> impl Future<Output = Self::Output> + Send + 'static {
        let full = ImageAssetLoader::load(Resource::Path(source.path.into()), cx);
        async move { full.await.map(|picture| shrunk(picture, source.edge)) }
    }
}

/// The size `width`×`height` fits in `edge` at; `None` when it fits already.
fn fitted(width: u32, height: u32, edge: u32) -> Option<(u32, u32)> {
    let longest = width.max(height);
    if longest <= edge || edge == 0 {
        return None;
    }
    let scale = |side: u32| {
        let scaled =
            (u64::from(side) * u64::from(edge) + u64::from(longest) / 2) / u64::from(longest);
        (scaled as u32).max(1)
    };
    Some((scale(width), scale(height)))
}

/// `picture` no larger than `edge` on its longest side; the same picture when
/// it fits already or moves.
pub fn shrunk(picture: Arc<RenderImage>, edge: u32) -> Arc<RenderImage> {
    if picture.frame_count() != 1 {
        return picture;
    }
    let size = picture.size(0);
    let (width, height) = (size.width.0.max(0) as u32, size.height.0.max(0) as u32);
    let small = fitted(width, height, edge).and_then(|(to_width, to_height)| {
        let full = image::ImageBuffer::<image::Rgba<u8>, &[u8]>::from_raw(
            width,
            height,
            picture.as_bytes(0)?,
        )?;
        // The bytes are BGRA; an average per channel doesn't mind the order.
        if full.pixels().all(|pixel| pixel.0[3] == 255) {
            return Some(image::imageops::thumbnail(&full, to_width, to_height));
        }
        // A cut-out: average colors by how much they show, or the hidden
        // color of clear pixels would edge the picture.
        let mut weighted = image::RgbaImage::from_raw(width, height, full.as_raw().to_vec())?;
        for pixel in weighted.pixels_mut() {
            let alpha = u32::from(pixel.0[3]);
            for channel in &mut pixel.0[..3] {
                *channel = ((u32::from(*channel) * alpha + 127) / 255) as u8;
            }
        }
        let mut small = image::imageops::thumbnail(&weighted, to_width, to_height);
        for pixel in small.pixels_mut() {
            let alpha = u32::from(pixel.0[3]);
            for channel in &mut pixel.0[..3] {
                *channel = (u32::from(*channel) * 255 + alpha / 2)
                    .checked_div(alpha)
                    .map_or(0, |value| value.min(255) as u8);
            }
        }
        Some(small)
    });
    match small {
        Some(small) => Arc::new(RenderImage::new(vec![image::Frame::new(small)])),
        None => picture,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture(width: u32, height: u32) -> Arc<RenderImage> {
        let pixels = image::RgbaImage::from_fn(width, height, |x, _| {
            // Left half one color, right half another, as BGRA bytes.
            if x < width / 2 {
                image::Rgba([200, 10, 20, 255])
            } else {
                image::Rgba([0, 90, 250, 255])
            }
        });
        Arc::new(RenderImage::new(vec![image::Frame::new(pixels)]))
    }

    #[test]
    fn a_bundled_background_keeps_a_tile_sized_copy() {
        let small = shrunk(picture(1672, 941), TILE_EDGE);
        let size = small.size(0);
        assert_eq!((size.width.0, size.height.0), (960, 540));
        let bytes = small.as_bytes(0).unwrap();
        assert_eq!(bytes.len(), 960 * 540 * 4);
        assert_eq!(
            &bytes[..4],
            &[200, 10, 20, 255],
            "the channels keep their order"
        );
        assert_eq!(&bytes[bytes.len() - 4..], &[0, 90, 250, 255]);
    }

    #[test]
    fn a_picture_that_fits_is_the_same_picture() {
        let full = picture(480, 270);
        assert!(Arc::ptr_eq(&shrunk(full.clone(), TILE_EDGE), &full));
    }

    /// A clear pixel's hidden color never edges a cut-out.
    #[test]
    fn a_cut_outs_edge_keeps_its_own_color() {
        let pixels = image::RgbaImage::from_fn(4, 2, |x, _| {
            if x % 2 == 0 {
                image::Rgba([200, 100, 40, 255])
            } else {
                image::Rgba([0, 0, 0, 0])
            }
        });
        let cut_out = Arc::new(RenderImage::new(vec![image::Frame::new(pixels)]));
        let small = shrunk(cut_out, 2);
        let pixel = &small.as_bytes(0).unwrap()[..4];
        assert!((126..=129).contains(&pixel[3]), "half covered: {pixel:?}");
        for (channel, own) in pixel.iter().zip([200_u8, 100, 40]) {
            assert!(channel.abs_diff(own) <= 2, "{pixel:?}");
        }
    }

    #[test]
    fn the_longest_side_decides_and_no_side_vanishes() {
        assert_eq!(fitted(941, 1672, 960), Some((540, 960)));
        assert_eq!(fitted(960, 960, 960), None);
        assert_eq!(fitted(40_000, 3, 960), Some((960, 1)));
    }
}
