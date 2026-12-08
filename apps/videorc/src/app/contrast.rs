//! Increase Contrast follows the OS (#2990), as Electron's
//! `@media (prefers-contrast: more)` does: macOS's Increase Contrast, the
//! Linux portal's `org.freedesktop.appearance` `contrast`, and a Windows
//! contrast theme at start (`platform::increase_contrast_now` and
//! `platform::watch_increase_contrast` say what each OS gives).
//!
//! The kit draws from [`IncreaseContrast`]; this module is its only writer.
//! A forced look (the smokes' `ui-appearance`, a screenshot) wins over the
//! OS until it is given back, and then the OS's value returns.

use gpui::{App, Global};
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};
use videorc_kit::theme::IncreaseContrast;

/// Where the contrast comes from: the OS's value now, and a forced one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Contrast {
    os: bool,
    forced: Option<bool>,
}

impl Global for Contrast {}

impl Contrast {
    fn effective(self) -> bool {
        self.forced.unwrap_or(self.os)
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

/// The OS's contrast changed to `on`.
pub fn set_os(on: bool, cx: &mut App) {
    update(cx, |contrast| contrast.os = on);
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
    if cx.try_global::<IncreaseContrast>() != Some(&next) {
        cx.set_global(next);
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
