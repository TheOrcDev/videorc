//! macOS (plan 260 S2.6a, lane L4): the AppKit and IOKit calls behind
//! [`Platform`], as spike S0.7 (`spikes/gpui/spike-desktop/src/os.rs`)
//! proved them under GPUI 0.3.14.

pub mod camera_extension;
pub mod contrast;
pub mod front_app;
pub mod keychain;
pub mod menu_inspect;
pub mod speech;
pub mod spelling;
pub mod status_item;
pub mod terminate;

use std::ffi::c_void;
use std::sync::Arc;

use gpui::Window;
use objc2::ClassType;
use objc2::rc::Retained;
use objc2_app_kit::{
    NSAppearance, NSAppearanceCustomization, NSAppearanceNameDarkAqua, NSView, NSWindow,
    NSWindowSharingType,
};
use objc2_av_foundation::{
    AVAuthorizationStatus, AVCaptureDevice, AVMediaType, AVMediaTypeAudio, AVMediaTypeVideo,
};
use objc2_foundation::{NSBundle, NSDateFormatter, NSLocale, NSPoint, NSRect, NSSize, NSString};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use videorc_app_core::desktop::camera_extension::CameraExtensionBinding;
use videorc_app_core::desktop::permissions::{
    MediaAccessPermission, MediaAccessStatus, MediaPane, PermissionFuture,
    screen_status_from_preflight,
};

use super::{OsResult, Platform, ScreenFrame, SmokeWindowLevel};

/// The user's way of writing a day and a time (`format::day_label`): the
/// pattern `NSDateFormatter` resolves for `Intl`'s `{ month: 'short', day:
/// 'numeric', hour: '2-digit', minute: '2-digit' }` (the template
/// `MMMdjjmm`) in the current locale, which carries the region and the
/// 24-hour setting from System Settings, with that locale's month and
/// AM/PM words. "MMM d, hh:mm a" in the US, "d MMM, HH:mm" in the UK.
pub fn date_style() -> Option<videorc_app_core::format::DateStyle> {
    let locale = NSLocale::currentLocale();
    let template = NSString::from_str("MMMdjjmm");
    let pattern =
        NSDateFormatter::dateFormatFromTemplate_options_locale(&template, 0, Some(&locale))?
            .to_string();
    let formatter = NSDateFormatter::new();
    formatter.setLocale(Some(&locale));
    let short_months: Vec<String> = formatter
        .shortMonthSymbols()
        .to_vec()
        .iter()
        .map(|month| month.to_string())
        .collect();
    if pattern.is_empty() || short_months.len() != 12 {
        return None;
    }
    Some(videorc_app_core::format::DateStyle {
        pattern,
        short_months,
        am: formatter.AMSymbol().to_string(),
        pm: formatter.PMSymbol().to_string(),
    })
}

/// The app's own note that it has asked for Screen & System Audio Recording
/// (the bundle's preferences; macOS has no call for "was I asked").
const SCREEN_ASKED_KEY: &str = "videorcScreenRecordingAsked";

fn screen_asked_before() -> bool {
    objc2_foundation::NSUserDefaults::standardUserDefaults()
        .boolForKey(&NSString::from_str(SCREEN_ASKED_KEY))
}

fn remember_screen_asked() {
    objc2_foundation::NSUserDefaults::standardUserDefaults()
        .setBool_forKey(true, &NSString::from_str(SCREEN_ASKED_KEY));
}

/// AppKit adds its own Enter Full Screen item to a menu titled View unless
/// told not to; beside the app's own full screen item it was a second one,
/// and it read Enter Full Screen in full screen (release check e24c).
/// Electron turns it off the same way, before the app finishes launching:
/// a registered default, for this run only, never written to the app's
/// preferences file.
pub fn hide_automatic_full_screen_item() {
    use objc2::runtime::AnyObject;
    let key = NSString::from_str("NSFullScreenMenuItemEverywhere");
    let no = objc2_foundation::NSNumber::new_bool(false);
    let value: &AnyObject = &no;
    let defaults =
        objc2_foundation::NSDictionary::<NSString, AnyObject>::from_slices(&[&*key], &[value]);
    // SAFETY: an NSString key and an NSNumber value, the registration
    // dictionary's documented types.
    unsafe {
        objc2_foundation::NSUserDefaults::standardUserDefaults().registerDefaults(&defaults);
    }
}

