//! Plan 220 S4.2c: the Linux presenter, the route P4-D2 chose: the backend's
//! CPU-composed frames, already whole BGRA pixels in the shared-memory ring
//! (`videorc-preview-ring`, S4.1d), put on the screen by the display server
//! itself, outside Slint's redraw.
//!
//! - **Wayland:** a `wl_subsurface` of the host window's own `wl_surface`,
//!   fed by a `wl_shm` pool over the ring's memory file. The presenter pins
//!   each slot before the reader's lease goes back and keeps it pinned until
//!   the compositor releases it and it no longer holds the last picture.
//!   This lets a hidden child remap with its last frame. Viewporter scales the
//!   buffer to the slot on the compositor's side; the subsurface follows the
//!   slot through `set_position` (applied with the parent's commit, the same
//!   frame the UI lays the slot out) and `set_destination`.
//! - **X11** (XWayland on ogre; a real X server speaks the same
//!   extensions): a child window of the host window, fed by MIT-SHM 1.2 fd
//!   passing of a memory file of the presenter's own, three frames long. A
//!   frame is a copy of the leased slot into one of those frames the server
//!   is not reading, one `shm::put_image` from it into a pixmap of the
//!   frame's size, then an XRender composite of that pixmap, scaled to the
//!   child, so the picture fits the slot as viewporter fits it on Wayland.
//!   The ring's lease goes once the copy is done; a frame of the presenter's
//!   own is written again only after its `ShmCompletion` (or the X error
//!   that refused its put). The ring lease never depends on the server. A
//!   stalled server can still hold the thread inside a write or a reply
//!   wait (x11rb has no deadline on either), so those are bounded from
//!   outside: the setup's one checked request gets `SETUP_WAIT`, and the
//!   presenter's drop shuts the connection's socket down when the thread
//!   has not ended `SHUTDOWN_GRACE` after its quit.
//!
//! Both are the "layer route" of the element on Linux, named
//! `wl-shm-subsurface` or `x11-shm-child-window` in the surface's status:
//! a CPU preview on a shared-memory surface, never a native GPU surface
//! (PF3). Slint's texture route (S4.1d) is the fallback when neither window
//! system is there, and the editor's route.
//!
//! The presenter owns one thread: it connects (Wayland: winit's own display,
//! with a queue of its own; X11: a connection of its own), builds the child,
//! and then serves commands: the ring to map, a frame to show, the slot's
//! rect, hidden or shown. The window handles are read on the UI thread and
//! cross as integers, as the spike did (`crates/videorc-spike-slint`,
//! S4.2b).

use std::os::fd::{AsRawFd, BorrowedFd, FromRawFd, OwnedFd};
use std::ptr::NonNull;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use raw_window_handle::{HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle};
use videorc_preview_ring::RingInfo;
use videorc_protocol::PreviewSurfaceBacking;

use crate::{ChildSurfaceMapping, LayerRect, SurfaceMappingAction};

/// How long `attach` waits for the thread to connect and build the child.
const ATTACH_WAIT: Duration = Duration::from_secs(5);
/// X11: how long a frame waits for the display server to release a
/// ring slot if it was still busy (normally instant because `RingWriter`
/// skips display-pinned slots).
const RELEASE_WAIT: Duration = Duration::from_millis(250);
/// The thread's idle poll: it wakes for a command, a server event, or this.
const IDLE_POLL: Duration = Duration::from_millis(250);
/// X11: how long the drop lets the thread end by itself after its Quit
/// before it shuts the connection's socket down under it.
const SHUTDOWN_GRACE: Duration = Duration::from_millis(500);
/// X11: how long a setup request may wait for the server's verdict before
/// the connection is shut down.
const SETUP_WAIT: Duration = Duration::from_secs(2);

/// A host window the presenter can attach to: it needs the window's handle
/// (the `wl_surface`, the X11 window) and the display's (the `wl_display`).
pub trait NativeHost: HasWindowHandle + HasDisplayHandle {}

impl<T: HasWindowHandle + HasDisplayHandle + ?Sized> NativeHost for T {}

/// Which window system hosts the frames.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Backing {
    /// A `wl_subsurface` over a `wl_shm` pool on the ring.
    WaylandSubsurface,
    /// An X11 child window fed by MIT-SHM over the ring.
    X11ChildWindow,
}

impl Backing {
    /// The surface status's name for it (`videorc-protocol`).
    pub fn protocol(self) -> PreviewSurfaceBacking {
        match self {
            Backing::WaylandSubsurface => PreviewSurfaceBacking::WlShmSubsurface,
            Backing::X11ChildWindow => PreviewSurfaceBacking::X11ShmChildWindow,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Backing::WaylandSubsurface => "wl_subsurface over the shared-memory ring (wl_shm)",
            Backing::X11ChildWindow => "X11 child window over the shared-memory ring (MIT-SHM)",
        }
    }
}

/// What the presenter did with one frame (shared with the Windows
/// presenter, `crate::gpui_image`).
pub use crate::cpu_frames::PresentReport;

/// The window's native handles, as integers for the presenter thread.
#[derive(Debug, Clone, Copy)]
struct NativeHandles {
    wayland_display: usize,
    wayland_surface: usize,
    x11_window: u32,
}

fn native_handles(window: &dyn NativeHost) -> Result<NativeHandles, String> {
    let raw_window = window
        .window_handle()
        .map_err(|error| format!("no window handle: {error}"))?
        .as_raw();
    let raw_display = window
        .display_handle()
        .map_err(|error| format!("no display handle: {error}"))?
        .as_raw();
    let mut handles = NativeHandles {
        wayland_display: 0,
        wayland_surface: 0,
        x11_window: 0,
    };
    match raw_window {
        RawWindowHandle::Wayland(wayland) => {
            handles.wayland_surface = wayland.surface.as_ptr() as usize;
        }
        RawWindowHandle::Xlib(xlib) => handles.x11_window = xlib.window as u32,
        RawWindowHandle::Xcb(xcb) => handles.x11_window = xcb.window.get(),
        other => return Err(format!("an unexpected window handle: {other:?}")),
    }
    if let RawDisplayHandle::Wayland(wayland) = raw_display {
        handles.wayland_display = wayland.display.as_ptr() as usize;
    }
    Ok(handles)
}

/// The slot's rect in the host window, logical points, and the window's
/// scale (X11 places in device pixels).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Placement {
    pub rect: LayerRect,
    pub scale: f64,
}

impl Placement {
    fn wayland_rect(self) -> Option<(i32, i32, i32, i32)> {
        let rect = self.rect;
        rect.is_non_empty().then(|| {
            (
                rect.x.round() as i32,
                rect.y.round() as i32,
                rect.width.round().max(1.0) as i32,
                rect.height.round().max(1.0) as i32,
            )
        })
    }

    fn wayland_rect_to_apply(
        self,
        previous: Option<(i32, i32, i32, i32)>,
        force: bool,
    ) -> Option<(i32, i32, i32, i32)> {
        self.wayland_rect()
            .filter(|rect| force || previous != Some(*rect))
    }
}

/// The ring the reader has mapped, for the presenter's own view of it: a
/// duplicate of the memory file's descriptor (valid while this lives,
/// whatever the backend does with its own) and the layout.
pub struct RingMapping {
    pub fd: OwnedFd,
    pub info: RingInfo,
}

enum Command {
    /// The ring to build buffers over (`None` takes them down).
    Ring(Option<RingMapping>),
    /// Pause presentation and keep the Wayland picture for uncover probes.
    RestRing,
    Present {
        slot: u32,
        frame_id: u64,
        reply: Sender<PresentReport>,
    },
    Place {
        placement: Placement,
        force: bool,
    },
    Hidden(bool),
    /// The Scene editor's chrome over the video ([`crate::chrome`]):
    /// Wayland shows it in a subsurface of its own above the video's; X11
    /// has no transparent child to put it in, so it ignores it (the Scene
    /// canvas falls back to the schematic there, by name). `None` takes it
    /// down.
    Chrome(Option<crate::chrome::ChromeScene>),
    /// Where to say whether the compositor still shows the child
    /// ([`Occlusion`]): Wayland only; X11 ignores it.
    Occlusion(tokio::sync::watch::Sender<bool>),
    ParentRedraw(tokio::sync::mpsc::Sender<()>),
    WakeOnRelease(ReleaseWake),
    Quit,
}

type ReleaseWake = Arc<dyn Fn() + Send + Sync>;

/// How often a mapped child asks the compositor for a frame callback.
const OCCLUSION_PROBE_EVERY: Duration = Duration::from_millis(250);

/// How long a probe may go unanswered before the child counts as hidden:
/// the compositor stopped showing it (another workspace, minimized, fully
/// covered). The element's feed then rests; the probe's answer, when the
/// child shows again, brings it back.
const OCCLUDED_AFTER: Duration = Duration::from_millis(500);

/// Whether the compositor still shows the child, from frame callbacks
/// (Wayland). The thread asks [`Self::probe`] while the child is mapped,
/// hands [`Self::answered`] the callbacks that come
/// back, calls [`Self::check`] as it goes round, and [`Self::reset`] when
/// the child is unmapped (an unmapped surface's callback never comes).
#[derive(Default)]
struct Occlusion {
    /// The element's flag; `None` while nobody listens.
    tx: Option<tokio::sync::watch::Sender<bool>>,
    /// The probe in flight's number: a callback of an older one is stale.
    seq: u64,
    pending_since: Option<Instant>,
    last_probe: Option<Instant>,
    /// A probe came back since the child was last mapped: callbacks work
    /// here, so a silence means something. Never judged before.
    confirmed: bool,
    occluded: bool,
}

impl Occlusion {
    fn listen(&mut self, tx: tokio::sync::watch::Sender<bool>) {
        tx.send_replace(self.occluded);
        self.tx = Some(tx);
    }

    fn publish(&mut self, occluded: bool) {
        if self.occluded == occluded {
            return;
        }
        self.occluded = occluded;
        if let Some(tx) = self.tx.as_ref() {
            tx.send_replace(occluded);
        }
    }

    /// A frame is about to be committed: the number of the callback to ask
    /// for with it, or none (one is in flight, or the last went out lately).
    fn probe(&mut self, now: Instant) -> Option<u64> {
        if self.pending_since.is_some()
            || self
                .last_probe
                .is_some_and(|at| now.saturating_duration_since(at) < OCCLUSION_PROBE_EVERY)
        {
            return None;
        }
        self.seq += 1;
        self.pending_since = Some(now);
        self.last_probe = Some(now);
        Some(self.seq)
    }

    /// The compositor answered probe `seq`: it shows the child.
    fn answered(&mut self, seq: u64) {
        if seq != self.seq {
            return;
        }
        self.pending_since = None;
        self.confirmed = true;
        self.publish(false);
    }

    /// A probe unanswered for [`OCCLUDED_AFTER`] hides the child.
    fn check(&mut self, now: Instant) {
        if self.confirmed
            && self
                .pending_since
                .is_some_and(|at| now.saturating_duration_since(at) >= OCCLUDED_AFTER)
        {
            self.publish(true);
        }
    }

    /// The child was unmapped (or its buffer taken down): no callback comes
    /// for it, so the probe in flight is forgotten and nothing is judged
    /// until one comes back again. Not hidden by the compositor: the host's
    /// own hide (or the ring's change) says why nothing shows.
    fn reset(&mut self) {
        self.seq += 1;
        self.pending_since = None;
        self.last_probe = None;
        self.confirmed = false;
        self.publish(false);
    }
}

/// A pipe the client rings so the thread's poll wakes for a command.
struct Doorbell {
    read: OwnedFd,
    write: OwnedFd,
}

impl Doorbell {
    fn new() -> Result<Self, String> {
        let mut fds = [0 as libc::c_int; 2];
        // SAFETY: a two-element array for pipe2.
        let made = unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_NONBLOCK | libc::O_CLOEXEC) };
        if made != 0 {
            return Err(format!(
                "the presenter's doorbell pipe: {}",
                std::io::Error::last_os_error()
            ));
        }
        // SAFETY: pipe2 gave two fresh descriptors this struct now owns.
        Ok(unsafe {
            Self {
                read: OwnedFd::from_raw_fd(fds[0]),
                write: OwnedFd::from_raw_fd(fds[1]),
            }
        })
    }

    fn ring(&self) {
        let byte = [1_u8];
        // SAFETY: one byte from a live buffer into an open pipe; a full
        // pipe (EAGAIN) means the thread is already due to wake.
        let _ = unsafe { libc::write(self.write.as_raw_fd(), byte.as_ptr().cast(), 1) };
    }

    fn drain(&self) {
        let mut sink = [0_u8; 64];
        loop {
            // SAFETY: reads into a live buffer of the given size.
            let read = unsafe { libc::read(self.read.as_raw_fd(), sink.as_mut_ptr().cast(), 64) };
            if read <= 0 {
                break;
            }
        }
    }
}

