//! Pure Images-page helpers (`lib/banners.ts`, `lib/live-backgrounds.ts`,
//! `tabs/assets-tab.tsx` status badges).

use serde_json::Value;

use crate::scenes::background::LIVE_BACKGROUND_IDS;

use super::copy;

/// A background slot's status badge (`STATUS_BADGE` in assets-tab).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SlotStatus {
    Empty,
    Ready,
    Active,
    MissingFile,
    Unsupported,
}

impl SlotStatus {
    pub fn label(self) -> &'static str {
        match self {
            Self::Empty => copy::STATUS_EMPTY,
            Self::Ready => copy::STATUS_READY,
            Self::Active => copy::STATUS_ACTIVE,
            Self::MissingFile => copy::STATUS_MISSING,
            Self::Unsupported => copy::STATUS_UNSUPPORTED,
        }
    }
}

/// Banner import kind (plan 232).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BannerImportKind {
    Image,
    Html,
}

/// Banner / background import phase.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ImportPhase {
    #[default]
    Idle,
    Choosing,
    Importing,
}

/// `bannerImportLabel`.
pub fn banner_import_label(
    phase: ImportPhase,
    kind: BannerImportKind,
    running: BannerImportKind,
) -> &'static str {
    let html = kind == BannerImportKind::Html;
    if running != kind || phase == ImportPhase::Idle {
        return if html {
            copy::IMPORT_HTML
        } else {
            copy::IMPORT_IMAGE
        };
    }
    match phase {
        ImportPhase::Importing => copy::IMPORTING,
        ImportPhase::Choosing => {
            if html {
                copy::CHOOSING_HTML
            } else {
                copy::CHOOSING_IMAGE
            }
        }
        ImportPhase::Idle => {
            if html {
                copy::IMPORT_HTML
            } else {
                copy::IMPORT_IMAGE
            }
        }
    }
}

/// Why banner Import is off (`bannerImportBlockedReason`).
pub fn banner_import_blocked_reason(
    offline: bool,
    phase: ImportPhase,
    count: usize,
) -> Option<&'static str> {
    if offline {
        return Some(crate::user_error::OFFLINE_REASON);
    }
    if phase != ImportPhase::Idle {
        return Some("Wait for this import to finish.");
    }
    if count >= 24 {
        return Some("You have 24 banners. Delete one to import another.");
    }
    None
}

/// The banner imports this app offers, in order. An HTML banner has no page
/// host in this app yet (`videorc-page-host` is empty until plan 260 S1.7),
/// so "Import HTML…" is hidden rather than offered as a dead end; HTML
/// banners already in the library keep their note
/// ([`copy::HTML_BANNERS_LATER`]). Add [`BannerImportKind::Html`] back here
/// once the host draws them.
pub const OFFERED_BANNER_IMPORTS: &[BannerImportKind] = &[BannerImportKind::Image];

/// Why banner Import is off for `kind`: an HTML banner has no page host in
/// this app yet, so its import says so first, whatever else holds
/// ([`copy::HTML_BANNERS_LATER`]); an image follows [`banner_import_blocked_reason`].
pub fn banner_kind_import_blocked_reason(
    kind: BannerImportKind,
    offline: bool,
    phase: ImportPhase,
    count: usize,
) -> Option<&'static str> {
    match kind {
        BannerImportKind::Html => Some(copy::HTML_BANNERS_LATER),
        BannerImportKind::Image => banner_import_blocked_reason(offline, phase, count),
    }
}

/// Live background display name from the catalogue (`LIVE_BACKGROUND_CATALOG`).
pub fn live_background_name(id: &str) -> &'static str {
    match id {
        "silk" => "Silk",
        "side-rays" => "Side Rays",
        "plasma-wave" => "Plasma Wave",
        "liquid-chrome" => "Liquid Chrome",
        "line-waves" => "Line Waves",
        "beams" => "Beams",
        "color-bends" => "Color Bends",
        "dither" => "Dither",
        "ferrofluid" => "Ferrofluid",
        "ghost-fibers" => "Ghost Fibers",
        "veils" => "Veils",
        "smoke" => "Smoke",
        "topography" => "Topography",
        "dot-field" => "Dot Field",
        "pixel-valley" => "Pixel Valley",
        "rainy-window" => "Rainy Window",
        "canyon" => "Canyon",
        "cloudbank" => "Cloudbank",
        "frost" => "Frost",
        "sea-villa" => "Sea Villa",
        "robot-room" => "Robot Room",
        _ => "Live",
    }
}

