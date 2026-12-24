//! Which of the Library's rows a frame draws. Every loaded recording was
//! built and laid out on every frame, so scrolling grew slower with each
//! Load more. Rows are one height, so their places are plain arithmetic: a
//! row stands at `index * ROW_HEIGHT` whether its neighbours are drawn or not.

/// A row and the rule under it: the 40 px poster (the tallest cell), 8 px
/// above and below, and 1 px. The last row has no rule.
pub(super) const ROW_HEIGHT: f32 = 57.;

/// Rows drawn past each end, so a Tab or Shift-Tab out of the last row in
/// view has the next one to go to (the Tab then scrolls it in).
const EXTRA: usize = 4;

/// The list's height with every row loaded.
pub(super) fn list_height(total: usize) -> f32 {
    (total as f32 * ROW_HEIGHT - 1.).max(0.)
}

/// The rows to draw, in order: those from the top of the view down a whole
/// window's height, and always `active`, the row the list's focus speaks for.
///
/// The list is never taller than its window, whose height is known before
/// the frame is laid out; the list's own is only known after, which would
/// leave a gap for a frame when the window grows.
pub(super) fn drawn_rows(
    total: usize,
    scrolled: f32,
    window_height: f32,
    active: Option<usize>,
) -> Vec<usize> {
    let shown = (window_height / ROW_HEIGHT).ceil().max(1.) as usize + 1;
    // A shorter list (a search, a delete) may still be scrolled past its end
    // here; the layout below brings it back.
    let first = ((scrolled.max(0.) / ROW_HEIGHT) as usize).min(total.saturating_sub(shown));
    let start = first.saturating_sub(EXTRA);
    let end = (first + shown + EXTRA).min(total);
    let mut rows: Vec<usize> = (start..end).collect();
    match active {
        Some(active) if active < start => rows.insert(0, active),
        Some(active) if active >= end && active < total => rows.push(active),
        _ => {}
    }
    rows
}

/// How far the list scrolls to have row `index` in view: not at all when it
/// is, else the least that shows it whole.
pub(super) fn scroll_to_show(index: usize, total: usize, scrolled: f32, view_height: f32) -> f32 {
    let top = index as f32 * ROW_HEIGHT;
    let bottom = (top + ROW_HEIGHT).min(list_height(total));
    if top < scrolled {
        top
    } else if bottom > scrolled + view_height {
        (bottom - view_height).max(0.)
    } else {
        scrolled
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_rows_near_the_view_are_drawn() {
        // 570 px: ten rows, one more for a row cut at the top, four past it.
        assert_eq!(
            drawn_rows(500, 0., 570., Some(0)),
            (0..15).collect::<Vec<_>>()
        );
        let far = drawn_rows(500, 100. * ROW_HEIGHT, 570., None);
        assert_eq!(far, (96..115).collect::<Vec<_>>());
        // A short list is all there, and an empty one is nothing.
        assert_eq!(drawn_rows(3, 0., 570., Some(0)), [0, 1, 2]);
        assert!(drawn_rows(0, 0., 570., None).is_empty());
    }

    #[test]
    fn the_active_row_is_always_drawn() {
        let rows = drawn_rows(500, 100. * ROW_HEIGHT, 570., Some(3));
        assert_eq!((rows[0], rows[1]), (3, 96));
        let rows = drawn_rows(500, 0., 570., Some(400));
        assert_eq!(rows.last(), Some(&400));
        // A stale active past the end is no row.
        assert_eq!(drawn_rows(20, 0., 570., Some(40)).last(), Some(&14));
    }

    #[test]
    fn a_list_scrolled_past_its_end_draws_its_last_rows() {
        let rows = drawn_rows(30, 400. * ROW_HEIGHT, 570., None);
        assert_eq!(rows, (15..30).collect::<Vec<_>>());
    }

    #[test]
    fn a_row_out_of_view_scrolls_in_by_the_least() {
        // In view: the list stays.
        assert_eq!(scroll_to_show(2, 100, 57., 400.), 57.);
        // Above: to its top. Below: until its foot shows.
        assert_eq!(scroll_to_show(1, 100, 300., 400.), 57.);
        assert_eq!(scroll_to_show(10, 100, 0., 400.), 11. * 57. - 400.);
        // The last row has no rule under it.
        assert_eq!(scroll_to_show(99, 100, 0., 400.), 100. * 57. - 1. - 400.);
    }
}
