//! System Settings → Accessibility → Display → Increase Contrast (#2990):
//! NSWorkspace's `accessibilityDisplayShouldIncreaseContrast`, and its
//! `NSWorkspaceAccessibilityDisplayOptionsDidChangeNotification` for a
//! change while the app runs (what Chromium's `prefers-contrast` follows).
//! Main thread only: the notification arrives there, and the value goes to
//! the app through a channel (`app::contrast`), never into a draw.

use std::cell::RefCell;

use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, NSObject};
use objc2::{ClassType, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_foundation::NSString;
use tokio::sync::mpsc::UnboundedSender;

use crate::platform::ContrastReading;

thread_local! {
    static SENDER: RefCell<Option<UnboundedSender<ContrastReading>>> = const { RefCell::new(None) };
    static OBSERVER: RefCell<Option<Retained<ContrastObserver>>> = const { RefCell::new(None) };
}

fn workspace() -> Option<Retained<AnyObject>> {
    let class = AnyClass::get(c"NSWorkspace")?;
    unsafe { msg_send![class, sharedWorkspace] }
}

/// Increase Contrast now, or `None` off the main thread or without AppKit.
pub fn now() -> Option<bool> {
    MainThreadMarker::new()?;
    let workspace = workspace()?;
    Some(unsafe { msg_send![&*workspace, accessibilityDisplayShouldIncreaseContrast] })
}

/// Reduce Motion now (System Settings → Accessibility → Display, one of the
/// same display options), or `None` off the main thread or without AppKit.
/// Point reads it (plan 274 S3: a mark and its Zoom look cut, never ease).
pub fn reduce_motion_now() -> Option<bool> {
    MainThreadMarker::new()?;
    let workspace = workspace()?;
    Some(unsafe { msg_send![&*workspace, accessibilityDisplayShouldReduceMotion] })
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "VideorcGpuiContrastObserver"]
    struct ContrastObserver;
    impl ContrastObserver {
        #[unsafe(method(displayOptionsChanged:))]
        fn display_options_changed(&self, _notification: &AnyObject) {
            // The notification covers every display option (Reduce
            // Transparency, Differentiate Without Color, ...): send the
            // contrast as it is now; the app ignores an unchanged value.
            if let Some(on) = now() {
                SENDER.with_borrow(|sender| {
                    if let Some(sender) = sender {
                        let _ = sender.send((on, None));
                    }
                });
            }
        }
    }
);

/// Starts following Increase Contrast. False off the main thread or
/// without AppKit.
pub fn watch(sender: UnboundedSender<ContrastReading>) -> bool {
    let Some(_main) = MainThreadMarker::new() else {
        return false;
    };
    let Some(workspace) = workspace() else {
        return false;
    };
    SENDER.with_borrow_mut(|slot| *slot = Some(sender));
    unsafe {
        let observer: Retained<ContrastObserver> = msg_send![ContrastObserver::class(), new];
        // NSWorkspace posts it on its own center, not the default one.
        let center: Retained<AnyObject> = msg_send![&*workspace, notificationCenter];
        let name =
            NSString::from_str("NSWorkspaceAccessibilityDisplayOptionsDidChangeNotification");
        let _: () = msg_send![
            &*center,
            addObserver: &*observer,
            selector: sel!(displayOptionsChanged:),
            name: &*name,
            object: std::ptr::null::<AnyObject>()
        ];
        OBSERVER.with_borrow_mut(|slot| *slot = Some(observer));
    }
    true
}
