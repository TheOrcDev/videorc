//! The desktop shell's framework-free policy: the menu model, macOS
//! permissions (TCC) and the relaunch after a grant, grant watching, the
//! single-instance lock, the sleep guard, system access (the macOS privacy
//! panes and the backend's checks), Videorc Camera's activation, the
//! saved window frames and the menu bar item's model. Each
//! GPUI call is in `apps/videorc/src/platform/`. Plan 260 S1.6s (L4), with
//! the global shortcuts (S1.6f).

pub mod accelerator;
pub mod agent_bridge;
pub mod camera_extension;
pub mod capture_protection;
pub mod capture_state;
pub mod deep_link;
pub mod exit_guard;
pub mod global_shortcuts;
pub mod grant_watch;
pub mod linux;
pub mod menu;
pub mod menu_bar_picture;
pub mod permission_restart;
pub mod permissions;
pub mod single_instance;
pub mod sleep_guard;
pub mod status_item;
pub mod system_access;
pub mod window_frames;
pub mod windows_contrast;
pub mod windows_floor;
pub mod windows_toast_identity;
