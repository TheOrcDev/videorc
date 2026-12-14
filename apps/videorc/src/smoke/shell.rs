//! The shell's side of the smoke driver ([`ShellSmoke`]): which window a
//! command names, the look a screenshot forces, and a toast through the
//! app's own toast path (plan 260 S2.5, wired by L6 in Phase 3).

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use gpui::{AnyWindowHandle, App, Entity, WindowAppearance, WindowHandle};
use serde_json::{Value, json};
use videorc_app_core::smoke::security::{UiAppearanceRequest, UiToastRequest, UiWindow};
use videorc_kit::theme::{self, ReduceMotion};
use videorc_kit::{ToastData, ToastKind};

use super::ShellSmoke;
use crate::app::shell::Shell;
use crate::preview::Preview;
use crate::screens::notifications::Hub;
use videorc_app_core::nav::PageId;
use videorc_preview::lifecycle::WindowMode;

/// What is forced now: `None` gives that part back to the system.
#[derive(Clone, Copy, Default)]
struct Forced {
    dark: Option<bool>,
    increase_contrast: Option<bool>,
    reduce_motion: Option<bool>,
}

pub struct ShellWindows {
    pub main: WindowHandle<Shell>,
    pub notices: Entity<Hub>,
    /// The preview, once the main window started it.
    pub preview: Rc<RefCell<Option<Entity<Preview>>>>,
    forced: Cell<Forced>,
}

impl ShellWindows {
    pub fn new(
        main: WindowHandle<Shell>,
        notices: Entity<Hub>,
        preview: Rc<RefCell<Option<Entity<Preview>>>>,
    ) -> Self {
        Self {
            main,
            notices,
            preview,
            forced: Cell::new(Forced::default()),
        }
    }
}

/// `Some(Some(v))` forces `v`, `Some(None)` gives it back, `None` keeps it.
fn apply(current: Option<bool>, request: Option<Option<bool>>) -> Option<bool> {
    match request {
        Some(next) => next,
        None => current,
    }
}

/// `ui-toast`'s types in the kit's words. A loading toast has no GPUI form
/// yet, so it is refused by name rather than shown as something else.
pub(crate) fn toast_kind(kind: &str) -> Result<ToastKind, String> {
    match kind {
        "message" => Ok(ToastKind::Plain),
        "success" => Ok(ToastKind::Success),
        "info" => Ok(ToastKind::Info),
        "warning" => Ok(ToastKind::Warning),
        "error" => Ok(ToastKind::Error),
        "loading" => Err("ui-toast: the GPUI app has no loading toast yet.".to_string()),
        other => Err(format!("ui-toast: unknown toast type {other:?}.")),
    }
}

impl ShellSmoke for ShellWindows {
    fn window(&self, which: UiWindow, cx: &App) -> Option<AnyWindowHandle> {
        match which {
            UiWindow::Main => Some(self.main.into()),
            UiWindow::StreamManager => crate::screens::stream_manager::window::handle(cx),
            UiWindow::Notes => crate::screens::notes::window::handle(cx),
            // The preview's own window while it floats; docked, it draws in
            // the main window. The Captions reader has no window yet.
            UiWindow::Preview => self
                .preview
                .borrow()
                .as_ref()
                .and_then(|preview| preview.read(cx).floating_window()),
            UiWindow::Captions => crate::screens::captions::reader::handle(cx),
        }
    }

