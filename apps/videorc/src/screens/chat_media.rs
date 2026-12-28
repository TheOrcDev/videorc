//! Chat row pictures (P198): avatars, emotes and Twitch GIFs through the
//! backend's `chatImages.cache` route, as Electron's `useCachedAvatar` does.
//! Studio and Stream Manager share the cache and the message-body drawing.

use std::collections::HashMap;
use std::sync::Arc;

use gpui::{
    AnyElement, Image, ImageFormat, ImageSource, IntoElement, ObjectFit, div, img, prelude::*, px,
};
use videorc_app_core::chat::images::{self, ImageKind};
use videorc_app_core::stream_manager::links::ChatLink;
use videorc_app_core::stream_manager::rows::{Gif, Piece};
use videorc_kit::badge::{Badge, BadgeVariant};
use videorc_kit::tooltip::tooltip;

/// A cached chat picture: loading, ready, or refused.
#[derive(Clone)]
pub enum Picture {
    Loading,
    /// Undecoded bytes handed to GPUI's `img` element so animated GIFs and
    /// animated WebPs decode lazily only when painted on screen.
    Ready {
        image: Arc<Image>,
        /// Authenticated local backend route when retained for Stream Manager
        /// paint evidence, never the remote CDN URL.
        route: Option<String>,
    },
    /// Decoded static route data (avatars, affiliation badges, static emotes)
    /// used by Stream Manager and its paint evidence. Evicted or dropped
    /// entries must call [`Self::release`] (`cx.drop_image`) so their textures
    /// leave the GPU atlas.
    Decoded {
        image: Arc<gpui::RenderImage>,
        route: String,
    },
    Failed,
}

impl Picture {
    pub fn ready(&self) -> Option<ImageSource> {
        match self {
            Self::Ready { image, .. } => Some(image.clone().into()),
            Self::Decoded { image, .. } => Some(image.clone().into()),
            Self::Loading | Self::Failed => None,
        }
    }

    /// Release GPU atlas textures (`Decoded`) or GPUI asset-cache entries
    /// (`Ready`) held by an evicted or dropped cache entry.
    pub fn release(self, cx: &mut gpui::App) {
        match self {
            Self::Decoded { image, .. } => release_render_image(image, cx),
            Self::Ready { image, .. } => release_image(image, cx),
            Self::Loading | Self::Failed => {}
        }
    }
}

/// Drops an `Image` shown with `img(..)` from GPUI: its texture from every
/// window's sprite atlas and its decoded copy from the asset cache. GPUI
/// keeps both until told: `remove_asset` alone left the texture in the
/// atlas, and an image replaced without either stayed whole. Deferred, so it
/// runs with no window borrowed (each window drops its own texture).
pub fn release_image(image: Arc<gpui::Image>, cx: &mut gpui::App) {
    cx.defer(move |cx| {
        for handle in cx.windows() {
            let image = image.clone();
            let _ = handle.update(cx, |_, window, cx| {
                if let Some(render) = image.get_render_image(window, cx) {
                    let _ = window.drop_image(render);
                }
            });
        }
        image.remove_asset(cx);
    });
}

/// Drops a `RenderImage` shown with `img(..)` (a video frame the app built
/// itself, never in the asset cache) from every window's sprite atlas.
/// Deferred, because `App::drop_image` only reaches the windows in the
/// app's map, and the window being updated right now is leased out of it: a
/// release from inside a window update (a click closing the player, a
/// dialog's dismiss) skipped that very window and kept the frame in its
/// atlas, about 6 MB per open on the Windows VM (#3160). The deferred drop
/// runs once every window is back. Every app-built frame is released through
/// this (the player, the Preview, the talk-show feeds, the Show stage's
/// avatar, graphics and portrait fills, Quick settings' camera, decoded chat
/// pictures), never through a direct `drop_image(_, None)`: the guard test
/// below fails a new one.
pub fn release_render_image(image: Arc<gpui::RenderImage>, cx: &mut gpui::App) {
    // The one direct call: deferred, it runs with no window leased.
    cx.defer(move |cx| cx.drop_image(image, None));
}

/// A small PNG `img(..)` can decode, for release tests.
#[cfg(test)]
pub(crate) fn test_png() -> Vec<u8> {
    let mut out = Vec::new();
    image::RgbaImage::from_pixel(4, 4, image::Rgba([255, 0, 0, 255]))
        .write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
        .unwrap();
    out
}