/// AppKit's notifications that the window the View menu's full screen item
/// acts on changed state: any window of the app entered or left full screen
/// (sent once the transition is over), became or stopped being the key
/// window, closed or minimized, or the app was hidden or came back. Kept for
/// the app's life (`app::menus`); removed when dropped.
pub struct WindowStateObserver {
    tokens: Vec<Retained<objc2::runtime::ProtocolObject<dyn objc2_foundation::NSObjectProtocol>>>,
}

impl WindowStateObserver {
    /// `on_change` runs on the main thread for each notification.
    pub fn start(on_change: impl Fn() + 'static) -> Self {
        use objc2_app_kit::{
            NSApplicationDidBecomeActiveNotification, NSApplicationDidHideNotification,
            NSWindowDidBecomeKeyNotification, NSWindowDidEnterFullScreenNotification,
            NSWindowDidExitFullScreenNotification, NSWindowDidMiniaturizeNotification,
            NSWindowDidResignKeyNotification, NSWindowWillCloseNotification,
        };
        use objc2_foundation::{NSNotification, NSNotificationCenter, NSOperationQueue};
        let block = block2::RcBlock::new(move |_: std::ptr::NonNull<NSNotification>| on_change());
        let center = NSNotificationCenter::defaultCenter();
        let queue = NSOperationQueue::mainQueue();
        // SAFETY: AppKit's constant notification names, read once; extern
        // statics, so reading them is unsafe.
        let names = unsafe {
            [
                NSWindowDidEnterFullScreenNotification,
                NSWindowDidExitFullScreenNotification,
                NSWindowDidBecomeKeyNotification,
                NSWindowDidResignKeyNotification,
                NSWindowWillCloseNotification,
                NSWindowDidMiniaturizeNotification,
                NSApplicationDidHideNotification,
                NSApplicationDidBecomeActiveNotification,
            ]
        };
        let mut tokens = Vec::with_capacity(names.len());
        for name in names {
            // SAFETY: no object, so every window's; the block runs on the
            // main queue, where it was made.
            let token = unsafe {
                center.addObserverForName_object_queue_usingBlock(
                    Some(name),
                    None,
                    Some(&queue),
                    &block,
                )
            };
            tokens.push(token);
        }
        Self { tokens }
    }
}

impl Drop for WindowStateObserver {
    fn drop(&mut self) {
        use objc2::runtime::AnyObject;
        let center = objc2_foundation::NSNotificationCenter::defaultCenter();
        for token in &self.tokens {
            let token: &objc2::runtime::ProtocolObject<dyn objc2_foundation::NSObjectProtocol> =
                token;
            // SAFETY: a token this center handed out.
            unsafe {
                center.removeObserver(<objc2::runtime::ProtocolObject<
                    dyn objc2_foundation::NSObjectProtocol,
                > as AsRef<AnyObject>>::as_ref(token));
            }
        }
    }
}

/// `NSFloatingWindowLevel`, what Electron's `setAlwaysOnTop(true)` uses.
const FLOATING_LEVEL: isize = 3;
const NORMAL_LEVEL: isize = 0;
/// `NSScreenSaverWindowLevel`, Electron's `screen-saver` level.
const SCREEN_SAVER_LEVEL: isize = 1000;

#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
    fn IOPMAssertionCreateWithName(
        assertion_type: *const c_void,
        level: u32,
        name: *const c_void,
        id: *mut u32,
    ) -> i32;
    fn IOPMAssertionRelease(id: u32) -> i32;
}

