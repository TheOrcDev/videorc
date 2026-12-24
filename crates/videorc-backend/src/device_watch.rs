use std::time::Duration;

use tokio::sync::watch;

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CameraConnectionEvent {
    pub unique_id: String,
    /// Plan 279 M1: optional alternate device path for Linux cameras whose
    /// running path is pinned to `/dev/v4l/by-path` while a lone camera is
    /// listed under `/dev/v4l/by-id` (or vice versa), so disconnect and
    /// reconnect edges match either path.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alternate_unique_id: Option<String>,
    pub name: String,
    pub connected: bool,
    pub timestamp: String,
    pub device_type: String,
    pub transport: i32,
}

fn camera_events() -> &'static std::sync::Mutex<std::collections::VecDeque<CameraConnectionEvent>> {
    static EVENTS: std::sync::OnceLock<
        std::sync::Mutex<std::collections::VecDeque<CameraConnectionEvent>>,
    > = std::sync::OnceLock::new();
    EVENTS.get_or_init(Default::default)
}

fn camera_history() -> &'static std::sync::Mutex<std::collections::VecDeque<CameraConnectionEvent>>
{
    static HISTORY: std::sync::OnceLock<
        std::sync::Mutex<std::collections::VecDeque<CameraConnectionEvent>>,
    > = std::sync::OnceLock::new();
    HISTORY.get_or_init(Default::default)
}

#[cfg(any(target_os = "macos", target_os = "linux", target_os = "windows", test))]
fn remember_camera_event(
    history: &mut std::collections::VecDeque<CameraConnectionEvent>,
    event: CameraConnectionEvent,
) {
    history.push_back(event);
    while history.len() > 20 {
        history.pop_front();
    }
}

pub(crate) fn recent_camera_connections() -> Vec<CameraConnectionEvent> {
    camera_history()
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .iter()
        .cloned()
        .collect()
}

static CAMERA_EVENT_READY: tokio::sync::Notify = tokio::sync::Notify::const_new();
/// Monotonic counter bumped immediately (before `DEBOUNCE`) whenever macOS
/// reports a display reconfiguration or a video/muxed capture device arrival
/// or removal. Legacy FFmpeg starts compare it across lookup and spawn so a
/// shifted screen or camera index never silently opens another display.
static TOPOLOGY_GENERATION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

pub(crate) fn topology_generation() -> u64 {
    TOPOLOGY_GENERATION.load(std::sync::atomic::Ordering::SeqCst)
}

#[cfg(any(target_os = "macos", target_os = "windows", test))]
pub(crate) fn note_topology_change() {
    TOPOLOGY_GENERATION.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
}

/// Whether a connection edge is about the camera the preview runs. Windows
/// edges name a device interface (`\\?\USB#VID_..#{class}\GLOBAL`) while the
/// running camera keeps the DirectShow moniker it opened
/// (`@device_pnp_\\?\usb#vid_..#{other class}\global`); both name the same
/// device instance. Every other platform reports the running camera's own id.
pub(crate) fn camera_event_matches(
    active_unique_id: Option<&str>,
    event: &CameraConnectionEvent,
) -> bool {
    let Some(active) = active_unique_id else {
        return false;
    };
    active == event.unique_id
        || event.alternate_unique_id.as_deref() == Some(active)
        || (is_windows_device_interface(event)
            && windows_device_instance(active).is_some_and(|instance| {
                windows_device_instance(&event.unique_id).as_ref() == Some(&instance)
            }))
}

/// `device_type` of a Windows camera edge (gaps H1).
const WINDOWS_DEVICE_INTERFACE: &str = "windows-device-interface";

/// Whether an edge came from a Windows device interface notification.
pub(crate) fn is_windows_device_interface(event: &CameraConnectionEvent) -> bool {
    event.device_type == WINDOWS_DEVICE_INTERFACE
}

