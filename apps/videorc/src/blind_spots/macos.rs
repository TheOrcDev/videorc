//! The macOS outline (plan 283): the ring light's kind of panel
//! (`ring_light/macos.rs`), as small as what the camera covers.
//!
//! - **Panel:** `Borderless | NonactivatingPanel`, level 101, on every Space
//!   and beside full-screen apps, click-through, never key or main, no shadow
//!   and no AppKit animation. Every setting is applied before it first shows.
//! - **Out of Videorc's capture:** by its window number, in the capture's
//!   filter (`HideFromStream::register_native`). It is ordered front with its
//!   lines clear and lights up only when the core says so.
//! - **Draw:** four `CAShapeLayer`s (dark and light, for the dashes and for
//!   the corner marks) in one layer whose opacity is lit or clear.
//!   Core Animation holds them: nothing redraws while nothing changes.

use objc2::rc::Retained;
use objc2::{MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSBackingStoreType, NSColor, NSPanel, NSScreen, NSView, NSWindowAnimationBehavior,
    NSWindowCollectionBehavior, NSWindowSharingType, NSWindowStyleMask,
};
use objc2_core_foundation::CFRetained;
use objc2_core_graphics::{CGColor, CGMutablePath};
use objc2_foundation::{NSPoint, NSRect, NSSize};
use objc2_quartz_core::{CALayer, CAShapeLayer, CATransaction, kCALineCapButt, kCALineJoinMiter};
use serde_json::{Value, json};
use videorc_app_core::blind_spots::model::WindowView;
use videorc_app_core::blind_spots::outline::{
    self, DASH_WIDTH, Lines, MARK_WIDTH, Outline, Point, appkit_rect,
};
use videorc_app_core::blind_spots::raster::{DARK_ALPHA, LIGHT_ALPHA};
use videorc_app_core::blind_spots::{BlindSpot, BlindSpotRect};

use super::{Presenter, Style};
use crate::ring_light::macos::LEVEL;

/// Where a panel with nothing to outline waits, clear, in AppKit's own
/// coordinates. Big enough that macOS surely lists it: a window that is on
/// screen but not in the capture's list would hold the picture.
const WAITING: BlindSpotRect = BlindSpotRect {
    x: 0.0,
    y: 0.0,
    width: 64.0,
    height: 64.0,
};

struct Panel {
    window: Retained<NSPanel>,
    /// Holds every line; its opacity is lit or clear.
    lines: Retained<CALayer>,
    shapes: Vec<Retained<CAShapeLayer>>,
    drawn: Option<(Vec<BlindSpot>, Style, f64, NSRect)>,
}

impl Drop for Panel {
    /// However it goes (switched off, the app quitting), never left behind.
    fn drop(&mut self) {
        self.window.orderOut(None);
        self.window.close();
    }
}

/// The height AppKit's bottom-left coordinates are measured from: the first
/// screen's, the one with the menu bar.
fn primary_height(mtm: MainThreadMarker) -> Option<f64> {
    NSScreen::screens(mtm)
        .firstObject()
        .map(|screen| screen.frame().size.height)
}

impl Panel {
    fn build(mtm: MainThreadMarker, frame: NSRect, readable: bool) -> Self {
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
        // Helps against older capture methods only; Videorc's own capture
        // leaves the panel out by its number.
        window.setSharingType(if readable {
            NSWindowSharingType::ReadOnly
        } else {
            NSWindowSharingType::None
        });
        // Never 0: a fully transparent window may drop out of
        // ScreenCaptureKit's list, and the filter needs it listed.
        window.setAlphaValue(1.0);

        let view = NSView::initWithFrame(
            NSView::alloc(mtm),
            NSRect::new(NSPoint::new(0.0, 0.0), frame.size),
        );
        // A layer-hosting view: the layer first, then `wantsLayer`.
        let root = CALayer::new();
        view.setLayer(Some(&root));
        view.setWantsLayer(true);
        let lines = CALayer::new();
        CATransaction::begin();
        CATransaction::setDisableActions(true);
        lines.setOpacity(0.0);
        root.addSublayer(&lines);
        CATransaction::commit();
        window.setContentView(Some(&view));
        Self {
            window,
            lines,
            shapes: Vec::new(),
            drawn: None,
        }
    }