/// `liveBackgroundLabel`: "Silk · Satin", or only the name of a background
/// with a single look.
pub fn live_background_label(id: &str, look: &str) -> String {
    let name = live_background_name(id);
    if live_background_looks(id).len() == 1 {
        return name.to_string();
    }
    format!("{name} · {}", look_name(id, look))
}

/// `LIVE_BACKGROUND_CATALOG[id].looks`: each look's id and name, in the
/// catalogue's order (the first is the default). Empty for an unknown id.
pub fn live_background_looks(id: &str) -> &'static [(&'static str, &'static str)] {
    match id {
        "silk" => &[
            ("satin", "Satin"),
            ("champagne", "Champagne"),
            ("midnight", "Midnight"),
        ],
        "side-rays" => &[
            ("sunbeam", "Sunbeam"),
            ("moonlight", "Moonlight"),
            ("spotlight", "Spotlight"),
        ],
        "plasma-wave" => &[
            ("plasma", "Plasma"),
            ("ember", "Ember"),
            ("glacier", "Glacier"),
        ],
        "liquid-chrome" => &[
            ("polished", "Polished"),
            ("gold", "Gold"),
            ("mercury", "Mercury"),
        ],
        "line-waves" => &[("silk", "Silk"), ("gold", "Gold"), ("aurora", "Aurora")],
        "beams" => &[
            ("studio", "Studio"),
            ("chrome", "Chrome"),
            ("ember", "Ember"),
        ],
        "color-bends" => &[
            ("default", "Default"),
            ("ember", "Ember"),
            ("ocean", "Ocean"),
        ],
        "dither" => &[
            ("classic", "Classic"),
            ("amber", "Amber"),
            ("blueprint", "Blueprint"),
        ],
        "ferrofluid" => &[("studio", "Studio"), ("ember", "Ember"), ("frost", "Frost")],
        "ghost-fibers" => &[
            ("violet", "Violet"),
            ("fiber", "Fiber Optic"),
            ("ember", "Ember"),
        ],
        "veils" => &[
            ("cold-veil", "Cold Veil"),
            ("ember", "Ember"),
            ("paper", "Paper"),
        ],
        "smoke" => &[
            ("wisps", "Wisps"),
            ("low-fog", "Low Fog"),
            ("incense", "Incense"),
        ],
        "topography" => &[
            ("night-lines", "Night Lines"),
            ("guide-glow", "Guide Glow"),
            ("graphite", "Graphite"),
        ],
        "dot-field" => &[
            ("night-relief", "Night Relief"),
            ("reeds", "Reeds"),
            ("drum-skin", "Drum Skin"),
        ],
        "pixel-valley" => &[("dusk", "Dusk")],
        "rainy-window" => &[("evening", "Evening")],
        "canyon" => &[("sandstone", "Sandstone")],
        "cloudbank" => &[("storm-light", "Storm Light")],
        "frost" => &[("blue-ice", "Blue Ice")],
        "sea-villa" => &[("daylight", "Daylight")],
        "robot-room" => &[("neon", "Neon")],
        _ => &[],
    }
}

/// `liveBackgroundLook(id, look)`: the look shown, the first one when the
/// saved look isn't in the catalogue.
pub fn live_background_shown_look(id: &str, look: &str) -> Option<&'static str> {
    let looks = live_background_looks(id);
    looks
        .iter()
        .find(|(known, _)| *known == look)
        .or_else(|| looks.first())
        .map(|(known, _)| *known)
}

fn look_name(id: &str, look: &str) -> String {
    live_background_looks(id)
        .iter()
        .find(|(known, _)| *known == look)
        .map(|(_, name)| (*name).to_string())
        .unwrap_or_else(|| look.to_string())
}

/// `liveBackgroundHasMotion`: a room plays films, which have one speed.
pub fn live_background_has_motion(id: &str) -> bool {
    !matches!(id, "sea-villa" | "robot-room")
}

/// `LIVE_BACKGROUND_MOTION_OPTIONS`: Motion's segments (value, label).
pub const LIVE_BACKGROUND_MOTION_OPTIONS: [(&str, &str); 2] =
    [("calm", "Calm"), ("normal", "Normal")];

/// `LIVE_STYLE_FIELDS`: of the picture style fields, the two a live
/// background has (Visibility, then Dim), with the picture popover's ranges.
pub fn live_background_style_fields() -> Vec<super::BackgroundStyleFieldSpec> {
    super::BACKGROUND_STYLE_FIELDS
        .iter()
        .filter(|spec| {
            matches!(
                spec.field,
                super::NumericStyleField::VisibilityPercent | super::NumericStyleField::DimPercent
            )
        })
        .copied()
        .collect()
}

