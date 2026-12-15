//! The macOS presenter (plan 263 R2): a native `NSPanel` the controller
//! owns, built like the legacy preview overlay
//! (`crates/videorc-backend/src/native_preview_host.rs`), not a GPUI window.
//! GPUI builds every macOS window Titled, orders it front and frames it
//! before the app's view exists, and keeps a Metal swapchain per window;
//! the light needs none of that.
//!
//! - **Panel:** `Borderless | NonactivatingPanel`, deferred, created hidden
//!   with every setting applied before its first `orderFrontRegardless`.
//!   Level 101 (`NSPopUpMenuWindowLevel`, above the menu bar and the Dock),
//!   on every Space and beside full-screen apps, out of the window cycle.
//!   Clear, shadowless, no AppKit animation, click-through, never key or
//!   main, and it stays while Videorc is in the back.
//! - **Draw:** a layer-hosting content view; inside it one container layer
//!   (the fade and the arming clear) with an axial `CAGradientLayer` per lit
//!   edge and a radial one per rounded inside corner. Core Animation
//!   composites it: no app redraw, no Metal, no per-frame work.
//! - **Screens:** `NSScreen.screens`, each by its display uuid
//!   (`CGDisplayCreateUUIDFromDisplayID`), with `CGDisplayIsBuiltin`; the
//!   first is the main display (the menu bar's). `NSApplication
//!   DidChangeScreenParametersNotification` reads them again
//!   ([`ScreenObserver`]): GPUI's display events miss a rearrangement.
//!
//! The panel's coordinates are AppKit's (bottom-left origin); the core's
//! geometry is top-left, so each rect flips against the screen's height.

use std::cell::RefCell;
use std::ffi::c_void;
use std::ptr::NonNull;
use std::rc::Rc;

use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, ProtocolObject};
use objc2::{MainThreadMarker, MainThreadOnly, msg_send};
use objc2_app_kit::{
    NSApplicationDidChangeScreenParametersNotification, NSBackingStoreType, NSColor, NSPanel,
    NSView, NSWindowAnimationBehavior, NSWindowCollectionBehavior, NSWindowSharingType,
    NSWindowStyleMask,
};
use objc2_core_foundation::CFType;
use objc2_core_graphics::CGColor;
use objc2_foundation::{
    NSArray, NSNotification, NSNotificationCenter, NSNumber, NSObjectProtocol, NSOperationQueue,
    NSPoint, NSRect, NSSize, NSString,
};
use objc2_quartz_core::{
    CAGradientLayer, CALayer, CATransaction, kCAGradientLayerAxial, kCAGradientLayerRadial,
};
use serde_json::{Value, json};
use videorc_app_core::ring_light::geometry::FADE_START;
use videorc_app_core::ring_light::{DisplayId, Edge, FADE, Look, ScreenInfo, band_layout};
use videorc_app_core::ring_light::{Edges, recede};

use super::Presenter;

/// `NSPopUpMenuWindowLevel`: above the menu bar (24) and the Dock (20).
pub const LEVEL: isize = 101;

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    /// ColorSync's (through ApplicationServices): a `CFUUIDRef` at +1, or
    /// null for a display that is gone.
    fn CGDisplayCreateUUIDFromDisplayID(display: u32) -> *const c_void;
    /// CoreGraphics': `boolean_t`.
    fn CGDisplayIsBuiltin(display: u32) -> u32;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFUUIDCreateString(allocator: *const c_void, uuid: *const c_void) -> *const c_void;
    fn CFRelease(object: *const c_void);
}

/// The display's uuid as text, stable across launches and rearrangements.
fn display_uuid(display: u32) -> Option<String> {
    // SAFETY: CoreGraphics and CoreFoundation calls with their documented
    // ownership: the uuid and its string are created at +1 and released
    // here; a CFStringRef is toll-free bridged to NSString.
    unsafe {
        let uuid = CGDisplayCreateUUIDFromDisplayID(display);
        if uuid.is_null() {
            return None;
        }
        let text = CFUUIDCreateString(std::ptr::null(), uuid);
        CFRelease(uuid);
        if text.is_null() {
            return None;
        }
        let string = (*text.cast::<NSString>()).to_string();
        CFRelease(text);
        Some(string)
    }
}

/// One connected screen with its AppKit frame.
#[derive(Debug, Clone)]
struct MacScreen {
    info: ScreenInfo,
    frame: NSRect,
    /// Its `CGDirectDisplayID`, as Videorc's screen capture names it.
    display: u32,
}