    /// The lines for `spots`, inside a panel at `frame`.
    fn draw(&mut self, spots: &[BlindSpot], style: Style, frame: NSRect, height: f64) {
        let scale = self.window.backingScaleFactor().max(1.0);
        let wanted = (spots.to_vec(), style, scale, frame);
        if self.drawn.as_ref() == Some(&wanted) {
            return;
        }
        for shape in self.shapes.drain(..) {
            shape.removeFromSuperlayer();
        }
        self.lines
            .setFrame(NSRect::new(NSPoint::new(0.0, 0.0), frame.size));
        // From the desktop's top-left points to this panel's own.
        let place = |(x, y): Point| NSPoint::new(x - frame.origin.x, height - y - frame.origin.y);
        match style {
            Style::Outline => {
                let outlines: Vec<_> = spots
                    .iter()
                    .map(|spot| outline::outline(spot, 1.0))
                    .collect();
                // Dark first: light lies over it where they meet.
                for (level, alpha, of) in [
                    (
                        0.0,
                        DARK_ALPHA,
                        (|outline| &outline.dark) as fn(&Outline) -> &Lines,
                    ),
                    (1.0, LIGHT_ALPHA, |outline| &outline.light),
                ] {
                    let colour = CGColor::new_srgb(level, level, level, alpha);
                    let lines = || outlines.iter().map(of);
                    let dashes = lines().flat_map(|lines| &lines.dashes);
                    let marks = lines().flat_map(|lines| &lines.marks);
                    self.stroke(dashes, place, DASH_WIDTH, &colour, scale);
                    self.stroke(marks, place, MARK_WIDTH, &colour, scale);
                }
            }
            Style::Marker([red, green, blue]) => {
                let colour = CGColor::new_srgb(red, green, blue, 1.0);
                for spot in spots {
                    let rect = ns_rect(appkit_rect(spot.covered, height));
                    let block = CALayer::new();
                    block.setFrame(NSRect::new(
                        NSPoint::new(
                            rect.origin.x - frame.origin.x,
                            rect.origin.y - frame.origin.y,
                        ),
                        rect.size,
                    ));
                    block.setBackgroundColor(Some(&colour));
                    // Kept as a shape only for its removal.
                    let holder = CAShapeLayer::new();
                    holder.addSublayer(&block);
                    self.lines.addSublayer(&holder);
                    self.shapes.push(holder);
                }
            }
        }
        self.drawn = Some(wanted);
    }

    fn stroke<'a>(
        &mut self,
        runs: impl Iterator<Item = &'a Vec<Point>>,
        place: impl Fn(Point) -> NSPoint,
        width: f64,
        colour: &CFRetained<CGColor>,
        scale: f64,
    ) {
        let path = CGMutablePath::new();
        for run in runs {
            for (index, point) in run.iter().enumerate() {
                let at = place(*point);
                // SAFETY: a path made here, no transform, finite numbers.
                unsafe {
                    if index == 0 {
                        CGMutablePath::move_to_point(Some(&path), std::ptr::null(), at.x, at.y);
                    } else {
                        CGMutablePath::add_line_to_point(Some(&path), std::ptr::null(), at.x, at.y);
                    }
                }
            }
        }
        let shape = CAShapeLayer::new();
        shape.setContentsScale(scale);
        shape.setPath(Some(&path));
        shape.setFillColor(None);
        shape.setStrokeColor(Some(colour));
        shape.setLineWidth(width);
        // SAFETY: QuartzCore's constant cap and join names.
        unsafe {
            shape.setLineCap(kCALineCapButt);
            shape.setLineJoin(kCALineJoinMiter);
        }
        self.lines.addSublayer(&shape);
        self.shapes.push(shape);
    }
}

fn ns_rect(rect: BlindSpotRect) -> NSRect {
    NSRect::new(
        NSPoint::new(rect.x, rect.y),
        NSSize::new(rect.width, rect.height),
    )
}

