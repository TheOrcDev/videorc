// Videorc plan 260 S0.5: our copy of gpui_wgpu's CosmicTextSystem, which
// draws variable fonts at the weight asked for (see the file's head).
#[path = "cosmic_text_system.rs"]
mod cosmic_text_system;
pub(crate) use cosmic_text_system::CosmicTextSystem;
