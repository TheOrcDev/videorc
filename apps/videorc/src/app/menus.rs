//! The menu bar (plan 260 S2.6a): the core's template
//! (`videorc_app_core::desktop::menu::app_menu_template`, Electron's
//! `appMenuTemplate`) as GPUI menus, with each item's chord bound in GPUI's
//! keymap so the menu shows it and the key runs it.
//!
//! An item is enabled when its action has a handler: the roles always do,
//! a page only once it is ported (`nav::PORTED`, the same set the sidebar
//! and the keys read), a window only once it exists. A disabled item stays
//! listed, never hidden.
//!
//! The Edit roles are the text field's own actions (`gpui_base::input`,
//! which the kit's Input and Textarea use), so an item is enabled while a
//! field has focus and does what its key does there. Undo, Redo, Cut,
//! Copy, Paste and Select All also carry GPUI's `OsAction` (AppKit's
//! `cut:` and the rest, which save panels need). Paste and Match Style is
//! Paste: a GPUI field only ever takes plain text. Edit → Speech (Start and
//! Stop Speaking, P1498) speaks the focused field's selection, or all its
//! text, with macOS's speech synthesizer (`super::speech`,
//! `platform::macos::speech`): a GPUI field is not the AppKit text view the
//! roles' selectors would reach.

use gpui::{
    Action, App, Global, KeyBinding, KeyBindingContextPredicate, Menu, MenuItem, OsAction,
    SystemMenuType, actions,
};
use gpui_base::input as text;
use std::rc::Rc;
use videorc_app_core::desktop::menu::{
    MenuCommand, MenuEntry, MenuPlatform, MenuRole, PageKey, WindowId, app_menu_template,
    full_screen_title, release_notes_url,
};
use videorc_app_core::nav;

actions!(
    videorc,
    [
        Quit,
        About,
        HideApp,
        HideOthers,
        ShowAll,
        ToggleFullScreen,
        Minimize,
        Zoom,
        CloseWindow,
        BringAllToFront,
        PasteAndMatchStyle,
        StartSpeaking,
        StopSpeaking,
        ShowPage1,
        ShowPage2,
        ShowPage3,
        ShowPage4,
        ShowPage5,
        ShowPage6,
        ShowPage7,
        ShowPage8,
        ShowPage9,
        ShowPage0,
        ShowImages,
        ShowSounds,
        ShowSettings,
        ShowShortcuts,
        TogglePreview,
        ToggleNotes,
        ToggleStreamManager,
        /// ⌘J: show Stream Manager (P054); ⇧⌘J toggles it (P055).
        ShowStreamManager,
        ToggleCaptions,
        OpenReleaseNotes,
        ToggleSearch,
        /// D: flip light/dark (P022 / P060); outside editable fields and modals.
        ToggleTheme,
    ]
);

/// P061: shell chords do nothing while a dialog, popover, select or menu is open.
/// An open popover is `PopoverContent` and an open select's list
/// `SelectContent` (the kit's): gpui-base keys every popover trigger `Popover`
/// and every select `Select` whether open or not, and a negated name fails
/// anywhere in the context stack, so gating on those silenced the page chords
/// while a closed trigger or select held the focus.
pub const SHELL_GATE: &str = "!Dialog && !PopoverContent && !SelectContent && !Menu";

/// The app's name in its menus.
pub const APP_NAME: &str = "Videorc";

/// An Electron accelerator (`CmdOrCtrl+Shift+G`) as a GPUI keystroke
/// (`secondary-shift-g`).
pub fn keystroke(accelerator: &str) -> String {
    accelerator
        .split('+')
        .filter(|part| !part.is_empty())
        .map(|part| match part.to_ascii_lowercase().as_str() {
            "cmdorctrl" | "commandorcontrol" => "secondary".to_string(),
            "cmd" | "command" | "super" | "meta" => "cmd".to_string(),
            "ctrl" | "control" => "ctrl".to_string(),
            "alt" | "option" => "alt".to_string(),
            "shift" => "shift".to_string(),
            "plus" => "+".to_string(),
            "return" => "enter".to_string(),
            "esc" => "escape".to_string(),
            other => other.to_string(),
        })
        .collect::<Vec<_>>()
        .join("-")
}