    fn appearance(&self, request: UiAppearanceRequest, cx: &mut App) -> Result<Value, String> {
        let before = self.forced.get();
        let forced = Forced {
            dark: apply(before.dark, request.dark),
            increase_contrast: apply(before.increase_contrast, request.increase_contrast),
            reduce_motion: apply(before.reduce_motion, request.reduce_motion),
        };
        self.forced.set(forced);
        if request.dark.is_some()
            || request.increase_contrast.is_some()
            || request.reduce_motion.is_some()
        {
            // Dark/light goes through the same window appearance the Settings
            // theme picker uses; theme::current then follows window.appearance().
            // Increase Contrast given back returns to the OS's value
            // (`app::contrast`, #2990). The app does not read Reduce Motion
            // from the system yet (S2.6), so giving it back means off.
            let appearance = match forced.dark {
                Some(true) => Some(WindowAppearance::Dark),
                Some(false) => Some(WindowAppearance::Light),
                None => None,
            };
            // The window's appearance on macOS; the kit's own override everywhere,
            // which is the only switch on Linux (`AppearanceOverride`), plus
            // Windows' DWM title bar attribute.
            crate::app::contrast::set_forced(forced.increase_contrast, cx);
            cx.set_global(ReduceMotion(forced.reduce_motion.unwrap_or(false)));
            if request.dark.is_some() {
                crate::platform::apply_window_appearance(appearance, cx);
            }
        }
        let window_theme = self
            .main
            .update(cx, |_, window, cx| {
                let effective = cx
                    .try_global::<videorc_kit::theme::AppearanceOverride>()
                    .and_then(|override_| override_.0)
                    .unwrap_or_else(|| window.appearance());
                match effective {
                    WindowAppearance::Light | WindowAppearance::VibrantLight => "light",
                    WindowAppearance::Dark | WindowAppearance::VibrantDark => "dark",
                }
            })
            .ok();
        Ok(json!({
            "theme": forced.dark.map(|dark| if dark { "dark" } else { "light" }),
            "windowTheme": window_theme,
            "increaseContrast": forced.increase_contrast,
            "reduceMotion": forced.reduce_motion,
        }))
    }

    fn toast(&self, request: &UiToastRequest, cx: &mut App) -> Result<Value, String> {
        let mut toast = ToastData::new(toast_kind(&request.kind)?, request.title.clone());
        if let Some(description) = &request.description {
            toast.description = Some(description.clone().into());
        }
        if let Some(ms) = request.duration_ms {
            toast.timeout = Some(Some(Duration::from_millis(ms)));
        }
        let id = request.id.clone();
        self.notices
            .update(cx, |hub, cx| hub.press_toast(id.clone(), toast, cx));
        Ok(json!({ "shown": true, "id": id }))
    }

    fn window_theme_tokens(&self, cx: &mut App) -> Result<Value, String> {
        self.main
            .update(cx, |_, window, cx| {
                let appearance = theme::current(window, cx);
                let t = appearance.theme();
                // `#rrggbb`: the alpha of a text token is always 1.
                let hex = |color: u32| format!("#{:06x}", color >> 8);
                json!({
                    "theme": if appearance.dark { "dark" } else { "light" },
                    "increaseContrast": appearance.increase_contrast,
                    "background": hex(t.background),
                    "foreground": hex(t.foreground),
                    "mutedForeground": hex(t.muted_foreground),
                    "subtle": hex(t.subtle),
                })
            })
            .map_err(|_| super::MAIN_WINDOW_NOT_READY.to_string())
    }

    fn first_run_state(&self, cx: &mut App) -> Result<Value, String> {
        self.main
            .update(cx, |shell, window, cx| {
                shell.smoke_first_run_state(window, cx)
            })
            .map_err(|_| super::MAIN_WINDOW_NOT_READY.to_string())
    }

    fn notifications(&self, cx: &mut App) -> Result<Value, String> {
        self.main
            .update(cx, |shell, _, cx| shell.smoke_notifications(cx))
            .map_err(|_| super::MAIN_WINDOW_NOT_READY.to_string())
    }

    fn open_page(&self, page: PageId, open: super::OpenTab, cx: &mut App) -> Result<(), String> {
        self.main
            .update(cx, |shell, window, cx| {
                shell.smoke_open(page, open, window, cx)
            })
            .map_err(|_| super::MAIN_WINDOW_NOT_READY.to_string())?
    }

    fn reveal_studio_vertical_stream(&self, cx: &mut App) -> Result<(), String> {
        self.main
            .update(cx, |shell, window, cx| {
                shell.reveal_studio_vertical_stream(window, cx);
                Ok(())
            })
            .map_err(|_| super::MAIN_WINDOW_NOT_READY.to_string())?
    }

    fn preview_entity(&self) -> Option<Entity<Preview>> {
        self.preview.borrow().clone()
    }

    fn scene_select(&self, stage_id: &str, cx: &mut App) -> Result<Value, String> {
        self.main
            .update(cx, |shell, _, cx| shell.smoke_scene_select(stage_id, cx))
            .map_err(|_| super::MAIN_WINDOW_NOT_READY.to_string())?
    }

    fn scene_stage(&self, cx: &mut App) -> Result<Value, String> {
        self.main
            .update(cx, |shell, _, cx| shell.smoke_scene_stage(cx))
            .map_err(|_| super::MAIN_WINDOW_NOT_READY.to_string())
    }