/// `NSScreen.screens`, the first one the main display.
fn read_screens() -> Vec<MacScreen> {
    let Some(class) = AnyClass::get(c"NSScreen") else {
        return Vec::new();
    };
    let key = NSString::from_str("NSScreenNumber");
    // SAFETY: AppKit class and instance methods on the main thread (every
    // caller is a GPUI foreground callback); `frame` returns an NSRect and
    // `backingScaleFactor` a CGFloat by value.
    unsafe {
        let screens: Option<Retained<AnyObject>> = msg_send![class, screens];
        let Some(screens) = screens else {
            return Vec::new();
        };
        let count: usize = msg_send![&*screens, count];
        (0..count)
            .filter_map(|index| {
                let screen: Retained<AnyObject> = msg_send![&*screens, objectAtIndex: index];
                let frame: NSRect = msg_send![&*screen, frame];
                let scale: f64 = msg_send![&*screen, backingScaleFactor];
                let description: Retained<AnyObject> = msg_send![&*screen, deviceDescription];
                let number: Option<Retained<AnyObject>> =
                    msg_send![&*description, objectForKey: &*key];
                let number = number?;
                let display: u32 = msg_send![&*number, unsignedIntValue];
                let name: Option<Retained<NSString>> = msg_send![&*screen, localizedName];
                let id = display_uuid(display).unwrap_or_else(|| format!("display-{display}"));
                Some(MacScreen {
                    info: ScreenInfo {
                        id: DisplayId::new(id),
                        name: name.map(|name| name.to_string()).unwrap_or_default(),
                        builtin: CGDisplayIsBuiltin(display) != 0,
                        main: index == 0,
                        size: (frame.size.width, frame.size.height),
                        scale: if scale > 0.0 { scale } else { 1.0 },
                    },
                    frame,
                    display,
                })
            })
            .collect()
    }
}

/// `NSApplicationDidChangeScreenParametersNotification` on the main queue,
/// for the app's life.
pub struct ScreenObserver {
    token: Retained<ProtocolObject<dyn NSObjectProtocol>>,
}

impl ScreenObserver {
    /// `on_change` runs on the main thread for each notification.
    pub fn start(on_change: impl Fn() + 'static) -> Option<Self> {
        let block = block2::RcBlock::new(move |_: NonNull<NSNotification>| on_change());
        // SAFETY: the notification's name is AppKit's constant string; the
        // block runs on the main queue, where it was made.
        let token = unsafe {
            NSNotificationCenter::defaultCenter().addObserverForName_object_queue_usingBlock(
                Some(NSApplicationDidChangeScreenParametersNotification),
                None,
                Some(&NSOperationQueue::mainQueue()),
                &block,
            )
        };
        Some(Self { token })
    }
}

impl Drop for ScreenObserver {
    fn drop(&mut self) {
        // SAFETY: the token this center handed out.
        unsafe {
            let token: &ProtocolObject<dyn NSObjectProtocol> = &self.token;
            NSNotificationCenter::defaultCenter().removeObserver(<ProtocolObject<
                dyn NSObjectProtocol,
            > as AsRef<AnyObject>>::as_ref(
                token
            ));
        }
    }
}

/// The panel and its layers.
struct Panel {
    window: Retained<NSPanel>,
    /// Holds the fade: 0 while arming, hidden or invisible, 1 while lit.
    light: Retained<CALayer>,
    bands: Vec<Retained<CAGradientLayer>>,
    /// What the bands were built for: the screen's size, scale and look.
    built: Option<((f64, f64), f64, Look)>,
    /// The screen it is framed on.
    screen: Option<(DisplayId, NSRect)>,
    /// A fade out is running; `finish_hide` takes the panel away.
    fading: bool,
    /// Plan 263 R7: where the light recedes around the pointer.
    recede: Rc<RefCell<Recede>>,
    /// The mouse-moved monitors (global and local), only while lit.
    monitors: Vec<Retained<AnyObject>>,
}

impl Drop for Panel {
    /// However the panel goes (hidden, the presenter dropped, quit): its
    /// pointer monitors are removed and the window is closed, never leaked.
    fn drop(&mut self) {
        self.follow_pointer(false);
        self.window.orderOut(None);
        self.window.close();
    }
}