/// The device instance part of a Windows device interface path or a
/// DirectShow PnP moniker, lowercased: `usb#vid_046d&pid_0825&mi_00#6&2d1c&0&0000`.
/// A friendly name or software proxy moniker has none.
fn windows_device_instance(path: &str) -> Option<String> {
    let path = path.strip_prefix("@device_pnp_").unwrap_or(path);
    let path = path.strip_prefix(r"\\?\")?;
    // The interface class GUID is the last `#{` segment; a software device's
    // instance can hold braces of its own.
    let (instance, _class) = path.rsplit_once("#{")?;
    (!instance.is_empty() && instance.contains('#')).then(|| instance.to_ascii_lowercase())
}

#[cfg(any(target_os = "macos", target_os = "linux", target_os = "windows"))]
fn camera_changed(event: CameraConnectionEvent) {
    remember_camera_event(
        &mut camera_history().lock().unwrap_or_else(|p| p.into_inner()),
        event.clone(),
    );
    camera_events()
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .push_back(event);
    CAMERA_EVENT_READY.notify_one();
}

async fn run_camera_events(state: crate::state::AppState) {
    loop {
        CAMERA_EVENT_READY.notified().await;
        loop {
            let event = camera_events()
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .pop_front();
            let Some(event) = event else {
                break;
            };
            crate::preview_camera::camera_connection_changed(&state, &event).await;
        }
    }
}

const DEBOUNCE: Duration = Duration::from_millis(500);

pub fn channel() -> (watch::Sender<u64>, watch::Receiver<u64>) {
    watch::channel(0)
}

// A trailing edge debounce: camera and display bursts share one fresh snapshot.
async fn next_change(changes: &mut watch::Receiver<u64>) -> bool {
    if changes.changed().await.is_err() {
        return false;
    }
    loop {
        tokio::select! {
            result = changes.changed() => {
                if result.is_err() { return false; }
            }
            () = tokio::time::sleep(DEBOUNCE) => return true,
        }
    }
}

pub async fn run(mut changes: watch::Receiver<u64>, state: crate::state::AppState) {
    let camera_state = state.clone();
    state.spawn_process_task(async move { run_camera_events(camera_state).await });
    // Linux has no per-camera notification: the edges come from comparing
    // the openable cameras before and after each change.
    #[cfg(target_os = "linux")]
    let mut cameras =
        linux_cameras::available(&crate::camera_capture::list_native_cameras().devices);
    // Windows follows a captured display by its listed size before and after
    // each change (gaps H1), so the first change has a size to compare.
    #[cfg(target_os = "windows")]
    let mut displays = crate::screen_capture::list_native_capture_sources().devices;
    while next_change(&mut changes).await {
        #[cfg(target_os = "macos")]
        crate::devices::invalidate_avfoundation_probe_cache();
        #[cfg(target_os = "linux")]
        crate::linux_v4l2_camera::forget_v4l2_modes(None);
        let ffmpeg_path = crate::ffmpeg::resolve_ffmpeg_path_ref(None);
        // Shared with `devices.list` callers: a run that began after the
        // change is the fresh snapshot this needs.
        let devices = crate::devices::list_devices_shared(&ffmpeg_path).await;
        #[cfg(target_os = "linux")]
        {
            let now = linux_cameras::available(&devices.devices);
            let removed = linux::take_removed_nodes();
            for event in
                linux_cameras::edges(&cameras, &now, &removed, &chrono::Utc::now().to_rfc3339())
            {
                tracing::info!(
                    camera = %event.unique_id,
                    connected = event.connected,
                    "[device-watch] V4L2 camera {}",
                    if event.connected { "connected" } else { "disconnected" }
                );
                camera_changed(event);
            }
            cameras = now;
        }
        state
            .live_source_switch
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .observe_devices(&devices.devices);
        state.emit_event("devices.changed", &devices);
        // Plan 213 F2: a captured display's new resolution or scale.
        crate::preview_screen::follow_display_size(&state, &devices.devices).await;
        #[cfg(target_os = "windows")]
        {
            crate::preview_screen::follow_windows_display_size(&state, &displays, &devices.devices)
                .await;
            displays = devices.devices.clone();
            crate::preview_screen::restore_returned_windows_screen(&state, &displays).await;
        }
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
pub fn install(_changes: watch::Sender<u64>) {}

#[cfg(target_os = "linux")]
pub use linux::install;

#[cfg(target_os = "windows")]
pub use win32::install;

/// What one Windows notification means (gaps H1). Pure, so the mapping from
/// window messages to `devices.changed` rescans and camera edges is tested
/// on every platform; `win32` only decodes messages into it.
#[cfg(any(target_os = "windows", test))]
mod windows_events {
    use std::collections::HashMap;

    use super::{CameraConnectionEvent, WINDOWS_DEVICE_INTERFACE, windows_device_instance};

    /// KSCATEGORY_VIDEO_CAMERA: every camera a Windows 10+ driver exposes.
    pub const VIDEO_CAMERA: u128 = 0xE5323777_F976_4F5B_9B55_B94699C46E44;
    /// KSCATEGORY_VIDEO: older camera drivers register only this one.
    pub const VIDEO: u128 = 0x6994AD05_93EF_11D0_A3CC_00A0C9223196;
    /// KSCATEGORY_AUDIO: a USB microphone's (or headset's) kernel filter.
    pub const AUDIO: u128 = 0x6994AD04_93EF_11D0_A3CC_00A0C9223196;
    /// DEVINTERFACE_AUDIO_CAPTURE: the capture endpoint WASAPI lists, which
    /// turns up a moment after the kernel filter.
    pub const AUDIO_CAPTURE: u128 = 0x2EEF81BE_33FA_4800_9670_1CD474972C3F;
    /// GUID_DEVINTERFACE_MONITOR: a display plugged in or pulled.
    pub const MONITOR: u128 = 0xE6F07B5F_EE97_4A90_B076_33F57BF4EAA7;

    pub const WATCHED_INTERFACE_CLASSES: [u128; 5] =
        [VIDEO_CAMERA, VIDEO, AUDIO, AUDIO_CAPTURE, MONITOR];

    /// A second rescan this long after a camera or microphone notification:
    /// the first one can run before Media Foundation or WASAPI lists the
    /// device. With the 500 ms debounce, the second listing starts about
    /// 1.3 s after the plug, inside the 2 s budget.
    pub const FOLLOW_UP_MS: u32 = 800;

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum Message<'a> {
        /// WM_DISPLAYCHANGE: a resolution, arrangement or monitor change.
        DisplayChanged,
        /// WM_DEVICECHANGE with a device interface arriving or going.
        Interface {
            arrived: bool,
            class: u128,
            name: &'a str,
        },
        /// The follow-up timer fired.
        FollowUp,
    }

    /// Whether a screen's place may have changed.
    pub fn changes_displays(message: &Message<'_>) -> bool {
        matches!(
            message,
            Message::DisplayChanged | Message::Interface { class: MONITOR, .. }
        )
    }

    #[derive(Debug, Default, PartialEq)]
    pub struct Reaction {
        /// Bump the revision: one debounced listing and `devices.changed`.
        pub rescan: bool,
        /// (Re)start the follow-up timer.
        pub arm_follow_up: bool,
        /// Camera edges for the preview, in order.
        pub cameras: Vec<CameraConnectionEvent>,
    }

    /// One edge per device instance. A camera registers several interface
    /// classes, so a plug or pull arrives as several notifications.
    #[derive(Debug, Default)]
    pub struct Watch {
        connected: HashMap<String, bool>,
        pending_connects: Vec<CameraConnectionEvent>,
    }

    impl Watch {
        pub fn react(&mut self, message: Message<'_>, timestamp: &str) -> Reaction {
            match message {
                Message::DisplayChanged => Reaction {
                    rescan: true,
                    ..Reaction::default()
                },
                Message::FollowUp => Reaction {
                    rescan: true,
                    arm_follow_up: false,
                    // Connects wait for the follow-up so the reconnect's
                    // DirectShow inventory sees the device.
                    cameras: std::mem::take(&mut self.pending_connects),
                },
                Message::Interface {
                    arrived,
                    class,
                    name,
                } => match class {
                    VIDEO_CAMERA | VIDEO => {
                        let mut reaction = Reaction {
                            rescan: true,
                            arm_follow_up: true,
                            cameras: Vec::new(),
                        };
                        if let Some(event) = self.camera_edge(arrived, name, timestamp) {
                            if arrived {
                                self.pending_connects.push(event);
                            } else {
                                // A connect still waiting for this camera
                                // is stale now.
                                let instance = windows_device_instance(&event.unique_id);
                                self.pending_connects.retain(|pending| {
                                    windows_device_instance(&pending.unique_id) != instance
                                });
                                reaction.cameras.push(event);
                            }
                        }
                        reaction
                    }
                    AUDIO | AUDIO_CAPTURE => Reaction {
                        rescan: true,
                        arm_follow_up: true,
                        cameras: Vec::new(),
                    },
                    MONITOR => Reaction {
                        rescan: true,
                        ..Reaction::default()
                    },
                    _ => Reaction::default(),
                },
            }
        }

        fn camera_edge(
            &mut self,
            connected: bool,
            name: &str,
            timestamp: &str,
        ) -> Option<CameraConnectionEvent> {
            let instance = windows_device_instance(name)?;
            // A camera present since launch was never seen arriving.
            let was = self.connected.insert(instance, connected);
            (was != Some(connected)).then(|| CameraConnectionEvent {
                unique_id: name.to_string(),
                alternate_unique_id: None,
                // The device's name is not in the notification; the preview
                // labels the edge with this, and the support bundle keeps it.
                name: "Camera".to_string(),
                connected,
                timestamp: timestamp.to_string(),
                device_type: WINDOWS_DEVICE_INTERFACE.to_string(),
                transport: 0,
            })
        }
    }
}

/// Device and display hotplug on Windows (gaps H1). A hidden top-level window
/// on its own thread: RegisterDeviceNotificationW for camera, microphone and
/// monitor interface classes, and WM_DISPLAYCHANGE, which Windows broadcasts
/// only to top-level windows (a message-only window never sees it). Each
/// relevant message bumps the revision `run` debounces into one listing.
#[cfg(target_os = "windows")]
mod win32 {
    use std::cell::RefCell;

    use tokio::sync::watch;
    use windows::Win32::Foundation::{HANDLE, HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DBT_DEVICEARRIVAL, DBT_DEVICEREMOVECOMPLETE, DBT_DEVTYP_DEVICEINTERFACE,
        DEV_BROADCAST_DEVICEINTERFACE_W, DEV_BROADCAST_HDR, DEVICE_NOTIFY_WINDOW_HANDLE,
        DefWindowProcW, DispatchMessageW, GetMessageW, KillTimer, MSG, RegisterClassW,
        RegisterDeviceNotificationW, SetTimer, UnregisterDeviceNotification, WINDOW_EX_STYLE,
        WINDOW_STYLE, WM_DEVICECHANGE, WM_DISPLAYCHANGE, WM_TIMER, WNDCLASSW,
    };
    use windows::core::{GUID, w};

    use super::windows_events::{FOLLOW_UP_MS, Message, WATCHED_INTERFACE_CLASSES, Watch};

    const FOLLOW_UP_TIMER: usize = 1;

    struct Context {
        changes: watch::Sender<u64>,
        watch: Watch,
    }

    thread_local! {
        static CONTEXT: RefCell<Option<Context>> = const { RefCell::new(None) };
    }

    pub fn install(changes: watch::Sender<u64>) {
        let spawned = std::thread::Builder::new()
            .name("videorc-device-watch".to_string())
            .spawn(move || {
                if let Err(error) = run(changes) {
                    tracing::warn!("Could not watch device and display changes: {error}");
                }
            });
        if let Err(error) = spawned {
            tracing::warn!("Could not start the device watch thread: {error}");
        }
    }

    fn run(changes: watch::Sender<u64>) -> windows::core::Result<()> {
        let class_name = w!("VideorcDeviceWatch");
        // SAFETY: plain Win32 calls on this thread; the class and window live
        // until the process exits, and the window proc only touches this
        // thread's CONTEXT.
        unsafe {
            let instance = GetModuleHandleW(None)?;
            let class = WNDCLASSW {
                lpfnWndProc: Some(window_proc),
                hInstance: instance.into(),
                lpszClassName: class_name,
                ..Default::default()
            };
            if RegisterClassW(&class) == 0 {
                return Err(windows::core::Error::from_thread());
            }
            CONTEXT.with_borrow_mut(|context| {
                *context = Some(Context {
                    changes,
                    watch: Watch::default(),
                })
            });
            // Never shown: no WS_VISIBLE, zero size.
            let hwnd = CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                class_name,
                w!("Videorc device watch"),
                WINDOW_STYLE::default(),
                0,
                0,
                0,
                0,
                None,
                None,
                Some(instance.into()),
                None,
            )?;
            let mut registrations = Vec::new();
            for class in WATCHED_INTERFACE_CLASSES {
                let filter = DEV_BROADCAST_DEVICEINTERFACE_W {
                    dbcc_size: std::mem::size_of::<DEV_BROADCAST_DEVICEINTERFACE_W>() as u32,
                    dbcc_devicetype: DBT_DEVTYP_DEVICEINTERFACE.0,
                    dbcc_classguid: GUID::from_u128(class),
                    ..Default::default()
                };
                match RegisterDeviceNotificationW(
                    HANDLE(hwnd.0),
                    (&raw const filter).cast(),
                    DEVICE_NOTIFY_WINDOW_HANDLE,
                ) {
                    Ok(registration) => registrations.push(registration),
                    Err(error) => tracing::warn!(
                        "Could not watch device interface class {class:032x}: {error}"
                    ),
                }
            }
            tracing::info!(
                classes = registrations.len(),
                "[device-watch] watching Windows devices and displays"
            );
            // The watch lives as long as the process by design: nothing posts
            // WM_QUIT, so this loop ends only if GetMessageW fails (-1, which
            // `as_bool` would read as true and spin on). The unregister below
            // is a best-effort tail for that case; otherwise the registrations
            // end with the process. Nothing can reach freed state meanwhile:
            // CONTEXT is thread-local and Windows dispatches this window's
            // messages only on this thread.
            let mut message = MSG::default();
            while GetMessageW(&mut message, None, 0, 0).0 > 0 {
                DispatchMessageW(&message);
            }
            for registration in registrations {
                let _ = UnregisterDeviceNotification(registration);
            }
        }
        Ok(())
    }

    /// The interface a WM_DEVICECHANGE arrival or removal names.
    ///
    /// # Safety
    /// `lparam` is the WM_DEVICECHANGE broadcast header Windows passed in.
    unsafe fn device_interface(wparam: WPARAM, lparam: LPARAM) -> Option<(bool, u128, String)> {
        let arrived = match wparam.0 as u32 {
            DBT_DEVICEARRIVAL => true,
            DBT_DEVICEREMOVECOMPLETE => false,
            _ => return None,
        };
        let header = lparam.0 as *const DEV_BROADCAST_HDR;
        // SAFETY: arrival and removal carry a broadcast header; it is read
        // only after the null check, and as an interface only when it says so.
        unsafe {
            if header.is_null() || (*header).dbch_devicetype != DBT_DEVTYP_DEVICEINTERFACE {
                return None;
            }
            let interface = header.cast::<DEV_BROADCAST_DEVICEINTERFACE_W>();
            let size = (*interface).dbcc_size as usize;
            let offset = std::mem::offset_of!(DEV_BROADCAST_DEVICEINTERFACE_W, dbcc_name);
            let capacity = size.saturating_sub(offset) / 2;
            let name = (&raw const (*interface).dbcc_name).cast::<u16>();
            let name = std::slice::from_raw_parts(name, capacity);
            let end = name
                .iter()
                .position(|unit| *unit == 0)
                .unwrap_or(name.len());
            Some((
                arrived,
                (*interface).dbcc_classguid.to_u128(),
                String::from_utf16_lossy(&name[..end]),
            ))
        }
    }

    unsafe extern "system" fn window_proc(
        hwnd: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        let interface = if message == WM_DEVICECHANGE {
            // SAFETY: Windows passed this WM_DEVICECHANGE's own parameters.
            unsafe { device_interface(wparam, lparam) }
        } else {
            None
        };
        let watched = match (message, &interface) {
            (WM_DISPLAYCHANGE, _) => Some(Message::DisplayChanged),
            (WM_DEVICECHANGE, Some((arrived, class, name))) => Some(Message::Interface {
                arrived: *arrived,
                class: *class,
                name,
            }),
            (WM_TIMER, _) if wparam.0 == FOLLOW_UP_TIMER => {
                // SAFETY: this window's own timer.
                let _ = unsafe { KillTimer(Some(hwnd), FOLLOW_UP_TIMER) };
                Some(Message::FollowUp)
            }
            _ => None,
        };
        if let Some(watched) = watched {
            // Before the debounced listing: a running capture asks for its
            // monitor again before its next picture.
            if super::windows_events::changes_displays(&watched) {
                super::note_topology_change();
                crate::windows_displays::note_display_change();
            }
            let timestamp = chrono::Utc::now().to_rfc3339();
            let reaction = CONTEXT.with_borrow_mut(|context| {
                context.as_mut().map(|context| {
                    let reaction = context.watch.react(watched, &timestamp);
                    if reaction.rescan {
                        context
                            .changes
                            .send_modify(|revision| *revision = revision.wrapping_add(1));
                    }
                    reaction
                })
            });
            if let Some(reaction) = reaction {
                for event in reaction.cameras {
                    tracing::info!(
                        camera = %event.unique_id,
                        connected = event.connected,
                        "[device-watch] Windows camera {}",
                        if event.connected { "connected" } else { "disconnected" }
                    );
                    super::camera_changed(event);
                }
                if reaction.arm_follow_up {
                    // SAFETY: this window's own timer; setting it again
                    // restarts it, so a burst gets one follow-up.
                    unsafe { SetTimer(Some(hwnd), FOLLOW_UP_TIMER, FOLLOW_UP_MS, None) };
                }
            }
            if message == WM_DEVICECHANGE {
                return LRESULT(1);
            }
            if message == WM_TIMER {
                return LRESULT(0);
            }
        }
        // SAFETY: default handling for everything else.
        unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
    }
}

/// Connection edges between two camera snapshots (plan 257 S2). A camera
/// counts once it can be opened, so a node udev has not yet handed to the
/// `video` group connects when its permissions land, not before.
#[cfg(any(target_os = "linux", test))]
mod linux_cameras {
    use std::collections::{BTreeMap, BTreeSet};

    use super::CameraConnectionEvent;
    use crate::protocol::{Device, DeviceKind, DeviceStatus};

    /// An openable camera as one listing saw it.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct SeenCamera {
        pub name: String,
        /// The `/dev` node its path resolved to then (`video0`), so a node
        /// deleted and recreated between two listings is still seen to go.
        pub node: Option<String>,
        /// Alternate V4L2 path (`by-path` when listed under `by-id`, or `by-id`
        /// when listed under `by-path`) so edges match a running camera pinned
        /// to its physical `by-path` (plan 279 M1).
        pub alternate_unique_id: Option<String>,
    }

    /// Openable cameras by the unique id a running camera reports (the
    /// V4L2 device path).
    pub fn available(devices: &[Device]) -> BTreeMap<String, SeenCamera> {
        devices
            .iter()
            .filter(|device| {
                device.kind == DeviceKind::Camera && device.status == DeviceStatus::Available
            })
            .map(|device| {
                let path = crate::linux_v4l2_camera::parse_linux_v4l2_camera_id(&device.id)
                    .unwrap_or_else(|| device.id.clone());
                let alternate_unique_id = device
                    .alternate_id
                    .as_deref()
                    .and_then(crate::linux_v4l2_camera::parse_linux_v4l2_camera_id);
                let node = std::fs::canonicalize(&path).ok().and_then(|resolved| {
                    resolved
                        .file_name()
                        .map(|name| name.to_string_lossy().into_owned())
                });
                (
                    path,
                    SeenCamera {
                        name: device.name.clone(),
                        node,
                        alternate_unique_id,
                    },
                )
            })
            .collect()
    }

    /// Disconnects, then connects. Compares by physical `/dev/videoN` node
    /// when known so a running camera whose listed id transitions between
    /// `by-id` and `by-path` when a twin is plugged in or out is never marked
    /// disconnected (plan 279 M1). A camera whose node was deleted in between
    /// (unplug and replug inside one debounce) still bounces.
    pub fn edges(
        before: &BTreeMap<String, SeenCamera>,
        after: &BTreeMap<String, SeenCamera>,
        removed_nodes: &BTreeSet<String>,
        timestamp: &str,
    ) -> Vec<CameraConnectionEvent> {
        let event = |unique_id: &String, camera: &SeenCamera, connected| CameraConnectionEvent {
            unique_id: unique_id.clone(),
            alternate_unique_id: camera.alternate_unique_id.clone(),
            name: camera.name.clone(),
            connected,
            timestamp: timestamp.to_string(),
            device_type: "v4l2".to_string(),
            transport: 0,
        };
        let before_nodes: BTreeSet<&str> = before
            .values()
            .filter_map(|camera| camera.node.as_deref())
            .collect();
        let after_nodes: BTreeSet<&str> = after
            .values()
            .filter_map(|camera| camera.node.as_deref())
            .collect();
        let still_present_after = |id: &String, camera: &SeenCamera| match camera.node.as_deref() {
            Some(node) => after_nodes.contains(node) && !removed_nodes.contains(node),
            None => after.contains_key(id),
        };
        let was_present_before = |id: &String, camera: &SeenCamera| match camera.node.as_deref() {
            Some(node) => before_nodes.contains(node) && !removed_nodes.contains(node),
            None => before.contains_key(id),
        };
        let gone = before
            .iter()
            .filter(|(id, camera)| !still_present_after(id, camera))
            .map(|(id, camera)| event(id, camera, false));
        let came = after
            .iter()
            .filter(|(id, camera)| !was_present_before(id, camera))
            .map(|(id, camera)| event(id, camera, true));
        gone.chain(came).collect()
    }
}