/// Where the child sits against the host window's own drawing (plan 260
/// S2.3c; spike S0.3 measured both under GPUI).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Stacking {
    /// Over the host's drawing: nothing the UI draws over the slot shows
    /// (Slint's route, and X11's only one).
    #[default]
    AboveHost,
    /// Wayland: under the host's own surface (`wl_subsurface.place_below`,
    /// applied with the parent's next commit). The UI draws over the frames
    /// wherever it paints (the editor's handles, the label pills, popups),
    /// so it must leave the slot transparent to show them.
    BelowHost,
}

/// The stacking a backing gives for a request: X11 stacks a child window
/// over its parent's drawing, so it is always above.
pub fn effective_stacking(requested: Stacking, backing: Backing) -> Stacking {
    match backing {
        Backing::WaylandSubsurface => requested,
        Backing::X11ChildWindow => Stacking::AboveHost,
    }
}

/// The `Send` half: what the ring's reader thread needs to show frames and
/// name the ring.
#[derive(Clone)]
pub struct PresenterClient {
    commands: Sender<Command>,
    bell: Arc<Doorbell>,
    backing: Backing,
}

#[cfg(test)]
impl PresenterClient {
    /// A client of `backing` with no presenter thread behind it.
    pub(crate) fn for_test(backing: Backing) -> Self {
        let (commands, _) = mpsc::channel();
        Self {
            commands,
            bell: Arc::new(Doorbell::new().expect("a doorbell pipe")),
            backing,
        }
    }
}

impl PresenterClient {
    fn send(&self, command: Command) {
        let _ = self.commands.send(command);
        self.bell.ring();
    }

    /// The ring whose slots the buffers map; `None` takes them down.
    pub fn set_ring(&self, ring: Option<RingMapping>) {
        self.send(Command::Ring(ring));
    }

    pub(crate) fn rest_ring(&self) {
        self.send(Command::RestRing);
    }

    /// Hands a leased slot to the thread. The lease may go back once the
    /// report arrives: display pins protect any pixels still in use.
    pub fn present(&self, slot: u32, frame_id: u64) -> Receiver<PresentReport> {
        let (reply, receiver) = mpsc::channel();
        self.send(Command::Present {
            slot,
            frame_id,
            reply,
        });
        receiver
    }

    /// How the child asks the reader for the newest picture again: when a
    /// slot it had to pass over is free (Wayland), and when it comes into
    /// view after a picture it couldn't show (both).
    pub(crate) fn wake_on_release(&self, wake: ReleaseWake) {
        self.send(Command::WakeOnRelease(wake));
    }

    pub fn backing(&self) -> Backing {
        self.backing
    }
}

/// The presenter: its own thread, its child surface or window in the host
/// window, taken down with it.
pub struct Presenter {
    client: PresenterClient,
    thread: Option<JoinHandle<()>>,
    /// Disconnects when the thread ends (its sender goes with it).
    ended: Receiver<()>,
    /// X11: a duplicate of the connection's socket, so the drop can shut it
    /// down when the thread does not end by itself (a flush or a reply wait
    /// on a stalled server). `None` on Wayland: that display is winit's.
    x11_socket: Option<OwnedFd>,
    placement: Option<Placement>,
    hidden: bool,
    /// What the child got ([`effective_stacking`]).
    stacking: Stacking,
    /// The chrome last sent (a repeat sends nothing).
    chrome: Option<crate::chrome::ChromeScene>,
}

impl Presenter {
    /// [`Self::attach_with`] above the host's drawing.
    pub fn attach(window: &dyn NativeHost) -> Result<Self, String> {
        Self::attach_with(window, Stacking::AboveHost)
    }

    /// Builds the child in `window`: a subsurface under Wayland (stacked as
    /// `requested`), a child window under X11 (always above), or the reason
    /// neither could be (the caller's fallback is the texture route, named).
    pub fn attach_with(window: &dyn NativeHost, requested: Stacking) -> Result<Self, String> {
        let handles = native_handles(window)?;
        // The Wayland child borrows winit's display and the window's
        // surface (raw pointers); the X11 child has a connection of its own
        // and only the parent's window id.
        let borrows_host = handles.wayland_display != 0 && handles.wayland_surface != 0;
        let bell = Arc::new(Doorbell::new()?);
        let (commands, inbox) = mpsc::channel::<Command>();
        let (ready_tx, ready_rx) = mpsc::channel::<Result<Backing, String>>();
        let (ended_tx, ended) = mpsc::channel::<()>();
        let (socket_tx, socket_rx) = mpsc::channel::<OwnedFd>();
        // Set when `attach` stopped waiting: a child built after that closes
        // at once instead of serving a caller that is gone.
        let abandoned = Arc::new(AtomicBool::new(false));
        let thread_abandoned = abandoned.clone();
        let thread_bell = bell.clone();
        let thread = std::thread::Builder::new()
            .name("videorc-linux-presenter".to_string())
            .spawn(move || {
                // Dropped when the thread ends: the drop's grace wait.
                let _ended = ended_tx;
                let wanted = |backing: Backing| {
                    !thread_abandoned.load(Ordering::Acquire) && ready_tx.send(Ok(backing)).is_ok()
                };
                if handles.wayland_display != 0 && handles.wayland_surface != 0 {
                    match wayland::Child::build(handles, requested) {
                        Ok(child) if wanted(Backing::WaylandSubsurface) => {
                            child.run(inbox, &thread_bell);
                        }
                        Ok(child) => child.close(),
                        Err(error) => {
                            let _ = ready_tx.send(Err(format!("Wayland subsurface: {error}")));
                        }
                    }
                } else if handles.x11_window != 0 {
                    match x11::Child::build(handles) {
                        Ok(child) => match child.cancel_handle() {
                            // Before the readiness, so `attach` has it: an
                            // X11 presenter is never ready without the handle
                            // that bounds its drop.
                            Ok(socket) => {
                                let _ = socket_tx.send(socket);
                                if wanted(Backing::X11ChildWindow) {
                                    child.run(inbox, &thread_bell);
                                } else {
                                    child.close();
                                }
                            }
                            Err(error) => {
                                child.close();
                                let _ = ready_tx.send(Err(format!(
                                    "X11 child window: the connection's socket could not be duplicated for its shutdown: {error}"
                                )));
                            }
                        },
                        Err(error) => {
                            let _ = ready_tx.send(Err(format!("X11 child window: {error}")));
                        }
                    }
                } else {
                    let _ = ready_tx.send(Err(
                        "the window is neither a Wayland surface nor an X11 window".to_string(),
                    ));
                }
            })
            .map_err(|error| format!("spawning the presenter thread: {error}"))?;
        let backing = match ready_rx.recv_timeout(ATTACH_WAIT) {
            Ok(Ok(backing)) => backing,
            Ok(Err(error)) => {
                let _ = thread.join();
                return Err(error);
            }
            Err(_) => {
                // Stop it: a child built from now on closes at once, and one
                // that got its answer in sees its commands end.
                abandoned.store(true, Ordering::Release);
                drop(commands);
                bell.ring();
                if borrows_host {
                    // The thread may still be inside `registry_queue_init`
                    // on winit's display, and would then use the window's
                    // surface: nothing can cancel that, and nothing here can
                    // keep the window alive, so it is joined before this
                    // returns, however long it takes. Its wait is a roundtrip
                    // on the display winit's own loop shares, so a compositor
                    // that stalls it has stalled the UI already.
                    while ready_rx.recv().is_ok() {}
                    let _ = thread.join();
                    return Err(format!(
                        "the presenter thread did not connect within {ATTACH_WAIT:?}"
                    ));
                }
                // X11: the thread holds only its own connection and the
                // parent's id (an X id, not a pointer: a gone window is an X
                // error, never a use after free). It is joined when it ends
                // within another wait, and left to end by itself otherwise.
                return Err(match ready_rx.recv_timeout(ATTACH_WAIT) {
                    Err(mpsc::RecvTimeoutError::Timeout) => format!(
                        "the presenter thread did not connect within {ATTACH_WAIT:?}, and did not stop within another {ATTACH_WAIT:?}"
                    ),
                    _ => {
                        // Its answer (or its end) arrived: the readiness
                        // sender goes with the thread, so wait for the end.
                        while ready_rx.recv().is_ok() {}
                        let _ = thread.join();
                        format!("the presenter thread did not connect within {ATTACH_WAIT:?}")
                    }
                });
            }
        };
        Ok(Self {
            client: PresenterClient {
                commands,
                bell,
                backing,
            },
            thread: Some(thread),
            ended,
            x11_socket: socket_rx.try_recv().ok(),
            placement: None,
            hidden: false,
            stacking: effective_stacking(requested, backing),
            chrome: None,
        })
    }

    pub fn client(&self) -> PresenterClient {
        self.client.clone()
    }

    pub fn backing(&self) -> Backing {
        self.client.backing
    }

    /// Where the child sits: what the UI must paint over the slot (a
    /// transparent hole when it is below).
    pub fn stacking(&self) -> Stacking {
        self.stacking
    }

    /// Moves the child onto the slot's rect. Returns true when it changed.
    pub fn set_placement(&mut self, placement: Placement) -> bool {
        if self.placement == Some(placement) {
            return false;
        }
        let previous = self.placement.replace(placement);
        if self.client.backing != Backing::WaylandSubsurface
            || previous.is_none_or(|previous| previous.wayland_rect() != placement.wayland_rect())
        {
            self.client.send(Command::Place {
                placement,
                force: false,
            });
        }
        true
    }

    /// The child again where it is (`present-kick`).
    pub fn reapply_placement(&self) {
        if let Some(placement) = self.placement {
            self.client.send(Command::Place {
                placement,
                force: true,
            });
        }
    }

    pub fn placement(&self) -> Option<Placement> {
        self.placement
    }

    /// Hidden: the child shows nothing (the host's decision: a sheet over
    /// the slot, the Preview in another window); shown: restore the picture.
    pub fn set_hidden(&mut self, hidden: bool) {
        if self.hidden == hidden {
            return;
        }
        self.hidden = hidden;
        self.client.send(Command::Hidden(hidden));
    }

    pub fn is_hidden(&self) -> bool {
        self.hidden
    }

    /// Says on `tx` whether the compositor still shows the child (Wayland's
    /// frame callbacks, [`Occlusion`]); X11 never says it is hidden.
    pub fn watch_occlusion(&self, tx: tokio::sync::watch::Sender<bool>) {
        self.client.send(Command::Occlusion(tx));
    }

    /// Once a subsurface position is flushed, ask the host to commit it.
    pub(crate) fn watch_parent_redraw(&self, tx: tokio::sync::mpsc::Sender<()>) {
        if self.client.backing == Backing::WaylandSubsurface {
            self.client.send(Command::ParentRedraw(tx));
        }
    }

    /// Whether this backing can show the Scene editor's chrome over the
    /// video: Wayland's subsurfaces can; an X11 child window is opaque and
    /// on top, with no transparent sibling to draw in.
    pub fn chrome_supported(&self) -> bool {
        chrome_supported(self.client.backing)
    }

    /// The Scene editor's chrome over the video, or none. Returns true when
    /// it changed (and was sent).
    pub fn set_chrome(&mut self, scene: Option<crate::chrome::ChromeScene>) -> bool {
        if self.chrome == scene {
            return false;
        }
        self.chrome = scene.clone();
        self.client.send(Command::Chrome(scene));
        true
    }
}

/// Wayland shows the chrome in a subsurface above the video; X11 cannot.
pub fn chrome_supported(backing: Backing) -> bool {
    backing == Backing::WaylandSubsurface
}

impl Drop for Presenter {
    fn drop(&mut self) {
        self.client.send(Command::Quit);
        let Some(thread) = self.thread.take() else {
            return;
        };
        // X11: the thread sees the Quit within one poll, unless it is inside
        // a write or a reply wait on a server that stopped reading. Past the
        // grace, its socket is shut down from here: every wait on it ends
        // with an error, the thread takes its child down (the requests fail;
        // the server frees a gone client's resources) and ends, and its own
        // buffers go with it. So the join below is bounded on X11. On
        // Wayland the thread only ever waits for a bounded poll.
        if let Some(socket) = self.x11_socket.as_ref()
            && matches!(
                self.ended.recv_timeout(SHUTDOWN_GRACE),
                Err(mpsc::RecvTimeoutError::Timeout)
            )
        {
            eprintln!(
                "[preview] x11 presenter: no end within {SHUTDOWN_GRACE:?} of its quit; its connection is shut down"
            );
            shutdown_socket(socket.as_raw_fd());
        }
        let _ = thread.join();
    }
}

/// Shuts a socket down both ways: a blocked read or write on it, in any
/// thread, returns with an error. The descriptor stays open (its owner
/// closes it).
fn shutdown_socket(fd: libc::c_int) {
    // SAFETY: shutdown on a descriptor the caller keeps open; it never
    // touches memory.
    unsafe { libc::shutdown(fd, libc::SHUT_RDWR) };
}

