//! The Studio page's grid (`studio-layout.ts`, P113). The breakpoint reads
//! the page's own width, not the window's: the sidebar and a narrow window
//! both push the inspector under the preview.

/// From this content width the inspector sits beside the preview
/// (`STUDIO_WIDE_MIN_PX`).
pub const STUDIO_WIDE_MIN_PX: f32 = 720.;

/// The inspector column's widest (`minmax(0, 20rem)`).
pub const INSPECTOR_MAX_PX: f32 = 320.;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StudioLayout {
    /// Two columns: the preview column spans both rows on the left; the
    /// transport heads the right column and the inspector fills under it.
    Wide,
    /// One column: the transport leads, then the preview, then the
    /// inspector.
    Narrow,
}

impl StudioLayout {
    pub fn for_width(width: f32) -> Self {
        if width >= STUDIO_WIDE_MIN_PX {
            StudioLayout::Wide
        } else {
            StudioLayout::Narrow
        }
    }

    /// The transport sticks to the top of a narrow page, unless the preview
    /// is docked there: the docked surface must not slide under it.
    pub fn transport_sticky(self, preview_docked: bool) -> bool {
        self == StudioLayout::Narrow && !preview_docked
    }
}

/// `previewFootprintRatio` (`preview-stage.tsx:268`): the stage's width over
/// its height. The canvas's own aspect, but a portrait canvas (the vertical
/// 9:16 profile) or none keeps the landscape 16:9 footprint, so the column
/// never towers.
pub fn stage_footprint(width: u32, height: u32) -> f32 {
    if width == 0 || height == 0 || height > width {
        16. / 9.
    } else {
        width as f32 / height as f32
    }
}

/// `previewSlotRatio` (`preview-stage.tsx:282`): the docked slot's width over
/// its height, always the canvas's real aspect (16:9 with none), so the
/// native surface glued to it is never squeezed. A portrait canvas gets a
/// true 9:16 slot centred in the landscape footprint.
pub fn stage_slot_aspect(width: u32, height: u32) -> f32 {
    if width == 0 || height == 0 {
        16. / 9.
    } else {
        width as f32 / height as f32
    }
}

/// The slot's share of the footprint's width: the slot is as tall as the
/// footprint, so its width is `slot / footprint` of the footprint's (1 for
/// a landscape canvas, the slot and the footprint being one box).
pub fn stage_slot_share(width: u32, height: u32) -> f32 {
    (stage_slot_aspect(width, height) / stage_footprint(width, height)).min(1.)
}

/// Audit U19: the cap never takes the stage under this, even when the window
/// is too short to keep Scenes' first row in view as well. A column too
/// narrow for it keeps its own shorter footprint (the cap only ever lowers
/// the stage, never raises it past the column's width).
pub const STAGE_MIN_HEIGHT_PX: f32 = 180.;

/// The stage's box in the preview column (audit U19).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StageFit {
    /// The stage's height: the footprint at the column's width, capped.
    pub height: f32,
    /// The slot's width inside it: the canvas's aspect at the stage's
    /// height, never wider than the column. Narrower than the column, the
    /// slot is letterboxed (centred on the video ground).
    pub slot_width: f32,
}

