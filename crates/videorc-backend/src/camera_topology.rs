//! Plan 279 Slice M4: USB camera topology reading and bandwidth planning.
//!
//! Reads which local cameras share a USB host controller and speed side on
//! Linux (sysfs), macOS (IOKit `IOUSBHostDevice`), and Windows (CfgMgr32
//! `DEVPKEY_Device_LocationPaths` + USB hub `EX`/`EX_V2` IOCTLs) behind one
//! pure planner.
//!
//! Design boundaries (settled with `G13dw` and `G2a7l` before M4 integration):
//! - Topology is read once on device arrival/enumeration and cached in
//!   [`TopologyCache`] off the camera open path; a cache miss returns
//!   [`CameraBusTopology::Unknown`] immediately without blocking.
//! - Budgets are bucketed by `(controller_id, UsbSide)` (USB 1, USB 2, USB 3,
//!   Unknown), using the slowest link speed along the hub path.
//! - A lone camera in its bucket is never capped or refused (protects a USB 3
//!   capture card whose speed could not be read).
//! - Already-running cameras keep their committed reservations (Plan 279 Rule 1).
//! - The MJPEG rate table below is **provisional** until calibrated against real
//!   cameras with `pnpm probe:multi-camera` (M2a).
//! - M4 handles pre-open planning and bounded start-failure step-down (at most
//!   two retries on the failing camera only). There is no runtime step-down for
//!   1080p cameras in M4.
// Standalone slice: wired into the camera pool once M2b merges.
#![allow(dead_code)]

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};

use videorc_protocol::cameras::{PoolCameraMode, PoolCameraReason};

use crate::camera_capture::camera_capture_box;

// ---------------------------------------------------------------------------
// Core topology & bucket model
// ---------------------------------------------------------------------------

/// Which electrical bus side a USB camera runs on.
///
/// A single xHCI controller serves separate USB 2 (480 Mbit/s) and USB 3
/// (5+ Gbit/s) sides; cameras on different sides do not share periodic
/// bandwidth, while 5G and 10G devices behind the same USB 3 hub do.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum UsbSide {
    /// USB 1.x Low (1.5 Mbit/s) or Full (12 Mbit/s).
    Usb1,
    /// USB 2.0 High Speed (480 Mbit/s).
    Usb2,
    /// USB 3.x SuperSpeed / SuperSpeed+ (>= 5,000 Mbit/s).
    Usb3,
    /// Speed could not be confirmed (e.g. Windows hub EX_V2 refused).
    Unknown,
}

impl UsbSide {
    /// Matches M2a's `scripts/lib/multi-camera-probe.mjs` `speedClass` strings.
    pub fn probe_speed_class(self) -> &'static str {
        match self {
            Self::Usb1 | Self::Usb2 => "usb2",
            Self::Usb3 => "usb3",
            Self::Unknown => "unknown",
        }
    }
}

/// Bus placement of one camera, as read from the OS or its device metadata.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CameraBusTopology {
    Usb {
        /// Stable identifier for the host controller (e.g. Linux
        /// `0000:00:14.0/usb1`, macOS `xhci-14`, Windows
        /// `PCIROOT(0)#PCI(1400)#USBROOT(0)`).
        controller_id: String,
        side: UsbSide,
        /// Slowest known link speed in Mbit/s along the path to the root hub.
        link_speed_mbps: Option<u32>,
        /// Human-readable port path when known (e.g. `1-2.1`, `USB(2)#USB(1)`).
        port_path: Option<String>,
        /// Linux root hub name (`usb1`, `usb2`), matching M2a's probe schema.
        root_hub: Option<String>,
    },
    /// Built-in CSI/AppleCamera/T2, PCIe capture card, Continuity Camera,
    /// SRT Camera, or fixture camera: consumes no USB bandwidth budget.
    NonUsb,
    /// Topology could not be read.
    Unknown,
}

/// One shared periodic bandwidth bucket.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct UsbBucketKey {
    pub controller_id: String,
    pub side: UsbSide,
}

impl UsbBucketKey {
    pub const UNKNOWN_CONTROLLER: &'static str = "unknown";

    pub fn unknown() -> Self {
        Self {
            controller_id: Self::UNKNOWN_CONTROLLER.to_string(),
            side: UsbSide::Unknown,
        }
    }

    pub fn is_unknown(&self) -> bool {
        self.controller_id == Self::UNKNOWN_CONTROLLER || self.side == UsbSide::Unknown
    }
}

/// Wire-aligned `cameras[].usb` record matching M2a's
/// `scripts/lib/multi-camera-probe.mjs` schema (`null` when [`CameraBusTopology::NonUsb`]).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProbeUsbInfo {
    pub controller: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub root_hub: Option<String>,
    pub speed_mbps: Option<u32>,
    pub speed_class: &'static str,
}

impl CameraBusTopology {
    /// Converts this topology to M2a's probe schema (`None` for non-USB devices).
    pub fn to_probe_usb_info(&self) -> Option<ProbeUsbInfo> {
        match self {
            Self::NonUsb => None,
            Self::Unknown => Some(ProbeUsbInfo {
                controller: UsbBucketKey::UNKNOWN_CONTROLLER.to_string(),
                root_hub: None,
                speed_mbps: None,
                speed_class: UsbSide::Unknown.probe_speed_class(),
            }),
            Self::Usb {
                controller_id,
                side,
                link_speed_mbps,
                root_hub,
                ..
            } => Some(ProbeUsbInfo {
                controller: controller_id.clone(),
                root_hub: root_hub.clone(),
                speed_mbps: *link_speed_mbps,
                speed_class: side.probe_speed_class(),
            }),
        }
    }

    /// Bucket key for shared-bus accounting, or `None` for non-USB devices.
    ///
    /// A known controller with `UsbSide::Unknown` joins that controller's USB 2
    /// bucket when shared (cautious), while fully unknown topology joins the
    /// synthetic `("unknown", Unknown)` bucket.
    pub fn bucket_key(&self) -> Option<UsbBucketKey> {
        match self {
            Self::NonUsb => None,
            Self::Unknown => Some(UsbBucketKey::unknown()),
            Self::Usb {
                controller_id,
                side,
                ..
            } => {
                let effective_side = match side {
                    UsbSide::Unknown => UsbSide::Usb2,
                    other => *other,
                };
                Some(UsbBucketKey {
                    controller_id: controller_id.clone(),
                    side: effective_side,
                })
            }
        }
    }

    /// Periodic bandwidth budget (Mbit/s) for this camera's bucket.
    ///
    /// Provisional defaults until calibrated with real multi-camera probe runs:
    /// - USB 1.x: 8 Mbit/s
    /// - USB 2.0 / Unknown: 280 Mbit/s (~58% of 480 Mbit/s; note a single UVC
    ///   isochronous endpoint caps at 3 x 1024 B/microframe ~= 197 Mbit/s and
    ///   total periodic traffic at 6,000 B/microframe = 80%)
    /// - USB 3.x (5 Gbit/s or unknown SuperSpeed): 2,800 Mbit/s
    /// - USB 3.x (>= 10 Gbit/s across every hop on the path): 5,600 Mbit/s
    pub fn bucket_budget_mbps(&self) -> Option<f64> {
        match self {
            Self::NonUsb => None,
            Self::Unknown => Some(USB2_BUCKET_BUDGET_MBPS),
            Self::Usb {
                side,
                link_speed_mbps,
                ..
            } => Some(match side {
                UsbSide::Usb1 => USB1_BUCKET_BUDGET_MBPS,
                UsbSide::Usb2 | UsbSide::Unknown => USB2_BUCKET_BUDGET_MBPS,
                UsbSide::Usb3 => {
                    if link_speed_mbps.is_some_and(|mbps| mbps >= 10_000) {
                        USB3_10G_BUCKET_BUDGET_MBPS
                    } else {
                        USB3_5G_BUCKET_BUDGET_MBPS
                    }
                }
            }),
        }
    }

    pub fn is_known_usb(&self) -> bool {
        matches!(
            self,
            Self::Usb {
                side: UsbSide::Usb1 | UsbSide::Usb2 | UsbSide::Usb3,
                ..
            }
        )
    }
}

pub const USB1_BUCKET_BUDGET_MBPS: f64 = 8.0;
pub const USB2_BUCKET_BUDGET_MBPS: f64 = 280.0;
pub const USB3_5G_BUCKET_BUDGET_MBPS: f64 = 2_800.0;
pub const USB3_10G_BUCKET_BUDGET_MBPS: f64 = 5_600.0;

/// Returns `true` for app-managed non-USB camera ids (debug fixture cameras,
/// SRT Camera) so every OS treats them as [`CameraBusTopology::NonUsb`].
pub fn is_non_usb_virtual_camera_id(camera_id: &str) -> bool {
    crate::camera_fixture::is_fixture_unique_id(camera_id)
        || crate::srt_camera::is_srt_camera_id(camera_id)
}

/// Bandwidth reserved by a configured-but-not-yet-open plugged-in peer
/// (smallest MJPEG mode) so camera 1 leaves room for peers without prematurely
/// capping two 1080p30 USB 2 cameras when a third is configured (G13dw v2 #4).
pub const CONFIGURED_PEER_RESERVE_MBPS: f64 = 25.0;

/// Maximum number of reactive step-down retries on a bus-full start failure.
pub const MAX_BUS_FULL_STEP_DOWNS: usize = 2;

/// Small raw fallback (`640x360@30` YUYV ~= 116 Mbit/s) allowed to replace the
/// second MJPEG step-down when firmware over-reserves `dwMaxPayloadTransferSize`
/// for every MJPEG size (G13dw v2 review).
const RAW_FALLBACK_MAX_LONG_SIDE: u32 = 640;
const RAW_FALLBACK_MAX_SHORT_SIDE: u32 = 480;

/// Minimum useful camera mode size for bandwidth planning and step-downs
/// (G13dw M4b blocker C): avoid opening or stepping down to tiny 160x90 /
/// 432x240 modes (which sit at the same 15 Mbit/s floor anyway) unless the
/// camera advertises no mode at or above this floor.
const MIN_USEFUL_LONG_SIDE: u32 = 640;
const MIN_USEFUL_SHORT_SIDE: u32 = 360;

// ---------------------------------------------------------------------------
// Mode rate model (PROVISIONAL until M2a real-camera probe calibration)
// ---------------------------------------------------------------------------

/// Wire / media pixel format carried by a camera mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CameraPixelFormat {
    Mjpeg,
    Nv12,
    Yuv420p,
    Yuyv,
    Rgb24,
    Bgra,
    /// macOS AVFoundation `420v` (`kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange`).
    /// Webcams on macOS commonly expose MJPEG-backed USB 2 modes as `420v`, so
    /// on `Usb2` and `Unknown` buckets this is rated from the MJPEG table rather
    /// than as 12 bpp uncompressed NV12 (G13dw #4, v2 #3).
    MacOs420v,
    Other,
}

impl CameraPixelFormat {
    /// Returns `true` for formats Videorc's capture pipelines actually decode
    /// (`Mjpeg`, `MacOs420v`, and uncompressed YUV/RGB). Excludes `Other`
    /// (H.264, infrared, depth) so the planner never plans them as MJPEG
    /// (G13dw M4b blocker 1).
    pub fn is_supported_for_planning(self) -> bool {
        !matches!(self, Self::Other)
    }

    pub fn is_raw_for_side(self, side: UsbSide) -> bool {
        match self {
            Self::Mjpeg => false,
            Self::MacOs420v => !matches!(side, UsbSide::Usb2 | UsbSide::Unknown),
            Self::Nv12 | Self::Yuv420p | Self::Yuyv | Self::Rgb24 | Self::Bgra => true,
            Self::Other => false,
        }
    }

    pub fn from_fourcc(code: &[u8; 4]) -> Self {
        match code {
            b"MJPG" | b"JPEG" | b"jpeg" | b"dmb1" => Self::Mjpeg,
            b"420v" | b"420f" => Self::MacOs420v,
            b"NV12" => Self::Nv12,
            b"YU12" | b"I420" => Self::Yuv420p,
            b"YUYV" | b"YUY2" | b"UYVY" | b"yuvs" | b"2vuy" => Self::Yuyv,
            b"RGB3" | b"BGR3" => Self::Rgb24,
            b"BGRA" | b"ARGB" => Self::Bgra,
            _ => Self::Other,
        }
    }
}

/// One advertised camera capture mode evaluated by the bandwidth planner.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct CameraModeSpec {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub format: CameraPixelFormat,
}

impl CameraModeSpec {
    pub fn pixels(self) -> u64 {
        u64::from(self.width) * u64::from(self.height)
    }

    pub fn long_side(self) -> u32 {
        self.width.max(self.height)
    }

    pub fn short_side(self) -> u32 {
        self.width.min(self.height)
    }
}

impl From<CameraModeSpec> for PoolCameraMode {
    fn from(mode: CameraModeSpec) -> Self {
        Self {
            width: mode.width,
            height: mode.height,
            fps: mode.fps,
        }
    }
}

/// Provisional MJPEG rate brackets `(pixels * fps, mbps)` calibrated to leave
/// margin over bright-scene webcam streams. Re-calibrated from M2a's real-camera
/// `pnpm probe:multi-camera` runs before shipping M4.
const PROVISIONAL_MJPEG_RATE_TABLE: &[(u64, f64)] = &[
    // 640x360@30 (6.9M px/s) and 640x480@30 (9.2M px/s)
    (640 * 480 * 30, 25.0),
    // 960x540@30 (15.5M px/s)
    (960 * 540 * 30, 35.0),
    // 1280x720@30 (27.6M px/s)
    (1280 * 720 * 30, 55.0),
    // 1280x720@60 (55.3M px/s)
    (1280 * 720 * 60, 100.0),
    // 1920x1080@30 (62.2M px/s)
    (1920 * 1080 * 30, 110.0),
    // 2560x1440@30 (110.6M px/s)
    (2560 * 1440 * 30, 140.0),
    // 1920x1080@60 (124.4M px/s)
    (1920 * 1080 * 60, 180.0),
    // 3840x2160@30 (248.8M px/s)
    (3840 * 2160 * 30, 190.0),
    // 3840x2160@60 (497.7M px/s)
    (3840 * 2160 * 60, 320.0),
];

const MJPEG_MIN_ESTIMATE_MBPS: f64 = 15.0;
const RAW_UVC_FRAMING_FACTOR: f64 = 1.05;

/// Estimated wire bitrate in Mbit/s for `mode` on `side`.
pub fn estimate_mode_bandwidth_mbps(mode: CameraModeSpec, side: UsbSide) -> f64 {
    let pixel_rate = mode.pixels().saturating_mul(u64::from(mode.fps.max(1)));
    let raw_bpp: Option<f64> = match mode.format {
        CameraPixelFormat::Mjpeg | CameraPixelFormat::Other => None,
        CameraPixelFormat::MacOs420v => {
            if matches!(side, UsbSide::Usb2 | UsbSide::Unknown) {
                None
            } else {
                Some(12.0)
            }
        }
        CameraPixelFormat::Nv12 | CameraPixelFormat::Yuv420p => Some(12.0),
        CameraPixelFormat::Yuyv => Some(16.0),
        CameraPixelFormat::Rgb24 => Some(24.0),
        CameraPixelFormat::Bgra => Some(32.0),
    };
    if let Some(bpp) = raw_bpp {
        return (pixel_rate as f64) * bpp * RAW_UVC_FRAMING_FACTOR / 1_000_000.0;
    }
    estimate_mjpeg_bandwidth_mbps(pixel_rate)
}