/// Plan 263 R7: a radial mask on the light layer, clear at the pointer and
/// whole again at [`recede::SOFT_RADIUS`] points, set only while the
/// pointer is within reach of a lit edge.
struct Recede {
    light: Retained<CALayer>,
    mask: Retained<CAGradientLayer>,
    /// The screen's AppKit frame, its band and lit edges.
    frame: NSRect,
    band: f64,
    edges: Edges,
    masked: bool,
    /// The mask's colours (clear, clear, solid, solid), made once.
    colours: Retained<NSArray>,
}

/// `NSEventMaskMouseMoved | LeftMouseDragged | RightMouseDragged`.
const POINTER_EVENTS: u64 = (1 << 5) | (1 << 6) | (1 << 7);

impl Recede {
    fn new(light: Retained<CALayer>) -> Self {
        let mask = CAGradientLayer::new();
        // SAFETY: AppKit's constant gradient type string.
        mask.setType(unsafe { kCAGradientLayerRadial });
        let clear = CGColor::new_srgb(0.0, 0.0, 0.0, 0.0);
        let solid = CGColor::new_srgb(0.0, 0.0, 0.0, 1.0);
        let colours = colours(&[&*clear, &*clear, &*solid, &*solid]);
        Self {
            colours,
            light,
            mask,
            frame: NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(0.0, 0.0)),
            band: 0.0,
            edges: Edges::ALL,
            masked: false,
        }
    }

    /// The pointer moved: recede around it near a lit edge, whole elsewhere.
    fn update(&mut self) {
        // SAFETY: a class method on the main thread (the monitors run there)
        // returning an NSPoint in global bottom-left coordinates.
        let location: NSPoint = unsafe { msg_send![objc2::class!(NSEvent), mouseLocation] };
        let (w, h) = (self.frame.size.width, self.frame.size.height);
        let pointer = (
            location.x - self.frame.origin.x,
            h - (location.y - self.frame.origin.y),
        );
        let at = recede::recede_at((w, h), self.band, self.edges, Some(pointer));
        CATransaction::begin();
        CATransaction::setDisableActions(true);
        match at {
            Some((x, y)) if w > 0.0 && h > 0.0 => {
                let reach = (w * w + h * h).sqrt();
                let (ux, uy) = (x / w, 1.0 - y / h);
                self.mask
                    .setFrame(NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(w, h)));
                self.mask.setStartPoint(NSPoint::new(ux, uy));
                self.mask
                    .setEndPoint(NSPoint::new(ux + reach / w, uy + reach / h));
                // SAFETY: an array of CGColors, as `colors` documents.
                unsafe { self.mask.setColors(Some(&self.colours)) };
                self.mask.setLocations(Some(&stops(&[
                    0.0,
                    recede::CLEAR_RADIUS / reach,
                    recede::SOFT_RADIUS / reach,
                    1.0,
                ])));
                if !self.masked {
                    // SAFETY: a mask layer this light owns and keeps alive.
                    unsafe { self.light.setMask(Some(&self.mask)) };
                    self.masked = true;
                }
            }
            _ => {
                if self.masked {
                    // SAFETY: clears the mask this light set.
                    unsafe { self.light.setMask(None) };
                    self.masked = false;
                }
            }
        }
        CATransaction::commit();
    }

    fn clear(&mut self) {
        if self.masked {
            CATransaction::begin();
            CATransaction::setDisableActions(true);
            // SAFETY: clears the mask this light set.
            unsafe { self.light.setMask(None) };
            CATransaction::commit();
            self.masked = false;
        }
    }
}

fn rect_json(rect: NSRect) -> Value {
    json!({
        "x": rect.origin.x,
        "y": rect.origin.y,
        "width": rect.size.width,
        "height": rect.size.height,
    })
}

fn srgb(look: &Look, alpha: f32) -> objc2_core_foundation::CFRetained<CGColor> {
    CGColor::new_srgb(
        f64::from(look.rgb[0]),
        f64::from(look.rgb[1]),
        f64::from(look.rgb[2]),
        f64::from(alpha),
    )
}

/// An `NSArray` of two or more colours, as `CAGradientLayer.colors` takes.
fn colours(list: &[&CGColor]) -> Retained<NSArray> {
    let objects: Vec<&AnyObject> = list
        .iter()
        .map(|colour| {
            let cf: &CFType = colour;
            <CFType as AsRef<AnyObject>>::as_ref(cf)
        })
        .collect();
    NSArray::from_slice(&objects)
}

fn stops(list: &[f64]) -> Retained<NSArray<NSNumber>> {
    let numbers: Vec<Retained<NSNumber>> =
        list.iter().map(|value| NSNumber::new_f64(*value)).collect();
    NSArray::from_retained_slice(&numbers)
}

