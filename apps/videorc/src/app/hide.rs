//! Hide from stream (plan 260 S2.6a part 6): the core's rules
//! (`desktop::capture_protection`, Electron's
//! `window-capture-protection.ts` and `protected-overlay-windows.ts`) on
//! the app's windows. Two routes keep a window out of a capture:
//!
//! - **Content protection** (`NSWindow.sharingType = .none`,
//!   `WDA_EXCLUDEFROMCAPTURE`) hides it from every capture app and
//!   screenshot: Notes always, and the Stream Manager with its switch on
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
//! Content protection (`sharingType = .none`) does not keep a window out of
//! ScreenCaptureKit on macOS 15 and later (other apps' captures still see
//! it); only Videorc's own filter leaves a window out of Videorc's own
//! captures there (plan 263 R3).
//!
//! The main window and Captions are part of the show. The windows that
//! call [`HideFromStream::apply`] (Notes, the Stream Manager, the Preview)
//! land with Phase 3; a closed window leaves both routes on its own.

use std::collections::BTreeMap;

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
}

impl ContentProtectionWindow for NativeWindow<'_> {
    fn instance_id(&self) -> u64 {
        self.window.window_handle().window_id().as_u64()
    }

    fn set_content_protection(&mut self, on: bool) -> Result<(), String> {
        platform::current()
            .set_hidden_from_capture(self.window, on)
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
}

impl Global for HideFromStream {}

impl HideFromStream {
    /// Sets the app's Hide from stream up and answers the capture filter's
    /// list (empty until a window asks).
    pub fn install(cx: &mut App) -> watch::Receiver<Vec<u32>> {
        let (filter_ids, ids) = watch::channel(Vec::new());
        cx.set_global(Self {
            protection: CaptureProtection::default(),
            filtered: FilterList::default(),
            filter_ids,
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
        ids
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
        let mut native = NativeWindow { window };
        let result = this
            .protection
            .apply(&mut native, role, platform_name, hidden_from_stream);
        if result == ProtectionResult::NotRequired {
            // A switch turned off (Windows' Stream Manager); a window this
            // never protected is left alone.
            this.protection.release(&mut native);
        }
        let id = native.instance_id();
        let changed = if window_in_capture_filter(role, platform_name, hidden_from_stream) {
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