/// An image decoded into GPUI's asset cache through `window`, for release
/// tests: `(image, still cached?)` checks follow.
#[cfg(test)]
pub(crate) fn cached_test_image(
    seed: u8,
    window: &mut gpui::VisualTestContext,
) -> Arc<gpui::Image> {
    let mut bytes = test_png();
    // A different picture per seed (ids hash the bytes).
    bytes.extend_from_slice(&[seed]);
    let image = Arc::new(gpui::Image::from_bytes(gpui::ImageFormat::Png, bytes));
    window.update(|window, cx| {
        image.clone().get_render_image(window, cx);
    });
    window.run_until_parked();
    assert!(window.update(|_, cx| image.is_asset_cached(cx)));
    image
}

/// A blank window view for release tests.
#[cfg(test)]
pub(crate) struct Blank;

#[cfg(test)]
impl gpui::Render for Blank {
    fn render(
        &mut self,
        _: &mut gpui::Window,
        _: &mut gpui::Context<Self>,
    ) -> impl gpui::IntoElement {
        gpui::Empty
    }
}

/// [`release_image`] for each image of a dropped set.
pub fn release_images(images: impl IntoIterator<Item = Arc<gpui::Image>>, cx: &mut gpui::App) {
    for image in images {
        release_image(image, cx);
    }
}

/// [`release_image`] for each replaced image the new set doesn't show too.
/// An image's id is its bytes' hash, so the same picture loaded again
/// shares the cache entry; releasing it would make the new one decode again.
pub fn release_replaced<'a>(
    old: impl IntoIterator<Item = Arc<gpui::Image>>,
    new: impl IntoIterator<Item = &'a Arc<gpui::Image>>,
    cx: &mut gpui::App,
) {
    let kept: std::collections::HashSet<u64> = new.into_iter().map(|image| image.id()).collect();
    for image in old {
        if !kept.contains(&image.id()) {
            release_image(image, cx);
        }
    }
}

/// Whether a WebP container carries animation chunks (`VP8X` animation bit
/// `0x02` or an `ANIM` chunk, RFC 9649).
pub fn is_animated_webp(bytes: &[u8]) -> bool {
    if bytes.len() < 12 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WEBP" {
        return false;
    }
    let mut offset = 12usize;
    while let Some(header) = bytes.get(offset..offset + 8) {
        let fourcc = &header[0..4];
        let chunk_size = u32::from_le_bytes([header[4], header[5], header[6], header[7]]) as usize;
        let payload = offset + 8;
        if fourcc == b"ANIM" {
            return true;
        }
        if fourcc == b"VP8X"
            && chunk_size >= 1
            && bytes.get(payload).is_some_and(|flags| (flags & 0x02) != 0)
        {
            return true;
        }
        let padded = match chunk_size.checked_add(chunk_size & 1) {
            Some(size) => size,
            None => break,
        };
        offset = match payload.checked_add(padded) {
            Some(next) => next,
            None => break,
        };
    }
    false
}

/// GIFs and animated WebPs stay as [`Picture::Ready`] so multi-frame images
/// are never decoded up front for off-screen history rows.
pub fn is_animated_image(kind: ImageKind, bytes: &[u8]) -> bool {
    match kind {
        ImageKind::Gif => true,
        ImageKind::Webp => is_animated_webp(bytes),
        ImageKind::Png | ImageKind::Jpeg => false,
    }
}

/// Wrap validated route bytes into a lazy [`Picture::Ready`].
pub fn picture_from_bytes(bytes: Vec<u8>) -> Picture {
    picture_from_bytes_with_route(bytes, None)
}

fn picture_from_bytes_with_route(bytes: Vec<u8>, route: Option<String>) -> Picture {
    match images::image_kind(&bytes) {
        Some(kind) => {
            let format = match kind {
                ImageKind::Png => ImageFormat::Png,
                ImageKind::Jpeg => ImageFormat::Jpeg,
                ImageKind::Gif => ImageFormat::Gif,
                ImageKind::Webp => ImageFormat::Webp,
            };
            Picture::Ready {
                image: Arc::new(Image::from_bytes(format, bytes)),
                route,
            }
        }
        None => Picture::Failed,
    }
}

/// Prepare a Stream Manager picture off the UI thread, retaining the
/// authenticated local route that supplied these exact bytes (never the remote
/// CDN URL). Static images (avatars, badges, static emotes) decode up front;
/// GIFs and animated WebPs stay [`Picture::Ready`] so GPUI decodes them lazily
/// on paint instead of holding every decoded frame in memory for history rows.
pub fn decoded_picture(bytes: Vec<u8>, route: String, renderer: gpui::SvgRenderer) -> Picture {
    let Some(kind) = images::image_kind(&bytes) else {
        return Picture::Failed;
    };
    if is_animated_image(kind, &bytes) {
        return picture_from_bytes_with_route(bytes, Some(route));
    }
    let Picture::Ready { image, .. } = picture_from_bytes_with_route(bytes, Some(route.clone()))
    else {
        return Picture::Failed;
    };
    match image.to_image_data(renderer) {
        Ok(image) if image.frame_count() > 0 => Picture::Decoded { image, route },
        _ => Picture::Failed,
    }
}