/// Polls `fds` until one is readable or `timeout` passes; the answer says
/// which (bit `i` for `fds[i]`).
fn poll_readable(fds: &[libc::c_int], timeout: Duration) -> u32 {
    let mut polls: Vec<libc::pollfd> = fds
        .iter()
        .map(|&fd| libc::pollfd {
            fd,
            events: libc::POLLIN,
            revents: 0,
        })
        .collect();
    // SAFETY: a live array of pollfds of the given length, a bounded wait.
    let ready = unsafe {
        libc::poll(
            polls.as_mut_ptr(),
            polls.len() as libc::nfds_t,
            timeout.as_millis().min(i32::MAX as u128) as i32,
        )
    };
    if ready <= 0 {
        return 0;
    }
    polls
        .iter()
        .enumerate()
        .filter(|(_, poll)| poll.revents & (libc::POLLIN | libc::POLLHUP | libc::POLLERR) != 0)
        .fold(0, |mask, (index, _)| mask | (1 << index))
}

/// A shared mapping of a memory file, unmapped on drop. It never hands out
/// the whole region: the ring's other slots and header are written by the
/// backend while this lives.
struct Mapped {
    ptr: NonNull<u8>,
    len: usize,
}

impl Mapped {
    fn map(fd: BorrowedFd<'_>, len: usize, writable: bool) -> Result<Self, String> {
        let prot = if writable {
            libc::PROT_READ | libc::PROT_WRITE
        } else {
            libc::PROT_READ
        };
        // SAFETY: a fresh shared mapping of `len` bytes of a live descriptor.
        let ptr = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                len,
                prot,
                libc::MAP_SHARED,
                fd.as_raw_fd(),
                0,
            )
        };
        if ptr == libc::MAP_FAILED {
            return Err(format!("mmap: {}", std::io::Error::last_os_error()));
        }
        NonNull::new(ptr.cast::<u8>())
            .map(|ptr| Self { ptr, len })
            .ok_or_else(|| "mmap gave a null mapping".to_string())
    }

    /// `len` bytes at `offset` of a mapping this process alone writes.
    fn slice_mut(&mut self, offset: usize, len: usize) -> Option<&mut [u8]> {
        let end = offset.checked_add(len)?;
        // SAFETY: inside the mapping; only this thread writes it, and `&mut
        // self` keeps this the one slice.
        (end <= self.len)
            .then(|| unsafe { std::slice::from_raw_parts_mut(self.ptr.as_ptr().add(offset), len) })
    }
}

impl Drop for Mapped {
    fn drop(&mut self) {
        // SAFETY: the mapping `map` made, unmapped once.
        unsafe { libc::munmap(self.ptr.as_ptr().cast(), self.len) };
    }
}

/// A memory file of `len` bytes for the presenter's own buffers.
fn own_memory(len: usize) -> Result<OwnedFd, String> {
    // SAFETY: a static NUL-terminated name.
    let raw = unsafe { libc::memfd_create(c"videorc-preview-frames".as_ptr(), libc::MFD_CLOEXEC) };
    if raw < 0 {
        return Err(format!("memfd_create: {}", std::io::Error::last_os_error()));
    }
    // SAFETY: memfd_create gave a fresh descriptor this now owns.
    let fd = unsafe { OwnedFd::from_raw_fd(raw) };
    let size = libc::off_t::try_from(len).map_err(|_| format!("{len} bytes is too large"))?;
    // SAFETY: sizing a descriptor this owns.
    if unsafe { libc::ftruncate(fd.as_raw_fd(), size) } != 0 {
        return Err(format!("ftruncate: {}", std::io::Error::last_os_error()));
    }
    Ok(fd)
}

fn report(
    frame_id: u64,
    started_at: Instant,
    committed_at: Option<Instant>,
    released: bool,
    shown: bool,
    error: Option<String>,
) -> PresentReport {
    PresentReport {
        frame_id,
        started_at,
        committed_at,
        released,
        shown,
        error,
    }
}

mod wayland {
    //! The `wl_subsurface` half.

    use std::collections::HashMap;
    use std::fs::File;
    use std::os::unix::fs::MetadataExt;
    use std::sync::mpsc::Receiver;
    use std::time::{Duration, Instant};

