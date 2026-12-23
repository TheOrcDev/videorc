//! The Linux desktop shell's framework-free policy (plan 260 S2.6c, L5): the
//! `.desktop` entry that registers `videorc://`, plan 257's setup alerts
//! (what this desktop is missing, in Electron's words), global shortcuts
//! through the GlobalShortcuts portal, the sleep guard's Inhibit blocker,
//! tokens in the Secret Service, and hiding Notes on KDE and Hyprland. The IO
//! and D-Bus calls live in `apps/videorc/src/platform/` (S2.1); here they are
//! traits with fakes.

#[cfg(target_os = "linux")]
pub mod capture_exclusion;
#[cfg(target_os = "linux")]
pub mod desktop_entry;
pub mod portal_shortcuts;
#[cfg(target_os = "linux")]
pub mod secret_store;
#[cfg(target_os = "linux")]
pub mod setup;
#[cfg(target_os = "linux")]
pub mod sleep_inhibit;
#[cfg(target_os = "linux")]
pub mod v4l2loopback;