/// Audit U19: the stage's height so Scenes' first row of cards (their names,
/// keys and ⋯) stays in view under it, the slot letterboxed inside.
///
/// - `column_width`: the stage's width (the column's, inside its gutters).
/// - `footprint`: the stage's width over height ([`stage_footprint`]).
/// - `slot_aspect`: the slot's width over height ([`stage_slot_aspect`]).
/// - `view_height`: the page scroll's visible height.
/// - `above`: from the top of the scrolled content to the stage's top (the
///   column's gutter, and the Preview title when there is one).
/// - `below`: from the stage's bottom to the bottom of Scenes' first card
///   row (the foot row, the gutter, the Scenes heading and its controls).
///
/// Neither `above` nor `below` depends on the stage's height, so one
/// measurement settles it. The stage is the footprint at the column's width
/// when that fits, else the room left. The cap never goes under
/// [`STAGE_MIN_HEIGHT_PX`] (a column under `STAGE_MIN_HEIGHT_PX * footprint`
/// wide, 320 px at 16:9, keeps its shorter footprint) and the stage is never
/// taller than the view leaves inside the column's two gutters (the docked
/// slot must fit whole: Linux hides its child while the slot is not wholly in
/// view).
pub fn stage_fit(
    column_width: f32,
    footprint: f32,
    slot_aspect: f32,
    view_height: f32,
    above: f32,
    below: f32,
    gutter: f32,
) -> StageFit {
    let natural = column_width.max(0.) / footprint;
    let room = view_height - above - below;
    let whole = (view_height - 2. * gutter).max(STAGE_MIN_HEIGHT_PX);
    let cap = room.max(STAGE_MIN_HEIGHT_PX).min(whole);
    let height = natural.min(cap);
    let slot_width = (height * slot_aspect).min(column_width.max(0.));
    StageFit { height, slot_width }
}

/// Audit U5: the foot row's ring light control says "Ring light" beside its
/// bulb from this column width; narrower, the bulb stands alone (its
/// tooltip and accessible name still say it). The row then holds the
/// control with its words (about 120 px), Pop out and Close Preview (about
/// 230 px together) and their gaps with room to spare.
pub const RING_LIGHT_WORDS_MIN_COLUMN_PX: f32 = 440.;

/// The preview column's width inside its gutters, for the page's width.
pub fn preview_column_width(page_width: f32, gutter: f32) -> f32 {
    let column = match StudioLayout::for_width(page_width) {
        StudioLayout::Wide => page_width - INSPECTOR_MAX_PX,
        StudioLayout::Narrow => page_width,
    };
    (column - 2. * gutter).max(0.)
}

/// Whether the foot row's ring light control has room for its words.
pub fn ring_light_words_fit(page_width: f32, gutter: f32) -> bool {
    preview_column_width(page_width, gutter) >= RING_LIGHT_WORDS_MIN_COLUMN_PX
}

/// A section a door brings into view on the page's scroll.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StudioSection {
    /// Sources' Open Scenes (P283): `scrollIntoView({ block: 'start' })`
    /// (`scene-presets.tsx:102-105`).
    Scenes,
    /// Open Audio (P172 / P180): the Microphone row centred
    /// (`use-section-focus.ts:61`, `block: 'center'`).
    Audio,
    /// Gallery Vertical stream shot: the bottom-row panel at the foot of
    /// the preview column (`vertical-leg-monitor.tsx`).
    VerticalStream,
}