/// The page key's action.
pub(crate) fn page_action(key: PageKey) -> Option<Box<dyn Action>> {
    Some(match key {
        PageKey::Digit(1) => Box::new(ShowPage1),
        PageKey::Digit(2) => Box::new(ShowPage2),
        PageKey::Digit(3) => Box::new(ShowPage3),
        PageKey::Digit(4) => Box::new(ShowPage4),
        PageKey::Digit(5) => Box::new(ShowPage5),
        PageKey::Digit(6) => Box::new(ShowPage6),
        PageKey::Digit(7) => Box::new(ShowPage7),
        PageKey::Digit(8) => Box::new(ShowPage8),
        PageKey::Digit(9) => Box::new(ShowPage9),
        PageKey::Digit(0) => Box::new(ShowPage0),
        PageKey::Letter(b'G') => Box::new(ShowImages),
        PageKey::Letter(b'S') => Box::new(ShowSounds),
        PageKey::Settings => Box::new(ShowSettings),
        _ => return None,
    })
}

fn window_action(window: WindowId) -> Box<dyn Action> {
    match window {
        WindowId::Preview => Box::new(TogglePreview),
        WindowId::Notes => Box::new(ToggleNotes),
        WindowId::StreamManager => Box::new(ToggleStreamManager),
        WindowId::Captions => Box::new(ToggleCaptions),
    }
}

/// A role's action, or how GPUI shows it.
enum RoleItem {
    Action(Box<dyn Action>),
    Os(Box<dyn Action>, OsAction),
    Services,
}

fn role_item(role: MenuRole) -> RoleItem {
    match role {
        MenuRole::About => RoleItem::Action(Box::new(About)),
        MenuRole::Services => RoleItem::Services,
        MenuRole::Hide => RoleItem::Action(Box::new(HideApp)),
        MenuRole::HideOthers => RoleItem::Action(Box::new(HideOthers)),
        MenuRole::Unhide => RoleItem::Action(Box::new(ShowAll)),
        MenuRole::Quit => RoleItem::Action(Box::new(Quit)),
        MenuRole::Undo => RoleItem::Os(Box::new(text::Undo), OsAction::Undo),
        MenuRole::Redo => RoleItem::Os(Box::new(text::Redo), OsAction::Redo),
        MenuRole::Cut => RoleItem::Os(Box::new(text::Cut), OsAction::Cut),
        MenuRole::Copy => RoleItem::Os(Box::new(text::Copy), OsAction::Copy),
        MenuRole::Paste => RoleItem::Os(Box::new(text::Paste), OsAction::Paste),
        MenuRole::PasteAndMatchStyle => RoleItem::Action(Box::new(PasteAndMatchStyle)),
        MenuRole::Delete => RoleItem::Action(Box::new(text::Delete)),
        MenuRole::SelectAll => RoleItem::Os(Box::new(text::SelectAll), OsAction::SelectAll),
        MenuRole::ToggleFullScreen => RoleItem::Action(Box::new(ToggleFullScreen)),
        MenuRole::Minimize => RoleItem::Action(Box::new(Minimize)),
        MenuRole::Zoom => RoleItem::Action(Box::new(Zoom)),
        MenuRole::Close => RoleItem::Action(Box::new(CloseWindow)),
        MenuRole::Front => RoleItem::Action(Box::new(BringAllToFront)),
        MenuRole::StartSpeaking => RoleItem::Action(Box::new(StartSpeaking)),
        MenuRole::StopSpeaking => RoleItem::Action(Box::new(StopSpeaking)),
    }
}

/// The menus and the keymap the template asks for.
pub struct MenuBar {
    pub menus: Vec<Menu>,
    pub bindings: Vec<KeyBinding>,
}

fn bind(
    cx: &App,
    bindings: &mut Vec<KeyBinding>,
    accelerator: Option<String>,
    action: &dyn Action,
    context: Option<&str>,
) {
    if let Some(accelerator) = accelerator {
        let keys = keystroke(&accelerator);
        let predicate = context.map(|context| {
            Rc::new(
                KeyBindingContextPredicate::parse(context).expect("shell key context must parse"),
            )
        });
        match KeyBinding::load(&keys, action.boxed_clone(), predicate, false, None, cx) {
            Ok(binding) => bindings.push(binding),
            Err(error) => {
                eprintln!("[videorc-app] menu key {accelerator} doesn't bind: {error:?}")
            }
        }
    }
}

