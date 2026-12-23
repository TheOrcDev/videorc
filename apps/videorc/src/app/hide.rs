//! Hide from stream (plan 260 S2.6a part 6): the core's rules
//! (`desktop::capture_protection`, Electron's
//! `window-capture-protection.ts` and `protected-overlay-windows.ts`) on
//! the app's windows. Two routes keep a window out of a capture:
//!
//! - **Content protection** (`NSWindow.sharingType = .none`,
//!   `WDA_EXCLUDEFROMCAPTURE`) hides it from every capture app and
//!   screenshot on Windows, and from older capture methods on macOS:
//!   Notes always, and the Stream Manager with its switch on
//!   where that is how it hides (Windows). Applied once per window instance
//!   and released only where this app applied it, so a Stream Manager
//!   toggle can never expose Notes.
//! - **Videorc's ScreenCaptureKit filter** (macOS) leaves the window out of
//!   Videorc's own captures only, so the streamer's screenshots still see
//!   it: Notes, the Stream Manager with its switch on, and the ring light's
//!   native panel (plan 263, [`HideFromStream::register_native`]). The open
//!   windows' numbers are published on a watch; the Studio sends them as
//!   `protectedOverlayWindowIds` with `preview.screen.start` and to a
//!   running capture when they change.
//!
//! The capture's filter takes a moment to change, so a window this module
//! hides is told to the backend before it is shown ([`when_armed`]): from
//! then on the capture itself holds any frame that could show it
//! (`videorc-backend`'s `protected_windows`).
//!
//! Whether content protection (`sharingType = .none`) keeps a window out of
//! ScreenCaptureKit depends on the macOS. 26.5.1 seems to: on 2026-12-22 a
//! protected Notes in front of the test picture was in no frame with
//! Videorc's filter off, and with a readable sharing type it was. From macOS
//! 15 on, others report that it doesn't (tauri#14200, electron#48258); not
//! measured here. So Videorc never relies on it: its own filter is the
//! promise for its own captures, and other apps' captures may see the window.
//!
//! The main window and Captions are part of the show. The windows that
//! call [`HideFromStream::apply`] (Notes, the Stream Manager, the Preview)
//! land with Phase 3; a closed window leaves both routes on its own.

use std::collections::BTreeMap;
use std::future::Future;
use std::time::Duration;

use gpui::{App, Global, Window};
use tokio::sync::watch;
use videorc_app_core::desktop::capture_protection::{
    CaptureProtection, ContentProtectionWindow, ProtectionResult, WindowRole,
    window_in_capture_filter,
};
use videorc_app_core::desktop::permissions::PermissionPlatform;

use crate::platform;

/// A GPUI window, as the core's protection sees it.
struct NativeWindow<'a> {
    window: &'a Window,
    /// [`NOTES_CAPTURABLE_ENV`].
    stays_capturable: bool,
}

impl ContentProtectionWindow for NativeWindow<'_> {
    fn instance_id(&self) -> u64 {
        self.window.window_handle().window_id().as_u64()
    }

    fn set_content_protection(&mut self, on: bool) -> Result<(), String> {
        platform::current()
            .set_hidden_from_capture(self.window, on && !self.stays_capturable)
            .map(|_| ())
    }
}

/// What a capture-filter entry belongs to. Native windows (the ring
/// light's panel) have their own key space, so their key can never be
/// taken for a GPUI window id.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum FilterKey {
    /// A GPUI window, by its window id.
    Gpui(u64),
    /// A native window the app owns, by name.
    Native(&'static str),
}

/// The capture filter's entries: owner → capture window number.
#[derive(Debug, Clone, Default)]
pub struct FilterList {
    entries: BTreeMap<FilterKey, u32>,
}

impl FilterList {
    /// Answers whether the list changed.
    pub fn insert(&mut self, key: FilterKey, number: u32) -> bool {
        self.entries.insert(key, number) != Some(number)
    }

    /// Answers whether the list changed.
    pub fn remove(&mut self, key: FilterKey) -> bool {
        self.entries.remove(&key).is_some()
    }

    /// The numbers, sorted, no repeats.
    pub fn ids(&self) -> Vec<u32> {
        let mut ids: Vec<u32> = self.entries.values().copied().collect();
        ids.sort_unstable();
        ids.dedup();
        ids
    }
}

/// The windows this process protected, and the capture filter's list.
pub struct HideFromStream {
    protection: CaptureProtection,
    /// Window → its capture window number, while open.
    filtered: FilterList,
    filter_ids: watch::Sender<Vec<u32>>,
    /// The windows the backend's capture answered for.
    armed: watch::Receiver<Vec<u32>>,
}

impl Global for HideFromStream {}

/// The two ends the Studio's side holds ([`HideFromStream::install`]).
pub struct ProtectedList {
    /// The windows to leave out, on every change.
    pub ids: watch::Receiver<Vec<u32>>,
    /// Said back once the backend has them.
    pub armed: watch::Sender<Vec<u32>>,
}