#[cfg(test)]
thread_local! {
    static TEST_MJPEG_RATE_SCALES: std::cell::RefCell<Vec<(u64, f64)>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

#[cfg(test)]
pub(crate) fn set_test_mjpeg_rate_scales(scales: Vec<(u64, f64)>) {
    TEST_MJPEG_RATE_SCALES.with(|cell| *cell.borrow_mut() = scales);
}

#[cfg(test)]
fn test_mjpeg_rate_scale(pixel_rate: u64) -> f64 {
    TEST_MJPEG_RATE_SCALES.with(|cell| {
        cell.borrow()
            .iter()
            .find(|(limit, _)| pixel_rate <= *limit)
            .map_or(1.0, |(_, factor)| *factor)
    })
}

fn estimate_mjpeg_bandwidth_mbps(pixel_rate: u64) -> f64 {
    let base = if pixel_rate == 0 {
        MJPEG_MIN_ESTIMATE_MBPS
    } else {
        let first = PROVISIONAL_MJPEG_RATE_TABLE[0];
        if pixel_rate <= first.0 {
            let scaled = first.1 * (pixel_rate as f64 / first.0 as f64);
            scaled.max(MJPEG_MIN_ESTIMATE_MBPS)
        } else {
            let mut interpolated = None;
            for window in PROVISIONAL_MJPEG_RATE_TABLE.windows(2) {
                let (lo_rate, lo_mbps) = window[0];
                let (hi_rate, hi_mbps) = window[1];
                if pixel_rate <= hi_rate {
                    let t = (pixel_rate - lo_rate) as f64 / (hi_rate - lo_rate).max(1) as f64;
                    interpolated = Some(lo_mbps + t * (hi_mbps - lo_mbps));
                    break;
                }
            }
            interpolated.unwrap_or_else(|| {
                let last = *PROVISIONAL_MJPEG_RATE_TABLE.last().unwrap();
                last.1 * (pixel_rate as f64 / last.0 as f64)
            })
        }
    };
    #[cfg(test)]
    {
        base * test_mjpeg_rate_scale(pixel_rate)
    }
    #[cfg(not(test))]
    {
        base
    }
}

// ---------------------------------------------------------------------------
// Planner & reservations (pure + single-lock bucket table)
// ---------------------------------------------------------------------------

/// An open or configured plugged-in peer in the same USB bucket.
#[derive(Debug, Clone, PartialEq)]
pub struct BucketPeer {
    pub camera_id: String,
    /// `Some(mbps)` when the peer is already open and holding a committed
    /// reservation; `None` when configured (Ready/main) and plugged in, not yet
    /// open.
    pub reserved_mbps: Option<f64>,
    /// Unconstrained full-canvas mode bitrate estimate for short-bucket checks.
    pub full_mode_mbps: f64,
}

/// Inputs to [`plan_camera_modes`].
#[derive(Debug, Clone)]
pub struct CameraPlanRequest {
    pub camera_id: String,
    pub topology: CameraBusTopology,
    /// Full session canvas (e.g. `(1920, 1080)`).
    pub canvas: (u32, u32),
    /// Largest box this camera fills across configured scenes (e.g. PiP inset).
    /// Used only when the bucket is short, and fixed at open (G13dw #8).
    pub scene_box: Option<(u32, u32)>,
    /// Crop fraction (`<= 1.0`, M11 crop angle headroom). A `0.5` crop doubles
    /// the required box before capping at `camera_capture_box`.
    pub crop_fraction: f32,
    pub target_fps: u32,
    pub available_modes: Vec<CameraModeSpec>,
    /// Other plugged-in cameras in the same bucket (open or configured).
    pub bucket_peers: Vec<BucketPeer>,
}

/// Result of planning one camera open.
#[derive(Debug, Clone, PartialEq)]
pub enum PlannedCameraMode {
    /// Lone camera or non-USB camera: keep today's unconstrained mode pick and
    /// existing start ladder unchanged (G13dw #3).
    Unconstrained {
        preferred: Option<CameraModeSpec>,
        estimated_mbps: f64,
    },
    /// Shared USB bucket: every start rung comes from this list (primary mode
    /// followed by up to [`MAX_BUS_FULL_STEP_DOWNS`] step-down rungs), replacing
    /// unplanned fallback rungs inside the start budget (G13dw #5).
    Planned {
        rungs: Vec<CameraModeSpec>,
        estimated_mbps: f64,
        /// The unconstrained mode the camera would use alone (for `full_mode`).
        full_mode: Option<CameraModeSpec>,
        reason: Option<PoolCameraReason>,
    },
}

/// Pure bandwidth planner for one camera open (Plan 279 M4).
///
/// Per G16il / G13dw / G2a7l (#3437 5-point rule, until W148 real-camera
/// calibration): calculated numbers alone never lower or close any camera (on
/// air or ready). Every camera opens with its normal full-canvas first try
/// (`rungs[0] == full_mode`, `reason == None`), and `rungs[1..]` holds the
/// bounded step-down ladder used ONLY after a real bus refusal, with the
/// smallest useful compressed mode guaranteed as the last try.
pub fn plan_camera_modes(request: &CameraPlanRequest) -> PlannedCameraMode {
    let supported_modes: Vec<CameraModeSpec> = request
        .available_modes
        .iter()
        .copied()
        .filter(|mode| mode.format.is_supported_for_planning())
        .collect();

    let Some(_budget_mbps) = request.topology.bucket_budget_mbps() else {
        let preferred = pick_best_mode(
            &supported_modes,
            request.canvas,
            request.target_fps,
            UsbSide::Usb3,
            false,
        );
        return PlannedCameraMode::Unconstrained {
            preferred,
            estimated_mbps: 0.0,
        };
    };

    let side = match &request.topology {
        CameraBusTopology::Usb { side, .. } => match side {
            UsbSide::Unknown => UsbSide::Usb2,
            other => *other,
        },
        CameraBusTopology::Unknown => UsbSide::Unknown,
        CameraBusTopology::NonUsb => unreachable!(),
    };

    // Lone camera rule (G13dw #3): never cap or refuse a camera with no other
    // open or configured plugged-in peer in its bucket.
    if request.bucket_peers.is_empty() {
        let preferred = pick_best_mode(
            &supported_modes,
            request.canvas,
            request.target_fps,
            side,
            false,
        );
        let estimated_mbps = preferred
            .map(|mode| estimate_mode_bandwidth_mbps(mode, side))
            .unwrap_or(0.0);
        return PlannedCameraMode::Unconstrained {
            preferred,
            estimated_mbps,
        };
    }

    let full_mode = pick_best_mode(
        &supported_modes,
        request.canvas,
        request.target_fps,
        side,
        false,
    );
    let Some(primary) = full_mode else {
        return PlannedCameraMode::Planned {
            rungs: Vec::new(),
            estimated_mbps: 0.0,
            full_mode: None,
            reason: None,
        };
    };

    let planning_modes = filter_useful_modes(&supported_modes, side);
    let rungs = build_step_down_rungs(primary, &planning_modes, side);
    let estimated_mbps = estimate_mode_bandwidth_mbps(primary, side);

    // First try is always full_mode (`reason == None`); `usb_shared_reason_for_mode`
    // emits `UsbShared` only if a real bus refusal forces a stepped-down rung.
    let reason =
        usb_shared_reason_for_mode(&request.topology, full_mode, primary, &request.bucket_peers);

    PlannedCameraMode::Planned {
        rungs,
        estimated_mbps,
        full_mode,
        reason,
    }
}

/// Computes `PoolCameraReason::UsbShared` when `opened` is lower in size or
/// frame rate than `full_mode` on a shared USB bucket.
pub fn usb_shared_reason_for_mode(
    topology: &CameraBusTopology,
    full_mode: Option<CameraModeSpec>,
    opened: CameraModeSpec,
    bucket_peers: &[BucketPeer],
) -> Option<PoolCameraReason> {
    let lowered = full_mode.is_some_and(|full| {
        opened.pixels() < full.pixels()
            || (opened.pixels() == full.pixels() && opened.fps < full.fps)
    });
    if !lowered {
        return None;
    }
    let is_unknown_bucket = matches!(topology, CameraBusTopology::Unknown);
    let other_camera_id = if is_unknown_bucket {
        None
    } else {
        // Prefer an open peer over an unopened configured peer, sorted
        // deterministically by camera id.
        bucket_peers
            .iter()
            .filter(|peer| peer.reserved_mbps.is_some())
            .map(|peer| peer.camera_id.as_str())
            .min()
            .or_else(|| {
                bucket_peers
                    .iter()
                    .map(|peer| peer.camera_id.as_str())
                    .min()
            })
            .map(ToString::to_string)
    };
    Some(PoolCameraReason::UsbShared {
        other_camera_id,
        suspected: !topology.is_known_usb(),
    })
}

/// Target capture box when the bucket is short: the camera's largest configured
/// scene box expanded by `1 / crop_fraction` for M11 crop-angle headroom,
/// capped at `camera_capture_box(canvas, ...)` (G13dw #8 & v2).
pub fn effective_short_bucket_box(
    canvas: (u32, u32),
    scene_box: Option<(u32, u32)>,
    crop_fraction: f32,
) -> (u32, u32) {
    let Some((box_w, box_h)) = scene_box.filter(|&(w, h)| w > 0 && h > 0) else {
        return canvas;
    };
    let crop = if crop_fraction.is_finite() && crop_fraction > 0.05 && crop_fraction < 1.0 {
        f64::from(crop_fraction)
    } else {
        1.0
    };
    let wanted_w = ((f64::from(box_w) / crop).round() as u32).max(1);
    let wanted_h = ((f64::from(box_h) / crop).round() as u32).max(1);
    camera_capture_box(canvas, wanted_w, wanted_h)
}

fn pick_best_mode(
    modes: &[CameraModeSpec],
    target_box: (u32, u32),
    target_fps: u32,
    side: UsbSide,
    prefer_mjpeg: bool,
) -> Option<CameraModeSpec> {
    if modes.is_empty() {
        return None;
    }
    let cap_long = target_box.0.max(target_box.1);
    let has_within_cap = modes
        .iter()
        .any(|mode| mode.long_side() <= cap_long && mode.width > 0 && mode.height > 0);

    modes
        .iter()
        .copied()
        .enumerate()
        .filter(|(_, mode)| mode.width > 0 && mode.height > 0)
        .filter(|(_, mode)| !has_within_cap || mode.long_side() <= cap_long)
        .max_by_key(|&(idx, mode)| {
            let meets_fps = mode.fps >= target_fps;
            let usable = crate::camera_capture::camera_mode_usable_pixels(
                target_box,
                mode.width,
                mode.height,
            );
            let mjpeg_pref = if prefer_mjpeg {
                u8::from(!mode.format.is_raw_for_side(side))
            } else {
                0
            };
            (
                meets_fps,
                if meets_fps { 0 } else { mode.fps },
                mjpeg_pref,
                usable,
                std::cmp::Reverse(mode.pixels()),
                mode.fps,
                // Preserve caller order deterministically on ties (e.g. equal-size
                // `yuvs` and `420v` on macOS).
                std::cmp::Reverse(idx),
            )
        })
        .map(|(_, mode)| mode)
}

fn is_at_least_min_useful_size(mode: CameraModeSpec) -> bool {
    mode.long_side() >= MIN_USEFUL_LONG_SIDE && mode.short_side() >= MIN_USEFUL_SHORT_SIDE
}

fn filter_useful_modes(modes: &[CameraModeSpec], side: UsbSide) -> Vec<CameraModeSpec> {
    // Apply the 640x360 floor only when the camera has a compressed mode at or
    // above it; small raw (YUYV) modes genuinely save USB 2 bandwidth, and a
    // camera whose only compressed mode is smaller than 640x360 must still be
    // able to pick it instead of falling back to >480p raw (G13dw M4b recheck #2).
    if !modes
        .iter()
        .any(|m| is_at_least_min_useful_size(*m) && !m.format.is_raw_for_side(side))
    {
        return modes.to_vec();
    }
    modes
        .iter()
        .copied()
        .filter(|mode| is_at_least_min_useful_size(*mode))
        .collect()
}

fn smallest_mjpeg_or_any(modes: &[CameraModeSpec], side: UsbSide) -> Option<CameraModeSpec> {
    let pool = filter_useful_modes(modes, side);
    // At the smallest size, prefer the highest frame rate (e.g. 640x360@30
    // over 640x360@5 on Windows DirectShow, G13dw #3437 early read).
    let mjpeg = pool
        .iter()
        .copied()
        .filter(|mode| mode.width > 0 && mode.height > 0 && !mode.format.is_raw_for_side(side))
        .min_by_key(|mode| (mode.pixels(), std::cmp::Reverse(mode.fps)));
    mjpeg.or_else(|| {
        pool.iter()
            .copied()
            .filter(|mode| mode.width > 0 && mode.height > 0)
            .min_by_key(|mode| (mode.pixels(), std::cmp::Reverse(mode.fps)))
    })
}

/// Builds `[primary, step1, step2]` (at most `1 + MAX_BUS_FULL_STEP_DOWNS`
/// rungs). If `primary` is raw, step 1 switches to MJPEG at the same or next
/// smaller size; subsequent steps drop resolution/fps. Guarantees that when a
/// compressed mode exists in `available`, the smallest useful compressed mode
/// is always among the rungs (replacing the final step if needed, G13dw #3437
/// point 1) so provisional rates can never skip a working 640x360 mode.
fn build_step_down_rungs(
    primary: CameraModeSpec,
    available: &[CameraModeSpec],
    side: UsbSide,
) -> Vec<CameraModeSpec> {
    let mut rungs = vec![primary];
    let mut current = primary;

    for _ in 0..MAX_BUS_FULL_STEP_DOWNS {
        let next = next_step_down_mode(current, available, &rungs, side);
        match next {
            Some(mode) => {
                rungs.push(mode);
                current = mode;
            }
            None => break,
        }
    }

    if let Some(floor_mode) = smallest_mjpeg_or_any(available, side)
        && !floor_mode.format.is_raw_for_side(side)
        && floor_mode.pixels() <= primary.pixels()
        && !rungs
            .iter()
            .any(|m| !m.format.is_raw_for_side(side) && m.pixels() == floor_mode.pixels())
    {
        if rungs.len() > MAX_BUS_FULL_STEP_DOWNS {
            rungs.pop();
        }
        rungs.push(floor_mode);
    }

    rungs
}

fn next_step_down_mode(
    current: CameraModeSpec,
    available: &[CameraModeSpec],
    already_chosen: &[CameraModeSpec],
    side: UsbSide,
) -> Option<CameraModeSpec> {
    // If current is raw, try compressed/MJPEG at <= current size first.
    if current.format.is_raw_for_side(side)
        && let Some(mjpeg) = available
            .iter()
            .copied()
            .filter(|mode| {
                !already_chosen.contains(mode)
                    && mode.format.is_supported_for_planning()
                    && !mode.format.is_raw_for_side(side)
                    && mode.pixels() <= current.pixels()
                    && mode.fps <= current.fps
            })
            .max_by_key(|mode| (mode.pixels(), mode.fps))
    {
        return Some(mjpeg);
    }

    // Next lower compressed mode (G13dw M4b blocker 2): each step should at
    // least halve the estimated rate (e.g. 1080p30 -> 720p30 -> 640x480@30 on
    // a C920, skipping intermediate sizes like 1600x896 or 800x448). If no
    // compressed mode halves the current rate, jump directly to the smallest
    // strictly lower compressed mode instead of inching down.
    let current_mbps = estimate_mode_bandwidth_mbps(current, side);
    let lower_compressed = |mode: &CameraModeSpec| {
        !already_chosen.contains(mode)
            && mode.format.is_supported_for_planning()
            && !mode.format.is_raw_for_side(side)
            && (mode.pixels() < current.pixels()
                || (mode.pixels() == current.pixels() && mode.fps < current.fps))
    };
    let halved_mjpeg = available
        .iter()
        .copied()
        .filter(|mode| {
            lower_compressed(mode)
                && estimate_mode_bandwidth_mbps(*mode, side) <= current_mbps * 0.5 + 0.01
        })
        .max_by_key(|mode| (mode.pixels(), mode.fps));
    if halved_mjpeg.is_some() {
        return halved_mjpeg;
    }
    let smallest_lower_mjpeg = available
        .iter()
        .copied()
        .filter(lower_compressed)
        .min_by_key(|mode| (mode.pixels(), mode.fps));
    if smallest_lower_mjpeg.is_some() {
        return smallest_lower_mjpeg;
    }

    // When no lower compressed mode exists, allow a raw step-down: on USB 3
    // any strictly smaller/slower raw mode (e.g. 4K60 -> 1080p30 capture
    // card), and on USB 2/Unknown a small raw escape rung (`<= 640x480`, e.g.
    // `640x360@30` YUYV) in case firmware over-reserves
    // `dwMaxPayloadTransferSize` for every MJPEG size (G13dw v2). Never step up
    // in pixels after either a compressed or raw mode (G13dw #3437 early read).
    available
        .iter()
        .copied()
        .filter(|mode| {
            !already_chosen.contains(mode)
                && mode.format.is_supported_for_planning()
                && mode.format.is_raw_for_side(side)
                && (side == UsbSide::Usb3
                    || (mode.long_side() <= RAW_FALLBACK_MAX_LONG_SIDE
                        && mode.short_side() <= RAW_FALLBACK_MAX_SHORT_SIDE))
                && (mode.pixels() < current.pixels()
                    || (current.format.is_raw_for_side(side)
                        && mode.pixels() == current.pixels()
                        && mode.fps < current.fps))
        })
        .min_by_key(|mode| (mode.pixels(), std::cmp::Reverse(mode.fps)))
}

// ---------------------------------------------------------------------------
// Reactive bus-full start failure classifier (G13dw #7 & v2 #6)
// ---------------------------------------------------------------------------

/// Platform start failure evidence passed to [`classify_bus_full_start_failure`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CameraStartFailureEvidence<'a> {
    /// Linux `VIDIOC_STREAMON` raw OS errno (`libc::ENOSPC` = 28, `libc::EIO` = 5).
    LinuxStreamOnErrno(i32),
    /// Windows DirectShow / Media Foundation start failure.
    Windows {
        hresult: Option<u32>,
        stderr: &'a str,
    },
    /// macOS `AVCaptureSession` started without error but delivered zero frames
    /// within its warm-up window.
    MacOsWarmupZeroFrames,
}

/// How the start ladder should react to a failure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BusFailureAction {
    /// Not a USB bandwidth failure; do not step down for bandwidth.
    NotBusBandwidth,
    /// Advance to the next planned rung (if any remain), without claiming
    /// `UsbFull` on its own when exhausted (e.g. `EIO`, `ERROR_GEN_FAILURE`,
    /// generic `"Could not run graph"`).
    TryNextRungOnly,
    /// Bus bandwidth exhaustion: advance to the next planned rung, and if no
    /// rungs remain, report this `UsbFull` reason.
    StepDownOrUsbFull(PoolCameraReason),
}

/// `ERROR_GEN_FAILURE` (generic device error; never `UsbFull` alone).
pub const WIN32_ERROR_GEN_FAILURE: u32 = 0x8007_001F;
/// `ERROR_NO_SYSTEM_RESOURCES` (USB bandwidth / host controller resources full).
pub const WIN32_ERROR_NO_SYSTEM_RESOURCES: u32 = 0x8007_05AA;
/// `MF_E_HW_MFT_FAILED_START_STREAMING` (candidate Windows Frame Server bus-full).
pub const MF_E_HW_MFT_FAILED_START_STREAMING: u32 = 0xC00D_3704;
/// `MF_E_VIDEO_RECORDING_DEVICE_INVALIDATED` (camera unplugged — NOT bus full).
pub const MF_E_VIDEO_RECORDING_DEVICE_INVALIDATED: u32 = 0xC00D_3EA2;

