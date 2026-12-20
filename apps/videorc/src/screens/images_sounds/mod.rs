//! Images ⇧⌘G and Sounds ⇧⌘S (plan 260 Phase 3, L4): Backgrounds, Banners,
//! Takeovers and the soundboard from `videorc_app_core::{assets, soundboard}`,
//! drawn with `videorc-kit`. Words match Electron's assets-tab / sounds-tab.

mod backgrounds;
mod images;
mod import_errors;
mod sounds;

pub use images::ImagesPanel;
pub use sounds::SoundsPanel;