/// `liveBackgroundStillLine(reason)`: why the background on the scene shows
/// a still frame; a reason this build doesn't know still says what shows.
pub fn live_background_still_line(
    reason: Option<videorc_protocol::LiveBackgroundStillReason>,
) -> &'static str {
    use videorc_protocol::LiveBackgroundStillReason as Reason;
    match reason {
        Some(Reason::Forced) => "Showing a still frame: animation is turned off for testing.",
        Some(Reason::LegacyGraph) => {
            "Showing a still frame: it can't move at this resolution and frame rate."
        }
        Some(Reason::CpuFallback) => {
            "Showing a still frame: Videorc is drawing this scene without the graphics card."
        }
        Some(Reason::NoGpu) => {
            "Showing a still frame: Videorc couldn't find a graphics card it can use."
        }
        Some(Reason::SoftwareGpu) => {
            "Showing a still frame: the graphics driver runs in software, and animating would slow everything down."
        }
        Some(Reason::QuarantinedNode) => {
            "Showing a still frame: this graphics card stopped responding once, so Videorc leaves it alone."
        }
        Some(Reason::ShaderCompileFailed) => {
            "Showing a still frame: the graphics card couldn't prepare the animation."
        }
        Some(Reason::GpuBudget) => {
            "Showing a still frame: your graphics card is too busy to animate it."
        }
        None => "Showing a still frame.",
    }
}

/// `status?.rendering === 'still' ? liveBackgroundStillLine(status.reason)
/// : null` for one live background: only the one the compositor draws (the
/// one on the scene) has a still line, and only while it shows its poster.
pub fn live_background_still_for(
    status: Option<&videorc_protocol::LiveBackgroundStatus>,
    live_id: &str,
) -> Option<&'static str> {
    let status = status?;
    let drawn = serde_json::to_value(status.id).ok()?;
    (drawn.as_str() == Some(live_id)
        && status.rendering == videorc_protocol::LiveBackgroundRendering::Still)
        .then(|| live_background_still_line(status.reason))
}

/// Whether the Images page asks the compositor how it draws the live
/// background: only while the scene's background is a live one, the only
/// one a still line can be about. The app's socket doesn't hear
/// `compositor.status` (main.rs `backend_events` leaves it out), so the page
/// asks (`compositor.status` by RPC) while it shows and this holds.
pub fn wants_live_background_status(working_background: Option<&Value>) -> bool {
    working_background
        .and_then(|background| background.get("live"))
        .and_then(|live| live.get("id"))
        .and_then(Value::as_str)
        .is_some_and(|id| !id.is_empty())
}

/// The live backgrounds the Images page offers, in catalogue order.
pub fn live_backgrounds_offered() -> &'static [&'static str] {
    &LIVE_BACKGROUND_IDS
}

/// The live backgrounds first-run setup offers: the first ten, so its picker
/// keeps three rows (Electron's `LIVE_BACKGROUND_SETUP`).
pub fn live_backgrounds_in_setup() -> &'static [&'static str] {
    &LIVE_BACKGROUND_IDS[..10]
}

/// Takeover import button label.
pub fn takeover_import_label(choosing: bool, importing: bool) -> &'static str {
    if choosing {
        copy::CHOOSING_FILES
    } else if importing {
        copy::IMPORTING
    } else {
        copy::IMPORT_TAKEOVERS
    }
}

/// Background import button label.
pub fn background_import_label(importing: bool) -> &'static str {
    if importing {
        copy::IMPORTING
    } else {
        copy::IMPORT_IMAGE
    }
}

/// The same initial look as Electron's LIVE_BACKGROUND_DEFAULT_LOOKS.
/// Resolve by saved identity so live shader metadata and all style defaults
/// follow the scene background normalizer.
pub fn live_background_style(id: &str) -> Option<serde_json::Value> {
    let look = super::live_background_default_look(id)?;
    crate::scenes::background::normalize_saved_background(Some(&serde_json::json!({
        "assetId": format!("live-{id}-{look}"),
    })))
    .ok()
    .flatten()
}

/// Electron's `SCREEN_IMAGE_EXTENSIONS` (`shared/screen-image-files.ts`).
pub const TAKEOVER_EXTENSIONS: [&str; 4] = ["png", "jpg", "jpeg", "webp"];
/// Plan 268: the videos a takeover is imported from.
pub const TAKEOVER_VIDEO_EXTENSIONS: [&str; 4] = ["mp4", "m4v", "mov", "webm"];