/// Classifies whether a camera start failure indicates USB bus exhaustion
/// (G13dw #7 & v2 #6).
///
/// - Only emits [`PoolCameraReason::UsbFull`] when another camera is
///   currently open in the **same known USB bucket** (`open_peer_ids` non-empty
///   and `topology.is_known_usb()`).
/// - In a shared `Unknown` bucket with open peers, still allows stepping down
///   (`TryNextRungOnly`) while withholding `UsbFull`.
pub fn classify_bus_full_start_failure(
    evidence: CameraStartFailureEvidence<'_>,
    topology: &CameraBusTopology,
    open_peer_ids: &[String],
) -> BusFailureAction {
    if open_peer_ids.is_empty() {
        return BusFailureAction::NotBusBandwidth;
    }
    let known_usb_bucket = topology.is_known_usb();

    match evidence {
        CameraStartFailureEvidence::LinuxStreamOnErrno(errno) => {
            // ENOSPC (28) from VIDIOC_STREAMON is uvcvideo's direct signal that
            // the xHCI host controller rejected the isochronous reservation.
            if errno == 28 {
                if known_usb_bucket {
                    BusFailureAction::StepDownOrUsbFull(PoolCameraReason::UsbFull {
                        other_camera_ids: open_peer_ids.to_vec(),
                        suspected: false,
                    })
                } else {
                    BusFailureAction::TryNextRungOnly
                }
            } else if errno == 5 {
                // EIO: uvcvideo can return EIO when no alternate setting fits,
                // but EIO also signals other USB faults; retry next rung only.
                BusFailureAction::TryNextRungOnly
            } else {
                BusFailureAction::NotBusBandwidth
            }
        }
        CameraStartFailureEvidence::Windows { hresult, stderr } => {
            let lower = stderr.to_ascii_lowercase();
            // Never treat permission, missing-device, busy, or invalidated
            // device errors as bus exhaustion.
            if hresult == Some(MF_E_VIDEO_RECORDING_DEVICE_INVALIDATED)
                || lower.contains("access is denied")
                || lower.contains("permission denied")
                || lower.contains("could not find video device")
                || lower.contains("c00d3ea2")
            {
                return BusFailureAction::NotBusBandwidth;
            }
            let definite_bus_full = matches!(
                hresult,
                Some(WIN32_ERROR_NO_SYSTEM_RESOURCES | MF_E_HW_MFT_FAILED_START_STREAMING)
            ) || lower.contains("800705aa")
                || lower.contains("c00d3704")
                || lower.contains("insufficient system resources");
            if definite_bus_full {
                return if known_usb_bucket {
                    BusFailureAction::StepDownOrUsbFull(PoolCameraReason::UsbFull {
                        other_camera_ids: open_peer_ids.to_vec(),
                        suspected: false,
                    })
                } else {
                    BusFailureAction::TryNextRungOnly
                };
            }
            let ambiguous_start_error = hresult == Some(WIN32_ERROR_GEN_FAILURE)
                || lower.contains("8007001f")
                || lower.contains("could not run graph");
            if ambiguous_start_error {
                // G13dw M4b blocker 6: FFmpeg's dshow demuxer prints only
                // "Could not run graph (...)" with no HRESULT. In a known
                // shared USB bucket with an open peer, report UsbFull with
                // `suspected: true` once the ladder runs out of rungs.
                if known_usb_bucket {
                    BusFailureAction::StepDownOrUsbFull(PoolCameraReason::UsbFull {
                        other_camera_ids: open_peer_ids.to_vec(),
                        suspected: true,
                    })
                } else {
                    BusFailureAction::TryNextRungOnly
                }
            } else {
                BusFailureAction::NotBusBandwidth
            }
        }
        CameraStartFailureEvidence::MacOsWarmupZeroFrames => {
            if known_usb_bucket {
                // Capture card with no HDMI signal looks identical, so mark
                // `suspected: true` for softer wording ("may be full").
                BusFailureAction::StepDownOrUsbFull(PoolCameraReason::UsbFull {
                    other_camera_ids: open_peer_ids.to_vec(),
                    suspected: true,
                })
            } else {
                BusFailureAction::TryNextRungOnly
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Single-lock reservation table & arrival topology cache
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub struct ActiveReservation {
    pub slot_id: usize,
    /// Monotonic token per reservation so an older exiting thread can never
    /// release or clobber a newer session's reservation on the same slot
    /// (G13dw M4b note 2).
    pub token: u64,
    pub camera_id: String,
    pub bucket: UsbBucketKey,
    pub reserved_mbps: f64,
    pub full_mode_mbps: f64,
    /// `true` once this session delivered at least one frame. Releasing a
    /// failed try that never delivered a frame does NOT bump `revision`, so
    /// two cameras that don't fit never ping-pong waking each other (G13dw
    /// M4b blocker 3).
    pub delivered_frame: bool,
}

#[derive(Debug, Default)]
struct ReservationState {
    revision: u64,
    next_token: u64,
    /// Keyed by camera pool slot identity (`Arc::as_ptr(slot) as usize`), not
    /// `camera_id`, because a twin camera can switch between its old and new
    /// ids while running (`G2a7l` point #3).
    active: HashMap<usize, ActiveReservation>,
}

/// Serializes bucket claims across concurrent camera opens and tracks a
/// monotonic `revision` bumped whenever a camera releases, moves buckets, or
/// lowers its reservation (so `camera_pool.rs`'s keeper can pause `UsbFull`
/// reopens until something in the bucket changes).
///
/// Lock order (`G2a7l` point #6): take this lock last (never across `.await`).
#[derive(Debug, Default)]
pub struct BucketReservationTable {
    state: Mutex<ReservationState>,
}

impl BucketReservationTable {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn revision(&self) -> u64 {
        self.state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .revision
    }

    pub fn reserve(
        &self,
        slot_id: usize,
        camera_id: impl Into<String>,
        bucket: UsbBucketKey,
        reserved_mbps: f64,
        full_mode_mbps: f64,
    ) -> u64 {
        let mut guard = self.state.lock().unwrap_or_else(|p| p.into_inner());
        let camera_id = camera_id.into();
        let freed_capacity = guard.active.get(&slot_id).is_some_and(|prev| {
            prev.delivered_frame
                && (prev.bucket != bucket || reserved_mbps + 0.01 < prev.reserved_mbps)
        });
        guard.next_token = guard.next_token.wrapping_add(1).max(1);
        let token = guard.next_token;
        guard.active.insert(
            slot_id,
            ActiveReservation {
                slot_id,
                token,
                camera_id,
                bucket,
                reserved_mbps,
                full_mode_mbps,
                delivered_frame: true,
            },
        );
        if freed_capacity {
            guard.revision = guard.revision.wrapping_add(1);
        }
        guard.revision
    }

    /// Marks the active reservation for `slot_id` as having delivered at least
    /// one frame, so releasing it later counts as freed room and bumps
    /// `revision` (G13dw M4b blocker 3).
    pub fn mark_slot_delivered(&self, slot_id: usize) {
        let mut guard = self.state.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(entry) = guard.active.get_mut(&slot_id) {
            entry.delivered_frame = true;
        }
    }

    fn mark_token_delivered(&self, slot_id: usize, token: u64) {
        let mut guard = self.state.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(entry) = guard.active.get_mut(&slot_id)
            && entry.token == token
        {
            entry.delivered_frame = true;
        }
    }

    fn update_token(
        &self,
        slot_id: usize,
        token: u64,
        camera_id: String,
        bucket: UsbBucketKey,
        reserved_mbps: f64,
        full_mode_mbps: f64,
    ) -> u64 {
        let mut guard = self.state.lock().unwrap_or_else(|p| p.into_inner());
        let Some(prev) = guard.active.get(&slot_id) else {
            return guard.revision;
        };
        if prev.token != token {
            return guard.revision;
        }
        let delivered_frame = prev.delivered_frame;
        let freed_capacity =
            delivered_frame && (prev.bucket != bucket || reserved_mbps + 0.01 < prev.reserved_mbps);
        guard.active.insert(
            slot_id,
            ActiveReservation {
                slot_id,
                token,
                camera_id,
                bucket,
                reserved_mbps,
                full_mode_mbps,
                delivered_frame,
            },
        );
        if freed_capacity {
            guard.revision = guard.revision.wrapping_add(1);
        }
        guard.revision
    }

    /// Releases `slot_id`'s reservation on close or start failure, bumping
    /// `revision` ONLY when the reservation had delivered at least one frame
    /// (G13dw M4b blocker 3).
    pub fn release(&self, slot_id: usize) -> bool {
        let mut guard = self.state.lock().unwrap_or_else(|p| p.into_inner());
        let removed = guard.active.remove(&slot_id);
        if removed.as_ref().is_some_and(|entry| entry.delivered_frame) {
            guard.revision = guard.revision.wrapping_add(1);
        }
        removed.is_some()
    }

    fn release_token(&self, slot_id: usize, token: u64) -> bool {
        let mut guard = self.state.lock().unwrap_or_else(|p| p.into_inner());
        if guard
            .active
            .get(&slot_id)
            .is_none_or(|entry| entry.token != token)
        {
            return false;
        }
        let removed = guard.active.remove(&slot_id);
        if removed.as_ref().is_some_and(|entry| entry.delivered_frame) {
            guard.revision = guard.revision.wrapping_add(1);
        }
        removed.is_some()
    }

    /// Bumps `revision` on device arrival/removal or Ready-list changes.
    pub fn note_topology_or_ready_change(&self) -> u64 {
        let mut guard = self.state.lock().unwrap_or_else(|p| p.into_inner());
        guard.revision = guard.revision.wrapping_add(1);
        guard.revision
    }

    /// Active peers currently holding reservations in `bucket`, excluding
    /// `exclude_slot_id`.
    pub fn open_peers_in_bucket(
        &self,
        bucket: &UsbBucketKey,
        exclude_slot_id: usize,
    ) -> Vec<BucketPeer> {
        let guard = self.state.lock().unwrap_or_else(|p| p.into_inner());
        guard
            .active
            .values()
            .filter(|entry| &entry.bucket == bucket && entry.slot_id != exclude_slot_id)
            .map(|entry| BucketPeer {
                camera_id: entry.camera_id.clone(),
                reserved_mbps: Some(entry.reserved_mbps),
                full_mode_mbps: entry.full_mode_mbps,
            })
            .collect()
    }

    /// Returns whether `slot_id` currently holds a reservation.
    pub fn has_reservation(&self, slot_id: usize) -> bool {
        self.state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .active
            .contains_key(&slot_id)
    }

    /// Atomically snapshots open peers in `topology`'s bucket, merges any
    /// non-open `configured_peers`, runs [`plan_camera_modes`], and claims
    /// `slot_id`'s reservation before releasing the lock.
    ///
    /// Serializing read + plan + reserve under one mutex ensures two cameras
    /// opening concurrently never both claim the full bucket budget.
    /// Non-USB cameras return `Unconstrained` with `None` guard.
    #[allow(clippy::too_many_arguments)]
    pub fn plan_and_reserve(
        self: &Arc<Self>,
        slot_id: usize,
        camera_id: String,
        topology: CameraBusTopology,
        canvas: (u32, u32),
        scene_box: Option<(u32, u32)>,
        crop_fraction: f32,
        target_fps: u32,
        available_modes: Vec<CameraModeSpec>,
        configured_peers: Vec<BucketPeer>,
    ) -> (PlannedCameraMode, Option<BandwidthReservationGuard>) {
        let Some(bucket) = topology.bucket_key() else {
            let plan = plan_camera_modes(&CameraPlanRequest {
                camera_id,
                topology,
                canvas,
                scene_box,
                crop_fraction,
                target_fps,
                available_modes,
                bucket_peers: Vec::new(),
            });
            return (plan, None);
        };

        let mut guard = self.state.lock().unwrap_or_else(|p| p.into_inner());
        let mut bucket_peers: Vec<BucketPeer> = guard
            .active
            .values()
            .filter(|entry| entry.bucket == bucket && entry.slot_id != slot_id)
            .map(|entry| BucketPeer {
                camera_id: entry.camera_id.clone(),
                reserved_mbps: Some(entry.reserved_mbps),
                full_mode_mbps: entry.full_mode_mbps,
            })
            .collect();
        for peer in configured_peers {
            if !bucket_peers
                .iter()
                .any(|existing| existing.camera_id == peer.camera_id)
            {
                bucket_peers.push(peer);
            }
        }

        let plan = plan_camera_modes(&CameraPlanRequest {
            camera_id: camera_id.clone(),
            topology: topology.clone(),
            canvas,
            scene_box,
            crop_fraction,
            target_fps,
            available_modes,
            bucket_peers,
        });

        let side = match &topology {
            CameraBusTopology::Usb { side, .. } => match side {
                UsbSide::Unknown => UsbSide::Usb2,
                other => *other,
            },
            CameraBusTopology::Unknown => UsbSide::Unknown,
            CameraBusTopology::NonUsb => unreachable!(),
        };
        let (reserved_mbps, full_mode_mbps) = match &plan {
            PlannedCameraMode::Unconstrained { estimated_mbps, .. } => {
                (*estimated_mbps, *estimated_mbps)
            }
            PlannedCameraMode::Planned {
                estimated_mbps,
                full_mode,
                ..
            } => {
                let full_mbps = full_mode
                    .map(|mode| estimate_mode_bandwidth_mbps(mode, side))
                    .unwrap_or(*estimated_mbps);
                (*estimated_mbps, full_mbps)
            }
        };
        let freed_capacity = guard.active.get(&slot_id).is_some_and(|prev| {
            prev.delivered_frame
                && (prev.bucket != bucket || reserved_mbps + 0.01 < prev.reserved_mbps)
        });
        guard.next_token = guard.next_token.wrapping_add(1).max(1);
        let token = guard.next_token;
        guard.active.insert(
            slot_id,
            ActiveReservation {
                slot_id,
                token,
                camera_id,
                bucket,
                reserved_mbps,
                full_mode_mbps,
                delivered_frame: false,
            },
        );
        if freed_capacity {
            guard.revision = guard.revision.wrapping_add(1);
        }
        drop(guard);

        (
            plan,
            Some(BandwidthReservationGuard {
                table: Arc::clone(self),
                slot_id,
                token,
            }),
        )
    }

    /// Returns currently open peer camera ids in `topology`'s bucket,
    /// excluding `exclude_slot_id` (sorted deterministically).
    pub fn open_peer_ids_for_topology(
        &self,
        topology: &CameraBusTopology,
        exclude_slot_id: usize,
    ) -> Vec<String> {
        let Some(bucket) = topology.bucket_key() else {
            return Vec::new();
        };
        let mut ids: Vec<String> = self
            .open_peers_in_bucket(&bucket, exclude_slot_id)
            .into_iter()
            .map(|peer| peer.camera_id)
            .collect();
        ids.sort();
        ids
    }
}

/// RAII guard holding one pool slot's active USB bandwidth reservation.
/// Keyed by `(slot_id, token)` so an older thread's drop never releases a
/// newer session's reservation on the same slot (G13dw M4b note 2), and
/// releasing a try that never delivered a frame never bumps `revision`
/// (G13dw M4b blocker 3).
#[derive(Debug)]
pub struct BandwidthReservationGuard {
    table: Arc<BucketReservationTable>,
    slot_id: usize,
    token: u64,
}

impl BandwidthReservationGuard {
    /// Marks this reservation as having delivered at least one frame so
    /// releasing it later counts as freed room and bumps `revision`.
    pub fn mark_delivered(&self) {
        self.table.mark_token_delivered(self.slot_id, self.token);
    }

    /// Updates this token's committed reservation (e.g. after a start ladder
    /// succeeds on a stepped-down rung). Lowers bump the table revision only
    /// once a frame has been delivered.
    pub fn update(
        &self,
        camera_id: impl Into<String>,
        bucket: UsbBucketKey,
        reserved_mbps: f64,
        full_mode_mbps: f64,
    ) -> u64 {
        self.table.update_token(
            self.slot_id,
            self.token,
            camera_id.into(),
            bucket,
            reserved_mbps,
            full_mode_mbps,
        )
    }
}

impl Drop for BandwidthReservationGuard {
    fn drop(&mut self) {
        self.table.release_token(self.slot_id, self.token);
    }
}

/// Per-start bandwidth planning context handed from
/// `start_registered_preview_camera` to the native capture thread.
#[derive(Clone, Debug)]
pub struct CameraBandwidthStartContext {
    pub slot_id: usize,
    pub topology: CameraBusTopology,
    pub configured_peers: Vec<BucketPeer>,
    pub reservations: Arc<BucketReservationTable>,
    /// Starting rung offset (used by macOS pre-frame-1 warm-up step-down).
    pub initial_rung_offset: usize,
}

impl Default for CameraBandwidthStartContext {
    fn default() -> Self {
        Self {
            slot_id: 0,
            topology: CameraBusTopology::NonUsb,
            configured_peers: Vec::new(),
            reservations: Arc::new(BucketReservationTable::new()),
            initial_rung_offset: 0,
        }
    }
}

/// Non-blocking cache populated on device arrival/enumeration; reads never
/// block the camera open path (G2a7l #4, G13dw v2).
#[derive(Debug, Default)]
pub struct TopologyCache {
    entries: Mutex<HashMap<String, CameraBusTopology>>,
}

static GLOBAL_TOPOLOGY_CACHE: LazyLock<TopologyCache> = LazyLock::new(TopologyCache::new);

/// Process-wide topology cache populated off the open path by native camera
/// enumeration (`camera_capture::list_native_cameras`).
pub fn global_topology_cache() -> &'static TopologyCache {
    &GLOBAL_TOPOLOGY_CACHE
}

impl TopologyCache {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn get(&self, camera_id: &str) -> Option<CameraBusTopology> {
        self.entries
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(camera_id)
            .cloned()
    }

    pub fn get_or_unknown(&self, camera_id: &str) -> CameraBusTopology {
        self.get(camera_id).unwrap_or(CameraBusTopology::Unknown)
    }

    /// Merges freshly enumerated camera topologies without erasing cameras
    /// transiently absent from a single device listing (G13dw M4b note 5).
    pub fn merge(&self, entries: HashMap<String, CameraBusTopology>) {
        self.entries
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .extend(entries);
    }

    pub fn replace_all(&self, entries: HashMap<String, CameraBusTopology>) {
        *self.entries.lock().unwrap_or_else(|p| p.into_inner()) = entries;
    }

    pub fn insert(&self, camera_id: impl Into<String>, topology: CameraBusTopology) {
        self.entries
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(camera_id.into(), topology);
    }

    pub fn clear(&self) {
        self.entries
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clear();
    }
}

// ---------------------------------------------------------------------------
// Linux sysfs reader (injectable for fake-sysfs tests on every Unix host)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct SysfsTopologyRoots {
    pub sysfs_class: PathBuf,
}

impl Default for SysfsTopologyRoots {
    fn default() -> Self {
        Self {
            sysfs_class: PathBuf::from("/sys/class/video4linux"),
        }
    }
}

/// Reads USB controller, root hub, port path, and slowest link speed along the
/// hub chain for a Linux V4L2 node (`video0`, `/dev/video0`, or resolved
/// `/dev/v4l/by-path/...` / `by-id/...`).
pub fn read_linux_v4l2_topology(
    roots: &SysfsTopologyRoots,
    device_path: &Path,
) -> CameraBusTopology {
    if device_path
        .to_str()
        .is_some_and(is_non_usb_virtual_camera_id)
    {
        return CameraBusTopology::NonUsb;
    }
    let resolved_dev =
        std::fs::canonicalize(device_path).unwrap_or_else(|_| device_path.to_path_buf());
    let Some(node) = resolved_dev
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .filter(|name| name.starts_with("video"))
    else {
        return CameraBusTopology::Unknown;
    };
    let device_link = roots.sysfs_class.join(&node).join("device");
    if !device_link.exists() {
        return CameraBusTopology::Unknown;
    }
    let resolved = match std::fs::canonicalize(&device_link) {
        Ok(path) => path,
        Err(_) => return CameraBusTopology::Unknown,
    };

    let mut usb_port: Option<String> = None;
    let mut min_speed_mbps: Option<u32> = None;
    let mut root_hub: Option<String> = None;
    let mut controller_parent: Option<String> = None;

    let mut current = Some(resolved.as_path());
    for _ in 0..16 {
        let Some(dir) = current else {
            break;
        };
        let dir_name = dir
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();

        if usb_port.is_none()
            && dir.join("idVendor").is_file()
            && dir.join("idProduct").is_file()
            && looks_like_usb_port(&dir_name)
        {
            usb_port = Some(dir_name.clone());
        }

        // Track the slowest link speed across the device and intermediate hubs.
        if (dir.join("idVendor").is_file() || is_linux_usb_root_hub(&dir_name))
            && let Some(speed) = read_sysfs_speed_mbps(&dir.join("speed"))
        {
            min_speed_mbps = Some(min_speed_mbps.map_or(speed, |prev| prev.min(speed)));
        }

        if is_linux_usb_root_hub(&dir_name) {
            root_hub = Some(dir_name);
            controller_parent = dir
                .parent()
                .and_then(Path::file_name)
                .map(|name| name.to_string_lossy().into_owned())
                .filter(|name| !name.is_empty() && name != "devices");
            break;
        }
        current = dir.parent();
    }

    let Some(root_hub) = root_hub else {
        // Device exists in sysfs with no `usbN` root hub ancestor (e.g. PCIe
        // capture card, FaceTime HD `bcwc_pcie`, MIPI/IPU6): not on USB.
        return CameraBusTopology::NonUsb;
    };

    // Match M2a's `multi-camera-probe.mjs` (`controller` is the PCI host
    // controller folder above `usbN`; `side` separates USB 2 vs USB 3 root
    // hubs in `UsbBucketKey`).
    let controller_id = controller_parent.unwrap_or_else(|| root_hub.clone());
    let side = match min_speed_mbps {
        Some(mbps) if mbps >= 5_000 => UsbSide::Usb3,
        Some(mbps) if mbps >= 480 => UsbSide::Usb2,
        Some(mbps) if mbps > 0 => UsbSide::Usb1,
        _ => UsbSide::Unknown,
    };

    CameraBusTopology::Usb {
        controller_id,
        side,
        link_speed_mbps: min_speed_mbps,
        port_path: usb_port,
        root_hub: Some(root_hub),
    }
}

fn read_sysfs_speed_mbps(path: &Path) -> Option<u32> {
    let raw = std::fs::read_to_string(path).ok()?;
    let trimmed = raw.trim();
    if trimmed == "1.5" {
        return Some(2);
    }
    let parsed: f64 = trimmed.parse().ok()?;
    (parsed > 0.0 && parsed.is_finite()).then_some(parsed.round() as u32)
}

fn is_linux_usb_root_hub(name: &str) -> bool {
    name.strip_prefix("usb")
        .is_some_and(|rest| !rest.is_empty() && rest.bytes().all(|byte| byte.is_ascii_digit()))
}

fn looks_like_usb_port(name: &str) -> bool {
    let Some((bus, port)) = name.split_once('-') else {
        return false;
    };
    !bus.is_empty()
        && bus.bytes().all(|byte| byte.is_ascii_digit())
        && !port.is_empty()
        && port
            .bytes()
            .all(|byte| byte.is_ascii_digit() || byte == b'.')
}

// ---------------------------------------------------------------------------
// macOS IORegistry parsing & IOKit FFI (G13dw #1, G2a7l #3)
// ---------------------------------------------------------------------------

/// Parses an Apple AVFoundation USB `uniqueID` as a 64-bit hex integer:
/// `location_id = (value >> 32) as u32`, `vid = (value >> 16) as u16`,
/// `pid = value as u16` (handles dropped leading zeros on Apple silicon).
pub fn parse_macos_usb_unique_id(unique_id: &str) -> Option<(u32, u16, u16)> {
    let hex = unique_id
        .trim()
        .strip_prefix("0x")
        .or_else(|| unique_id.trim().strip_prefix("0X"))?;
    if !(9..=16).contains(&hex.len()) || !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    let value = u64::from_str_radix(hex, 16).ok()?;
    let location_id = (value >> 32) as u32;
    if location_id == 0 {
        return None;
    }
    let vid = ((value >> 16) & 0xffff) as u16;
    let pid = (value & 0xffff) as u16;
    Some((location_id, vid, pid))
}

/// Maps macOS IORegistry `UsbLinkSpeed` (bits/s, preferred) and `USBSpeed`
/// (`IOUSBHostConnectionSpeed`, `objc2-io-kit` 0.3.2: 0=None, 1=Full, 2=Low,
/// 3=High, 4=Super, 5=Super+, 6=Super+2x) to `(UsbSide, link_speed_mbps)`.
pub fn classify_macos_usb_speed(
    usb_link_speed_bps: Option<u64>,
    usb_speed_enum: Option<u8>,
) -> (UsbSide, Option<u32>) {
    if let Some(bps) = usb_link_speed_bps.filter(|&bps| bps > 0) {
        let mbps = (bps / 1_000_000).clamp(1, u64::from(u32::MAX)) as u32;
        let side = if bps >= 5_000_000_000 {
            UsbSide::Usb3
        } else if bps >= 480_000_000 {
            UsbSide::Usb2
        } else {
            UsbSide::Usb1
        };
        return (side, Some(mbps));
    }
    match usb_speed_enum {
        Some(1) => (UsbSide::Usb1, Some(12)),
        Some(2) => (UsbSide::Usb1, Some(2)),
        Some(3) => (UsbSide::Usb2, Some(480)),
        Some(4) => (UsbSide::Usb3, Some(5_000)),
        Some(5) => (UsbSide::Usb3, Some(10_000)),
        Some(6) => (UsbSide::Usb3, Some(20_000)),
        _ => (UsbSide::Unknown, None),
    }
}

/// One `IOUSBHostDevice` snapshot for pure macOS topology matching.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MacOsUsbHostDeviceRecord {
    pub location_id: u32,
    pub vendor_id: Option<u16>,
    pub product_id: Option<u16>,
    /// Slowest `UsbLinkSpeed` (bits/s) along the device + hub path.
    pub usb_link_speed_bps: Option<u64>,
    /// `IOUSBHostConnectionSpeed` (`USBSpeed`) enum value.
    pub usb_speed_enum: Option<u8>,
}

/// Pure macOS topology resolver from AVFoundation metadata + `IOUSBHostDevice`
/// inventory.
pub fn resolve_macos_camera_topology(
    unique_id: &str,
    is_builtin: bool,
    is_continuity: bool,
    io_devices: &[MacOsUsbHostDeviceRecord],
) -> CameraBusTopology {
    if is_builtin || is_continuity || is_non_usb_virtual_camera_id(unique_id) {
        return CameraBusTopology::NonUsb;
    }
    let Some((location_id, vid, pid)) = parse_macos_usb_unique_id(unique_id) else {
        // Non-USB capture card / virtual camera / unknown UID format.
        return if unique_id.starts_with("AppleCamera-") {
            CameraBusTopology::NonUsb
        } else {
            CameraBusTopology::Unknown
        };
    };
    let controller_id = format!("xhci-{:02x}", (location_id >> 24) & 0xff);
    let port_path = Some(format!("0x{location_id:08x}"));

    let matched = io_devices
        .iter()
        .find(|dev| {
            dev.location_id == location_id
                && dev.vendor_id == Some(vid)
                && dev.product_id == Some(pid)
        })
        .or_else(|| {
            let by_loc: Vec<_> = io_devices
                .iter()
                .filter(|dev| dev.location_id == location_id)
                .collect();
            (by_loc.len() == 1).then(|| by_loc[0])
        });

    let (side, link_speed_mbps) = match matched {
        Some(dev) => classify_macos_usb_speed(dev.usb_link_speed_bps, dev.usb_speed_enum),
        None => (UsbSide::Unknown, None),
    };

    CameraBusTopology::Usb {
        controller_id,
        side,
        link_speed_mbps,
        port_path,
        root_hub: None,
    }
}

#[cfg(target_os = "macos")]
pub mod macos_iokit {
    use super::MacOsUsbHostDeviceRecord;
    use std::ffi::{CStr, c_char, c_void};

    const K_IO_MAIN_PORT_DEFAULT: u32 = 0;
    const K_CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;
    const K_CF_NUMBER_SINT64_TYPE: isize = 4;

    #[link(name = "IOKit", kind = "framework")]
    unsafe extern "C" {
        fn IOServiceMatching(name: *const c_char) -> *mut c_void;
        fn IOServiceGetMatchingServices(
            main_port: u32,
            matching: *mut c_void,
            existing: *mut u32,
        ) -> i32;
        fn IOIteratorNext(iterator: u32) -> u32;
        fn IORegistryEntryCreateCFProperty(
            entry: u32,
            key: *const c_void,
            allocator: *const c_void,
            options: u32,
        ) -> *const c_void;
        fn IORegistryEntryGetParentEntry(entry: u32, plane: *const c_char, parent: *mut u32)
        -> i32;
        fn IOObjectRelease(object: u32) -> i32;
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFStringCreateWithCString(
            alloc: *const c_void,
            c_str: *const c_char,
            encoding: u32,
        ) -> *const c_void;
        fn CFGetTypeID(cf: *const c_void) -> usize;
        fn CFNumberGetTypeID() -> usize;
        fn CFNumberGetValue(number: *const c_void, the_type: isize, value_ptr: *mut c_void) -> u8;
        fn CFRelease(cf: *const c_void);
    }

    fn read_u64_property(entry: u32, key: &CStr) -> Option<u64> {
        // SAFETY: valid C string and live IORegistry entry handle.
        unsafe {
            let cf_key = CFStringCreateWithCString(
                std::ptr::null(),
                key.as_ptr(),
                K_CF_STRING_ENCODING_UTF8,
            );
            if cf_key.is_null() {
                return None;
            }
            let prop = IORegistryEntryCreateCFProperty(entry, cf_key, std::ptr::null(), 0);
            CFRelease(cf_key);
            if prop.is_null() {
                return None;
            }
            let result = if CFGetTypeID(prop) == CFNumberGetTypeID() {
                let mut value: i64 = 0;
                if CFNumberGetValue(
                    prop,
                    K_CF_NUMBER_SINT64_TYPE,
                    (&raw mut value).cast::<c_void>(),
                ) != 0
                {
                    u64::try_from(value).ok()
                } else {
                    None
                }
            } else {
                None
            };
            CFRelease(prop);
            result
        }
    }

    /// Walks up the `IOService` plane to find the slowest `UsbLinkSpeed` along
    /// any intermediate USB hub hops.
    fn min_link_speed_along_path(entry: u32) -> Option<u64> {
        let mut min_speed = read_u64_property(entry, c"UsbLinkSpeed").filter(|&s| s > 0);
        let mut current = entry;
        let mut owned_current = false;
        for _ in 0..8 {
            let mut parent: u32 = 0;
            // SAFETY: valid entry handle and plane name.
            let kr = unsafe {
                IORegistryEntryGetParentEntry(current, c"IOService".as_ptr(), &raw mut parent)
            };
            if owned_current {
                unsafe { IOObjectRelease(current) };
            }
            if kr != 0 || parent == 0 {
                break;
            }
            current = parent;
            owned_current = true;
            if let Some(speed) = read_u64_property(current, c"UsbLinkSpeed").filter(|&s| s > 0) {
                min_speed = Some(min_speed.map_or(speed, |prev| prev.min(speed)));
            }
        }
        if owned_current {
            unsafe { IOObjectRelease(current) };
        }
        min_speed
    }

    /// Snapshots every connected `IOUSBHostDevice` from IORegistry.
    pub fn list_usb_host_devices() -> Vec<MacOsUsbHostDeviceRecord> {
        let mut iterator: u32 = 0;
        // SAFETY: `IOServiceGetMatchingServices` consumes `matching`.
        let status = unsafe {
            let matching = IOServiceMatching(c"IOUSBHostDevice".as_ptr());
            if matching.is_null() {
                return Vec::new();
            }
            IOServiceGetMatchingServices(K_IO_MAIN_PORT_DEFAULT, matching, &raw mut iterator)
        };
        if status != 0 || iterator == 0 {
            return Vec::new();
        }
        let mut records = Vec::new();
        loop {
            let entry = unsafe { IOIteratorNext(iterator) };
            if entry == 0 {
                break;
            }
            if let Some(location_id) =
                read_u64_property(entry, c"locationID").and_then(|v| u32::try_from(v).ok())
            {
                let vendor_id =
                    read_u64_property(entry, c"idVendor").and_then(|v| u16::try_from(v).ok());
                let product_id =
                    read_u64_property(entry, c"idProduct").and_then(|v| u16::try_from(v).ok());
                let usb_link_speed_bps = min_link_speed_along_path(entry);
                let usb_speed_enum =
                    read_u64_property(entry, c"USBSpeed").and_then(|v| u8::try_from(v).ok());
                records.push(MacOsUsbHostDeviceRecord {
                    location_id,
                    vendor_id,
                    product_id,
                    usb_link_speed_bps,
                    usb_speed_enum,
                });
            }
            unsafe { IOObjectRelease(entry) };
        }
        unsafe { IOObjectRelease(iterator) };
        records
    }
}

// ---------------------------------------------------------------------------
// Windows CfgMgr32 + USB hub EX / EX_V2 parsing & reader (G13dw #2, G2a7l #4)
// ---------------------------------------------------------------------------

/// `USB_NODE_CONNECTION_INFORMATION_EX_V2_FLAGS` bit 0.
pub const WIN_USB_V2_OPERATING_AT_SUPERSPEED_OR_HIGHER: u32 = 0x01;
/// `USB_NODE_CONNECTION_INFORMATION_EX_V2_FLAGS` bit 2.
pub const WIN_USB_V2_OPERATING_AT_SUPERSPEED_PLUS_OR_HIGHER: u32 = 0x04;

/// Parses `DEVPKEY_Device_LocationPaths` strings (e.g.
/// `PCIROOT(0)#PCI(1400)#USBROOT(0)#USB(2)#USB(1)`) into
/// `(controller_id, port_path)`.
pub fn parse_windows_location_paths(paths: &[String]) -> Option<(String, Option<String>)> {
    for path in paths {
        let upper = path.trim().to_ascii_uppercase();
        if let Some(usbroot_pos) = upper.find("#USBROOT(") {
            let after_marker = &upper[usbroot_pos + "#USBROOT(".len()..];
            if let Some(close_paren) = after_marker.find(')') {
                let end_of_root = usbroot_pos + "#USBROOT(".len() + close_paren + 1;
                let controller = upper[..end_of_root].to_string();
                let rest = upper[end_of_root..].trim_start_matches('#');
                let port_path = (!rest.is_empty()).then(|| rest.to_string());
                return Some((controller, port_path));
            }
        }
    }
    None
}

/// Classifies Windows USB speed from `IOCTL_USB_GET_NODE_CONNECTION_INFORMATION_EX`
/// (`Speed`: 0=Low, 1=Full, 2=High, 3=Super) and `EX_V2` (`Flags.ul`).
///
/// Microsoft's hub driver reports `High` (2) in `EX` even for SuperSpeed
/// devices, so `EX_V2` is required to distinguish USB 2 from USB 3 (G13dw #2).
/// - `Full` (1) or `Low` (0) from `EX` is unambiguous `Usb1` even if `EX_V2` fails.
/// - `High` (2) from `EX` with `EX_V2 == None` is `UsbSide::Unknown` (never
///   mislabeled as `Usb2`, protecting a lone USB 3 capture card).
/// - `EX_V2` reports only the device's own speed, not intermediate hubs, so
///   Windows USB 3 caps conservatively at 5,000 Mbit/s (2,800 Mbit/s budget).
pub fn classify_windows_usb_speed(
    ex_speed: Option<u8>,
    ex_v2_flags: Option<u32>,
) -> (UsbSide, Option<u32>) {
    if let Some(flags) = ex_v2_flags
        && (flags
            & (WIN_USB_V2_OPERATING_AT_SUPERSPEED_OR_HIGHER
                | WIN_USB_V2_OPERATING_AT_SUPERSPEED_PLUS_OR_HIGHER))
            != 0
    {
        // EX_V2 does not report intermediate hub speeds, so report 5,000 Mbit/s
        // to stay within the conservative 2,800 Mbit/s USB 3 budget.
        return (UsbSide::Usb3, Some(5_000));
    }
    match (ex_speed, ex_v2_flags) {
        (Some(0), _) => (UsbSide::Usb1, Some(2)),
        (Some(1), _) => (UsbSide::Usb1, Some(12)),
        (Some(2), Some(_)) => (UsbSide::Usb2, Some(480)),
        (Some(2), None) => (UsbSide::Unknown, None),
        (Some(3), _) => (UsbSide::Usb3, Some(5_000)),
        _ => (UsbSide::Unknown, None),
    }
}

/// Converts a normalized PnP instance path (`usb#vid_046d&pid_0892&mi_00#6&...`)
/// into the backslash form `CM_Locate_DevNodeW` expects.
pub fn windows_devnode_id_from_instance(instance: &str) -> String {
    instance.replace('#', "\\").to_ascii_uppercase()
}

/// Pure Windows topology classifier given the PnP instance path, optional
/// `DEVPKEY_Device_LocationPaths`, optional fallback root-hub devnode id, and
/// optional hub `EX`/`EX_V2` speed readings.
pub fn resolve_windows_camera_topology(
    instance_path: Option<&str>,
    location_paths: &[String],
    fallback_root_hub_id: Option<&str>,
    ex_speed: Option<u8>,
    ex_v2_flags: Option<u32>,
) -> CameraBusTopology {
    let Some(instance) = instance_path.map(str::trim).filter(|s| !s.is_empty()) else {
        return CameraBusTopology::Unknown;
    };
    let lower = instance.to_ascii_lowercase();
    if lower.starts_with("pci#")
        || lower.starts_with("pci\\")
        || lower.starts_with("swd#")
        || lower.starts_with("swd\\")
    {
        return CameraBusTopology::NonUsb;
    }
    if !(lower.starts_with("usb#") || lower.starts_with("usb\\")) {
        return CameraBusTopology::Unknown;
    }

    let (controller_id, port_path) = match parse_windows_location_paths(location_paths) {
        Some(parsed) => parsed,
        None => match fallback_root_hub_id
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(root) => (root.to_ascii_uppercase(), None),
            None => return CameraBusTopology::Unknown,
        },
    };
    let (side, link_speed_mbps) = classify_windows_usb_speed(ex_speed, ex_v2_flags);
    CameraBusTopology::Usb {
        controller_id,
        side,
        link_speed_mbps,
        port_path,
        root_hub: None,
    }
}

