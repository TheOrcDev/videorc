//! Linux cameras through V4L2 (L3 of `docs/linux-port-plan.md`).
//!
//! Discovery reads sysfs (`/sys/class/video4linux/videoN`) and keeps the
//! capture node of each device (`index == 0`; UVC cameras also expose a
//! metadata node at index 1 that cannot stream). The device path in the id
//! prefers the stable `/dev/v4l/by-id/*-video-index0` link, so a camera keeps
//! its identity when USB enumeration order changes. Native capture drains mmap
//! buffers to the latest frame. An owned FFmpeg child handles other formats
//! and failed native starts. Both publish to the preview camera frame store.
//!
//! Access needs `video` group membership; a node the user cannot open is
//! listed as permission-required with the fix named, never hidden.
// The id parser is reachable on every platform (a stored id resolves
// anywhere); discovery and capture are only called on Linux.
#![cfg_attr(not(any(test, target_os = "linux")), allow(dead_code))]

use std::path::{Path, PathBuf};

use crate::protocol::{Device, DeviceKind, DeviceStatus};

pub const LINUX_V4L2_CAMERA_PREFIX: &str = "camera:linux-v4l2:";

pub fn linux_v4l2_camera_id(device_path: &str) -> String {
    format!(
        "{LINUX_V4L2_CAMERA_PREFIX}{}",
        crate::audio::encode_hex(device_path.as_bytes())
    )
}

pub fn parse_linux_v4l2_camera_id(id: &str) -> Option<String> {
    let encoded = id.strip_prefix(LINUX_V4L2_CAMERA_PREFIX)?;
    let path = String::from_utf8(crate::audio::decode_hex(encoded)?).ok()?;
    path.starts_with("/dev/").then_some(path)
}

/// Where discovery looks; injectable so tests run against a fake tree.
#[derive(Debug, Clone)]
pub struct V4l2Roots {
    pub sysfs_class: PathBuf,
    pub dev: PathBuf,
    pub by_id: PathBuf,
    pub by_path: PathBuf,
}

impl Default for V4l2Roots {
    fn default() -> Self {
        Self {
            sysfs_class: PathBuf::from("/sys/class/video4linux"),
            dev: PathBuf::from("/dev"),
            by_id: PathBuf::from("/dev/v4l/by-id"),
            by_path: PathBuf::from("/dev/v4l/by-path"),
        }
    }
}

/// How an openable check turned out, so the row can name the fix.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NodeAccess {
    Ok,
    PermissionDenied,
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))] // only node_access reports it
    Missing,
}

#[cfg(target_os = "linux")]
pub fn node_access(path: &Path) -> NodeAccess {
    // Opening a V4L2 node does not start streaming, so this never contends
    // with a running capture.
    match std::fs::File::open(path) {
        Ok(_) => NodeAccess::Ok,
        Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => {
            NodeAccess::PermissionDenied
        }
        Err(_) => NodeAccess::Missing,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct V4l2UsbSysfsInfo {
    vendor: String,
    product: String,
    serial: Option<String>,
    usb_port: Option<String>,
}

struct DiscoveredV4l2Node {
    node: String,
    dev_path: PathBuf,
    name: String,
    by_id: Option<PathBuf>,
    by_path: Option<PathBuf>,
    usb: Option<V4l2UsbSysfsInfo>,
}

/// Reads the USB `(idVendor, idProduct, serial)` and USB bus-port name from a
/// V4L2 node's sysfs `device` hierarchy (`/sys/class/video4linux/videoN/device`).
fn read_usb_sysfs_info(sysfs_node: &Path) -> Option<V4l2UsbSysfsInfo> {
    let device_dir = sysfs_node.join("device");
    if !device_dir.exists() {
        return None;
    }
    let resolved = std::fs::canonicalize(&device_dir).unwrap_or(device_dir);
    let mut current = resolved.as_path();
    for _ in 0..4 {
        if let (Some(vendor), Some(product)) = (
            read_trimmed(&current.join("idVendor")).filter(|value| !value.is_empty()),
            read_trimmed(&current.join("idProduct")).filter(|value| !value.is_empty()),
        ) {
            let serial = read_trimmed(&current.join("serial")).filter(|value| !value.is_empty());
            let usb_port = current
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .filter(|name| looks_like_linux_usb_port(name));
            return Some(V4l2UsbSysfsInfo {
                vendor: vendor.to_ascii_lowercase(),
                product: product.to_ascii_lowercase(),
                serial,
                usb_port,
            });
        }
        let Some(parent) = current.parent() else {
            break;
        };
        current = parent;
    }
    None
}

fn looks_like_linux_usb_port(name: &str) -> bool {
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

/// Whether a group of USB V4L2 nodes sharing `(idVendor, idProduct)` or V4L2
/// card name must switch to `/dev/v4l/by-path` ids (plan 279 M1):
/// - Non-USB nodes (e.g. `v4l2loopback`) are never grouped here.
/// - Multiple nodes on the same physical USB device (same `usb_port`, e.g. a
///   laptop webcam exposing colour + IR capture nodes) are not twins: a group
///   must span at least two distinct physical USB devices.
/// - Any multi-device USB group where a member lacks `by-id`, lacks a USB
///   `serial`, or shares its `serial` with another physical USB device uses
///   `by-path` for every node in the group.
fn twin_group_needs_by_path(nodes: &[&DiscoveredV4l2Node]) -> bool {
    if nodes.len() < 2 {
        return false;
    }
    // Count distinct physical USB devices (by `usb_port` when available; nodes
    // sharing one `usb_port` are colour + IR interfaces on one physical webcam).
    let mut distinct_devices: std::collections::HashMap<Option<&str>, Option<&str>> =
        std::collections::HashMap::new();
    let mut unnamed_usb_count = 0usize;
    for node in nodes {
        let Some(usb) = node.usb.as_ref() else {
            return false;
        };
        if let Some(port) = usb.usb_port.as_deref() {
            distinct_devices
                .entry(Some(port))
                .or_insert(usb.serial.as_deref());
        } else {
            unnamed_usb_count += 1;
        }
    }
    let physical_device_count = distinct_devices.len() + unnamed_usb_count;
    if physical_device_count < 2 {
        return false;
    }

    let mut seen_serials_by_port: std::collections::HashMap<&str, Option<&str>> =
        std::collections::HashMap::new();
    for node in nodes {
        if node.by_id.is_none() {
            return true;
        }
        let Some(usb) = node.usb.as_ref() else {
            return false;
        };
        let Some(serial) = usb.serial.as_deref() else {
            return true;
        };
        match seen_serials_by_port.get(serial) {
            Some(prev_port) if *prev_port != usb.usb_port.as_deref() || usb.usb_port.is_none() => {
                return true;
            }
            None => {
                seen_serials_by_port.insert(serial, usb.usb_port.as_deref());
            }
            Some(_) => {}
        }
    }
    false
}

/// Whether the camera at `index` shares its `by-id` link with another USB
/// camera that is plugged in now: udev builds the link from the model and the
/// serial, so two devices with the same ones (or with no serial) fight for it.
fn shares_by_id_link(nodes: &[DiscoveredV4l2Node], index: usize) -> bool {
    let Some(own) = nodes[index].usb.as_ref() else {
        return false;
    };
    nodes.iter().enumerate().any(|(other, node)| {
        other != index
            && node.usb.as_ref().is_some_and(|usb| {
                usb.vendor == own.vendor
                    && usb.product == own.product
                    && usb.serial == own.serial
                    && (usb.usb_port.is_none() || usb.usb_port != own.usb_port)
            })
    })
}

/// In-run identity memory for Linux V4L2 USB cameras (plan 279 M1):
/// - Once a physical camera (`by_path`) was listed under its `by-path` id in
///   this run, it keeps that id even if its twin is unplugged.
/// - Each USB port (`by_path_key`) remembers at most ONE `by-id` link it owned
///   while alone in this run (`port_by_id_owner`); plugging a different camera
///   into that port drops the old owner and sticky id immediately so a swapped
///   camera never inherits the previous camera's `by-id`.
#[derive(Debug, Default)]
pub struct LinuxCameraStickyIds {
    sticky_by_path: std::collections::HashMap<String, String>,
    /// Physical port `by_path_key` -> the single `by-id` camera id it owned
    /// while alone in this run.
    port_by_id_owner: std::collections::HashMap<String, String>,
    /// Last seen V4L2 card name per `by_path_key` so swapping a different
    /// camera into the same USB port clears stale sticky/owner entries.
    port_card_name: std::collections::HashMap<String, String>,
    /// `by-id` camera ids that two cameras answered to at once in this run
    /// (plan 279 M2b). Such an id never names one camera again: a camera found
    /// alone under it later may be either one, so it goes by its USB port, and
    /// the camera that had the id stays missing until its own port is back.
    shared_by_id: std::collections::HashSet<String>,
    current_aliases: std::collections::HashMap<String, String>,
}

#[cfg(unix)]
impl LinuxCameraStickyIds {
    pub(crate) fn alternate_id_for(&self, camera_id: &str) -> Option<String> {
        self.current_aliases.get(camera_id).cloned()
    }

    fn owner_by_path_for_by_id(&self, by_id_id: &str) -> Option<&str> {
        self.port_by_id_owner
            .iter()
            .find_map(|(port_path, owned_by_id)| {
                (owned_by_id == by_id_id).then_some(port_path.as_str())
            })
    }
}

#[cfg(target_os = "linux")]
fn linux_camera_sticky_ids() -> &'static std::sync::Mutex<LinuxCameraStickyIds> {
    static STATE: std::sync::OnceLock<std::sync::Mutex<LinuxCameraStickyIds>> =
        std::sync::OnceLock::new();
    STATE.get_or_init(|| std::sync::Mutex::new(LinuxCameraStickyIds::default()))
}

/// Resolves a Linux V4L2 device path (such as a `/dev/v4l/by-id/...` link) to
/// its stable physical `/dev/v4l/by-path/...` link so an on-air camera stays
/// bound to its physical USB port even if a twin plugs in and udev rewrites
/// the shared `by-id` symlink to the new twin (plan 279 M1). `None` for a
/// `by-id` link that two cameras shared in this run when no port is known to
/// have had it: the link may be either camera (plan 279 M2b).
#[cfg(unix)]
pub fn resolve_linux_v4l2_running_path_with_state(
    roots: &V4l2Roots,
    device_path: &str,
    state: &LinuxCameraStickyIds,
) -> Option<String> {
    if device_path.contains("/by-path/") {
        return Some(device_path.to_string());
    }
    let camera_id = linux_v4l2_camera_id(device_path);
    if let Some(owned_by_path) = state.owner_by_path_for_by_id(&camera_id) {
        return Some(owned_by_path.to_string());
    }
    if state.shared_by_id.contains(&camera_id) {
        return None;
    }
    if let Ok(resolved) = std::fs::canonicalize(device_path)
        && let Some(node) = resolved.file_name().and_then(|name| name.to_str())
        && let Some(by_path) = stable_path_for(&roots.by_path, node)
    {
        return Some(by_path.to_string_lossy().into_owned());
    }
    Some(device_path.to_string())
}

/// Production Linux helper for pinning a running camera's `by-id` path to its
/// physical `by-path` link.
#[cfg(target_os = "linux")]
pub fn resolve_linux_v4l2_running_path(device_path: &str) -> Option<String> {
    let state = linux_camera_sticky_ids()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    resolve_linux_v4l2_running_path_with_state(&V4l2Roots::default(), device_path, &state)
}

/// Alternate camera id (`by-id <-> by-path`) for `camera_id` from the latest
/// Linux enumeration, so per-camera settings survive twin plug/unplug.
#[cfg(target_os = "linux")]
pub(crate) fn linux_camera_alternate_id_for(camera_id: &str) -> Option<String> {
    linux_camera_sticky_ids()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .alternate_id_for(camera_id)
}

/// Production Linux entry point using process-wide sticky camera ids.
#[cfg(target_os = "linux")]
pub fn list_v4l2_cameras_sticky(
    roots: &V4l2Roots,
    access: impl Fn(&Path) -> NodeAccess,
) -> Vec<Device> {
    let mut state = linux_camera_sticky_ids()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    list_v4l2_cameras_with_state(roots, access, &mut state)
}

/// Camera rows for every V4L2 capture node under `roots` (stateless, tests).
#[cfg(test)]
pub fn list_v4l2_cameras(roots: &V4l2Roots, access: impl Fn(&Path) -> NodeAccess) -> Vec<Device> {
    let mut state = LinuxCameraStickyIds::default();
    list_v4l2_cameras_with_state(roots, access, &mut state)
}

/// Camera rows for every V4L2 capture node under `roots`, updating in-run
/// sticky ids and `alternate_id` aliases across twin plug/unplug.
pub fn list_v4l2_cameras_with_state(
    roots: &V4l2Roots,
    access: impl Fn(&Path) -> NodeAccess,
    state: &mut LinuxCameraStickyIds,
) -> Vec<Device> {
    let Ok(entries) = std::fs::read_dir(&roots.sysfs_class) else {
        return Vec::new();
    };
    let mut nodes = entries
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let node = entry.file_name().to_string_lossy().into_owned();
            let number = node.strip_prefix("video")?.parse::<u32>().ok()?;
            let sysfs = entry.path();
            let index = read_trimmed(&sysfs.join("index")).unwrap_or_else(|| "0".to_string());
            (index == "0").then_some((number, node, sysfs))
        })
        .collect::<Vec<_>>();
    nodes.sort_by_key(|(number, ..)| *number);

    let discovered: Vec<DiscoveredV4l2Node> = nodes
        .into_iter()
        .filter_map(|(_, node, sysfs)| {
            let dev_path = roots.dev.join(&node);
            let name = read_trimmed(&sysfs.join("name"))
                .map(|name| name.trim_end_matches(':').trim().to_string())
                .filter(|name| !name.is_empty())
                .unwrap_or_else(|| node.clone());
            // Plan 214 A5: never list Videorc Camera (the loopback device,
            // by its card_label) as a source of itself.
            if crate::virtual_camera::is_videorc_camera_linux(&name) {
                return None;
            }
            let by_id = stable_path_for(&roots.by_id, &node);
            let by_path = stable_path_for(&roots.by_path, &node);
            let usb = read_usb_sysfs_info(&sysfs);
            Some(DiscoveredV4l2Node {
                node,
                dev_path,
                name,
                by_id,
                by_path,
                usb,
            })
        })
        .collect();

    // Only USB devices participate in twin-to-by-path detection (non-USB
    // devices such as v4l2loopback have no by-path links and stay available).
    let mut use_by_path = vec![false; discovered.len()];
    let mut by_usb_vid_pid: std::collections::HashMap<(&str, &str), Vec<usize>> =
        std::collections::HashMap::new();
    let mut by_usb_card_name: std::collections::HashMap<&str, Vec<usize>> =
        std::collections::HashMap::new();
    for (index, node) in discovered.iter().enumerate() {
        if let Some(usb) = node.usb.as_ref() {
            by_usb_vid_pid
                .entry((usb.vendor.as_str(), usb.product.as_str()))
                .or_default()
                .push(index);
            by_usb_card_name
                .entry(node.name.as_str())
                .or_default()
                .push(index);
        }
    }
    for indices in by_usb_vid_pid.values().chain(by_usb_card_name.values()) {
        let group: Vec<&DiscoveredV4l2Node> = indices.iter().map(|&idx| &discovered[idx]).collect();
        if twin_group_needs_by_path(&group) {
            for &idx in indices {
                use_by_path[idx] = true;
            }
        }
    }

    let shares_by_id: Vec<bool> = (0..discovered.len())
        .map(|index| shares_by_id_link(&discovered, index))
        .collect();

    state.current_aliases.clear();
    discovered
        .into_iter()
        .zip(use_by_path.into_iter().zip(shares_by_id))
        .map(|(entry, (is_twin_by_path, shares_by_id))| {
            let port_suffix = entry
                .usb
                .as_ref()
                .and_then(|usb| usb.usb_port.as_deref())
                .map(|port| format!(" · USB {port}"))
                .unwrap_or_default();
            let by_path_key = entry
                .by_path
                .as_ref()
                .map(|path| path.to_string_lossy().into_owned());
            let by_path_id = by_path_key.as_deref().map(linux_v4l2_camera_id);
            let by_id_id = entry
                .by_id
                .as_ref()
                .map(|path| linux_v4l2_camera_id(&path.to_string_lossy()));

            if let Some(by_id_id) = by_id_id.as_ref().filter(|_| shares_by_id) {
                state.shared_by_id.insert(by_id_id.clone());
            }
            let shared_earlier = by_id_id
                .as_ref()
                .is_some_and(|by_id_id| state.shared_by_id.contains(by_id_id));
            if is_twin_by_path || shared_earlier {
                if let (Some(by_path_key), Some(by_path_id)) = (by_path_key, by_path_id) {
                    // If a different camera replaced what was previously in
                    // this USB port, drop the old port owner first.
                    let other_model = state
                        .port_card_name
                        .get(&by_path_key)
                        .is_some_and(|prev| prev != &entry.name);
                    let other_link = by_id_id.is_some()
                        && state
                            .port_by_id_owner
                            .get(&by_path_key)
                            .is_some_and(|prev| Some(prev) != by_id_id.as_ref());
                    if other_model || other_link {
                        state.port_by_id_owner.remove(&by_path_key);
                    }
                    state
                        .port_card_name
                        .insert(by_path_key.clone(), entry.name.clone());
                    state
                        .sticky_by_path
                        .insert(by_path_key.clone(), by_path_id.clone());
                    // Only the twin that previously held a `by-id` link alone
                    // in this port carries that `by-id` as its alternate_id.
                    let alternate_id = state.port_by_id_owner.get(&by_path_key).cloned();
                    if let Some(alt) = alternate_id.as_deref() {
                        if shares_by_id {
                            state.shared_by_id.insert(alt.to_string());
                        }
                        state
                            .current_aliases
                            .insert(by_path_id.clone(), alt.to_string());
                        state
                            .current_aliases
                            .insert(alt.to_string(), by_path_id.clone());
                    }
                    let (status, detail) = v4l2_node_status_detail(
                        &entry.dev_path,
                        &port_suffix,
                        access(&entry.dev_path),
                    );
                    return Device {
                        app: None,
                        window_title: None,
                        display_uuid: None,
                        alternate_id,
                        builtin: None,
                        only_known_display: None,
                        id: by_path_id,
                        name: entry.name,
                        kind: DeviceKind::Camera,
                        status,
                        detail: Some(detail),
                        width: None,
                        height: None,
                    };
                }
                // USB twins without a `/dev/v4l/by-path` link cannot be told
                // apart stably across boots or replugs: refuse rather than
                // falling back to an unstable `/dev/videoN` (plan 279 M1).
                return Device {
                    app: None,
                    window_title: None,
                    display_uuid: None,
                    alternate_id: None,
                    builtin: None,
                    only_known_display: None,
                    id: format!(
                        "camera:linux-v4l2-ambiguous:{}",
                        crate::audio::encode_hex(entry.node.as_bytes())
                    ),
                    name: entry.name,
                    kind: DeviceKind::Camera,
                    status: DeviceStatus::Unavailable,
                    detail: Some(format!(
                        "Two identical cameras could not be told apart by USB port (no /dev/v4l/by-path link for {}). Plug it into another USB port or reconnect it.",
                        entry.dev_path.display()
                    )),
                    width: None,
                    height: None,
                };
            }

            let default_id = by_id_id
                .clone()
                .unwrap_or_else(|| linux_v4l2_camera_id(&entry.dev_path.to_string_lossy()));
            let (id, alternate_id) = match (by_path_key, by_path_id) {
                (Some(path_key), Some(path_id)) => {
                    let camera_changed_in_port = state
                        .port_card_name
                        .get(&path_key)
                        .is_some_and(|prev| prev != &entry.name)
                        || (by_id_id.is_some()
                            && state
                                .port_by_id_owner
                                .get(&path_key)
                                .is_some_and(|prev| Some(prev) != by_id_id.as_ref()));
                    if camera_changed_in_port {
                        state.sticky_by_path.remove(&path_key);
                        state.port_by_id_owner.remove(&path_key);
                    }
                    state
                        .port_card_name
                        .insert(path_key.clone(), entry.name.clone());
                    if let Some(sticky) = state.sticky_by_path.get(&path_key).cloned() {
                        // Only advertise `default_id` as an alternate when THIS
                        // port owned `default_id` earlier in this run (never
                        // let twin 2 steal twin 1's `by-id` when twin 1 unplugs).
                        let owned_by_this_port = state
                            .port_by_id_owner
                            .get(&path_key)
                            .is_some_and(|owned| owned == &default_id);
                        let alt = (owned_by_this_port && default_id != sticky)
                            .then_some(default_id);
                        (sticky, alt)
                    } else {
                        if let Some(ref owned_by_id) = by_id_id {
                            // Keep one owner per port and per by-id.
                            state
                                .port_by_id_owner
                                .retain(|_, existing_id| existing_id != owned_by_id);
                            state
                                .port_by_id_owner
                                .insert(path_key, owned_by_id.clone());
                        }
                        let alt = (path_id != default_id).then_some(path_id);
                        (default_id, alt)
                    }
                }
                _ => (default_id, None),
            };
            if let Some(alt) = alternate_id.as_deref() {
                state.current_aliases.insert(id.clone(), alt.to_string());
                state.current_aliases.insert(alt.to_string(), id.clone());
            }
            let (status, detail) =
                v4l2_node_status_detail(&entry.dev_path, &port_suffix, access(&entry.dev_path));
            Device {
                app: None,
                window_title: None,
                display_uuid: None,
                alternate_id,
                builtin: None,
                only_known_display: None,
                id,
                name: entry.name,
                kind: DeviceKind::Camera,
                status,
                detail: Some(detail),
                width: None,
                height: None,
            }
        })
        .collect()
}

