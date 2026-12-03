//! `videorc-preview`: the product's preview element (plan 220 S2.3a), grown
//! from the S0.2h spike crate `videorc-spike-layer`, whose presenter and
//! measurements it keeps unchanged.
//!
//! The texture route (S0.2c, S0.2f) binds a new `wgpu::Texture` to a UI
//! element every video frame, so the whole UI redraws 60 times a second. The
//! element here keeps the video out of the UI's redraw: a `CAMetalLayer`
//! added as a sublayer of the window's own `NSView` (through the raw window
//! handle), placed on the preview element's rect during the UI's layout pass,
//! and presented from its own thread. The UI framework draws nothing per
//! video frame; it only moves the layer when the element moves.
//!
//! The pieces:
//!
//! - [`LayerRect`]: a rect in the window's content, top-left points.
//! - [`bounds`]: the one `PreviewSurfaceBounds` (in `videorc-protocol`)
//!   built from the element's rect and the window's geometry.
//! - [`first_frame`]: the first-frame and presenting contracts, ported from
//!   Electron main's `native-preview-first-frame.ts`: pure decisions with
//!   their tests, on every platform.
//! - [`stats`]: the measurement types (per-frame timings, the resize
//!   tracker), with no platform code.
//! - [`playback`] (S3.7b, macOS): the Library's player on the same layer
//!   and presenter: a second feed over the backend's `playback.*` family
//!   (open, play, pause, seek, mute, close; `playback.frameReady` leased by
//!   id) and a [`playback::PlaybackElement`] the Library page places on its
//!   slot. No contracts' watchdog: a playback is not a live capture, and its
//!   status is the backend's.
//! - macOS only: [`VideoLayer`] (main thread: owns the sublayer, sets its
//!   frame inside a `CATransaction` with implicit actions disabled, reads
//!   back the frame Core Animation displays), [`Presenter`] (its own thread:
//!   imports each leased IOSurface through `videorc-gpu-import` with a
//!   three-entry cache like the addon's, draws it contain-fit into each
//!   layer's next drawable with one render pass, presents, waits for the
//!   GPU, reports timings), [`feed`] (the latest-wins frame lease loop over
//!   the backend's `preview.frameReady` lane, the surface lifecycle and the
//!   present reports), [`element`] (the two halves tied together with the
//!   contracts' watchdog and its status) and [`words`] (what a slot says
//!   for that status: the renderer's preview states, never a reason).
//!
//! - Linux only (plan 220 S4.2c): [`linux`], the presenter on P4-D2's
//!   route: the CPU ring's frames on a `wl_subsurface` over a `wl_shm` pool
//!   (Wayland) or an X11 child window over MIT-SHM, outside Slint's redraw,
//!   named for what it is and never a native GPU surface; the texture
//!   route is the fallback and the editor's.
//!
//! - Windows (plan 260 B1, route (d)): [`gpui_image`], the presenter that
//!   copies the CPU ring's frames into a one-frame mailbox GPUI paints from
//!   as an image in the docked and the floating Preview. No native surface
//!   and no GPUI patch: the backing is named `gpui-image`. The module is
//!   pure std and compiles (and is tested) everywhere. Windows' element
//!   feeds it; so does Linux's when the window system takes no child
//!   (plan 260 P143, `PreviewElement::attach_image`).

pub mod bounds;
pub mod chrome;
pub mod first_frame;
pub mod lifecycle;
pub mod stats;

pub mod cpu_frames;
#[cfg(not(target_os = "macos"))]
pub mod cpu_playback;
pub mod element;
pub mod feed;
pub mod gpui_image;
#[cfg(target_os = "linux")]
pub mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub mod playback;
pub mod words;
#[cfg(target_os = "macos")]
pub use macos::{
    ClockAnchor, ImportOutcome, LayerPresent, PresentReport, Presenter, PresenterClient, VideoLayer,
};

/// The presenter the CPU ring's reader hands frames to: on Linux the child
/// surface, or GPUI's image where the window system took no child (plan 260
/// P143); GPUI's image everywhere else (Windows' route; macOS builds it only
/// for the tests, its feed leases IOSurfaces instead).
#[cfg(target_os = "linux")]
#[derive(Clone)]
pub enum CpuPresenterClient {
    /// The presenter's child surface (S2.3c).
    Child(linux::PresenterClient),
    /// GPUI's image, as on Windows (route (d)).
    Image(gpui_image::PresenterClient),
}
#[cfg(not(target_os = "linux"))]
pub type CpuPresenterClient = gpui_image::PresenterClient;