/// An entry's title in the menu bar: the template's, except the full screen
/// item, which says what it will do to the active window (Enter, or Exit
/// while it is in full screen).
fn entry_title(entry: &MenuEntry, full_screen: bool) -> String {
    match entry {
        MenuEntry::Role(MenuRole::ToggleFullScreen) => full_screen_title(full_screen).to_string(),
        other => other.title(APP_NAME).unwrap_or_default(),
    }
}

fn items(
    cx: &App,
    entries: &[MenuEntry],
    bindings: &mut Vec<KeyBinding>,
    full_screen: bool,
) -> Vec<MenuItem> {
    let mut out = Vec::new();
    for entry in entries {
        let title = entry_title(entry, full_screen);
        match entry {
            MenuEntry::Separator => out.push(MenuItem::separator()),
            MenuEntry::Role(role) => match role_item(*role) {
                RoleItem::Action(action) => {
                    bind(cx, bindings, entry.accelerator(), action.as_ref(), None);
                    out.push(MenuItem::Action {
                        name: title.into(),
                        action,
                        os_action: None,
                        checked: false,
                        disabled: false,
                    });
                }
                RoleItem::Os(action, os_action) => {
                    bind(cx, bindings, entry.accelerator(), action.as_ref(), None);
                    out.push(MenuItem::Action {
                        name: title.into(),
                        action,
                        os_action: Some(os_action),
                        checked: false,
                        disabled: false,
                    });
                }
                RoleItem::Services => {
                    out.push(MenuItem::os_submenu(title, SystemMenuType::Services))
                }
            },
            MenuEntry::Item { command, .. } => {
                let action = match command {
                    MenuCommand::ShowPage(key) => page_action(*key),
                    MenuCommand::ToggleWindow(window) => Some(window_action(*window)),
                    MenuCommand::OpenReleaseNotes => Some(Box::new(OpenReleaseNotes) as _),
                };
                if let Some(action) = action {
                    // Page and window chords share Electron's modal gate (P061).
                    bind(
                        cx,
                        bindings,
                        entry.accelerator(),
                        action.as_ref(),
                        Some(SHELL_GATE),
                    );
                    out.push(MenuItem::Action {
                        name: title.into(),
                        action,
                        os_action: None,
                        checked: false,
                        disabled: false,
                    });
                }
            }
            MenuEntry::Submenu {
                items: children, ..
            } => {
                // A submenu with nothing GPUI can show stays out.
                let children = items(cx, children, bindings, full_screen);
                if !children.is_empty() {
                    out.push(MenuItem::submenu(Menu {
                        name: title.into(),
                        items: children,
                        disabled: false,
                    }));
                }
            }
        }
    }
    out
}

/// The menu bar for this platform (`None` off macOS, where the window
/// carries no menu bar, as Electron's). `full_screen`: the active window is in
/// full screen, so the View menu offers to exit it.
pub fn menu_bar(
    cx: &App,
    windows: &[WindowId],
    guests_shown: bool,
    full_screen: bool,
) -> Option<MenuBar> {
    let mut availability = nav::menu_availability(windows, guests_shown);
    availability.pages.insert(PageKey::Settings);
    let template = app_menu_template(
        MenuPlatform::current(),
        APP_NAME,
        &availability,
        guests_shown,
    )?;
    let mut bindings = Vec::new();
    let mut menus = Vec::new();
    for entry in &template {
        if let MenuEntry::Submenu {
            items: children, ..
        } = entry
        {
            menus.push(Menu {
                name: entry.title(APP_NAME).unwrap_or_default().into(),
                items: items(cx, children, &mut bindings, full_screen),
                disabled: false,
            });
        }
    }
    Some(MenuBar { menus, bindings })
}

/// Windows and Linux: no menu bar, as Electron's, but the same keys. There
/// Electron's main forwards ⌘1–⌘9, ⇧⌘L and ⌘, to the shell and its renderer
/// runs the window chords (`shell-shortcuts.ts`); here the macOS template's
/// page and window items are bound without a menu (Ctrl on these
/// platforms). The app menu's roles (Hide, Minimize, Zoom…) stay macOS's.
pub fn menu_less_bindings(cx: &App, windows: &[WindowId], guests_shown: bool) -> Vec<KeyBinding> {
    let mut availability = nav::menu_availability(windows, guests_shown);
    availability.pages.insert(PageKey::Settings);
    let Some(template) =
        app_menu_template(MenuPlatform::Mac, APP_NAME, &availability, guests_shown)
    else {
        return Vec::new();
    };
    let mut bindings = Vec::new();
    item_bindings(cx, &template, &mut bindings);
    bindings
}