pub struct MacPresenter {
    panel: Option<Panel>,
    /// Debug smokes: a sharing type other captures can read, so that only
    /// Videorc's filter can keep the panel out.
    readable: bool,
}

impl MacPresenter {
    pub fn new(readable: bool) -> Self {
        Self {
            panel: None,
            readable,
        }
    }

    fn clear(&self) {
        if let Some(panel) = &self.panel {
            CATransaction::begin();
            CATransaction::setDisableActions(true);
            panel.lines.setOpacity(0.0);
            CATransaction::commit();
            // Out to the window server now, not at the end of this turn: a
            // session's own grab of the screen may be waiting for it.
            CATransaction::flush();
        }
    }
}

impl Presenter for MacPresenter {
    fn show(&mut self, spots: &[BlindSpot], style: Style, lit: bool) -> Result<(), String> {
        let mtm = MainThreadMarker::new().ok_or("Blind spots draws on the main thread.")?;
        let height = primary_height(mtm).ok_or("There is no screen.")?;
        let Some(bounds) = outline::bounds(spots) else {
            // Nothing is covered: the panel stays up where it was, clear, or
            // comes up in the main screen's corner, so that it is in the
            // capture's filter before a recording starts.
            self.clear();
            if self.panel.is_none() {
                let panel = Panel::build(mtm, ns_rect(WAITING), self.readable);
                panel.window.orderFrontRegardless();
                self.panel = Some(panel);
            }
            return Ok(());
        };
        let frame = ns_rect(appkit_rect(bounds, height));
        let readable = self.readable;
        let panel = self
            .panel
            .get_or_insert_with(|| Panel::build(mtm, frame, readable));
        CATransaction::begin();
        CATransaction::setDisableActions(true);
        if !lit {
            // Dark first, whatever follows.
            panel.lines.setOpacity(0.0);
        }
        if panel.window.frame() != frame {
            // Borderless: AppKit doesn't keep it below the menu bar.
            panel.window.setFrame_display(frame, true);
        }
        panel.draw(spots, style, frame, height);
        if lit {
            panel.lines.setOpacity(1.0);
        }
        CATransaction::commit();
        if !panel.window.isVisible() {
            panel.window.orderFrontRegardless();
        }
        Ok(())
    }

    fn close(&mut self) {
        self.panel = None;
    }

    fn window(&self) -> WindowView {
        WindowView {
            number: self
                .panel
                .as_ref()
                .and_then(|panel| u32::try_from(panel.window.windowNumber()).ok())
                .filter(|number| *number > 0),
            hidden_by_system: false,
        }
    }

    fn read_back(&self) -> Value {
        let Some(panel) = &self.panel else {
            return Value::Null;
        };
        let window = &panel.window;
        let mask = window.styleMask();
        let behaviour = window.collectionBehavior();
        let frame = window.frame();
        json!({
            "windowNumber": window.windowNumber(),
            "visible": window.isVisible(),
            "opacity": panel.lines.opacity(),
            "alpha": window.alphaValue(),
            "level": window.level(),
            "nonactivatingPanel": mask.contains(NSWindowStyleMask::NonactivatingPanel),
            "ignoresMouseEvents": window.ignoresMouseEvents(),
            "hidesOnDeactivate": window.hidesOnDeactivate(),
            "hasShadow": window.hasShadow(),
            "isKey": window.isKeyWindow(),
            "canBecomeKey": window.canBecomeKeyWindow(),
            "canJoinAllSpaces": behaviour.contains(NSWindowCollectionBehavior::CanJoinAllSpaces),
            "fullScreenAuxiliary":
                behaviour.contains(NSWindowCollectionBehavior::FullScreenAuxiliary),
            "sharingType": match window.sharingType() {
                NSWindowSharingType::None => "none",
                NSWindowSharingType::ReadOnly => "read-only",
                _ => "read-write",
            },
            "frame": {
                "x": frame.origin.x,
                "y": frame.origin.y,
                "width": frame.size.width,
                "height": frame.size.height,
            },
        })
    }
}