    use wayland_client::backend::{Backend, ObjectId};
    use wayland_client::globals::{GlobalListContents, registry_queue_init};
    use wayland_client::protocol::wl_buffer::{self, WlBuffer};
    use wayland_client::protocol::wl_callback::{self, WlCallback};
    use wayland_client::protocol::wl_compositor::WlCompositor;
    use wayland_client::protocol::wl_region::WlRegion;
    use wayland_client::protocol::wl_registry::WlRegistry;
    use wayland_client::protocol::wl_shm::{self, WlShm};
    use wayland_client::protocol::wl_shm_pool::WlShmPool;
    use wayland_client::protocol::wl_subcompositor::WlSubcompositor;
    use wayland_client::protocol::wl_subsurface::WlSubsurface;
    use wayland_client::protocol::wl_surface::WlSurface;
    use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle, delegate_noop};
    use wayland_protocols::wp::viewporter::client::wp_viewport::WpViewport;
    use wayland_protocols::wp::viewporter::client::wp_viewporter::WpViewporter;

    use std::os::fd::AsFd;
    use std::sync::mpsc::TryRecvError;

    use videorc_preview_ring::RingSlotPins;

    use super::{
        ChildSurfaceMapping, Command, Doorbell, IDLE_POLL, Mapped, NativeHandles, Occlusion,
        Placement, ReleaseWake, RingMapping, Stacking, SurfaceMappingAction, own_memory,
        poll_readable, report,
    };
    use crate::chrome::ChromeScene;

    /// The dispatch state: ring slots stay pinned while the compositor uses
    /// them or while they hold the last picture for a remap.
    #[derive(Default)]
    struct DisplaySlots {
        in_flight: Vec<usize>,
        last_attached: Option<usize>,
        remap_buffers: Vec<WlBuffer>,
        pins: Option<RingSlotPins>,
        deferred: bool,
    }

    #[derive(Default)]
    struct State {
        pool_id: Option<u64>,
        next_pool_id: u64,
        slots: DisplaySlots,
        retired: HashMap<u64, (Pool, DisplaySlots)>,
        replay_latest: bool,
        /// The chrome's own buffers, likewise.
        chrome_released: Vec<bool>,
        /// The last occlusion probe the compositor answered ([`Occlusion`]).
        probe_answered: Option<u64>,
    }

    impl DisplaySlots {
        fn take_for_retirement(&mut self, retain_picture: bool) -> Option<Self> {
            if retain_picture {
                return None;
            }
            if let Some(last) = self.last_attached.take() {
                self.unpin_if_unused(last);
            }
            self.deferred = false;
            Some(std::mem::take(self))
        }

        fn has_in_flight(&self) -> bool {
            self.in_flight.iter().any(|uses| *uses != 0)
        }

        /// The caller holds the reader lease. Under pressure, remember only
        /// to request the newest frame on release, holding no lease or pin.
        fn try_pin(&mut self, slot: usize) -> bool {
            // Two display slots let a compositor release a buffer when
            // replaced. Four-slot rings also leave a latest and a write slot.
            let limit = self.in_flight.len().saturating_sub(2).max(2);
            let in_use = self.in_flight.iter().filter(|uses| **uses != 0).count();
            if self.in_flight[slot] != 0 || in_use >= limit {
                self.deferred = true;
                return false;
            }
            if let Some(pins) = &self.pins {
                if in_use + 1 == limit
                    && let Some(last) = self.last_attached
                    && self.in_flight[last] == 0
                {
                    // The compositor released this picture and the reader
                    // lease already protects the frame taking its place.
                    self.last_attached = None;
                    pins.unpin(last as u32);
                }
                pins.pin(slot as u32);
            }
            self.deferred = false;
            true
        }

        fn release_slot(&mut self, slot: usize) -> bool {
            self.in_flight[slot] -= 1;
            self.unpin_if_unused(slot);
            std::mem::take(&mut self.deferred)
        }

        fn release_buffer(&mut self, proxy: &WlBuffer, slot: usize) -> bool {
            if let Some(index) = self.remap_buffers.iter().position(|remap| remap == proxy) {
                self.remap_buffers.swap_remove(index).destroy();
            }
            self.release_slot(slot)
        }

        fn unpin_if_unused(&self, slot: usize) {
            if self.last_attached != Some(slot)
                && self.in_flight.get(slot) == Some(&0)
                && let Some(pins) = &self.pins
            {
                pins.unpin(slot as u32);
            }
        }

        fn clear_remap_buffers(&mut self) {
            for buffer in self.remap_buffers.drain(..) {
                buffer.destroy();
            }
        }
    }

    /// An occlusion probe's number ([`Occlusion::probe`]).
    struct Probe(u64);

    impl Dispatch<WlCallback, Probe> for State {
        fn event(
            state: &mut Self,
            _: &WlCallback,
            event: wl_callback::Event,
            probe: &Probe,
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            if let wl_callback::Event::Done { .. } = event {
                state.probe_answered = Some(state.probe_answered.unwrap_or_default().max(probe.0));
            }
        }
    }

    /// Use a local pool ID because a ring can be mapped more than once.
    struct VideoBuffer {
        pool_id: u64,
        slot: usize,
    }

    /// A chrome buffer's index (its own user data, so its release never
    /// lands on a video buffer's).
    struct ChromeBuffer(usize);

    impl Dispatch<WlBuffer, ChromeBuffer> for State {
        fn event(
            state: &mut Self,
            _: &WlBuffer,
            event: wl_buffer::Event,
            index: &ChromeBuffer,
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            if let wl_buffer::Event::Release = event
                && let Some(released) = state.chrome_released.get_mut(index.0)
            {
                *released = true;
            }
        }
    }

    /// The chrome's two buffers of one size in a memory file of their own.
    struct ChromePool {
        width: u32,
        height: u32,
        memory: Mapped,
        _fd: std::os::fd::OwnedFd,
        pool: WlShmPool,
        buffers: Vec<WlBuffer>,
    }

    impl ChromePool {
        fn bytes(&self) -> usize {
            self.width as usize * self.height as usize * 4
        }
    }

    impl Drop for ChromePool {
        fn drop(&mut self) {
            for buffer in &self.buffers {
                buffer.destroy();
            }
            self.pool.destroy();
        }
    }

    /// The chrome's subsurface, above the video's, with an empty input
    /// region (the clicks stay the window's).
    struct ChromeLayer {
        surface: WlSurface,
        subsurface: WlSubsurface,
        viewport: WpViewport,
        pool: Option<ChromePool>,
        /// The chrome to show once a buffer is free (or the video shows).
        pending: Option<ChromeScene>,
        /// The chrome on screen, shown again after a hide.
        shown: Option<ChromeScene>,
        attached: Option<usize>,
    }

    /// Two buffers: the one on screen, one to fill.
    const CHROME_BUFFERS: usize = 2;

    impl Dispatch<WlRegistry, GlobalListContents> for State {
        fn event(
            _: &mut Self,
            _: &WlRegistry,
            _: wayland_client::protocol::wl_registry::Event,
            _: &GlobalListContents,
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }

    impl Dispatch<WlBuffer, VideoBuffer> for State {
        fn event(
            state: &mut Self,
            proxy: &WlBuffer,
            event: wl_buffer::Event,
            buffer: &VideoBuffer,
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            if let wl_buffer::Event::Release = event {
                if state.pool_id == Some(buffer.pool_id) {
                    state.replay_latest |= state.slots.release_buffer(proxy, buffer.slot);
                } else if let Some((_, slots)) = state.retired.get_mut(&buffer.pool_id) {
                    slots.release_buffer(proxy, buffer.slot);
                    if !slots.has_in_flight() {
                        state.retired.remove(&buffer.pool_id);
                    }
                }
            }
        }
    }

    delegate_noop!(State: ignore WlCompositor);
    delegate_noop!(State: ignore WlSubcompositor);
    delegate_noop!(State: ignore WlShm);
    delegate_noop!(State: ignore WlShmPool);
    delegate_noop!(State: ignore WlSurface);
    delegate_noop!(State: ignore WlSubsurface);
    delegate_noop!(State: ignore WlRegion);
    delegate_noop!(State: ignore WpViewporter);
    delegate_noop!(State: ignore WpViewport);

    /// Zero-copy `wl_shm` pool mapped directly over the shared-memory ring's
    /// memfd, with one reusable `WlBuffer` per ring slot.
    struct Pool {
        id: u64,
        info: videorc_preview_ring::RingInfo,
        ring_identity: (u64, u64),
        _ring_file: File,
        shm_pool: WlShmPool,
        buffers: Vec<WlBuffer>,
    }

    impl Pool {
        fn create_buffer(&self, qh: &QueueHandle<State>, slot: usize) -> WlBuffer {
            let info = &self.info;
            self.shm_pool.create_buffer(
                info.slot_start(slot as u32) as i32,
                info.width as i32,
                info.height as i32,
                info.stride as i32,
                wl_shm::Format::Argb8888,
                qh,
                VideoBuffer {
                    pool_id: self.id,
                    slot,
                },
            )
        }
    }

    impl Drop for Pool {
        fn drop(&mut self) {
            for buffer in &self.buffers {
                buffer.destroy();
            }
            self.shm_pool.destroy();
        }
    }

    pub(super) struct Child {
        conn: Connection,
        queue: EventQueue<State>,
        state: State,
        shm: WlShm,
        child: WlSurface,
        subsurface: WlSubsurface,
        viewport: WpViewport,
        pool: Option<Pool>,
        ring_ready: bool,
        placement: Option<Placement>,
        applied_placement: Option<(i32, i32, i32, i32)>,
        mapping: ChildSurfaceMapping,
        /// What the chrome subsurface is built from, on its first use.
        compositor: WlCompositor,
        subcompositor: WlSubcompositor,
        viewporter: WpViewporter,
        parent: WlSurface,
        chrome: Option<ChromeLayer>,
        /// Whether the compositor still shows the child (frame callbacks).
        occlusion: Occlusion,
        parent_redraw: Option<tokio::sync::mpsc::Sender<()>>,
        parent_redraw_pending: bool,
        wake_on_release: Option<ReleaseWake>,
        /// A picture came while the child couldn't show it, so the one it
        /// has is out of date (plan 280).
        missed_a_picture: bool,
    }

    impl Child {
        pub(super) fn build(handles: NativeHandles, stacking: Stacking) -> Result<Self, String> {
            // SAFETY: winit's live display pointer; the connection is not
            // owned (winit closes it) and outlives this thread, which the
            // presenter's drop joins before the window goes.
            let backend =
                unsafe { Backend::from_foreign_display(handles.wayland_display as *mut _) };
            let conn = Connection::from_backend(backend);
            let (globals, queue) = registry_queue_init::<State>(&conn)
                .map_err(|error| format!("registry: {error}"))?;
            let qh = queue.handle();
            let compositor: WlCompositor = globals
                .bind(&qh, 4..=6, ())
                .map_err(|error| format!("wl_compositor: {error}"))?;
            let subcompositor: WlSubcompositor = globals
                .bind(&qh, 1..=1, ())
                .map_err(|error| format!("wl_subcompositor: {error}"))?;
            let shm: WlShm = globals
                .bind(&qh, 1..=1, ())
                .map_err(|error| format!("wl_shm: {error}"))?;
            let viewporter: WpViewporter = globals
                .bind(&qh, 1..=1, ())
                .map_err(|error| format!("wp_viewporter: {error}"))?;
            // SAFETY: winit's live wl_surface pointer for this window.
            let parent_id = unsafe {
                ObjectId::from_ptr(WlSurface::interface(), handles.wayland_surface as *mut _)
            }
            .map_err(|error| format!("the parent surface id: {error}"))?;
            let parent = WlSurface::from_id(&conn, parent_id)
                .map_err(|error| format!("the parent surface: {error}"))?;
            let child = compositor.create_surface(&qh, ());
            // Input goes through to the host (the slot's own clicks stay
            // Slint's): an empty input region.
            let region = compositor.create_region(&qh, ());
            child.set_input_region(Some(&region));
            region.destroy();
            let subsurface = subcompositor.get_subsurface(&child, &parent, &qh, ());
            subsurface.set_desync();
            if stacking == Stacking::BelowHost {
                // Applied with the parent's next commit (the UI's next frame).
                subsurface.place_below(&parent);
            }
            let viewport = viewporter.get_viewport(&child, &qh, ());
            Ok(Self {
                conn,
                queue,
                state: State::default(),
                shm,
                child,
                subsurface,
                viewport,
                pool: None,
                ring_ready: false,
                placement: None,
                applied_placement: None,
                mapping: ChildSurfaceMapping::default(),
                compositor,
                subcompositor,
                viewporter,
                parent,
                chrome: None,
                occlusion: Occlusion::default(),
                parent_redraw: None,
                parent_redraw_pending: false,
                wake_on_release: None,
                missed_a_picture: false,
            })
        }

        /// Takes the probes the compositor answered and judges the one in
        /// flight ([`Occlusion`]).
        fn watch_occlusion(&mut self) {
            if let Some(seq) = self.state.probe_answered.take() {
                self.occlusion.answered(seq);
            }
            self.occlusion.check(Instant::now());
        }

        /// Dispatches this queue's events for up to `timeout`, waking early
        /// for a command.
        fn dispatch_for(&mut self, bell: &Doorbell, timeout: Duration) -> Result<(), String> {
            self.queue
                .dispatch_pending(&mut self.state)
                .map_err(|error| format!("dispatch: {error}"))?;
            self.queue
                .flush()
                .map_err(|error| format!("flush: {error}"))?;
            if self.parent_redraw_pending
                && let Some(redraw) = &self.parent_redraw
            {
                self.parent_redraw_pending = false;
                let _ = redraw.try_send(());
            }
            if (self.mapping.can_present() && self.state.replay_latest)
                || self.state.probe_answered.is_some()
            {
                return Ok(());
            }
            let Some(guard) = self.conn.prepare_read() else {
                self.queue
                    .dispatch_pending(&mut self.state)
                    .map_err(|error| format!("dispatch: {error}"))?;
                return Ok(());
            };
            let fd = guard.connection_fd();
            let ready = poll_readable(
                &[
                    std::os::fd::AsRawFd::as_raw_fd(&fd),
                    std::os::fd::AsRawFd::as_raw_fd(&bell.read),
                ],
                timeout,
            );
            // Only the display's own readiness is read: libwayland's read
            // waits for every thread that prepared one (winit's included),
            // so a read on the doorbell alone would stall until winit's
            // loop next wakes.
            if ready & 1 != 0 {
                let _ = guard.read();
            } else {
                drop(guard);
            }
            self.queue
                .dispatch_pending(&mut self.state)
                .map_err(|error| format!("dispatch: {error}"))?;
            Ok(())
        }

        fn set_ring(&mut self, ring: Option<RingMapping>) -> Result<(), String> {
            let Some(ring) = ring else {
                self.clear_ring(false);
                return Ok(());
            };
            self.ring_ready = false;
            let info = ring.info;
            let file = File::from(ring.fd);
            let metadata = file
                .metadata()
                .map_err(|error| format!("reading the ring descriptor: {error}"))?;
            let ring_identity = (metadata.dev(), metadata.ino());
            let maps_ring = |pool: &Pool| pool.info == info && pool.ring_identity == ring_identity;
            if self.pool.as_ref().is_some_and(maps_ring) {
                self.ring_ready = true;
                return Ok(());
            }
            // An active session can hand back the same ring before the
            // compositor releases its old buffers. Reuse its slots so each
            // pin still has one owner.
            let retired_id = self
                .state
                .retired
                .iter()
                .find_map(|(&id, (pool, _))| maps_ring(pool).then_some(id));
            if let Some((pool, slots)) = retired_id.and_then(|id| self.state.retired.remove(&id)) {
                self.clear_ring(false);
                self.state.pool_id = Some(pool.id);
                self.state.slots = slots;
                self.pool = Some(pool);
                self.ring_ready = true;
                return Ok(());
            }
            let pool_len = i32::try_from(info.total_bytes).map_err(|_| {
                format!("{} bytes is too large for a wl_shm pool", info.total_bytes)
            })?;
            let pins = RingSlotPins::map(file.as_fd(), info.slot_count)
                .map_err(|error| format!("mapping the ring's pin header: {error}"))?;
            let qh = self.queue.handle();
            let shm_pool = self.shm.create_pool(file.as_fd(), pool_len, &qh, ());
            let slot_count = info.slot_count as usize;
            self.clear_ring(false);
            self.state.next_pool_id += 1;
            let mut pool = Pool {
                id: self.state.next_pool_id,
                info,
                ring_identity,
                _ring_file: file,
                shm_pool,
                buffers: Vec::new(),
            };
            pool.buffers = (0..slot_count)
                .map(|slot| pool.create_buffer(&qh, slot))
                .collect();
            self.state.pool_id = Some(pool.id);
            self.state.slots.in_flight = vec![0; slot_count];
            self.state.slots.pins = Some(pins);
            self.pool = Some(pool);
            self.ring_ready = true;
            Ok(())
        }

        fn clear_ring(&mut self, retain_picture: bool) {
            self.ring_ready = false;
            let Some(slots) = self.state.slots.take_for_retirement(retain_picture) else {
                return;
            };
            self.state.pool_id = None;
            self.state.replay_latest = false;
            if let Some(pool) = self.pool.take() {
                self.unmap_child();
                if slots.has_in_flight() {
                    self.state.retired.insert(pool.id, (pool, slots));
                }
            }
        }

        fn unmap_child(&mut self) {
            self.applied_placement = None;
            self.child.attach(None, 0, 0);
            self.viewport.set_destination(-1, -1);
            self.child.commit();
            let _ = self.queue.flush();
            self.occlusion.reset();
        }

        fn apply_visible_placement(&mut self, placement: Placement, force: bool) -> bool {
            let Some(applied) = placement.wayland_rect_to_apply(self.applied_placement, force)
            else {
                return false;
            };
            self.applied_placement = Some(applied);
            let (x, y, width, height) = applied;
            // Position applies with the parent's next commit. Destination
            // applies with the child's next buffer or placement commit.
            self.subsurface.set_position(x, y);
            self.parent_redraw_pending = true;
            self.viewport.set_destination(width, height);
            true
        }

        fn map_child(&mut self) {
            if let Some(placement) = self.placement {
                self.apply_visible_placement(placement, false);
            }
            // An unchanged Preview sends one picture a second, so the newest
            // one is asked for. It is here within a few milliseconds; until
            // then a picture known to be out of date (from before a Hide
            // screen, say) isn't put back.
            let newest_is_coming = self.ring_ready
                && self.wake_on_release.as_ref().is_some_and(|wake| {
                    wake();
                    true
                });
            // When there is no saved frame, the next Present applies the
            // destination with its first buffer.
            if let Some(index) = self.state.slots.last_attached
                && !(self.missed_a_picture && newest_is_coming)
            {
                self.attach_buffer(index);
            }
            self.chrome_hidden(false);
        }

        fn place(&mut self, placement: Placement, force: bool) {
            self.placement = Some(placement);
            match self.mapping.set_rect(placement.rect) {
                SurfaceMappingAction::Unmap => {
                    self.unmap_child();
                    self.chrome_hidden(true);
                }
                SurfaceMappingAction::Map => {
                    self.map_child();
                }
                SurfaceMappingAction::None => {
                    if self.mapping.can_present() {
                        if self.apply_visible_placement(placement, force)
                            && self.state.slots.last_attached.is_some()
                        {
                            self.child.commit();
                        }
                    } else if placement.rect.is_non_empty() {
                        // Store the updated subsurface position while hidden without
                        // committing a positive viewport destination on an unmapped surface.
                        let rect = placement.rect;
                        self.subsurface
                            .set_position(rect.x.round() as i32, rect.y.round() as i32);
                        self.parent_redraw_pending = true;
                    }
                }
            }
        }

        fn attach_buffer(&mut self, index: usize) -> bool {
            let Some(pool) = self.pool.as_ref() else {
                return false;
            };
            let Some(buffer) = pool.buffers.get(index) else {
                return false;
            };
            let info = &pool.info;
            if self.state.slots.in_flight[index] == 0 {
                self.child.attach(Some(buffer), 0, 0);
            } else {
                // A quick remap can overtake the old buffer's release. Use
                // another proxy for these same pinned pixels so each use
                // has its own release event.
                let remap = pool.create_buffer(&self.queue.handle(), index);
                self.child.attach(Some(&remap), 0, 0);
                self.state.slots.remap_buffers.push(remap);
            }
            self.state.slots.in_flight[index] += 1;
            if let Some(previous) = self.state.slots.last_attached.replace(index) {
                self.state.slots.unpin_if_unused(previous);
            }
            self.child
                .damage_buffer(0, 0, info.width as i32, info.height as i32);
            self.child.commit();
            true
        }

        pub(super) fn run(mut self, inbox: Receiver<Command>, bell: &Doorbell) {
            loop {
                bell.drain();
                let mut quit = false;
                loop {
                    let command = match inbox.try_recv() {
                        Ok(command) => command,
                        Err(TryRecvError::Empty) => break,
                        // Every client is gone: nobody can send a Quit.
                        Err(TryRecvError::Disconnected) => {
                            quit = true;
                            break;
                        }
                    };
                    match command {
                        Command::Ring(ring) => {
                            if let Err(error) = self.set_ring(ring) {
                                eprintln!("[preview] wayland presenter: {error}");
                            }
                        }
                        Command::RestRing => self.clear_ring(true),
                        Command::Place { placement, force } => self.place(placement, force),
                        Command::Hidden(hidden) => match self.mapping.set_hidden(hidden) {
                            SurfaceMappingAction::Unmap => {
                                self.unmap_child();
                                self.chrome_hidden(true);
                            }
                            SurfaceMappingAction::Map => {
                                self.map_child();
                            }
                            SurfaceMappingAction::None => {
                                if hidden {
                                    self.chrome_hidden(true);
                                }
                            }
                        },
                        Command::Chrome(scene) => self.set_chrome(scene),
                        Command::Occlusion(tx) => self.occlusion.listen(tx),
                        Command::ParentRedraw(tx) => self.parent_redraw = Some(tx),
                        Command::WakeOnRelease(wake) => self.wake_on_release = Some(wake),
                        Command::Present {
                            slot,
                            frame_id,
                            reply,
                        } => {
                            let started_at = Instant::now();
                            if !self.ring_ready {
                                let _ = reply.send(report(
                                    frame_id,
                                    started_at,
                                    None,
                                    true,
                                    false,
                                    Some("no ring is mapped for the subsurface".to_string()),
                                ));
                                continue;
                            }
                            if !self.mapping.can_present() {
                                self.missed_a_picture = true;
                                let _ = reply.send(report(
                                    frame_id,
                                    started_at,
                                    Some(Instant::now()),
                                    true,
                                    false,
                                    None,
                                ));
                                continue;
                            }
                            let index = slot as usize;
                            if index >= self.state.slots.in_flight.len() {
                                let _ = reply.send(report(
                                    frame_id,
                                    started_at,
                                    None,
                                    true,
                                    false,
                                    Some(format!("slot {slot} is outside the ring")),
                                ));
                                continue;
                            }
                            if (self.state.slots.last_attached == Some(index)
                                && self.state.slots.in_flight[index] != 0)
                                || !self.state.slots.try_pin(index)
                            {
                                let _ = reply.send(report(
                                    frame_id,
                                    started_at,
                                    Some(Instant::now()),
                                    true,
                                    false,
                                    None,
                                ));
                                continue;
                            }
                            // The ring slot is now pinned in `AT_PINNED_SLOTS`:
                            // the report lets the reader's lease go while the
                            // slot stays protected until it has been released
                            // and replaced.
                            if let Some(placement) = self.placement {
                                self.apply_visible_placement(placement, false);
                            }
                            if !self.attach_buffer(index) {
                                self.state.slots.unpin_if_unused(index);
                                let _ = reply.send(report(
                                    frame_id,
                                    started_at,
                                    None,
                                    true,
                                    false,
                                    Some(format!("buffer {index} is missing")),
                                ));
                                continue;
                            }
                            self.missed_a_picture = false;
                            let committed_at = Instant::now();
                            let flushed = self.queue.flush();
                            let _ = reply.send(match flushed {
                                Ok(_) => report(
                                    frame_id,
                                    started_at,
                                    Some(committed_at),
                                    true,
                                    true,
                                    None,
                                ),
                                Err(error) => report(
                                    frame_id,
                                    started_at,
                                    None,
                                    true,
                                    false,
                                    Some(format!("flush: {error}")),
                                ),
                            });
                        }
                        Command::Quit => quit = true,
                    }
                }
                if quit {
                    break;
                }
                // Probe the mapped picture even if the scene is static or
                // the reader is resting. An answer can wake the feed itself.
                if self.mapping.can_present()
                    && self.state.slots.last_attached.is_some()
                    && let Some(seq) = self.occlusion.probe(Instant::now())
                {
                    self.child.frame(&self.queue.handle(), Probe(seq));
                    self.child.commit();
                }
                // A chrome that waited for a buffer goes up once one is back.
                self.flush_chrome();
                if let Err(error) = self.dispatch_for(bell, IDLE_POLL) {
                    eprintln!("[preview] wayland presenter: {error}; the subsurface stops");
                    break;
                }
                // IDLE_POLL (250 ms) bounds how late a silence is judged.
                self.watch_occlusion();
                if self.mapping.can_present()
                    && std::mem::take(&mut self.state.replay_latest)
                    && let Some(wake) = &self.wake_on_release
                {
                    wake();
                }
            }
            self.close();
        }

        // --- the Scene editor's chrome, in a subsurface above the video ---

        /// Builds the chrome's subsurface: above the video's, no input.
        fn chrome_layer(&mut self) -> &mut ChromeLayer {
            if self.chrome.is_none() {
                let qh = self.queue.handle();
                let surface = self.compositor.create_surface(&qh, ());
                let region = self.compositor.create_region(&qh, ());
                surface.set_input_region(Some(&region));
                region.destroy();
                let subsurface = self
                    .subcompositor
                    .get_subsurface(&surface, &self.parent, &qh, ());
                subsurface.set_desync();
                // Applied with the parent's next commit, like the video's
                // position.
                subsurface.place_above(&self.child);
                let viewport = self.viewporter.get_viewport(&surface, &qh, ());
                self.chrome = Some(ChromeLayer {
                    surface,
                    subsurface,
                    viewport,
                    pool: None,
                    pending: None,
                    shown: None,
                    attached: None,
                });
            }
            self.chrome.as_mut().expect("built above")
        }

        fn set_chrome(&mut self, scene: Option<ChromeScene>) {
            match scene {
                Some(scene) => {
                    self.chrome_layer().pending = Some(scene);
                    self.flush_chrome();
                }
                None => {
                    if let Some(layer) = self.chrome.as_mut() {
                        layer.pending = None;
                        layer.shown = None;
                        layer.attached = None;
                        layer.surface.attach(None, 0, 0);
                        layer.surface.commit();
                    }
                }
            }
        }

        /// The video hid (its slot is off screen, the Preview floats): the
        /// chrome goes with it, and comes back with it.
        fn chrome_hidden(&mut self, hidden: bool) {
            let Some(layer) = self.chrome.as_mut() else {
                return;
            };
            if hidden {
                if layer.pending.is_none() {
                    layer.pending = layer.shown.take();
                }
                layer.attached = None;
                layer.surface.attach(None, 0, 0);
                layer.viewport.set_destination(-1, -1);
                layer.surface.commit();
            } else {
                if layer.pending.is_none() {
                    layer.pending = layer.shown.take();
                }
                self.flush_chrome();
            }
        }

        /// Draws the pending chrome into a free buffer and shows it, unless
        /// the video is hidden or both buffers are still the compositor's
        /// (the next loop tries again).
        fn flush_chrome(&mut self) {
            if !self.mapping.can_present() {
                return;
            }
            let qh = self.queue.handle();
            let shm = self.shm.clone();
            let released = &mut self.state.chrome_released;
            let Some(layer) = self.chrome.as_mut() else {
                return;
            };
            let Some(scene) = layer.pending.take() else {
                return;
            };
            let bitmap = crate::chrome::rasterize(&scene);
            let fits = layer
                .pool
                .as_ref()
                .is_some_and(|pool| pool.width == bitmap.width && pool.height == bitmap.height);
            if !fits {
                // A new size: new buffers (the old ones go once released by
                // the server with their pool).
                layer.surface.attach(None, 0, 0);
                layer.attached = None;
                layer.pool = None;
                let bytes = bitmap.pixels.len();
                let total = bytes * CHROME_BUFFERS;
                let Ok(pool_len) = i32::try_from(total) else {
                    eprintln!("[preview] wayland chrome: {total} bytes is too large");
                    return;
                };
                let fd = match own_memory(total) {
                    Ok(fd) => fd,
                    Err(error) => {
                        eprintln!("[preview] wayland chrome: {error}");
                        return;
                    }
                };
                let memory = match Mapped::map(fd.as_fd(), total, true) {
                    Ok(memory) => memory,
                    Err(error) => {
                        eprintln!("[preview] wayland chrome: mapping its buffers: {error}");
                        return;
                    }
                };
                let pool = shm.create_pool(fd.as_fd(), pool_len, &qh, ());
                let buffers = (0..CHROME_BUFFERS)
                    .map(|index| {
                        pool.create_buffer(
                            (index * bytes) as i32,
                            bitmap.width as i32,
                            bitmap.height as i32,
                            (bitmap.width * 4) as i32,
                            wl_shm::Format::Argb8888,
                            &qh,
                            ChromeBuffer(index),
                        )
                    })
                    .collect();
                *released = vec![true; CHROME_BUFFERS];
                layer.pool = Some(ChromePool {
                    width: bitmap.width,
                    height: bitmap.height,
                    memory,
                    _fd: fd,
                    pool,
                    buffers,
                });
            }
            let free = (0..CHROME_BUFFERS)
                .filter(|index| released.get(*index).copied() == Some(true))
                .find(|index| Some(*index) != layer.attached)
                .or_else(|| {
                    (0..CHROME_BUFFERS).find(|index| released.get(*index).copied() == Some(true))
                });
            let Some(index) = free else {
                layer.pending = Some(scene);
                return;
            };
            let Some(pool) = layer.pool.as_mut() else {
                return;
            };
            let bytes = pool.bytes();
            let Some(target) = pool.memory.slice_mut(index * bytes, bytes) else {
                return;
            };
            target.copy_from_slice(&bitmap.pixels);
            let rect = scene.rect;
            layer
                .subsurface
                .set_position(rect.x.round() as i32, rect.y.round() as i32);
            self.parent_redraw_pending = true;
            layer.viewport.set_destination(
                rect.width.round().max(1.0) as i32,
                rect.height.round().max(1.0) as i32,
            );
            if let Some(slot) = released.get_mut(index) {
                *slot = false;
            }
            layer.surface.attach(Some(&pool.buffers[index]), 0, 0);
            layer
                .surface
                .damage_buffer(0, 0, bitmap.width as i32, bitmap.height as i32);
            layer.surface.commit();
            layer.attached = Some(index);
            layer.shown = Some(scene);
        }

        /// Takes the subsurface down: the end of `run`, or a child whose
        /// caller stopped waiting for it (`Presenter::attach`).
        pub(super) fn close(mut self) {
            if let Some(mut layer) = self.chrome.take() {
                layer.pool = None;
                layer.surface.attach(None, 0, 0);
                layer.surface.commit();
                layer.viewport.destroy();
                layer.subsurface.destroy();
                layer.surface.destroy();
            }
            self.state.slots.clear_remap_buffers();
            for (_, slots) in self.state.retired.values_mut() {
                slots.clear_remap_buffers();
            }
            self.pool = None;
            self.child.attach(None, 0, 0);
            self.child.commit();
            self.viewport.destroy();
            self.subsurface.destroy();
            self.child.destroy();
            let _ = self.queue.flush();
        }
    }

    #[test]
    fn delayed_releases_leave_two_slots_free_and_replay_only_the_newest_frame() {
        use videorc_preview_ring::{RingReader, RingWriter};

        let mut writer = RingWriter::create(1, 2, 2, 4).unwrap();
        let reader = RingReader::open(writer.handle()).unwrap();
        let mut slots = DisplaySlots {
            in_flight: vec![0; 4],
            pins: Some(RingSlotPins::map(reader.fd(), 4).unwrap()),
            ..DisplaySlots::default()
        };
        let publish = |writer: &mut RingWriter, sequence| {
            writer
                .begin()
                .expect("a writable slot")
                .publish(sequence, 0)
        };
        let mut attached = Vec::new();
        for sequence in 1..=2 {
            publish(&mut writer, sequence);
            let leased = reader.lease_latest().unwrap();
            let index = leased.slot() as usize;
            assert!(slots.try_pin(index));
            slots.in_flight[index] += 1;
            slots.last_attached = Some(index);
            attached.push(index);
        }
        for sequence in 3..=8 {
            publish(&mut writer, sequence);
            let leased = reader.lease_latest().unwrap();
            assert!(!slots.try_pin(leased.slot() as usize));
            assert_eq!(writer.pinned_slots().count_ones(), 2);
        }

        assert!(slots.release_slot(attached[0]), "release requests a replay");
        let newest = reader.lease_latest().unwrap();
        assert_eq!(newest.source_sequence, 8);
        let index = newest.slot() as usize;
        assert!(slots.try_pin(index));
        slots.in_flight[index] += 1;
        slots.last_attached = Some(index);
        assert_eq!(writer.pinned_slots().count_ones(), 2);
        assert!(
            !slots.release_slot(attached[1]),
            "the replay cleared the request"
        );
    }

    #[test]
    fn rest_keeps_the_picture_but_a_ring_clear_retires_only_in_flight_pins() {
        use videorc_preview_ring::{RingReader, RingWriter};

        let writer = RingWriter::create(78, 2, 2, 4).unwrap();
        let reader = RingReader::open(writer.handle()).unwrap();
        let pins = RingSlotPins::map(reader.fd(), 4).unwrap();
        pins.pin(0);
        pins.pin(1);
        let mut slots = DisplaySlots {
            in_flight: vec![2, 1, 0, 0],
            last_attached: Some(1),
            pins: Some(pins),
            ..DisplaySlots::default()
        };

        assert!(slots.take_for_retirement(true).is_none());
        slots.release_slot(1);
        assert_eq!(slots.last_attached, Some(1));
        assert_eq!(writer.pinned_slots(), 0b11);

        let mut retired = slots.take_for_retirement(false).unwrap();
        assert_eq!(
            slots.last_attached, None,
            "reveal cannot remap the old frame"
        );
        assert_eq!(retired.last_attached, None);
        assert!(retired.has_in_flight());
        assert_eq!(writer.pinned_slots(), 0b01);
        retired.release_slot(0);
        assert_eq!(writer.pinned_slots(), 0b01);
        retired.release_slot(0);
        assert!(!retired.has_in_flight());
        assert_eq!(writer.pinned_slots(), 0);
    }

    #[test]
    fn the_remap_slot_stays_pinned_until_it_is_replaced_and_all_uses_release() {
        use videorc_preview_ring::{RingReader, RingWriter};

        let writer = RingWriter::create(1, 2, 2, 4).unwrap();
        let reader = RingReader::open(writer.handle()).unwrap();
        let pins = RingSlotPins::map(reader.fd(), 4).unwrap();
        pins.pin(0);
        let mut state = DisplaySlots {
            in_flight: vec![1, 0, 0, 0],
            last_attached: Some(0),
            pins: Some(pins),
            ..DisplaySlots::default()
        };

        state.release_slot(0);
        assert_eq!(writer.pinned_slots(), 1, "hide keeps the last picture");

        state.in_flight[0] = 2;
        state.release_slot(0);
        state.last_attached = Some(1);
        state.unpin_if_unused(0);
        assert_eq!(writer.pinned_slots(), 1, "a remap still uses this slot");

        state.release_slot(0);
        assert_eq!(writer.pinned_slots(), 0);
    }
}