/// The page and window items' keys, through every submenu.
fn item_bindings(cx: &App, entries: &[MenuEntry], bindings: &mut Vec<KeyBinding>) {
    for entry in entries {
        match entry {
            MenuEntry::Item { command, .. } => {
                let action = match command {
                    MenuCommand::ShowPage(key) => page_action(*key),
                    MenuCommand::ToggleWindow(window) => Some(window_action(*window)),
                    MenuCommand::OpenReleaseNotes => None,
                };
                if let Some(action) = action {
                    bind(
                        cx,
                        bindings,
                        entry.accelerator(),
                        action.as_ref(),
                        Some(SHELL_GATE),
                    );
                }
            }
            MenuEntry::Submenu {
                items: children, ..
            } => item_bindings(cx, children, bindings),
            _ => {}
        }
    }
}

/// Whether an auxiliary window is enabled after checking its
/// `VIDEORC_*_WINDOW=0` kill switch (Electron `main/index.ts`, P1506).
pub fn window_enabled(window: WindowId) -> bool {
    let env_name = match window {
        WindowId::Preview => return true,
        WindowId::Notes => "VIDEORC_NOTES_WINDOW",
        WindowId::StreamManager => "VIDEORC_COMMENTS_WINDOW",
        WindowId::Captions => "VIDEORC_CAPTIONS_WINDOW",
    };
    std::env::var(env_name).ok().as_deref() != Some("0")
}

/// The windows that exist; each handles its own command
/// (`screens::stream_manager::window::install`, `screens::notes`,
/// `screens::captions::reader::install`, and the Preview's in `main.rs`).
/// Listing one gives it its Window menu item and its chord, bound in every
/// window: ⇧⌘C for the Captions reader (P1506, P1559).
pub(crate) fn windows() -> Vec<WindowId> {
    [
        WindowId::Preview,
        WindowId::StreamManager,
        WindowId::Notes,
        WindowId::Captions,
    ]
    .into_iter()
    .filter(|window| window_enabled(*window))
    .collect()
}

/// Debug-only smoke URL capture so Help -> "Release Notes" (`P1508`),
/// Settings privacy panes (`P1543`), and Virtual Camera approval (`P1545`) can
/// be verified end-to-end without opening an external browser or System Settings.
#[cfg(debug_assertions)]
#[derive(Default)]
pub struct SmokeOpenedUrls {
    pub intercept: bool,
    pub urls: Vec<String>,
}

#[cfg(debug_assertions)]
impl gpui::Global for SmokeOpenedUrls {}

#[cfg(debug_assertions)]
fn smoke_url_slot() -> &'static std::sync::Mutex<SmokeOpenedUrls> {
    static SLOT: std::sync::OnceLock<std::sync::Mutex<SmokeOpenedUrls>> =
        std::sync::OnceLock::new();
    SLOT.get_or_init(|| std::sync::Mutex::new(SmokeOpenedUrls::default()))
}

#[cfg(debug_assertions)]
pub fn smoke_set_intercept_urls(intercept: bool) {
    let mut slot = smoke_url_slot().lock().unwrap_or_else(|p| p.into_inner());
    slot.intercept = intercept;
    if intercept {
        slot.urls.clear();
    }
}

#[cfg(debug_assertions)]
pub fn smoke_opened_urls() -> Vec<String> {
    smoke_url_slot()
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .urls
        .clone()
}

/// Opens `url` through the OS, or records it in `SmokeOpenedUrls` when debug
/// URL interception is armed.
pub fn open_url_or_capture(url: &str, cx: &App) {
    #[cfg(debug_assertions)]
    {
        let mut slot = smoke_url_slot().lock().unwrap_or_else(|p| p.into_inner());
        if slot.intercept {
            slot.urls.push(url.to_string());
            return;
        }
    }
    cx.open_url(url);
}

