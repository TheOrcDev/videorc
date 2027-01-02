//! The Videorc app without a UI: the typed backend client, the supervisor, the Studio state machine and every page's view-model, the smoke command server, settings. It never depends on GPUI (a test enforces it).
//!
//! Plan 260: the shell modules (the app log, the crash log, the restart
//! policy, and then the process launch, paths, the supervisor, the typed
//! client and `desktop/`) are L4's, lifted from `videorc-rust`'s app-core;
//! the product areas arrive in S1.6a to S1.6f. Module paths match
//! `videorc-rust`, so the crates that move from there (L1's
//! `videorc-preview`) compile unchanged.

pub mod account;
pub mod accounts;
pub mod adoption;
pub mod ai_keys;
pub mod app_crash_log;
pub mod assets;
pub mod blind_spots;
pub mod buddy;
pub mod bundled;
pub mod cameras;
pub mod captions;
pub mod chat;
pub mod client;
pub mod cloud_scene;
pub mod command_score;
pub mod crash_log;
pub mod desktop;
pub mod editor;
mod encoding;
pub mod first_run;
pub mod format;
pub mod guests;
mod http;
pub mod interruption;
pub mod ledger;
pub mod library;
pub mod livestream;
pub mod log;
pub mod log_tidy;
pub mod nav;
pub mod notes;
pub mod notices;
pub mod paths;
pub mod peer_proof;
pub mod process;
#[cfg(windows)]
mod process_windows;
pub mod resources;
pub mod restart;
pub mod ring_light;
pub mod scenes;
pub mod session_end;
pub mod settings_page;
pub mod shortcuts;
pub mod smoke;
pub mod soundboard;
pub mod stream_manager;
pub mod studio;
pub mod supervisor;
pub mod updater;
pub mod user_error;

pub use client::{BackendClient, BackendEvent, ClientConfig, ConnectionState, EventFilter};
pub use log::{Level, LogFileLimits, Logger, RotatingLogFile};
pub use paths::AppPaths;
pub use process::{
    BackendBootstrap, BackendLaunch, BackendOwnership, BackendProcess, BackendStopReport,
    Credential, Isolation, process_is_alive,
};
pub use studio::{
    SessionEffect, SessionPhase, SessionStartIntent, StartOutcome, StopOrigin, Studio,
    StudioBackend, StudioConfig, StudioSnapshot,
};
pub use supervisor::{
    BackendState, StopOutcome, Supervisor, SupervisorConfig, SupervisorSessionEnd, Tone,
};
pub use videorc_protocol as protocol;