/// `kIOPMAssertionLevelOn`.
const ASSERTION_LEVEL_ON: u32 = 255;

/// Electron's `powerSaveBlocker.start('prevent-display-sleep')` on macOS:
/// Chromium's `kIOPMAssertionTypeNoDisplaySleep`, as the Rust app holds it
/// (`SLEEP_ASSERTION_TYPE` in videorc-rust's `desktop/permissions.rs`).
const SLEEP_ASSERTION_TYPE: &str = "NoDisplaySleepAssertion";

/// AVFoundation's media type for a camera or microphone grant.
fn media_type(permission: MediaAccessPermission) -> Option<&'static AVMediaType> {
    // SAFETY: AVFoundation's constant strings, alive for the process.
    unsafe {
        match permission {
            MediaAccessPermission::Camera => AVMediaTypeVideo,
            MediaAccessPermission::Microphone => AVMediaTypeAudio,
            MediaAccessPermission::Screen => None,
        }
    }
}

/// The scroll bars macOS draws (`NSScroller.preferredScrollerStyle`):
/// classic, in a gutter and always shown, with a mouse plugged in or "Show
/// scroll bars: Always"; overlay otherwise. The kit's ScrollArea follows it,
/// as Chromium's native bars do in Electron.
pub fn system_scrollbar_style() -> videorc_kit::ScrollbarStyle {
    use objc2::msg_send;
    use objc2::runtime::AnyClass;
    let Some(class) = AnyClass::get(c"NSScroller") else {
        return videorc_kit::ScrollbarStyle::Overlay;
    };
    // SAFETY: an AppKit class method on the main thread returning
    // NSScrollerStyle, an NSInteger: 0 is legacy (classic), 1 overlay.
    let style: isize = unsafe { msg_send![class, preferredScrollerStyle] };
    if style == 0 {
        videorc_kit::ScrollbarStyle::Classic
    } else {
        videorc_kit::ScrollbarStyle::Overlay
    }
}

/// The primary display's height in points (`NSScreen.screens[0]`), what
/// flips a top-left frame into AppKit's bottom-left one.
fn primary_screen_height() -> OsResult<f64> {
    use objc2::msg_send;
    use objc2::runtime::{AnyClass, AnyObject};
    let class = AnyClass::get(c"NSScreen").ok_or("no NSScreen class")?;
    // SAFETY: AppKit class methods on the main thread (every GPUI window
    // call runs there); `frame` returns an NSRect by value.
    unsafe {
        let screens: Option<Retained<AnyObject>> = msg_send![class, screens];
        let screens = screens.ok_or("no screens")?;
        let first: Option<Retained<AnyObject>> = msg_send![&*screens, firstObject];
        let first = first.ok_or("no primary screen")?;
        let frame: NSRect = msg_send![&*first, frame];
        Ok(frame.size.height)
    }
}

fn global_rect(
    frame: NSRect,
    primary_height: f64,
) -> videorc_app_core::desktop::window_frames::Rect {
    videorc_app_core::desktop::window_frames::Rect::new(
        frame.origin.x,
        primary_height - frame.origin.y - frame.size.height,
        frame.size.width,
        frame.size.height,
    )
}