/// Opens `path` with the system's default app, or records it (as a
/// `file://` URL) in `SmokeOpenedUrls` when debug URL interception is armed:
/// the Library's double-click and Play (P1334, P1336) are proven without
/// launching a player.
pub fn open_path_or_capture(path: &std::path::Path, cx: &App) {
    #[cfg(debug_assertions)]
    {
        let mut slot = smoke_url_slot().lock().unwrap_or_else(|p| p.into_inner());
        if slot.intercept {
            slot.urls.push(format!("file://{}", path.display()));
            return;
        }
    }
    cx.open_with_system(path);
}

#[cfg(debug_assertions)]
fn smoke_os_release_slot() -> &'static std::sync::Mutex<Option<String>> {
    static SLOT: std::sync::OnceLock<std::sync::Mutex<Option<String>>> = std::sync::OnceLock::new();
    SLOT.get_or_init(|| std::sync::Mutex::new(None))
}

#[cfg(debug_assertions)]
pub fn smoke_set_os_release_override(release: Option<String>) {
    *smoke_os_release_slot()
        .lock()
        .unwrap_or_else(|p| p.into_inner()) = release;
}

/// The host kernel release (`uname -r`, e.g. `"24.3.0"` on macOS 15), cached
/// once per process so macOS 13/14 vs macOS 15+ System Settings URLs match.
pub fn host_os_release() -> Option<String> {
    #[cfg(debug_assertions)]
    if let Some(overridden) = smoke_os_release_slot()
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .clone()
    {
        return Some(overridden);
    }
    static RELEASE: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    RELEASE
        .get_or_init(|| {
            std::process::Command::new("uname")
                .arg("-r")
                .output()
                .ok()
                .filter(|output| output.status.success())
                .and_then(|output| String::from_utf8(output.stdout).ok())
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
        })
        .clone()
}

/// What the menu bar's labels follow: the Guests page shown, and the active
/// window in full screen.
#[derive(Default)]
struct MenuState {
    guests_shown: bool,
    full_screen: bool,
}

impl MenuState {
    /// Records the active window's full screen state; whether it changed (the
    /// menu bar is rebuilt only then).
    #[cfg(any(target_os = "macos", test))]
    fn set_full_screen(&mut self, full_screen: bool) -> bool {
        let changed = self.full_screen != full_screen;
        self.full_screen = full_screen;
        changed
    }
}

impl Global for MenuState {}

fn set_menus_from_state(cx: &mut App) {
    let (guests_shown, full_screen) = cx
        .try_global::<MenuState>()
        .map_or((false, false), |state| {
            (state.guests_shown, state.full_screen)
        });
    if let Some(bar) = menu_bar(cx, &windows(), guests_shown, full_screen) {
        cx.set_menus(bar.menus);
    }
}

/// Only the menu labels change. Digit actions are bound once and resolve
/// against current availability when fired, including from auxiliary windows.
pub fn refresh_page_menu(guests_shown: bool, cx: &mut App) {
    cx.default_global::<MenuState>().guests_shown = guests_shown;
    set_menus_from_state(cx);
}

/// Whether the window the full screen item acts on (the active one) is in
/// full screen: `false` with no active window (every window closed,
/// minimized or hidden, as `ExitGuard::close_main` hides the main one).
#[cfg(any(target_os = "macos", test))]
fn active_window_full_screen(cx: &mut App) -> bool {
    cx.active_window()
        .and_then(|window| {
            window
                .update(cx, |_, window, _| window.is_fullscreen())
                .ok()
        })
        .unwrap_or(false)
}

/// The View menu's full screen item follows the active window (release
/// check e24c): Enter Full Screen, or Exit Full Screen while it is in full
/// screen. Run outside any window's own callback (it reads the active window),
/// after a window enters or leaves full screen or the active window changes;
/// the menu bar is rebuilt only when the state changed. Off macOS there is no
/// menu bar to follow.
#[cfg(any(target_os = "macos", test))]
fn sync_full_screen(cx: &mut App) {
    let full_screen = active_window_full_screen(cx);
    if cx
        .default_global::<MenuState>()
        .set_full_screen(full_screen)
    {
        set_menus_from_state(cx);
    }
}