    #[cfg(debug_assertions)]
    fn dialogs_parity_seed(
        &self,
        params: &serde_json::Map<String, Value>,
        cx: &mut App,
    ) -> Result<Value, String> {
        self.main
            .update(cx, |shell, window, cx| {
                shell.smoke_dialogs_parity_seed(params, window, cx)
            })
            .map_err(|_| super::MAIN_WINDOW_NOT_READY.to_string())?
    }

    #[cfg(debug_assertions)]
    fn scene_stage_parity_seed(
        &self,
        params: &serde_json::Map<String, Value>,
        cx: &mut App,
    ) -> Result<Value, String> {
        self.main
            .update(cx, |shell, window, cx| {
                shell.smoke_scene_stage_parity_seed(params, window, cx)
            })
            .map_err(|_| super::MAIN_WINDOW_NOT_READY.to_string())?
    }

    #[cfg(debug_assertions)]
    fn room_picker_parity_seed(
        &self,
        params: &serde_json::Map<String, Value>,
        cx: &mut App,
    ) -> Result<Value, String> {
        self.main
            .update(cx, |shell, window, cx| {
                shell.smoke_room_picker_parity_seed(params, window, cx)
            })
            .map_err(|_| super::MAIN_WINDOW_NOT_READY.to_string())?
    }

    #[cfg(debug_assertions)]
    fn sounds_page_offline(&self, offline: bool, cx: &mut App) -> Result<(), String> {
        self.main
            .update(cx, |shell, _, cx| {
                shell.smoke_sounds_page_offline(offline, cx)
            })
            .map_err(|_| super::MAIN_WINDOW_NOT_READY.to_string())
    }

    #[cfg(debug_assertions)]
    fn guests_page_offline(&self, offline: bool, cx: &mut App) -> Result<(), String> {
        self.main
            .update(cx, |shell, _, cx| {
                shell.smoke_guests_page_offline(offline, cx)
            })
            .map_err(|_| super::MAIN_WINDOW_NOT_READY.to_string())
    }

    fn main_window_state(&self, cx: &mut App) -> Result<Value, String> {
        self.main
            .update(cx, |shell, window, cx| {
                shell.smoke_main_window_state(window, cx)
            })
            .map_err(|_| super::MAIN_WINDOW_NOT_READY.to_string())
    }

    #[cfg(debug_assertions)]
    fn os_integration_parity_seed(
        &self,
        params: &serde_json::Map<String, Value>,
        cx: &mut App,
    ) -> Result<Value, String> {
        self.main
            .update(cx, |shell, window, cx| {
                shell.smoke_os_integration_parity_seed(params, window, cx)
            })
            .map_err(|_| super::MAIN_WINDOW_NOT_READY.to_string())?
    }

    #[cfg(debug_assertions)]
    fn os_integration_2_parity_seed(
        &self,
        params: &serde_json::Map<String, Value>,
        cx: &mut App,
    ) -> Result<Value, String> {
        let mut out = self
            .main
            .update(cx, |shell, window, cx| {
                shell.smoke_os_integration_2_parity_seed(params, window, cx)
            })
            .map_err(|_| super::MAIN_WINDOW_NOT_READY.to_string())??;
        let inspect = |handle: Option<AnyWindowHandle>, cx: &mut App| -> Value {
            let Some(handle) = handle else {
                return Value::Null;
            };
            handle
                .update(cx, |_, window, _| {
                    #[cfg(target_os = "macos")]
                    let sharing = crate::platform::macos::window_sharing_type(window);
                    // Windows' display affinity in its place.
                    #[cfg(target_os = "windows")]
                    let sharing = Some(crate::platform::windows::display_affinity(window));
                    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
                    let sharing: Option<&str> = None;
                    let capture_id = crate::platform::current().capture_window_id(window);
                    json!({
                        "open": true,
                        "sharingType": sharing,
                        "captureWindowId": capture_id,
                    })
                })
                .unwrap_or(Value::Null)
        };
        let main_info = inspect(Some(self.main.into()), cx);
        let preview_handle = self
            .preview
            .borrow()
            .as_ref()
            .and_then(|preview| preview.read(cx).floating_window());
        let preview_info = inspect(preview_handle, cx);
        let notes_info = inspect(crate::screens::notes::window::handle(cx), cx);
        let sm_info = inspect(crate::screens::stream_manager::window::handle(cx), cx);
        let captions_info = inspect(crate::screens::captions::reader::handle(cx), cx);
        let filtered_ids = crate::app::hide::HideFromStream::filtered_window_ids(cx);
        if let Some(map) = out.as_object_mut() {
            map.insert(
                "windowProtection".into(),
                json!({
                    "main": main_info,
                    "preview": preview_info,
                    "notes": notes_info,
                    "streamManager": sm_info,
                    "captions": captions_info,
                    "filteredIds": filtered_ids,
                }),
            );
        }
        Ok(out)
    }

