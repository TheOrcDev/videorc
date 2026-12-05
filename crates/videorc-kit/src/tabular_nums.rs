//! Tabular figures, Tailwind's `tabular-nums` (CSS `font-variant-numeric:
//! tabular-nums`): every digit takes the same advance, so a timer, a count,
//! a duration or a meter's value keeps its width while it changes instead of
//! jittering as a `1` turns into a `0`. It's the OpenType `tnum` feature,
//! which the system font (SF Pro on macOS, Segoe UI on Windows) and the Linux
//! fallbacks carry.
//!
//! [`TabularNums::tabular_nums`] works on any styled element, as the class
//! does: the feature is part of the element's text style, so the strings
//! under it inherit it, and so does text the kit shapes from
//! `window.text_style()` (the Retro LCD's [`crate::tracking::TrackedText`]).
//! Text shaped with a hand-built `Font` takes [`tabular_figures`] instead.

use std::sync::{Arc, LazyLock};

use gpui::{FontFeatures, Styled};

/// The `tnum` feature on, for a `Font` the caller builds itself.
pub fn tabular_figures() -> FontFeatures {
    // One shared list: a style is refined many times per frame.
    static TNUM: LazyLock<FontFeatures> =
        LazyLock::new(|| FontFeatures(Arc::new(vec![("tnum".into(), 1)])));
    TNUM.clone()
}

/// `tabular-nums` on any styled element.
pub trait TabularNums: Styled + Sized {
    /// Digits of one width in this element's text and its children's.
    fn tabular_nums(self) -> Self {
        self.font_features(tabular_figures())
    }
}

impl<E: Styled> TabularNums for E {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_feature_is_tnum_on_and_nothing_else() {
        assert_eq!(
            tabular_figures().tag_value_list(),
            &[("tnum".to_string(), 1)]
        );
    }
}