/// macOS: AppKit's own notifications drive [`sync_full_screen`], for every
/// window the app has (the floating Preview included). GPUI's items are its
/// own, so AppKit cannot swap their titles as it does for its own
/// `toggleFullScreen:` item, and GPUI's bounds callback is no signal: it can
/// run during the exit animation while the window still reads full screen,
/// and not at all when entering at the window's own size. Did Enter and Did
/// Exit Full Screen come once the transition is over; a key window change,
/// close, minimize or hide covers the active window changing or going away.
/// A burst of notifications syncs once, after AppKit has finished.
#[cfg(target_os = "macos")]
fn follow_full_screen(cx: &mut App) {
    let (changed, mut changes) = tokio::sync::mpsc::unbounded_channel::<()>();
    let observer = crate::platform::macos::WindowStateObserver::start(move || {
        let _ = changed.send(());
    });
    cx.spawn(async move |cx| {
        // Kept for the app's life.
        let _observer = observer;
        while changes.recv().await.is_some() {
            while changes.try_recv().is_ok() {}
            cx.update(sync_full_screen);
        }
    })
    .detach();
}

/// The shell's own chords, beside the menus' page and window items.
pub(crate) fn shell_bindings() -> Vec<KeyBinding> {
    vec![
        KeyBinding::new(secondary!("k"), ToggleSearch, Some(SHELL_GATE)),
        KeyBinding::new(secondary!("k"), ToggleSearch, Some("CommandPalette")),
        KeyBinding::new(secondary!(","), ShowSettings, Some(SHELL_GATE)),
        KeyBinding::new(secondary!("/"), ShowShortcuts, Some(SHELL_GATE)),
        // ⌘J shows Stream Manager (P054); the SM window's own ⌘J focuses Buddy.
        KeyBinding::new(secondary!("j"), ShowStreamManager, Some(SHELL_GATE)),
        // Plain D (no modifiers): Electron's theme toggle. Skip while a
        // dialog, menu, select or text field holds the key context.
        KeyBinding::new(
            "d",
            ToggleTheme,
            Some("!Dialog && !PopoverContent && !Select && !Menu && !Input && !NotesPlayer"),
        ),
    ]
}

/// The roles' handlers, and the commands that work now. Pages and windows
/// get theirs as they are ported.
pub fn install(cx: &mut App) {
    // Before any window: Start Speaking reads the text fields it follows.
    #[cfg(target_os = "macos")]
    super::speech::install(cx);
    cx.bind_keys(shell_bindings());
    if let Some(bar) = menu_bar(cx, &windows(), true, false) {
        cx.bind_keys(bar.bindings);
        refresh_page_menu(false, cx);
        #[cfg(target_os = "macos")]
        follow_full_screen(cx);
    } else {
        cx.bind_keys([KeyBinding::new(secondary!("q"), Quit, None)]);
        cx.bind_keys(menu_less_bindings(cx, &windows(), true));
    }
    cx.on_action(|_: &ShowStreamManager, cx| {
        if window_enabled(WindowId::StreamManager) {
            cx.defer(|cx| {
                super::exit::ExitGuard::show_main_window(cx);
                crate::screens::stream_manager::window::show(cx);
            });
        }
    });
    // Quit and Close Window on the main window ask first while on air.
    cx.on_action(|_: &Quit, cx| cx.defer(super::exit::ExitGuard::request_quit));
    cx.on_action(|_: &HideApp, cx| cx.hide());
    cx.on_action(|_: &HideOthers, cx| cx.hide_other_apps());
    cx.on_action(|_: &ShowAll, cx| cx.unhide_other_apps());
    cx.on_action(|_: &BringAllToFront, cx| {
        #[cfg(target_os = "macos")]
        crate::platform::macos::bring_all_to_front();
        cx.activate(true);
    });
    cx.on_action(|_: &PasteAndMatchStyle, cx| {
        let Some(window) = cx.active_window() else {
            return;
        };
        cx.defer(move |cx| {
            let _ = window.update(cx, |_, window, cx| {
                window.dispatch_action(Box::new(text::Paste), cx);
            });
        });
    });
    cx.on_action(|_: &Minimize, cx| with_active_window(cx, |window| window.minimize_window()));
    cx.on_action(|_: &Zoom, cx| with_active_window(cx, |window| window.zoom_window()));
    cx.on_action(|_: &ToggleFullScreen, cx| {
        with_active_window(cx, |window| window.toggle_fullscreen())
    });
    cx.on_action(|_: &CloseWindow, cx| cx.defer(super::exit::ExitGuard::close_active_window));
    cx.on_action(|_: &OpenReleaseNotes, cx| {
        let url = release_notes_url(crate::APP_VERSION);
        open_url_or_capture(&url, cx);
    });
    #[cfg(target_os = "macos")]
    {
        cx.on_action(|_: &StartSpeaking, cx| {
            let Some(window) = cx.active_window() else {
                return;
            };
            cx.defer(move |cx| {
                let text = window
                    .update(cx, |_, window, cx| super::speech::focused_text(window, cx))
                    .ok()
                    .flatten();
                if let Some(text) = text
                    && let Err(error) = crate::platform::macos::speech::start_speaking(&text)
                {
                    eprintln!("[videorc-app] Start Speaking: {error}");
                }
            });
        });
        cx.on_action(|_: &StopSpeaking, _| crate::platform::macos::speech::stop_speaking());
    }
}