/// GPUI 0.3.14 reports macOS display bounds relative to each screen. Remote
/// placement needs global coordinates; retain GPUI IDs/order and resolve
/// those IDs through NSScreen, in the same coordinate system as setWindowFrame.
pub fn remote_display(id: u64) -> Option<videorc_app_core::studio::remote_screens::RemoteDisplay> {
    use objc2::msg_send;
    use objc2::runtime::{AnyClass, AnyObject};
    let height = primary_screen_height().ok()?;
    unsafe {
        let class = AnyClass::get(c"NSScreen")?;
        let screens: Retained<AnyObject> = msg_send![class, screens];
        let count: usize = msg_send![&*screens, count];
        for index in 0..count {
            let screen: Retained<AnyObject> = msg_send![&*screens, objectAtIndex: index];
            let description: Retained<AnyObject> = msg_send![&*screen, deviceDescription];
            let number: Option<Retained<AnyObject>> =
                msg_send![&*description, objectForKey: &*NSString::from_str("NSScreenNumber")];
            let number = number?;
            let screen_id: u32 = msg_send![&*number, unsignedIntValue];
            if u64::from(screen_id) != id {
                continue;
            }
            let bounds: NSRect = msg_send![&*screen, frame];
            let work: NSRect = msg_send![&*screen, visibleFrame];
            let name: Option<Retained<NSString>> = msg_send![&*screen, localizedName];
            return Some(videorc_app_core::studio::remote_screens::RemoteDisplay {
                id: id.to_string(),
                name: name.map(|s| s.to_string()).unwrap_or_default(),
                bounds: global_rect(bounds, height),
                work_area: global_rect(work, height),
                primary: index == 0,
            });
        }
    }
    None
}

/// The work area (`visibleFrame`, without the menu bar and the Dock) of the
/// display the window is on (the main display while it has none: a window
/// that has not shown yet), in AppKit's bottom-left coordinates.
fn visible_frame(window: &NSWindow) -> Option<NSRect> {
    use objc2::msg_send;
    use objc2::runtime::{AnyClass, AnyObject};
    // SAFETY: AppKit calls on the main thread (every GPUI window call runs
    // there); `visibleFrame` returns an NSRect by value.
    unsafe {
        let screen: Option<Retained<AnyObject>> = msg_send![window, screen];
        let screen = match screen {
            Some(screen) => screen,
            None => {
                let class = AnyClass::get(c"NSScreen")?;
                let main: Option<Retained<AnyObject>> = msg_send![class, mainScreen];
                main?
            }
        };
        let frame: NSRect = msg_send![&*screen, visibleFrame];
        Some(frame)
    }
}

/// The window's `NSWindow`, from the content view GPUI hands out.
fn ns_window(window: &Window) -> OsResult<Retained<NSWindow>> {
    let handle = HasWindowHandle::window_handle(window)
        .map_err(|error| format!("no window handle: {error}"))?;
    let RawWindowHandle::AppKit(handle) = handle.as_raw() else {
        return Err("not an AppKit window".into());
    };
    // SAFETY: GPUI hands out its live content NSView, and this runs on the
    // main thread (every GPUI window call does).
    let view: &NSView = unsafe { handle.ns_view.cast::<NSView>().as_ref() };
    view.window()
        .ok_or_else(|| "the view has no NSWindow".into())
}

/// The standard About panel (`NSApp orderFrontStandardAboutPanel:`), what
/// Electron's `about` role shows: the bundle's name, version and credits.
pub fn show_about_panel() {
    // SAFETY: AppKit's shared application and a documented selector with a
    // nil sender, on the main thread (a menu action).
    unsafe {
        let app: *mut objc2::runtime::AnyObject =
            objc2::msg_send![objc2::class!(NSApplication), sharedApplication];
        let _: () = objc2::msg_send![
            app,
            orderFrontStandardAboutPanel: std::ptr::null_mut::<objc2::runtime::AnyObject>()
        ];
    }
}

/// `platform::activate_with_key_window`. AppKit's own words for
/// `activateWithOptions:` without `NSApplicationActivateAllWindows`: only the
/// main and key windows come forward. `2` is
/// `NSApplicationActivateIgnoringOtherApps`, as `front_app` passes it.
pub fn activate_with_key_window() {
    if objc2::MainThreadMarker::new().is_none() {
        return;
    }
    // SAFETY: a class method that answers this running application, and its
    // documented activation call; main thread.
    unsafe {
        let app: Option<objc2::rc::Retained<objc2::runtime::AnyObject>> =
            objc2::msg_send![objc2::class!(NSRunningApplication), currentApplication];
        if let Some(app) = app {
            let _: bool = objc2::msg_send![&*app, activateWithOptions: 2usize];
        }
    }
}