#[cfg(target_os = "windows")]
pub mod windows_cfgmgr {
    use super::{
        CameraBusTopology, resolve_windows_camera_topology, windows_devnode_id_from_instance,
    };
    use windows::Win32::Devices::DeviceAndDriverInstallation::{
        CM_GET_DEVICE_INTERFACE_LIST_PRESENT, CM_Get_DevNode_PropertyW, CM_Get_Device_IDW,
        CM_Get_Device_Interface_List_SizeW, CM_Get_Device_Interface_ListW, CM_Get_Parent,
        CM_LOCATE_DEVNODE_NORMAL, CM_Locate_DevNodeW, CR_SUCCESS,
    };
    use windows::Win32::Devices::Properties::{
        DEVPKEY_Device_Address, DEVPKEY_Device_LocationPaths, DEVPROP_TYPE_STRING_LIST,
        DEVPROP_TYPE_UINT32, DEVPROPTYPE,
    };
    use windows::Win32::Devices::Usb::{
        DeviceConnected, GUID_DEVINTERFACE_USB_HUB, IOCTL_USB_GET_NODE_CONNECTION_INFORMATION_EX,
        IOCTL_USB_GET_NODE_CONNECTION_INFORMATION_EX_V2, USB_NODE_CONNECTION_INFORMATION_EX,
        USB_NODE_CONNECTION_INFORMATION_EX_V2, USB_PROTOCOLS,
    };
    use windows::Win32::Foundation::{CloseHandle, GENERIC_WRITE, HANDLE};
    use windows::Win32::Storage::FileSystem::{
        CreateFileW, FILE_FLAGS_AND_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
    };
    use windows::Win32::System::IO::DeviceIoControl;
    use windows::core::PCWSTR;