fn with_active_window(cx: &mut App, f: impl FnOnce(&mut gpui::Window) + 'static) {
    if let Some(window) = cx.active_window() {
        cx.defer(move |cx| {
            let _ = window.update(cx, |_, window, _| f(window));
        });
    }
}

#[cfg(test)]
mod tests {
    use super::{SHELL_GATE, ShowPage1, keystroke};
    use gpui::{KeyBinding, KeyContext, Keymap, Keystroke};

    /// Whether ctrl-1 under `SHELL_GATE` fires with `stack` (outermost
    /// first) as the focused element's key contexts.
    fn page_chord_fires(stack: &[&str]) -> bool {
        let keymap = Keymap::new(vec![KeyBinding::new("ctrl-1", ShowPage1, Some(SHELL_GATE))]);
        let contexts: Vec<KeyContext> = stack
            .iter()
            .map(|context| KeyContext::parse(context).unwrap())
            .collect();
        let (found, _) =
            keymap.bindings_for_input(&[Keystroke::parse("ctrl-1").unwrap()], &contexts);
        !found.is_empty()
    }

    #[test]
    fn page_chords_fire_from_a_closed_trigger_or_select_but_not_an_open_one() {
        // The window root (`tab_root`), then a focused plain control.
        assert!(page_chord_fires(&["TabRoot", "Button"]));
        // A closed trigger ("Sign in", a ⋯ menu): gpui-base keys it
        // `Popover` whether or not it is open. Its chords must still fire.
        assert!(page_chord_fires(&["TabRoot", "Popover"]));
        // A closed select: gpui-base keys it `Select` open or not.
        assert!(page_chord_fires(&["TabRoot", "Select"]));
        // An open popover, an open select's list (or the field in either), a
        // dialog or a menu holds them.
        assert!(!page_chord_fires(&["TabRoot", "Popover", "PopoverContent"]));
        assert!(!page_chord_fires(&[
            "TabRoot",
            "Popover",
            "PopoverContent",
            "Input"
        ]));
        assert!(!page_chord_fires(&["TabRoot", "Select", "SelectContent"]));
        assert!(!page_chord_fires(&[
            "TabRoot",
            "Select",
            "SelectContent",
            "Input"
        ]));
        assert!(!page_chord_fires(&["TabRoot", "Dialog"]));
        assert!(!page_chord_fires(&["TabRoot", "Menu"]));
    }

    #[test]
    fn electron_accelerators_read_as_gpui_keystrokes() {
        assert_eq!(keystroke("CmdOrCtrl+Shift+G"), "secondary-shift-g");
        assert_eq!(keystroke("CmdOrCtrl+,"), "secondary-,");
        assert_eq!(keystroke("Ctrl+Alt+Shift+1"), "ctrl-alt-shift-1");
        assert_eq!(keystroke("Command+Option+Esc"), "cmd-alt-escape");
        assert_eq!(keystroke("F13"), "f13");
    }

    /// P1506, P1559: every window the app has is in the Window menu with
    /// its chord, the Captions reader's ⇧⌘C included.
    #[test]
    fn every_window_gets_its_window_menu_item_and_chord() {
        use videorc_app_core::desktop::menu::{
            MenuCommand, MenuEntry, MenuPlatform, WindowId, app_menu_template, every_entry,
        };
        let availability = videorc_app_core::nav::menu_availability(&super::windows(), true);
        let template = app_menu_template(MenuPlatform::Mac, "Videorc", &availability, true)
            .expect("the macOS menu bar");
        let windows: Vec<(WindowId, Option<String>)> = every_entry(&template)
            .into_iter()
            .filter_map(|entry| match entry {
                MenuEntry::Item {
                    command: MenuCommand::ToggleWindow(window),
                    ..
                } => Some((*window, entry.accelerator())),
                _ => None,
            })
            .collect();
        for window in [
            WindowId::Preview,
            WindowId::Notes,
            WindowId::StreamManager,
            WindowId::Captions,
        ] {
            assert!(
                windows.iter().any(|(listed, _)| *listed == window),
                "{window:?} is not in the Window menu: {windows:?}"
            );
        }
        assert!(windows.contains(&(WindowId::Captions, Some("CmdOrCtrl+Shift+C".to_string()))));
    }