/// `platform::unminimized_on_screen`. A window held off screen (never shown
/// yet) is neither minimized nor visible, and is left alone.
pub fn unminimized_on_screen(window: &Window) -> bool {
    let Ok(ns) = ns_window(window) else {
        return false;
    };
    if ns.isMiniaturized() {
        ns.deminiaturize(None);
        return true;
    }
    ns.isVisible()
}

/// Takes the window off screen without closing it (`orderOut:`); GPUI's
/// `activate_window` (`makeKeyAndOrderFront:`) brings it back.
pub fn hide_window(window: &Window) {
    if let Ok(ns_window) = ns_window(window) {
        // SAFETY: a live NSWindow and a documented selector with a nil
        // sender, on the main thread.
        let _: () = unsafe {
            objc2::msg_send![
                &*ns_window,
                orderOut: std::ptr::null_mut::<objc2::runtime::AnyObject>()
            ]
        };
    }
}

/// Commits pending window changes now (`+[CATransaction flush]`), for a caller
/// about to block the main thread, whose run loop would otherwise do it.
pub fn flush_window_changes() {
    if let Some(class) = objc2::runtime::AnyClass::get(c"CATransaction") {
        // SAFETY: a documented class method with no arguments, on the main
        // thread.
        let _: () = unsafe { objc2::msg_send![class, flush] };
    }
}

/// Brings all Videorc windows in front of other applications' windows
/// (`-[NSApplication arrangeInFront:]`, Window -> Bring All to Front, P1507).
pub fn bring_all_to_front() {
    // SAFETY: AppKit's shared application and a documented selector with a
    // nil sender, on the main thread (a menu action).
    unsafe {
        let app: *mut objc2::runtime::AnyObject =
            objc2::msg_send![objc2::class!(NSApplication), sharedApplication];
        let _: () = objc2::msg_send![
            app,
            arrangeInFront: std::ptr::null_mut::<objc2::runtime::AnyObject>()
        ];
    }
}

/// Whether `window` is currently ordered on screen (`-[NSWindow isVisible]`).
pub fn is_window_visible(window: &Window) -> bool {
    ns_window(window)
        .map(|ns| unsafe { objc2::msg_send![&*ns, isVisible] })
        .unwrap_or(false)
}

/// Whether `window` is currently minimized in the Dock (`-[NSWindow isMiniaturized]`).
pub fn is_window_miniaturized(window: &Window) -> bool {
    ns_window(window)
        .map(|ns| unsafe { objc2::msg_send![&*ns, isMiniaturized] })
        .unwrap_or(false)
}

/// Returns the live macOS `NSWindow.sharingType` (`"none"`, `"read-only"`, or
/// `"read-write"`) for capture-protection verification (`P1547`, `P1548`).
#[cfg(debug_assertions)]
pub fn window_sharing_type(window: &Window) -> Option<&'static str> {
    let window = ns_window(window).ok()?;
    Some(match window.sharingType() {
        NSWindowSharingType::None => "none",
        NSWindowSharingType::ReadOnly => "read-only",
        _ => "read-write",
    })
}

pub struct MacOs;