fn v4l2_node_status_detail(
    dev_path: &Path,
    port_suffix: &str,
    access: NodeAccess,
) -> (DeviceStatus, String) {
    match access {
        NodeAccess::Ok => (
            DeviceStatus::Available,
            format!("V4L2 {}{port_suffix}", dev_path.display()),
        ),
        NodeAccess::PermissionDenied => (
            DeviceStatus::PermissionRequired,
            format!(
                "Cannot open {}: add your user to the `video` group (sudo usermod -aG video $USER) and log in again.",
                dev_path.display()
            ),
        ),
        NodeAccess::Missing => (
            DeviceStatus::Unavailable,
            format!(
                "{} is listed in sysfs but cannot be opened.",
                dev_path.display()
            ),
        ),
    }
}

/// The `/dev/v4l/by-id` or `/dev/v4l/by-path` link that resolves to `node` (e.g. `video0`).
fn stable_path_for(links_dir: &Path, node: &str) -> Option<PathBuf> {
    let mut links = std::fs::read_dir(links_dir)
        .ok()?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|link| {
            std::fs::read_link(link)
                .ok()
                .and_then(|target| target.file_name().map(|name| name == node))
                .unwrap_or(false)
        })
        .collect::<Vec<_>>();
    links.sort();
    links.into_iter().next()
}

fn read_trimmed(path: &Path) -> Option<String> {
    std::fs::read_to_string(path)
        .ok()
        .map(|value| value.trim().to_string())
}

/// One capture mode a V4L2 node advertises: a pixel format at one size,
/// with the frame-rate range the driver lists for it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct V4l2Mode {
    pub fourcc: u32,
    pub width: u32,
    pub height: u32,
    pub min_fps: f64,
    pub max_fps: f64,
}

/// A V4L2 fourcc (`v4l2_fourcc(a, b, c, d)` is little-endian).
pub const fn fourcc(code: &[u8; 4]) -> u32 {
    u32::from_le_bytes(*code)
}

const FOURCC_MJPG: u32 = fourcc(b"MJPG");
const FOURCC_JPEG: u32 = fourcc(b"JPEG");
const FOURCC_NV12: u32 = fourcc(b"NV12");
const FOURCC_YU12: u32 = fourcc(b"YU12");
const FOURCC_YUYV: u32 = fourcc(b"YUYV");
const FOURCC_UYVY: u32 = fourcc(b"UYVY");

/// The fourcc as Health shows it (`NV12`, `MJPG`, `YUYV`).
pub fn fourcc_label(code: u32) -> String {
    String::from_utf8_lossy(&code.to_le_bytes())
        .trim_end_matches([' ', '\0'])
        .to_string()
}

/// FFmpeg's `-input_format` name for the formats Videorc asks for by name.
/// Anything else (H.264, Bayer, vendor formats) is never chosen: it is
/// either a heavy decode or a conversion FFmpeg's V4L2 input lacks.
pub fn ffmpeg_input_format(code: u32) -> Option<&'static str> {
    match code {
        FOURCC_MJPG | FOURCC_JPEG => Some("mjpeg"),
        FOURCC_NV12 => Some("nv12"),
        FOURCC_YU12 => Some("yuv420p"),
        FOURCC_YUYV => Some("yuyv422"),
        FOURCC_UYVY => Some("uyvy422"),
        _ => None,
    }
}

/// Above this many pixels a USB camera's raw modes usually starve the bus
/// (1080p YUYV runs at 5 fps on USB 2), so MJPEG wins; at or below it raw
/// wins, because it skips a JPEG decode.
const MJPEG_PREFERRED_ABOVE_PIXELS: u64 = 1280 * 720;

fn format_rank(code: u32, pixels: u64) -> u8 {
    let raw_rank = match code {
        FOURCC_NV12 => 0,
        FOURCC_YU12 => 1,
        FOURCC_YUYV => 2,
        FOURCC_UYVY => 3,
        _ => 4,
    };
    let compressed = matches!(code, FOURCC_MJPG | FOURCC_JPEG);
    match (pixels > MJPEG_PREFERRED_ABOVE_PIXELS, compressed) {
        (true, true) => 0,
        (true, false) => 1 + raw_rank,
        (false, false) => raw_rank,
        (false, true) => 5,
    }
}

fn mode_reaches(mode: &V4l2Mode, fps: u32) -> bool {
    // 29.97 counts as 30.
    mode.max_fps + 0.5 >= f64::from(fps)
}

/// The camera's own mode for a session: one that reaches the session rate;
/// one within the canvas's long side before any bigger one (Linux scales a
/// bigger mode down on the CPU, so a 1080p canvas keeps a 720p mode over 4K,
/// as it always has, and a 1080x1920 canvas a 1080p mode over a 4:3
/// 2592x1944 one); the most canvas-shaped picture once captured (the rule
/// every platform shares, `camera_capture::camera_mode_usable_pixels`: a
/// portrait canvas takes a 4:3 1920x1440 over 1920x1080); then the fewest
/// pixels, then the format the cost rule above prefers. The compositor
/// scales the result, so the camera is never asked for more than it has.
pub fn choose_v4l2_mode(modes: &[V4l2Mode], target: (u32, u32), fps: u32) -> Option<V4l2Mode> {
    modes
        .iter()
        .filter(|mode| ffmpeg_input_format(mode.fourcc).is_some())
        .filter(|mode| mode.width > 0 && mode.height > 0)
        .min_by(|a, b| {
            let pixels = |mode: &V4l2Mode| u64::from(mode.width) * u64::from(mode.height);
            let usable = |mode: &V4l2Mode| {
                crate::camera_capture::camera_mode_usable_pixels(target, mode.width, mode.height)
            };
            let oversized = |mode: &V4l2Mode| {
                crate::camera_capture::camera_mode_is_oversized(target, mode.width, mode.height)
            };
            mode_reaches(b, fps)
                .cmp(&mode_reaches(a, fps))
                .then_with(|| {
                    if mode_reaches(a, fps) {
                        std::cmp::Ordering::Equal
                    } else {
                        // Nothing reaches the rate: the fastest mode first.
                        b.max_fps.total_cmp(&a.max_fps)
                    }
                })
                .then_with(|| oversized(a).cmp(&oversized(b)))
                .then_with(|| usable(b).cmp(&usable(a)))
                .then_with(|| pixels(a).cmp(&pixels(b)))
                .then_with(|| {
                    format_rank(a.fourcc, pixels(a)).cmp(&format_rank(b.fourcc, pixels(b)))
                })
        })
        .copied()
}

/// The largest size any listed mode has, for fallbacks that cannot name a
/// mode but must not pipe more than the camera has.
pub fn largest_v4l2_size(modes: &[V4l2Mode]) -> Option<(u32, u32)> {
    modes
        .iter()
        .map(|mode| (mode.width, mode.height))
        .max_by_key(|(width, height)| u64::from(*width) * u64::from(*height))
}

/// One row per size for the camera capability matrix: the widest frame-rate
/// range any format offers at that size, biggest size first.
pub fn v4l2_size_summary(modes: &[V4l2Mode]) -> Vec<V4l2Mode> {
    let mut sizes: Vec<V4l2Mode> = Vec::new();
    for mode in modes {
        match sizes
            .iter_mut()
            .find(|size| size.width == mode.width && size.height == mode.height)
        {
            Some(size) => {
                size.min_fps = size.min_fps.min(mode.min_fps);
                size.max_fps = size.max_fps.max(mode.max_fps);
            }
            None => sizes.push(*mode),
        }
    }
    sizes.sort_by_key(|size| std::cmp::Reverse(u64::from(size.width) * u64::from(size.height)));
    sizes
}

/// How one preview attempt asks the camera for frames.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum V4l2CaptureRequest {
    /// One of the camera's listed modes, by format, size and rate.
    Mode(V4l2Mode),
    /// A size and rate; the driver negotiates its nearest mode.
    Size { width: u32, height: u32, fps: u32 },
    /// Whatever the device opens with.
    DeviceDefault,
}

/// FFmpeg args for one preview attempt: V4L2 in, BGRA out on stdout at
/// the requested size. The scale filter locks the headerless pipe's frame
/// size even if the camera changes dimensions mid-stream.
/// Other modes are fitted and padded to the output box.
///
/// MJPEG converts directly to BGRA. Raw inputs go through planar 4:2:0 first:
/// swscale has a SIMD YUV-to-RGB path for `yuv420p` but converts NV12 and
/// YUYV to BGRA in its generic scaler. On ogre's FaceTime HD camera (720p30)
/// that is 23 % CPU against 70 % (`~/linux-beta/s2`, plan 257 S2).
pub fn v4l2_preview_ffmpeg_args(
    device_path: &str,
    (width, height): (u32, u32),
    fps: u32,
    request: &V4l2CaptureRequest,
) -> Vec<String> {
    let mut args = vec![
        "-hide_banner".to_string(),
        "-loglevel".to_string(),
        "warning".to_string(),
        "-nostdin".to_string(),
        "-f".to_string(),
        "v4l2".to_string(),
    ];
    let (native_size, is_mjpeg) = match request {
        V4l2CaptureRequest::Mode(mode) => {
            let input_format = ffmpeg_input_format(mode.fourcc).unwrap_or("nv12");
            // Ask no faster than the mode lists; the driver rounds to its
            // nearest interval.
            let rate = if mode.max_fps >= 1.0 {
                fps.min(mode.max_fps.round() as u32).max(1)
            } else {
                fps
            };
            args.extend([
                "-input_format".to_string(),
                input_format.to_string(),
                "-framerate".to_string(),
                rate.to_string(),
                "-video_size".to_string(),
                format!("{}x{}", mode.width, mode.height),
            ]);
            (
                (mode.width, mode.height) == (width, height),
                input_format == "mjpeg",
            )
        }
        V4l2CaptureRequest::Size {
            width: capture_width,
            height: capture_height,
            fps,
        } => {
            args.extend([
                "-framerate".to_string(),
                fps.to_string(),
                "-video_size".to_string(),
                format!("{capture_width}x{capture_height}"),
            ]);
            (false, false)
        }
        V4l2CaptureRequest::DeviceDefault => (false, false),
    };
    let input_conversion = if is_mjpeg { "" } else { "format=yuv420p," };
    let filter = if native_size {
        format!("{input_conversion}scale={width}:{height},format=bgra")
    } else {
        // Pad after the BGRA conversion: 4:2:0 cannot pad to an odd size.
        format!(
            "{input_conversion}scale={width}:{height}:force_original_aspect_ratio=decrease,format=bgra,pad={width}:{height}:(ow-iw)/2:(oh-ih)/2"
        )
    };
    args.extend([
        "-i".to_string(),
        device_path.to_string(),
        "-an".to_string(),
        "-vf".to_string(),
        filter,
        "-fps_mode".to_string(),
        "passthrough".to_string(),
        "-f".to_string(),
        "rawvideo".to_string(),
        "-pix_fmt".to_string(),
        "bgra".to_string(),
        "-".to_string(),
    ]);
    args
}

/// Modes per device path, probed once (plan 257 S2). A device change or a
/// failed start forgets them, so a replugged camera is probed again.
#[cfg(target_os = "linux")]
fn mode_cache() -> &'static std::sync::Mutex<std::collections::HashMap<String, Vec<V4l2Mode>>> {
    static CACHE: std::sync::OnceLock<
        std::sync::Mutex<std::collections::HashMap<String, Vec<V4l2Mode>>>,
    > = std::sync::OnceLock::new();
    CACHE.get_or_init(Default::default)
}

/// The modes `device_path` advertises, from the cache or a fresh probe.
#[cfg(target_os = "linux")]
pub fn cached_v4l2_modes(device_path: &str) -> Result<Vec<V4l2Mode>, String> {
    if let Some(modes) = mode_cache()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .get(device_path)
    {
        return Ok(modes.clone());
    }
    let modes = ioctl::probe_v4l2_modes(Path::new(device_path))?;
    if modes.is_empty() {
        return Err(format!("{device_path} lists no capture mode."));
    }
    mode_cache()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .insert(device_path.to_string(), modes.clone());
    Ok(modes)
}

/// Forget one device's modes, or every device's (`None`, on a device change).
#[cfg(target_os = "linux")]
pub fn forget_v4l2_modes(device_path: Option<&str>) {
    let mut cache = mode_cache()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    match device_path {
        Some(path) => {
            cache.remove(path);
        }
        None => cache.clear(),
    }
}

/// Sizes a stepwise or continuous camera is offered at: its largest, plus
/// the common sizes its range and step allow.
fn stepwise_sizes(
    (min_width, max_width, step_width): (u32, u32, u32),
    (min_height, max_height, step_height): (u32, u32, u32),
) -> Vec<(u32, u32)> {
    let fits = |value: u32, min: u32, max: u32, step: u32| {
        value >= min && value <= max && (step <= 1 || (value - min).is_multiple_of(step))
    };
    let mut sizes = vec![(max_width, max_height)];
    for (width, height) in [
        (3840, 2160),
        (2560, 1440),
        (1920, 1080),
        (1280, 720),
        (960, 540),
        (640, 480),
        (640, 360),
    ] {
        if fits(width, min_width, max_width, step_width)
            && fits(height, min_height, max_height, step_height)
            && !sizes.contains(&(width, height))
        {
            sizes.push((width, height));
        }
    }
    sizes
}