impl Panel {
    fn build(mtm: MainThreadMarker, frame: NSRect) -> Self {
        let window = NSPanel::initWithContentRect_styleMask_backing_defer(
            NSPanel::alloc(mtm),
            frame,
            NSWindowStyleMask::Borderless | NSWindowStyleMask::NonactivatingPanel,
            NSBackingStoreType::Buffered,
            true,
        );
        // SAFETY: the panel is owned by this `Retained` and closed by it.
        unsafe { window.setReleasedWhenClosed(false) };
        window.setOpaque(false);
        window.setBackgroundColor(Some(&NSColor::clearColor()));
        window.setHasShadow(false);
        window.setAnimationBehavior(NSWindowAnimationBehavior::None);
        window.setIgnoresMouseEvents(true);
        // Panels hide when their app deactivates by default.
        window.setHidesOnDeactivate(false);
        window.setLevel(LEVEL);
        window.setCollectionBehavior(
            NSWindowCollectionBehavior::CanJoinAllSpaces
                | NSWindowCollectionBehavior::FullScreenAuxiliary
                | NSWindowCollectionBehavior::Stationary
                | NSWindowCollectionBehavior::IgnoresCycle,
        );
        // Helps legacy CoreGraphics capturers only; Videorc's own capture
        // leaves the panel out by its window number (slice R3).
        window.setSharingType(NSWindowSharingType::None);
        // Never 0: a fully transparent window may drop out of
        // ScreenCaptureKit's on-screen list, and arming needs it listed.
        window.setAlphaValue(1.0);

        let view = NSView::initWithFrame(
            NSView::alloc(mtm),
            NSRect::new(NSPoint::new(0.0, 0.0), frame.size),
        );
        // A layer-hosting view: the layer first, then `wantsLayer`.
        let root = CALayer::new();
        view.setLayer(Some(&root));
        view.setWantsLayer(true);
        let light = CALayer::new();
        let light_for_recede = light.clone();
        CATransaction::begin();
        CATransaction::setDisableActions(true);
        light.setOpacity(0.0);
        light.setFrame(NSRect::new(NSPoint::new(0.0, 0.0), frame.size));
        root.addSublayer(&light);
        CATransaction::commit();
        window.setContentView(Some(&view));
        Self {
            window,
            light,
            bands: Vec::new(),
            built: None,
            screen: None,
            fading: false,
            recede: Rc::new(RefCell::new(Recede::new(light_for_recede))),
            monitors: Vec::new(),
        }
    }

    /// The bands for a screen of `size` points at `scale`, in `look`.
    fn rebuild(&mut self, size: (f64, f64), scale: f64, look: &Look) {
        if self.built == Some((size, scale, *look)) {
            return;
        }
        CATransaction::begin();
        CATransaction::setDisableActions(true);
        for band in self.bands.drain(..) {
            band.removeFromSuperlayer();
        }
        self.light.setFrame(NSRect::new(
            NSPoint::new(0.0, 0.0),
            NSSize::new(size.0, size.1),
        ));
        let solid = srgb(look, look.brightness);
        let clear = srgb(look, 0.0);
        let height = size.1;
        let layout = band_layout(size, scale, look.width, look.edges);
        let flip = |y: f64, h: f64| height - y - h;
        for strip in &layout.edges {
            let rect = strip.rect;
            let band = CAGradientLayer::new();
            band.setFrame(NSRect::new(
                NSPoint::new(rect.x, flip(rect.y, rect.height)),
                NSSize::new(rect.width, rect.height),
            ));
            band.setContentsScale(scale);
            // SAFETY: AppKit's constant gradient type strings.
            band.setType(unsafe { kCAGradientLayerAxial });
            // Unit space is bottom-left: full colour on the screen-edge side.
            let (start, end) = match strip.edge {
                Edge::Top => ((0.5, 1.0), (0.5, 0.0)),
                Edge::Bottom => ((0.5, 0.0), (0.5, 1.0)),
                Edge::Left => ((0.0, 0.5), (1.0, 0.5)),
                Edge::Right => ((1.0, 0.5), (0.0, 0.5)),
            };
            band.setStartPoint(NSPoint::new(start.0, start.1));
            band.setEndPoint(NSPoint::new(end.0, end.1));
            // SAFETY: an array of CGColors, as `colors` documents.
            unsafe { band.setColors(Some(&colours(&[&*solid, &*solid, &*clear]))) };
            band.setLocations(Some(&stops(&[0.0, FADE_START, 1.0])));
            self.light.addSublayer(&band);
            self.bands.push(band);
        }
        for piece in &layout.corners {
            let rect = piece.rect;
            let band = CAGradientLayer::new();
            band.setFrame(NSRect::new(
                NSPoint::new(rect.x, flip(rect.y, rect.height)),
                NSSize::new(rect.width, rect.height),
            ));
            band.setContentsScale(scale);
            // SAFETY: as above.
            band.setType(unsafe { kCAGradientLayerRadial });
            // The arc's centre in the piece's bottom-left unit space, and a
            // radius reaching the piece's far corner, so every pixel is
            // inside the gradient.
            let center_x = (piece.center.0 - rect.x) / rect.width;
            let center_y = 1.0 - (piece.center.1 - rect.y) / rect.height;
            let reach = (rect.width * rect.width + rect.height * rect.height).sqrt();
            band.setStartPoint(NSPoint::new(center_x, center_y));
            band.setEndPoint(NSPoint::new(
                center_x + reach / rect.width,
                center_y + reach / rect.height,
            ));
            // SAFETY: as above.
            unsafe { band.setColors(Some(&colours(&[&*clear, &*clear, &*solid, &*solid]))) };
            band.setLocations(Some(&stops(&[
                0.0,
                piece.clear_radius / reach,
                piece.solid_radius / reach,
                1.0,
            ])));
            self.light.addSublayer(&band);
            self.bands.push(band);
        }
        CATransaction::commit();
        {
            let mut recede = self.recede.borrow_mut();
            recede.band = layout.band;
            recede.edges = look.edges;
        }
        self.built = Some((size, scale, *look));
    }