/// Camera hotplug on Linux (plan 257 S2): inotify on `/dev` for `video*`
/// nodes appearing, going, or getting their permissions from udev, and on
/// `/dev/v4l` and `/dev/v4l/by-id` for the stable links udev adds last. Each
/// relevant event bumps the same revision the macOS observers do; the
/// debounce in `run` folds udev's burst into one fresh listing.
#[cfg(target_os = "linux")]
mod linux {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    use std::path::{Path, PathBuf};

    use tokio::sync::watch;

    const DIR_MASK: u32 = libc::IN_CREATE
        | libc::IN_DELETE
        | libc::IN_ATTRIB
        | libc::IN_MOVED_FROM
        | libc::IN_MOVED_TO;

    /// `video*` nodes deleted since the last listing took them.
    fn removed_nodes() -> &'static std::sync::Mutex<std::collections::BTreeSet<String>> {
        static REMOVED: std::sync::OnceLock<std::sync::Mutex<std::collections::BTreeSet<String>>> =
            std::sync::OnceLock::new();
        REMOVED.get_or_init(Default::default)
    }

    pub(super) fn take_removed_nodes() -> std::collections::BTreeSet<String> {
        std::mem::take(
            &mut *removed_nodes()
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()),
        )
    }

    pub fn install(changes: watch::Sender<u64>) {
        if let Err(error) = spawn_watch(PathBuf::from("/dev"), changes) {
            tracing::warn!("Could not watch /dev for camera hotplug: {error}");
        }
    }

    fn add_watch(fd: i32, path: &Path) -> Option<i32> {
        let path = CString::new(path.as_os_str().as_bytes()).ok()?;
        // SAFETY: a valid NUL-terminated path on an inotify fd this thread owns.
        let wd = unsafe { libc::inotify_add_watch(fd, path.as_ptr(), DIR_MASK) };
        (wd >= 0).then_some(wd)
    }

    /// Whether an event in `/dev` names a V4L2 node or the `v4l` link tree.
    pub(super) fn dev_entry_is_camera(name: &[u8]) -> bool {
        name.starts_with(b"video") || name == b"v4l"
    }

    /// Watches `dev` until it goes away (tests remove theirs; `/dev` never
    /// does).
    pub(super) fn spawn_watch(
        dev: PathBuf,
        changes: watch::Sender<u64>,
    ) -> std::io::Result<std::thread::JoinHandle<()>> {
        // SAFETY: plain syscall; the fd is owned below and closed on exit.
        let fd = unsafe { libc::inotify_init1(libc::IN_CLOEXEC) };
        if fd < 0 {
            return Err(std::io::Error::last_os_error());
        }
        let Some(dev_wd) = add_watch(fd, &dev) else {
            let error = std::io::Error::last_os_error();
            // SAFETY: closing the fd created above.
            unsafe { libc::close(fd) };
            return Err(error);
        };
        let links = [
            dev.join("v4l"),
            dev.join("v4l/by-id"),
            dev.join("v4l/by-path"),
        ];
        for link_dir in &links {
            add_watch(fd, link_dir);
        }
        std::thread::Builder::new()
            .name("videorc-camera-hotplug".to_string())
            .spawn(move || {
                // Room for many events; each is 16 bytes plus a padded name.
                let mut buffer = [0_u8; 8192];
                'watch: loop {
                    // SAFETY: reads into a buffer this thread owns.
                    let read = unsafe { libc::read(fd, buffer.as_mut_ptr().cast(), buffer.len()) };
                    if read < 0 {
                        if std::io::Error::last_os_error().raw_os_error() == Some(libc::EINTR) {
                            continue;
                        }
                        break;
                    }
                    let read = read as usize;
                    let mut relevant = false;
                    let mut offset = 0;
                    while offset + 16 <= read {
                        let field = |at: usize| {
                            u32::from_ne_bytes(
                                buffer[offset + at..offset + at + 4].try_into().unwrap(),
                            )
                        };
                        let wd = field(0) as i32;
                        let mask = field(4);
                        let len = field(12) as usize;
                        let name_end = (offset + 16 + len).min(read);
                        let name = &buffer[offset + 16..name_end];
                        let name = &name[..name.iter().position(|b| *b == 0).unwrap_or(name.len())];
                        offset += 16 + len;
                        if wd == dev_wd {
                            if mask & libc::IN_IGNORED != 0 {
                                break 'watch;
                            }
                            let camera = dev_entry_is_camera(name);
                            relevant |= camera;
                            if camera
                                && name.starts_with(b"video")
                                && mask & (libc::IN_DELETE | libc::IN_MOVED_FROM) != 0
                            {
                                removed_nodes()
                                    .lock()
                                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                                    .insert(String::from_utf8_lossy(name).into_owned());
                            }
                        } else if mask & libc::IN_IGNORED == 0 {
                            // Anything in /dev/v4l or /dev/v4l/by-id.
                            relevant = true;
                        }
                    }
                    if relevant {
                        // The link tree comes and goes with the first and
                        // last camera; re-adding an existing watch is a no-op.
                        for link_dir in &links {
                            add_watch(fd, link_dir);
                        }
                        changes.send_modify(|revision| *revision = revision.wrapping_add(1));
                    }
                }
                // SAFETY: closing the fd this thread owns.
                unsafe { libc::close(fd) };
            })
    }
}