    /// Reads one camera's USB topology off the open path (called during device
    /// arrival / enumeration to populate [`super::TopologyCache`]).
    pub fn read_windows_camera_topology(instance_path: &str) -> CameraBusTopology {
        let devnode_id = windows_devnode_id_from_instance(instance_path);
        let wide_id: Vec<u16> = devnode_id.encode_utf16().chain(Some(0)).collect();
        let mut devinst: u32 = 0;
        let located = unsafe {
            CM_Locate_DevNodeW(
                &raw mut devinst,
                PCWSTR(wide_id.as_ptr()),
                CM_LOCATE_DEVNODE_NORMAL,
            )
        };
        if located != CR_SUCCESS {
            return resolve_windows_camera_topology(Some(instance_path), &[], None, None, None);
        }

        let usb_devinst = if devnode_id.contains("&MI_") {
            parent_devinst(devinst).unwrap_or(devinst)
        } else {
            devinst
        };
        let mut location_paths = read_location_paths(devinst);
        if location_paths.is_empty() && usb_devinst != devinst {
            location_paths = read_location_paths(usb_devinst);
        }
        let hub_devinst = parent_devinst(usb_devinst);
        let port_number = read_u32_property(usb_devinst, &DEVPKEY_Device_Address);
        let fallback_root_hub = find_root_hub_id(usb_devinst);

        let (ex_speed, ex_v2_flags) = match (hub_devinst, port_number) {
            (Some(hub), Some(port)) if port > 0 => query_hub_port_speed(hub, port),
            _ => (None, None),
        };

        resolve_windows_camera_topology(
            Some(instance_path),
            &location_paths,
            fallback_root_hub.as_deref(),
            ex_speed,
            ex_v2_flags,
        )
    }

    fn parent_devinst(devinst: u32) -> Option<u32> {
        let mut parent: u32 = 0;
        let cr = unsafe { CM_Get_Parent(&raw mut parent, devinst, 0) };
        (cr == CR_SUCCESS && parent != 0).then_some(parent)
    }

    fn device_id_string(devinst: u32) -> Option<String> {
        let mut buf = vec![0u16; 512];
        let cr = unsafe { CM_Get_Device_IDW(devinst, &mut buf, 0) };
        if cr != CR_SUCCESS {
            return None;
        }
        let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        let text = String::from_utf16_lossy(&buf[..end]);
        (!text.is_empty()).then_some(text)
    }

    fn find_root_hub_id(mut devinst: u32) -> Option<String> {
        for _ in 0..10 {
            if let Some(id) = device_id_string(devinst)
                && id.to_ascii_uppercase().contains("ROOT_HUB")
            {
                return Some(id);
            }
            devinst = parent_devinst(devinst)?;
        }
        None
    }

    fn read_location_paths(devinst: u32) -> Vec<String> {
        let mut prop_type = DEVPROPTYPE(0);
        let mut size: u32 = 0;
        let _ = unsafe {
            CM_Get_DevNode_PropertyW(
                devinst,
                &DEVPKEY_Device_LocationPaths,
                &raw mut prop_type,
                None,
                &raw mut size,
                0,
            )
        };
        if size < 4 {
            return Vec::new();
        }
        let mut buf = vec![0u8; size as usize];
        let cr = unsafe {
            CM_Get_DevNode_PropertyW(
                devinst,
                &DEVPKEY_Device_LocationPaths,
                &raw mut prop_type,
                Some(buf.as_mut_ptr()),
                &raw mut size,
                0,
            )
        };
        if cr != CR_SUCCESS || prop_type != DEVPROP_TYPE_STRING_LIST {
            return Vec::new();
        }
        let units: Vec<u16> = buf[..size as usize]
            .chunks_exact(2)
            .map(|chunk| u16::from_le_bytes([chunk[0], chunk[1]]))
            .collect();
        units
            .split(|&u| u == 0)
            .filter(|slice| !slice.is_empty())
            .map(String::from_utf16_lossy)
            .collect()
    }

    fn read_u32_property(
        devinst: u32,
        key: &windows::Win32::Foundation::DEVPROPKEY,
    ) -> Option<u32> {
        let mut prop_type = DEVPROPTYPE(0);
        let mut value: u32 = 0;
        let mut size = std::mem::size_of::<u32>() as u32;
        let cr = unsafe {
            CM_Get_DevNode_PropertyW(
                devinst,
                key,
                &raw mut prop_type,
                Some((&raw mut value).cast::<u8>()),
                &raw mut size,
                0,
            )
        };
        (cr == CR_SUCCESS && prop_type == DEVPROP_TYPE_UINT32).then_some(value)
    }

    fn query_hub_port_speed(hub_devinst: u32, port_number: u32) -> (Option<u8>, Option<u32>) {
        let Some(hub_id) = device_id_string(hub_devinst) else {
            return (None, None);
        };
        let wide_hub_id: Vec<u16> = hub_id.encode_utf16().chain(Some(0)).collect();
        let mut len: u32 = 0;
        let cr = unsafe {
            CM_Get_Device_Interface_List_SizeW(
                &raw mut len,
                &GUID_DEVINTERFACE_USB_HUB,
                PCWSTR(wide_hub_id.as_ptr()),
                CM_GET_DEVICE_INTERFACE_LIST_PRESENT,
            )
        };
        if cr != CR_SUCCESS || len < 2 {
            return (None, None);
        }
        let mut iface_buf = vec![0u16; len as usize];
        let cr = unsafe {
            CM_Get_Device_Interface_ListW(
                &GUID_DEVINTERFACE_USB_HUB,
                PCWSTR(wide_hub_id.as_ptr()),
                &mut iface_buf,
                CM_GET_DEVICE_INTERFACE_LIST_PRESENT,
            )
        };
        if cr != CR_SUCCESS {
            return (None, None);
        }
        let end = iface_buf
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(iface_buf.len());
        if end == 0 {
            return (None, None);
        }
        let hub_path: Vec<u16> = iface_buf[..end].iter().copied().chain(Some(0)).collect();
        // Match Microsoft's USBView: open the hub interface with `GENERIC_WRITE`
        // for `IOCTL_USB_GET_NODE_CONNECTION_INFORMATION_EX[_V2]`, falling back
        // to query-only access (`0`) if `GENERIC_WRITE` is refused.
        let handle = unsafe {
            CreateFileW(
                PCWSTR(hub_path.as_ptr()),
                GENERIC_WRITE.0,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                None,
                OPEN_EXISTING,
                FILE_FLAGS_AND_ATTRIBUTES(0),
                None,
            )
            .or_else(|_| {
                CreateFileW(
                    PCWSTR(hub_path.as_ptr()),
                    0,
                    FILE_SHARE_READ | FILE_SHARE_WRITE,
                    None,
                    OPEN_EXISTING,
                    FILE_FLAGS_AND_ATTRIBUTES(0),
                    None,
                )
            })
        };
        let Ok(handle) = handle else {
            return (None, None);
        };
        let result = query_hub_handle(handle, port_number);
        let _ = unsafe { CloseHandle(handle) };
        result
    }

    fn query_hub_handle(handle: HANDLE, port_number: u32) -> (Option<u8>, Option<u32>) {
        // Reserve room beyond the 1-entry `PipeList` header so composite
        // UVC+UAC cameras with multiple open pipes do not fail with
        // `ERROR_MORE_DATA`.
        const EX_BUF_LEN: usize = 1024;
        const { assert!(EX_BUF_LEN >= std::mem::size_of::<USB_NODE_CONNECTION_INFORMATION_EX>()) };
        let mut ex_buf = [0u8; EX_BUF_LEN];
        let header = USB_NODE_CONNECTION_INFORMATION_EX {
            ConnectionIndex: port_number,
            ..Default::default()
        };
        // SAFETY: `EX_BUF_LEN >= size_of::<USB_NODE_CONNECTION_INFORMATION_EX>()`.
        unsafe {
            std::ptr::copy_nonoverlapping(
                (&raw const header).cast::<u8>(),
                ex_buf.as_mut_ptr(),
                std::mem::size_of::<USB_NODE_CONNECTION_INFORMATION_EX>(),
            );
        }
        let mut returned: u32 = 0;
        let ex_ok = unsafe {
            DeviceIoControl(
                handle,
                IOCTL_USB_GET_NODE_CONNECTION_INFORMATION_EX,
                Some(ex_buf.as_ptr().cast()),
                EX_BUF_LEN as u32,
                Some(ex_buf.as_mut_ptr().cast()),
                EX_BUF_LEN as u32,
                Some(&raw mut returned),
                None,
            )
            .is_ok()
        };
        let ex_speed = if ex_ok
            && (returned as usize)
                >= std::mem::offset_of!(USB_NODE_CONNECTION_INFORMATION_EX, PipeList)
        {
            // SAFETY: `ex_buf` is large enough for the packed header; read fields
            // unaligned and require `DeviceConnected` so an empty port (Speed=0)
            // is never misread as USB 1 Low Speed.
            let info_ex = unsafe {
                ex_buf
                    .as_ptr()
                    .cast::<USB_NODE_CONNECTION_INFORMATION_EX>()
                    .read_unaligned()
            };
            let (status, speed) = (info_ex.ConnectionStatus, info_ex.Speed);
            (status == DeviceConnected).then_some(speed)
        } else {
            None
        };

        let mut info_v2 = USB_NODE_CONNECTION_INFORMATION_EX_V2 {
            ConnectionIndex: port_number,
            Length: std::mem::size_of::<USB_NODE_CONNECTION_INFORMATION_EX_V2>() as u32,
            SupportedUsbProtocols: USB_PROTOCOLS { ul: 0x07 },
            ..Default::default()
        };
        let v2_ok = unsafe {
            DeviceIoControl(
                handle,
                IOCTL_USB_GET_NODE_CONNECTION_INFORMATION_EX_V2,
                Some((&raw const info_v2).cast()),
                std::mem::size_of::<USB_NODE_CONNECTION_INFORMATION_EX_V2>() as u32,
                Some((&raw mut info_v2).cast()),
                std::mem::size_of::<USB_NODE_CONNECTION_INFORMATION_EX_V2>() as u32,
                Some(&raw mut returned),
                None,
            )
            .is_ok()
        };
        // Read packed union field by value via unaligned copy.
        let ex_v2_flags = v2_ok.then(|| unsafe {
            let flags = (&raw const info_v2.Flags).read_unaligned();
            flags.ul
        });
        (ex_speed, ex_v2_flags)
    }
}