impl Platform for MacOs {
    fn name(&self) -> &'static str {
        "macos"
    }

    /// `NSWindow.sharingType = .none`, what Electron's
    /// `setContentProtection(true)` sets. The window number is what the
    /// backend's ScreenCaptureKit filter excludes by id.
    fn set_hidden_from_capture(&self, window: &Window, hidden: bool) -> OsResult<Option<u64>> {
        let window = ns_window(window)?;
        window.setSharingType(if hidden {
            NSWindowSharingType::None
        } else {
            NSWindowSharingType::ReadOnly
        });
        if hidden && window.sharingType() != NSWindowSharingType::None {
            return Err("the window's sharing type did not stick".into());
        }
        Ok(Some(window.windowNumber() as u64))
    }

    fn capture_window_id(&self, window: &Window) -> Option<u32> {
        let number = ns_window(window).ok()?.windowNumber();
        u32::try_from(number).ok().filter(|number| *number > 0)
    }

    /// A normal window's level raised (panels hide when the app
    /// deactivates, so the app keeps normal windows).
    fn set_keep_on_top(&self, window: &Window, on_top: bool) -> OsResult<()> {
        ns_window(window)?.setLevel(if on_top { FLOATING_LEVEL } else { NORMAL_LEVEL });
        Ok(())
    }

    /// Pins the window's `NSAppearance` to `NSAppearanceNameDarkAqua` so its
    /// titlebar and chrome stay dark even when the app is in light theme
    /// (Electron's `set_window_appearance(..., "dark")` in
    /// `crates/videorc-native-preview-addon/src/lib.rs:516-542`).
    fn pin_window_dark_appearance(&self, window: &Window) -> OsResult<()> {
        let ns = ns_window(window)?;
        // SAFETY: `NSAppearanceNameDarkAqua` is an AppKit constant string.
        let name = unsafe { NSAppearanceNameDarkAqua };
        let dark = NSAppearance::appearanceNamed(name)
            .ok_or_else(|| "AppKit has no NSAppearanceNameDarkAqua".to_string())?;
        ns.setAppearance(Some(&dark));
        Ok(())
    }

    /// AppKit's frames are bottom-left on the primary display; Electron's
    /// (and the smokes') are top-left, so y flips against its height.
    fn set_window_frame(&self, window: &Window, frame: ScreenFrame) -> OsResult<()> {
        let ns = ns_window(window)?;
        let primary_height = primary_screen_height()?;
        let rect = NSRect::new(
            NSPoint::new(frame.x, primary_height - frame.y - frame.height),
            NSSize::new(frame.width, frame.height),
        );
        ns.setFrame_display(rect, true);
        ns.orderFrontRegardless();
        Ok(())
    }

    fn window_frame(
        &self,
        window: &Window,
    ) -> OsResult<videorc_app_core::desktop::window_frames::Rect> {
        Ok(global_rect(
            ns_window(window)?.frame(),
            primary_screen_height()?,
        ))
    }

    fn window_shown(&self, window: &Window) -> bool {
        ns_window(window).is_ok_and(|ns| ns.isVisible() && !ns.isMiniaturized())
    }

    fn show_window(&self, window: &Window, _focus: bool) -> OsResult<()> {
        let ns = ns_window(window)?;
        if ns.isMiniaturized() {
            ns.deminiaturize(None);
        }
        ns.orderFrontRegardless();
        Ok(())
    }

    fn return_screen_key_focus(&self, _window: &Window) {
        front_app::return_to_last_other();
    }

    /// `contentAspectRatio` and `contentMinSize`: AppKit keeps the user's
    /// drag-resizes at the ratio (GPUI's window delegate doesn't answer
    /// `windowWillResize:toSize:`, which would override it).
    fn lock_content_aspect(
        &self,
        window: &Window,
        aspect: (f64, f64),
        min: (f64, f64),
    ) -> OsResult<()> {
        let ns = ns_window(window)?;
        if aspect.0 > 0.0 && aspect.1 > 0.0 {
            ns.setContentAspectRatio(NSSize::new(aspect.0, aspect.1));
        }
        ns.setContentMinSize(NSSize::new(min.0, min.1));
        Ok(())
    }

    fn content_room(&self, window: &Window) -> OsResult<f64> {
        let ns = ns_window(window)?;
        let visible = visible_frame(&ns).ok_or("the window is on no display")?;
        let frame = ns.frame();
        let content = ns.contentRectForFrameRect(frame);
        Ok(visible.size.height - (frame.size.height - content.size.height))
    }

    fn content_resize(&self, window: &Window, size: (f64, f64)) -> OsResult<Box<dyn FnOnce()>> {
        let ns = ns_window(window)?;
        Ok(Box::new(move || {
            let frame = ns.frame();
            let content = ns.contentRectForFrameRect(frame);
            let mut next = ns
                .frameRectForContentRect(NSRect::new(content.origin, NSSize::new(size.0, size.1)));
            // AppKit's origin is the bottom-left corner: keep the top edge.
            next.origin.x = frame.origin.x;
            next.origin.y = frame.origin.y + frame.size.height - next.size.height;
            if let Some(visible) = visible_frame(&ns) {
                let right = visible.origin.x + visible.size.width;
                let top = visible.origin.y + visible.size.height;
                next.origin.x = next
                    .origin
                    .x
                    .min(right - next.size.width)
                    .max(visible.origin.x);
                next.origin.y = next
                    .origin
                    .y
                    .min(top - next.size.height)
                    .max(visible.origin.y);
            }
            ns.setFrame_display(next, true);
        }))
    }

    /// `performClose:`: what the close button does, `windowShouldClose:`
    /// (GPUI's `on_window_should_close`) first. It runs on the run loop's
    /// next pass, never now: the caller is inside a GPUI update, and AppKit
    /// calls `windowShouldClose:` synchronously, which would re-enter GPUI
    /// while it is borrowed (the close then never ran; L6's lifecycle run on
    /// bca6ce49b). A real click arrives the same way, from the run loop.
    fn perform_close(&self, window: &Window) -> OsResult<()> {
        let ns = ns_window(window)?;
        unsafe {
            let _: () = objc2::msg_send![
                &*ns,
                performSelector: objc2::sel!(performClose:),
                withObject: std::ptr::null::<objc2::runtime::AnyObject>(),
                afterDelay: 0.0f64
            ];
        }
        Ok(())
    }

    fn raise_window(&self, window: &Window, level: SmokeWindowLevel) -> OsResult<()> {
        let ns = ns_window(window)?;
        ns.setLevel(match level {
            SmokeWindowLevel::Floating => FLOATING_LEVEL,
            SmokeWindowLevel::ScreenSaver => SCREEN_SAVER_LEVEL,
        });
        ns.orderFrontRegardless();
        Ok(())
    }

    /// Electron's assertion type, which `pmset -g assertions` lists under
    /// the process with `reason` as its name.
    fn keep_display_awake(&self, reason: &str) -> OsResult<u32> {
        let kind = NSString::from_str(SLEEP_ASSERTION_TYPE);
        let name = NSString::from_str(reason);
        let mut id = 0u32;
        // SAFETY: NSString is toll-free bridged to CFStringRef; both live for
        // the call.
        let status = unsafe {
            IOPMAssertionCreateWithName(
                Retained::as_ptr(&kind).cast(),
                ASSERTION_LEVEL_ON,
                Retained::as_ptr(&name).cast(),
                &mut id,
            )
        };
        if status == 0 {
            Ok(id)
        } else {
            Err(format!("IOPMAssertionCreateWithName returned {status:#x}"))
        }
    }

    fn release_display(&self, blocker: u32) -> OsResult<()> {
        // SAFETY: the id came from IOPMAssertionCreateWithName.
        let status = unsafe { IOPMAssertionRelease(blocker) };
        if status == 0 {
            Ok(())
        } else {
            Err(format!("IOPMAssertionRelease returned {status:#x}"))
        }
    }

    fn bundle_id(&self) -> Option<String> {
        NSBundle::mainBundle()
            .bundleIdentifier()
            .map(|id| id.to_string())
    }

    /// `AVCaptureDevice.authorizationStatus` for the camera and the
    /// microphone; `CGPreflightScreenCaptureAccess` for the screen, which
    /// answers granted or not only, so the app's own note that it has asked
    /// tells a never-asked bundle (not determined: the request is made)
    /// from a refused one (denied).
    fn media_access(&self, permission: MediaAccessPermission) -> OsResult<MediaAccessStatus> {
        if permission == MediaAccessPermission::Screen {
            return Ok(screen_status_from_preflight(
                objc2_core_graphics::CGPreflightScreenCaptureAccess(),
                screen_asked_before(),
            ));
        }
        let media_type = media_type(permission)
            .ok_or_else(|| format!("AVFoundation has no media type for {}", permission.as_str()))?;
        // SAFETY: a class method with a valid media type.
        let status = unsafe { AVCaptureDevice::authorizationStatusForMediaType(media_type) };
        // Guards, not patterns: the status is an `NSInteger` newtype.
        Ok(match status {
            status if status == AVAuthorizationStatus::NotDetermined => {
                MediaAccessStatus::NotDetermined
            }
            status if status == AVAuthorizationStatus::Restricted => MediaAccessStatus::Restricted,
            status if status == AVAuthorizationStatus::Denied => MediaAccessStatus::Denied,
            status if status == AVAuthorizationStatus::Authorized => MediaAccessStatus::Granted,
            _ => MediaAccessStatus::Unknown,
        })
    }

    /// `+requestAccessForMediaType:completionHandler:`: macOS's prompt. The
    /// request is sent now; the future waits for the answer, which arrives
    /// on an AVFoundation queue.
    fn ask_media_access(&self, pane: MediaPane) -> PermissionFuture<'static, OsResult<bool>> {
        let Some(media_type) = media_type(pane.permission()) else {
            let error = format!("AVFoundation has no media type for {}", pane.as_str());
            return Box::pin(async move { Err(error) });
        };
        let (reply, answer) = tokio::sync::oneshot::channel();
        let reply = std::sync::Mutex::new(Some(reply));
        let handler = block2::RcBlock::new(move |granted: objc2::runtime::Bool| {
            if let Some(reply) = reply.lock().ok().and_then(|mut reply| reply.take()) {
                let _ = reply.send(granted.as_bool());
            }
        });
        // Sent by hand, as the Rust app does: the typed binding needs the
        // crate's `block2` feature, which the backend's build of it lacks.
        // AVFoundation copies the block, so ours can go when this returns.
        let handler: &block2::Block<dyn Fn(objc2::runtime::Bool)> = &handler;
        // SAFETY: the selector's documented signature, a valid media type
        // and a block taking one BOOL.
        let _: () = unsafe {
            objc2::msg_send![
                AVCaptureDevice::class(),
                requestAccessForMediaType: media_type,
                completionHandler: handler
            ]
        };
        Box::pin(async move {
            answer
                .await
                .map_err(|_| "macOS never answered the access request.".to_string())
        })
    }

    /// `CGRequestScreenCaptureAccess`: adds the app to Screen & System
    /// Audio Recording and shows macOS's prompt. Its answer is not the
    /// grant (that lands in System Settings); the core re-reads the status.
    fn request_screen_access(&self) -> OsResult<()> {
        // Remembered first: from now on "not granted" means the user said
        // no, not that nobody asked (`screen_status_from_preflight`).
        remember_screen_asked();
        let _ = objc2_core_graphics::CGRequestScreenCaptureAccess();
        Ok(())
    }

    /// `OSSystemExtensionRequest` ([`camera_extension`]): only a Developer
    /// ID signed bundle in /Applications succeeds; the core's controller
    /// reports a dev build unavailable before anything is submitted.
    fn camera_extension(&self) -> Option<Arc<dyn CameraExtensionBinding>> {
        Some(Arc::new(camera_extension::SystemExtensionBinding))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dark_aqua_appearance_resolves_for_preview_pin() {
        // SAFETY: `NSAppearanceNameDarkAqua` is an AppKit constant string.
        let name = unsafe { NSAppearanceNameDarkAqua };
        let dark = NSAppearance::appearanceNamed(name);
        assert!(
            dark.is_some(),
            "NSAppearanceNameDarkAqua should resolve on macOS"
        );
    }
}