#[cfg(target_os = "macos")]
pub use macos::install;

#[cfg(target_os = "macos")]
mod macos {
    use std::ffi::c_void;
    use std::ptr::NonNull;

    use block2::RcBlock;
    use objc2::rc::Retained;
    use objc2::runtime::ProtocolObject;
    use objc2_av_foundation::{
        AVCaptureDeviceWasConnectedNotification, AVCaptureDeviceWasDisconnectedNotification,
    };
    use objc2_core_graphics::{
        CGDirectDisplayID, CGDisplayChangeSummaryFlags, CGDisplayRegisterReconfigurationCallback,
        CGDisplayRemoveReconfigurationCallback, CGError,
    };
    use objc2_foundation::{NSNotification, NSNotificationCenter, NSObjectProtocol};
    use tokio::sync::watch;

    pub struct DeviceWatch {
        center: Retained<NSNotificationCenter>,
        observers: Vec<Retained<ProtocolObject<dyn NSObjectProtocol>>>,
        changes: Box<watch::Sender<u64>>,
        display_registered: bool,
    }

    fn changed(changes: &watch::Sender<u64>) {
        changes.send_modify(|revision| *revision = revision.wrapping_add(1));
    }

    unsafe extern "C-unwind" fn display_changed(
        _display: CGDirectDisplayID,
        flags: CGDisplayChangeSummaryFlags,
        context: *mut c_void,
    ) {
        // Bump immediately on both begin and settle edges (before the 500 ms
        // debounce) so an in-flight legacy FFmpeg start notices a display
        // change at once and never opens a shifted Capture screen index.
        super::note_topology_change();
        // The begin callback precedes the new configuration; enumerate after it settles.
        if !flags.contains(CGDisplayChangeSummaryFlags::BeginConfigurationFlag) {
            // SAFETY: install owns this box until after callback removal in Drop.
            changed(unsafe { &*context.cast::<watch::Sender<u64>>() });
        }
    }