/// Which `chatImages.cache` kind to ask for.
pub fn cache_kind_for_url(url: &str, as_gif: bool) -> &'static str {
    if as_gif {
        "gif"
    } else {
        let _ = url;
        "avatar"
    }
}

/// [`message_body_observed`] with nothing around the pieces.
#[cfg(test)]
fn message_body(
    pieces: &[Piece],
    gifs: &[Gif],
    pictures: &HashMap<String, Picture>,
    text_px: f32,
    // Studio compact = 64 px GIF slot; Stream Manager comfortable = 96 px.
    gif_height_px: f32,
) -> AnyElement {
    message_body_observed(
        pieces,
        gifs,
        pictures,
        text_px,
        gif_height_px,
        BodyExtras::default(),
    )
}

pub type ImageObserver<'a> = dyn Fn(&str, &'static str, AnyElement) -> AnyElement + 'a;

/// Puts a link's own right-click menu around its drawn words, by the piece's
/// place in the message.
pub type LinkMenu<'a> = dyn Fn(usize, &ChatLink, AnyElement) -> AnyElement + 'a;

/// What a row adds to its message's pieces.
#[derive(Default)]
pub struct BodyExtras<'a> {
    /// Drawn before the first piece, in the same wrapping line: the Studio's
    /// name ([`lead_words`]).
    pub lead: Vec<AnyElement>,
    pub observer: Option<&'a ImageObserver<'a>>,
    pub link_menu: Option<&'a LinkMenu<'a>>,
}

/// A tooltip never fills the screen with one address.
const LINK_HINT_CHARS: usize = 300;

/// A link's whole address, for the pointer resting on it (`ChatLink`'s
/// `title`). The start says where it goes, so a very long one ends in "…".
fn link_hint(href: &str) -> String {
    match href.char_indices().nth(LINK_HINT_CHARS) {
        Some((cut, _)) => format!("{}…", &href[..cut]),
        None => href.to_string(),
    }
}

/// `text` word by word, as the pieces are drawn, each word styled.
pub fn lead_words(
    text: &str,
    text_px: f32,
    style: impl Fn(gpui::Div) -> gpui::Div,
) -> Vec<AnyElement> {
    words(text)
        .map(|word| style(word_div(word, text_px).line_height(px(text_px + 5.))).into_any_element())
        .collect()
}

/// Emote / GIF / text pieces for a chat row (Electron `CommentMessageBody`).
pub fn message_body_observed(
    pieces: &[Piece],
    gifs: &[Gif],
    pictures: &HashMap<String, Picture>,
    text_px: f32,
    gif_height_px: f32,
    extras: BodyExtras<'_>,
) -> AnyElement {
    let BodyExtras {
        lead,
        observer,
        link_menu,
    } = extras;
    // Text and links go in word by word (#2942): one flex item per piece is
    // laid out at its one-line width and runs off the row, while words wrap
    // the way inline text does, with emotes and links kept in the same line.
    // The 2 px between pieces is a spacer rather than a gap, so a wrapped
    // paragraph keeps its line height and the words of one piece sit as
    // close as they would in a single run.
    let mut line = div()
        .flex()
        .flex_wrap()
        .items_end()
        .min_w(px(0.))
        .children(lead);
    for (index, piece) in pieces.iter().enumerate() {
        if index > 0 {
            line = line.child(div().flex_none().w(px(2.)));
        }
        match piece {
            Piece::Text(text) => {
                for word in words(text) {
                    line = line.child(word_div(word, text_px).line_height(px(text_px + 5.)));
                }
            }
            Piece::Link(link) => {
                // A link holds no spaces, so it is one word and one menu.
                for word in words(&link.text) {
                    // The words' own line height, or the link sits above them.
                    let word = word_div(word, text_px)
                        .line_height(px(text_px + 5.))
                        .underline();
                    line = line.child(match link_menu {
                        // The menu stands beside the underlined word, not in
                        // it, or its own rows would be underlined too.
                        Some(menu) => div()
                            .id(("chat-link", index))
                            .min_w(px(0.))
                            .debug_selector(|| format!("chat-link-{index}"))
                            .tooltip(tooltip(link_hint(&link.href)))
                            .child(menu(index, link, word.into_any_element()))
                            .into_any_element(),
                        None => word.into_any_element(),
                    });
                }
            }
            Piece::Emote {
                text,
                url,
                overlays,
            } => {
                line = line.child(emote_stack(
                    text, url, overlays, pictures, text_px, observer,
                ));
            }
        }
    }
    let mut col = div()
        .flex()
        .flex_col()
        .gap(px(2.))
        .min_w(px(0.))
        .child(line);
    for gif in gifs {
        let element = gif_block(gif, pictures, gif_height_px);
        col = col.child(observe(observer, &gif.url, "comment-gif-image", element));
    }
    col.into_any_element()
}

