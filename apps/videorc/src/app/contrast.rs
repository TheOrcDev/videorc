//! Increase Contrast follows the OS (#2990), as Electron's
//! `@media (prefers-contrast: more)` does: macOS's Increase Contrast, the
//! Linux portal's `org.freedesktop.appearance` `contrast`, and a Windows
//! contrast theme (`platform::increase_contrast_now` and
//! `platform::watch_increase_contrast` say what each OS gives).
//!
//! The kit draws from [`IncreaseContrast`]; this module is its only writer.
//! A forced look (the smokes' `ui-appearance`, a screenshot) wins over the
//! OS until it is given back, and then the OS's value returns.
//!
//! Under a Windows contrast theme the kit also draws in the theme's own
//! system colours (`theme::set_forced_colors`, W04 / #3062), as Chromium's
//! forced colours repainted Electron's pages. A forced look draws the
//! stylesheet's tokens instead, so the parity proofs' contrast shots stay
//! the kit's Increase Contrast look.

use gpui::{App, Global};
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};
use videorc_kit::theme::{IncreaseContrast, SystemColors, set_forced_colors};

/// Where the contrast comes from: the OS's value now, and a forced one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Contrast {
    os: bool,
    /// The OS contrast theme's colours while it is on (Windows only).
    os_colors: Option<SystemColors>,
    forced: Option<bool>,
}

impl Global for Contrast {}

impl Contrast {
    fn effective(self) -> bool {
        self.forced.unwrap_or(self.os)
    }

    /// The colours the kit draws in: the OS contrast theme's, unless a look
    /// is forced.
    fn forced_colors(self) -> Option<SystemColors> {
        if self.forced.is_some() || !self.os {
            return None;
        }
        self.os_colors
    }
}

/// Reads the OS's contrast now, and keeps following it where the OS says
/// when it changes. Call once, before the first window opens.
pub fn install(cx: &mut App) {
    if let Some(on) = crate::platform::increase_contrast_now() {
        set_os(on, cx);
    }
    let (sender, receiver) = unbounded_channel();
    if crate::platform::watch_increase_contrast(sender) {
        follow(receiver, cx);
    }
}

/// Applies each value the OS's watcher sends, on the main thread, until the
/// watcher is gone.
fn follow(mut receiver: UnboundedReceiver<bool>, cx: &mut App) {
    cx.spawn(async move |cx| {
        while let Some(on) = receiver.recv().await {
            cx.update(|cx| set_os(on, cx));
        }
    })
    .detach();
}

/// The OS's contrast changed to `on` (or its theme's colours did): the
/// colours are read again here.
pub fn set_os(on: bool, cx: &mut App) {
    let colors = if on {
        crate::platform::contrast_colors_now()
    } else {
        None
    };
    set_os_with_colors(on, colors, cx);
}

fn set_os_with_colors(on: bool, colors: Option<SystemColors>, cx: &mut App) {
    update(cx, |contrast| {
        contrast.os = on;
        contrast.os_colors = colors;
    });
}

/// A forced look: `Some` wins over the OS, `None` gives it back.
pub fn set_forced(forced: Option<bool>, cx: &mut App) {
    update(cx, |contrast| contrast.forced = forced);
}

fn update(cx: &mut App, change: impl FnOnce(&mut Contrast)) {
    let mut contrast = cx.try_global::<Contrast>().copied().unwrap_or_default();
    change(&mut contrast);
    cx.set_global(contrast);
    let next = IncreaseContrast(contrast.effective());
    let contrast_changed = cx.try_global::<IncreaseContrast>() != Some(&next);
    if contrast_changed {
        cx.set_global(next);
    }
    let palette_changed = set_forced_colors(contrast.forced_colors());
    if contrast_changed || palette_changed {
        // Every window draws its tokens again. Called from a task or a smoke
        // command, never from inside a draw.
        cx.refresh_windows();
    }
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;

    use super::*;

    fn shown(cx: &TestAppContext) -> bool {
        cx.read(|cx| cx.try_global::<IncreaseContrast>().is_some_and(|it| it.0))
    }

    const NIGHT_SKY: SystemColors = SystemColors {
        window: 0x000000ff,
        window_text: 0xffffffff,
        highlight: 0xd6b4fdff,
        highlight_text: 0x2b2b2bff,
        hotlight: 0x75e9fcff,
        gray_text: 0xa6a6a6ff,
        button_face: 0x000000ff,
        button_text: 0xffee32ff,
    };

    /// What the kit is told to draw in. The process-wide palette itself is
    /// not read here: tests run side by side and every `update` sets it.
    fn colors(cx: &TestAppContext) -> Option<SystemColors> {
        cx.read(|cx| {
            cx.try_global::<Contrast>()
                .copied()
                .unwrap_or_default()
                .forced_colors()
        })
    }

    #[gpui::test]
    fn a_contrast_theme_draws_in_its_colours_unless_a_look_is_forced(cx: &mut TestAppContext) {
        cx.update(|cx| set_os_with_colors(true, Some(NIGHT_SKY), cx));
        assert_eq!(colors(cx), Some(NIGHT_SKY));
        assert!(shown(cx), "Increase Contrast on with it");
        // The parity proofs' forced looks keep the stylesheet's tokens.
        cx.update(|cx| set_forced(Some(true), cx));
        assert_eq!(colors(cx), None, "a forced contrast look");
        cx.update(|cx| set_forced(Some(false), cx));
        assert_eq!(colors(cx), None, "a forced plain look");
        cx.update(|cx| set_forced(None, cx));
        assert_eq!(colors(cx), Some(NIGHT_SKY), "given back");
        cx.update(|cx| set_os_with_colors(false, None, cx));
        assert_eq!(colors(cx), None, "the contrast theme off");
    }

    #[gpui::test]
    fn the_os_value_sets_increase_contrast(cx: &mut TestAppContext) {
        assert!(!shown(cx), "without the OS's word, contrast is normal");
        cx.update(|cx| set_os(true, cx));
        assert!(shown(cx));
        cx.update(|cx| set_os(false, cx));
        assert!(!shown(cx));
    }

    #[gpui::test]
    fn a_forced_look_beats_the_os_until_given_back(cx: &mut TestAppContext) {
        cx.update(|cx| set_os(true, cx));
        cx.update(|cx| set_forced(Some(false), cx));
        assert!(!shown(cx), "forced off wins over the OS's on");
        cx.update(|cx| set_os(false, cx));
        cx.update(|cx| set_forced(Some(true), cx));
        assert!(shown(cx), "forced on wins over the OS's off");
        cx.update(|cx| set_forced(None, cx));
        assert!(!shown(cx), "given back, the OS's value returns");
    }

    #[gpui::test]
    fn a_live_change_from_the_os_updates_the_global(cx: &mut TestAppContext) {
        let (sender, receiver) = unbounded_channel();
        cx.update(|cx| follow(receiver, cx));
        sender.send(true).unwrap();
        cx.run_until_parked();
        assert!(shown(cx), "the OS turned Increase Contrast on");
        sender.send(false).unwrap();
        cx.run_until_parked();
        assert!(!shown(cx), "and off again");

        // A live change while a look is forced waits under it.
        cx.update(|cx| set_forced(Some(false), cx));
        sender.send(true).unwrap();
        cx.run_until_parked();
        assert!(!shown(cx), "the forced look still wins");
        cx.update(|cx| set_forced(None, cx));
        assert!(shown(cx), "given back, the live OS value shows");
    }
}