/// How long a hidden window waits for the backend's answer before it is shown
/// anyway, with its "can appear in your recording" alert.
pub const ARM_TIMEOUT: Duration = Duration::from_secs(2);

/// Debug builds: `smoke:notes-capture`'s negative control. With this in the
/// launch env Notes is never named to the capture, so the same run must find
/// it in the recording (or the check proves nothing).
#[cfg(debug_assertions)]
pub const NOTES_NO_EXCLUSION_ENV: &str = "VIDEORC_NOTES_NO_EXCLUSION";

/// Debug builds: every pass of `smoke:notes-capture`. Notes keeps a readable
/// sharing type while the app believes it is hidden, so only Videorc's own
/// filter can keep it out. A macOS that honours `sharingType = .none` in
/// ScreenCaptureKit would otherwise hide Notes by itself, and the check would
/// pass without the filter.
#[cfg(debug_assertions)]
pub const NOTES_CAPTURABLE_ENV: &str = "VIDEORC_NOTES_CAPTURABLE";

#[cfg(debug_assertions)]
fn notes_switch(role: WindowRole, name: &str) -> bool {
    role == WindowRole::Notes && std::env::var(name).is_ok_and(|value| value == "1")
}

pub fn notes_exclusion_withheld(role: WindowRole) -> bool {
    #[cfg(debug_assertions)]
    return notes_switch(role, NOTES_NO_EXCLUSION_ENV);
    #[cfg(not(debug_assertions))]
    {
        let _ = role;
        false
    }
}

fn notes_stays_capturable(role: WindowRole) -> bool {
    #[cfg(debug_assertions)]
    return notes_switch(role, NOTES_CAPTURABLE_ENV);
    #[cfg(not(debug_assertions))]
    {
        let _ = role;
        false
    }
}

/// Waits until the backend has `number` on its list. False when it didn't
/// say so within `timeout`.
async fn wait_until_armed(
    armed: &mut watch::Receiver<Vec<u32>>,
    number: u32,
    timeout: impl Future<Output = ()>,
) -> bool {
    tokio::select! {
        said = armed.wait_for(|ids| ids.contains(&number)) => said.is_ok(),
        () = timeout => false,
    }
}

/// Runs `show(true)` as soon as the backend's capture has `window` on its
/// list. For a window that opens off screen: nothing may show it before. When
/// that takes longer than [`ARM_TIMEOUT`], `show(false)` comes first, and
/// `show(true)` whenever the answer does.
pub fn when_armed(window: &Window, cx: &mut App, mut show: impl FnMut(bool, &mut App) + 'static) {
    let number = platform::current().capture_window_id(window);
    let hide = cx.global::<HideFromStream>();
    let mut armed = hide.armed.clone();
    let mut wanted = hide.filter_ids.subscribe();
    cx.spawn(async move |cx| {
        let Some(number) = number else {
            cx.update(|cx| show(false, cx));
            return;
        };
        let timeout = cx.background_executor().timer(ARM_TIMEOUT);
        let ready = wait_until_armed(&mut armed, number, timeout).await;
        cx.update(|cx| show(ready, cx));
        if ready {
            return;
        }
        // The answer can still come, until the window closes.
        let closed = async move {
            let _ = wanted.wait_for(|ids| !ids.contains(&number)).await;
        };
        if wait_until_armed(&mut armed, number, closed).await {
            cx.update(|cx| show(true, cx));
        }
    })
    .detach();
}

impl HideFromStream {
    /// Sets the app's Hide from stream up and answers the capture filter's
    /// list (empty until a window asks) and where the backend's answer goes.
    pub fn install(cx: &mut App) -> ProtectedList {
        let (filter_ids, ids) = watch::channel(Vec::new());
        let (armed_tx, armed) = watch::channel(Vec::new());
        cx.set_global(Self {
            protection: CaptureProtection::default(),
            filtered: FilterList::default(),
            filter_ids,
            armed,
        });
        cx.on_window_closed(|cx, window_id| {
            let this = cx.global_mut::<Self>();
            let id = window_id.as_u64();
            this.protection.forget(id);
            if this.filtered.remove(FilterKey::Gpui(id)) {
                this.publish();
            }
        })
        .detach();
        ProtectedList {
            ids,
            armed: armed_tx,
        }
    }

    /// Applies `role`'s rule to `window`: when it opens, and on every Hide
    /// from stream switch. Content protection goes on or comes off; the
    /// window joins or leaves the capture filter. The answer is the
    /// protection's, which says when the platform can't hide the window.
    #[allow(dead_code)]
    pub fn apply(
        window: &Window,
        role: WindowRole,
        hidden_from_stream: bool,
        cx: &mut App,
    ) -> ProtectionResult {
        let platform_name = PermissionPlatform::current().as_str();
        let this = cx.global_mut::<Self>();
        let mut native = NativeWindow {
            window,
            stays_capturable: notes_stays_capturable(role),
        };
        let result = this
            .protection
            .apply(&mut native, role, platform_name, hidden_from_stream);
        if result == ProtectionResult::NotRequired {
            // A switch turned off (Windows' Stream Manager); a window this
            // never protected is left alone.
            this.protection.release(&mut native);
        }
        let id = native.instance_id();
        let changed = if window_in_capture_filter(role, platform_name, hidden_from_stream)
            && !notes_exclusion_withheld(role)
        {
            match platform::current().capture_window_id(window) {
                Some(number) => this.filtered.insert(FilterKey::Gpui(id), number),
                None => false,
            }
        } else {
            this.filtered.remove(FilterKey::Gpui(id))
        };
        if changed {
            this.publish();
        }
        result
    }

