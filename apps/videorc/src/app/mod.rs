//! The app's own modules (lane L4): the command line, the store bridge, the
//! main window's shell, and S2.6a's menu bar, global shortcuts, links,
//! capture state, sleep guard, permissions, Videorc Camera, the saved
//! window frame, Hide from stream, the quit while on air, the menu bar
//! item (plan 265), and the
//! recording posters every page shares (plan 260 L3). The
//! preview's GPUI side (`src/preview/`, L1) and the smoke UI driver
//! (`src/smoke/`, L6) join as their slices land. Phase 3 screens live
//! under [`crate::screens`].

pub(crate) mod a11y_disabled;
pub mod account_menu;
pub mod accounts;
pub mod agent_library;
pub mod ai_keys;
pub mod args;
pub mod backend_events;
pub mod bridge;
pub mod bundled_backgrounds;
pub mod camera;
pub mod capture;
pub mod contrast;
pub mod exit;
pub mod frames;
pub mod hide;
pub mod hotkeys;
pub mod links;
pub mod managed_folders;
pub mod menus;
pub mod permissions;
pub mod posters;
pub mod remote_keys;
pub mod runtime_info;
pub mod shell;
pub mod sidekick_start;
pub mod sleep;
#[cfg(target_os = "macos")]
pub mod speech;
pub mod startup;
pub mod status_item;
pub mod tab_focus;
pub mod thumbnails;
pub mod titlebar;
pub mod undo;
pub mod update_chip;
pub mod update_feed;
pub mod updater;