mod x11 {
    //! The X11 child-window half (XWayland on ogre).

    use std::os::fd::{AsFd, AsRawFd};
    use std::sync::mpsc::{Receiver, TryRecvError};
    use std::time::{Duration, Instant};

    use videorc_preview_ring::RingSlotPins;
    use x11rb::connection::Connection;
    use x11rb::protocol::Event;
    use x11rb::protocol::render::{self, ConnectionExt as _};
    use x11rb::protocol::shape::{self, ConnectionExt as _};
    use x11rb::protocol::shm::ConnectionExt as _;
    use x11rb::protocol::xproto::{self, ConnectionExt as _};
    use x11rb::rust_connection::RustConnection;

    use super::{
        ChildSurfaceMapping, Command, Doorbell, IDLE_POLL, NativeHandles, Placement, RELEASE_WAIT,
        ReleaseWake, RingMapping, SETUP_WAIT, SurfaceMappingAction, poll_readable, report,
        shutdown_socket,
    };

    /// Zero-copy MIT-SHM segment attached directly to the shared-memory ring's
    /// memfd; slots are pinned via [`RingSlotPins`] until `ShmCompletion`.
    struct Segment {
        info: videorc_preview_ring::RingInfo,
        pins: RingSlotPins,
        segment: u32,
        pixmap: u32,
        picture: u32,
        /// The pixmap holds a picture: before the first put its content is
        /// undefined, and nothing is painted from it.
        painted: bool,
    }