    /// Plan 263 R3: a native window the app owns (the ring light's panel)
    /// joins the capture filter under its own key, when `role`'s rule puts
    /// it there on this platform. Answers whether it is in the filter.
    pub fn register_native(key: &'static str, number: u32, role: WindowRole, cx: &mut App) -> bool {
        if !cx.has_global::<Self>() || number == 0 {
            return false;
        }
        let platform_name = PermissionPlatform::current().as_str();
        if !window_in_capture_filter(role, platform_name, false) {
            return false;
        }
        let this = cx.global_mut::<Self>();
        if this.filtered.insert(FilterKey::Native(key), number) {
            this.publish();
        }
        true
    }

    /// The native window left (the light turned off, its panel closed, the
    /// main window closed): only its entry goes.
    pub fn unregister_native(key: &'static str, cx: &mut App) {
        if !cx.has_global::<Self>() {
            return;
        }
        let this = cx.global_mut::<Self>();
        if this.filtered.remove(FilterKey::Native(key)) {
            this.publish();
        }
    }

    /// The filter's list, sorted, to whoever starts the screen capture.
    fn publish(&self) {
        self.filter_ids.send_replace(self.filtered.ids());
    }

    /// Snapshot of currently filtered capture window IDs for diagnostics/smoke.
    #[cfg(debug_assertions)]
    pub fn filtered_window_ids(cx: &App) -> Vec<u32> {
        cx.try_global::<Self>()
            .map(|this| this.filtered.ids())
            .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Plan 263 R3: a native entry sits beside the GPUI windows' and leaves
    /// on its own, in a key space a GPUI window id can never reach.
    #[test]
    fn a_native_entry_joins_and_leaves_without_touching_notes() {
        let notes = FilterKey::Gpui(7);
        let ring = FilterKey::Native("ring-light");
        let mut list = FilterList::default();
        assert!(list.insert(notes, 412));
        assert!(!list.insert(notes, 412), "unchanged");
        assert!(list.insert(ring, 977));
        assert_eq!(list.ids(), vec![412, 977]);
        assert!(list.remove(ring));
        assert_eq!(list.ids(), vec![412], "Notes' entry is unchanged");
        assert!(!list.remove(ring));
        assert!(list.insert(ring, 980));
        assert_eq!(list.ids(), vec![412, 980]);
        assert!(list.remove(notes));
        assert_eq!(list.ids(), vec![980], "the native entry outlives Notes");
    }

    #[test]
    fn a_native_key_never_collides_with_a_gpui_window_id() {
        let mut list = FilterList::default();
        list.insert(FilterKey::Gpui(0), 1);
        list.insert(FilterKey::Gpui(u64::MAX), 2);
        list.insert(FilterKey::Native("ring-light"), 3);
        assert_eq!(list.ids(), vec![1, 2, 3]);
        assert_ne!(FilterKey::Native("0"), FilterKey::Gpui(0));
        assert!(list.remove(FilterKey::Gpui(0)));
        assert_eq!(list.ids(), vec![2, 3]);
    }

    #[tokio::test]
    async fn a_window_waits_for_the_backends_answer_about_itself() {
        let (tx, mut armed) = watch::channel(vec![7]);
        let wait =
            tokio::spawn(
                async move { wait_until_armed(&mut armed, 412, std::future::pending()).await },
            );
        for _ in 0..5 {
            tokio::task::yield_now().await;
        }
        assert!(
            !wait.is_finished(),
            "an answer about another window is none"
        );
        tx.send_replace(vec![7, 412]);
        assert!(wait.await.unwrap());
    }

    #[tokio::test]
    async fn no_answer_in_time_says_so() {
        let (_tx, mut armed) = watch::channel(Vec::new());
        assert!(!wait_until_armed(&mut armed, 412, std::future::ready(())).await);
        // The Studio's side is gone: nothing will ever answer.
        let (tx, mut armed) = watch::channel(Vec::new());
        drop(tx);
        assert!(!wait_until_armed(&mut armed, 412, std::future::pending()).await);
    }

    #[test]
    fn two_entries_on_one_number_publish_it_once() {
        let mut list = FilterList::default();
        list.insert(FilterKey::Gpui(1), 5);
        list.insert(FilterKey::Native("ring-light"), 5);
        assert_eq!(list.ids(), vec![5]);
        list.remove(FilterKey::Native("ring-light"));
        assert_eq!(list.ids(), vec![5]);
    }
}