/// The scroll offset (GPUI's: zero at the top, more negative further down)
/// that brings `target` into `view`, both as window tops and bottoms: its top
/// at the view's top for Scenes, its middle at the view's middle for Audio
/// (its top when it is taller than the view), within the scroll's range. None
/// when it is there already.
pub fn reveal_offset(
    section: StudioSection,
    view: (f32, f32),
    target: (f32, f32),
    offset_y: f32,
    max_y: f32,
) -> Option<f32> {
    let (view_top, view_bottom) = view;
    let (top, bottom) = target;
    let shift = match section {
        StudioSection::Scenes | StudioSection::VerticalStream => view_top - top,
        StudioSection::Audio if bottom - top > view_bottom - view_top => view_top - top,
        StudioSection::Audio => (view_top + view_bottom) / 2. - (top + bottom) / 2.,
    };
    let y = (offset_y + shift).clamp(-max_y.max(0.), 0.);
    ((y - offset_y).abs() >= 0.5).then_some(y)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_stage_keeps_a_landscape_footprint() {
        assert_eq!(stage_footprint(1920, 1080), 1920. / 1080.);
        assert_eq!(stage_footprint(1440, 1080), 1440. / 1080.);
        assert_eq!(stage_footprint(1080, 1920), 16. / 9.);
        assert_eq!(stage_footprint(0, 0), 16. / 9.);
    }

    #[test]
    fn a_portrait_canvas_gets_a_true_slot_centred_in_the_footprint() {
        // Landscape: the slot is the footprint.
        assert_eq!(stage_slot_aspect(1920, 1080), 1920. / 1080.);
        assert_eq!(stage_slot_share(1920, 1080), 1.);
        assert_eq!(stage_slot_share(1440, 1080), 1.);
        // Portrait 9:16: a 9:16 slot, (9/16) / (16/9) of the footprint wide.
        assert_eq!(stage_slot_aspect(1080, 1920), 1080. / 1920.);
        assert!((stage_slot_share(1080, 1920) - 81. / 256.).abs() < 1e-6);
        // No canvas yet: the 16:9 footprint, whole.
        assert_eq!(stage_slot_aspect(0, 0), 16. / 9.);
        assert_eq!(stage_slot_share(0, 0), 1.);
    }

    const GUTTER: f32 = 16.;

    /// Audit U19 at 1512 x 881: the 16:9 stage at the column's full width
    /// would push Scenes' first row under the window, so it is capped to the
    /// room left and the slot letterboxed in it.
    #[test]
    fn a_wide_window_caps_the_stage_so_the_first_scene_row_fits() {
        let aspect = 16. / 9.;
        // A 940 px column: 528.75 px tall at 16:9. The view is 800 px; the
        // stage starts 16 px down and Scenes' first row ends 330 px under it.
        let fit = stage_fit(940., aspect, aspect, 800., 16., 330., GUTTER);
        assert_eq!(fit.height, 800. - 16. - 330.);
        assert!((fit.slot_width - 454. * aspect).abs() < 1e-3);
        assert!(fit.slot_width < 940. - 0.5, "letterboxed");
        // The first row's bottom lands exactly on the view's bottom.
        assert_eq!(16. + fit.height + 330., 800.);
    }

    /// At 1280 x 800 the stage already fits: nothing changes.
    #[test]
    fn a_stage_that_fits_keeps_its_footprint_at_the_column_width() {
        let aspect = 16. / 9.;
        // A 700 px column: 393.75 px tall, under the 454 px of room.
        let fit = stage_fit(700., aspect, aspect, 800., 16., 330., GUTTER);
        assert_eq!(fit.height, 700. / aspect);
        assert_eq!(fit.slot_width, 700.);
    }

    #[test]
    fn a_short_window_keeps_a_usable_stage_and_never_overflows_the_view() {
        let aspect = 16. / 9.;
        // No room at all for Scenes: the stage keeps its floor.
        let fit = stage_fit(940., aspect, aspect, 400., 16., 330., GUTTER);
        assert_eq!(fit.height, STAGE_MIN_HEIGHT_PX);
        assert!((fit.slot_width - STAGE_MIN_HEIGHT_PX * aspect).abs() < 1e-3);
        // A view shorter than the floor: the floor still, never negative.
        let tiny = stage_fit(940., aspect, aspect, 100., 16., 330., GUTTER);
        assert_eq!(tiny.height, STAGE_MIN_HEIGHT_PX);
        // Plenty of room under a tall view: never taller than the view
        // leaves inside the gutters, nor than the footprint.
        let tall = stage_fit(2000., aspect, aspect, 900., 16., 0., GUTTER);
        assert_eq!(tall.height, 900. - 2. * GUTTER);
        let narrow = stage_fit(300., aspect, aspect, 900., 16., 0., GUTTER);
        assert_eq!(narrow.height, 300. / aspect);
        // A column under 320 px keeps its own footprint, under the floor:
        // the cap only lowers the stage.
        let slim = stage_fit(300., aspect, aspect, 400., 16., 330., GUTTER);
        assert_eq!(slim.height, 300. / aspect);
        assert!(slim.height < STAGE_MIN_HEIGHT_PX);
        // A zero-width first paint: zero, not negative.
        assert_eq!(
            stage_fit(0., aspect, aspect, 800., 16., 330., GUTTER).height,
            0.
        );
    }

    /// A portrait canvas keeps its true 9:16 slot in the landscape footprint,
    /// capped or not.
    #[test]
    fn a_portrait_slot_stays_true_under_the_cap() {
        let footprint = 16. / 9.;
        let portrait = 9. / 16.;
        let fit = stage_fit(940., footprint, portrait, 800., 16., 330., GUTTER);
        assert_eq!(fit.height, 454.);
        assert!((fit.slot_width - 454. * portrait).abs() < 1e-3);
        let free = stage_fit(700., footprint, portrait, 800., 16., 330., GUTTER);
        assert!((free.slot_width - (700. / footprint) * portrait).abs() < 1e-3);
    }

    #[test]
    fn the_ring_light_says_its_name_while_the_column_has_room() {
        // Wide from 720: the column is the page less the 320 px inspector.
        assert_eq!(preview_column_width(1192., GUTTER), 840.);
        assert_eq!(preview_column_width(700., GUTTER), 668.);
        assert_eq!(preview_column_width(0., GUTTER), 0.);
        assert!(ring_light_words_fit(1192., GUTTER));
        // 720 wide: a 368 px column, too narrow for the words.
        assert!(!ring_light_words_fit(720., GUTTER));
        // Narrow (one column) at 700: room again.
        assert!(ring_light_words_fit(700., GUTTER));
        assert!(!ring_light_words_fit(400., GUTTER));
        assert!(ring_light_words_fit(
            INSPECTOR_MAX_PX + RING_LIGHT_WORDS_MIN_COLUMN_PX + 2. * GUTTER,
            GUTTER
        ));
    }

    #[test]
    fn scenes_scroll_to_the_top_of_the_view_within_the_range() {
        // View 100..600; Scenes at 900..1200 with nothing scrolled yet.
        assert_eq!(
            reveal_offset(
                StudioSection::Scenes,
                (100., 600.),
                (900., 1200.),
                0.,
                2000.
            ),
            Some(-800.)
        );
        // The page can scroll only 500 down: it stops there.
        assert_eq!(
            reveal_offset(StudioSection::Scenes, (100., 600.), (900., 1200.), 0., 500.),
            Some(-500.)
        );
        // Already at the top of the view: nothing to do.
        assert_eq!(
            reveal_offset(
                StudioSection::Scenes,
                (100., 600.),
                (100., 400.),
                -300.,
                2000.
            ),
            None
        );
    }

    #[test]
    fn audio_centres_in_the_view_or_shows_its_top_when_taller() {
        // View 0..600 (middle 300); Audio at 700..900 (middle 800).
        assert_eq!(
            reveal_offset(StudioSection::Audio, (0., 600.), (700., 900.), 0., 2000.),
            Some(-500.)
        );
        // Scrolled past it: back down to the top, never past zero.
        assert_eq!(
            reveal_offset(StudioSection::Audio, (0., 600.), (-200., 0.), -50., 2000.),
            Some(0.)
        );
        // Taller than the view: its top at the view's top.
        assert_eq!(
            reveal_offset(StudioSection::Audio, (0., 600.), (700., 1500.), 0., 2000.),
            Some(-700.)
        );
    }

    #[test]
    fn the_inspector_moves_beside_the_preview_from_720_px() {
        assert_eq!(StudioLayout::for_width(719.9), StudioLayout::Narrow);
        assert_eq!(StudioLayout::for_width(720.), StudioLayout::Wide);
        assert_eq!(StudioLayout::for_width(0.), StudioLayout::Narrow);
    }

    #[test]
    fn only_a_narrow_page_without_a_docked_preview_sticks_the_transport() {
        assert!(StudioLayout::Narrow.transport_sticky(false));
        assert!(!StudioLayout::Narrow.transport_sticky(true));
        assert!(!StudioLayout::Wide.transport_sticky(false));
    }
}