/// V4L2 enumeration (`VIDIOC_ENUM_FMT`, `VIDIOC_ENUM_FRAMESIZES`,
/// `VIDIOC_ENUM_FRAMEINTERVALS`). Enumerating never starts streaming, so it
/// is safe while another process captures from the node. Only Linux runs
/// the probe; tests elsewhere check the ABI mirror.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod ioctl {
    #[cfg(target_os = "linux")]
    use std::path::Path;

    #[cfg(target_os = "linux")]
    use super::V4l2Mode;

    const V4L2_BUF_TYPE_VIDEO_CAPTURE: u32 = 1;
    const V4L2_FRMSIZE_TYPE_DISCRETE: u32 = 1;
    const V4L2_FRMIVAL_TYPE_DISCRETE: u32 = 1;

    #[repr(C)]
    pub(super) struct FmtDesc {
        pub index: u32,
        pub kind: u32,
        pub flags: u32,
        pub description: [u8; 32],
        pub pixelformat: u32,
        pub mbus_code: u32,
        pub reserved: [u32; 3],
    }

    #[repr(C)]
    pub(super) struct FrmSizeEnum {
        pub index: u32,
        pub pixel_format: u32,
        pub kind: u32,
        /// `discrete {width, height}` or `stepwise {min_width, max_width,
        /// step_width, min_height, max_height, step_height}`.
        pub data: [u32; 6],
        pub reserved: [u32; 2],
    }

    #[repr(C)]
    pub(super) struct FrmIvalEnum {
        pub index: u32,
        pub pixel_format: u32,
        pub width: u32,
        pub height: u32,
        pub kind: u32,
        /// `discrete {numerator, denominator}` or `stepwise {min, max, step}`
        /// as three fractions.
        pub data: [u32; 6],
        pub reserved: [u32; 2],
    }

    const _: () = assert!(std::mem::size_of::<FmtDesc>() == 64);
    const _: () = assert!(std::mem::size_of::<FrmSizeEnum>() == 44);
    const _: () = assert!(std::mem::size_of::<FrmIvalEnum>() == 52);

    /// `_IOWR('V', nr, size)` in the generic Linux ioctl encoding.
    pub(super) const fn iowr(nr: u32, size: usize) -> u32 {
        (3 << 30) | ((size as u32) << 16) | ((b'V' as u32) << 8) | nr
    }

    pub(super) const VIDIOC_ENUM_FMT: u32 = iowr(2, std::mem::size_of::<FmtDesc>());
    pub(super) const VIDIOC_ENUM_FRAMESIZES: u32 = iowr(74, std::mem::size_of::<FrmSizeEnum>());
    pub(super) const VIDIOC_ENUM_FRAMEINTERVALS: u32 = iowr(75, std::mem::size_of::<FrmIvalEnum>());

    /// Frames per second for `numerator/denominator` seconds per frame.
    pub(super) fn fps(numerator: u32, denominator: u32) -> Option<f64> {
        (numerator > 0 && denominator > 0).then(|| f64::from(denominator) / f64::from(numerator))
    }

    /// `(min_fps, max_fps)` from enumerated intervals.
    pub(super) fn fps_range(intervals: &[FrmIvalEnum]) -> Option<(f64, f64)> {
        let mut range: Option<(f64, f64)> = None;
        for interval in intervals {
            let rates: Vec<f64> = if interval.kind == V4L2_FRMIVAL_TYPE_DISCRETE {
                fps(interval.data[0], interval.data[1])
                    .into_iter()
                    .collect()
            } else {
                // Stepwise/continuous: the shortest interval is the fastest.
                [
                    fps(interval.data[0], interval.data[1]),
                    fps(interval.data[2], interval.data[3]),
                ]
                .into_iter()
                .flatten()
                .collect()
            };
            for rate in rates {
                range = Some(match range {
                    Some((min, max)) => (min.min(rate), max.max(rate)),
                    None => (rate, rate),
                });
            }
        }
        range
    }

    pub(super) fn sizes_of(size: &FrmSizeEnum) -> Vec<(u32, u32)> {
        if size.kind == V4L2_FRMSIZE_TYPE_DISCRETE {
            vec![(size.data[0], size.data[1])]
        } else {
            super::stepwise_sizes(
                (size.data[0], size.data[1], size.data[2]),
                (size.data[3], size.data[4], size.data[5]),
            )
        }
    }

    #[cfg(target_os = "linux")]
    fn enumerate<T>(fd: i32, request: u32, mut make: impl FnMut(u32) -> T, cap: u32) -> Vec<T> {
        let mut entries = Vec::new();
        for index in 0..cap {
            let mut entry = make(index);
            let result = loop {
                // SAFETY: `entry` is the repr(C) struct this request reads and
                // writes, sized into the request number; it outlives the call.
                let result = unsafe {
                    libc::ioctl(fd, request as _, &mut entry as *mut T as *mut libc::c_void)
                };
                if result == -1
                    && std::io::Error::last_os_error().raw_os_error() == Some(libc::EINTR)
                {
                    continue;
                }
                break result;
            };
            if result == -1 {
                // EINVAL past the last entry, or any other error: stop.
                break;
            }
            entries.push(entry);
        }
        entries
    }

    #[cfg(target_os = "linux")]
    pub fn probe_v4l2_modes(device_path: &Path) -> Result<Vec<V4l2Mode>, String> {
        use std::os::fd::AsRawFd;
        use std::os::unix::fs::OpenOptionsExt;

        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(libc::O_NONBLOCK | libc::O_CLOEXEC)
            .open(device_path)
            .map_err(|error| format!("Cannot open {}: {error}", device_path.display()))?;
        let fd = file.as_raw_fd();
        let formats = enumerate(
            fd,
            VIDIOC_ENUM_FMT,
            |index| FmtDesc {
                index,
                kind: V4L2_BUF_TYPE_VIDEO_CAPTURE,
                flags: 0,
                description: [0; 32],
                pixelformat: 0,
                mbus_code: 0,
                reserved: [0; 3],
            },
            64,
        );
        let mut modes = Vec::new();
        for format in &formats {
            let sizes = enumerate(
                fd,
                VIDIOC_ENUM_FRAMESIZES,
                |index| FrmSizeEnum {
                    index,
                    pixel_format: format.pixelformat,
                    kind: 0,
                    data: [0; 6],
                    reserved: [0; 2],
                },
                256,
            );
            for (width, height) in sizes.iter().flat_map(sizes_of) {
                let intervals = enumerate(
                    fd,
                    VIDIOC_ENUM_FRAMEINTERVALS,
                    |index| FrmIvalEnum {
                        index,
                        pixel_format: format.pixelformat,
                        width,
                        height,
                        kind: 0,
                        data: [0; 6],
                        reserved: [0; 2],
                    },
                    256,
                );
                // A size with no listed rate keeps 0: never preferred, still
                // shown.
                let (min_fps, max_fps) = fps_range(&intervals).unwrap_or((0.0, 0.0));
                modes.push(V4l2Mode {
                    fourcc: format.pixelformat,
                    width,
                    height,
                    min_fps,
                    max_fps,
                });
            }
        }
        Ok(modes)
    }
}

/// Why a V4L2 preview produced no frame, from FFmpeg's stderr.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum V4l2StartFailure {
    PermissionNeeded(String),
    DeviceMissing(String),
    Failed(String),
}

pub fn classify_v4l2_failure(device_path: &str, stderr: &str) -> V4l2StartFailure {
    let detail = stderr
        .lines()
        .map(str::trim)
        .rfind(|line| !line.is_empty())
        .unwrap_or("FFmpeg ended before the first frame");
    let lower = stderr.to_lowercase();
    if lower.contains("permission denied") {
        V4l2StartFailure::PermissionNeeded(format!(
            "Cannot open camera {device_path}: add your user to the `video` group and log in again ({detail})."
        ))
    } else if lower.contains("no such file or directory") || lower.contains("no such device") {
        V4l2StartFailure::DeviceMissing(format!(
            "Camera {device_path} is not connected ({detail})."
        ))
    } else if lower.contains("device or resource busy") {
        V4l2StartFailure::Failed(format!(
            "Camera {device_path} is in use by another application ({detail})."
        ))
    } else {
        V4l2StartFailure::Failed(format!(
            "Linux V4L2 camera preview ended before the first frame: {detail}"
        ))
    }
}

#[cfg(target_os = "linux")]
pub(crate) mod native {
    use super::{FOURCC_JPEG, FOURCC_MJPG, FOURCC_NV12, FOURCC_YUYV, V4l2Mode, ioctl::iowr};
    use rayon::prelude::*;
    use std::fs::{File, OpenOptions};
    use std::io::{self, Cursor};
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::OpenOptionsExt;
    use std::sync::{Condvar, Mutex, OnceLock};
    use std::time::{Duration, Instant};

    const VIDEO_CAPTURE: u32 = 1;
    const MMAP: u32 = 1;
    const BUFFER_ERROR: u32 = 0x0040;

    pub(crate) fn supports(code: u32) -> bool {
        matches!(code, FOURCC_MJPG | FOURCC_JPEG | FOURCC_YUYV | FOURCC_NV12)
    }

    // Single-planar videodev2.h ABI. The format union includes pointer-bearing
    // members even though we only use its v4l2_pix_format (first 12 words).
    #[repr(C)]
    union FormatData {
        words: [u32; 50],
        _align: *mut libc::c_void,
    }
    #[repr(C)]
    struct Format {
        kind: u32,
        data: FormatData,
    }
    #[repr(C)]
    union BufferLocation {
        offset: u32,
        _userptr: libc::c_ulong,
    }
    #[repr(C)]
    struct Buffer {
        index: u32,
        kind: u32,
        bytesused: u32,
        flags: u32,
        field: u32,
        timestamp: libc::timeval,
        timecode: [u32; 4],
        sequence: u32,
        memory: u32,
        location: BufferLocation,
        length: u32,
        reserved2: u32,
        request_fd: i32,
    }
    // ioctl numbers include the argument size. On 64-bit Linux the timestamp
    // and the two pointer-aligned unions must match linux/videodev2.h.
    #[cfg(target_pointer_width = "64")]
    const _: () = {
        assert!(size_of::<Format>() == 208);
        assert!(std::mem::offset_of!(Format, data) == 8);
        assert!(size_of::<Buffer>() == 88);
        assert!(std::mem::offset_of!(Buffer, timestamp) == 24);
        assert!(std::mem::offset_of!(Buffer, location) == 64);
    };

    impl Buffer {
        fn new(index: u32) -> Self {
            // All fields are integers or unions of integers.
            unsafe {
                Self {
                    index,
                    kind: VIDEO_CAPTURE,
                    memory: MMAP,
                    ..std::mem::zeroed()
                }
            }
        }
    }

    const VIDIOC_S_FMT: u32 = iowr(5, size_of::<Format>());
    const VIDIOC_REQBUFS: u32 = iowr(8, 20);
    const VIDIOC_QUERYBUF: u32 = iowr(9, size_of::<Buffer>());
    const VIDIOC_QBUF: u32 = iowr(15, size_of::<Buffer>());
    const VIDIOC_DQBUF: u32 = iowr(17, size_of::<Buffer>());
    const VIDIOC_STREAMON: u32 = (1 << 30) | (4 << 16) | (b'V' as u32) << 8 | 18;
    const VIDIOC_STREAMOFF: u32 = VIDIOC_STREAMON + 1;
    const VIDIOC_G_PARM: u32 = iowr(21, 204);
    const VIDIOC_S_PARM: u32 = iowr(22, 204);

    fn control<T>(file: &File, request: u32, arg: &mut T) -> io::Result<()> {
        debug_assert_eq!(size_of::<T>(), ((request >> 16) & 0x3fff) as usize);
        loop {
            // Each caller supplies the matching UAPI type, live for the call.
            if unsafe { libc::ioctl(file.as_raw_fd(), request as _, arg as *mut T) } >= 0 {
                return Ok(());
            }
            let err = io::Error::last_os_error();
            if err.kind() != io::ErrorKind::Interrupted {
                return Err(err);
            }
        }
    }

    struct Mapping {
        ptr: *mut libc::c_void,
        len: usize,
    }
    impl Drop for Mapping {
        fn drop(&mut self) {
            unsafe {
                libc::munmap(self.ptr, self.len);
            }
        }
    }

    const V4L2_PIX_FMT_PRIV_MAGIC: u32 = 0xfeed_cafe;

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum YuvColorimetry {
        Bt601Limited,
        Bt601Full,
        Bt709Limited,
        Bt709Full,
    }

    #[derive(Clone, Copy)]
    struct YuvMatrix {
        y_scale: i32,
        y_bias: i32,
        r_cr: i32,
        g_cb: i32,
        g_cr: i32,
        b_cb: i32,
    }

    impl YuvColorimetry {
        const fn matrix(self) -> YuvMatrix {
            match self {
                Self::Bt601Limited => YuvMatrix {
                    y_scale: 76_309,
                    y_bias: 16,
                    r_cr: 104_597,
                    g_cb: -25_675,
                    g_cr: -53_279,
                    b_cb: 132_201,
                },
                Self::Bt601Full => YuvMatrix {
                    y_scale: 65_536,
                    y_bias: 0,
                    r_cr: 91_881,
                    g_cb: -22_553,
                    g_cr: -46_802,
                    b_cb: 116_130,
                },
                Self::Bt709Limited => YuvMatrix {
                    y_scale: 76_309,
                    y_bias: 16,
                    r_cr: 117_489,
                    g_cb: -13_975,
                    g_cr: -34_925,
                    b_cb: 138_438,
                },
                Self::Bt709Full => YuvMatrix {
                    y_scale: 65_536,
                    y_bias: 0,
                    r_cr: 103_206,
                    g_cb: -12_276,
                    g_cr: -30_679,
                    b_cb: 121_609,
                },
            }
        }

        const fn nv12_decoder_label(self) -> &'static str {
            match self {
                Self::Bt601Limited => "nv12-bt601-limited",
                Self::Bt601Full => "nv12-bt601-full",
                Self::Bt709Limited => "nv12-bt709-limited",
                Self::Bt709Full => "nv12-bt709-full",
            }
        }

