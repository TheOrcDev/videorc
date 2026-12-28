//! Which of the Library's rows a frame draws. Every loaded recording was
//! built and laid out on every frame, so scrolling grew slower with each
//! Load more. The rows near the view stand in one block that lays itself out;
//! the ones before it are the space above the block, by the height each had
//! when it was last drawn (a row can carry a note line, which wraps).

use std::{collections::HashMap, ops::Range};

/// A row and the rule under it: the 40 px poster (the tallest cell), 8 px
/// above and below, and 1 px. What a row counts for until one was drawn; a
/// display's scale rounds each part to its own pixels.
pub(super) const ROW_HEIGHT: f32 = 57.;
/// The last row has none.
const RULE: f32 = 1.;

/// Rows drawn past each end, so a Tab or Shift-Tab out of the last row in
/// view has the next one to go to (the Tab then scrolls it in).
const EXTRA: usize = 4;

/// The height each row had when it was last drawn, its rule included.
pub(super) struct Heights {
    drawn: HashMap<String, f32>,
    /// What a row not drawn yet counts for: the lowest of the last frame's.
    plain: f32,
}

impl Default for Heights {
    fn default() -> Self {
        Self {
            drawn: HashMap::new(),
            plain: ROW_HEIGHT,
        }
    }
}

impl Heights {
    /// Where each of the list's rows stands.
    pub(super) fn places<'a>(&self, ids: impl Iterator<Item = &'a str>) -> Places {
        let mut foot = 0.;
        let mut tops = vec![foot];
        for id in ids {
            foot += self.drawn.get(id).copied().unwrap_or(self.plain);
            tops.push(foot);
        }
        Places { tops }
    }

    /// How far the list moves under a view `scrolled` down when its rows
    /// change from `before` to `after`: as far as the first row in view that
    /// is still there. Nothing at the top, where new rows are to be seen.
    pub(super) fn moved(&self, before: &[String], after: &[String], scrolled: f32) -> f32 {
        if scrolled < 1. {
            return 0.;
        }
        let old = self.places(before.iter().map(String::as_str));
        let new = self.places(after.iter().map(String::as_str));
        let now: HashMap<&str, usize> = after
            .iter()
            .enumerate()
            .map(|(index, id)| (id.as_str(), index))
            .collect();
        let first = old.tops.partition_point(|top| *top <= scrolled) - 1;
        (first..before.len())
            .find_map(|index| {
                let at = now.get(before[index].as_str())?;
                Some(new.top(*at) - old.top(index))
            })
            .unwrap_or(0.)
    }

    /// Takes the heights a frame gave its rows; `last` is the list's last
    /// row. Whether the list needs another frame to stand right.
    pub(super) fn measured<'a>(
        &mut self,
        rows: impl Iterator<Item = (&'a str, f32)>,
        last: Option<&str>,
    ) -> bool {
        let mut changed = false;
        let mut plain = f32::MAX;
        for (id, height) in rows {
            let height = if last == Some(id) {
                height + RULE
            } else {
                plain = plain.min(height);
                height
            };
            let known = self.drawn.get(id).copied().unwrap_or(self.plain);
            changed |= (known - height).abs() > 0.01;
            if self.drawn.get(id) != Some(&height) {
                self.drawn.insert(id.to_string(), height);
            }
        }
        if plain < f32::MAX && (plain - self.plain).abs() > 0.01 {
            self.plain = plain;
            changed = true;
        }
        changed
    }
}

/// Each row's top, and the last one's foot.
pub(super) struct Places {
    tops: Vec<f32>,
}

impl Places {
    fn total(&self) -> usize {
        self.tops.len() - 1
    }

    pub(super) fn top(&self, index: usize) -> f32 {
        self.tops[index]
    }

    /// The list's height with every row loaded.
    pub(super) fn height(&self) -> f32 {
        (self.tops[self.total()] - RULE).max(0.)
    }

    /// The rows to draw: from the top of the view down a whole window's
    /// height, and a few past each end.
    ///
    /// The list is never taller than its window, whose height is known before
    /// the frame is laid out; the list's own is only known after, which would
    /// leave a gap for a frame when the window grows.
    pub(super) fn drawn(&self, scrolled: f32, window_height: f32) -> Range<usize> {
        // A shorter list (a search, a delete) may still be scrolled past its
        // end here; the layout brings it back.
        let head = scrolled.clamp(0., (self.height() - window_height).max(0.));
        let foot = head + window_height.max(1.);
        let first = self.tops.partition_point(|top| *top <= head) - 1;
        let end = self.tops.partition_point(|top| *top < foot);
        first.saturating_sub(EXTRA)..(end + EXTRA).min(self.total())
    }