fn extension_in(path: &std::path::Path, extensions: &[&str]) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| extensions.contains(&ext.to_ascii_lowercase().as_str()))
}

/// Plan 268: whether a picked or dropped file becomes a video takeover.
pub fn is_takeover_video(path: &std::path::Path) -> bool {
    extension_in(path, &TAKEOVER_VIDEO_EXTENSIONS)
}

/// Plan 268: a takeover import refusal the backend words for the streamer
/// (a video too long, too big, or in a format that can't play), found in
/// the error so the toast says it as written.
pub fn takeover_refusal(message: &str) -> Option<&'static str> {
    videorc_protocol::takeover_video::REFUSALS
        .iter()
        .copied()
        .find(|sentence| message.contains(sentence))
}

/// What a takeover import toast names: "the takeover" or "the takeovers".
pub fn takeover_import_object(picked: usize) -> &'static str {
    if picked == 1 {
        "the takeover"
    } else {
        "the takeovers"
    }
}

/// The backend method that imports this file as a takeover.
pub fn takeover_import_method(path: &std::path::Path) -> &'static str {
    if is_takeover_video(path) {
        "screens.importVideo"
    } else {
        "screens.importImage"
    }
}

/// The words beside a takeover's name in Images: a video's kind and length
/// ("Video · 0:42", plus "· Loop"); a picture keeps its place number.
pub fn takeover_row_context(screen: &videorc_protocol::StreamScreen) -> String {
    match screen.video.as_ref() {
        Some(video) => {
            let length = crate::studio::video_takeover::format_length(video.duration_ms);
            if video.loop_playback {
                format!("{} · {length} · {}", copy::VIDEO, copy::LOOP)
            } else {
                format!("{} · {length}", copy::VIDEO)
            }
        }
        None => format!("{}", screen.sort_order),
    }
}

/// Electron's `SCREEN_IMAGE_BATCH_MAX`.
pub const TAKEOVER_BATCH_MAX: usize = 32;