/// A text piece's words, each keeping the spaces after it, so the words laid
/// side by side read exactly as the piece did in one run.
fn words(text: &str) -> impl Iterator<Item = &str> {
    let mut rest = text;
    std::iter::from_fn(move || {
        if rest.is_empty() {
            return None;
        }
        let word_end = rest
            .char_indices()
            .find(|(at, c)| c.is_whitespace() && *at > 0)
            .map_or(rest.len(), |(at, _)| at);
        let end = rest[word_end..]
            .char_indices()
            .find(|(_, c)| !c.is_whitespace())
            .map_or(rest.len(), |(at, _)| word_end + at);
        let (word, tail) = rest.split_at(end);
        rest = tail;
        Some(word)
    })
}

/// One word as a flex item. `min_w(0)` lets a word wider than the row (a
/// long URL) shrink to the row, where GPUI breaks it between characters.
fn word_div(word: &str, text_px: f32) -> gpui::Div {
    div()
        .min_w(px(0.))
        .text_size(px(text_px))
        .child(word.to_string())
}

fn emote_stack(
    text: &str,
    url: &str,
    overlays: &[(String, String)],
    pictures: &HashMap<String, Picture>,
    height_px: f32,
    observer: Option<&ImageObserver<'_>>,
) -> AnyElement {
    let base = observe(
        observer,
        url,
        "comment-emote",
        emote_img(text, url, pictures, height_px),
    );
    if overlays.is_empty() {
        return base;
    }
    let mut stack = div().relative().flex_none().h(px(height_px)).child(base);
    for (_name, overlay_url) in overlays {
        if let Some(image) = pictures.get(overlay_url).and_then(Picture::ready) {
            stack = stack.child(
                div().absolute().inset_0().child(observe(
                    observer,
                    overlay_url,
                    "comment-emote",
                    img(image)
                        .h(px(height_px))
                        .w_auto()
                        .max_w(px(96.))
                        .object_fit(ObjectFit::Contain)
                        .into_any_element(),
                )),
            );
        }
    }
    stack.into_any_element()
}

fn emote_img(
    text: &str,
    url: &str,
    pictures: &HashMap<String, Picture>,
    height_px: f32,
) -> AnyElement {
    match pictures.get(url).and_then(Picture::ready) {
        Some(image) => img(image)
            .h(px(height_px))
            .w_auto()
            .max_w(px(96.))
            .object_fit(ObjectFit::Contain)
            .flex_none()
            .into_any_element(),
        None => div()
            .flex_none()
            .text_size(px(height_px * 0.85))
            .child(text.to_string())
            .into_any_element(),
    }
}

fn gif_block(gif: &Gif, pictures: &HashMap<String, Picture>, height_px: f32) -> AnyElement {
    let title = gif.title.clone();
    match pictures.get(&gif.url).and_then(Picture::ready) {
        Some(image) => div()
            .flex()
            .items_center()
            .h(px(height_px))
            .child(
                img(image)
                    .h_full()
                    .w_auto()
                    .max_w_full()
                    .object_fit(ObjectFit::Contain)
                    .rounded(px(videorc_kit::tokens::radius::CHIP)),
            )
            .into_any_element(),
        None => div()
            .flex()
            .items_center()
            .gap(px(6.))
            .h(px(height_px))
            .child(Badge::new("GIF").variant(BadgeVariant::Outline))
            .child(div().text_size(px(12.)).truncate().child(title))
            .into_any_element(),
    }
}

/// Every remote URL a row needs for emotes and GIFs.
pub fn media_urls(pieces: &[Piece], gifs: &[Gif]) -> Vec<(String, bool)> {
    let mut urls = Vec::new();
    for piece in pieces {
        if let Piece::Emote { url, overlays, .. } = piece {
            urls.push((url.clone(), false));
            for (_, overlay) in overlays {
                urls.push((overlay.clone(), false));
            }
        }
    }
    for gif in gifs {
        urls.push((gif.url.clone(), true));
    }
    urls
}