    /// The mouse-moved monitors while lit, none otherwise (plan 263 R7).
    fn follow_pointer(&mut self, lit: bool) {
        if lit == !self.monitors.is_empty() {
            return;
        }
        if !lit {
            for monitor in self.monitors.drain(..) {
                // SAFETY: a monitor NSEvent handed out, removed once.
                let _: () = unsafe { msg_send![objc2::class!(NSEvent), removeMonitor: &*monitor] };
            }
            self.recede.borrow_mut().clear();
            return;
        }
        let global = self.recede.clone();
        let global_block = block2::RcBlock::new(move |_: NonNull<AnyObject>| {
            if let Ok(mut recede) = global.try_borrow_mut() {
                recede.update();
            }
        });
        let local = self.recede.clone();
        let local_block =
            block2::RcBlock::new(move |event: NonNull<AnyObject>| -> *mut AnyObject {
                if let Ok(mut recede) = local.try_borrow_mut() {
                    recede.update();
                }
                event.as_ptr()
            });
        // SAFETY: NSEvent's monitor class methods on the main thread, with
        // blocks of the documented shapes; mouse events need no
        // accessibility grant.
        unsafe {
            let global: Option<Retained<AnyObject>> = msg_send![
                objc2::class!(NSEvent),
                addGlobalMonitorForEventsMatchingMask: POINTER_EVENTS,
                handler: &*global_block
            ];
            let local: Option<Retained<AnyObject>> = msg_send![
                objc2::class!(NSEvent),
                addLocalMonitorForEventsMatchingMask: POINTER_EVENTS,
                handler: &*local_block
            ];
            self.monitors.extend(global);
            self.monitors.extend(local);
        }
        self.recede.borrow_mut().update();
    }

    fn set_lit(&self, lit: bool) {
        let target = if lit { 1.0 } else { 0.0 };
        if self.light.opacity() == target {
            return;
        }
        CATransaction::begin();
        CATransaction::setAnimationDuration(FADE.as_secs_f64());
        self.light.setOpacity(target);
        CATransaction::commit();
    }
}

pub struct MacPresenter {
    screens: Vec<MacScreen>,
    panel: Option<Panel>,
    capturable: bool,
}

impl MacPresenter {
    pub fn new() -> Self {
        Self {
            screens: Vec::new(),
            panel: None,
            capturable: false,
        }
    }
}

impl Presenter for MacPresenter {
    fn unavailable_reason(&self) -> Option<String> {
        None
    }

    fn refresh_screens(&mut self) {
        self.screens = read_screens();
    }

    fn screens(&self) -> Vec<ScreenInfo> {
        self.screens
            .iter()
            .map(|screen| screen.info.clone())
            .collect()
    }