/// Files dropped on Takeovers (Electron's `assertDroppedScreenImagePaths` and
/// the batch limit): every one an absolute path to a PNG, JPEG or WebP file,
/// at most 32. Answers the refusal to show, or `None` to import them all.
pub fn dropped_takeover_refusal(
    paths: &[std::path::PathBuf],
    is_file: impl Fn(&std::path::Path) -> bool,
) -> Option<&'static str> {
    let image = |path: &std::path::Path| {
        extension_in(path, &TAKEOVER_EXTENSIONS) || is_takeover_video(path)
    };
    // Too many answers first, whatever the files are (Electron's
    // `SCREEN_IMAGE_REFUSALS` order).
    if paths.len() > TAKEOVER_BATCH_MAX {
        return Some(copy::TAKEOVER_TOO_MANY);
    }
    paths
        .iter()
        .any(|path| !path.is_absolute() || !image(path) || !is_file(path))
        .then_some(copy::TAKEOVER_NOT_IMAGES)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn video_refusals_are_found_in_the_error() {
        use videorc_protocol::takeover_video::*;
        for sentence in REFUSALS {
            assert_eq!(
                takeover_refusal(&format!("screens.importVideo: {sentence}")),
                Some(sentence)
            );
        }
        assert_eq!(takeover_refusal("Could not optimize Screen image."), None);
        assert_eq!(takeover_import_object(1), "the takeover");
        assert_eq!(takeover_import_object(3), "the takeovers");
    }

    #[test]
    fn a_video_file_imports_as_a_video_takeover() {
        use std::path::Path;
        assert_eq!(
            takeover_import_method(Path::new("/a/intro.mp4")),
            "screens.importVideo"
        );
        assert_eq!(
            takeover_import_method(Path::new("/a/b-roll.WEBM")),
            "screens.importVideo"
        );
        assert_eq!(
            takeover_import_method(Path::new("/a/ad.mov")),
            "screens.importVideo"
        );
        assert_eq!(
            takeover_import_method(Path::new("/a/brb.png")),
            "screens.importImage"
        );
        let mut screen = videorc_protocol::StreamScreen {
            id: "a".into(),
            name: "Intro".into(),
            image_path: String::new(),
            thumbnail_path: None,
            sort_order: 3,
            status: videorc_protocol::StreamScreenStatus::Ready,
            created_at: String::new(),
            updated_at: String::new(),
            video: None,
        };
        assert_eq!(takeover_row_context(&screen), "3");
        screen.video = Some(videorc_protocol::StreamScreenVideo {
            file_path: String::new(),
            duration_ms: 42_000,
            width: 1920,
            height: 1080,
            fps_milli: 30_000,
            audio_path: None,
            audio_offset_ms: 0,
            level_db: 0.0,
            volume_db: 0.0,
            loop_playback: false,
        });
        assert_eq!(takeover_row_context(&screen), "Video · 0:42");
        screen.video.as_mut().unwrap().loop_playback = true;
        assert_eq!(takeover_row_context(&screen), "Video · 0:42 · Loop");
    }

    #[test]
    fn a_takeover_drop_takes_only_png_jpeg_or_webp_files_up_to_32() {
        let root = if cfg!(windows) { r"C:\drop" } else { "/drop" };
        let at = |name: &str| std::path::Path::new(root).join(name);
        let files = |_: &std::path::Path| true;
        assert_eq!(
            dropped_takeover_refusal(
                &[at("a.png"), at("b.JPG"), at("c.jpeg"), at("d.webp")],
                files
            ),
            None
        );
        // Plan 268: videos are takeovers too; other files are not.
        assert_eq!(
            dropped_takeover_refusal(&[at("a.png"), at("intro.MP4"), at("b.webm")], files),
            None
        );
        assert_eq!(
            dropped_takeover_refusal(&[at("a.png"), at("clip.mkv")], files),
            Some(copy::TAKEOVER_NOT_IMAGES)
        );
        assert_eq!(
            dropped_takeover_refusal(&[at("no-extension")], files),
            Some(copy::TAKEOVER_NOT_IMAGES)
        );
        assert_eq!(
            dropped_takeover_refusal(&["relative.png".into()], files),
            Some(copy::TAKEOVER_NOT_IMAGES)
        );
        // A folder named like an image is still not a file.
        assert_eq!(
            dropped_takeover_refusal(&[at("folder.png")], |_| false),
            Some(copy::TAKEOVER_NOT_IMAGES)
        );
        let many: Vec<_> = (0..33).map(|i| at(&format!("{i}.png"))).collect();
        assert_eq!(
            dropped_takeover_refusal(&many, files),
            Some(copy::TAKEOVER_TOO_MANY)
        );
        assert_eq!(dropped_takeover_refusal(&many[..32], files), None);
        // 32 images and one text file is still too many, not "not images".
        let mut mixed = many[..32].to_vec();
        mixed.push(at("notes.txt"));
        assert_eq!(
            dropped_takeover_refusal(&mixed, files),
            Some(copy::TAKEOVER_TOO_MANY)
        );
    }

    #[test]
    fn every_live_background_starts_with_its_default_look() {
        for id in live_backgrounds_offered() {
            let looks = live_background_looks(id);
            // The first look is the default the registry falls back to.
            assert_eq!(
                Some(looks[0].0),
                super::super::live_background_default_look(id),
                "{id}"
            );
        }
        assert_eq!(
            live_background_label("ghost-fibers", "fiber"),
            "Ghost Fibers · Fiber Optic"
        );
        // A single look needs no name beside it.
        assert_eq!(
            live_background_label("pixel-valley", "dusk"),
            "Pixel Valley"
        );
        assert_eq!(
            live_background_shown_look("silk", "midnight"),
            Some("midnight")
        );
        assert_eq!(live_background_shown_look("silk", "gone"), Some("satin"));
        assert_eq!(live_background_shown_look("nope", "x"), None);
    }

    #[test]
    fn adjust_style_offers_motion_visibility_and_dim_with_their_ranges() {
        assert!(live_background_has_motion("frost"));
        // A room's films have one speed.
        assert!(!live_background_has_motion("sea-villa"));
        assert!(!live_background_has_motion("robot-room"));
        assert_eq!(
            LIVE_BACKGROUND_MOTION_OPTIONS,
            [("calm", "Calm"), ("normal", "Normal")]
        );
        let fields: Vec<_> = live_background_style_fields()
            .iter()
            .map(|spec| (spec.label, spec.min, spec.max, spec.suffix))
            .collect();
        assert_eq!(
            fields,
            vec![
                ("Visibility", 0.0, 40.0, Some("%")),
                ("Dim", 0.0, 80.0, Some("%")),
            ]
        );
    }

    #[test]
    fn only_the_drawn_background_shows_its_still_line_while_still() {
        use videorc_protocol::{LiveBackgroundRendering, LiveBackgroundStatus};
        let status: LiveBackgroundStatus = serde_json::from_value(serde_json::json!({
            "id": "side-rays",
            "look": "sunbeam",
            "rendering": "still",
            "reason": "cpu-fallback",
        }))
        .expect("a status");
        assert_eq!(
            live_background_still_for(Some(&status), "side-rays"),
            Some("Showing a still frame: Videorc is drawing this scene without the graphics card.")
        );
        assert_eq!(live_background_still_for(Some(&status), "silk"), None);
        let moving = LiveBackgroundStatus {
            rendering: LiveBackgroundRendering::Shader,
            reason: None,
            ..status
        };
        assert_eq!(live_background_still_for(Some(&moving), "side-rays"), None);
        assert_eq!(live_background_still_for(None, "side-rays"), None);
    }

    /// The Images page hears no `compositor.status` events, so it asks for
    /// the live background's status, but only while the scene shows a live
    /// background (2026-12-13: the still line never showed, the page waited
    /// for an event the app's socket leaves out).
    #[test]
    fn the_live_background_status_is_asked_for_only_with_a_live_background() {
        use serde_json::json;
        let live = json!({"assetId": "live-silk", "live": {"id": "silk", "look": "satin"}});
        assert!(wants_live_background_status(Some(&live)));
        assert!(wants_live_background_status(Some(
            &json!({"live": {"id": "side-rays"}})
        )));
        for background in [
            json!({"assetId": "bundled-dusk"}),
            json!({"assetId": "x", "live": null}),
            json!({"live": {"id": ""}}),
            json!({"live": {"look": "satin"}}),
            Value::Null,
        ] {
            assert!(
                !wants_live_background_status(Some(&background)),
                "{background}"
            );
        }
        assert!(!wants_live_background_status(None));
    }

    #[test]
    fn the_still_line_says_why_or_what_shows() {
        use videorc_protocol::LiveBackgroundStillReason as Reason;
        assert_eq!(
            live_background_still_line(Some(Reason::GpuBudget)),
            "Showing a still frame: your graphics card is too busy to animate it."
        );
        assert_eq!(live_background_still_line(None), "Showing a still frame.");
    }

    #[test]
    fn only_the_image_import_is_offered_until_html_banners_draw() {
        assert_eq!(OFFERED_BANNER_IMPORTS, &[BannerImportKind::Image]);
        assert!(!OFFERED_BANNER_IMPORTS.contains(&BannerImportKind::Html));
    }

    #[test]
    fn importing_an_html_banner_says_it_comes_in_a_later_update() {
        // First, whatever else holds: offline, an import running, a full library.
        for (offline, phase, count) in [
            (false, ImportPhase::Idle, 0),
            (true, ImportPhase::Idle, 0),
            (false, ImportPhase::Importing, 3),
            (false, ImportPhase::Idle, 24),
        ] {
            assert_eq!(
                banner_kind_import_blocked_reason(BannerImportKind::Html, offline, phase, count),
                Some("HTML banners come in a later update.")
            );
        }
        // An image still follows its own reasons.
        assert_eq!(
            banner_kind_import_blocked_reason(BannerImportKind::Image, false, ImportPhase::Idle, 0),
            None
        );
        assert_eq!(
            banner_kind_import_blocked_reason(
                BannerImportKind::Image,
                false,
                ImportPhase::Idle,
                24
            ),
            Some("You have 24 banners. Delete one to import another.")
        );
    }

    #[test]
    fn banner_import_words() {
        assert_eq!(
            banner_import_label(
                ImportPhase::Idle,
                BannerImportKind::Image,
                BannerImportKind::Image
            ),
            "Import image…"
        );
        assert_eq!(
            banner_import_label(
                ImportPhase::Choosing,
                BannerImportKind::Html,
                BannerImportKind::Html
            ),
            "Choosing HTML…"
        );
        assert_eq!(
            banner_import_label(
                ImportPhase::Importing,
                BannerImportKind::Image,
                BannerImportKind::Image
            ),
            "Importing…"
        );
    }

    #[test]
    fn live_names() {
        assert_eq!(live_background_name("silk"), "Silk");
        assert_eq!(live_background_label("silk", "satin"), "Silk · Satin");
        for id in live_backgrounds_offered() {
            assert_ne!(live_background_name(id), "Live", "{id}");
        }
        assert_eq!(live_backgrounds_in_setup().last(), Some(&"ghost-fibers"));
    }
}