// ---------------------------------------------------------------------------
// Unit tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn webcam_modes() -> Vec<CameraModeSpec> {
        vec![
            CameraModeSpec {
                width: 1920,
                height: 1080,
                fps: 30,
                format: CameraPixelFormat::Mjpeg,
            },
            CameraModeSpec {
                width: 1280,
                height: 720,
                fps: 30,
                format: CameraPixelFormat::Mjpeg,
            },
            CameraModeSpec {
                width: 640,
                height: 480,
                fps: 30,
                format: CameraPixelFormat::Mjpeg,
            },
            CameraModeSpec {
                width: 1920,
                height: 1080,
                fps: 30,
                format: CameraPixelFormat::Yuyv,
            },
            CameraModeSpec {
                width: 1280,
                height: 720,
                fps: 30,
                format: CameraPixelFormat::Yuyv,
            },
            CameraModeSpec {
                width: 640,
                height: 360,
                fps: 30,
                format: CameraPixelFormat::Yuyv,
            },
        ]
    }

    fn usb2_topology(controller: &str) -> CameraBusTopology {
        CameraBusTopology::Usb {
            controller_id: controller.to_string(),
            side: UsbSide::Usb2,
            link_speed_mbps: Some(480),
            port_path: Some("1-2".to_string()),
            root_hub: Some("usb1".to_string()),
        }
    }

    fn usb3_topology(controller: &str, mbps: u32) -> CameraBusTopology {
        CameraBusTopology::Usb {
            controller_id: controller.to_string(),
            side: UsbSide::Usb3,
            link_speed_mbps: Some(mbps),
            port_path: Some("2-1".to_string()),
            root_hub: Some("usb2".to_string()),
        }
    }

    #[test]
    fn two_1080p30_mjpeg_cameras_fit_usb2_and_a_third_plans_at_720p() {
        let topo = usb2_topology("xhci-14");
        let modes = webcam_modes();

        // Camera 1 opens while cameras 2 and 3 are configured (25 Mbit/s each).
        let plan_1 = plan_camera_modes(&CameraPlanRequest {
            camera_id: "cam-1".into(),
            topology: topo.clone(),
            canvas: (1920, 1080),
            scene_box: None,
            crop_fraction: 1.0,
            target_fps: 30,
            available_modes: modes.clone(),
            bucket_peers: vec![
                BucketPeer {
                    camera_id: "cam-2".into(),
                    reserved_mbps: None,
                    full_mode_mbps: 110.0,
                },
                BucketPeer {
                    camera_id: "cam-3".into(),
                    reserved_mbps: None,
                    full_mode_mbps: 110.0,
                },
            ],
        });
        let PlannedCameraMode::Planned {
            rungs: rungs_1,
            reason: reason_1,
            ..
        } = plan_1
        else {
            panic!("expected Planned");
        };
        assert_eq!((rungs_1[0].width, rungs_1[0].height), (1920, 1080));
        assert_eq!(rungs_1[0].format, CameraPixelFormat::Mjpeg);
        assert_eq!(reason_1, None);

        // Camera 2 opens with cam-1 holding 110 and cam-3 configured (25): still 1080p30!
        let plan_2 = plan_camera_modes(&CameraPlanRequest {
            camera_id: "cam-2".into(),
            topology: topo.clone(),
            canvas: (1920, 1080),
            scene_box: None,
            crop_fraction: 1.0,
            target_fps: 30,
            available_modes: modes.clone(),
            bucket_peers: vec![
                BucketPeer {
                    camera_id: "cam-1".into(),
                    reserved_mbps: Some(110.0),
                    full_mode_mbps: 110.0,
                },
                BucketPeer {
                    camera_id: "cam-3".into(),
                    reserved_mbps: None,
                    full_mode_mbps: 110.0,
                },
            ],
        });
        let PlannedCameraMode::Planned {
            rungs: rungs_2,
            reason: reason_2,
            ..
        } = plan_2
        else {
            panic!("expected Planned");
        };
        assert_eq!((rungs_2[0].width, rungs_2[0].height), (1920, 1080));
        assert_eq!(reason_2, None);

        // Camera 3 opens with cam-1 and cam-2 holding 220 Mbit/s: planned at 720p30!
        let plan_3 = plan_camera_modes(&CameraPlanRequest {
            camera_id: "cam-3".into(),
            topology: topo,
            canvas: (1920, 1080),
            scene_box: None,
            crop_fraction: 1.0,
            target_fps: 30,
            available_modes: modes,
            bucket_peers: vec![
                BucketPeer {
                    camera_id: "cam-1".into(),
                    reserved_mbps: Some(110.0),
                    full_mode_mbps: 110.0,
                },
                BucketPeer {
                    camera_id: "cam-2".into(),
                    reserved_mbps: Some(110.0),
                    full_mode_mbps: 110.0,
                },
            ],
        });
        let PlannedCameraMode::Planned {
            rungs: rungs_3,
            reason: reason_3,
            full_mode,
            ..
        } = plan_3
        else {
            panic!("expected Planned");
        };
        // Per #3437 5-point rule: numbers alone never pre-lower the first try.
        // Rung 0 is full 1080p30 (reason None); real refusal steps down through
        // 720p30 and ends at the smallest useful compressed mode (640x480 here),
        // and running on a stepped-down rung reports UsbShared with full_mode.
        assert_eq!((rungs_3[0].width, rungs_3[0].height), (1920, 1080));
        assert_eq!(rungs_3[0].format, CameraPixelFormat::Mjpeg);
        assert_eq!((rungs_3[1].width, rungs_3[1].height), (1280, 720));
        assert_eq!((rungs_3[2].width, rungs_3[2].height), (640, 480));
        assert!(rungs_3.len() <= 1 + MAX_BUS_FULL_STEP_DOWNS);
        assert_eq!(full_mode.map(|m| (m.width, m.height)), Some((1920, 1080)));
        assert_eq!(reason_3, None);
        assert_eq!(
            usb_shared_reason_for_mode(
                &usb2_topology("xhci-14"),
                full_mode,
                rungs_3[1],
                &[
                    BucketPeer {
                        camera_id: "cam-1".into(),
                        reserved_mbps: Some(110.0),
                        full_mode_mbps: 110.0,
                    },
                    BucketPeer {
                        camera_id: "cam-2".into(),
                        reserved_mbps: Some(110.0),
                        full_mode_mbps: 110.0,
                    },
                ],
            ),
            Some(PoolCameraReason::UsbShared {
                other_camera_id: Some("cam-1".into()),
                suspected: false,
            })
        );
    }

    #[test]
    fn raw_yuyv_steps_down_below_480p_on_shared_usb2_refusal() {
        let raw_only = vec![
            CameraModeSpec {
                width: 1920,
                height: 1080,
                fps: 30,
                format: CameraPixelFormat::Yuyv,
            },
            CameraModeSpec {
                width: 1280,
                height: 720,
                fps: 30,
                format: CameraPixelFormat::Yuyv,
            },
            CameraModeSpec {
                width: 640,
                height: 480,
                fps: 30,
                format: CameraPixelFormat::Yuyv,
            },
            CameraModeSpec {
                width: 640,
                height: 360,
                fps: 30,
                format: CameraPixelFormat::Yuyv,
            },
        ];
        let plan = plan_camera_modes(&CameraPlanRequest {
            camera_id: "cam-2".into(),
            topology: usb2_topology("xhci-14"),
            canvas: (1920, 1080),
            scene_box: None,
            crop_fraction: 1.0,
            target_fps: 30,
            available_modes: raw_only,
            bucket_peers: vec![BucketPeer {
                camera_id: "cam-1".into(),
                reserved_mbps: Some(110.0),
                full_mode_mbps: 110.0,
            }],
        });
        let PlannedCameraMode::Planned { rungs, .. } = plan else {
            panic!("expected Planned");
        };
        // First try stays at today's normal pick; real refusal steps straight to <=480p raw.
        assert_eq!((rungs[0].width, rungs[0].height), (1920, 1080));
        assert!(rungs[1].short_side() <= 480, "got {:?}", rungs);
    }

    #[test]
    fn lone_camera_is_never_limited_or_refused_even_when_unknown_or_raw() {
        let capture_card_raw = vec![CameraModeSpec {
            width: 1920,
            height: 1080,
            fps: 30,
            format: CameraPixelFormat::Yuyv,
        }];
        for topology in [CameraBusTopology::Unknown, usb2_topology("xhci-14")] {
            let plan = plan_camera_modes(&CameraPlanRequest {
                camera_id: "cam-link".into(),
                topology,
                canvas: (1920, 1080),
                scene_box: None,
                crop_fraction: 1.0,
                target_fps: 30,
                available_modes: capture_card_raw.clone(),
                bucket_peers: Vec::new(),
            });
            let PlannedCameraMode::Unconstrained { preferred, .. } = plan else {
                panic!("lone camera must stay unconstrained: {plan:?}");
            };
            assert_eq!(preferred, Some(capture_card_raw[0]));
        }
    }

    #[test]
    fn macos_controller_separates_usb3_and_usb2_buckets_and_rates_420v_as_mjpeg_on_usb2_and_unknown()
     {
        let u2 = usb2_topology("xhci-14");
        let u3 = usb3_topology("xhci-14", 5_000);
        assert_ne!(u2.bucket_key(), u3.bucket_key());
        assert_eq!(u2.bucket_budget_mbps(), Some(USB2_BUCKET_BUDGET_MBPS));
        assert_eq!(u3.bucket_budget_mbps(), Some(USB3_5G_BUCKET_BUDGET_MBPS));

        // macOS `420v` 1080p30 on USB 2 and Unknown uses MJPEG estimate (110),
        // not raw NV12 (784), so two webcams fit on one Mac controller.
        let mac_420v = CameraModeSpec {
            width: 1920,
            height: 1080,
            fps: 30,
            format: CameraPixelFormat::MacOs420v,
        };
        assert_eq!(estimate_mode_bandwidth_mbps(mac_420v, UsbSide::Usb2), 110.0);
        assert_eq!(
            estimate_mode_bandwidth_mbps(mac_420v, UsbSide::Unknown),
            110.0
        );
        assert!(estimate_mode_bandwidth_mbps(mac_420v, UsbSide::Usb3) > 700.0);

        // macOS `IOUSBHostConnectionSpeed` mapping (G13dw #1) and `UsbLinkSpeed` precedence.
        assert_eq!(
            classify_macos_usb_speed(Some(480_000_000), Some(4)),
            (UsbSide::Usb2, Some(480))
        );
        assert_eq!(
            classify_macos_usb_speed(Some(5_000_000_000), Some(3)),
            (UsbSide::Usb3, Some(5_000))
        );
        assert_eq!(
            classify_macos_usb_speed(None, Some(0)),
            (UsbSide::Unknown, None)
        );
        assert_eq!(
            classify_macos_usb_speed(None, Some(1)),
            (UsbSide::Usb1, Some(12))
        );
        assert_eq!(
            classify_macos_usb_speed(None, Some(2)),
            (UsbSide::Usb1, Some(2))
        );
        assert_eq!(
            classify_macos_usb_speed(None, Some(3)),
            (UsbSide::Usb2, Some(480))
        );
        assert_eq!(
            classify_macos_usb_speed(None, Some(4)),
            (UsbSide::Usb3, Some(5_000))
        );
        assert_eq!(
            classify_macos_usb_speed(None, Some(5)),
            (UsbSide::Usb3, Some(10_000))
        );
        assert_eq!(
            classify_macos_usb_speed(None, Some(6)),
            (UsbSide::Usb3, Some(20_000))
        );

        // Dropped leading zeros on Apple silicon uniqueID.
        assert_eq!(
            parse_macos_usb_unique_id("0x1100000046d0825"),
            Some((0x0110_0000, 0x046d, 0x0825))
        );
        assert_eq!(
            parse_macos_usb_unique_id("0x14200000046d0825"),
            Some((0x1420_0000, 0x046d, 0x0825))
        );
    }

    #[test]
    fn windows_location_paths_and_ex_v2_speed_classification() {
        let paths = vec![
            "PCIROOT(0)#PCI(1400)#USBROOT(0)#USB(2)#USB(1)".to_string(),
            "ACPI(_SB_)#ACPI(PCI0)#ACPI(XHC_)#ACPI(RHUB)#ACPI(HS02)".to_string(),
        ];
        assert_eq!(
            parse_windows_location_paths(&paths),
            Some((
                "PCIROOT(0)#PCI(1400)#USBROOT(0)".to_string(),
                Some("USB(2)#USB(1)".to_string())
            ))
        );
        // EX=High + V2 SuperSpeed -> Usb3 (5000 Mbit/s conservative cap).
        assert_eq!(
            classify_windows_usb_speed(Some(2), Some(WIN_USB_V2_OPERATING_AT_SUPERSPEED_OR_HIGHER)),
            (UsbSide::Usb3, Some(5_000))
        );
        // EX=High + V2 succeeded with SS=0 -> Usb2.
        assert_eq!(
            classify_windows_usb_speed(Some(2), Some(0)),
            (UsbSide::Usb2, Some(480))
        );
        // EX=High + V2 failed -> Unknown (NOT Usb2!).
        assert_eq!(
            classify_windows_usb_speed(Some(2), None),
            (UsbSide::Unknown, None)
        );
        // EX=Full + V2 failed -> still Usb1 (unambiguous).
        assert_eq!(
            classify_windows_usb_speed(Some(1), None),
            (UsbSide::Usb1, Some(12))
        );
        // PCIe and SWD virtual cameras are NonUsb.
        assert_eq!(
            resolve_windows_camera_topology(
                Some(r"pci#ven_144d&dev_0001#4&1234"),
                &[],
                None,
                None,
                None
            ),
            CameraBusTopology::NonUsb
        );
    }

    #[test]
    fn shared_unknown_bucket_marks_suspected_on_step_down_and_full_bucket_never_refuses() {
        let modes = webcam_modes();
        let peer = vec![BucketPeer {
            camera_id: "cam-1".into(),
            reserved_mbps: Some(220.0),
            full_mode_mbps: 220.0,
        }];
        // Shared Unknown bucket: starts at full mode; once stepped down, names
        // no peer and marks suspected.
        let unknown = plan_camera_modes(&CameraPlanRequest {
            camera_id: "cam-2".into(),
            topology: CameraBusTopology::Unknown,
            canvas: (1920, 1080),
            scene_box: None,
            crop_fraction: 1.0,
            target_fps: 30,
            available_modes: modes.clone(),
            bucket_peers: peer.clone(),
        });
        let PlannedCameraMode::Planned {
            rungs,
            full_mode,
            reason,
            ..
        } = unknown
        else {
            panic!("expected Planned");
        };
        assert_eq!((rungs[0].width, rungs[0].height), (1920, 1080));
        assert_eq!((rungs[1].width, rungs[1].height), (1280, 720));
        assert_eq!(reason, None);
        assert_eq!(
            usb_shared_reason_for_mode(&CameraBusTopology::Unknown, full_mode, rungs[1], &peer),
            Some(PoolCameraReason::UsbShared {
                other_camera_id: None,
                suspected: true,
            })
        );

        // Known shared USB 2 bucket completely overcommitted on paper (275 Mbit/s):
        // numbers alone never refuse or lower the first try, and step-downs still
        // end at the smallest useful MJPEG mode (640x480).
        let full = plan_camera_modes(&CameraPlanRequest {
            camera_id: "cam-4".into(),
            topology: usb2_topology("xhci-14"),
            canvas: (1920, 1080),
            scene_box: None,
            crop_fraction: 1.0,
            target_fps: 30,
            available_modes: modes,
            bucket_peers: vec![BucketPeer {
                camera_id: "cam-1".into(),
                reserved_mbps: Some(275.0),
                full_mode_mbps: 275.0,
            }],
        });
        let PlannedCameraMode::Planned { rungs, .. } = full else {
            panic!("expected Planned");
        };
        assert_eq!((rungs[0].width, rungs[0].height), (1920, 1080));
        assert_eq!(
            (rungs.last().unwrap().width, rungs.last().unwrap().height),
            (640, 480)
        );
        assert_eq!(rungs.last().unwrap().format, CameraPixelFormat::Mjpeg);
    }

    #[test]
    fn effective_short_bucket_box_caps_pip_and_keeps_crop_headroom() {
        assert_eq!(
            effective_short_bucket_box((1920, 1080), Some((480, 270)), 1.0),
            (480, 270)
        );
        // Same inset with a 0.25 crop angle (4x close-up): keeps full 1080p headroom.
        assert_eq!(
            effective_short_bucket_box((1920, 1080), Some((480, 270)), 0.25),
            (1920, 1080)
        );
        // Numbers alone never pre-lower a PiP camera's first try before W148 calibration.
        let modes = webcam_modes();
        let pip = plan_camera_modes(&CameraPlanRequest {
            camera_id: "cam-pip".into(),
            topology: usb2_topology("xhci-14"),
            canvas: (1920, 1080),
            scene_box: Some((480, 270)),
            crop_fraction: 1.0,
            target_fps: 30,
            available_modes: modes.clone(),
            bucket_peers: vec![BucketPeer {
                camera_id: "cam-main".into(),
                reserved_mbps: Some(110.0),
                full_mode_mbps: 220.0,
            }],
        });
        let PlannedCameraMode::Planned {
            rungs: pip_rungs, ..
        } = pip
        else {
            panic!("expected Planned");
        };
        assert_eq!((pip_rungs[0].width, pip_rungs[0].height), (1920, 1080));

        // Same inset with a 0.25 crop angle (4x close-up): needs full 1080p headroom!
        let cropped = plan_camera_modes(&CameraPlanRequest {
            camera_id: "cam-crop".into(),
            topology: usb2_topology("xhci-14"),
            canvas: (1920, 1080),
            scene_box: Some((480, 270)),
            crop_fraction: 0.25,
            target_fps: 30,
            available_modes: modes,
            bucket_peers: vec![BucketPeer {
                camera_id: "cam-main".into(),
                reserved_mbps: Some(110.0),
                full_mode_mbps: 220.0,
            }],
        });
        let PlannedCameraMode::Planned {
            rungs: crop_rungs, ..
        } = cropped
        else {
            panic!("expected Planned");
        };
        assert_eq!((crop_rungs[0].width, crop_rungs[0].height), (1920, 1080));
    }

    #[test]
    fn failure_classifier_enforces_per_platform_rules_and_open_peer_requirement() {
        let peers = vec!["cam-1".to_string()];
        let usb2 = usb2_topology("xhci-14");

        // No open peer -> never bus-full.
        assert_eq!(
            classify_bus_full_start_failure(
                CameraStartFailureEvidence::LinuxStreamOnErrno(28),
                &usb2,
                &[]
            ),
            BusFailureAction::NotBusBandwidth
        );

        // Linux ENOSPC with open peer in known bucket -> StepDownOrUsbFull.
        assert_eq!(
            classify_bus_full_start_failure(
                CameraStartFailureEvidence::LinuxStreamOnErrno(28),
                &usb2,
                &peers
            ),
            BusFailureAction::StepDownOrUsbFull(PoolCameraReason::UsbFull {
                other_camera_ids: peers.clone(),
                suspected: false,
            })
        );
        // Linux EIO -> TryNextRungOnly (never UsbFull alone).
        assert_eq!(
            classify_bus_full_start_failure(
                CameraStartFailureEvidence::LinuxStreamOnErrno(5),
                &usb2,
                &peers
            ),
            BusFailureAction::TryNextRungOnly
        );

        // Windows ERROR_NO_SYSTEM_RESOURCES and MF_E_HW_MFT_FAILED_START_STREAMING -> UsbFull.
        for hr in [
            WIN32_ERROR_NO_SYSTEM_RESOURCES,
            MF_E_HW_MFT_FAILED_START_STREAMING,
        ] {
            assert_eq!(
                classify_bus_full_start_failure(
                    CameraStartFailureEvidence::Windows {
                        hresult: Some(hr),
                        stderr: "Could not run graph",
                    },
                    &usb2,
                    &peers
                ),
                BusFailureAction::StepDownOrUsbFull(PoolCameraReason::UsbFull {
                    other_camera_ids: peers.clone(),
                    suspected: false,
                })
            );
        }
        // Dropped 0xC00D3EA2 (device invalidated) is NEVER bus-full.
        assert_eq!(
            classify_bus_full_start_failure(
                CameraStartFailureEvidence::Windows {
                    hresult: Some(MF_E_VIDEO_RECORDING_DEVICE_INVALIDATED),
                    stderr: "0xc00d3ea2",
                },
                &usb2,
                &peers
            ),
            BusFailureAction::NotBusBandwidth
        );
        // Generic ERROR_GEN_FAILURE / "Could not run graph" in a known shared
        // USB bucket -> StepDownOrUsbFull with suspected = true (G13dw M4b
        // blocker 6: FFmpeg dshow prints only "Could not run graph" with no HR).
        assert_eq!(
            classify_bus_full_start_failure(
                CameraStartFailureEvidence::Windows {
                    hresult: Some(WIN32_ERROR_GEN_FAILURE),
                    stderr: "Could not run graph (device already in use?)",
                },
                &usb2,
                &peers
            ),
            BusFailureAction::StepDownOrUsbFull(PoolCameraReason::UsbFull {
                other_camera_ids: peers.clone(),
                suspected: true,
            })
        );
        assert_eq!(
            classify_bus_full_start_failure(
                CameraStartFailureEvidence::Windows {
                    hresult: None,
                    stderr: "Could not run graph (sometimes caused by a device already in use by other application)",
                },
                &usb2,
                &peers
            ),
            BusFailureAction::StepDownOrUsbFull(PoolCameraReason::UsbFull {
                other_camera_ids: peers.clone(),
                suspected: true,
            })
        );
        // Same error in an Unknown bucket -> TryNextRungOnly (no UsbFull claim).
        assert_eq!(
            classify_bus_full_start_failure(
                CameraStartFailureEvidence::Windows {
                    hresult: None,
                    stderr: "Could not run graph",
                },
                &CameraBusTopology::Unknown,
                &peers
            ),
            BusFailureAction::TryNextRungOnly
        );

        // macOS zero-frame warm-up -> UsbFull with suspected = true.
        assert_eq!(
            classify_bus_full_start_failure(
                CameraStartFailureEvidence::MacOsWarmupZeroFrames,
                &usb2,
                &peers
            ),
            BusFailureAction::StepDownOrUsbFull(PoolCameraReason::UsbFull {
                other_camera_ids: peers,
                suspected: true,
            })
        );
    }

    #[cfg(unix)]
    #[test]
    fn linux_sysfs_reads_root_hub_slowest_hub_speed_and_non_usb_devices() {
        let root = std::env::temp_dir().join(format!("videorc-topo-{}", uuid::Uuid::new_v4()));
        let sysfs_class = root.join("sys/class/video4linux");
        let dev = root.join("dev");
        std::fs::create_dir_all(&sysfs_class).unwrap();
        std::fs::create_dir_all(&dev).unwrap();

        // 10G camera behind a 5G hub on usb2 -> capped at slowest link (5,000 Mbit/s).
        let usb_root = root.join("sys/devices/pci0000:00/0000:00:14.0/usb2");
        let hub = usb_root.join("2-1");
        let cam = hub.join("2-1.2");
        let iface = cam.join("2-1.2:1.0");
        std::fs::create_dir_all(&iface).unwrap();
        std::fs::write(usb_root.join("speed"), "10000\n").unwrap();
        std::fs::write(hub.join("idVendor"), "0bda\n").unwrap();
        std::fs::write(hub.join("idProduct"), "0411\n").unwrap();
        std::fs::write(hub.join("speed"), "5000\n").unwrap();
        std::fs::write(cam.join("idVendor"), "046d\n").unwrap();
        std::fs::write(cam.join("idProduct"), "085e\n").unwrap();
        std::fs::write(cam.join("speed"), "10000\n").unwrap();

        let v0 = sysfs_class.join("video0");
        std::fs::create_dir_all(&v0).unwrap();
        std::os::unix::fs::symlink(&iface, v0.join("device")).unwrap();
        std::fs::write(dev.join("video0"), "").unwrap();

        // PCIe capture card (no usbN ancestor) -> NonUsb.
        let pcie = root.join("sys/devices/pci0000:00/0000:03:00.0");
        std::fs::create_dir_all(&pcie).unwrap();
        let v2 = sysfs_class.join("video2");
        std::fs::create_dir_all(&v2).unwrap();
        std::os::unix::fs::symlink(&pcie, v2.join("device")).unwrap();
        std::fs::write(dev.join("video2"), "").unwrap();

        let roots = SysfsTopologyRoots { sysfs_class };
        let usb_topo = read_linux_v4l2_topology(&roots, &dev.join("video0"));
        let pcie_topo = read_linux_v4l2_topology(&roots, &dev.join("video2"));
        let missing_topo = read_linux_v4l2_topology(&roots, &dev.join("video9"));
        let _ = std::fs::remove_dir_all(&root);

        assert_eq!(
            usb_topo,
            CameraBusTopology::Usb {
                controller_id: "0000:00:14.0".to_string(),
                side: UsbSide::Usb3,
                link_speed_mbps: Some(5_000),
                port_path: Some("2-1.2".to_string()),
                root_hub: Some("usb2".to_string()),
            }
        );
        assert_eq!(
            usb_topo.bucket_budget_mbps(),
            Some(USB3_5G_BUCKET_BUDGET_MBPS)
        );
        assert_eq!(pcie_topo, CameraBusTopology::NonUsb);
        assert_eq!(missing_topo, CameraBusTopology::Unknown);
    }

    #[test]
    fn reservation_table_tracks_revisions_per_slot_even_when_twin_id_changes() {
        let table = BucketReservationTable::new();
        let bucket = usb2_topology("xhci-14").bucket_key().unwrap();
        let rev0 = table.revision();
        table.reserve(101, "cam-1-legacy", bucket.clone(), 110.0, 110.0);
        // Same slot re-queried never counts itself as a peer, even if its id
        // changed when a twin arrived.
        assert!(table.open_peers_in_bucket(&bucket, 101).is_empty());
        let peers = table.open_peers_in_bucket(&bucket, 202);
        assert_eq!(peers.len(), 1);
        assert_eq!(peers[0].camera_id, "cam-1-legacy");
        assert_eq!(peers[0].reserved_mbps, Some(110.0));
        // Lowering slot 101 under its new twin id replaces the same slot entry
        // and bumps revision; releasing slot 101 bumps revision again.
        let rev1 = table.reserve(101, "cam-1~twin", bucket.clone(), 55.0, 110.0);
        assert!(rev1 > rev0);
        assert_eq!(table.open_peers_in_bucket(&bucket, 202).len(), 1);
        assert!(table.release(101));
        assert!(table.revision() > rev1);
        assert!(!table.has_reservation(101));
        assert!(table.open_peers_in_bucket(&bucket, 202).is_empty());
    }

    #[test]
    fn step_down_wire_json_matches_protocol_and_smallest_mjpeg_keeps_small_raw_escape() {
        let peers = vec![
            BucketPeer {
                camera_id: "cam-configured".into(),
                reserved_mbps: None,
                full_mode_mbps: 110.0,
            },
            BucketPeer {
                camera_id: "cam-open".into(),
                reserved_mbps: Some(275.0),
                full_mode_mbps: 275.0,
            },
        ];
        // A camera whose normal pick is 640x480 MJPEG (4:3 canvas) still gets
        // the strictly smaller 640x360 YUYV escape rung as step 1.
        let small_mjpeg_only = vec![
            CameraModeSpec {
                width: 640,
                height: 480,
                fps: 30,
                format: CameraPixelFormat::Mjpeg,
            },
            CameraModeSpec {
                width: 640,
                height: 360,
                fps: 30,
                format: CameraPixelFormat::Yuyv,
            },
        ];
        let small_plan = plan_camera_modes(&CameraPlanRequest {
            camera_id: "cam-4".into(),
            topology: usb2_topology("xhci-14"),
            canvas: (640, 480),
            scene_box: None,
            crop_fraction: 1.0,
            target_fps: 30,
            available_modes: small_mjpeg_only,
            bucket_peers: peers.clone(),
        });
        let PlannedCameraMode::Planned {
            rungs: small_rungs, ..
        } = small_plan
        else {
            panic!("expected Planned");
        };
        assert_eq!(small_rungs.len(), 2);
        assert_eq!(
            (
                small_rungs[0].width,
                small_rungs[0].height,
                small_rungs[0].format
            ),
            (640, 480, CameraPixelFormat::Mjpeg)
        );
        assert_eq!(
            (
                small_rungs[1].width,
                small_rungs[1].height,
                small_rungs[1].format
            ),
            (640, 360, CameraPixelFormat::Yuyv)
        );

        let plan = plan_camera_modes(&CameraPlanRequest {
            camera_id: "cam-4".into(),
            topology: usb2_topology("xhci-14"),
            canvas: (1920, 1080),
            scene_box: None,
            crop_fraction: 1.0,
            target_fps: 30,
            available_modes: webcam_modes(),
            bucket_peers: peers.clone(),
        });
        let PlannedCameraMode::Planned {
            rungs, full_mode, ..
        } = plan
        else {
            panic!("expected Planned");
        };
        // Step-down reason prefers the open peer over the unopened configured peer.
        let step_reason =
            usb_shared_reason_for_mode(&usb2_topology("xhci-14"), full_mode, rungs[1], &peers);
        assert_eq!(
            step_reason,
            Some(PoolCameraReason::UsbShared {
                other_camera_id: Some("cam-open".into()),
                suspected: false,
            })
        );
        // Wire shape matches crates/videorc-protocol/src/cameras.rs and probe schema.
        let reason_json = serde_json::to_value(step_reason.unwrap()).unwrap();
        assert_eq!(reason_json["code"], "usb-shared");
        assert_eq!(reason_json["otherCameraId"], "cam-open");
        assert!(reason_json.get("suspected").is_none());
        let mode: PoolCameraMode = full_mode.unwrap().into();
        assert_eq!(
            mode,
            PoolCameraMode {
                width: 1920,
                height: 1080,
                fps: 30
            }
        );
        let probe = usb2_topology("xhci-14").to_probe_usb_info().unwrap();
        assert_eq!(probe.controller, "xhci-14");
        assert_eq!(probe.speed_class, "usb2");
        assert!(CameraBusTopology::NonUsb.to_probe_usb_info().is_none());
    }

    #[test]
    fn macos_lone_camera_equal_size_yuvs_and_420v_keeps_caller_order_unchanged() {
        let yuvs = CameraModeSpec {
            width: 1920,
            height: 1080,
            fps: 30,
            format: CameraPixelFormat::Yuyv,
        };
        let v420 = CameraModeSpec {
            width: 1920,
            height: 1080,
            fps: 30,
            format: CameraPixelFormat::MacOs420v,
        };
        let first_yuvs = plan_camera_modes(&CameraPlanRequest {
            camera_id: "mac-cam".into(),
            topology: usb2_topology("xhci-14"),
            canvas: (1920, 1080),
            scene_box: None,
            crop_fraction: 1.0,
            target_fps: 30,
            available_modes: vec![yuvs, v420],
            bucket_peers: Vec::new(),
        });
        assert!(matches!(
            first_yuvs,
            PlannedCameraMode::Unconstrained {
                preferred: Some(mode),
                ..
            } if mode == yuvs
        ));

        let first_420v = plan_camera_modes(&CameraPlanRequest {
            camera_id: "mac-cam".into(),
            topology: usb2_topology("xhci-14"),
            canvas: (1920, 1080),
            scene_box: None,
            crop_fraction: 1.0,
            target_fps: 30,
            available_modes: vec![v420, yuvs],
            bucket_peers: Vec::new(),
        });
        assert!(matches!(
            first_420v,
            PlannedCameraMode::Unconstrained {
                preferred: Some(mode),
                ..
            } if mode == v420
        ));
    }

    #[test]
    fn known_controller_with_unknown_speed_and_usb3_zero_fit_behave_safely() {
        // Known controller + unknown speed (e.g. Windows hub EX_V2 refused or
        // macOS IOKit miss with valid locationID): joins controller's USB 2
        // bucket when shared, marks suspected = true, steps down without UsbFull.
        let known_ctrl_unknown_speed = CameraBusTopology::Usb {
            controller_id: "PCIROOT(0)#PCI(1400)#USBROOT(0)".into(),
            side: UsbSide::Unknown,
            link_speed_mbps: None,
            port_path: Some("USB(2)".into()),
            root_hub: None,
        };
        assert_eq!(
            known_ctrl_unknown_speed.bucket_key(),
            Some(UsbBucketKey {
                controller_id: "PCIROOT(0)#PCI(1400)#USBROOT(0)".into(),
                side: UsbSide::Usb2,
            })
        );
        assert!(!known_ctrl_unknown_speed.is_known_usb());

        let peer = vec![BucketPeer {
            camera_id: "cam-1".into(),
            reserved_mbps: Some(220.0),
            full_mode_mbps: 220.0,
        }];
        let plan = plan_camera_modes(&CameraPlanRequest {
            camera_id: "cam-2".into(),
            topology: known_ctrl_unknown_speed.clone(),
            canvas: (1920, 1080),
            scene_box: None,
            crop_fraction: 1.0,
            target_fps: 30,
            available_modes: webcam_modes(),
            bucket_peers: peer.clone(),
        });
        let PlannedCameraMode::Planned {
            rungs,
            full_mode,
            reason,
            ..
        } = plan
        else {
            panic!("expected Planned");
        };
        assert_eq!((rungs[0].width, rungs[0].height), (1920, 1080));
        assert_eq!((rungs[1].width, rungs[1].height), (1280, 720));
        assert_eq!(reason, None);
        assert_eq!(
            usb_shared_reason_for_mode(&known_ctrl_unknown_speed, full_mode, rungs[1], &peer),
            Some(PoolCameraReason::UsbShared {
                other_camera_id: Some("cam-1".into()),
                suspected: true,
            })
        );
        assert_eq!(
            classify_bus_full_start_failure(
                CameraStartFailureEvidence::Windows {
                    hresult: Some(WIN32_ERROR_NO_SYSTEM_RESOURCES),
                    stderr: "0x800705aa",
                },
                &known_ctrl_unknown_speed,
                &["cam-1".to_string()],
            ),
            BusFailureAction::TryNextRungOnly
        );

        // Shared USB 3 raw capture card: starts at 4K60, steps down to 1080p30 on refusal.
        let raw_4k = vec![
            CameraModeSpec {
                width: 3840,
                height: 2160,
                fps: 60,
                format: CameraPixelFormat::Yuyv,
            },
            CameraModeSpec {
                width: 1920,
                height: 1080,
                fps: 30,
                format: CameraPixelFormat::Yuyv,
            },
        ];
        let usb3_over = plan_camera_modes(&CameraPlanRequest {
            camera_id: "cam-card-2".into(),
            topology: usb3_topology("xhci-14", 5_000),
            canvas: (3840, 2160),
            scene_box: None,
            crop_fraction: 1.0,
            target_fps: 60,
            available_modes: raw_4k.clone(),
            bucket_peers: vec![BucketPeer {
                camera_id: "cam-card-1".into(),
                reserved_mbps: Some(2_750.0),
                full_mode_mbps: 2_750.0,
            }],
        });
        let PlannedCameraMode::Planned { rungs, .. } = usb3_over else {
            panic!("expected Planned");
        };
        assert_eq!(rungs[0], raw_4k[0]);
        assert_eq!(rungs[1], raw_4k[1]);

        // Unfilled TopologyCache returns Unknown immediately without blocking.
        let cache = TopologyCache::new();
        assert_eq!(
            cache.get_or_unknown("cam-missing"),
            CameraBusTopology::Unknown
        );
        assert_eq!(
            read_linux_v4l2_topology(
                &SysfsTopologyRoots::default(),
                Path::new(crate::srt_camera::SRT_CAMERA_ID),
            ),
            CameraBusTopology::NonUsb
        );
    }

    #[test]
    fn other_formats_are_excluded_and_step_downs_at_least_halve_rate() {
        // G13dw M4b blockers 1 & 2: C920-style mode list with H.264 (Other)
        // listed first plus intermediate resolutions (1600x896, 864x480, 800x448).
        let c920_modes = vec![
            CameraModeSpec {
                width: 1920,
                height: 1080,
                fps: 30,
                format: CameraPixelFormat::Other, // H.264
            },
            CameraModeSpec {
                width: 1600,
                height: 896,
                fps: 30,
                format: CameraPixelFormat::Other,
            },
            CameraModeSpec {
                width: 1280,
                height: 720,
                fps: 30,
                format: CameraPixelFormat::Other,
            },
            CameraModeSpec {
                width: 1920,
                height: 1080,
                fps: 30,
                format: CameraPixelFormat::Mjpeg,
            },
            CameraModeSpec {
                width: 1600,
                height: 896,
                fps: 30,
                format: CameraPixelFormat::Mjpeg,
            },
            CameraModeSpec {
                width: 1280,
                height: 720,
                fps: 30,
                format: CameraPixelFormat::Mjpeg,
            },
            CameraModeSpec {
                width: 960,
                height: 540,
                fps: 30,
                format: CameraPixelFormat::Mjpeg,
            },
            CameraModeSpec {
                width: 864,
                height: 480,
                fps: 30,
                format: CameraPixelFormat::Mjpeg,
            },
            CameraModeSpec {
                width: 800,
                height: 448,
                fps: 30,
                format: CameraPixelFormat::Mjpeg,
            },
            CameraModeSpec {
                width: 640,
                height: 480,
                fps: 30,
                format: CameraPixelFormat::Mjpeg,
            },
            CameraModeSpec {
                width: 640,
                height: 360,
                fps: 5,
                format: CameraPixelFormat::Mjpeg,
            },
            CameraModeSpec {
                width: 640,
                height: 360,
                fps: 30,
                format: CameraPixelFormat::Mjpeg,
            },
            CameraModeSpec {
                width: 432,
                height: 240,
                fps: 30,
                format: CameraPixelFormat::Mjpeg,
            },
            CameraModeSpec {
                width: 160,
                height: 90,
                fps: 30,
                format: CameraPixelFormat::Mjpeg,
            },
        ];

        let plan = plan_camera_modes(&CameraPlanRequest {
            camera_id: "cam-2".into(),
            topology: usb2_topology("xhci-14"),
            canvas: (1920, 1080),
            scene_box: None,
            crop_fraction: 1.0,
            target_fps: 30,
            available_modes: c920_modes.clone(),
            bucket_peers: vec![BucketPeer {
                camera_id: "cam-1".into(),
                reserved_mbps: Some(110.0),
                full_mode_mbps: 110.0,
            }],
        });
        let PlannedCameraMode::Planned { rungs, .. } = plan else {
            panic!("expected Planned");
        };
        assert!(
            rungs.iter().all(|m| m.format != CameraPixelFormat::Other),
            "H.264 / Other formats must never be planned: {rungs:?}"
        );
        // 1920x1080 (110) -> 1280x720 (55) -> 640x360 (smallest useful MJPEG):
        // skips 1600x896, 960x540, 864x480, 800x448 and always ends at 640x360
        // (G13dw #3437 point 1), never stepping down to 432x240 or 160x90.
        assert_eq!(rungs.len(), 3, "{rungs:?}");
        assert_eq!((rungs[0].width, rungs[0].height), (1920, 1080));
        assert_eq!((rungs[1].width, rungs[1].height), (1280, 720));
        assert_eq!(
            (rungs[2].width, rungs[2].height, rungs[2].fps),
            (640, 360, 30)
        );

        // Even when peers exhaust the nominal 280 Mbit/s budget on paper,
        // numbers alone never lower rung 0 or close the camera; step-downs
        // always end at 640x360 and never 432x240 or 160x90.
        let over_budget = plan_camera_modes(&CameraPlanRequest {
            camera_id: "cam-4".into(),
            topology: usb2_topology("xhci-14"),
            canvas: (1920, 1080),
            scene_box: None,
            crop_fraction: 1.0,
            target_fps: 30,
            available_modes: c920_modes,
            bucket_peers: vec![
                BucketPeer {
                    camera_id: "cam-1".into(),
                    reserved_mbps: Some(180.0),
                    full_mode_mbps: 180.0,
                },
                BucketPeer {
                    camera_id: "cam-2".into(),
                    reserved_mbps: Some(180.0),
                    full_mode_mbps: 180.0,
                },
            ],
        });
        let PlannedCameraMode::Planned { rungs, .. } = over_budget else {
            panic!("expected Planned");
        };
        assert_eq!((rungs[0].width, rungs[0].height), (1920, 1080));
        assert_eq!((rungs[1].width, rungs[1].height), (1280, 720));
        assert_eq!((rungs[2].width, rungs[2].height), (640, 360));
        assert_eq!(rungs.len(), 3);

        // Only if a camera advertises nothing >= 640x360 does it use a smaller mode.
        let tiny_only = plan_camera_modes(&CameraPlanRequest {
            camera_id: "cam-tiny".into(),
            topology: usb2_topology("xhci-14"),
            canvas: (1920, 1080),
            scene_box: None,
            crop_fraction: 1.0,
            target_fps: 30,
            available_modes: vec![CameraModeSpec {
                width: 320,
                height: 240,
                fps: 30,
                format: CameraPixelFormat::Mjpeg,
            }],
            bucket_peers: vec![BucketPeer {
                camera_id: "cam-1".into(),
                reserved_mbps: Some(280.0),
                full_mode_mbps: 180.0,
            }],
        });
        let PlannedCameraMode::Planned { rungs, .. } = tiny_only else {
            panic!("expected Planned");
        };
        assert_eq!((rungs[0].width, rungs[0].height), (320, 240));

        // Raw-only (YUYV) camera starts at normal first try and steps down to
        // small raw (320x180) on bus refusal without the 640x360 compressed floor
        // filtering it out (G13dw M4b recheck #2).
        let yuyv_only = plan_camera_modes(&CameraPlanRequest {
            camera_id: "cam-yuyv".into(),
            topology: usb2_topology("xhci-14"),
            canvas: (1920, 1080),
            scene_box: None,
            crop_fraction: 1.0,
            target_fps: 30,
            available_modes: vec![
                CameraModeSpec {
                    width: 640,
                    height: 360,
                    fps: 30,
                    format: CameraPixelFormat::Yuyv,
                },
                CameraModeSpec {
                    width: 320,
                    height: 180,
                    fps: 30,
                    format: CameraPixelFormat::Yuyv,
                },
            ],
            bucket_peers: vec![
                BucketPeer {
                    camera_id: "cam-1".into(),
                    reserved_mbps: Some(110.0),
                    full_mode_mbps: 110.0,
                },
                BucketPeer {
                    camera_id: "cam-2".into(),
                    reserved_mbps: Some(110.0),
                    full_mode_mbps: 110.0,
                },
            ],
        });
        let PlannedCameraMode::Planned { rungs, .. } = yuyv_only else {
            panic!("expected Planned");
        };
        assert_eq!(
            (rungs[0].width, rungs[0].height, rungs[0].format),
            (640, 360, CameraPixelFormat::Yuyv)
        );
        assert_eq!(
            (rungs[1].width, rungs[1].height, rungs[1].format),
            (320, 180, CameraPixelFormat::Yuyv)
        );

        // Camera with YUYV 720p and MJPEG 320x240 starts at normal first try
        // and steps straight to MJPEG 320x240 on bus refusal.
        let raw_hd_small_mjpeg = plan_camera_modes(&CameraPlanRequest {
            camera_id: "cam-mixed".into(),
            topology: usb2_topology("xhci-14"),
            canvas: (1920, 1080),
            scene_box: None,
            crop_fraction: 1.0,
            target_fps: 30,
            available_modes: vec![
                CameraModeSpec {
                    width: 1280,
                    height: 720,
                    fps: 30,
                    format: CameraPixelFormat::Yuyv,
                },
                CameraModeSpec {
                    width: 320,
                    height: 240,
                    fps: 30,
                    format: CameraPixelFormat::Mjpeg,
                },
            ],
            bucket_peers: vec![BucketPeer {
                camera_id: "cam-1".into(),
                reserved_mbps: Some(110.0),
                full_mode_mbps: 110.0,
            }],
        });
        let PlannedCameraMode::Planned { rungs, .. } = raw_hd_small_mjpeg else {
            panic!("expected Planned");
        };
        assert_eq!(
            (rungs[0].width, rungs[0].height, rungs[0].format),
            (1280, 720, CameraPixelFormat::Yuyv)
        );
        assert_eq!(
            (rungs[1].width, rungs[1].height, rungs[1].format),
            (320, 240, CameraPixelFormat::Mjpeg)
        );
    }

    #[test]
    fn provisional_rates_scaled_025x_to_4x_never_change_first_try_and_always_reach_smallest_useful_size()
     {
        // G13dw #3437 probe (adapted from ~/projects/w55/reviews/3437-probe.rs):
        // across 0.25x..4x uniform scales AND 2,000 randomized per-bracket wrong
        // MJPEG tables, rung 0 is always identical to the lone-camera pick,
        // the smallest useful compressed size (640x360) is always in the ladder,
        // and rungs never step up in pixels.
        struct ResetScales;
        impl Drop for ResetScales {
            fn drop(&mut self) {
                set_test_mjpeg_rate_scales(Vec::new());
            }
        }
        let _reset = ResetScales;

        let mode = |width, height, fps, format| CameraModeSpec {
            width,
            height,
            fps,
            format,
        };
        let c920 = vec![
            mode(1920, 1080, 30, CameraPixelFormat::Mjpeg),
            mode(1600, 896, 30, CameraPixelFormat::Mjpeg),
            mode(1280, 720, 30, CameraPixelFormat::Mjpeg),
            mode(1024, 576, 30, CameraPixelFormat::Mjpeg),
            mode(960, 720, 30, CameraPixelFormat::Mjpeg),
            mode(864, 480, 30, CameraPixelFormat::Mjpeg),
            mode(800, 600, 30, CameraPixelFormat::Mjpeg),
            mode(800, 448, 30, CameraPixelFormat::Mjpeg),
            mode(640, 480, 30, CameraPixelFormat::Mjpeg),
            mode(640, 360, 30, CameraPixelFormat::Mjpeg),
            mode(320, 240, 30, CameraPixelFormat::Mjpeg),
            mode(640, 480, 30, CameraPixelFormat::Yuyv),
            mode(640, 360, 30, CameraPixelFormat::Yuyv),
            mode(320, 240, 30, CameraPixelFormat::Yuyv),
        ];
        let c60 = vec![
            mode(1920, 1080, 60, CameraPixelFormat::Mjpeg),
            mode(1920, 1080, 30, CameraPixelFormat::Mjpeg),
            mode(1280, 720, 60, CameraPixelFormat::Mjpeg),
            mode(1280, 720, 30, CameraPixelFormat::Mjpeg),
            mode(640, 480, 60, CameraPixelFormat::Mjpeg),
            mode(640, 480, 30, CameraPixelFormat::Mjpeg),
            mode(640, 360, 30, CameraPixelFormat::Mjpeg),
        ];
        let brio = vec![
            mode(3840, 2160, 30, CameraPixelFormat::Mjpeg),
            mode(2560, 1440, 30, CameraPixelFormat::Mjpeg),
            mode(1920, 1080, 60, CameraPixelFormat::Mjpeg),
            mode(1920, 1080, 30, CameraPixelFormat::Mjpeg),
            mode(1600, 896, 30, CameraPixelFormat::Mjpeg),
            mode(1280, 720, 60, CameraPixelFormat::Mjpeg),
            mode(1280, 720, 30, CameraPixelFormat::Mjpeg),
            mode(960, 540, 30, CameraPixelFormat::Mjpeg),
            mode(640, 480, 30, CameraPixelFormat::Mjpeg),
            mode(640, 360, 30, CameraPixelFormat::Mjpeg),
            mode(640, 480, 30, CameraPixelFormat::Yuyv),
        ];
        let cameras = [
            ("c920", (1920, 1080), 30u32, c920),
            ("1080p60", (1920, 1080), 60u32, c60),
            ("4K/4K", (3840, 2160), 30u32, brio.clone()),
            ("4K/1080p", (1920, 1080), 30u32, brio),
        ];

        // Baseline unconstrained first try for each camera at 1.0x.
        let baselines: Vec<(CameraModeSpec, u64)> = cameras
            .iter()
            .map(|(_, canvas, fps, modes)| {
                let PlannedCameraMode::Unconstrained {
                    preferred: Some(first),
                    ..
                } = plan_camera_modes(&CameraPlanRequest {
                    camera_id: "baseline".into(),
                    topology: usb2_topology("xhci-14"),
                    canvas: *canvas,
                    scene_box: None,
                    crop_fraction: 1.0,
                    target_fps: *fps,
                    available_modes: modes.clone(),
                    bucket_peers: Vec::new(),
                })
                else {
                    panic!("expected Unconstrained baseline");
                };
                let smallest_useful = modes
                    .iter()
                    .filter(|m| {
                        m.format == CameraPixelFormat::Mjpeg
                            && m.long_side() >= MIN_USEFUL_LONG_SIDE
                            && m.short_side() >= MIN_USEFUL_SHORT_SIDE
                    })
                    .map(|m| m.pixels())
                    .min()
                    .unwrap();
                (first, smallest_useful)
            })
            .collect();

        // 1. Uniform scales 0.25x..4.0x across both ready-peer and open-peer setups.
        for factor in [0.25, 0.5, 1.0, 2.0, 4.0] {
            set_test_mjpeg_rate_scales(vec![(u64::MAX, factor)]);
            for ((label, canvas, fps, modes), &(expected_first, smallest_useful)) in
                cameras.iter().zip(&baselines)
            {
                for peer_reserved in [None, Some(110.0 * factor), Some(400.0)] {
                    let PlannedCameraMode::Planned { rungs, reason, .. } =
                        plan_camera_modes(&CameraPlanRequest {
                            camera_id: "cam".into(),
                            topology: usb2_topology("xhci-14"),
                            canvas: *canvas,
                            scene_box: None,
                            crop_fraction: 1.0,
                            target_fps: *fps,
                            available_modes: modes.clone(),
                            bucket_peers: vec![BucketPeer {
                                camera_id: "peer".into(),
                                reserved_mbps: peer_reserved,
                                full_mode_mbps: 110.0,
                            }],
                        })
                    else {
                        panic!("expected Planned");
                    };
                    assert_eq!(
                        rungs[0], expected_first,
                        "{label} at x{factor} changed first try"
                    );
                    assert_eq!(reason, None, "{label} at x{factor} pre-lowered");
                    assert!(
                        rungs.iter().any(|m| m.format == CameraPixelFormat::Mjpeg
                            && m.pixels() == smallest_useful),
                        "{label} at x{factor} skipped smallest useful size: {rungs:?}"
                    );
                    assert!(
                        !rungs.windows(2).any(|w| w[1].pixels() > w[0].pixels()),
                        "{label} at x{factor} stepped up: {rungs:?}"
                    );
                }
            }
        }

        // 2. Randomized per-bracket wrong tables (deterministic xorshift).
        const BRACKETS: [u64; 9] = [
            9_216_000,
            15_552_000,
            27_648_000,
            55_296_000,
            62_208_000,
            110_592_000,
            124_416_000,
            248_832_000,
            u64::MAX,
        ];
        let mut seed = 7u64;
        let mut next_unit = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % 10_000) as f64 / 10_000.0
        };
        for _ in 0..2_000 {
            let scales: Vec<(u64, f64)> = BRACKETS
                .iter()
                .map(|&limit| (limit, 0.25 * 16f64.powf(next_unit())))
                .collect();
            set_test_mjpeg_rate_scales(scales);
            let peer_mbps = next_unit() * 400.0;
            for ((label, canvas, fps, modes), &(expected_first, smallest_useful)) in
                cameras.iter().zip(&baselines)
            {
                let PlannedCameraMode::Planned { rungs, .. } =
                    plan_camera_modes(&CameraPlanRequest {
                        camera_id: "cam".into(),
                        topology: usb2_topology("xhci-14"),
                        canvas: *canvas,
                        scene_box: None,
                        crop_fraction: 1.0,
                        target_fps: *fps,
                        available_modes: modes.clone(),
                        bucket_peers: vec![BucketPeer {
                            camera_id: "peer".into(),
                            reserved_mbps: Some(peer_mbps),
                            full_mode_mbps: 110.0,
                        }],
                    })
                else {
                    panic!("expected Planned");
                };
                assert!(!rungs.is_empty());
                assert_eq!(rungs[0], expected_first, "{label} changed first try");
                assert!(
                    rungs
                        .iter()
                        .any(|m| m.format == CameraPixelFormat::Mjpeg
                            && m.pixels() == smallest_useful),
                    "{label} skipped smallest useful size: {rungs:?}"
                );
                assert!(
                    !rungs.windows(2).any(|w| w[1].pixels() > w[0].pixels()),
                    "{label} stepped up: {rungs:?}"
                );
            }
        }
    }

    #[test]
    fn failed_reservation_never_bumps_revision_and_stale_token_cannot_release_newer_session() {
        // G13dw M4b blocker 3 & note 2: two cameras failing before frame 1
        // must not wake each other in a loop; an old guard dropping late must
        // not release a newer session on the same slot.
        let table = Arc::new(BucketReservationTable::new());
        let topo = usb2_topology("xhci-14");
        let modes = vec![CameraModeSpec {
            width: 1280,
            height: 720,
            fps: 30,
            format: CameraPixelFormat::Mjpeg,
        }];

        let rev0 = table.revision();
        let (_, guard_a) = table.plan_and_reserve(
            1,
            "cam-a".into(),
            topo.clone(),
            (1280, 720),
            None,
            1.0,
            30,
            modes.clone(),
            vec![],
        );
        // Never delivered a frame -> drop must NOT bump revision.
        drop(guard_a);
        assert_eq!(table.revision(), rev0);
        assert!(!table.has_reservation(1));

        // Delivered a frame -> drop MUST bump revision.
        let (_, guard_b) = table.plan_and_reserve(
            2,
            "cam-b".into(),
            topo.clone(),
            (1280, 720),
            None,
            1.0,
            30,
            modes.clone(),
            vec![],
        );
        guard_b.as_ref().unwrap().mark_delivered();
        drop(guard_b);
        assert_eq!(table.revision(), rev0 + 1);

        // Stale token on slot 3 cannot release a newer reservation on slot 3.
        let (_, stale_guard) = table.plan_and_reserve(
            3,
            "cam-c-old".into(),
            topo.clone(),
            (1280, 720),
            None,
            1.0,
            30,
            modes.clone(),
            vec![],
        );
        let (_, fresh_guard) = table.plan_and_reserve(
            3,
            "cam-c-new".into(),
            topo,
            (1280, 720),
            None,
            1.0,
            30,
            modes,
            vec![],
        );
        fresh_guard.as_ref().unwrap().mark_delivered();
        let rev_before_stale_drop = table.revision();
        drop(stale_guard);
        assert!(table.has_reservation(3));
        assert_eq!(table.revision(), rev_before_stale_drop);
        drop(fresh_guard);
        assert!(!table.has_reservation(3));
        assert_eq!(table.revision(), rev_before_stale_drop + 1);
    }

    #[test]
    fn topology_cache_merge_preserves_transiently_missing_cameras() {
        // G13dw M4b note 5: a single listing missing a camera keeps its entry.
        let cache = TopologyCache::new();
        cache.merge(HashMap::from([
            ("cam-1".to_string(), usb2_topology("xhci-1")),
            ("cam-2".to_string(), usb3_topology("xhci-2", 5_000)),
        ]));
        cache.merge(HashMap::from([(
            "cam-1".to_string(),
            usb2_topology("xhci-1"),
        )]));
        assert_eq!(
            cache.get_or_unknown("cam-2"),
            usb3_topology("xhci-2", 5_000)
        );
    }
}