    // Called on the process main thread before its existing CFRunLoop starts.
    pub fn install(changes: watch::Sender<u64>) -> DeviceWatch {
        let center = NSNotificationCenter::defaultCenter();
        let mut observers = Vec::new();
        for (name, connected) in unsafe {
            [
                (AVCaptureDeviceWasConnectedNotification, true),
                (AVCaptureDeviceWasDisconnectedNotification, false),
            ]
        } {
            let changes = changes.clone();
            let block = RcBlock::new(move |notification: NonNull<NSNotification>| {
                // AVFoundation supplies the device as the notification object. Copy
                // identity only; capture teardown and restart run on the backend.
                if let Some(object) = unsafe { notification.as_ref() }.object() {
                    let camera: &objc2_av_foundation::AVCaptureDevice =
                        unsafe { &*objc2::rc::Retained::as_ptr(&object).cast() };
                    let is_video = unsafe {
                        objc2_av_foundation::AVMediaTypeVideo
                            .is_some_and(|media_type| camera.hasMediaType(media_type))
                    };
                    let is_muxed = unsafe {
                        objc2_av_foundation::AVMediaTypeMuxed
                            .is_some_and(|media_type| camera.hasMediaType(media_type))
                    };
                    if is_video {
                        super::camera_changed(super::CameraConnectionEvent {
                            unique_id: unsafe { camera.uniqueID() }.to_string(),
                            alternate_unique_id: None,
                            name: unsafe { camera.localizedName() }.to_string(),
                            connected,
                            timestamp: chrono::Utc::now().to_rfc3339(),
                            device_type: unsafe { camera.deviceType() }.to_string(),
                            transport: unsafe { camera.transportType() },
                        });
                    }
                    // Audio-only devices (AirPods, USB mics) never change
                    // FFmpeg's avfoundation video/screen indices; bump only for
                    // video and muxed capture devices.
                    if is_video || is_muxed {
                        super::note_topology_change();
                    }
                } else {
                    super::note_topology_change();
                }
                changed(&changes);
            });
            // SAFETY: no object filter or queue; the block only signals a thread-safe channel.
            observers.push(unsafe {
                center.addObserverForName_object_queue_usingBlock(Some(name), None, None, &block)
            });
        }
        let mut changes = Box::new(changes);
        // SAFETY: stable box address, kept alive until the callback is removed.
        let result = unsafe {
            CGDisplayRegisterReconfigurationCallback(
                Some(display_changed),
                (&mut *changes as *mut watch::Sender<u64>).cast(),
            )
        };
        if result != CGError::Success {
            eprintln!("Could not watch display changes: {result:?}");
        }
        DeviceWatch {
            center,
            observers,
            changes,
            display_registered: result == CGError::Success,
        }
    }