    pub(super) struct Child {
        conn: RustConnection,
        parent: u32,
        child: u32,
        gc: u32,
        depth: u8,
        format: u32,
        window_picture: u32,
        segment: Option<Segment>,
        placement: Option<Placement>,
        /// The child's size in device pixels.
        child_size: (u32, u32),
        mapping: ChildSurfaceMapping,
        /// Per own frame: the sequence number of the put the server may
        /// still be reading it for. Cleared by its `ShmCompletion` or by the
        /// X error that refused the put; only a clear frame is written.
        busy: Vec<Option<u64>>,
        /// Asks the reader for the newest picture again. A frame that came
        /// while the child couldn't show it was dropped, and with an
        /// unchanged Preview held the next one may be a second away.
        ask_again: Option<ReleaseWake>,
        /// A picture came while the child couldn't show it, so the one in the
        /// pixmap is out of date.
        missed_a_picture: bool,
    }

    impl Child {
        pub(super) fn build(handles: NativeHandles) -> Result<Self, String> {
            Self::build_on(None, handles)
        }

        /// [`Self::build`] on a named display (`None`: `DISPLAY`'s).
        fn build_on(display: Option<&str>, handles: NativeHandles) -> Result<Self, String> {
            let (conn, _screen) =
                x11rb::connect(display).map_err(|error| format!("the X connection: {error}"))?;
            let version = conn
                .shm_query_version()
                .map_err(|error| format!("MIT-SHM: {error}"))?
                .reply()
                .map_err(|error| format!("MIT-SHM: {error}"))?;
            if version.major_version < 1
                || (version.major_version == 1 && version.minor_version < 2)
            {
                return Err(format!(
                    "MIT-SHM {}.{} has no fd passing (1.2 is needed)",
                    version.major_version, version.minor_version
                ));
            }
            conn.render_query_version(0, 11)
                .map_err(|error| format!("XRender: {error}"))?
                .reply()
                .map_err(|error| format!("XRender: {error}"))?;
            conn.shape_query_version()
                .map_err(|error| format!("Shape: {error}"))?
                .reply()
                .map_err(|error| format!("Shape: {error}"))?;
            let parent = handles.x11_window;
            let geometry = conn
                .get_geometry(parent)
                .map_err(|error| format!("the parent's geometry: {error}"))?
                .reply()
                .map_err(|error| format!("the parent's geometry: {error}"))?;
            let attributes = conn
                .get_window_attributes(parent)
                .map_err(|error| format!("the parent's attributes: {error}"))?
                .reply()
                .map_err(|error| format!("the parent's attributes: {error}"))?;
            let formats = conn
                .render_query_pict_formats()
                .map_err(|error| format!("XRender formats: {error}"))?
                .reply()
                .map_err(|error| format!("XRender formats: {error}"))?;
            let format = formats
                .screens
                .iter()
                .flat_map(|screen| screen.depths.iter())
                .flat_map(|depth| depth.visuals.iter())
                .find(|info| info.visual == attributes.visual)
                .map(|info| info.format)
                .ok_or_else(|| "XRender has no format for the parent's visual".to_string())?;
            let child = conn.generate_id().map_err(|error| format!("{error}"))?;
            conn.create_window(
                x11rb::COPY_DEPTH_FROM_PARENT,
                child,
                parent,
                0,
                0,
                1,
                1,
                0,
                xproto::WindowClass::INPUT_OUTPUT,
                x11rb::COPY_FROM_PARENT,
                // Expose: the server paints the background wherever the child
                // comes into view (a restore, an uncover, a larger size), and
                // an unchanged Preview sends no frame to cover it (plan 280).
                &xproto::CreateWindowAux::new()
                    .background_pixel(0)
                    .event_mask(xproto::EventMask::EXPOSURE),
            )
            .map_err(|error| format!("create_window: {error}"))?;
            // Input goes through to the host: an empty input shape.
            conn.shape_rectangles(
                shape::SO::SET,
                shape::SK::INPUT,
                xproto::ClipOrdering::UNSORTED,
                child,
                0,
                0,
                &[],
            )
            .map_err(|error| format!("shape: {error}"))?;
            let gc = conn.generate_id().map_err(|error| format!("{error}"))?;
            conn.create_gc(gc, child, &xproto::CreateGCAux::new().graphics_exposures(0))
                .map_err(|error| format!("create_gc: {error}"))?;
            let window_picture = conn.generate_id().map_err(|error| format!("{error}"))?;
            conn.render_create_picture(
                window_picture,
                child,
                format,
                &render::CreatePictureAux::new(),
            )
            .map_err(|error| format!("create_picture: {error}"))?;
            conn.flush().map_err(|error| format!("flush: {error}"))?;
            Ok(Self {
                conn,
                parent,
                child,
                gc,
                depth: geometry.depth,
                format,
                window_picture,
                segment: None,
                placement: None,
                child_size: (1, 1),
                mapping: ChildSurfaceMapping::default(),
                busy: Vec::new(),
                ask_again: None,
                missed_a_picture: false,
            })
        }

        /// A duplicate of the connection's socket for the presenter's drop
        /// (see `Presenter::drop`).
        pub(super) fn cancel_handle(&self) -> std::io::Result<std::os::fd::OwnedFd> {
            self.conn.stream().as_fd().try_clone_to_owned()
        }

        /// One setup request, sent and checked within `SETUP_WAIT`. x11rb's
        /// send can block on a full socket and its `check` waits with no
        /// deadline, so both run on a helper thread; past the wait the socket
        /// is shut down, which ends either with an error (the helper is
        /// joined before this returns) and the connection with it, so the
        /// child stops at its next poll.
        fn request_within(
            conn: &RustConnection,
            what: &str,
            request: impl FnOnce(&RustConnection) -> Result<(), String> + Send,
        ) -> Result<(), String> {
            std::thread::scope(|scope| {
                let (verdict_tx, verdict) = std::sync::mpsc::channel();
                scope.spawn(move || {
                    let _ = verdict_tx.send(request(conn));
                });
                match verdict.recv_timeout(SETUP_WAIT) {
                    Ok(Ok(())) => Ok(()),
                    Ok(Err(error)) => Err(format!("{what}: {error}")),
                    Err(_) => {
                        shutdown_socket(conn.stream().as_raw_fd());
                        Err(format!(
                            "{what}: the X server did not answer within {SETUP_WAIT:?}; its connection is shut down"
                        ))
                    }
                }
            })
        }

        fn drain_events(&mut self) -> Result<(), String> {
            while let Some(event) = self
                .conn
                .poll_for_event()
                .map_err(|error| format!("events: {error}"))?
            {
                match event {
                    Event::ShmCompletion(done) => {
                        // Which ring slot the server has finished reading:
                        // the put's offset in the ring's shared segment.
                        if let Some(segment) = self.segment.as_ref()
                            && done.shmseg == segment.segment
                            && u64::from(done.offset) >= segment.info.slot_offset
                            && segment.info.slot_bytes > 0
                        {
                            let slot = ((u64::from(done.offset) - segment.info.slot_offset)
                                / segment.info.slot_bytes)
                                as usize;
                            if let Some(busy) = self.busy.get_mut(slot) {
                                *busy = None;
                                segment.pins.unpin(slot as u32);
                            }
                        }
                    }
                    Event::Error(error) => {
                        // A refused put reads nothing: its slot is free.
                        for (slot, busy) in self.busy.iter_mut().enumerate() {
                            if busy.is_some_and(|sequence| sequence as u16 == error.sequence) {
                                *busy = None;
                                if let Some(segment) = self.segment.as_ref() {
                                    segment.pins.unpin(slot as u32);
                                }
                            }
                        }
                        eprintln!(
                            "[preview] x11 presenter: X error {:?} (request {}.{})",
                            error.error_kind, error.major_opcode, error.minor_opcode
                        );
                    }
                    // The last of a run of exposed parts: paint them all once.
                    Event::Expose(exposed)
                        if exposed.window == self.child && exposed.count == 0 =>
                    {
                        self.repaint()?;
                    }
                    _ => {}
                }
            }
            Ok(())
        }

        fn wait_for(&mut self, bell: &Doorbell, timeout: Duration) -> Result<(), String> {
            self.conn
                .flush()
                .map_err(|error| format!("flush: {error}"))?;
            poll_readable(
                &[self.conn.stream().as_raw_fd(), bell.read.as_raw_fd()],
                timeout,
            );
            self.drain_events()
        }

        fn set_ring(&mut self, ring: Option<RingMapping>) -> Result<(), String> {
            if let Some(old) = self.segment.take() {
                let _ = self.conn.render_free_picture(old.picture);
                let _ = self.conn.free_pixmap(old.pixmap);
                let _ = self.conn.shm_detach(old.segment);
            }
            self.busy.clear();
            let Some(ring) = ring else {
                let _ = self.conn.flush();
                return Ok(());
            };
            let info = ring.info;
            let pins = RingSlotPins::map(ring.fd.as_fd(), info.slot_count)
                .map_err(|error| format!("mapping the ring's pin header: {error}"))?;
            let shm_fd = ring
                .fd
                .try_clone()
                .map_err(|error| format!("cloning the ring fd for MIT-SHM: {error}"))?;
            let segment = self
                .conn
                .generate_id()
                .map_err(|error| format!("{error}"))?;
            Self::request_within(
                &self.conn,
                "shm_attach_fd (MIT-SHM 1.2 fd passing)",
                move |conn| {
                    conn.shm_attach_fd(segment, shm_fd, true)
                        .map_err(|error| format!("sending: {error}"))?
                        .check()
                        .map_err(|error| error.to_string())
                },
            )?;
            let pixmap = self
                .conn
                .generate_id()
                .map_err(|error| format!("{error}"))?;
            self.conn
                .create_pixmap(
                    self.depth,
                    pixmap,
                    self.parent,
                    info.width as u16,
                    info.height as u16,
                )
                .map_err(|error| format!("create_pixmap: {error}"))?;
            let picture = self
                .conn
                .generate_id()
                .map_err(|error| format!("{error}"))?;
            self.conn
                .render_create_picture(
                    picture,
                    pixmap,
                    self.format,
                    &render::CreatePictureAux::new(),
                )
                .map_err(|error| format!("create_picture: {error}"))?;
            self.conn
                .render_set_picture_filter(picture, b"bilinear", &[])
                .map_err(|error| format!("set_picture_filter: {error}"))?;
            self.busy = vec![None; info.slot_count as usize];
            self.segment = Some(Segment {
                info,
                pins,
                segment,
                pixmap,
                picture,
                painted: false,
            });
            self.apply_transform()?;
            self.conn
                .flush()
                .map_err(|error| format!("flush: {error}"))?;
            Ok(())
        }