fn observe(
    observer: Option<&ImageObserver<'_>>,
    url: &str,
    slot: &'static str,
    element: AnyElement,
) -> AnyElement {
    match observer {
        Some(observe) => observe(url, slot, element),
        None => element,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A small PNG `img(..)` can decode.
    fn png() -> Vec<u8> {
        let mut out = Vec::new();
        image::RgbaImage::from_pixel(4, 4, image::Rgba([255, 0, 0, 255]))
            .write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
            .unwrap();
        out
    }

    struct Shown(Option<Arc<gpui::Image>>);

    impl gpui::Render for Shown {
        fn render(
            &mut self,
            _: &mut gpui::Window,
            _: &mut gpui::Context<Self>,
        ) -> impl gpui::IntoElement {
            use gpui::{ParentElement, Styled};
            gpui::div().size_full().children(
                self.0
                    .clone()
                    .map(|image| gpui::img(image).size(gpui::px(8.0))),
            )
        }
    }

    #[gpui::test]
    fn a_released_image_leaves_the_atlas_and_the_cache(cx: &mut gpui::TestAppContext) {
        let image = Arc::new(gpui::Image::from_bytes(gpui::ImageFormat::Png, png()));
        let (view, window) = cx.add_window_view(|_, _| Shown(Some(image.clone())));
        window.run_until_parked();
        let render = window
            .update(|window, cx| image.clone().get_render_image(window, cx))
            .expect("the image decoded");
        assert!(window.update(|window, _| window.has_image_atlas_entry(&render)));
        // Off screen, GPUI still keeps it: that is what leaked when a
        // picture was replaced or evicted.
        view.update(window, |shown, cx| {
            shown.0 = None;
            cx.notify();
        });
        window.run_until_parked();
        assert!(window.update(|window, _| window.has_image_atlas_entry(&render)));
        assert!(window.update(|_, cx| image.is_asset_cached(cx)));
        window.update(|_, cx| release_image(image.clone(), cx));
        window.run_until_parked();
        assert!(!window.update(|window, _| window.has_image_atlas_entry(&render)));
        assert!(!window.update(|_, cx| image.is_asset_cached(cx)));
    }

    /// A view showing a frame the app built itself (the players' path).
    struct ShownFrame(Option<Arc<gpui::RenderImage>>);

    impl gpui::Render for ShownFrame {
        fn render(
            &mut self,
            _: &mut gpui::Window,
            _: &mut gpui::Context<Self>,
        ) -> impl gpui::IntoElement {
            gpui::div().children(
                self.0
                    .clone()
                    .map(|frame| gpui::img(frame).size(gpui::px(8.0))),
            )
        }
    }

    fn frame(seed: u8) -> Arc<gpui::RenderImage> {
        let pixels = image::RgbaImage::from_pixel(4, 4, image::Rgba([seed, 0, 0, 255]));
        Arc::new(gpui::RenderImage::new(vec![image::Frame::new(pixels)]))
    }

    /// #3160: a frame released from inside its own window's update (where
    /// the player's close runs) must still leave that window's atlas. The
    /// direct `drop_image(_, None)` misses it; the deferred release does not.
    #[gpui::test]
    fn a_frame_released_inside_its_windows_update_leaves_the_atlas(cx: &mut gpui::TestAppContext) {
        let first = frame(1);
        let (view, window) = cx.add_window_view(|_, _| ShownFrame(Some(first.clone())));
        window.run_until_parked();
        assert!(window.update(|window, _| window.has_image_atlas_entry(&first)));
        view.update(window, |shown, cx| {
            shown.0 = None;
            cx.notify();
        });
        window.run_until_parked();
        // The old way: inside the window's update, the window is leased.
        window.update(|_, cx| cx.drop_image(first.clone(), None));
        window.run_until_parked();
        assert!(
            window.update(|window, _| window.has_image_atlas_entry(&first)),
            "drop_image(None) inside the update skipped the leased window"
        );
        window.update(|_, cx| release_render_image(first.clone(), cx));
        window.run_until_parked();
        assert!(!window.update(|window, _| window.has_image_atlas_entry(&first)));
    }

    /// Open, play, close, many times: each frame shown and then replaced or
    /// released inside the window's update leaves nothing in the atlas.
    #[gpui::test]
    fn open_and_close_cycles_leave_no_frame_in_the_atlas(cx: &mut gpui::TestAppContext) {
        let (view, window) = cx.add_window_view(|_, _| ShownFrame(None));
        let mut shown = Vec::new();
        for cycle in 0..12_u8 {
            // Open and play: three frames, each replacing the last.
            for step in 0..3_u8 {
                let next = frame(cycle.wrapping_mul(3).wrapping_add(step).wrapping_add(10));
                let before = view.update(window, |view, cx| {
                    cx.notify();
                    view.0.replace(next.clone())
                });
                window.run_until_parked();
                assert!(window.update(|window, _| window.has_image_atlas_entry(&next)));
                if let Some(before) = before {
                    window.update(|_, cx| release_render_image(before, cx));
                }
                shown.push(next);
            }
            // Close: the last frame goes, from inside the window's update.
            let last = view.update(window, |view, cx| {
                cx.notify();
                view.0.take()
            });
            window.update(|_, cx| release_render_image(last.unwrap(), cx));
            window.run_until_parked();
        }
        let kept = window.update(|window, _| {
            shown
                .iter()
                .filter(|frame| window.has_image_atlas_entry(frame))
                .count()
        });
        assert_eq!(
            kept, 0,
            "frames left in the atlas after 12 open/close cycles"
        );
    }

    /// Every `.rs` file under `dir`, recursively.
    fn rust_files(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        for entry in std::fs::read_dir(dir).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                rust_files(&path, out);
            } else if path.extension().is_some_and(|ext| ext == "rs") {
                out.push(path);
            }
        }
    }

    /// The functions allowed a direct call: the helper itself, the test that
    /// shows the trap, and the guard's own tests (their strings hold calls).
    const DIRECT_DROP_ALLOWED: &[(&str, &str)] = &[
        ("screens/chat_media.rs", "fn release_render_image("),
        (
            "screens/chat_media.rs",
            "fn a_frame_released_inside_its_windows_update_leaves_the_atlas(",
        ),
        (
            "screens/chat_media.rs",
            "fn no_frame_is_released_with_a_direct_drop_image_none(",
        ),
        (
            "screens/chat_media.rs",
            "fn the_guard_finds_a_direct_call_outside_the_allowed_functions(",
        ),
    ];

    /// `text` without the function that starts at `signature` (through the
    /// brace that closes its body). Unchanged when it isn't there. A
    /// signature inside a string literal (the allow list's own) is skipped.
    fn without_function(text: &str, signature: &str) -> String {
        let Some(start) = text
            .match_indices(signature)
            .map(|(at, _)| at)
            .find(|at| !text[..*at].ends_with('"'))
        else {
            return text.to_string();
        };
        let Some(open) = text[start..].find('{').map(|at| start + at) else {
            return text.to_string();
        };
        let mut depth = 0_usize;
        for (at, ch) in text[open..].char_indices() {
            match ch {
                '{' => depth += 1,
                '}' => {
                    depth -= 1;
                    if depth == 0 {
                        return format!("{}{}", &text[..start], &text[open + at + 1..]);
                    }
                }
                _ => {}
            }
        }
        text.to_string()
    }

    /// Where `text` (code, comments dropped, whitespace joined) calls
    /// `drop_image` with `None` for the window.
    fn direct_drop_calls(text: &str) -> usize {
        let code: String = text
            .lines()
            .map(|line| line.split("//").next().unwrap_or(""))
            .collect::<Vec<_>>()
            .join("\n");
        // Joined, so a call rustfmt wrapped over lines is still seen.
        let flat: String = code.split_whitespace().collect();
        let mut rest = flat.as_str();
        let mut calls = 0;
        while let Some(at) = rest.find("drop_image(") {
            rest = &rest[at + "drop_image(".len()..];
            let call = &rest[..rest.find(';').unwrap_or(rest.len()).min(160)];
            // `None)` on one line, `None,)` once rustfmt wrapped the call.
            if call.contains(",None)") || call.contains(",None,)") {
                calls += 1;
            }
        }
        calls
    }

    /// The guard (#3160 follow-up): no frame is released by calling
    /// `drop_image` with no window, which skips the window being updated.
    /// Release through `release_render_image`, or pass the window
    /// (`Some(window)`) where one is at hand. Only the helper and the test
    /// that shows the trap may call it ([`DIRECT_DROP_ALLOWED`]); the rest of
    /// this file is scanned like any other. The app and the kit are scanned.
    #[test]
    fn no_frame_is_released_with_a_direct_drop_image_none() {
        let manifest = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let roots = [
            manifest.join("src"),
            manifest.join("../../crates/videorc-kit/src"),
        ];
        let mut files = Vec::new();
        for root in &roots {
            rust_files(root, &mut files);
        }
        assert!(files.len() > 100, "the scan found {} files", files.len());
        let mut found = Vec::new();
        let mut allowed_seen = 0;
        for file in files {
            let mut text = std::fs::read_to_string(&file).unwrap();
            for (suffix, signature) in DIRECT_DROP_ALLOWED {
                if file.ends_with(suffix) {
                    let cut = without_function(&text, signature);
                    if cut.len() < text.len() {
                        allowed_seen += 1;
                        text = cut;
                    }
                }
            }
            if direct_drop_calls(&text) > 0 {
                found.push(file.display().to_string());
            }
        }
        assert_eq!(
            allowed_seen,
            DIRECT_DROP_ALLOWED.len(),
            "an allowed function was renamed: update DIRECT_DROP_ALLOWED"
        );
        assert!(
            found.is_empty(),
            "drop_image with no window (use release_render_image): {found:?}"
        );
    }

    /// The guard's own reader: it sees a wrapped call, ignores comments, and
    /// cuts only the allowed function out of a file.
    #[test]
    fn the_guard_finds_a_direct_call_outside_the_allowed_functions() {
        let wrapped =
            "fn a(cx: &mut App) {\n    cx.drop_image(\n        frame,\n        None,\n    );\n}";
        assert_eq!(direct_drop_calls(wrapped), 1);
        assert_eq!(
            direct_drop_calls("fn a() { cx.drop_image(frame, None) }"),
            1
        );
        assert_eq!(direct_drop_calls("// cx.drop_image(frame, None);"), 0);
        assert_eq!(direct_drop_calls("cx.drop_image(frame, Some(window));"), 0);
        let file = "fn release_render_image(i: I, cx: &mut App) {\n    cx.defer(move |cx| { cx.drop_image(i, None) });\n}\nfn other(cx: &mut App) {\n    cx.drop_image(j, None);\n}\n";
        let cut = without_function(file, "fn release_render_image(");
        assert!(!cut.contains("fn release_render_image("));
        assert_eq!(
            direct_drop_calls(&cut),
            1,
            "the call outside the helper still counts"
        );
        // The allow list's own string is not the function.
        let listed = format!("const L: &str = \"fn release_render_image(\";\n{file}");
        let cut = without_function(&listed, "fn release_render_image(");
        assert!(cut.starts_with("const L"), "the listed string stays");
        assert_eq!(direct_drop_calls(&cut), 1);
    }

    #[gpui::test]
    fn a_replacement_with_the_same_bytes_is_not_released(cx: &mut gpui::TestAppContext) {
        let old = Arc::new(gpui::Image::from_bytes(gpui::ImageFormat::Png, png()));
        let (_view, window) = cx.add_window_view(|_, _| Shown(Some(old.clone())));
        window.run_until_parked();
        let same = Arc::new(gpui::Image::from_bytes(gpui::ImageFormat::Png, png()));
        window.update(|_, cx| release_replaced([old.clone()], [&same], cx));
        window.run_until_parked();
        assert!(window.update(|_, cx| same.is_asset_cached(cx)));
    }

    const TINY_GIF: &[u8] = &[
        0x47, 0x49, 0x46, 0x38, 0x39, 0x61, 0x01, 0x00, 0x01, 0x00, 0x80, 0x00, 0x00, 0x00, 0x00,
        0x00, 0xff, 0xff, 0xff, 0x21, 0xf9, 0x04, 0x01, 0x00, 0x00, 0x00, 0x00, 0x2c, 0x00, 0x00,
        0x00, 0x00, 0x01, 0x00, 0x01, 0x00, 0x00, 0x02, 0x02, 0x44, 0x01, 0x00, 0x3b,
    ];

    fn webp_with_chunk(fourcc: &[u8; 4], payload: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(b"RIFF");
        let riff_size = (4 + 8 + payload.len() + (payload.len() & 1)) as u32;
        out.extend_from_slice(&riff_size.to_le_bytes());
        out.extend_from_slice(b"WEBP");
        out.extend_from_slice(fourcc);
        out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        out.extend_from_slice(payload);
        if payload.len() & 1 == 1 {
            out.push(0);
        }
        out
    }

    const TINY_PNG: &[u8] = &[
        0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1f,
        0x15, 0xc4, 0x89, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x44, 0x41, 0x54, 0x78, 0xda, 0x63, 0xfc,
        0xcf, 0xc0, 0x50, 0x0f, 0x00, 0x04, 0x85, 0x01, 0x80, 0x84, 0xa9, 0x8c, 0x21, 0x00, 0x00,
        0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
    ];

    struct NarrowRow(Vec<Piece>);

    impl gpui::Render for NarrowRow {
        fn render(
            &mut self,
            _: &mut gpui::Window,
            _: &mut gpui::Context<Self>,
        ) -> impl IntoElement {
            // A 240 px row, as a narrow Stream Manager's message column.
            div().w(px(240.)).child(
                div()
                    .debug_selector(|| "chat-body".into())
                    .child(message_body(&self.0, &[], &HashMap::new(), 15., 96.)),
            )
        }
    }

    /// The body's bounds in a 240 px row. GPUI's test text system gives every
    /// character 0.6 em (9 px at 15 px), so a line holds about 26 characters.
    fn body_bounds(
        cx: &mut gpui::TestAppContext,
        pieces: Vec<Piece>,
    ) -> gpui::Bounds<gpui::Pixels> {
        let (_, window) = cx.add_window_view(|_, _| NarrowRow(pieces));
        window.run_until_parked();
        window
            .debug_bounds("chat-body")
            .expect("the body was drawn")
    }

    const ONE_LINE: f32 = 20.;

    #[gpui::test]
    fn a_long_message_wraps_inside_a_narrow_row(cx: &mut gpui::TestAppContext) {
        let long = "Message number 7, a longer one that wraps onto a second line in a \
                    narrow Stream Manager window";
        let bounds = body_bounds(cx, vec![Piece::Text(long.into())]);
        assert!(bounds.size.width <= px(240.), "{bounds:?}");
        assert!(bounds.size.height >= px(3. * ONE_LINE), "{bounds:?}");
    }

    #[gpui::test]
    fn a_long_word_breaks_inside_a_narrow_row(cx: &mut gpui::TestAppContext) {
        let url = "https://example.com/a/very/long/path/without/any/spaces/at/all";
        let bounds = body_bounds(cx, vec![Piece::Text(url.into())]);
        assert!(bounds.size.width <= px(240.), "{bounds:?}");
        assert!(bounds.size.height >= px(2. * ONE_LINE), "{bounds:?}");
    }

    #[gpui::test]
    fn a_short_message_and_its_emote_stay_on_one_line(cx: &mut gpui::TestAppContext) {
        let bounds = body_bounds(
            cx,
            vec![
                Piece::Emote {
                    text: "Kappa".into(),
                    url: "https://example.com/kappa.png".into(),
                    overlays: Vec::new(),
                },
                Piece::Text(" nice one".into()),
            ],
        );
        assert!(bounds.size.height < px(2. * ONE_LINE), "{bounds:?}");
    }

    #[test]
    fn a_very_long_address_is_cut_at_its_end() {
        assert_eq!(link_hint("https://videorc.com"), "https://videorc.com");
        let long = format!("https://example.com/{}", "ä".repeat(400));
        let hint = link_hint(&long);
        assert_eq!(hint.chars().count(), LINK_HINT_CHARS + 1);
        assert!(hint.starts_with("https://example.com/ä") && hint.ends_with('…'));
    }

    #[test]
    fn words_keep_their_spaces() {
        assert_eq!(
            words(" nice one,  then  more ").collect::<Vec<_>>(),
            [" nice ", "one,  ", "then  ", "more "]
        );
        assert_eq!(words("plain").collect::<Vec<_>>(), ["plain"]);
        assert_eq!(words("").count(), 0);
        assert_eq!(words("a b").collect::<String>(), "a b");
    }

    #[test]
    fn static_png_decodes_up_front_with_local_route() {
        let route = "http://127.0.0.1:1234/chat-images/avatar.png?key=fixture".to_string();
        assert!(!is_animated_image(ImageKind::Png, TINY_PNG));
        let picture = decoded_picture(
            TINY_PNG.to_vec(),
            route.clone(),
            gpui::SvgRenderer::new(Arc::new(())),
        );
        match picture {
            Picture::Decoded { image, route: got } => {
                assert_eq!(got, route);
                assert_eq!(image.frame_count(), 1);
            }
            _ => panic!("expected static PNG to decode into Picture::Decoded"),
        }
    }

    #[test]
    fn gif_stays_ready_without_eager_decode() {
        let route = "http://127.0.0.1:1234/chat-images/sample.gif?key=fixture".to_string();
        assert!(is_animated_image(ImageKind::Gif, TINY_GIF));
        let picture = decoded_picture(
            TINY_GIF.to_vec(),
            route.clone(),
            gpui::SvgRenderer::new(Arc::new(())),
        );
        match picture {
            Picture::Ready {
                route: Some(got), ..
            } => assert_eq!(got, route),
            Picture::Decoded { .. } => panic!("GIF must stay Picture::Ready, not eagerly decoded"),
            _ => panic!("expected Picture::Ready for valid GIF"),
        }
    }

    #[test]
    fn animated_webp_is_detected_while_static_webp_is_not() {
        let static_vp8 = webp_with_chunk(b"VP8 ", &[0u8; 10]);
        assert!(!is_animated_webp(&static_vp8));

        let static_vp8x = webp_with_chunk(b"VP8X", &[0x10, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        assert!(!is_animated_webp(&static_vp8x));

        let animated_vp8x = webp_with_chunk(b"VP8X", &[0x02, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        assert!(is_animated_webp(&animated_vp8x));

        let animated_chunk = webp_with_chunk(b"ANIM", &[0u8; 6]);
        assert!(is_animated_webp(&animated_chunk));
    }
}