#[cfg(target_os = "linux")]
impl CpuPresenterClient {
    /// The surface status's name for what shows the frames.
    pub fn protocol_backing(&self) -> videorc_protocol::PreviewSurfaceBacking {
        match self {
            Self::Child(client) => client.backing().protocol(),
            Self::Image(client) => client.backing().protocol(),
        }
    }
}

/// A layer rect in the window's content coordinates: top-left origin, points
/// (logical pixels), the way every UI framework reports an element's rect.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct LayerRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl LayerRect {
    pub const fn new(x: f64, y: f64, width: f64, height: f64) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    /// True when both dimensions are finite and strictly positive.
    pub fn is_non_empty(&self) -> bool {
        self.width.is_finite() && self.height.is_finite() && self.width > 0.0 && self.height > 0.0
    }

    /// Two rects agree within `tolerance` points on every edge.
    pub fn approx_eq(&self, other: &LayerRect, tolerance: f64) -> bool {
        (self.x - other.x).abs() <= tolerance
            && (self.y - other.y).abs() <= tolerance
            && (self.width - other.width).abs() <= tolerance
            && (self.height - other.height).abs() <= tolerance
    }

    /// Snaps the rect to the device pixel grid at `scale` (2 on a Retina
    /// display), so the layer's edges land on whole pixels.
    pub fn snapped(&self, scale: f64) -> LayerRect {
        let scale = if scale.is_finite() && scale > 0.0 {
            scale
        } else {
            1.0
        };
        let snap = |value: f64| (value * scale).round() / scale;
        let x0 = snap(self.x);
        let y0 = snap(self.y);
        let x1 = snap(self.x + self.width);
        let y1 = snap(self.y + self.height);
        LayerRect {
            x: x0,
            y: y0,
            width: (x1 - x0).max(0.0),
            height: (y1 - y0).max(0.0),
        }
    }

    /// The largest rect of `aspect` (width / height) that fits in `self`,
    /// centred: the docked preview's placeholder gives the layer exactly the
    /// video's rect, so the letterbox is the UI's background, not the layer's.
    pub fn contain(&self, aspect: f64) -> LayerRect {
        if !(aspect.is_finite() && aspect > 0.0) || self.width <= 0.0 || self.height <= 0.0 {
            return *self;
        }
        let (width, height) = if self.width / self.height > aspect {
            (self.height * aspect, self.height)
        } else {
            (self.width, self.width / aspect)
        };
        LayerRect {
            x: self.x + (self.width - width) / 2.0,
            y: self.y + (self.height - height) / 2.0,
            width,
            height,
        }
    }
}

/// Mapping transition for a native child surface (Linux Wayland
/// `wl_subsurface` or X11 child window).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SurfaceMappingAction {
    /// No change to mapped/unmapped state.
    None,
    /// Unmap the child surface (Wayland: attach `None` + clear viewport
    /// destination + commit; X11: `unmap_window`).
    Unmap,
    /// Map or restore placement on the child surface (Wayland: apply position
    /// and viewport destination ready for the next buffer; X11: `map_window`
    /// and composite).
    Map,
}

/// Pure hide/unmap -> show/remap state machine shared by the Linux Wayland
/// subsurface and X11 child-window presenters.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct ChildSurfaceMapping {
    hidden: bool,
    rect: Option<LayerRect>,
    mapped: bool,
}

impl ChildSurfaceMapping {
    pub fn is_hidden(&self) -> bool {
        self.hidden
    }

    pub fn is_mapped(&self) -> bool {
        self.mapped
    }

    /// True when the child surface is allowed to present frames.
    pub fn can_present(&self) -> bool {
        !self.hidden && self.rect.is_some_and(|rect| rect.is_non_empty())
    }

    /// Updates host visibility. Transitions to hidden always return `Unmap` so
    /// the display server is guaranteed to unmap the child surface; transitions
    /// to shown return `Map` when a non-empty rect is already known.
    pub fn set_hidden(&mut self, hidden: bool) -> SurfaceMappingAction {
        if self.hidden == hidden {
            return SurfaceMappingAction::None;
        }
        self.hidden = hidden;
        if hidden {
            self.mapped = false;
            SurfaceMappingAction::Unmap
        } else if self.rect.is_some_and(|rect| rect.is_non_empty()) {
            self.mapped = true;
            SurfaceMappingAction::Map
        } else {
            SurfaceMappingAction::None
        }
    }