        /// The pixmap's picture scaled onto the child: the transform maps
        /// child pixels to frame pixels, in 16.16 fixed point.
        fn apply_transform(&self) -> Result<(), String> {
            let Some(segment) = self.segment.as_ref() else {
                return Ok(());
            };
            let info = &segment.info;
            let fixed = |value: f64| (value * 65536.0).round() as i32;
            let sx = f64::from(info.width) / f64::from(self.child_size.0.max(1));
            let sy = f64::from(info.height) / f64::from(self.child_size.1.max(1));
            self.conn
                .render_set_picture_transform(
                    segment.picture,
                    render::Transform {
                        matrix11: fixed(sx),
                        matrix12: 0,
                        matrix13: 0,
                        matrix21: 0,
                        matrix22: fixed(sy),
                        matrix23: 0,
                        matrix31: 0,
                        matrix32: 0,
                        matrix33: fixed(1.0),
                    },
                )
                .map_err(|error| format!("set_picture_transform: {error}"))?;
            Ok(())
        }

        fn place(&mut self, placement: Placement) -> Result<(), String> {
            self.placement = Some(placement);
            let action = self.mapping.set_rect(placement.rect);
            if !placement.rect.is_non_empty() {
                if action == SurfaceMappingAction::Unmap {
                    self.conn
                        .unmap_window(self.child)
                        .map_err(|error| format!("unmap_window: {error}"))?;
                    self.conn
                        .flush()
                        .map_err(|error| format!("flush: {error}"))?;
                }
                return Ok(());
            }
            let scale = placement.scale.max(1.0);
            let rect = placement.rect;
            let (x, y) = (
                (rect.x * scale).round() as i32,
                (rect.y * scale).round() as i32,
            );
            let (w, h) = (
                (rect.width * scale).round().max(1.0) as u32,
                (rect.height * scale).round().max(1.0) as u32,
            );
            self.conn
                .configure_window(
                    self.child,
                    &xproto::ConfigureWindowAux::new()
                        .x(x)
                        .y(y)
                        .width(w)
                        .height(h),
                )
                .map_err(|error| format!("configure_window: {error}"))?;
            self.child_size = (w, h);
            self.apply_transform()?;
            if action == SurfaceMappingAction::Map {
                self.map()?;
            }
            // A new size drew nothing yet, and the last picture still fits it.
            self.repaint()
        }

        /// Shows the child: with the picture it has, and asking for the newest.
        fn map(&self) -> Result<(), String> {
            self.conn
                .map_window(self.child)
                .map_err(|error| format!("map_window: {error}"))?;
            if let Some(ask_again) = &self.ask_again {
                ask_again();
            }
            Ok(())
        }

        /// Paints the picture the pixmap holds, when there is one, the child is
        /// up and no newer one was missed: that one was asked for when the
        /// child came into view, and an old picture (from before a Hide
        /// screen, say) isn't put back meanwhile.
        fn repaint(&self) -> Result<(), String> {
            let newest_is_coming = self.missed_a_picture && self.ask_again.is_some();
            if self.mapping.can_present()
                && !newest_is_coming
                && self.segment.as_ref().is_some_and(|segment| segment.painted)
            {
                self.composite()?;
            }
            self.conn.flush().map_err(|error| format!("flush: {error}"))
        }

        /// Waits for `slot` to be free on the X server (normally already free
        /// because `RingWriter` skips display-pinned slots) and pins it
        /// directly in the ring before the reader's lease drops (zero copy).
        fn pin_slot(&mut self, slot: u32, bell: &Doorbell) -> Result<usize, String> {
            let slot_count = self
                .segment
                .as_ref()
                .ok_or("no ring is attached for the child window")?
                .info
                .slot_count;
            if slot >= slot_count {
                return Err(format!("slot {slot} is outside the ring"));
            }
            let index = slot as usize;
            if self.busy.get(index).copied().flatten().is_some() {
                let deadline = Instant::now() + RELEASE_WAIT;
                while self.busy.get(index).copied().flatten().is_some() && Instant::now() < deadline
                {
                    // A rung bell would wake the poll at once and spin; the
                    // commands it announces wait in the inbox for `run`.
                    bell.drain();
                    self.wait_for(bell, Duration::from_millis(5))?;
                }
            }
            if self.busy.get(index).copied().flatten().is_some() {
                return Err(format!(
                    "the X server is still reading slot {slot} of the child window after {RELEASE_WAIT:?}"
                ));
            }
            if let Some(segment) = self.segment.as_ref() {
                segment.pins.pin(slot);
            }
            Ok(index)
        }

        /// Puts ring `slot` directly into the pixmap; the put's sequence number.
        fn put(&self, slot: u32) -> Result<u64, String> {
            let segment = self
                .segment
                .as_ref()
                .ok_or("no ring is attached for the child window")?;
            let info = segment.info;
            let offset = u32::try_from(info.slot_start(slot))
                .map_err(|_| format!("slot {slot} is past MIT-SHM's 32-bit offsets"))?;
            let cookie = self
                .conn
                .shm_put_image(
                    segment.pixmap,
                    self.gc,
                    info.width as u16,
                    info.height as u16,
                    0,
                    0,
                    info.width as u16,
                    info.height as u16,
                    0,
                    0,
                    self.depth,
                    xproto::ImageFormat::Z_PIXMAP.into(),
                    true,
                    segment.segment,
                    offset,
                )
                .map_err(|error| format!("shm_put_image: {error}"))?;
            // Dropping the cookie sends a refusal to the event queue, where
            // `drain_events` frees the slot by this number.
            Ok(cookie.sequence_number())
        }

        fn composite(&self) -> Result<(), String> {
            let Some(segment) = self.segment.as_ref() else {
                return Ok(());
            };
            self.conn
                .render_composite(
                    render::PictOp::SRC,
                    segment.picture,
                    x11rb::NONE,
                    self.window_picture,
                    0,
                    0,
                    0,
                    0,
                    0,
                    0,
                    self.child_size.0 as u16,
                    self.child_size.1 as u16,
                )
                .map_err(|error| format!("composite: {error}"))?;
            Ok(())
        }

        pub(super) fn run(mut self, inbox: Receiver<Command>, bell: &Doorbell) {
            loop {
                bell.drain();
                let mut quit = false;
                loop {
                    let command = match inbox.try_recv() {
                        Ok(command) => command,
                        Err(TryRecvError::Empty) => break,
                        // Every client is gone: nobody can send a Quit.
                        Err(TryRecvError::Disconnected) => {
                            quit = true;
                            break;
                        }
                    };
                    match command {
                        Command::Ring(ring) => {
                            if let Err(error) = self.set_ring(ring) {
                                eprintln!("[preview] x11 presenter: {error}");
                            }
                        }
                        Command::RestRing => {
                            let _ = self.set_ring(None);
                        }
                        Command::Place { placement, .. } => {
                            if let Err(error) = self.place(placement) {
                                eprintln!("[preview] x11 presenter: {error}");
                            }
                        }
                        Command::Hidden(hidden) => match self.mapping.set_hidden(hidden) {
                            SurfaceMappingAction::Unmap => {
                                if let Err(error) = self
                                    .conn
                                    .unmap_window(self.child)
                                    .map(|_| ())
                                    .and_then(|_| self.conn.flush())
                                {
                                    eprintln!("[preview] x11 presenter: {error}");
                                }
                            }
                            SurfaceMappingAction::Map => {
                                if let Err(error) = self.map().and_then(|()| self.repaint()) {
                                    eprintln!("[preview] x11 presenter: {error}");
                                }
                            }
                            SurfaceMappingAction::None => {}
                        },
                        Command::Present {
                            slot,
                            frame_id,
                            reply,
                        } => {
                            let started_at = Instant::now();
                            if self.segment.is_none() {
                                let _ = reply.send(report(
                                    frame_id,
                                    started_at,
                                    None,
                                    true,
                                    false,
                                    Some("no ring is attached for the child window".to_string()),
                                ));
                                continue;
                            }
                            if !self.mapping.can_present() {
                                self.missed_a_picture = true;
                                let _ = reply.send(report(
                                    frame_id,
                                    started_at,
                                    Some(Instant::now()),
                                    true,
                                    false,
                                    None,
                                ));
                                continue;
                            }
                            let shown = self.pin_slot(slot, bell).and_then(|index| {
                                // The ring slot is pinned in `AT_PINNED_SLOTS`:
                                // the report lets the reader's lease go while
                                // the slot stays protected until `ShmCompletion`.
                                let sequence = match self.put(slot) {
                                    Ok(sequence) => sequence,
                                    Err(error) => {
                                        if let Some(segment) = self.segment.as_ref() {
                                            segment.pins.unpin(slot);
                                        }
                                        return Err(error);
                                    }
                                };
                                if let Some(busy) = self.busy.get_mut(index) {
                                    *busy = Some(sequence);
                                }
                                if let Some(segment) = self.segment.as_mut() {
                                    segment.painted = true;
                                }
                                self.missed_a_picture = false;
                                self.composite()?;
                                self.conn.flush().map_err(|error| format!("flush: {error}"))
                            });
                            let _ = reply.send(match shown {
                                Ok(()) => report(
                                    frame_id,
                                    started_at,
                                    Some(Instant::now()),
                                    true,
                                    true,
                                    None,
                                ),
                                Err(error) => {
                                    report(frame_id, started_at, None, true, false, Some(error))
                                }
                            });
                        }
                        // X11: no transparent child for the chrome; the Scene
                        // canvas names its fallback to the schematic.
                        Command::Chrome(_) => {}
                        // No frame callbacks to judge by: never hidden.
                        Command::Occlusion(_) | Command::ParentRedraw(_) => {}
                        Command::WakeOnRelease(ask_again) => self.ask_again = Some(ask_again),
                        Command::Quit => quit = true,
                    }
                }
                if quit {
                    break;
                }
                if let Err(error) = self.wait_for(bell, IDLE_POLL) {
                    eprintln!("[preview] x11 presenter: {error}; the child window stops");
                    break;
                }
            }
            self.close();
        }

        /// Takes the child window down: the end of `run`, or a child whose
        /// caller stopped waiting for it (`Presenter::attach`).
        pub(super) fn close(mut self) {
            let _ = self.set_ring(None);
            let _ = self.conn.render_free_picture(self.window_picture);
            let _ = self.conn.free_gc(self.gc);
            let _ = self.conn.destroy_window(self.child);
            let _ = self.conn.flush();
        }
    }

    #[cfg(test)]
    mod tests {
        //! Against a real X server (Xvfb: no compositor, no backing store),
        //! so what the server paints over is what a bare desktop would show.
        //! Skipped where Xvfb isn't installed.

        use std::io::{BufRead, BufReader};
        use std::process::{Child as Process, Command as Spawn, Stdio};
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::mpsc;

        use videorc_preview_ring::{RingReader, RingWriter};
        use x11rb::wrapper::ConnectionExt as _;

        use super::super::{Backing, PresentReport, PresenterClient};
        use super::*;
        use crate::linux::LayerRect;

        const PICTURE: [u8; 4] = [10, 200, 30, 255]; // BGRA
        const SHOWN: u32 = 0x001e_c80a;
        const NEWER: [u8; 4] = [200, 40, 220, 255];
        const NEWER_SHOWN: u32 = 0x00dc_28c8;

        struct Server(Process, String);

        impl Server {
            fn start() -> Option<Self> {
                let mut process = Spawn::new("Xvfb")
                    .args([
                        "-displayfd",
                        "1",
                        "-screen",
                        "0",
                        "640x480x24",
                        "-nolisten",
                        "tcp",
                    ])
                    .stdout(Stdio::piped())
                    .stderr(Stdio::null())
                    .spawn()
                    .ok()?;
                let mut number = String::new();
                BufReader::new(process.stdout.take()?)
                    .read_line(&mut number)
                    .ok()?;
                let server = Self(process, format!(":{}", number.trim()));
                (!number.trim().is_empty()).then_some(server)
            }
        }

        impl Drop for Server {
            fn drop(&mut self) {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }

        /// A host window with the Preview's child in it, showing one picture
        /// that never changes.
        struct Desk {
            conn: RustConnection,
            root: u32,
            host: u32,
            /// What the ring's reader talks through in the app.
            client: PresenterClient,
            asked: Arc<AtomicUsize>,
            thread: Option<std::thread::JoinHandle<()>>,
            writer: RingWriter,
            reader: RingReader,
            _server: Server,
        }