    /// How far the list scrolls to have row `index` in view: not at all when
    /// it is, else the least that shows it whole.
    pub(super) fn scroll_to_show(&self, index: usize, scrolled: f32, view_height: f32) -> f32 {
        let top = self.top(index);
        let bottom = self.top(index + 1).min(self.height());
        if top < scrolled {
            top
        } else if bottom > scrolled + view_height {
            (bottom - view_height).max(0.)
        } else {
            scrolled
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(total: usize) -> Vec<String> {
        (0..total).map(|index| index.to_string()).collect()
    }

    fn plain(total: usize) -> Places {
        Heights::default().places(ids(total).iter().map(String::as_str))
    }

    #[test]
    fn only_the_rows_near_the_view_are_drawn() {
        // 570 px: ten rows and four past them; eleven when the top one is cut.
        assert_eq!(plain(500).drawn(0., 570.), 0..14);
        assert_eq!(plain(500).drawn(100. * 57., 570.), 96..114);
        assert_eq!(plain(500).drawn(100.5 * 57., 570.), 96..115);
        // A short list is all there, and an empty one is nothing.
        assert_eq!(plain(3).drawn(0., 570.), 0..3);
        assert!(plain(0).drawn(0., 570.).is_empty());
        assert_eq!(plain(0).height(), 0.);
    }

    #[test]
    fn a_list_scrolled_past_its_end_draws_its_last_rows() {
        assert_eq!(plain(30).drawn(400. * 57., 570.), 15..30);
    }

    #[test]
    fn a_row_out_of_view_scrolls_in_by_the_least() {
        let places = plain(100);
        // In view: the list stays.
        assert_eq!(places.scroll_to_show(2, 57., 400.), 57.);
        // Above: to its top. Below: until its foot shows.
        assert_eq!(places.scroll_to_show(1, 300., 400.), 57.);
        assert_eq!(places.scroll_to_show(10, 0., 400.), 11. * 57. - 400.);
        // The last row has no rule under it.
        assert_eq!(places.scroll_to_show(99, 0., 400.), 100. * 57. - 1. - 400.);
    }

    #[test]
    fn a_taller_row_moves_the_ones_after_it_once_it_was_drawn() {
        let ids = ids(4);
        let mut heights = Heights::default();
        let rows =
            |tall: f32, last: f32| [("0", 57.), ("1", tall), ("2", 57.), ("3", last)].into_iter();
        assert!(heights.measured(rows(89., 56.), Some("3")));
        let places = heights.places(ids.iter().map(String::as_str));
        assert_eq!((places.top(1), places.top(2)), (57., 146.));
        assert_eq!(places.height(), 259.);
        // The same frame again asks for no other.
        assert!(!heights.measured(rows(89., 56.), Some("3")));
        // A wider window unwraps the note.
        assert!(heights.measured(rows(73., 56.), Some("3")));
    }

    #[test]
    fn rows_new_or_gone_above_the_view_move_it_by_their_height() {
        let rows = |ids: &[&str]| ids.iter().map(|id| id.to_string()).collect::<Vec<_>>();
        let mut heights = Heights::default();
        heights.measured([("a", 57.), ("b", 89.), ("c", 57.)].into_iter(), None);
        let before = rows(&["a", "b", "c", "d", "e"]);
        // At `c`, 146 px down.
        let moved = |after: &[&str], scrolled: f32| heights.moved(&before, &rows(after), scrolled);
        assert_eq!(moved(&["new", "a", "b", "c", "d", "e"], 150.), 57.);
        assert_eq!(moved(&["a", "c", "d", "e"], 150.), -89.);
        // Below the view nothing moves it; nor when the list is at its top.
        assert_eq!(moved(&["a", "b", "c", "new", "e"], 150.), 0.);
        assert_eq!(moved(&["new", "a", "b", "c", "d", "e"], 0.), 0.);
        // The row at the top of the view is gone: the next one speaks for it.
        assert_eq!(moved(&["new", "a", "b", "d", "e"], 150.), 0.);
        // None of the rows in view is left.
        assert_eq!(moved(&["a", "b"], 150.), 0.);
    }

    #[test]
    fn rows_not_drawn_yet_count_as_the_display_draws_them() {
        // 125%: the rule is one pixel of 0.8.
        let mut heights = Heights::default();
        assert!(heights.measured([("0", 56.8), ("1", 72.8)].into_iter(), None));
        let places = heights.places(["0", "1", "2"].into_iter());
        assert!((places.top(3) - (56.8 + 72.8 + 56.8)).abs() < 0.001);
    }
}