    /// Updates the child rect. A zero-sized or non-finite rect unmaps the
    /// child; a non-empty rect maps it only when not hidden.
    pub fn set_rect(&mut self, rect: LayerRect) -> SurfaceMappingAction {
        self.rect = Some(rect);
        if !rect.is_non_empty() {
            let was_mapped = self.mapped;
            self.mapped = false;
            return if was_mapped || !self.hidden {
                SurfaceMappingAction::Unmap
            } else {
                SurfaceMappingAction::None
            };
        }
        if self.hidden {
            self.mapped = false;
            return SurfaceMappingAction::None;
        }
        if !self.mapped {
            self.mapped = true;
            SurfaceMappingAction::Map
        } else {
            SurfaceMappingAction::None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn child_surface_mapping_unmaps_on_hide_and_zero_rect_and_remaps_on_show() {
        let mut state = ChildSurfaceMapping::default();
        assert!(!state.is_mapped());
        assert!(!state.can_present());

        // First non-empty placement while visible maps the child.
        assert_eq!(
            state.set_rect(LayerRect::new(240.0, 56.0, 800.0, 450.0)),
            SurfaceMappingAction::Map
        );
        assert!(state.is_mapped());
        assert!(state.can_present());

        // Resizing while already mapped needs no remap transition.
        assert_eq!(
            state.set_rect(LayerRect::new(240.0, 56.0, 960.0, 540.0)),
            SurfaceMappingAction::None
        );
        assert!(state.is_mapped());

        // Hiding unmaps the child and stops presentation.
        assert_eq!(state.set_hidden(true), SurfaceMappingAction::Unmap);
        assert!(state.is_hidden());
        assert!(!state.is_mapped());
        assert!(!state.can_present());
        // Redundant hide is a no-op.
        assert_eq!(state.set_hidden(true), SurfaceMappingAction::None);

        // Placement updates while hidden never map the child.
        assert_eq!(
            state.set_rect(LayerRect::new(100.0, 40.0, 640.0, 360.0)),
            SurfaceMappingAction::None
        );
        assert!(!state.is_mapped());
        assert!(!state.can_present());

        // Showing again remaps using the stored non-empty placement.
        assert_eq!(state.set_hidden(false), SurfaceMappingAction::Map);
        assert!(!state.is_hidden());
        assert!(state.is_mapped());
        assert!(state.can_present());

        // Zero-sized rect unmaps and blocks presentation until non-empty again.
        assert_eq!(
            state.set_rect(LayerRect::new(0.0, 0.0, 0.0, 0.0)),
            SurfaceMappingAction::Unmap
        );
        assert!(!state.is_mapped());
        assert!(!state.can_present());

        // Showing when placement is zero-sized stays unmapped.
        assert_eq!(state.set_hidden(true), SurfaceMappingAction::Unmap);
        assert_eq!(state.set_hidden(false), SurfaceMappingAction::None);
        assert!(!state.is_mapped());
        assert!(!state.can_present());

        // Non-empty placement restores mapping.
        assert_eq!(
            state.set_rect(LayerRect::new(240.0, 56.0, 800.0, 450.0)),
            SurfaceMappingAction::Map
        );
        assert!(state.is_mapped());
        assert!(state.can_present());
    }

    #[test]
    fn contain_fits_the_aspect_and_centres() {
        let outer = LayerRect::new(240.0, 0.0, 1040.0, 800.0);
        let fitted = outer.contain(16.0 / 9.0);
        assert!((fitted.width - 1040.0).abs() < 1e-9);
        assert!((fitted.height - 585.0).abs() < 1e-9);
        assert!((fitted.x - 240.0).abs() < 1e-9);
        assert!((fitted.y - 107.5).abs() < 1e-9);
        let tall = LayerRect::new(0.0, 0.0, 400.0, 800.0).contain(2.0);
        assert!((tall.width - 400.0).abs() < 1e-9);
        assert!((tall.height - 200.0).abs() < 1e-9);
        assert!((tall.y - 300.0).abs() < 1e-9);
    }

    #[test]
    fn snapping_lands_on_half_points_at_2x() {
        let rect = LayerRect::new(240.3, 107.26, 1040.1, 584.9).snapped(2.0);
        assert_eq!(rect, LayerRect::new(240.5, 107.5, 1040.0, 584.5));
        assert_eq!(
            LayerRect::new(1.0, 1.0, 1.0, 1.0).snapped(f64::NAN),
            LayerRect::new(1.0, 1.0, 1.0, 1.0)
        );
    }

    #[test]
    fn approx_eq_uses_the_tolerance_on_every_edge() {
        let a = LayerRect::new(0.0, 0.0, 10.0, 10.0);
        assert!(a.approx_eq(&LayerRect::new(0.2, 0.0, 10.0, 9.8), 0.25));
        assert!(!a.approx_eq(&LayerRect::new(0.0, 0.0, 10.0, 9.0), 0.25));
    }
}