    #[cfg(debug_assertions)]
    fn destinations_upcoming_parity_seed(
        &self,
        params: &serde_json::Map<String, Value>,
        cx: &mut App,
    ) -> Result<Value, String> {
        self.main
            .update(cx, |shell, window, cx| {
                shell.smoke_destinations_upcoming_parity_seed(params, window, cx)
            })
            .map_err(|_| super::MAIN_WINDOW_NOT_READY.to_string())?
    }

    #[cfg(debug_assertions)]
    fn health_alerts_parity_seed(
        &self,
        params: &serde_json::Map<String, Value>,
        cx: &mut App,
    ) -> Result<Value, String> {
        self.main
            .update(cx, |shell, _, cx| {
                shell.smoke_health_alerts_parity_seed(params, cx)
            })
            .map_err(|_| super::MAIN_WINDOW_NOT_READY.to_string())?
    }

    fn room_switch(&self, switch: &str, enabled: bool, cx: &mut App) -> Result<Value, String> {
        self.main
            .update(cx, |shell, _, cx| {
                shell.smoke_room_switch(switch, enabled, cx)
            })
            .map_err(|_| super::MAIN_WINDOW_NOT_READY.to_string())?
    }

    fn preview(&self, command: &str, cx: &mut App) -> Result<Value, String> {
        let preview = self
            .preview
            .borrow()
            .clone()
            .ok_or_else(|| super::MAIN_WINDOW_NOT_READY.to_string())?;
        let mode = preview.read(cx).mode();
        let can_float = preview.read(cx).can_float();
        if command == "native-preview-surface-status" {
            return Ok(preview.read(cx).smoke_surface_status());
        }
        if command == "inspect-native-preview-live-background" {
            // Electron's proof surface drew the idle live background on
            // Linux; the GPUI preview draws the backend compositor's frames
            // everywhere, so `compositor.status` reports it.
            return Ok(json!({
                "liveBackground": null,
                "reporter": "compositor",
                "detail": "The GPUI preview draws the compositor's frames; compositor.status reports the live background.",
            }));
        }
        if command == "preview-window-os-close" {
            let handle = preview.read(cx).floating_window().ok_or_else(|| {
                "preview-window-os-close: the Preview window is not open.".to_string()
            })?;
            let performed = handle
                .update(cx, |_, window, _| {
                    crate::platform::current().perform_close(window)
                })
                .map_err(|_| "preview-window-os-close: the Preview window closed.".to_string())?;
            match performed {
                Ok(()) => {}
                // Wayland: the compositor sends the close, so run the
                // window's own should-close handler and let the window go.
                #[cfg(target_os = "linux")]
                Err(reason) if reason == crate::platform::linux::CLOSE_WAYLAND => {
                    preview.update(cx, |preview, cx| preview.smoke_close_floating(cx));
                    let _ = handle.update(cx, |_, window, _| window.remove_window());
                }
                Err(reason) => return Err(reason),
            }
            // The close lands a moment later; the smoke polls
            // `preview-window-state` for `closed`.
            return Ok(preview.read(cx).smoke_state());
        }
        if command == "preview-toggle-open" {
            // The menu's and ⌘P's own handler (`main.rs`): the main window
            // forward, then `Preview::toggle_open`.
            cx.dispatch_action(&crate::app::menus::TogglePreview);
            return Ok(preview.read(cx).smoke_state());
        }
        if command == "preview-retry" {
            let retried = preview.update(cx, |preview, cx| preview.retry(cx));
            let mut state = preview.read(cx).smoke_state();
            state["retried"] = json!(retried);
            return Ok(state);
        }
        let wanted = match command {
            "inspect-native-preview-runtime" | "preview-window-state" => None,
            "preview-window-open" => Some(WindowMode::Floating),
            "preview-window-close" => Some(WindowMode::Docked),
            "preview-window-toggle" => Some(match mode {
                WindowMode::Docked => WindowMode::Floating,
                WindowMode::Floating => WindowMode::Docked,
            }),
            other => return Err(format!("{other} is not a preview command.")),
        };
        if let Some(wanted) = wanted {
            if wanted == WindowMode::Floating && !can_float {
                return Err(format!(
                    "{command}: the Preview window opens only on macOS with the native preview \
                     ready here."
                ));
            }
            // It opens a moment later (`Preview::float`); the smoke polls
            // `preview-window-state` for `floatingOpen`.
            if wanted != mode {
                preview.update(cx, |preview, cx| preview.toggle_floating(cx));
            }
        }
        let mut state = preview.read(cx).smoke_state();
        // Electron's `preview-window-state` shape too: whether the preview is
        // on screen, and its own window's content size while it floats.
        let floating = state["mode"] == "floating";
        let shown = if state["closed"] == true {
            false
        } else if floating {
            state["floatingOpen"] == true
        } else {
            state["dockedShown"] == true
        };
        state["open"] = json!(shown);
        state["visible"] = json!(shown);
        let frame = preview.read(cx).floating_window().and_then(|handle| {
            handle
                .update(cx, |_, window, _| (window.bounds(), window.viewport_size()))
                .ok()
        });
        state["contentBounds"] = match frame {
            Some((bounds, _)) => json!({
                "width": f32::from(bounds.size.width),
                "height": f32::from(bounds.size.height),
            }),
            None => Value::Null,
        };
        // The video's rect on the screen while it floats (top-left points),
        // from the window's own frame: its origin, the title bar above the
        // content, and the slot laid out in the content. The detached
        // performance calibration checks the surface's bounds against it.
        let slot = preview.read(cx).smoke_slot();
        state["videoBounds"] = match (floating, frame, slot) {
            (true, Some((bounds, viewport)), Some(slot)) => {
                let title_bar = f32::from(bounds.size.height) - f32::from(viewport.height);
                json!({
                    "x": f32::from(bounds.origin.x) + f32::from(slot.origin.x),
                    "y": f32::from(bounds.origin.y) + title_bar + f32::from(slot.origin.y),
                    "width": f32::from(slot.size.width),
                    "height": f32::from(slot.size.height),
                })
            }
            _ => Value::Null,
        };
        // The slot the video is laid out in where the Preview shows now, in
        // its window's points (P134: the docked slot keeps the canvas's
        // aspect).
        state["slot"] = match slot {
            Some(slot) => json!({
                "x": f32::from(slot.origin.x),
                "y": f32::from(slot.origin.y),
                "width": f32::from(slot.size.width),
                "height": f32::from(slot.size.height),
            }),
            None => Value::Null,
        };
        state["canvas"] = match preview.read(cx).smoke_canvas() {
            Some((width, height)) => json!({ "width": width, "height": height }),
            None => Value::Null,
        };
        Ok(state)
    }
}