    fn show(&mut self, display: &DisplayId, look: &Look, lit: bool) -> Result<(), String> {
        let screen = self
            .screens
            .iter()
            .find(|screen| &screen.info.id == display)
            .cloned()
            .ok_or_else(|| format!("The screen {display} is not connected."))?;
        let mtm = MainThreadMarker::new().ok_or("The ring light runs on the main thread.")?;
        let panel = self
            .panel
            .get_or_insert_with(|| Panel::build(mtm, screen.frame));
        panel.fading = false;
        let framed = panel
            .screen
            .as_ref()
            .map(|(id, frame)| (id.clone(), *frame));
        if framed != Some((display.clone(), screen.frame)) {
            // Borderless: AppKit doesn't keep it below the menu bar.
            panel.window.setFrame_display(screen.frame, true);
            panel.screen = Some((display.clone(), screen.frame));
        }
        panel.rebuild(screen.info.size, screen.info.scale, look);
        panel.window.setSharingType(if self.capturable {
            NSWindowSharingType::ReadOnly
        } else {
            NSWindowSharingType::None
        });
        if !panel.window.isVisible() {
            panel.window.orderFrontRegardless();
        }
        panel.recede.borrow_mut().frame = screen.frame;
        panel.set_lit(lit);
        panel.follow_pointer(lit);
        if lit {
            // Moved to another screen while lit: recede where the pointer
            // is now, against the new frame.
            panel.recede.borrow_mut().update();
        }
        Ok(())
    }

    fn fade_out(&mut self) {
        if let Some(panel) = &mut self.panel {
            panel.fading = true;
            panel.set_lit(false);
            panel.follow_pointer(false);
        }
    }

    fn finish_hide(&mut self) {
        if self.panel.as_ref().is_some_and(|panel| panel.fading) {
            // `Drop for Panel` removes its monitors and closes it.
            self.panel = None;
        }
    }

    fn has_panel(&self) -> bool {
        self.panel.is_some()
    }

    fn window_number(&self) -> Option<u32> {
        let number = self.panel.as_ref()?.window.windowNumber();
        u32::try_from(number).ok().filter(|number| *number > 0)
    }

    fn read_back(&self) -> Value {
        let Some(panel) = &self.panel else {
            return Value::Null;
        };
        let window = &panel.window;
        let mask = window.styleMask();
        let behaviour = window.collectionBehavior();
        let screen_frame = panel.screen.as_ref().map(|(_, frame)| rect_json(*frame));
        json!({
            "level": window.level(),
            "styleMask": mask.bits(),
            "borderless": (mask & !NSWindowStyleMask::NonactivatingPanel).bits() == 0,
            "nonactivatingPanel": mask.contains(NSWindowStyleMask::NonactivatingPanel),
            "ignoresMouseEvents": window.ignoresMouseEvents(),
            "hasShadow": window.hasShadow(),
            "hidesOnDeactivate": window.hidesOnDeactivate(),
            "collectionBehavior": {
                "canJoinAllSpaces": behaviour.contains(NSWindowCollectionBehavior::CanJoinAllSpaces),
                "fullScreenAuxiliary": behaviour.contains(NSWindowCollectionBehavior::FullScreenAuxiliary),
                "stationary": behaviour.contains(NSWindowCollectionBehavior::Stationary),
                "ignoresCycle": behaviour.contains(NSWindowCollectionBehavior::IgnoresCycle),
            },
            "frame": rect_json(window.frame()),
            "screenFrame": screen_frame,
            "screen": panel.screen.as_ref().map(|(id, _)| id.as_str()),
            "alpha": window.alphaValue(),
            "lightOpacity": panel.light.opacity(),
            "bands": panel.bands.len(),
            "receding": panel.recede.borrow().masked,
            "pointerMonitors": panel.monitors.len(),
            "windowNumber": window.windowNumber(),
            "visible": window.isVisible(),
            "isKey": window.isKeyWindow(),
            "canBecomeKey": window.canBecomeKeyWindow(),
            "sharingType": match window.sharingType() {
                NSWindowSharingType::None => "none",
                NSWindowSharingType::ReadOnly => "read-only",
                _ => "read-write",
            },
        })
    }

    fn capture_source_id(&self, display: &DisplayId) -> Option<String> {
        self.screens
            .iter()
            .find(|screen| &screen.info.id == display)
            .map(|screen| format!("screen:screencapturekit:{}", screen.display))
    }

    fn set_capturable(&mut self, capturable: bool) {
        self.capturable = capturable;
        if let Some(panel) = &self.panel {
            panel.window.setSharingType(if capturable {
                NSWindowSharingType::ReadOnly
            } else {
                NSWindowSharingType::None
            });
        }
    }
}