        const fn yuyv_decoder_label(self) -> &'static str {
            match self {
                Self::Bt601Limited => "yuyv-bt601",
                Self::Bt601Full => "yuyv-bt601-full",
                Self::Bt709Limited => "yuyv-bt709-limited",
                Self::Bt709Full => "yuyv-bt709-full",
            }
        }
    }

    /// Maps V4L2 `colorspace` / `ycbcr_enc` / `quantization` (linux/videodev2.h
    /// `V4L2_MAP_YCBCR_ENC_DEFAULT` and `V4L2_MAP_QUANTIZATION_DEFAULT`) to a
    /// supported BT.601 / BT.709 matrix. Unknown or BT.2020/SMPTE240M formats
    /// return `None` so capture falls back to FFmpeg.
    fn v4l2_yuv_colorimetry(
        colorspace: u32,
        ycbcr_enc: u32,
        quantization: u32,
    ) -> Option<YuvColorimetry> {
        let is_709 = match ycbcr_enc {
            // V4L2_YCBCR_ENC_DEFAULT
            0 => match colorspace {
                // DEFAULT, SMPTE170M, 470_SYSTEM_M/BG, JPEG, SRGB, OPRGB
                0 | 1 | 5 | 6 | 7 | 8 | 9 => false,
                // REC709, DCI_P3
                3 | 12 => true,
                _ => return None,
            },
            // V4L2_YCBCR_ENC_601, XV601, SYCC
            1 | 3 | 5 => false,
            // V4L2_YCBCR_ENC_709, XV709
            2 | 4 => true,
            _ => return None,
        };
        let is_full = match quantization {
            // V4L2_QUANTIZATION_DEFAULT: JPEG is full range, Y'CbCr otherwise limited.
            0 => colorspace == 7,
            // V4L2_QUANTIZATION_FULL_RANGE
            1 => true,
            // V4L2_QUANTIZATION_LIM_RANGE
            2 => false,
            _ => return None,
        };
        Some(match (is_709, is_full) {
            (false, false) => YuvColorimetry::Bt601Limited,
            (false, true) => YuvColorimetry::Bt601Full,
            (true, false) => YuvColorimetry::Bt709Limited,
            (true, true) => YuvColorimetry::Bt709Full,
        })
    }

    fn timeperframe_fps(numerator: u32, denominator: u32) -> Option<f64> {
        (numerator != 0 && denominator != 0).then(|| f64::from(denominator) / f64::from(numerator))
    }

    pub(crate) struct Capture {
        maps: Vec<Mapping>,
        file: File,
        mode: V4l2Mode,
        stride: usize,
        colorimetry: YuvColorimetry,
        negotiated_fps: Option<f64>,
    }
    impl Drop for Capture {
        fn drop(&mut self) {
            // Also releases partially queued buffers if setup failed.
            let mut kind = VIDEO_CAPTURE;
            let _ = control(&self.file, VIDIOC_STREAMOFF, &mut kind);
        }
    }

    impl Capture {
        pub(crate) fn open(path: &str, mode: V4l2Mode, fps: u32) -> io::Result<Self> {
            let file = OpenOptions::new()
                .read(true)
                .write(true)
                .custom_flags(libc::O_NONBLOCK | libc::O_CLOEXEC)
                .open(path)?;
            let mut words = [0u32; 50];
            words[..3].copy_from_slice(&[mode.width, mode.height, mode.fourcc]);
            words[7] = V4L2_PIX_FMT_PRIV_MAGIC;
            let mut format = Format {
                kind: VIDEO_CAPTURE,
                data: FormatData { words },
            };
            control(&file, VIDIOC_S_FMT, &mut format)?;
            // Single-planar pix format: width, height, fourcc, field, bytesperline.
            let actual = unsafe { format.data.words };
            if actual[..3] != words[..3]
                || !supports(actual[2])
                || bgra_len((actual[0], actual[1])).is_none()
            {
                return Err(io::Error::other(
                    "V4L2 returned a different or invalid mode",
                ));
            }
            // Offsets within v4l2_pix_format (relative to the format union):
            // colorspace at 24, ycbcr_enc at 36, quantization at 40, all u32.
            let colorimetry = if matches!(mode.fourcc, FOURCC_YUYV | FOURCC_NV12) {
                let (encoding, quantization) = if actual[7] == V4L2_PIX_FMT_PRIV_MAGIC {
                    (actual[9], actual[10])
                } else {
                    (0, 0)
                };
                v4l2_yuv_colorimetry(actual[6], encoding, quantization).ok_or_else(|| {
                    io::Error::other("V4L2 raw YUV requires an unsupported color conversion")
                })?
            } else {
                YuvColorimetry::Bt601Limited
            };
            let stride = actual[4] as usize;
            if mode.fourcc == FOURCC_YUYV
                && (!mode.width.is_multiple_of(2)
                    || crate::camera_yuyv::yuyv_frame_len(mode.width, 1)
                        .is_none_or(|row| row > stride)
                    || stride.checked_mul(mode.height as usize).is_none())
            {
                return Err(io::Error::other("invalid V4L2 YUYV row stride or width"));
            }
            if mode.fourcc == FOURCC_NV12
                && (!mode.width.is_multiple_of(2)
                    || !mode.height.is_multiple_of(2)
                    || stride < mode.width as usize
                    || nv12_plane_len(mode.height, stride).is_none())
            {
                return Err(io::Error::other("invalid V4L2 NV12 row stride or size"));
            }
            let mut parm = [0u32; 51]; // v4l2_streamparm and capture.timeperframe
            parm[0] = VIDEO_CAPTURE;
            parm[3] = 1;
            parm[4] = if mode.max_fps >= 1.0 {
                fps.min(mode.max_fps.round() as u32)
            } else {
                fps
            }
            .max(1);
            let interval = control(&file, VIDIOC_S_PARM, &mut parm).or_else(|error| {
                tracing::warn!(
                    camera = path,
                    %error,
                    "V4L2 VIDIOC_S_PARM failed; continuing with the driver's frame interval"
                );
                parm = [0; 51];
                parm[0] = VIDEO_CAPTURE;
                control(&file, VIDIOC_G_PARM, &mut parm)
            });
            let negotiated_fps = interval
                .ok()
                .and_then(|()| timeperframe_fps(parm[3], parm[4]));
            let mut request = [4u32, VIDEO_CAPTURE, MMAP, 0, 0];
            control(&file, VIDIOC_REQBUFS, &mut request)?;
            let mut capture = Self {
                file,
                maps: Vec::new(),
                mode,
                stride,
                colorimetry,
                negotiated_fps,
            };
            if request[0] < 2 {
                return Err(io::Error::other("V4L2 granted fewer than two mmap buffers"));
            }
            for index in 0..request[0] {
                let mut buf = Buffer::new(index);
                control(&capture.file, VIDIOC_QUERYBUF, &mut buf)?;
                let len = buf.length as usize;
                if len == 0 || len > isize::MAX as usize {
                    return Err(io::Error::other("invalid V4L2 mmap length"));
                }
                let ptr = unsafe {
                    libc::mmap(
                        std::ptr::null_mut(),
                        len,
                        libc::PROT_READ | libc::PROT_WRITE,
                        libc::MAP_SHARED,
                        capture.file.as_raw_fd(),
                        buf.location.offset as libc::off_t,
                    )
                };
                if ptr == libc::MAP_FAILED {
                    return Err(io::Error::last_os_error());
                }
                if ptr.is_null() {
                    return Err(io::Error::other("V4L2 returned a null mapping"));
                }
                capture.maps.push(Mapping { ptr, len });
                capture.queue(index)?;
            }
            let mut kind = VIDEO_CAPTURE;
            control(&capture.file, VIDIOC_STREAMON, &mut kind)?;
            tracing::info!(
                camera = path,
                ?mode,
                granted = request[0],
                "Started V4L2 mmap capture"
            );
            Ok(capture)
        }

        pub(crate) fn negotiated_fps(&self) -> Option<f64> {
            self.negotiated_fps
        }

        fn queue(&self, index: u32) -> io::Result<()> {
            control(&self.file, VIDIOC_QBUF, &mut Buffer::new(index))
        }

        fn drain(&self, slot: &Slot, copy: &mut Vec<u8>, dropped: &mut u64) -> io::Result<()> {
            let mut newest = None;
            for _ in 0..self.maps.len().saturating_mul(2) {
                let mut buf = Buffer::new(0);
                if let Err(e) = control(&self.file, VIDIOC_DQBUF, &mut buf) {
                    if e.kind() == io::ErrorKind::WouldBlock {
                        break;
                    }
                    return Err(e);
                }
                let map = self
                    .maps
                    .get(buf.index as usize)
                    .ok_or_else(|| io::Error::other("invalid V4L2 buffer index"))?;
                if buf.bytesused as usize > map.len {
                    buf.flags |= BUFFER_ERROR;
                }
                if let Some(other) = select_latest(&mut newest, buf, dropped) {
                    self.queue(other.index)?;
                }
            }
            if let Some(buf) = newest {
                let map = &self.maps[buf.index as usize];
                let captured_at = capture_time(&buf);
                // This index is dequeued, bytesused was checked against this
                // mapping, and the borrow ends before QBUF returns ownership.
                copy.clear();
                copy.extend_from_slice(unsafe {
                    std::slice::from_raw_parts(map.ptr.cast(), buf.bytesused as usize)
                });
                self.queue(buf.index)?;
                *dropped += u64::from(slot.submit(copy, captured_at));
            }
            Ok(())
        }

        pub(crate) fn run(
            self,
            output: (u32, u32),
            buffer: Vec<u8>,
            stop: impl Fn() -> bool,
            publish: impl FnMut(Vec<u8>, Instant) -> Vec<u8> + Send,
        ) -> io::Result<()> {
            if bgra_len(output) != Some(buffer.len()) {
                return Err(io::Error::other("invalid camera publication buffer"));
            }
            let slot = Slot::default();
            let mode = self.mode;
            let stride = self.stride;
            let colorimetry = self.colorimetry;
            std::thread::scope(|scope| {
                let worker = std::thread::Builder::new()
                    .name("v4l2-decode".into())
                    .spawn_scoped(scope, || {
                        decode_loop(&slot, mode, stride, colorimetry, output, buffer, publish)
                    })?;
                // Wake the scoped worker on all exits, including unwind.
                let sender = CloseSlot(&slot);
                let mut copy = Vec::new();
                let mut dropped = 0;
                let mut fd = libc::pollfd {
                    fd: self.file.as_raw_fd(),
                    events: libc::POLLIN,
                    revents: 0,
                };
                let result = loop {
                    if stop() || worker.is_finished() {
                        break Ok(());
                    }
                    let ready = unsafe { libc::poll(&mut fd, 1, 50) };
                    if ready < 0 {
                        let e = io::Error::last_os_error();
                        if e.kind() == io::ErrorKind::Interrupted {
                            continue;
                        }
                        break Err(e);
                    }
                    if fd.revents & (libc::POLLHUP | libc::POLLNVAL) != 0 {
                        break Err(io::Error::from_raw_os_error(libc::ENODEV));
                    }
                    if fd.revents & libc::POLLERR != 0 {
                        break Err(io::Error::other("V4L2 stream reported POLLERR"));
                    }
                    if fd.revents & libc::POLLIN != 0
                        && let Err(e) = self.drain(&slot, &mut copy, &mut dropped)
                    {
                        break Err(e);
                    }
                };
                drop(sender);
                drop(self);
                worker
                    .join()
                    .map_err(|_| io::Error::other("V4L2 decoder panicked"))?;
                tracing::info!(
                    ?mode,
                    dropped_before_decode = dropped,
                    "Ended V4L2 mmap capture"
                );
                result
            })
        }
    }

    fn select_latest(
        newest: &mut Option<Buffer>,
        incoming: Buffer,
        dropped: &mut u64,
    ) -> Option<Buffer> {
        if incoming.flags & BUFFER_ERROR != 0 || incoming.bytesused == 0 {
            return Some(incoming);
        }
        let previous = newest.replace(incoming);
        *dropped += u64::from(previous.is_some());
        previous
    }

    fn monotonic_age(now_us: i128, sensor_us: i128) -> Duration {
        Duration::from_micros((now_us - sensor_us).clamp(0, 2_000_000) as u64)
    }

    fn capture_time(buf: &Buffer) -> Instant {
        let now = Instant::now();
        if buf.flags & 0xe000 != 0x2000 {
            return now;
        }
        let mut ts = libc::timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        if unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts) } != 0 {
            return now;
        }
        let clock = i128::from(ts.tv_sec) * 1_000_000 + i128::from(ts.tv_nsec) / 1000;
        let sensor =
            i128::from(buf.timestamp.tv_sec) * 1_000_000 + i128::from(buf.timestamp.tv_usec);
        now.checked_sub(monotonic_age(clock, sensor)).unwrap_or(now)
    }

    struct Frame {
        bytes: Vec<u8>,
        at: Instant,
    }

    #[derive(Default)]
    struct SlotState {
        pending: Option<Frame>,
        spare: Vec<u8>,
        closed: bool,
    }

    #[derive(Default)]
    struct Slot {
        state: Mutex<SlotState>,
        ready: Condvar,
    }

    struct CloseSlot<'a>(&'a Slot);
    impl Drop for CloseSlot<'_> {
        fn drop(&mut self) {
            self.0
                .state
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .closed = true;
            self.0.ready.notify_one();
        }
    }
    impl Slot {
        fn submit(&self, bytes: &mut Vec<u8>, at: Instant) -> bool {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            let old = state.pending.replace(Frame {
                bytes: std::mem::take(bytes),
                at,
            });
            let dropped = old.is_some();
            *bytes = old
                .map(|f| f.bytes)
                .unwrap_or_else(|| std::mem::take(&mut state.spare));
            self.ready.notify_one();
            dropped
        }

        fn take(&self, recycled: Vec<u8>) -> Option<Frame> {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            state.spare = recycled;
            let mut state = self
                .ready
                .wait_while(state, |s| s.pending.is_none() && !s.closed)
                .unwrap_or_else(|e| e.into_inner());
            if state.closed {
                None
            } else {
                state.pending.take()
            }
        }
    }

    fn bgra_len((w, h): (u32, u32)) -> Option<usize> {
        let len = (w as usize).checked_mul(h as usize)?.checked_mul(4)?;
        // Bound native decoder allocations (including malformed JPEG headers).
        (len > 0 && len <= 256 * 1024 * 1024).then_some(len)
    }

    type Handle = *mut libc::c_void;
    type Init = unsafe extern "C" fn() -> Handle;
    type Destroy = unsafe extern "C" fn(Handle) -> i32;
    type Header = unsafe extern "C" fn(
        Handle,
        *const u8,
        libc::c_ulong,
        *mut i32,
        *mut i32,
        *mut i32,
        *mut i32,
    ) -> i32;
    type Decompress = unsafe extern "C" fn(
        Handle,
        *const u8,
        libc::c_ulong,
        *mut u8,
        i32,
        i32,
        i32,
        i32,
        i32,
    ) -> i32;
    type GetErrorCode = unsafe extern "C" fn(Handle) -> libc::c_int;
    const TJERR_WARNING: libc::c_int = 0;

    struct Library(std::ptr::NonNull<libc::c_void>);
    // POSIX dlopen handles may be used across threads. The cached library
    // stays loaded for the lifetime of all function pointers obtained from it.
    unsafe impl Send for Library {}
    unsafe impl Sync for Library {}
    impl Drop for Library {
        fn drop(&mut self) {
            unsafe {
                libc::dlclose(self.0.as_ptr());
            }
        }
    }
    struct TurboApi {
        init: Init,
        destroy: Destroy,
        header: Header,
        decompress: Decompress,
        get_error_code: Option<GetErrorCode>,
        _library: Library,
    }
    impl TurboApi {
        fn load(name: &std::ffi::CStr) -> Option<Self> {
            let library = Library(std::ptr::NonNull::new(unsafe {
                libc::dlopen(name.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL)
            })?);
            macro_rules! symbol {
                ($name:expr, $ty:ty) => {{
                    std::ptr::NonNull::new(unsafe {
                        libc::dlsym(library.0.as_ptr(), $name.as_ptr())
                    })
                    .map(|addr| {
                        // Signature and symbol are paired below per turbojpeg.h.
                        unsafe { std::mem::transmute::<Handle, $ty>(addr.as_ptr()) }
                    })
                }};
            }
            Some(Self {
                init: symbol!(c"tjInitDecompress", Init)?,
                destroy: symbol!(c"tjDestroy", Destroy)?,
                header: symbol!(c"tjDecompressHeader3", Header)?,
                decompress: symbol!(c"tjDecompress2", Decompress)?,
                get_error_code: symbol!(c"tjGetErrorCode", GetErrorCode),
                _library: library,
            })
        }
    }

    struct Turbo {
        api: &'static TurboApi,
        handle: std::ptr::NonNull<libc::c_void>,
    }
    impl Drop for Turbo {
        fn drop(&mut self) {
            unsafe {
                (self.api.destroy)(self.handle.as_ptr());
            }
        }
    }
    impl Turbo {
        fn new() -> Option<Self> {
            static API: OnceLock<Option<TurboApi>> = OnceLock::new();
            let api = API
                .get_or_init(|| {
                    [c"libturbojpeg.so.0", c"libturbojpeg.so"]
                        .into_iter()
                        .find_map(TurboApi::load)
                })
                .as_ref()?;
            Some(Self {
                api,
                handle: std::ptr::NonNull::new(unsafe { (api.init)() })?,
            })
        }

        fn decode(
            &mut self,
            bytes: &[u8],
            source: (u32, u32),
            output: (u32, u32),
            dst: &mut [u8],
        ) -> bool {
            let (mut w, mut h, mut subsamp, mut colorspace) = (0, 0, 0, 0);
            let handle = self.handle.as_ptr();
            let size = bytes.len() as libc::c_ulong;
            if bgra_len(output) != Some(dst.len())
                || unsafe {
                    (self.api.header)(
                        handle,
                        bytes.as_ptr(),
                        size,
                        &mut w,
                        &mut h,
                        &mut subsamp,
                        &mut colorspace,
                    )
                } != 0
                || (w, h) != (source.0 as i32, source.1 as i32)
            {
                return false;
            }
            // TurboJPEG writes the largest supported DCT scale that fits
            // these dimensions. Only ask for exact supported output sizes.
            if !dct_scale(source, output) {
                return false;
            }
            let result = unsafe {
                (self.api.decompress)(
                    handle,
                    bytes.as_ptr(),
                    size,
                    dst.as_mut_ptr(),
                    output.0 as i32,
                    (output.0 * 4) as i32,
                    output.1 as i32,
                    8,    /* TJPF_BGRA */
                    2048, /* TJFLAG_FASTDCT */
                )
            };
            match result {
                0 => true,
                // TurboJPEG can finish decoding and still report a warning.
                -1 => self
                    .api
                    .get_error_code
                    .is_some_and(|get_error_code| unsafe {
                        get_error_code(handle) == TJERR_WARNING
                    }),
                _ => false,
            }
        }
    }

    fn dct_scale((w, h): (u32, u32), output: (u32, u32)) -> bool {
        [1, 2, 4, 8]
            .into_iter()
            .any(|n| (w.div_ceil(n), h.div_ceil(n)) == output)
    }

    fn rust_jpeg(bytes: &[u8], source: (u32, u32), dst: &mut [u8]) -> Option<()> {
        use image::{DynamicImage, ImageDecoder, codecs::jpeg::JpegDecoder};
        let repaired = with_missing_dht(bytes);
        let jpeg = JpegDecoder::new(Cursor::new(repaired.as_deref().unwrap_or(bytes))).ok()?;
        if jpeg.dimensions() != source || bgra_len(source) != Some(dst.len()) {
            return None;
        }
        let rgb = DynamicImage::from_decoder(jpeg).ok()?.into_rgb8();
        dst.par_chunks_exact_mut(4)
            .zip(rgb.as_raw().par_chunks_exact(3))
            .for_each(|(dst, rgb)| {
                dst.copy_from_slice(&[rgb[2], rgb[1], rgb[0], 255]);
            });
        Some(())
    }

    // Some UVC cameras omit the Annex K Huffman tables. The image JPEG
    // encoder uses those standard tables; extract its DHT segments once.
    fn jpeg_tables(bytes: &[u8], mut visit: impl FnMut(&[u8])) -> Option<usize> {
        if !bytes.starts_with(&[0xff, 0xd8]) {
            return None;
        }
        let mut pos = 2;
        loop {
            let start = pos;
            if *bytes.get(pos)? != 0xff {
                return None;
            }
            while *bytes.get(pos)? == 0xff {
                pos += 1;
            }
            let marker = bytes[pos];
            if marker == 0xda {
                return Some(start);
            }
            pos += 1;
            let len = u16::from_be_bytes(bytes.get(pos..pos + 2)?.try_into().ok()?) as usize;
            if len < 2 {
                return None;
            }
            pos = pos.checked_add(len)?;
            let segment = bytes.get(start..pos)?;
            if marker == 0xc4 {
                visit(segment);
            }
        }
    }

    fn with_missing_dht(bytes: &[u8]) -> Option<Vec<u8>> {
        let mut has_tables = false;
        let sos = jpeg_tables(bytes, |_| has_tables = true)?;
        if has_tables {
            return None;
        }
        static STANDARD: OnceLock<Option<Vec<u8>>> = OnceLock::new();
        let dht = STANDARD
            .get_or_init(|| {
                let mut jpeg = Vec::new();
                image::codecs::jpeg::JpegEncoder::new(&mut jpeg)
                    .encode(&[0, 0, 0], 1, 1, image::ExtendedColorType::Rgb8)
                    .ok()?;
                let mut tables = Vec::new();
                jpeg_tables(&jpeg, |part| tables.extend_from_slice(part))?;
                Some(tables)
            })
            .as_ref()?;
        Some([&bytes[..sos], dht.as_slice(), &bytes[sos..]].concat())
    }

    fn nv12_plane_len(height: u32, stride: usize) -> Option<usize> {
        let y_len = stride.checked_mul(height as usize)?;
        let uv_len = stride.checked_mul((height as usize) / 2)?;
        y_len.checked_add(uv_len)
    }

    fn yuyv_row_scalar(src: &[u8], out: &mut [u8], m: YuvMatrix) {
        const ROUND: i32 = 1 << 15;
        for (pair, pixels) in src.chunks_exact(4).zip(out.chunks_exact_mut(8)) {
            let cb = i32::from(pair[1]) - 128;
            let cr = i32::from(pair[3]) - 128;
            let r_add = m.r_cr * cr + ROUND;
            let g_add = m.g_cb * cb + m.g_cr * cr + ROUND;
            let b_add = m.b_cb * cb + ROUND;
            for (pixel, y) in pixels.chunks_exact_mut(4).zip([pair[0], pair[2]]) {
                let luma = m.y_scale * (i32::from(y) - m.y_bias);
                pixel[0] = ((luma + b_add) >> 16).clamp(0, 255) as u8;
                pixel[1] = ((luma + g_add) >> 16).clamp(0, 255) as u8;
                pixel[2] = ((luma + r_add) >> 16).clamp(0, 255) as u8;
                pixel[3] = 255;
            }
        }
    }

    fn yuyv(
        bytes: &[u8],
        (w, h): (u32, u32),
        stride: usize,
        colorimetry: YuvColorimetry,
        dst: &mut [u8],
    ) -> Option<()> {
        use crate::camera_yuyv::{yuyv_bt601_video_to_bgra, yuyv_frame_len};
        let row = yuyv_frame_len(w, 1)?;
        if !w.is_multiple_of(2) || stride < row || bgra_len((w, h)) != Some(dst.len()) {
            return None;
        }
        let last = (h as usize - 1).checked_mul(stride)?.checked_add(row)?;
        if bytes.len() < last {
            return None;
        }
        if colorimetry == YuvColorimetry::Bt601Limited {
            if row == stride {
                yuyv_bt601_video_to_bgra(bytes, w as usize, h as usize, dst);
            } else {
                for (input, output) in bytes
                    .chunks(stride)
                    .zip(dst.chunks_exact_mut(w as usize * 4))
                {
                    yuyv_bt601_video_to_bgra(&input[..row], w as usize, 1, output);
                }
            }
        } else {
            let matrix = colorimetry.matrix();
            for (input, output) in bytes
                .chunks(stride)
                .zip(dst.chunks_exact_mut(w as usize * 4))
            {
                yuyv_row_scalar(&input[..row], output, matrix);
            }
        }
        Some(())
    }

    /// Scalar reference for one NV12 row pair (`y0`, `y1`, shared interleaved `uv`).
    fn nv12_row_pair_scalar(
        y0: &[u8],
        y1: &[u8],
        uv: &[u8],
        out0: &mut [u8],
        out1: &mut [u8],
        m: YuvMatrix,
    ) {
        const ROUND: i32 = 1 << 15;
        let pairs = (y0.len().min(y1.len()).min(uv.len())) / 2;
        for pair in 0..pairs {
            let cb = i32::from(uv[pair * 2]) - 128;
            let cr = i32::from(uv[pair * 2 + 1]) - 128;
            let r_add = m.r_cr * cr + ROUND;
            let g_add = m.g_cb * cb + m.g_cr * cr + ROUND;
            let b_add = m.b_cb * cb + ROUND;
            for (y_row, out_row) in [(y0, &mut *out0), (y1, &mut *out1)] {
                for dx in 0..2 {
                    let x = pair * 2 + dx;
                    let luma = m.y_scale * (i32::from(y_row[x]) - m.y_bias);
                    let px = &mut out_row[x * 4..x * 4 + 4];
                    px[0] = ((luma + b_add) >> 16).clamp(0, 255) as u8;
                    px[1] = ((luma + g_add) >> 16).clamp(0, 255) as u8;
                    px[2] = ((luma + r_add) >> 16).clamp(0, 255) as u8;
                    px[3] = 255;
                }
            }
        }
    }

    /// AVX2 kernel for one NV12 row pair: 8 pixels per step across both luma
    /// rows sharing one chroma load, exact bit-for-bit match with
    /// `nv12_row_pair_scalar`. Returns converted pixels per row.
    #[cfg(target_arch = "x86_64")]
    #[target_feature(enable = "avx2")]
    unsafe fn nv12_row_pair_avx2(
        y0: &[u8],
        y1: &[u8],
        uv: &[u8],
        out0: &mut [u8],
        out1: &mut [u8],
        m: YuvMatrix,
    ) -> usize {
        use std::arch::x86_64::*;
        let pixels = y0
            .len()
            .min(y1.len())
            .min(uv.len())
            .min(out0.len() / 4)
            .min(out1.len() / 4);
        let blocks = pixels / 8;
        unsafe {
            let y_scale = _mm256_set1_epi32(m.y_scale);
            let y_bias = _mm256_set1_epi32(m.y_bias);
            let c_bias = _mm256_set1_epi32(128);
            let r_cr = _mm256_set1_epi32(m.r_cr);
            let g_cb = _mm256_set1_epi32(m.g_cb);
            let g_cr = _mm256_set1_epi32(m.g_cr);
            let b_cb = _mm256_set1_epi32(m.b_cb);
            let round = _mm256_set1_epi32(1 << 15);
            let zero = _mm256_setzero_si256();
            let max = _mm256_set1_epi32(255);
            let alpha = _mm256_set1_epi32(0xFF00_0000_u32 as i32);
            let dup_cb = _mm_setr_epi8(0, 0, 2, 2, 4, 4, 6, 6, -1, -1, -1, -1, -1, -1, -1, -1);
            let dup_cr = _mm_setr_epi8(1, 1, 3, 3, 5, 5, 7, 7, -1, -1, -1, -1, -1, -1, -1, -1);
            let clamp = |value: __m256i| {
                _mm256_max_epi32(_mm256_min_epi32(_mm256_srai_epi32::<16>(value), max), zero)
            };
            for block in 0..blocks {
                let offset = block * 8;
                let uv8 = _mm_loadl_epi64(uv.as_ptr().add(offset) as *const __m128i);
                let cb =
                    _mm256_sub_epi32(_mm256_cvtepu8_epi32(_mm_shuffle_epi8(uv8, dup_cb)), c_bias);
                let cr =
                    _mm256_sub_epi32(_mm256_cvtepu8_epi32(_mm_shuffle_epi8(uv8, dup_cr)), c_bias);
                let r_add = _mm256_add_epi32(_mm256_mullo_epi32(r_cr, cr), round);
                let g_add = _mm256_add_epi32(
                    _mm256_add_epi32(_mm256_mullo_epi32(g_cb, cb), _mm256_mullo_epi32(g_cr, cr)),
                    round,
                );
                let b_add = _mm256_add_epi32(_mm256_mullo_epi32(b_cb, cb), round);

                for (y_ptr, out_ptr) in [
                    (y0.as_ptr().add(offset), out0.as_mut_ptr().add(block * 32)),
                    (y1.as_ptr().add(offset), out1.as_mut_ptr().add(block * 32)),
                ] {
                    let y8 = _mm_loadl_epi64(y_ptr as *const __m128i);
                    let luma = _mm256_mullo_epi32(
                        _mm256_sub_epi32(_mm256_cvtepu8_epi32(y8), y_bias),
                        y_scale,
                    );
                    let r = clamp(_mm256_add_epi32(luma, r_add));
                    let g = clamp(_mm256_add_epi32(luma, g_add));
                    let b = clamp(_mm256_add_epi32(luma, b_add));
                    let pixel = _mm256_or_si256(
                        _mm256_or_si256(b, _mm256_slli_epi32::<8>(g)),
                        _mm256_or_si256(_mm256_slli_epi32::<16>(r), alpha),
                    );
                    _mm256_storeu_si256(out_ptr as *mut __m256i, pixel);
                }
            }
        }
        blocks * 8
    }

    fn nv12(
        bytes: &[u8],
        (w, h): (u32, u32),
        stride: usize,
        colorimetry: YuvColorimetry,
        dst: &mut [u8],
    ) -> Option<()> {
        if w == 0
            || h == 0
            || !w.is_multiple_of(2)
            || !h.is_multiple_of(2)
            || stride < w as usize
            || bgra_len((w, h)) != Some(dst.len())
        {
            return None;
        }
        let width = w as usize;
        let height = h as usize;
        let uv_offset = stride.checked_mul(height)?;
        let last_uv_end =
            uv_offset.checked_add((height / 2 - 1).checked_mul(stride)?.checked_add(width)?)?;
        if bytes.len() < last_uv_end {
            return None;
        }
        let (y_plane, uv_plane) = bytes.split_at(uv_offset);
        let matrix = colorimetry.matrix();
        #[cfg(target_arch = "x86_64")]
        let avx2 = std::arch::is_x86_feature_detected!("avx2");
        #[cfg(not(target_arch = "x86_64"))]
        let avx2 = false;
        let out_row = width * 4;
        for (pair, out_pair) in dst.chunks_exact_mut(out_row * 2).enumerate() {
            let (out0, out1) = out_pair.split_at_mut(out_row);
            let y0_start = pair * 2 * stride;
            let y1_start = (pair * 2 + 1) * stride;
            let uv_start = pair * stride;
            let y0 = &y_plane[y0_start..y0_start + width];
            let y1 = &y_plane[y1_start..y1_start + width];
            let uv = &uv_plane[uv_start..uv_start + width];
            let done = if avx2 {
                #[cfg(target_arch = "x86_64")]
                // SAFETY: AVX2 support was verified via `is_x86_feature_detected!`.
                unsafe {
                    nv12_row_pair_avx2(y0, y1, uv, out0, out1, matrix)
                }
                #[cfg(not(target_arch = "x86_64"))]
                0
            } else {
                0
            };
            if done < width {
                nv12_row_pair_scalar(
                    &y0[done..],
                    &y1[done..],
                    &uv[done..],
                    &mut out0[done * 4..],
                    &mut out1[done * 4..],
                    matrix,
                );
            }
        }
        Some(())
    }

    fn fit(src: &[u8], (sw, sh): (u32, u32), dst: &mut [u8], (dw, dh): (u32, u32)) {
        let scale = (f64::from(dw) / f64::from(sw)).min(f64::from(dh) / f64::from(sh));
        let w = ((f64::from(sw) * scale).round() as u32).clamp(1, dw);
        let h = ((f64::from(sh) * scale).round() as u32).clamp(1, dh);
        let (left, top) = ((dw - w) / 2, (dh - h) / 2);
        dst.par_chunks_exact_mut(dw as usize * 4)
            .enumerate()
            .for_each(|(y, row)| {
                let y = y as u32;
                let source_row = (top..top + h).contains(&y).then(|| {
                    (u64::from(y - top) * u64::from(sh) / u64::from(h)) as usize * sw as usize
                });
                for (x, pixel) in row.chunks_exact_mut(4).enumerate() {
                    let x = x as u32;
                    if let Some(base) = source_row
                        && (left..left + w).contains(&x)
                    {
                        let sx = (u64::from(x - left) * u64::from(sw) / u64::from(w)) as usize;
                        let i = (base + sx) * 4;
                        pixel.copy_from_slice(&src[i..i + 4]);
                    } else {
                        pixel.copy_from_slice(&[0, 0, 0, 255]);
                    }
                }
            });
    }

    struct Decoder {
        mode: V4l2Mode,
        stride: usize,
        colorimetry: YuvColorimetry,
        turbo: Option<Turbo>,
        scratch: Vec<u8>,
    }
    impl Decoder {
        fn decode(
            &mut self,
            bytes: &[u8],
            output: (u32, u32),
            dst: &mut [u8],
        ) -> Option<&'static str> {
            let source = (self.mode.width, self.mode.height);
            if source != output
                && matches!(self.mode.fourcc, FOURCC_MJPG | FOURCC_JPEG)
                && dct_scale(source, output)
                && let Some(turbo) = self.turbo.as_mut()
                && turbo.decode(bytes, source, output, dst)
            {
                return Some("libturbojpeg");
            }
            let pixels = if source == output {
                &mut *dst
            } else {
                self.scratch.resize(bgra_len(source)?, 0);
                self.scratch.as_mut_slice()
            };
            let backend = if self.mode.fourcc == FOURCC_NV12 {
                nv12(bytes, source, self.stride, self.colorimetry, pixels)?;
                self.colorimetry.nv12_decoder_label()
            } else if self.mode.fourcc == FOURCC_YUYV {
                yuyv(bytes, source, self.stride, self.colorimetry, pixels)?;
                self.colorimetry.yuyv_decoder_label()
            } else if self
                .turbo
                .as_mut()
                .is_some_and(|t| t.decode(bytes, source, source, pixels))
            {
                "libturbojpeg"
            } else {
                rust_jpeg(bytes, source, pixels)?;
                "image-jpeg"
            };
            if source != output {
                fit(&self.scratch, source, dst, output);
            }
            Some(backend)
        }
    }

    fn decode_loop(
        slot: &Slot,
        mode: V4l2Mode,
        stride: usize,
        colorimetry: YuvColorimetry,
        output: (u32, u32),
        mut buffer: Vec<u8>,
        mut publish: impl FnMut(Vec<u8>, Instant) -> Vec<u8>,
    ) {
        let mut decoder = Decoder {
            mode,
            stride,
            colorimetry,
            turbo: if matches!(mode.fourcc, FOURCC_MJPG | FOURCC_JPEG) {
                Turbo::new()
            } else {
                None
            },
            scratch: Vec::new(),
        };
        let mut recycle = Vec::new();
        let mut backend = None;
        while let Some(frame) = slot.take(recycle) {
            if let Some(name) = decoder.decode(&frame.bytes, output, &mut buffer) {
                if backend.replace(name) != Some(name) {
                    tracing::info!(decoder = name, "V4L2 camera decoder selected");
                }
                if slot.state.lock().unwrap_or_else(|e| e.into_inner()).closed {
                    break;
                }
                buffer = publish(buffer, frame.at);
            }
            recycle = frame.bytes;
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn yuv_colorimetry_resolves_bt601_and_bt709_limited_and_full() {
            assert!(supports(FOURCC_NV12));
            assert!(supports(FOURCC_YUYV));
            assert!(supports(FOURCC_MJPG));
            for space in [0, 1, 5, 6, 8, 9] {
                // DEFAULT, SMPTE170M, 470_SYSTEM_M/BG, SRGB, OPRGB
                assert_eq!(
                    v4l2_yuv_colorimetry(space, 0, 0),
                    Some(YuvColorimetry::Bt601Limited)
                );
                assert_eq!(
                    v4l2_yuv_colorimetry(space, 1, 2),
                    Some(YuvColorimetry::Bt601Limited)
                );
                assert_eq!(
                    v4l2_yuv_colorimetry(space, 1, 1),
                    Some(YuvColorimetry::Bt601Full)
                );
                assert_eq!(
                    v4l2_yuv_colorimetry(space, 2, 2),
                    Some(YuvColorimetry::Bt709Limited)
                );
                assert_eq!(
                    v4l2_yuv_colorimetry(space, 2, 1),
                    Some(YuvColorimetry::Bt709Full)
                );
            }
            // REC709 (GoPro / Frameline v4l2loopback) and DCI_P3 default to BT.709 limited.
            for space in [3, 12] {
                assert_eq!(
                    v4l2_yuv_colorimetry(space, 0, 0),
                    Some(YuvColorimetry::Bt709Limited)
                );
                assert_eq!(
                    v4l2_yuv_colorimetry(space, 2, 2),
                    Some(YuvColorimetry::Bt709Limited)
                );
                assert_eq!(
                    v4l2_yuv_colorimetry(space, 4, 1),
                    Some(YuvColorimetry::Bt709Full)
                );
            }
            // V4L2_COLORSPACE_JPEG defaults to BT.601 full range.
            assert_eq!(
                v4l2_yuv_colorimetry(7, 0, 0),
                Some(YuvColorimetry::Bt601Full)
            );
            assert_eq!(
                v4l2_yuv_colorimetry(7, 1, 2),
                Some(YuvColorimetry::Bt601Limited)
            );
            // BT.2020, SMPTE240M, and unknown encodings/quantizations fall back to FFmpeg.
            for bad in [
                (10, 0, 0),
                (2, 0, 2),
                (3, 6, 2),
                (3, 8, 2),
                (3, 2, 99),
                (u32::MAX, 0, 0),
            ] {
                assert_eq!(v4l2_yuv_colorimetry(bad.0, bad.1, bad.2), None);
            }
        }

        #[test]
        fn negotiated_interval_reports_frames_per_second() {
            assert_eq!(timeperframe_fps(1, 15), Some(15.0));
            assert_eq!(timeperframe_fps(1001, 30000), Some(30000.0 / 1001.0));
            assert_eq!(timeperframe_fps(1, 0), None);
            assert_eq!(timeperframe_fps(0, 30), None);
        }

        #[test]
        fn drain_requeues_invalid_and_superseded_buffers() {
            let mut kept = None;
            let mut requeued = Vec::new();
            let mut dropped = 0;
            for (index, flags, bytes) in [(0, 0, 12), (1, BUFFER_ERROR, 12), (2, 0, 8), (3, 0, 0)] {
                let mut buf = Buffer::new(index);
                buf.flags = flags;
                buf.bytesused = bytes;
                if let Some(old) = select_latest(&mut kept, buf, &mut dropped) {
                    requeued.push(old.index);
                }
            }
            assert_eq!(requeued, [1, 0, 3]);
            assert_eq!(kept.unwrap().index, 2);
            assert_eq!(dropped, 1);
        }

        #[test]
        fn unread_frame_is_replaced_before_decode() {
            let slot = Slot::default();
            let at = Instant::now();
            assert!(!slot.submit(&mut vec![1], at));
            let mut newest = vec![2, 3];
            let later = at + Duration::from_millis(1);
            assert!(slot.submit(&mut newest, later));
            assert_eq!(newest, [1]);
            let frame = slot.take(Vec::new()).unwrap();
            assert_eq!(frame.bytes, [2, 3]);
            assert_eq!(frame.at, later);
            drop(CloseSlot(&slot));
            assert!(slot.take(frame.bytes).is_none());
        }

        #[test]
        fn timestamp_uses_monotonic_age_clamped_at_both_ends() {
            assert_eq!(
                monotonic_age(3_000_000, 2_987_000),
                Duration::from_millis(13)
            );
            assert_eq!(monotonic_age(3_000_000, 4_000_000), Duration::ZERO);
            assert_eq!(monotonic_age(3_000_000, 0), Duration::from_secs(2));
            let mut buf = Buffer::new(0);
            buf.flags = 0x4000;
            let before = Instant::now();
            assert!(capture_time(&buf) >= before);
        }

        #[test]
        fn jpeg_backends_publish_bgra() {
            const SIZE: (u32, u32) = (16, 16);
            let mut jpeg = Vec::new();
            image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 100)
                .encode(
                    &[210, 75, 18].repeat(256),
                    16,
                    16,
                    image::ExtendedColorType::Rgb8,
                )
                .unwrap();
            let rgb = image::load_from_memory(&jpeg).unwrap().into_rgb8();
            let mut bgra = vec![0; 1024];
            rust_jpeg(&jpeg, SIZE, &mut bgra).unwrap();
            for (p, color) in bgra.chunks_exact(4).zip(rgb.pixels()) {
                assert_eq!(p, [color[2], color[1], color[0], 255]);
            }
            if let Some(mut turbo) = Turbo::new() {
                let mut fast = vec![0; 1024];
                assert!(turbo.decode(&jpeg, SIZE, SIZE, &mut fast));
                for (p, reference) in fast.chunks_exact(4).zip(bgra.chunks_exact(4)) {
                    assert_eq!(p[3], 255);
                    assert!(
                        p[..3]
                            .iter()
                            .zip(reference)
                            .all(|(&a, &b)| a.abs_diff(b) <= 2)
                    );
                }
            }
            // A camera may leave the standard Huffman tables out entirely.
            let mut dht = Vec::new();
            let sos = jpeg_tables(&jpeg, |part| dht.extend_from_slice(part)).unwrap();
            let mut abbreviated = jpeg[..sos].to_vec();
            // DHT segments need not be consecutive in the encoder's header.
            let mut rest = dht.as_slice();
            while !rest.is_empty() {
                let len = 2 + u16::from_be_bytes([rest[2], rest[3]]) as usize;
                let at = abbreviated
                    .windows(len)
                    .position(|s| s == &rest[..len])
                    .unwrap();
                abbreviated.drain(at..at + len);
                rest = &rest[len..];
            }
            abbreviated.extend_from_slice(&jpeg[sos..]);
            let mut repaired = vec![0; 1024];
            rust_jpeg(&abbreviated, SIZE, &mut repaired).unwrap();
            assert_eq!(repaired, bgra);
        }

        #[test]
        fn padded_yuyv_fits_an_odd_output_and_rejects_short_rows() {
            let src = [16, 128, 16, 128, 99, 99, 235, 128, 235, 128];
            let mut pixels = [0; 16];
            yuyv(&src, (2, 2), 6, YuvColorimetry::Bt601Limited, &mut pixels).unwrap();
            assert_eq!(&pixels[..4], [0, 0, 0, 255]);
            assert_eq!(&pixels[8..12], [255; 4]);
            assert!(
                yuyv(
                    &src[..9],
                    (2, 2),
                    6,
                    YuvColorimetry::Bt601Limited,
                    &mut pixels
                )
                .is_none()
            );
            let mut fitted = [0; 5 * 3 * 4];
            fit(&pixels, (2, 2), &mut fitted, (5, 3));
            assert_eq!(&fitted[44..48], [255; 4]);
            assert_eq!(&fitted[56..60], [0, 0, 0, 255]);
        }

        #[test]
        fn nv12_decodes_bt709_and_bt601_with_stride_and_avx2_scalar_parity() {
            // BT.709 limited-range primaries (100% colour bars).
            for (y, cb, cr, expected_rgb) in [
                (16u8, 128u8, 128u8, [0u8, 0, 0]),
                (235, 128, 128, [255, 255, 255]),
                (63, 102, 240, [255, 0, 0]),
                (173, 42, 26, [0, 255, 0]),
                (32, 240, 118, [0, 0, 255]),
            ] {
                let src = [y, y, y, y, cb, cr];
                let mut bgra = [0u8; 16];
                nv12(&src, (2, 2), 2, YuvColorimetry::Bt709Limited, &mut bgra).unwrap();
                for px in bgra.chunks_exact(4) {
                    assert_eq!(px[3], 255);
                    assert!(
                        px[2].abs_diff(expected_rgb[0]) <= 1
                            && px[1].abs_diff(expected_rgb[1]) <= 1
                            && px[0].abs_diff(expected_rgb[2]) <= 1,
                        "BT.709 ({y},{cb},{cr}) -> BGRA {px:?}, expected RGB {expected_rgb:?}"
                    );
                }
            }

            // Strided NV12 (width=2, height=2, stride=4) + short-buffer rejection.
            let strided = [16, 235, 99, 99, 235, 16, 88, 88, 128, 128, 77, 77];
            let mut bgra = [0u8; 16];
            nv12(&strided, (2, 2), 4, YuvColorimetry::Bt709Limited, &mut bgra).unwrap();
            assert_eq!(&bgra[0..4], [0, 0, 0, 255]);
            assert_eq!(&bgra[4..8], [255, 255, 255, 255]);
            assert_eq!(&bgra[8..12], [255, 255, 255, 255]);
            assert_eq!(&bgra[12..16], [0, 0, 0, 255]);
            // Need at least uv_offset + width = 8 + 2 = 10 bytes.
            assert!(
                nv12(
                    &strided[..9],
                    (2, 2),
                    4,
                    YuvColorimetry::Bt709Limited,
                    &mut bgra
                )
                .is_none()
            );
            assert!(nv12(&strided, (3, 2), 4, YuvColorimetry::Bt709Limited, &mut bgra).is_none());

            // AVX2 vs scalar exact byte-for-byte parity across tail widths and all 4 matrices.
            for colorimetry in [
                YuvColorimetry::Bt601Limited,
                YuvColorimetry::Bt601Full,
                YuvColorimetry::Bt709Limited,
                YuvColorimetry::Bt709Full,
            ] {
                for width in [2usize, 8, 14, 16, 1918, 1920] {
                    let height = 4usize;
                    let stride = width + 4;
                    let len = stride * height + stride * (height / 2);
                    let src: Vec<u8> = (0..len).map(|i| ((i * 53 + 17) % 251) as u8).collect();
                    let mut fast = vec![0u8; width * height * 4];
                    nv12(
                        &src,
                        (width as u32, height as u32),
                        stride,
                        colorimetry,
                        &mut fast,
                    )
                    .unwrap();
                    let mut reference = vec![0u8; width * height * 4];
                    let (y_plane, uv_plane) = src.split_at(stride * height);
                    for pair in 0..height / 2 {
                        let (out0, out1) = reference
                            [pair * 2 * width * 4..(pair + 1) * 2 * width * 4]
                            .split_at_mut(width * 4);
                        nv12_row_pair_scalar(
                            &y_plane[pair * 2 * stride..pair * 2 * stride + width],
                            &y_plane[(pair * 2 + 1) * stride..(pair * 2 + 1) * stride + width],
                            &uv_plane[pair * stride..pair * stride + width],
                            out0,
                            out1,
                            colorimetry.matrix(),
                        );
                    }
                    assert_eq!(fast, reference, "{colorimetry:?} width={width}");
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fake_tree() -> (PathBuf, V4l2Roots) {
        let root = std::env::temp_dir().join(format!("videorc-v4l2-{}", uuid::Uuid::new_v4()));
        let sysfs = root.join("sys");
        let dev = root.join("dev");
        let by_id = root.join("by-id");
        let by_path = root.join("by-path");
        for (node, name, index) in [
            ("video0", "FaceTime HD Camera (Built-in): ", "0"),
            ("video1", "FaceTime HD Camera (Built-in): ", "1"),
            ("video2", "USB Cam", "0"),
            // Plan 214 A5: Videorc Camera's own loopback device, never listed.
            ("video42", "Videorc Camera", "0"),
        ] {
            std::fs::create_dir_all(sysfs.join(node)).unwrap();
            std::fs::write(sysfs.join(node).join("name"), format!("{name}\n")).unwrap();
            std::fs::write(sysfs.join(node).join("index"), format!("{index}\n")).unwrap();
        }
        std::fs::create_dir_all(&dev).unwrap();
        std::fs::create_dir_all(&by_id).unwrap();
        std::fs::create_dir_all(&by_path).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(
            "../../video0",
            by_id.join("usb-Apple_FaceTime-video-index0"),
        )
        .unwrap();
        (
            root,
            V4l2Roots {
                sysfs_class: sysfs,
                dev,
                by_id,
                by_path,
            },
        )
    }

    #[test]
    fn v4l2_ids_round_trip_device_paths() {
        let id = linux_v4l2_camera_id("/dev/v4l/by-id/usb-cam-video-index0");
        assert!(id.starts_with(LINUX_V4L2_CAMERA_PREFIX));
        assert_eq!(
            parse_linux_v4l2_camera_id(&id).as_deref(),
            Some("/dev/v4l/by-id/usb-cam-video-index0")
        );
        assert_eq!(
            parse_linux_v4l2_camera_id(&linux_v4l2_camera_id("video0")),
            None
        );
        assert_eq!(parse_linux_v4l2_camera_id("camera:linux-v4l2:zz"), None);
        assert_eq!(parse_linux_v4l2_camera_id("camera:windows-dshow:00"), None);
    }

    #[test]
    fn discovery_keeps_capture_nodes_names_them_and_prefers_stable_links() {
        let (root, roots) = fake_tree();
        let devices = list_v4l2_cameras(&roots, |path| {
            if path.ends_with("video2") {
                NodeAccess::PermissionDenied
            } else {
                NodeAccess::Ok
            }
        });
        let _ = std::fs::remove_dir_all(&root);

        assert_eq!(devices.len(), 2, "{devices:?}");
        assert!(
            devices.iter().all(|device| device.name != "Videorc Camera"),
            "Videorc Camera is never a source of itself (plan 214 A5): {devices:?}"
        );
        assert_eq!(devices[0].name, "FaceTime HD Camera (Built-in)");
        assert_eq!(devices[0].kind, DeviceKind::Camera);
        assert_eq!(devices[0].status, DeviceStatus::Available);
        // The fake tree lives under the temp dir, so compare whole ids (the
        // parser only accepts real `/dev/` paths).
        #[cfg(unix)]
        let stable = roots.by_id.join("usb-Apple_FaceTime-video-index0");
        #[cfg(not(unix))]
        let stable = roots.dev.join("video0");
        assert_eq!(
            devices[0].id,
            linux_v4l2_camera_id(&stable.to_string_lossy())
        );
        assert_eq!(devices[1].name, "USB Cam");
        assert_eq!(devices[1].status, DeviceStatus::PermissionRequired);
        assert!(
            devices[1]
                .detail
                .as_deref()
                .unwrap()
                .contains("`video` group")
        );
        assert_eq!(
            devices[1].id,
            linux_v4l2_camera_id(&roots.dev.join("video2").to_string_lossy())
        );
    }

    #[test]
    fn missing_sysfs_lists_nothing() {
        let roots = V4l2Roots {
            sysfs_class: PathBuf::from("/nonexistent/videorc/sysfs"),
            ..V4l2Roots::default()
        };
        assert!(list_v4l2_cameras(&roots, |_| NodeAccess::Ok).is_empty());
    }

    #[cfg(unix)]
    struct FakeUsbNode<'a> {
        node: &'a str,
        card_name: &'a str,
        usb_port: &'a str,
        vendor: &'a str,
        product: &'a str,
        serial: Option<&'a str>,
        by_id_name: Option<&'a str>,
        by_path_name: Option<&'a str>,
    }

    #[cfg(unix)]
    fn add_fake_usb_node(root: &Path, roots: &V4l2Roots, spec: FakeUsbNode<'_>) {
        let usb_dev = root.join("devices").join(spec.usb_port);
        let usb_iface = usb_dev.join(format!("{}:1.0", spec.usb_port));
        std::fs::create_dir_all(&usb_iface).unwrap();
        std::fs::write(usb_dev.join("idVendor"), format!("{}\n", spec.vendor)).unwrap();
        std::fs::write(usb_dev.join("idProduct"), format!("{}\n", spec.product)).unwrap();
        if let Some(serial) = spec.serial {
            std::fs::write(usb_dev.join("serial"), format!("{serial}\n")).unwrap();
        }
        let sysfs_node = roots.sysfs_class.join(spec.node);
        std::fs::create_dir_all(&sysfs_node).unwrap();
        std::fs::write(sysfs_node.join("name"), format!("{}\n", spec.card_name)).unwrap();
        std::fs::write(sysfs_node.join("index"), "0\n").unwrap();
        std::os::unix::fs::symlink(&usb_iface, sysfs_node.join("device")).unwrap();
        if let Some(link) = spec.by_id_name {
            std::os::unix::fs::symlink(format!("../../{}", spec.node), roots.by_id.join(link))
                .unwrap();
        }
        if let Some(link) = spec.by_path_name {
            std::os::unix::fs::symlink(format!("../../{}", spec.node), roots.by_path.join(link))
                .unwrap();
        }
    }

    #[cfg(unix)]
    fn empty_fake_roots(tag: &str) -> (PathBuf, V4l2Roots) {
        let root =
            std::env::temp_dir().join(format!("videorc-v4l2-{tag}-{}", uuid::Uuid::new_v4()));
        let roots = V4l2Roots {
            sysfs_class: root.join("sys"),
            dev: root.join("dev"),
            by_id: root.join("by-id"),
            by_path: root.join("by-path"),
        };
        std::fs::create_dir_all(&roots.sysfs_class).unwrap();
        std::fs::create_dir_all(&roots.dev).unwrap();
        std::fs::create_dir_all(&roots.by_id).unwrap();
        std::fs::create_dir_all(&roots.by_path).unwrap();
        (root, roots)
    }

    #[cfg(unix)]
    #[test]
    fn serial_less_twins_both_use_by_path_ids_even_when_one_has_a_by_id_link() {
        let (root, roots) = empty_fake_roots("twins-serial-less");
        // udev keeps one by-id link (pointing at video2) while video0 has none.
        add_fake_usb_node(
            &root,
            &roots,
            FakeUsbNode {
                node: "video0",
                card_name: "USB Camera",
                usb_port: "1-2.1",
                vendor: "046d",
                product: "0825",
                serial: None,
                by_id_name: None,
                by_path_name: Some("pci-0000:00:14.0-usb-0:2.1:1.0-video-index0"),
            },
        );
        add_fake_usb_node(
            &root,
            &roots,
            FakeUsbNode {
                node: "video2",
                card_name: "USB Camera",
                usb_port: "1-3",
                vendor: "046d",
                product: "0825",
                serial: None,
                by_id_name: Some("usb-046d_USB_Camera-video-index0"),
                by_path_name: Some("pci-0000:00:14.0-usb-0:3:1.0-video-index0"),
            },
        );
        let devices = list_v4l2_cameras(&roots, |_| NodeAccess::Ok);
        let _ = std::fs::remove_dir_all(&root);

        assert_eq!(devices.len(), 2);
        assert_eq!(
            devices[0].id,
            linux_v4l2_camera_id(
                &roots
                    .by_path
                    .join("pci-0000:00:14.0-usb-0:2.1:1.0-video-index0")
                    .to_string_lossy()
            )
        );
        assert_eq!(
            devices[1].id,
            linux_v4l2_camera_id(
                &roots
                    .by_path
                    .join("pci-0000:00:14.0-usb-0:3:1.0-video-index0")
                    .to_string_lossy()
            )
        );
        assert_ne!(devices[0].id, devices[1].id);
        assert!(devices[0].detail.as_deref().unwrap().contains("USB 1-2.1"));
        assert!(devices[1].detail.as_deref().unwrap().contains("USB 1-3"));
    }

    #[cfg(unix)]
    #[test]
    fn single_camera_and_distinct_serial_twins_keep_by_id_ids() {
        // Single serial-less camera keeps by-id so saved scenes keep working.
        let (root_single, roots_single) = empty_fake_roots("single-by-id");
        add_fake_usb_node(
            &root_single,
            &roots_single,
            FakeUsbNode {
                node: "video0",
                card_name: "USB Camera",
                usb_port: "1-2.1",
                vendor: "046d",
                product: "0825",
                serial: None,
                by_id_name: Some("usb-046d_USB_Camera-video-index0"),
                by_path_name: Some("pci-0000:00:14.0-usb-0:2.1:1.0-video-index0"),
            },
        );
        let single = list_v4l2_cameras(&roots_single, |_| NodeAccess::Ok);
        let _ = std::fs::remove_dir_all(&root_single);
        assert_eq!(single.len(), 1);
        assert_eq!(
            single[0].id,
            linux_v4l2_camera_id(
                &roots_single
                    .by_id
                    .join("usb-046d_USB_Camera-video-index0")
                    .to_string_lossy()
            )
        );

        // Twins with distinct USB serials both keep by-id.
        let (root_serial, roots_serial) = empty_fake_roots("twins-serial");
        add_fake_usb_node(
            &root_serial,
            &roots_serial,
            FakeUsbNode {
                node: "video0",
                card_name: "HD Pro Webcam C920",
                usb_port: "1-2.1",
                vendor: "046d",
                product: "0892",
                serial: Some("SERIAL-AAA"),
                by_id_name: Some("usb-046d_C920_SERIAL-AAA-video-index0"),
                by_path_name: Some("pci-0000:00:14.0-usb-0:2.1:1.0-video-index0"),
            },
        );
        add_fake_usb_node(
            &root_serial,
            &roots_serial,
            FakeUsbNode {
                node: "video2",
                card_name: "HD Pro Webcam C920",
                usb_port: "1-3",
                vendor: "046d",
                product: "0892",
                serial: Some("SERIAL-BBB"),
                by_id_name: Some("usb-046d_C920_SERIAL-BBB-video-index0"),
                by_path_name: Some("pci-0000:00:14.0-usb-0:3:1.0-video-index0"),
            },
        );
        let serial_twins = list_v4l2_cameras(&roots_serial, |_| NodeAccess::Ok);
        let _ = std::fs::remove_dir_all(&root_serial);
        assert_eq!(serial_twins.len(), 2);
        assert_eq!(
            serial_twins[0].id,
            linux_v4l2_camera_id(
                &roots_serial
                    .by_id
                    .join("usb-046d_C920_SERIAL-AAA-video-index0")
                    .to_string_lossy()
            )
        );
        assert_eq!(
            serial_twins[1].id,
            linux_v4l2_camera_id(
                &roots_serial
                    .by_id
                    .join("usb-046d_C920_SERIAL-BBB-video-index0")
                    .to_string_lossy()
            )
        );
    }

    #[cfg(unix)]
    #[test]
    fn twins_with_identical_serial_use_by_path_and_missing_by_path_is_refused() {
        let (root, roots) = empty_fake_roots("twins-dup-serial");
        add_fake_usb_node(
            &root,
            &roots,
            FakeUsbNode {
                node: "video0",
                card_name: "Cheap Cam",
                usb_port: "1-2",
                vendor: "1bcf",
                product: "2c99",
                serial: Some("0001"),
                by_id_name: Some("usb-Cheap_Cam_0001-video-index0"),
                by_path_name: Some("pci-0000:00:14.0-usb-0:2:1.0-video-index0"),
            },
        );
        add_fake_usb_node(
            &root,
            &roots,
            FakeUsbNode {
                node: "video2",
                card_name: "Cheap Cam",
                usb_port: "1-3",
                vendor: "1bcf",
                product: "2c99",
                serial: Some("0001"),
                by_id_name: Some("usb-Cheap_Cam_0001-video-index0-alt"),
                by_path_name: None,
            },
        );
        let devices = list_v4l2_cameras(&roots, |_| NodeAccess::Ok);
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(devices.len(), 2);
        assert_eq!(devices[0].status, DeviceStatus::Available);
        assert_eq!(
            devices[0].id,
            linux_v4l2_camera_id(
                &roots
                    .by_path
                    .join("pci-0000:00:14.0-usb-0:2:1.0-video-index0")
                    .to_string_lossy()
            )
        );
        // The twin lacking a by-path link is refused rather than given unstable /dev/video2.
        assert_eq!(devices[1].status, DeviceStatus::Unavailable);
        assert!(devices[1].detail.as_deref().unwrap().contains("by-path"));
    }

    #[cfg(unix)]
    #[test]
    fn single_webcam_with_colour_and_ir_nodes_and_non_usb_loopbacks_are_not_twins() {
        // 1. One USB webcam on port 1-4 exposing both RGB (video0) and IR
        // (video2) index-0 capture nodes with the same serial keeps by-id.
        let (root_ir, roots_ir) = empty_fake_roots("rgb-ir-single-usb");
        add_fake_usb_node(
            &root_ir,
            &roots_ir,
            FakeUsbNode {
                node: "video0",
                card_name: "Integrated Camera",
                usb_port: "1-4",
                vendor: "04f2",
                product: "b6d9",
                serial: Some("0001"),
                by_id_name: Some("usb-Integrated_Camera_0001-video-index0"),
                by_path_name: Some("pci-0000:00:14.0-usb-0:4:1.0-video-index0"),
            },
        );
        // Second interface on the same physical USB device (`1-4:1.2`).
        let ir_iface = root_ir.join("devices/1-4/1-4:1.2");
        std::fs::create_dir_all(&ir_iface).unwrap();
        let v2 = roots_ir.sysfs_class.join("video2");
        std::fs::create_dir_all(&v2).unwrap();
        std::fs::write(v2.join("name"), "Integrated Camera\n").unwrap();
        std::fs::write(v2.join("index"), "0\n").unwrap();
        std::os::unix::fs::symlink(&ir_iface, v2.join("device")).unwrap();
        std::os::unix::fs::symlink(
            "../../video2",
            roots_ir
                .by_id
                .join("usb-Integrated_Camera_0001-video-index0-ir"),
        )
        .unwrap();
        std::os::unix::fs::symlink(
            "../../video2",
            roots_ir
                .by_path
                .join("pci-0000:00:14.0-usb-0:4:1.2-video-index0"),
        )
        .unwrap();
        let rgb_ir = list_v4l2_cameras(&roots_ir, |_| NodeAccess::Ok);
        let _ = std::fs::remove_dir_all(&root_ir);
        assert_eq!(rgb_ir.len(), 2);
        assert_eq!(
            rgb_ir[0].id,
            linux_v4l2_camera_id(
                &roots_ir
                    .by_id
                    .join("usb-Integrated_Camera_0001-video-index0")
                    .to_string_lossy()
            )
        );
        assert_eq!(
            rgb_ir[1].id,
            linux_v4l2_camera_id(
                &roots_ir
                    .by_id
                    .join("usb-Integrated_Camera_0001-video-index0-ir")
                    .to_string_lossy()
            )
        );

        // 2. Two non-USB v4l2loopback devices with the same card name have no
        // by-path links and stay Available (not marked Unavailable as USB twins).
        let (root_lb, roots_lb) = empty_fake_roots("non-usb-loopback");
        for node in ["video10", "video11"] {
            let dir = roots_lb.sysfs_class.join(node);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("name"), "Dummy video device\n").unwrap();
            std::fs::write(dir.join("index"), "0\n").unwrap();
        }
        let loopbacks = list_v4l2_cameras(&roots_lb, |_| NodeAccess::Ok);
        let _ = std::fs::remove_dir_all(&root_lb);
        assert_eq!(loopbacks.len(), 2);
        assert!(
            loopbacks
                .iter()
                .all(|device| device.status == DeviceStatus::Available),
            "{loopbacks:?}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn linux_sticky_ids_and_alternate_ids_survive_twin_plug_and_unplug() {
        let (root, roots) = empty_fake_roots("linux-sticky");
        let by_id_link = "usb-046d_USB_Camera-video-index0";
        let by_path_1 = "pci-0000:00:14.0-usb-0:2.1:1.0-video-index0";
        let by_path_2 = "pci-0000:00:14.0-usb-0:3:1.0-video-index0";
        let by_id_id = linux_v4l2_camera_id(&roots.by_id.join(by_id_link).to_string_lossy());
        let by_path_1_id = linux_v4l2_camera_id(&roots.by_path.join(by_path_1).to_string_lossy());
        let by_path_2_id = linux_v4l2_camera_id(&roots.by_path.join(by_path_2).to_string_lossy());

        add_fake_usb_node(
            &root,
            &roots,
            FakeUsbNode {
                node: "video0",
                card_name: "USB Camera",
                usb_port: "1-2.1",
                vendor: "046d",
                product: "0825",
                serial: None,
                by_id_name: Some(by_id_link),
                by_path_name: Some(by_path_1),
            },
        );
        let mut state = LinuxCameraStickyIds::default();
        // 1. Alone: id is by-id, alternate_id is by-path.
        let alone = list_v4l2_cameras_with_state(&roots, |_| NodeAccess::Ok, &mut state);
        assert_eq!(alone[0].id, by_id_id);
        assert_eq!(
            alone[0].alternate_id.as_deref(),
            Some(by_path_1_id.as_str())
        );

        // 2. Plug in twin 2 (udev rewrites by-id to video2): twin 1 gets
        // by_path_1 + alternate_id = by_id_id, twin 2 gets by_path_2 + None.
        let _ = std::fs::remove_file(roots.by_id.join(by_id_link));
        add_fake_usb_node(
            &root,
            &roots,
            FakeUsbNode {
                node: "video2",
                card_name: "USB Camera",
                usb_port: "1-3",
                vendor: "046d",
                product: "0825",
                serial: None,
                by_id_name: Some(by_id_link),
                by_path_name: Some(by_path_2),
            },
        );
        let both = list_v4l2_cameras_with_state(&roots, |_| NodeAccess::Ok, &mut state);
        assert_eq!(both[0].id, by_path_1_id);
        assert_eq!(both[0].alternate_id.as_deref(), Some(by_id_id.as_str()));
        assert_eq!(both[1].id, by_path_2_id);
        assert_eq!(both[1].alternate_id, None);
        assert_eq!(
            state.alternate_id_for(&by_path_1_id).as_deref(),
            Some(by_id_id.as_str())
        );
        assert_eq!(state.alternate_id_for(&by_path_2_id), None);

        // 3. Unplug twin 1: twin 2 keeps sticky by_path_2_id in this run and
        // does NOT steal twin 1's by-id as its alternate_id.
        let _ = std::fs::remove_dir_all(roots.sysfs_class.join("video0"));
        let _ = std::fs::remove_file(roots.by_path.join(by_path_1));
        let remaining = list_v4l2_cameras_with_state(&roots, |_| NodeAccess::Ok, &mut state);
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].id, by_path_2_id);
        assert_eq!(remaining[0].alternate_id, None);
    }

    #[cfg(unix)]
    #[test]
    fn linux_swapping_camera_in_same_port_drops_old_owner_and_running_path_stays_pinned() {
        let (root, roots) = empty_fake_roots("linux-swap-and-pin");
        let by_path_a = "pci-0000:00:14.0-usb-0:2.1:1.0-video-index0";
        let by_path_b = "pci-0000:00:14.0-usb-0:3:1.0-video-index0";
        let brio_by_id = "usb-Logitech_BRIO-video-index0";
        let usb_by_id = "usb-046d_USB_Camera-video-index0";

        let brio_id = linux_v4l2_camera_id(&roots.by_id.join(brio_by_id).to_string_lossy());
        let usb_id = linux_v4l2_camera_id(&roots.by_id.join(usb_by_id).to_string_lossy());
        let path_a_str = roots.by_path.join(by_path_a).to_string_lossy().into_owned();
        let path_a_id = linux_v4l2_camera_id(&path_a_str);
        let usb_by_id_str = roots.by_id.join(usb_by_id).to_string_lossy().into_owned();

        // Create fake /dev/video0 and /dev/video2 files so canonicalize works.
        std::fs::write(roots.dev.join("video0"), b"").unwrap();
        std::fs::write(roots.dev.join("video2"), b"").unwrap();

        let mut state = LinuxCameraStickyIds::default();
        // 1. BRIO alone in port A.
        add_fake_usb_node(
            &root,
            &roots,
            FakeUsbNode {
                node: "video0",
                card_name: "BRIO",
                usb_port: "1-2.1",
                vendor: "046d",
                product: "085e",
                serial: Some("BRIO-1"),
                by_id_name: Some(brio_by_id),
                by_path_name: Some(by_path_a),
            },
        );
        let step1 = list_v4l2_cameras_with_state(&roots, |_| NodeAccess::Ok, &mut state);
        assert_eq!(step1[0].id, brio_id);

        // 2. Swap BRIO out of port A for USB Camera alone in port A.
        let _ = std::fs::remove_dir_all(roots.sysfs_class.join("video0"));
        let _ = std::fs::remove_file(roots.by_id.join(brio_by_id));
        let _ = std::fs::remove_file(roots.by_path.join(by_path_a));
        add_fake_usb_node(
            &root,
            &roots,
            FakeUsbNode {
                node: "video0",
                card_name: "USB Camera",
                usb_port: "1-2.1",
                vendor: "046d",
                product: "0825",
                serial: None,
                by_id_name: Some(usb_by_id),
                by_path_name: Some(by_path_a),
            },
        );
        let step2 = list_v4l2_cameras_with_state(&roots, |_| NodeAccess::Ok, &mut state);
        assert_eq!(step2[0].id, usb_id);
        assert_eq!(step2[0].alternate_id.as_deref(), Some(path_a_id.as_str()));
        // Running path pinned from by-id -> by-path A (video0).
        assert_eq!(
            resolve_linux_v4l2_running_path_with_state(&roots, &usb_by_id_str, &state),
            Some(path_a_str.clone())
        );

        // 3. Plug twin USB Camera into port B (udev moves by-id -> video2).
        let _ = std::fs::remove_file(roots.by_id.join(usb_by_id));
        add_fake_usb_node(
            &root,
            &roots,
            FakeUsbNode {
                node: "video2",
                card_name: "USB Camera",
                usb_port: "1-3",
                vendor: "046d",
                product: "0825",
                serial: None,
                by_id_name: Some(usb_by_id),
                by_path_name: Some(by_path_b),
            },
        );
        let step3 = list_v4l2_cameras_with_state(&roots, |_| NodeAccess::Ok, &mut state);
        assert_eq!(step3.len(), 2);
        // Port A MUST get usb_id (never stale brio_id!).
        assert_eq!(step3[0].id, path_a_id);
        assert_eq!(step3[0].alternate_id.as_deref(), Some(usb_id.as_str()));
        assert_ne!(step3[0].alternate_id.as_deref(), Some(brio_id.as_str()));
        assert_eq!(step3[1].alternate_id, None);
        // Even though udev moved usb_by_id to video2, restarting camera 1 via
        // usb_by_id STILL resolves to port A (video0), never video2.
        assert_eq!(
            resolve_linux_v4l2_running_path_with_state(&roots, &usb_by_id_str, &state),
            Some(path_a_str.clone())
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    fn linux_single_webcam_moved_to_another_port_keeps_by_id_and_updates_by_path_alternate() {
        let (root, roots) = empty_fake_roots("linux-move-port");
        let by_id_name = "usb-Logitech_C920_S1-video-index0";
        let by_path_a = "pci-0000:00:14.0-usb-0:2:1.0-video-index0";
        let by_path_b = "pci-0000:00:14.0-usb-0:7:1.0-video-index0";
        let by_id_path = roots.by_id.join(by_id_name).to_string_lossy().into_owned();
        let path_a = roots.by_path.join(by_path_a).to_string_lossy().into_owned();
        let path_b = roots.by_path.join(by_path_b).to_string_lossy().into_owned();
        let by_id_id = linux_v4l2_camera_id(&by_id_path);
        let path_a_id = linux_v4l2_camera_id(&path_a);
        let path_b_id = linux_v4l2_camera_id(&path_b);
        std::fs::write(roots.dev.join("video0"), b"").unwrap();

        let mut state = LinuxCameraStickyIds::default();
        add_fake_usb_node(
            &root,
            &roots,
            FakeUsbNode {
                node: "video0",
                card_name: "C920",
                usb_port: "1-2",
                vendor: "046d",
                product: "082d",
                serial: Some("S1"),
                by_id_name: Some(by_id_name),
                by_path_name: Some(by_path_a),
            },
        );
        let in_port_a = list_v4l2_cameras_with_state(&roots, |_| NodeAccess::Ok, &mut state);
        assert_eq!(in_port_a[0].id, by_id_id);
        assert_eq!(
            in_port_a[0].alternate_id.as_deref(),
            Some(path_a_id.as_str())
        );
        assert_eq!(
            resolve_linux_v4l2_running_path_with_state(&roots, &by_id_path, &state),
            Some(path_a.clone())
        );

        // Unplug from port A and plug the same camera into port B.
        let _ = std::fs::remove_dir_all(roots.sysfs_class.join("video0"));
        let _ = std::fs::remove_file(roots.by_id.join(by_id_name));
        let _ = std::fs::remove_file(roots.by_path.join(by_path_a));
        add_fake_usb_node(
            &root,
            &roots,
            FakeUsbNode {
                node: "video0",
                card_name: "C920",
                usb_port: "1-7",
                vendor: "046d",
                product: "082d",
                serial: Some("S1"),
                by_id_name: Some(by_id_name),
                by_path_name: Some(by_path_b),
            },
        );
        let in_port_b = list_v4l2_cameras_with_state(&roots, |_| NodeAccess::Ok, &mut state);
        assert_eq!(in_port_b[0].id, by_id_id);
        assert_eq!(
            in_port_b[0].alternate_id.as_deref(),
            Some(path_b_id.as_str())
        );
        assert_eq!(
            resolve_linux_v4l2_running_path_with_state(&roots, &by_id_path, &state),
            Some(path_b.clone())
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    /// G13dw on #3416: the first of two identical cameras is unplugged, then the
    /// second is moved, alone, to a port not used before in this run. It must
    /// never take the first one's id: which of the two it is cannot be told.
    #[cfg(unix)]
    #[test]
    fn linux_an_identical_camera_moved_alone_never_takes_the_missing_ones_id() {
        for serial in [None, Some("S1")] {
            let (root, roots) = empty_fake_roots("linux-moved-twin");
            let by_id_name = "usb-046d_USB_Camera-video-index0";
            let by_id_path = roots.by_id.join(by_id_name).to_string_lossy().into_owned();
            let by_id_id = linux_v4l2_camera_id(&by_id_path);
            let port = |port: &str| format!("pci-0000:00:14.0-usb-0:{port}:1.0-video-index0");
            let path = |name: &str| {
                roots
                    .by_path
                    .join(port(name))
                    .to_string_lossy()
                    .into_owned()
            };
            let plug = |node: &str, name: &str| {
                std::fs::write(roots.dev.join(node), b"").unwrap();
                let _ = std::fs::remove_file(roots.by_id.join(by_id_name));
                add_fake_usb_node(
                    &root,
                    &roots,
                    FakeUsbNode {
                        node,
                        card_name: "USB Camera",
                        usb_port: &format!("1-{name}"),
                        vendor: "046d",
                        product: "0825",
                        serial,
                        by_id_name: Some(by_id_name),
                        by_path_name: Some(&port(name)),
                    },
                );
            };
            let unplug = |node: &str, name: &str| {
                let _ = std::fs::remove_dir_all(roots.sysfs_class.join(node));
                let _ = std::fs::remove_file(roots.by_path.join(port(name)));
            };
            let mut state = LinuxCameraStickyIds::default();
            let list = |state: &mut LinuxCameraStickyIds| {
                list_v4l2_cameras_with_state(&roots, |_| NodeAccess::Ok, state)
            };

            plug("video0", "2");
            assert_eq!(list(&mut state)[0].id, by_id_id);
            plug("video2", "3");
            assert_eq!(list(&mut state).len(), 2);
            unplug("video0", "2");
            assert_eq!(list(&mut state)[0].id, linux_v4l2_camera_id(&path("3")));
            unplug("video2", "3");
            let _ = std::fs::remove_file(roots.by_id.join(by_id_name));
            assert!(list(&mut state).is_empty());

            // The second camera in a new port: known by that port only.
            plug("video0", "7");
            let moved = list(&mut state);
            assert_eq!(moved.len(), 1);
            assert_eq!(moved[0].id, linux_v4l2_camera_id(&path("7")));
            assert_eq!(moved[0].alternate_id, None);
            assert_eq!(state.alternate_id_for(&by_id_id), None);
            // The first camera's saved id still means its own, empty port.
            assert_eq!(
                resolve_linux_v4l2_running_path_with_state(&roots, &by_id_path, &state),
                Some(path("2"))
            );

            // The first camera back in its own port is itself again.
            plug("video2", "2");
            let both = list(&mut state);
            let first = both
                .iter()
                .find(|camera| camera.id == linux_v4l2_camera_id(&path("2")))
                .expect("the first camera's port");
            assert_eq!(first.alternate_id.as_deref(), Some(by_id_id.as_str()));
            let _ = std::fs::remove_dir_all(&root);
        }
    }

    /// Two identical cameras from the start: no port ever had the shared id
    /// alone, so a scene saved with it shows a missing camera, not the one
    /// udev's link happens to point at.
    #[cfg(unix)]
    #[test]
    fn linux_a_shared_id_no_port_ever_had_opens_no_camera() {
        let (root, roots) = empty_fake_roots("linux-shared-id");
        let by_id_name = "usb-046d_USB_Camera-video-index0";
        let by_id_path = roots.by_id.join(by_id_name).to_string_lossy().into_owned();
        for (node, port) in [("video0", "2"), ("video2", "3")] {
            std::fs::write(roots.dev.join(node), b"").unwrap();
            let _ = std::fs::remove_file(roots.by_id.join(by_id_name));
            add_fake_usb_node(
                &root,
                &roots,
                FakeUsbNode {
                    node,
                    card_name: "USB Camera",
                    usb_port: &format!("1-{port}"),
                    vendor: "046d",
                    product: "0825",
                    serial: None,
                    by_id_name: Some(by_id_name),
                    by_path_name: Some(&format!("pci-0000:00:14.0-usb-0:{port}:1.0-video-index0")),
                },
            );
        }
        let mut state = LinuxCameraStickyIds::default();
        assert_eq!(
            list_v4l2_cameras_with_state(&roots, |_| NodeAccess::Ok, &mut state).len(),
            2
        );
        assert_eq!(
            resolve_linux_v4l2_running_path_with_state(&roots, &by_id_path, &state),
            None
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    fn mode(code: &[u8; 4], width: u32, height: u32, max_fps: f64) -> V4l2Mode {
        V4l2Mode {
            fourcc: fourcc(code),
            width,
            height,
            min_fps: 1.0,
            max_fps,
        }
    }

    /// The lid camera on ogre (FaceTime HD over the T2): NV12 and YUYV at
    /// 1280x720 and 640x480, 1-30 fps (`v4l2-ctl --list-formats-ext`).
    fn facetime_hd() -> Vec<V4l2Mode> {
        vec![
            mode(b"NV12", 1280, 720, 30.0),
            mode(b"NV12", 640, 480, 30.0),
            mode(b"YUYV", 1280, 720, 30.0),
            mode(b"YUYV", 640, 480, 30.0),
        ]
    }

    /// A typical USB 2 webcam: raw 1080p crawls, MJPEG does 30 everywhere.
    fn usb_webcam() -> Vec<V4l2Mode> {
        vec![
            mode(b"YUYV", 1920, 1080, 5.0),
            mode(b"YUYV", 1280, 720, 10.0),
            mode(b"YUYV", 640, 480, 30.0),
            mode(b"MJPG", 1920, 1080, 30.0),
            mode(b"MJPG", 1280, 720, 30.0),
            mode(b"MJPG", 640, 480, 30.0),
            mode(b"H264", 1920, 1080, 30.0),
        ]
    }

    #[test]
    fn fourccs_label_and_map_to_ffmpeg_input_formats() {
        assert_eq!(fourcc(b"NV12"), 0x3231_564e);
        assert_eq!(fourcc_label(fourcc(b"NV12")), "NV12");
        assert_eq!(fourcc_label(fourcc(b"Y16 ")), "Y16");
        assert_eq!(ffmpeg_input_format(fourcc(b"MJPG")), Some("mjpeg"));
        assert_eq!(ffmpeg_input_format(fourcc(b"YUYV")), Some("yuyv422"));
        assert_eq!(ffmpeg_input_format(fourcc(b"NV12")), Some("nv12"));
        assert_eq!(ffmpeg_input_format(fourcc(b"H264")), None);
    }

    #[test]
    fn the_facetime_camera_gets_its_native_720p_nv12_on_a_1080p_canvas() {
        // The plan 257 evidence: the old path asked this camera for 1080p
        // and scaled 720p up on the CPU (~180 % CPU).
        assert_eq!(
            choose_v4l2_mode(&facetime_hd(), (1920, 1080), 30),
            Some(mode(b"NV12", 1280, 720, 30.0))
        );
        // A 480p canvas takes the camera's 480p mode, not a downscale.
        assert_eq!(
            choose_v4l2_mode(&facetime_hd(), (640, 480), 30),
            Some(mode(b"NV12", 640, 480, 30.0))
        );
    }

    #[test]
    fn usb_cameras_take_mjpeg_above_720p_and_raw_at_or_below() {
        assert_eq!(
            choose_v4l2_mode(&usb_webcam(), (1920, 1080), 30),
            Some(mode(b"MJPG", 1920, 1080, 30.0))
        );
        // At 720p raw would win, but it only does 10 fps here.
        assert_eq!(
            choose_v4l2_mode(&usb_webcam(), (1280, 720), 30),
            Some(mode(b"MJPG", 1280, 720, 30.0))
        );
        assert_eq!(
            choose_v4l2_mode(&usb_webcam(), (640, 480), 30),
            Some(mode(b"YUYV", 640, 480, 30.0))
        );
        // A raw 720p30 mode beats MJPEG at 720p: no JPEG decode.
        let mut fast_raw = usb_webcam();
        fast_raw.push(mode(b"YUYV", 1280, 720, 30.0));
        assert_eq!(
            choose_v4l2_mode(&fast_raw, (1280, 720), 30),
            Some(mode(b"YUYV", 1280, 720, 30.0))
        );
        // A portrait canvas keeps the landscape 1080p mode: it is within the
        // canvas's long side and the most 9:16 picture there.
        assert_eq!(
            choose_v4l2_mode(&usb_webcam(), (1080, 1920), 30),
            Some(mode(b"MJPG", 1920, 1080, 30.0))
        );
    }

    #[test]
    fn a_vertical_canvas_takes_the_mode_with_the_most_9_16_picture() {
        // Portrait camera plan, L2: 1920x1440 gives 810x1440 of 9:16
        // picture, 1920x1080 only 608x1080.
        let modes = vec![
            mode(b"MJPG", 1920, 1080, 30.0),
            mode(b"MJPG", 1920, 1440, 30.0),
        ];
        assert_eq!(
            choose_v4l2_mode(&modes, (1080, 1920), 30),
            Some(mode(b"MJPG", 1920, 1440, 30.0))
        );
        // 4K is not picked over 1920x1440 on a 1080p-class canvas.
        let with_4k = vec![
            mode(b"MJPG", 3840, 2160, 30.0),
            mode(b"MJPG", 1920, 1440, 30.0),
        ];
        for canvas in [(1080, 1920), (1920, 1080)] {
            assert_eq!(
                choose_v4l2_mode(&with_4k, canvas, 30),
                Some(mode(b"MJPG", 1920, 1440, 30.0)),
                "{canvas:?} canvas"
            );
        }
    }

    #[test]
    fn a_mode_within_the_canvas_long_side_beats_any_bigger_one() {
        // Neon on #3071: capped to 1920x1440 these 4:3 modes give more 9:16
        // picture than 1080p, but open a 5-12 MP mode and scale it on the CPU.
        for (width, height) in [(2592, 1944), (3840, 2880), (4032, 3024)] {
            let modes = [
                mode(b"MJPG", 1920, 1080, 30.0),
                mode(b"MJPG", width, height, 30.0),
            ];
            assert_eq!(
                choose_v4l2_mode(&modes, (1080, 1920), 30),
                Some(mode(b"MJPG", 1920, 1080, 30.0)),
                "{width}x{height}"
            );
        }
        // A stepwise 5 MP camera lists no 1920x1440: it keeps 1080p.
        let stepwise: Vec<_> = stepwise_sizes((160, 2592, 16), (120, 1944, 8))
            .into_iter()
            .map(|(width, height)| mode(b"MJPG", width, height, 30.0))
            .collect();
        assert_eq!(
            choose_v4l2_mode(&stepwise, (1080, 1920), 30),
            Some(mode(b"MJPG", 1920, 1080, 30.0))
        );
        for (width, height) in [(2160, 3840), (2160, 2160)] {
            let modes = [
                mode(b"MJPG", 1920, 1440, 30.0),
                mode(b"MJPG", width, height, 30.0),
            ];
            assert_eq!(
                choose_v4l2_mode(&modes, (1080, 1920), 30),
                Some(mode(b"MJPG", 1920, 1440, 30.0)),
                "{width}x{height}"
            );
        }
        // A 1080p canvas with no 1080p mode keeps 720p over 4K, as on main.
        let modes = [
            mode(b"MJPG", 1280, 720, 30.0),
            mode(b"MJPG", 3840, 2160, 30.0),
        ];
        assert_eq!(
            choose_v4l2_mode(&modes, (1920, 1080), 30),
            Some(mode(b"MJPG", 1280, 720, 30.0))
        );
        // Linux never scales a bigger mode down while a smaller one exists,
        // as on main: a 1280x720 canvas keeps 640x360.
        let modes = [
            mode(b"MJPG", 640, 360, 30.0),
            mode(b"MJPG", 1920, 1080, 30.0),
            mode(b"MJPG", 3840, 2160, 30.0),
        ];
        assert_eq!(
            choose_v4l2_mode(&modes, (1280, 720), 30),
            Some(mode(b"MJPG", 640, 360, 30.0))
        );
        // Only bigger modes: the smallest that covers the canvas.
        let modes = [
            mode(b"MJPG", 3840, 2160, 30.0),
            mode(b"MJPG", 1920, 1080, 30.0),
        ];
        assert_eq!(
            choose_v4l2_mode(&modes, (640, 360), 30),
            Some(mode(b"MJPG", 1920, 1080, 30.0))
        );
    }

    #[test]
    fn portrait_only_and_square_cases_rank_by_the_canvas_shape() {
        let portrait = [
            mode(b"MJPG", 720, 1280, 30.0),
            mode(b"MJPG", 1080, 1920, 30.0),
        ];
        assert_eq!(
            choose_v4l2_mode(&portrait, (1920, 1080), 30),
            Some(mode(b"MJPG", 1080, 1920, 30.0))
        );
        let square_canvas = [
            mode(b"MJPG", 1920, 1080, 30.0),
            mode(b"MJPG", 1080, 1080, 30.0),
        ];
        assert_eq!(
            choose_v4l2_mode(&square_canvas, (1080, 1080), 30),
            Some(mode(b"MJPG", 1080, 1080, 30.0))
        );
    }

    #[test]
    fn rate_then_size_decides_when_modes_fall_short() {
        // Nothing fits a 360p canvas: the smallest oversized mode.
        assert_eq!(
            choose_v4l2_mode(&facetime_hd(), (640, 360), 30),
            Some(mode(b"NV12", 640, 480, 30.0))
        );
        // 60 fps asked, nothing reaches it: the fastest mode wins over size.
        let modes = vec![
            mode(b"YUYV", 1280, 720, 10.0),
            mode(b"YUYV", 640, 480, 30.0),
        ];
        assert_eq!(
            choose_v4l2_mode(&modes, (1280, 720), 60),
            Some(mode(b"YUYV", 640, 480, 30.0))
        );
        // 29.97 counts as 30.
        let ntsc = vec![
            mode(b"NV12", 1280, 720, 29.97),
            mode(b"NV12", 640, 480, 60.0),
        ];
        assert_eq!(
            choose_v4l2_mode(&ntsc, (1920, 1080), 30),
            Some(mode(b"NV12", 1280, 720, 29.97))
        );
        // Only formats FFmpeg is asked for by name are ever chosen.
        assert_eq!(
            choose_v4l2_mode(&[mode(b"H264", 1920, 1080, 30.0)], (1920, 1080), 30),
            None
        );
        assert_eq!(choose_v4l2_mode(&[], (1920, 1080), 30), None);
    }

    #[test]
    fn size_summary_merges_formats_per_size_biggest_first() {
        let summary = v4l2_size_summary(&usb_webcam());
        let sizes: Vec<_> = summary
            .iter()
            .map(|size| (size.width, size.height, size.max_fps))
            .collect();
        assert_eq!(
            sizes,
            [(1920, 1080, 30.0), (1280, 720, 30.0), (640, 480, 30.0)]
        );
        assert_eq!(largest_v4l2_size(&facetime_hd()), Some((1280, 720)));
        assert_eq!(largest_v4l2_size(&[]), None);
    }

    #[test]
    fn stepwise_cameras_offer_their_largest_and_the_common_sizes_they_allow() {
        assert_eq!(
            stepwise_sizes((160, 1920, 16), (120, 1080, 8)),
            [(1920, 1080), (1280, 720), (640, 480), (640, 360)]
        );
        assert_eq!(
            stepwise_sizes((320, 800, 0), (240, 600, 0)),
            [(800, 600), (640, 480), (640, 360)]
        );
    }

    #[test]
    fn ioctl_numbers_and_rates_match_the_kernel_headers() {
        // videodev2.h on x86_64 and aarch64.
        assert_eq!(ioctl::VIDIOC_ENUM_FMT, 0xC040_5602);
        assert_eq!(ioctl::VIDIOC_ENUM_FRAMESIZES, 0xC02C_564A);
        assert_eq!(ioctl::VIDIOC_ENUM_FRAMEINTERVALS, 0xC034_564B);
        let interval = |kind, data| ioctl::FrmIvalEnum {
            index: 0,
            pixel_format: 0,
            width: 0,
            height: 0,
            kind,
            data,
            reserved: [0; 2],
        };
        assert_eq!(
            ioctl::fps_range(&[
                interval(1, [1, 30, 0, 0, 0, 0]),
                interval(1, [1001, 30000, 0, 0, 0, 0]),
                interval(1, [1, 5, 0, 0, 0, 0]),
            ]),
            Some((5.0, 30.0))
        );
        // Stepwise: 1/60 s to 1/2 s.
        assert_eq!(
            ioctl::fps_range(&[interval(3, [1, 60, 1, 2, 1, 1])]),
            Some((2.0, 60.0))
        );
        assert_eq!(ioctl::fps_range(&[interval(1, [0, 0, 0, 0, 0, 0])]), None);
        let discrete = ioctl::FrmSizeEnum {
            index: 0,
            pixel_format: 0,
            kind: 1,
            data: [1280, 720, 0, 0, 0, 0],
            reserved: [0; 2],
        };
        assert_eq!(ioctl::sizes_of(&discrete), [(1280, 720)]);
    }

    #[test]
    fn a_native_mode_still_locks_the_pipe_size_while_converting() {
        let args = v4l2_preview_ffmpeg_args(
            "/dev/video0",
            (1280, 720),
            30,
            &V4l2CaptureRequest::Mode(mode(b"NV12", 1280, 720, 30.0)),
        );
        assert_eq!(
            args,
            [
                "-hide_banner",
                "-loglevel",
                "warning",
                "-nostdin",
                "-f",
                "v4l2",
                "-input_format",
                "nv12",
                "-framerate",
                "30",
                "-video_size",
                "1280x720",
                "-i",
                "/dev/video0",
                "-an",
                "-vf",
                "format=yuv420p,scale=1280:720,format=bgra",
                "-fps_mode",
                "passthrough",
                "-f",
                "rawvideo",
                "-pix_fmt",
                "bgra",
                "-"
            ]
        );
    }

    #[test]
    fn a_native_mjpeg_mode_converts_directly_to_bgra() {
        let args = v4l2_preview_ffmpeg_args(
            "/dev/video2",
            (1920, 1080),
            60,
            &V4l2CaptureRequest::Mode(mode(b"MJPG", 1920, 1080, 60.0)),
        );
        let joined = args.join(" ");
        assert!(joined.contains("-input_format mjpeg -framerate 60 -video_size 1920x1080"));
        assert!(joined.contains("-vf scale=1920:1080,format=bgra -fps_mode passthrough"));
        assert!(!joined.contains("format=yuv420p"));
    }

    #[test]
    fn a_larger_mjpeg_mode_is_fitted_at_its_supported_rate() {
        let args = v4l2_preview_ffmpeg_args(
            "/dev/video2",
            (1920, 1080),
            60,
            &V4l2CaptureRequest::Mode(mode(b"MJPG", 3840, 2160, 30.0)),
        );
        let joined = args.join(" ");
        assert!(joined.contains("-input_format mjpeg -framerate 30 -video_size 3840x2160"));
        assert!(joined.contains(
            "-vf scale=1920:1080:force_original_aspect_ratio=decrease,format=bgra,pad=1920:1080:"
        ));
        assert!(!joined.contains("format=yuv420p"));
    }

    #[test]
    fn fallback_args_request_then_negotiate() {
        let joined = v4l2_preview_ffmpeg_args(
            "/dev/video0",
            (1280, 720),
            30,
            &V4l2CaptureRequest::Size {
                width: 1920,
                height: 1080,
                fps: 30,
            },
        )
        .join(" ");
        assert!(joined.contains("-f v4l2 -framerate 30 -video_size 1920x1080 -i /dev/video0"));
        assert!(!joined.contains("-input_format"));
        assert!(joined.contains(
            "format=yuv420p,scale=1280:720:force_original_aspect_ratio=decrease,format=bgra,pad=1280:720:(ow-iw)/2:(oh-ih)/2"
        ));
        let default = v4l2_preview_ffmpeg_args(
            "/dev/video0",
            (640, 360),
            30,
            &V4l2CaptureRequest::DeviceDefault,
        );
        assert!(!default.contains(&"-framerate".to_string()));
        assert!(!default.contains(&"-video_size".to_string()));
    }

    /// Reads the real cameras' modes on a Linux box (evidence for plan 257
    /// S2): `cargo test ... v4l2_probe_reads_real_cameras -- --ignored
    /// --nocapture`.
    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "needs a real V4L2 camera"]
    fn v4l2_probe_reads_real_cameras() {
        let cameras = list_v4l2_cameras(&V4l2Roots::default(), node_access);
        assert!(!cameras.is_empty(), "no V4L2 camera on this box");
        for camera in cameras {
            let path = parse_linux_v4l2_camera_id(&camera.id).unwrap();
            let modes = ioctl::probe_v4l2_modes(Path::new(&path)).unwrap();
            println!("{} ({path}):", camera.name);
            for mode in &modes {
                println!(
                    "  {} {}x{} {:.0}-{:.0} fps",
                    fourcc_label(mode.fourcc),
                    mode.width,
                    mode.height,
                    mode.min_fps,
                    mode.max_fps
                );
            }
            let chosen = choose_v4l2_mode(&modes, (1920, 1080), 30).unwrap();
            println!(
                "  chosen for 1920x1080@30: {} {}x{} up to {:.0} fps",
                fourcc_label(chosen.fourcc),
                chosen.width,
                chosen.height,
                chosen.max_fps
            );
            assert!(!modes.is_empty());
        }
    }

    #[test]
    fn v4l2_failures_name_the_fix() {
        assert!(matches!(
            classify_v4l2_failure("/dev/video0", "[video4linux2] Cannot open video device /dev/video0: Permission denied\n"),
            V4l2StartFailure::PermissionNeeded(message) if message.contains("`video` group")
        ));
        assert!(matches!(
            classify_v4l2_failure("/dev/video9", "/dev/video9: No such file or directory"),
            V4l2StartFailure::DeviceMissing(_)
        ));
        assert!(matches!(
            classify_v4l2_failure("/dev/video0", "ioctl(VIDIOC_STREAMON): Device or resource busy"),
            V4l2StartFailure::Failed(message) if message.contains("in use")
        ));
        assert!(matches!(
            classify_v4l2_failure("/dev/video0", ""),
            V4l2StartFailure::Failed(message) if message.contains("before the first frame")
        ));
    }
}