        impl Desk {
            fn new(generation: u64) -> Option<Self> {
                let server = Server::start()?;
                let (conn, screen) = x11rb::connect(Some(&server.1)).expect("Xvfb answers");
                let root = conn.setup().roots[screen].root;
                let host = conn.generate_id().unwrap();
                conn.create_window(
                    x11rb::COPY_DEPTH_FROM_PARENT,
                    host,
                    root,
                    0,
                    0,
                    600,
                    400,
                    0,
                    xproto::WindowClass::INPUT_OUTPUT,
                    x11rb::COPY_FROM_PARENT,
                    &xproto::CreateWindowAux::new().background_pixel(0x0040_4040),
                )
                .unwrap();
                conn.map_window(host).unwrap();
                conn.sync().unwrap();

                let mut writer = RingWriter::create(generation, 64, 36, 4).expect("ring");
                let mut frame = writer.begin().unwrap();
                frame.pixels_mut().as_chunks_mut::<4>().0.fill(PICTURE);
                frame.publish(1, 0);
                let reader = RingReader::open(writer.handle()).unwrap();
                let ring = RingMapping {
                    fd: reader.fd().try_clone_to_owned().unwrap(),
                    info: *reader.info(),
                };

                let handles = NativeHandles {
                    wayland_display: 0,
                    wayland_surface: 0,
                    x11_window: host,
                };
                let child = Child::build_on(Some(&server.1), handles).expect("the child window");
                let bell = Arc::new(Doorbell::new().unwrap());
                let (commands, inbox) = mpsc::channel();
                let thread_bell = bell.clone();
                let thread = std::thread::spawn(move || child.run(inbox, &thread_bell));
                let asked = Arc::new(AtomicUsize::new(0));
                let count = asked.clone();
                let client = PresenterClient {
                    commands,
                    bell,
                    backing: Backing::X11ChildWindow,
                };
                client.wake_on_release(Arc::new(move || {
                    count.fetch_add(1, Ordering::SeqCst);
                }));
                client.set_ring(Some(ring));
                Some(Self {
                    conn,
                    root,
                    host,
                    client,
                    asked,
                    thread: Some(thread),
                    writer,
                    reader,
                    _server: server,
                })
            }

            fn publish(&mut self, color: [u8; 4]) {
                let mut frame = self.writer.begin().unwrap();
                frame.pixels_mut().as_chunks_mut::<4>().0.fill(color);
                frame.publish(2, 0);
            }

            fn place(&self, width: f64, height: f64) {
                self.client.send(Command::Place {
                    placement: Placement {
                        rect: LayerRect {
                            x: 20.0,
                            y: 20.0,
                            width,
                            height,
                        },
                        scale: 1.0,
                    },
                    force: false,
                });
            }

            fn has_asked(&self, times: usize) {
                let deadline = Instant::now() + Duration::from_secs(3);
                while self.asked.load(Ordering::SeqCst) < times {
                    assert!(Instant::now() < deadline, "asked {times} times");
                    std::thread::sleep(Duration::from_millis(5));
                }
                assert_eq!(self.asked.load(Ordering::SeqCst), times);
            }

            /// The newest picture, as the reader hands it over.
            fn present(&self) -> PresentReport {
                let leased = self.reader.lease_latest().unwrap();
                self.client
                    .present(leased.slot(), leased.frame_id)
                    .recv_timeout(Duration::from_secs(5))
                    .unwrap()
            }

            fn pixel(&self, x: i16, y: i16) -> u32 {
                let image = self
                    .conn
                    .get_image(xproto::ImageFormat::Z_PIXMAP, self.root, x, y, 1, 1, !0)
                    .unwrap()
                    .reply()
                    .unwrap();
                u32::from_le_bytes(image.data[..4].try_into().unwrap()) & 0x00ff_ffff
            }

            /// The picture is at each point soon, with no new frame sent.
            fn shows(&self, points: &[(i16, i16)], when: &str) {
                self.shows_color(SHOWN, points, when);
            }

            fn shows_color(&self, color: u32, points: &[(i16, i16)], when: &str) {
                let deadline = Instant::now() + Duration::from_secs(3);
                loop {
                    let seen: Vec<u32> = points.iter().map(|&(x, y)| self.pixel(x, y)).collect();
                    if seen.iter().all(|&pixel| pixel == color) {
                        return;
                    }
                    assert!(Instant::now() < deadline, "{when}: {seen:06x?}");
                    std::thread::sleep(Duration::from_millis(10));
                }
            }
        }

        impl Drop for Desk {
            fn drop(&mut self) {
                self.client.send(Command::Quit);
                if let Some(thread) = self.thread.take() {
                    let _ = thread.join();
                }
            }
        }

        /// Plan 280: an unchanged Preview sends one picture a second, so what
        /// the server clears has to be painted again without a frame.
        #[test]
        fn a_still_picture_comes_back_without_a_new_frame() {
            let Some(desk) = Desk::new(9_101) else {
                eprintln!("skipping: Xvfb is not installed");
                return;
            };
            desk.place(200.0, 100.0);
            desk.present();
            desk.shows(&[(30, 30), (210, 110)], "the first picture");

            // Larger: the new part too.
            desk.place(500.0, 300.0);
            desk.shows(&[(30, 30), (400, 200), (510, 310)], "after a resize");

            // Minimised and restored, as a window manager does it.
            desk.conn.unmap_window(desk.host).unwrap();
            desk.conn.sync().unwrap();
            assert_ne!(desk.pixel(100, 100), SHOWN);
            desk.conn.map_window(desk.host).unwrap();
            desk.conn.sync().unwrap();
            desk.shows(&[(30, 30), (400, 200)], "after a restore");

            // Another window over it, then gone.
            let cover = desk.conn.generate_id().unwrap();
            desk.conn
                .create_window(
                    x11rb::COPY_DEPTH_FROM_PARENT,
                    cover,
                    desk.root,
                    100,
                    100,
                    200,
                    100,
                    0,
                    xproto::WindowClass::INPUT_OUTPUT,
                    x11rb::COPY_FROM_PARENT,
                    &xproto::CreateWindowAux::new().background_pixel(0x00ff_0000),
                )
                .unwrap();
            desk.conn.map_window(cover).unwrap();
            desk.conn.sync().unwrap();
            assert_eq!(desk.pixel(150, 150), 0x00ff_0000);
            desk.conn.destroy_window(cover).unwrap();
            desk.conn.sync().unwrap();
            desk.shows(&[(150, 150), (290, 190)], "after an uncover");
        }

        /// A picture that came while the child was hidden or had no place was
        /// dropped: coming into view asks for the newest one.
        #[test]
        fn a_child_that_comes_into_view_asks_for_the_newest_picture() {
            let Some(mut desk) = Desk::new(9_102) else {
                eprintln!("skipping: Xvfb is not installed");
                return;
            };
            // Sent before the slot was laid out: nowhere to show it.
            desk.present();
            desk.place(200.0, 100.0);
            desk.has_asked(1);
            desk.present();
            desk.shows(&[(30, 30)], "placed");

            // Hidden and shown with nothing new: the same picture is back
            // without waiting for the answer.
            desk.client.send(Command::Hidden(true));
            desk.client.send(Command::Hidden(false));
            desk.has_asked(2);
            desk.shows(&[(30, 30)], "shown again");

            // The screen was hidden meanwhile: the old picture never comes
            // back, and the answer shows the new one.
            desk.client.send(Command::Hidden(true));
            desk.publish(NEWER);
            desk.present();
            desk.client.send(Command::Hidden(false));
            desk.has_asked(3);
            desk.place(250.0, 100.0);
            for _ in 0..20 {
                assert_ne!(desk.pixel(30, 30), SHOWN, "the old picture came back");
                std::thread::sleep(Duration::from_millis(2));
            }
            desk.present();
            desk.shows_color(NEWER_SHOWN, &[(30, 30), (260, 110)], "the newest picture");
            // A move or a resize is no new view: nothing to ask for.
            desk.place(300.0, 100.0);
            desk.shows_color(NEWER_SHOWN, &[(310, 110)], "resized");
            desk.has_asked(3);
        }
    }
}

#[cfg(test)]
mod occlusion_tests {
    use std::time::{Duration, Instant};

    use super::{OCCLUDED_AFTER, OCCLUSION_PROBE_EVERY, Occlusion};

    fn listening() -> (Occlusion, tokio::sync::watch::Receiver<bool>) {
        let (tx, rx) = tokio::sync::watch::channel(true);
        let mut occlusion = Occlusion::default();
        occlusion.listen(tx);
        (occlusion, rx)
    }

    #[test]
    fn a_probe_goes_out_at_most_every_probe_interval_and_one_at_a_time() {
        let (mut occlusion, rx) = listening();
        assert!(!*rx.borrow(), "listening says the current state");
        let t0 = Instant::now();
        let first = occlusion.probe(t0).expect("the first frame probes");
        assert_eq!(
            occlusion.probe(t0 + Duration::from_millis(40)),
            None,
            "one in flight"
        );
        occlusion.answered(first);
        assert_eq!(
            occlusion.probe(t0 + OCCLUSION_PROBE_EVERY - Duration::from_millis(1)),
            None,
            "not before the interval"
        );
        assert!(occlusion.probe(t0 + OCCLUSION_PROBE_EVERY).is_some());
    }

    #[test]
    fn an_unanswered_probe_hides_the_child_and_its_answer_shows_it() {
        let (mut occlusion, rx) = listening();
        let t0 = Instant::now();
        let first = occlusion.probe(t0).unwrap();
        occlusion.answered(first);
        let t1 = t0 + OCCLUSION_PROBE_EVERY;
        let second = occlusion.probe(t1).unwrap();
        occlusion.check(t1 + OCCLUDED_AFTER - Duration::from_millis(1));
        assert!(!*rx.borrow(), "not yet");
        occlusion.check(t1 + OCCLUDED_AFTER);
        assert!(*rx.borrow(), "the compositor stopped showing it");
        occlusion.answered(second);
        assert!(!*rx.borrow(), "shown again");
    }

    #[test]
    fn silence_means_nothing_before_any_probe_came_back() {
        // A compositor that never answers a subsurface's callbacks must
        // not rest a Preview that is on screen.
        let (mut occlusion, rx) = listening();
        let t0 = Instant::now();
        occlusion.probe(t0).unwrap();
        occlusion.check(t0 + OCCLUDED_AFTER * 10);
        assert!(!*rx.borrow());
    }

    #[test]
    fn an_unmap_forgets_the_probe_in_flight_and_its_late_answer() {
        let (mut occlusion, rx) = listening();
        let t0 = Instant::now();
        let first = occlusion.probe(t0).unwrap();
        occlusion.answered(first);
        let t1 = t0 + OCCLUSION_PROBE_EVERY;
        let second = occlusion.probe(t1).unwrap();
        occlusion.check(t1 + OCCLUDED_AFTER);
        assert!(*rx.borrow());
        // The host hid the child (or its ring changed): no callback comes
        // for an unmapped surface, and the host's hide says why.
        occlusion.reset();
        assert!(!*rx.borrow());
        occlusion.check(t1 + OCCLUDED_AFTER * 4);
        assert!(!*rx.borrow(), "nothing judged until a probe comes back");
        // The stale answer of the forgotten probe confirms nothing.
        occlusion.answered(second);
        let t2 = t1 + OCCLUDED_AFTER * 4;
        occlusion.probe(t2).unwrap();
        occlusion.check(t2 + OCCLUDED_AFTER);
        assert!(!*rx.borrow());
    }
}

#[cfg(test)]
mod placement_tests {
    use super::{Backing, Command, Doorbell, LayerRect, Placement, Presenter, PresenterClient};
    use std::sync::{Arc, mpsc};

    #[test]
    fn present_kick_reapplies_the_wayland_rect_that_normal_placement_deduplicates() {
        let (commands, inbox) = mpsc::channel();
        let mut presenter = Presenter {
            client: PresenterClient {
                commands,
                bell: Arc::new(Doorbell::new().unwrap()),
                backing: Backing::WaylandSubsurface,
            },
            thread: None,
            ended: mpsc::channel().1,
            x11_socket: None,
            placement: None,
            hidden: false,
            stacking: Default::default(),
            chrome: None,
        };
        let initial = Placement {
            rect: LayerRect::new(10.0, 20.0, 100.0, 60.0),
            scale: 1.4,
        };
        assert!(presenter.set_placement(initial));
        let Command::Place { placement, force } = inbox.try_recv().unwrap() else {
            panic!("expected initial placement");
        };
        assert_eq!(placement, initial);
        assert!(!force);
        let applied = placement.wayland_rect_to_apply(None, force);
        assert_eq!(applied, Some((10, 20, 100, 60)));

        let jitter = Placement {
            rect: LayerRect {
                x: 10.1,
                ..initial.rect
            },
            ..initial
        };
        assert!(presenter.set_placement(jitter));
        assert!(matches!(inbox.try_recv(), Err(mpsc::TryRecvError::Empty)));
        assert_eq!(jitter.wayland_rect_to_apply(applied, false), None);

        presenter.reapply_placement();
        let Command::Place { placement, force } = inbox.try_recv().unwrap() else {
            panic!("expected a placement from PresentKick");
        };
        assert_eq!(placement, jitter);
        assert!(force);
        assert_eq!(placement.wayland_rect_to_apply(applied, force), applied);
    }
}

#[cfg(test)]
mod stacking_tests {
    use super::{Backing, Stacking, effective_stacking};

    #[test]
    fn wayland_takes_the_stacking_asked_for_and_x11_stays_above() {
        assert_eq!(Stacking::default(), Stacking::AboveHost);
        assert_eq!(
            effective_stacking(Stacking::BelowHost, Backing::WaylandSubsurface),
            Stacking::BelowHost
        );
        assert_eq!(
            effective_stacking(Stacking::AboveHost, Backing::WaylandSubsurface),
            Stacking::AboveHost
        );
        assert_eq!(
            effective_stacking(Stacking::BelowHost, Backing::X11ChildWindow),
            Stacking::AboveHost
        );
    }
}