    impl Drop for DeviceWatch {
        fn drop(&mut self) {
            // SAFETY: these are this watch's retained tokens and registered context.
            unsafe {
                if self.display_registered {
                    CGDisplayRemoveReconfigurationCallback(
                        Some(display_changed),
                        (&mut *self.changes as *mut watch::Sender<u64>).cast(),
                    );
                }
                for observer in &self.observers {
                    self.center.removeObserver(observer.as_ref());
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn camera_history_keeps_the_last_twenty_edges_with_times_and_identity() {
        let mut history = std::collections::VecDeque::new();
        for index in 0..25 {
            remember_camera_event(
                &mut history,
                CameraConnectionEvent {
                    unique_id: "stable-iPhone-id".to_string(),
                    alternate_unique_id: None,
                    name: "iPhone".to_string(),
                    device_type: "AVCaptureDeviceTypeContinuityCamera".to_string(),
                    transport: 0,
                    connected: index % 2 == 0,
                    timestamp: format!("2026-11-01T12:00:{index:02}Z"),
                },
            );
        }
        assert_eq!(history.len(), 20);
        let json = serde_json::to_value(&history).unwrap();
        assert_eq!(json[0]["timestamp"], "2026-11-01T12:00:05Z");
        assert_eq!(json[19]["uniqueId"], "stable-iPhone-id");
        assert_eq!(json[19]["connected"], true);
    }

    fn camera(
        path: &str,
        name: &str,
        status: crate::protocol::DeviceStatus,
    ) -> crate::protocol::Device {
        crate::protocol::Device {
            app: None,
            window_title: None,
            display_uuid: None,
            alternate_id: None,
            builtin: None,
            only_known_display: None,
            id: crate::linux_v4l2_camera::linux_v4l2_camera_id(path),
            name: name.to_string(),
            kind: crate::protocol::DeviceKind::Camera,
            status,
            detail: None,
            width: None,
            height: None,
        }
    }

    #[test]
    fn linux_camera_edges_follow_openable_cameras_by_device_path() {
        use crate::protocol::DeviceStatus;
        let lid = "/dev/v4l/by-id/usb-Apple_FaceTime-video-index0";
        let usb = "/dev/v4l/by-id/usb-Logitech_C920-video-index0";
        let before =
            linux_cameras::available(&[camera(lid, "FaceTime HD", DeviceStatus::Available)]);
        // udev has created the node but not yet handed it to `video`.
        let racing = linux_cameras::available(&[
            camera(lid, "FaceTime HD", DeviceStatus::Available),
            camera(usb, "C920", DeviceStatus::PermissionRequired),
        ]);
        let none = std::collections::BTreeSet::new();
        assert!(linux_cameras::edges(&before, &racing, &none, "t0").is_empty());
        let plugged = linux_cameras::available(&[
            camera(lid, "FaceTime HD", DeviceStatus::Available),
            camera(usb, "C920", DeviceStatus::Available),
        ]);
        let connected = linux_cameras::edges(&racing, &plugged, &none, "t1");
        assert_eq!(connected.len(), 1);
        // The unique id is the device path a running camera reports.
        assert_eq!(connected[0].unique_id, usb);
        assert_eq!(connected[0].name, "C920");
        assert!(connected[0].connected);
        assert_eq!(connected[0].timestamp, "t1");
        let unplugged = linux_cameras::edges(&plugged, &before, &none, "t2");
        assert_eq!(unplugged.len(), 1);
        assert_eq!(unplugged[0].unique_id, usb);
        assert!(!unplugged[0].connected);
    }

    #[test]
    fn a_camera_replugged_inside_one_debounce_still_bounces() {
        use linux_cameras::SeenCamera;
        let usb = "/dev/v4l/by-id/usb-Logitech_C920-video-index0".to_string();
        let seen = |node: &str| {
            std::collections::BTreeMap::from([(
                usb.clone(),
                SeenCamera {
                    name: "C920".to_string(),
                    node: Some(node.to_string()),
                    alternate_unique_id: None,
                },
            )])
        };
        // Both listings show the camera; its node went away in between (the
        // same number or a new one), so its capture child is gone.
        for after in ["video2", "video4"] {
            let removed = std::collections::BTreeSet::from(["video2".to_string()]);
            let events = linux_cameras::edges(&seen("video2"), &seen(after), &removed, "t");
            let order: Vec<_> = events
                .iter()
                .map(|event| (event.unique_id.as_str(), event.connected))
                .collect();
            assert_eq!(order, [(usb.as_str(), false), (usb.as_str(), true)]);
        }
        // Another camera's node going leaves this one alone.
        let removed = std::collections::BTreeSet::from(["video0".to_string()]);
        assert!(linux_cameras::edges(&seen("video2"), &seen("video2"), &removed, "t").is_empty());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_hotplug_watch_signals_video_nodes_and_links_only() {
        let dev = std::env::temp_dir().join(format!("videorc-dev-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dev).unwrap();
        let (sender, mut receiver) = channel();
        let handle = linux::spawn_watch(dev.clone(), sender).unwrap();
        let wait_for_change = |receiver: &mut watch::Receiver<u64>| {
            let deadline = std::time::Instant::now() + Duration::from_secs(2);
            while std::time::Instant::now() < deadline {
                if receiver.has_changed().unwrap() {
                    receiver.mark_unchanged();
                    return true;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            false
        };

        // An unrelated node: no change.
        std::fs::write(dev.join("ttyS9"), b"").unwrap();
        std::thread::sleep(Duration::from_millis(200));
        assert!(!receiver.has_changed().unwrap());

        // A camera appears: node, then udev's permissions, then its links.
        std::fs::write(dev.join("video4"), b"").unwrap();
        assert!(wait_for_change(&mut receiver), "node create");
        std::fs::set_permissions(
            dev.join("video4"),
            std::os::unix::fs::PermissionsExt::from_mode(0o660),
        )
        .unwrap();
        assert!(wait_for_change(&mut receiver), "udev chmod");
        std::fs::create_dir_all(dev.join("v4l/by-id")).unwrap();
        assert!(wait_for_change(&mut receiver), "link tree");
        // The by-id watch is added after the tree appears; give it a beat.
        std::thread::sleep(Duration::from_millis(100));
        while receiver.has_changed().unwrap() {
            receiver.mark_unchanged();
        }
        std::os::unix::fs::symlink("../../video4", dev.join("v4l/by-id/usb-cam-video-index0"))
            .unwrap();
        assert!(wait_for_change(&mut receiver), "stable link");

        // And goes.
        std::fs::remove_file(dev.join("v4l/by-id/usb-cam-video-index0")).unwrap();
        std::fs::remove_file(dev.join("video4")).unwrap();
        assert!(wait_for_change(&mut receiver), "unplug");

        std::fs::remove_dir_all(&dev).unwrap();
        handle.join().unwrap();
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn dev_entries_that_count_as_cameras() {
        assert!(linux::dev_entry_is_camera(b"video0"));
        assert!(linux::dev_entry_is_camera(b"v4l"));
        assert!(!linux::dev_entry_is_camera(b"v4l-subdev0"));
        assert!(!linux::dev_entry_is_camera(b"hidraw3"));
    }

    const CAMERA_INTERFACE: &str = r"\\?\USB#VID_046D&PID_0825&MI_00#6&2D1C4F5&0&0000#{e5323777-f976-4f5b-9b55-b94699c46e44}\GLOBAL";
    const CAMERA_VIDEO_INTERFACE: &str = r"\\?\USB#VID_046D&PID_0825&MI_00#6&2D1C4F5&0&0000#{6994ad05-93ef-11d0-a3cc-00a0c9223196}\GLOBAL";
    const CAMERA_MONIKER: &str = r"@device_pnp_\\?\usb#vid_046d&pid_0825&mi_00#6&2d1c4f5&0&0000#{65e8773d-8f56-11d0-a3b9-00a0c91eb3a3}\global";

    fn windows_edge(unique_id: &str, connected: bool) -> CameraConnectionEvent {
        CameraConnectionEvent {
            unique_id: unique_id.to_string(),
            alternate_unique_id: None,
            name: "Camera".to_string(),
            connected,
            timestamp: "t".to_string(),
            device_type: WINDOWS_DEVICE_INTERFACE.to_string(),
            transport: 0,
        }
    }

    #[test]
    fn a_windows_interface_edge_matches_the_dshow_moniker_of_the_same_device_only() {
        let edge = windows_edge(CAMERA_INTERFACE, false);
        assert!(camera_event_matches(Some(CAMERA_MONIKER), &edge));
        assert!(camera_event_matches(Some(CAMERA_INTERFACE), &edge));
        assert!(!camera_event_matches(None, &edge));
        // The camera's microphone is another interface of another instance.
        let microphone = windows_edge(
            r"\\?\USB#VID_046D&PID_0825&MI_02#6&2D1C4F5&0&0002#{6994ad04-93ef-11d0-a3cc-00a0c9223196}\GLOBAL",
            false,
        );
        assert!(!camera_event_matches(Some(CAMERA_MONIKER), &microphone));
        // A camera opened by friendly name or software proxy has no instance.
        assert!(!camera_event_matches(Some("Logitech C920"), &edge));
        assert!(!camera_event_matches(
            Some(
                r"@device_sw_{860BB310-5D01-11D0-BD3B-00A0C911CE86}\{0B1E8B3A-0000-0000-0000-000000000000}"
            ),
            &edge
        ));
        // A software device's instance keeps its own braces.
        assert_eq!(
            windows_device_instance(
                r"\\?\SWD#MMDEVAPI#{0.0.1.00000000}.{5c1b}#{2eef81be-33fa-4800-9670-1cd474972c3f}"
            )
            .as_deref(),
            Some("swd#mmdevapi#{0.0.1.00000000}.{5c1b}")
        );
        // Other platforms keep exact identity.
        let mac = CameraConnectionEvent {
            device_type: "AVCaptureDeviceTypeExternal".to_string(),
            ..edge
        };
        assert!(!camera_event_matches(Some(CAMERA_MONIKER), &mac));
    }

    #[test]
    fn windows_display_and_monitor_changes_rescan_without_a_follow_up() {
        use windows_events::{MONITOR, Message, Reaction, Watch};
        let mut watch = Watch::default();
        let rescan = Reaction {
            rescan: true,
            ..Reaction::default()
        };
        assert_eq!(watch.react(Message::DisplayChanged, "t"), rescan);
        let monitor = Message::Interface {
            arrived: true,
            class: MONITOR,
            name: r"\\?\DISPLAY#DEL4321#5&1a2b&0&UID4352#{e6f07b5f-ee97-4a90-b076-33f57bf4eaa7}",
        };
        assert!(windows_events::changes_displays(&Message::DisplayChanged));
        assert!(windows_events::changes_displays(&monitor));
        assert!(!windows_events::changes_displays(&Message::FollowUp));
        assert_eq!(watch.react(monitor, "t"), rescan);
        // An interface class this never asked for changes nothing.
        let other = Message::Interface {
            arrived: true,
            class: 0xA5DCBF10_6530_11D2_901F_00C04FB951ED,
            name: r"\\?\USB#VID_1234&PID_5678#serial#{a5dcbf10-6530-11d2-901f-00c04fb951ed}",
        };
        assert_eq!(watch.react(other, "t"), Reaction::default());
        // Every class the window registers for leads to a fresh listing.
        for class in windows_events::WATCHED_INTERFACE_CLASSES {
            for arrived in [true, false] {
                let message = Message::Interface {
                    arrived,
                    class,
                    name: r"\\?\SWD#MMDEVAPI#{0.0.1.00000000}.{5c1b}#{2eef81be-33fa-4800-9670-1cd474972c3f}",
                };
                assert!(watch.react(message, "t").rescan, "class {class:032x}");
            }
        }
    }

    #[test]
    fn a_windows_microphone_plug_rescans_now_and_again_after_the_follow_up() {
        use windows_events::{AUDIO, AUDIO_CAPTURE, Message, Reaction, Watch};
        let mut watch = Watch::default();
        for class in [AUDIO, AUDIO_CAPTURE] {
            let plug = Message::Interface {
                arrived: true,
                class,
                name: r"\\?\USB#VID_0D8C&PID_0014&MI_00#7&3a&0&0000#{6994ad04-93ef-11d0-a3cc-00a0c9223196}\GLOBAL",
            };
            assert_eq!(
                watch.react(plug, "t"),
                Reaction {
                    rescan: true,
                    arm_follow_up: true,
                    cameras: Vec::new(),
                }
            );
        }
        let follow_up = watch.react(Message::FollowUp, "t");
        assert!(follow_up.rescan && !follow_up.arm_follow_up && follow_up.cameras.is_empty());
        // The follow-up's listing still lands inside the 2 s budget.
        assert!(
            DEBOUNCE + Duration::from_millis(windows_events::FOLLOW_UP_MS.into())
                < Duration::from_millis(1500)
        );
    }

    #[test]
    fn a_windows_camera_pull_is_one_disconnect_now_and_a_plug_connects_after_the_follow_up() {
        use windows_events::{Message, VIDEO, VIDEO_CAMERA, Watch};
        let mut watch = Watch::default();
        let interface = |arrived, class, name| Message::Interface {
            arrived,
            class,
            name,
        };
        // Present since launch: its first notification is the pull, once per
        // interface class.
        let pulled = watch.react(interface(false, VIDEO_CAMERA, CAMERA_INTERFACE), "t1");
        assert!(pulled.rescan && pulled.arm_follow_up);
        assert_eq!(pulled.cameras.len(), 1);
        assert_eq!(pulled.cameras[0].unique_id, CAMERA_INTERFACE);
        assert!(!pulled.cameras[0].connected);
        assert_eq!(pulled.cameras[0].timestamp, "t1");
        assert!(camera_event_matches(
            Some(CAMERA_MONIKER),
            &pulled.cameras[0]
        ));
        let again = watch.react(interface(false, VIDEO, CAMERA_VIDEO_INTERFACE), "t1");
        assert!(again.rescan && again.cameras.is_empty());
        assert!(watch.react(Message::FollowUp, "t2").cameras.is_empty());

        // Plugged back: nothing for the preview until the follow-up.
        let plugged = watch.react(interface(true, VIDEO_CAMERA, CAMERA_INTERFACE), "t3");
        assert!(plugged.rescan && plugged.arm_follow_up && plugged.cameras.is_empty());
        let plugged = watch.react(interface(true, VIDEO, CAMERA_VIDEO_INTERFACE), "t3");
        assert!(plugged.cameras.is_empty());
        let follow_up = watch.react(Message::FollowUp, "t4");
        assert_eq!(follow_up.cameras.len(), 1);
        assert!(follow_up.cameras[0].connected);
        assert!(camera_event_matches(
            Some(CAMERA_MONIKER),
            &follow_up.cameras[0]
        ));
        assert!(watch.react(Message::FollowUp, "t5").cameras.is_empty());

        // Plugged and pulled again before the follow-up: no stale connect.
        watch.react(interface(false, VIDEO_CAMERA, CAMERA_INTERFACE), "t6");
        watch.react(interface(true, VIDEO_CAMERA, CAMERA_INTERFACE), "t7");
        let pulled = watch.react(interface(false, VIDEO, CAMERA_VIDEO_INTERFACE), "t8");
        assert_eq!(pulled.cameras.len(), 1);
        assert!(!pulled.cameras[0].connected);
        assert!(watch.react(Message::FollowUp, "t9").cameras.is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn device_watch_debounces_until_500_ms_after_the_last_change() {
        let (sender, mut receiver) = channel();
        let task = tokio::spawn(async move {
            assert!(next_change(&mut receiver).await);
            receiver
        });
        sender.send(1).unwrap();
        tokio::task::yield_now().await;
        tokio::time::advance(Duration::from_millis(499)).await;
        assert!(!task.is_finished());
        sender.send(2).unwrap();
        tokio::task::yield_now().await;
        tokio::time::advance(Duration::from_millis(499)).await;
        assert!(!task.is_finished());
        tokio::time::advance(Duration::from_millis(1)).await;
        tokio::task::yield_now().await;
        assert!(task.is_finished());
        let mut receiver = task.await.unwrap();
        drop(sender);
        assert!(!next_change(&mut receiver).await);
    }

    #[cfg(any(target_os = "linux", test))]
    #[test]
    fn linux_hotplug_keeps_running_camera_connected_when_twin_id_switches_between_by_id_and_by_path()
     {
        use linux_cameras::{SeenCamera, edges};
        use std::collections::{BTreeMap, BTreeSet};

        const BY_ID: &str = "/dev/v4l/by-id/usb-046d_USB_Camera-video-index0";
        const BY_PATH_1: &str = "/dev/v4l/by-path/pci-0000:00:14.0-usb-0:2.1:1.0-video-index0";
        const BY_PATH_2: &str = "/dev/v4l/by-path/pci-0000:00:14.0-usb-0:3:1.0-video-index0";

        let mut before = BTreeMap::new();
        before.insert(
            BY_ID.to_string(),
            SeenCamera {
                name: "USB Camera".to_string(),
                node: Some("video0".to_string()),
                alternate_unique_id: Some(BY_PATH_1.to_string()),
            },
        );
        // 0. If camera 1 unplugs while alone, its edge carries unique_id = BY_ID
        // and alternate_unique_id = BY_PATH_1, matching a running camera pinned
        // to BY_PATH_1 (or still holding BY_ID).
        let lone_unplug = edges(
            &before,
            &BTreeMap::new(),
            &BTreeSet::from(["video0".to_string()]),
            "t0",
        );
        assert_eq!(lone_unplug.len(), 1);
        assert!(!lone_unplug[0].connected);
        assert!(camera_event_matches(Some(BY_PATH_1), &lone_unplug[0]));
        assert!(camera_event_matches(Some(BY_ID), &lone_unplug[0]));

        // 1. Twin 2 plugs in: camera 1 transitions to by-path (still video0),
        // camera 2 arrives on video2. Zero disconnect event for camera 1.
        let mut after_plug = BTreeMap::new();
        after_plug.insert(
            BY_PATH_1.to_string(),
            SeenCamera {
                name: "USB Camera (1) · USB 1-2.1".to_string(),
                node: Some("video0".to_string()),
                alternate_unique_id: Some(BY_ID.to_string()),
            },
        );
        after_plug.insert(
            BY_PATH_2.to_string(),
            SeenCamera {
                name: "USB Camera (2) · USB 1-3".to_string(),
                node: Some("video2".to_string()),
                alternate_unique_id: None,
            },
        );
        let plug_events = edges(&before, &after_plug, &BTreeSet::new(), "t1");
        assert_eq!(plug_events.len(), 1, "{plug_events:?}");
        assert!(plug_events[0].connected);
        assert_eq!(plug_events[0].unique_id, BY_PATH_2);

        // 2. Unplug camera 1 (video0) while twin 2 stays: disconnect event
        // matches the running camera pinned to BY_PATH_1 (and also BY_ID).
        let mut after_unplug_1 = BTreeMap::new();
        after_unplug_1.insert(
            BY_PATH_2.to_string(),
            SeenCamera {
                name: "USB Camera".to_string(),
                node: Some("video2".to_string()),
                alternate_unique_id: None,
            },
        );
        let unplug_events = edges(
            &after_plug,
            &after_unplug_1,
            &BTreeSet::from(["video0".to_string()]),
            "t2",
        );
        assert_eq!(unplug_events.len(), 1, "{unplug_events:?}");
        assert!(!unplug_events[0].connected);
        assert_eq!(unplug_events[0].unique_id, BY_PATH_1);
        assert!(camera_event_matches(Some(BY_PATH_1), &unplug_events[0]));
        assert!(camera_event_matches(Some(BY_ID), &unplug_events[0]));

        // 3. Replug camera 1 on port 1 (new kernel node video4): connect event
        // matches BY_PATH_1 so preview_camera reconnects it.
        let mut after_replug_1 = after_unplug_1.clone();
        after_replug_1.insert(
            BY_PATH_1.to_string(),
            SeenCamera {
                name: "USB Camera (1) · USB 1-2.1".to_string(),
                node: Some("video4".to_string()),
                alternate_unique_id: Some(BY_ID.to_string()),
            },
        );
        let replug_events = edges(&after_unplug_1, &after_replug_1, &BTreeSet::new(), "t3");
        assert_eq!(replug_events.len(), 1, "{replug_events:?}");
        assert!(replug_events[0].connected);
        assert_eq!(replug_events[0].unique_id, BY_PATH_1);
        assert!(camera_event_matches(Some(BY_PATH_1), &replug_events[0]));
        assert!(camera_event_matches(Some(BY_ID), &replug_events[0]));
    }

    #[test]
    fn topology_generation_advances_on_change() {
        let before = topology_generation();
        note_topology_change();
        assert!(topology_generation() > before);
    }
}