    /// Release check e24c: the View menu's full screen item says Exit Full
    /// Screen while the active window is in full screen, Enter otherwise;
    /// every other item keeps the template's title.
    #[test]
    fn the_full_screen_item_says_what_it_will_do() {
        use videorc_app_core::desktop::menu::{MenuEntry, MenuRole};
        let item = MenuEntry::Role(MenuRole::ToggleFullScreen);
        assert_eq!(super::entry_title(&item, false), "Enter Full Screen");
        assert_eq!(super::entry_title(&item, true), "Exit Full Screen");
        assert_eq!(
            super::entry_title(&MenuEntry::Role(MenuRole::Minimize), true),
            "Minimize"
        );
    }

    /// The menu bar is rebuilt only when the active window's full screen
    /// state changes.
    #[test]
    fn the_menu_state_reports_only_a_full_screen_change() {
        let mut state = super::MenuState::default();
        assert!(!state.set_full_screen(false), "windowed, as it started");
        assert!(state.set_full_screen(true), "entered full screen");
        assert!(!state.set_full_screen(true), "a resize in full screen");
        assert!(
            state.set_full_screen(false),
            "left, or the window went away"
        );
        assert!(!state.full_screen);
    }

    /// Neon review of #3235: the item follows the active window, and with no
    /// active window (the full screen one closed, minimized or hidden) it is
    /// Enter again, never a stale Exit; a page refresh keeps the state.
    #[gpui::test]
    fn the_full_screen_state_follows_the_active_window(cx: &mut gpui::TestAppContext) {
        use gpui::{Context, IntoElement, Render, Window, div};
        struct Blank;
        impl Render for Blank {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                div()
            }
        }
        let full_screen = |cx: &mut gpui::TestAppContext| {
            cx.update(|cx| cx.try_global::<super::MenuState>().map(|s| s.full_screen))
        };
        cx.update(super::sync_full_screen);
        assert_eq!(full_screen(cx), Some(false), "no window: Enter");

        let window = cx.add_window(|_, _| Blank);
        window
            .update(cx, |_, window, _| window.activate_window())
            .unwrap();
        cx.update(super::sync_full_screen);
        assert_eq!(full_screen(cx), Some(false), "a windowed window");

        window
            .update(cx, |_, window, _| window.toggle_fullscreen())
            .unwrap();
        cx.update(super::sync_full_screen);
        assert_eq!(full_screen(cx), Some(true), "in full screen: Exit");

        cx.update(|cx| super::refresh_page_menu(true, cx));
        assert_eq!(full_screen(cx), Some(true), "a page refresh keeps it");

        window
            .update(cx, |_, window, _| window.remove_window())
            .unwrap();
        cx.run_until_parked();
        cx.update(super::sync_full_screen);
        assert_eq!(
            full_screen(cx),
            Some(false),
            "the full screen window gone: Enter, not a stale Exit"
        );
    }

    #[test]
    fn paste_and_match_style_is_distinct_from_paste() {
        use videorc_app_core::desktop::menu::MenuRole;
        let paste_name = match super::role_item(MenuRole::Paste) {
            super::RoleItem::Os(action, _) | super::RoleItem::Action(action) => action.name(),
            super::RoleItem::Services => panic!("Paste cannot be Services"),
        };
        let match_style_name = match super::role_item(MenuRole::PasteAndMatchStyle) {
            super::RoleItem::Os(action, _) | super::RoleItem::Action(action) => action.name(),
            super::RoleItem::Services => panic!("PasteAndMatchStyle cannot be Services"),
        };
        assert_ne!(
            paste_name, match_style_name,
            "PasteAndMatchStyle must use a distinct action so its Option+Shift+Cmd+V chord does not collide with Paste"
        );
    }
}