impl ShellWindows {}

/// Debug binaries stay dev builds when the sentinel copies them for the
/// gallery. Release binaries outside cargo's `target/<profile>/` are
/// packaged, so the server needs the harness's capability there.
pub fn packaged() -> bool {
    if cfg!(debug_assertions) {
        return false;
    }
    std::env::current_exe().ok().is_none_or(|exe| {
        let profile = exe.parent();
        let target = profile.and_then(|dir| dir.parent());
        let named = |dir: Option<&std::path::Path>, names: &[&str]| {
            dir.and_then(|dir| dir.file_name())
                .and_then(|name| name.to_str())
                .is_some_and(|name| names.contains(&name))
        };
        !(named(profile, &["debug", "release"]) && named(target, &["target"]))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_part_is_forced_given_back_or_kept() {
        assert_eq!(apply(None, Some(Some(true))), Some(true));
        assert_eq!(apply(Some(true), Some(None)), None);
        assert_eq!(apply(Some(false), None), Some(false));
    }

    #[test]
    fn every_toast_type_maps_or_is_refused_by_name() {
        for kind in videorc_app_core::smoke::security::UI_TOAST_KINDS {
            match toast_kind(kind) {
                Ok(_) => {}
                Err(error) => assert!(error.contains("loading"), "{kind}: {error}"),
            }
        }
        assert!(toast_kind("party").is_err());
    }
}
