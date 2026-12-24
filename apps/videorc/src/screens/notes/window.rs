//! The Notes window (`openNotesWindow`): ⇧⌘N, WindowFrame, teleprompter
//! textarea, text size, Keep on top, and the capture-hidden footer.

use gpui::{
    App, AppContext, Context, FocusHandle, Focusable, Global, Role, Subscription, Window,
    WindowHandle, div, prelude::*, px,
};
use gpui_base::input::{Escape, InputEvent};
use videorc_app_core::desktop::capture_protection::{ProtectionResult, WindowRole};
#[cfg(target_os = "linux")]
use videorc_app_core::desktop::linux::capture_exclusion::{Exclusion, InItsPlace};
use videorc_app_core::notes::{
    self, ARIA_LABEL, CAPTURE_EXPOSED_BODY, CAPTURE_EXPOSED_BODY_LINUX, CAPTURE_EXPOSED_TITLE,
    CHECKING_CAPTURE, FontScale, HIDDEN_BY_BLACK_BOX, HIDDEN_BY_BLACK_BOX_WHY, HIDDEN_FROM_CAPTURE,
    LOAD_FAILED, PLACEHOLDER, PLAY, PLAY_EMPTY, PinError, RETRY, SAVE_FAILED, SaveState, TEXT_SIZE,
    VISIBLE_IN_CAPTURE, WINDOW_NAME,
};
use videorc_kit::{
    alert::{Alert, AlertVariant},
    button::{Button, ButtonSize, ButtonVariant},
    icon::{IconName, icon},
    label::static_text,
    pin_window_button::PinWindowButton,
    segmented_control::{Segment, SegmentedControl},
    status_bar::StatusBar,
    textarea::{Textarea, TextareaState},
    theme::{self, FONT, hsla},
    tooltip::tooltip,
    window,
    window_frame::{WindowFrame, WindowHeader},
};

use super::frame::{DEFAULT_HEIGHT, DEFAULT_WIDTH, MIN_HEIGHT, MIN_WIDTH, NotesFrame};
use super::play::{self, Play, PlayNotes};
use crate::app::hide::{HideFromStream, when_armed};
use crate::app::menus::ToggleNotes;
use crate::platform;
#[cfg(target_os = "linux")]
use crate::platform::linux::hide_window::{HiddenWindow, finish as finish_hiding};

/// The one window, its frame file, and whether the quit is closing it.
struct Open {
    frame: NotesFrame,
    app_id: &'static str,
    window: Option<WindowHandle<Notes>>,
    quitting: bool,
    /// The caret when it was last closed, or the line being read. Kept until
    /// the app quits.
    place: usize,
    /// The desktop is getting ready to hide it (Linux); it opens after that.
    /// Which opening this is: one that was called off must not finish another.
    opening: Option<u32>,
    #[cfg(target_os = "linux")]
    openings: u32,
    #[cfg(target_os = "linux")]
    hiding: Option<HiddenWindow>,
    #[cfg(debug_assertions)]
    last_flushed_text: Option<String>,
    #[cfg(debug_assertions)]
    flush_count: u64,
}

impl Global for Open {}

/// The window's menu command and reopen-at-launch. Call once the main
/// window is up.
pub fn install(cx: &mut App, frame: NotesFrame, app_id: &'static str) {
    let reopens = frame.reopens();
    cx.set_global(Open {
        frame,
        app_id,
        window: None,
        quitting: false,
        place: 0,
        opening: None,
        #[cfg(target_os = "linux")]
        openings: 0,
        #[cfg(target_os = "linux")]
        hiding: None,
        #[cfg(debug_assertions)]
        last_flushed_text: None,
        #[cfg(debug_assertions)]
        flush_count: 0,
    });
    play::bind_keys(cx);
    cx.on_action(|_: &ToggleNotes, cx| cx.defer(toggle));
    cx.on_window_closed(|cx, id| {
        let open = cx.global_mut::<Open>();
        if open.window.is_some_and(|window| window.window_id() == id) {
            open.window = None;
            #[cfg(target_os = "linux")]
            drop(open.hiding.take());
            open.frame.closed(open.quitting);
        }
    })
    .detach();
    cx.on_app_quit(|cx| {
        let window = {
            let open = cx.global_mut::<Open>();
            // One that is still opening doesn't any more.
            open.opening = None;
            let first = !std::mem::replace(&mut open.quitting, true);
            if open.window.is_some() && first {
                open.frame.closed(true);
                open.window
            } else {
                None
            }
        };
        if let Some(window) = window {
            let _ = window.update(cx, |this, _, cx| this.flush_save(cx));
        }
        #[cfg(target_os = "linux")]
        let hiding = cx.global_mut::<Open>().hiding.take();
        // The desktop gets back what hiding Notes put there.
        #[cfg(target_os = "linux")]
        let finished = cx.background_spawn(async move { finish_hiding(hiding) });
        async move {
            #[cfg(target_os = "linux")]
            finished.await;
        }
    })
    .detach();
    if reopens {
        show(cx);
    }
}

#[cfg(debug_assertions)]
pub fn smoke_flush_state(cx: &App) -> serde_json::Value {
    let (last_flushed_text, flush_count) = cx
        .try_global::<Open>()
        .map(|open| (open.last_flushed_text.clone(), open.flush_count))
        .unwrap_or((None, 0));
    serde_json::json!({
        "lastFlushedText": last_flushed_text,
        "flushCount": flush_count,
    })
}

#[cfg(debug_assertions)]
pub fn smoke_reset_flush_state(cx: &mut App) {
    if cx.has_global::<Open>() {
        let open = cx.global_mut::<Open>();
        open.last_flushed_text = None;
        open.flush_count = 0;
    }
}

const NOTES_NOT_LOADED: &str =
    "Notes couldn't load its text. Ask the streamer to press Retry in the Notes window.";

/// Plan 266 M8: an agent reads Notes, appends a line, or replaces the text.
/// The open window's text changes as typing would (and is saved); with the
/// window closed, the file. Answers the text as it now is.
pub fn agent_notes(
    append: Option<String>,
    replace: Option<String>,
    cx: &mut App,
) -> Result<String, String> {
    let Some(open) = cx.try_global::<Open>() else {
        return Err("Notes isn't available in this copy of Videorc.".to_string());
    };
    let next_text = |current: &str| -> Option<String> {
        if let Some(text) = &replace {
            return Some(notes::clamp_text(text));
        }
        let line = append.as_ref()?;
        let joined = if current.is_empty() || current.ends_with('\n') {
            format!("{current}{line}")
        } else {
            format!("{current}\n{line}")
        };
        Some(notes::clamp_text(&joined))
    };
    if let Some(window) = open.window {
        return window
            .update(cx, |this, window, cx| {
                // Review #3155 (16): after a failed load the window holds no
                // text of the file; reading or writing it would answer the
                // wrong words or hide the file behind the agent's.
                if this.load_failed {
                    return Err(NOTES_NOT_LOADED.to_string());
                }
                let current = this.text.read(cx).value().to_string();
                let Some(next) = next_text(&current) else {
                    return Ok(current);
                };
                this.replace_text(next.clone(), window, cx);
                this.flush_save(cx);
                match this.save {
                    SaveState::Failed => Err(SAVE_FAILED.to_string()),
                    _ => Ok(next),
                }
            })
            .unwrap_or_else(|_| Err("Notes went away.".to_string()));
    }
    let prefs = open.frame.prefs();
    let (current, scale) = notes::view::load(&prefs)?;
    let Some(next) = next_text(&current) else {
        return Ok(current);
    };
    notes::view::save(&prefs, &next, scale)?;
    super::phone::publish_editor_now(&next, scale, cx);
    Ok(next)
}

/// Open, or about to be.
pub fn is_opening_or_open(cx: &App) -> bool {
    cx.try_global::<Open>()
        .is_some_and(|open| open.opening.is_some() || open.window.is_some())
}

/// The open window's view, for the smoke window commands.
pub fn view(cx: &App) -> Option<WindowHandle<Notes>> {
    cx.try_global::<Open>().and_then(|open| open.window)
}

/// The open window, for the smoke driver; `None` while it is closed.
pub fn handle(cx: &App) -> Option<gpui::AnyWindowHandle> {
    cx.try_global::<Open>()
        .and_then(|open| open.window)
        .map(Into::into)
}

pub fn toggle(cx: &mut App) {
    if !crate::app::menus::window_enabled(videorc_app_core::desktop::menu::WindowId::Notes) {
        return;
    }
    crate::app::exit::ExitGuard::show_main_window(cx);
    let open = cx.global::<Open>().window;
    match open {
        Some(window) => {
            let _ = window.update(cx, |this, window, cx| {
                this.closing(window, cx);
                window.remove_window();
            });
        }
        // Pressed again before it came up: it stays closed.
        None if cx.global::<Open>().opening.is_some() => {
            let open = cx.global_mut::<Open>();
            open.opening = None;
            #[cfg(target_os = "linux")]
            drop(open.hiding.take());
        }
        None => show(cx),
    }
}

pub fn show(cx: &mut App) {
    let open = cx.global::<Open>().window;
    if let Some(window) = open {
        // A window still waiting for the capture's answer comes up by itself.
        let _ = window.update(cx, |notes, window, _| {
            if notes.revealed {
                window.activate_window();
            }
        });
        return;
    }
    #[cfg(target_os = "linux")]
    hide_then_open(cx);
    #[cfg(not(target_os = "linux"))]
    open_window(cx);
}

/// Notes has to be hidden from its first frame: the desktop is asked first,
/// off this thread, and the window opens as soon as it is ready (or says it
/// can't). A desktop that takes longer than [`OPEN_ANYWAY`] is not waited for.
#[cfg(target_os = "linux")]
fn hide_then_open(cx: &mut App) {
    use videorc_app_core::desktop::linux::capture_exclusion::OwnWindow;

    let open = cx.global_mut::<Open>();
    if open.opening.is_some() {
        return;
    }
    if crate::app::hide::notes_exclusion_withheld(WindowRole::Notes) {
        return open_window(cx);
    }
    let hiding = HiddenWindow::prepare(OwnWindow {
        pid: std::process::id(),
        app_id: open.app_id.to_string(),
        title: WINDOW_NAME.to_string(),
    });
    let mut state = hiding.state();
    open.openings += 1;
    let this = open.openings;
    open.opening = Some(this);
    open.hiding = Some(hiding);
    cx.spawn(async move |cx| {
        let timeout = cx.background_executor().timer(OPEN_ANYWAY);
        tokio::select! {
            _ = state.wait_for(|now| *now != Exclusion::Preparing) => {}
            () = timeout => {}
        }
        let window = cx.update(|cx| {
            // Not when it was called off meanwhile, or the app quits.
            let open = cx.global_mut::<Open>();
            if open.opening != Some(this) {
                return None;
            }
            open.opening = None;
            open_window(cx);
            let open = cx.global_mut::<Open>();
            if open.window.is_none() {
                drop(open.hiding.take());
            }
            open.window
        });
        let Some(window) = window else {
            return;
        };
        loop {
            let now = *state.borrow_and_update();
            let told = window.update(cx, |notes, window, cx| notes.desktop_says(now, window, cx));
            if told.is_err() {
                return;
            }
            if state.changed().await.is_err() {
                break;
            }
        }
        // Nobody watches any more, so nobody can say it is hidden.
        let _ = window.update(cx, |notes, window, cx| {
            notes.desktop_says(Exclusion::Exposed, window, cx)
        });
    })
    .detach();
}

#[cfg(target_os = "linux")]
const OPEN_ANYWAY: std::time::Duration = std::time::Duration::from_millis(1500);

fn open_window(cx: &mut App) {
    let (frame, app_id) = {
        let open = cx.global::<Open>();
        (open.frame.clone(), open.app_id)
    };
    let (bounds, min_size) = crate::app::frames::clamp_opening_bounds(
        frame.opening(cx),
        (DEFAULT_WIDTH, DEFAULT_HEIGHT),
        (f64::from(MIN_WIDTH), f64::from(MIN_HEIGHT)),
        cx,
    );
    let mut options = window::options(WINDOW_NAME, bounds);
    options.window_min_size = Some(min_size);
    options.app_id = Some(app_id.into());
    // Notes is read while another app is in front: GPUI would halve its frames
    // then. It draws only while its text moves, and never over 60 a second.
    options.inactive_frame_interval = None;
    // On a Mac, Videorc's own capture leaves Notes out by its window number,
    // which exists only once the window does: open it off screen, and show it
    // when the capture knows it.
    options.show = !OPENS_OFF_SCREEN;
    options.focus = !OPENS_OFF_SCREEN;
    let opened = cx.open_window(options, move |window, cx| {
        crate::platform::install_title_bar_appearance_sync(window, cx);
        cx.new(|cx| Notes::new(frame, window, cx))
    });
    match opened {
        Ok(window) => {
            cx.global_mut::<Open>().window = Some(window);
            if OPENS_OFF_SCREEN {
                reveal_when_armed(window, cx);
            }
        }
        Err(error) => eprintln!("[videorc-app] Notes did not open: {error:#}"),
    }
    crate::app::remote_keys::report(cx);
}

/// Whether Notes waits off screen until Videorc's capture leaves it out.
/// Windows' content protection works at once; Linux has nothing to wait for.
const OPENS_OFF_SCREEN: bool = cfg!(target_os = "macos");

fn reveal_when_armed(window: WindowHandle<Notes>, cx: &mut App) {
    let _ = window.update(cx, |_, native, cx| {
        when_armed(native, cx, move |armed, cx| {
            // Closed meanwhile: nothing to show.
            let _ = window.update(cx, |notes, window, cx| notes.reveal(armed, window, cx));
        });
    });
}

pub struct Notes {
    pub(super) frame: NotesFrame,
    pub(super) text: gpui::Entity<TextareaState>,
    pub(super) scale: FontScale,
    save: SaveState,
    pub(super) load_failed: bool,
    pub(super) capture_protected: bool,
    /// The system took the window's own protection when it was made.
    system_protected: bool,
    /// The desktop hasn't answered yet: neither hidden nor exposed is said.
    checking: bool,
    /// Hidden, with a black box in its place in the recording.
    black_box: bool,
    /// On screen, or allowed there ([`OPENS_OFF_SCREEN`]).
    revealed: bool,
    /// The text plays (plan 281) instead of being edited.
    pub(super) play: Option<Play>,
    /// Said yes to playing in a window the system can't hide, this run.
    pub(super) exposure_accepted: bool,
    pub(super) pinned: bool,
    pin_error: Option<PinError>,
    #[cfg(debug_assertions)]
    smoke_force_save_failure: bool,
    focus: FocusHandle,
    _tab_focus: Subscription,
    _bounds: Subscription,
    _text: Subscription,
}

impl Notes {
    pub(super) fn new(frame: NotesFrame, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let prefs = frame.prefs();
        let (loaded_text, scale, load_failed) = match notes::load(&prefs) {
            Ok((text, scale)) => (text, scale, false),
            Err(_) => (String::new(), FontScale::default(), true),
        };
        let pinned = frame.always_on_top();
        let pin_error = match platform::current().set_keep_on_top(window, pinned) {
            Ok(()) => None,
            Err(_) if pinned => Some(pin_error_for_platform()),
            Err(_) => None,
        };
        let text = cx.new(|cx| {
            let mut state = TextareaState::new(window, cx)
                .placeholder(PLACEHOLDER)
                .default_value(loaded_text);
            if load_failed {
                state.set_disabled(true, cx);
            }
            let text = state.value();
            let mut place = cx.try_global::<Open>().map_or(0, |open| open.place);
            place = place.min(text.len());
            while !text.is_char_boundary(place) {
                place -= 1;
            }
            state.set_selected_range(place..place, cx);
            state
        });
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        frame.moved(window);
        let bounds = cx.observe_window_bounds(window, {
            let frame = frame.clone();
            move |_, window, _| frame.moved(window)
        });
        let this = cx.entity().downgrade();
        window.on_window_should_close(cx, move |window, cx| {
            let _ = this.update(cx, |notes, cx| notes.closing(window, cx));
            true
        });
        let text_sub = cx.subscribe_in(
            &text,
            window,
            |this, state, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::Change) {
                    this.played_text_changed(window, cx);
                    let value = notes::clamp_text(&state.read(cx).value());
                    this.queue_save(value, cx);
                }
                if matches!(event, InputEvent::Blur) {
                    this.flush_save(cx);
                }
            },
        );
        let capture = HideFromStream::apply(window, WindowRole::Notes, true, cx);
        let capture_protected = matches!(
            capture,
            ProtectionResult::Protected | ProtectionResult::AlreadyProtected
        );
        Self {
            _tab_focus: crate::app::tab_focus::install(window, cx),
            frame,
            text,
            scale,
            save: if load_failed {
                SaveState::Failed
            } else {
                SaveState::Saved
            },
            load_failed,
            capture_protected,
            system_protected: capture_protected,
            #[cfg(target_os = "linux")]
            // Only once the desktop is ready. Opened without waiting for it, this
            // can show, and says so.
            checking: cx.try_global::<Open>().is_some_and(|open| {
                open.hiding
                    .as_ref()
                    .is_some_and(|hiding| *hiding.state().borrow() == Exclusion::Ready)
            }),
            #[cfg(not(target_os = "linux"))]
            checking: false,
            black_box: false,
            revealed: !OPENS_OFF_SCREEN,
            play: None,
            exposure_accepted: false,
            pinned,
            pin_error,
            #[cfg(debug_assertions)]
            smoke_force_save_failure: false,
            focus,
            _bounds: bounds,
            _text: text_sub,
        }
    }

    /// The window comes on screen. Without the capture's word that it leaves
    /// Notes out, the red alert replaces the footer's promise until it does.
    fn reveal(&mut self, armed: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.capture_protected = self.system_protected && armed;
        if !self.revealed {
            self.revealed = true;
            // The capture smoke's test picture covers every normal window:
            // Notes has to come up above it from its first frame.
            #[cfg(debug_assertions)]
            if smoke_marker().is_some() {
                let above = platform::SmokeWindowLevel::ScreenSaver;
                let _ = platform::current().raise_window(window, above);
            }
            window.activate_window();
        }
        self.refresh_controls(window, cx);
        cx.notify();
    }

    /// What the desktop says about this window in a recording (Linux).
    #[cfg(target_os = "linux")]
    fn desktop_says(&mut self, now: Exclusion, window: &mut Window, cx: &mut Context<Self>) {
        // Said to be exposed once, it is until the desktop says hidden.
        self.checking &= now == Exclusion::Ready;
        self.capture_protected = matches!(now, Exclusion::Hidden(_));
        self.black_box = now == Exclusion::Hidden(InItsPlace::BlackBox);
        self.protection_changed(window, cx);
        cx.notify();
    }

    /// The status bar's word on recordings, here and while playing.
    pub(super) fn capture_words(&self) -> &'static str {
        match (self.capture_protected, self.black_box, self.checking) {
            (true, false, _) => HIDDEN_FROM_CAPTURE,
            (true, true, _) => HIDDEN_BY_BLACK_BOX,
            (false, _, true) => CHECKING_CAPTURE,
            (false, _, false) => VISIBLE_IN_CAPTURE,
        }
    }

    /// Why a black box, for that word's tooltip.
    pub(super) fn capture_tooltip(&self) -> Option<&'static str> {
        (self.capture_protected && self.black_box).then_some(HIDDEN_BY_BLACK_BOX_WHY)
    }

    /// The red note: Notes can show in a recording.
    pub(super) fn exposed_alert(&self, id: &'static str, border: gpui::Hsla) -> gpui::Div {
        let body = if cfg!(target_os = "linux") {
            CAPTURE_EXPOSED_BODY_LINUX
        } else {
            CAPTURE_EXPOSED_BODY
        };
        div()
            .flex_none()
            .w_full()
            .p(px(8.))
            .border_t_1()
            .border_color(border)
            .child(
                Alert::new(id)
                    .variant(AlertVariant::Destructive)
                    .title(CAPTURE_EXPOSED_TITLE)
                    .description(static_text(body)),
            )
    }

    pub(super) fn is_exposed(&self) -> bool {
        !self.capture_protected && !self.checking
    }

    fn queue_save(&mut self, value: String, cx: &mut Context<Self>) {
        if self.load_failed {
            return;
        }
        #[cfg(debug_assertions)]
        if self.smoke_force_save_failure {
            self.save = SaveState::Failed;
            cx.notify();
            return;
        }
        let value = notes::clamp_text(&value);
        self.save = SaveState::Saving;
        cx.notify();
        match notes::save(&self.frame.prefs(), &value, self.scale) {
            Ok(()) => self.save = SaveState::Saved,
            Err(_) => self.save = SaveState::Failed,
        }
        if self.play.is_none() {
            super::phone::publish_editor(&value, self.scale, cx);
        }
        cx.notify();
    }

    /// The window is about to close: nothing typed is lost, nor the place.
    pub(super) fn closing(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let was_playing = self.play.is_some();
        self.apply_typed_pace(window, cx);
        self.flush_save(cx);
        if was_playing && !self.load_failed {
            let value = notes::clamp_text(&self.text.read(cx).value());
            super::phone::publish_editor_now(&value, self.scale, cx);
        }
        let place = self
            .played_place(window, cx)
            .unwrap_or_else(|| self.text.read(cx).cursor());
        if cx.has_global::<Open>() {
            cx.global_mut::<Open>().place = place;
        }
    }

    fn flush_save(&mut self, cx: &mut Context<Self>) {
        self.flush_play_settings();
        if self.load_failed {
            return;
        }
        let value = notes::clamp_text(&self.text.read(cx).value());
        #[cfg(debug_assertions)]
        if cx.has_global::<Open>() {
            let open = cx.global_mut::<Open>();
            open.last_flushed_text = Some(value.clone());
            open.flush_count = open.flush_count.saturating_add(1);
        }
        self.queue_save(value, cx);
    }

    /// Escape blurs the teleprompter textarea (Electron `notes-window.tsx`
    /// `onKeyDown` on `Escape`, P1038 / issue #2729). Blurring emits
    /// `InputEvent::Blur`, which flushes the save.
    fn blur_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let state = self.text.read(cx);
        let editor_focused =
            state.focus_handle(cx).is_focused(window) || state.has_selection_focus(window, cx);
        if should_blur_notes_editor(editor_focused) {
            window.blur(cx);
            cx.stop_propagation();
        }
    }

    fn retry_load(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match notes::load(&self.frame.prefs()) {
            Ok((text, scale)) => {
                self.scale = scale;
                self.load_failed = false;
                self.save = SaveState::Saved;
                self.text.update(cx, |state, cx| {
                    state.set_disabled(false, cx);
                    state.set_value(text.clone(), window, cx);
                });
                super::phone::publish_editor_now(&text, scale, cx);
            }
            Err(_) => {
                self.load_failed = true;
                self.save = SaveState::Failed;
            }
        }
        cx.notify();
    }

    fn retry_save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.flush_save(cx);
        if self.save != SaveState::Failed {
            self.text.read(cx).focus_handle(cx).focus(window, cx);
        }
    }

    /// The whole text, set by the app itself (an agent, a smoke). The editor
    /// says nothing about it, so the playing page is told here.
    pub(super) fn replace_text(
        &mut self,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.text
            .update(cx, |state, cx| state.set_value(text, window, cx));
        self.played_text_changed(window, cx);
    }

    pub(super) fn set_scale(&mut self, scale: FontScale, cx: &mut Context<Self>) {
        self.scale = scale;
        let value = notes::clamp_text(&self.text.read(cx).value());
        self.queue_save(value, cx);
    }

    /// `notes-window-parity-seed` (debug builds only): seeds unreachable Notes
    /// UI states (capture-exposed alert, load/save failure bars, pin errors)
    /// without altering OS capture protection.
    #[cfg(debug_assertions)]
    pub fn smoke_seed_parity(
        &mut self,
        params: &serde_json::Map<String, serde_json::Value>,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        if params.get("reset") == Some(&serde_json::Value::Bool(true)) {
            self.capture_protected = true;
            self.load_failed = false;
            self.save = SaveState::Saved;
            self.pin_error = None;
            self.smoke_force_save_failure = false;
            self.text
                .update(cx, |state, cx| state.set_disabled(false, cx));
        }
        if let Some(value) = params.get("captureProtected") {
            let Some(protected) = value.as_bool() else {
                return Err("notes-window-parity-seed: captureProtected must be a bool.".into());
            };
            self.capture_protected = protected;
            self.checking = false;
            self.black_box = params.get("blackBox") == Some(&serde_json::Value::Bool(true));
        }
        if let Some(value) = params.get("loadFailed") {
            let Some(failed) = value.as_bool() else {
                return Err("notes-window-parity-seed: loadFailed must be a bool.".into());
            };
            self.load_failed = failed;
            self.text
                .update(cx, |state, cx| state.set_disabled(failed, cx));
        }
        if let Some(value) = params.get("saveFailed") {
            let Some(failed) = value.as_bool() else {
                return Err("notes-window-parity-seed: saveFailed must be a bool.".into());
            };
            self.smoke_force_save_failure = failed;
            self.save = if failed {
                SaveState::Failed
            } else {
                SaveState::Saved
            };
        }
        if let Some(value) = params.get("pinError") {
            self.pin_error = match value {
                serde_json::Value::Null => None,
                serde_json::Value::String(kind) if kind == "failed" => Some(PinError::Failed),
                serde_json::Value::String(kind) if kind == "unavailable" => {
                    Some(PinError::Unavailable)
                }
                _ => {
                    return Err(
                        "notes-window-parity-seed: pinError must be \"failed\", \"unavailable\", or null."
                            .into(),
                    );
                }
            };
        }
        cx.notify();
        Ok(())
    }

    /// `notes-window-state`'s view half (Electron's `notesWindowState`).
    pub fn smoke_state(&self, window: &Window, cx: &App) -> serde_json::Value {
        serde_json::json!({
            "alwaysOnTop": self.pinned,
            "protected": self.capture_protected,
            "checking": self.checking,
            "blackBox": self.black_box,
            // On screen, or allowed there (a Mac opens Notes off screen).
            "revealed": self.revealed,
            "fontScale": self.scale.id(),
            "text": self.text.read(cx).value().to_string(),
            "windowId": platform::current().capture_window_id(window),
            "sharingType": smoke_sharing_type(window),
            "playing": self.play.is_some(),
        })
    }

    /// `notes-window-play`'s answer.
    pub fn smoke_play_state(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> serde_json::Value {
        match &self.play {
            Some(play) => play.smoke_state(window, cx),
            None => serde_json::json!({ "state": "editing" }),
        }
    }

    /// `notes-window-set-capture-protection {enabled}` (debug builds only): the window's OS sharing type, which is all
    /// it changes. The window's flag and its footer line stay as a normal run shows them; the window applies its
    /// protection again at every open (`Notes::new`), and the sweep restores it before it closes the window.
    #[cfg(debug_assertions)]
    pub fn smoke_set_capture_protection(
        &mut self,
        enabled: bool,
        window: &Window,
    ) -> Result<(), String> {
        platform::current()
            .set_hidden_from_capture(window, enabled)
            .map(|_| ())
            .map_err(|error| format!("notes-window-set-capture-protection: {error}"))
    }

    /// `notes-window-save-document {text?, fontScale?}`: the text and size
    /// set in the window as typing and the size control would, then saved.
    /// A failed save is the answer's error, as Electron's throws.
    pub fn smoke_save_document(
        &mut self,
        text: Option<String>,
        scale: Option<FontScale>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        if self.load_failed {
            return Err("notes-window-save-document: Notes did not load.".to_string());
        }
        if let Some(scale) = scale {
            self.scale = scale;
        }
        if let Some(text) = text {
            let text = notes::clamp_text(&text);
            self.replace_text(text, window, cx);
        }
        self.flush_save(cx);
        match self.save {
            SaveState::Failed => Err("notes-window-save-document: the save failed.".to_string()),
            _ => Ok(()),
        }
    }

    pub(super) fn set_pinned(&mut self, pinned: bool, window: &Window, cx: &mut Context<Self>) {
        let previous = self.pinned;
        self.pinned = pinned;
        self.pin_error = None;
        match platform::current().set_keep_on_top(window, pinned) {
            Ok(()) => {
                self.frame.set_always_on_top(pinned);
            }
            Err(_) => {
                self.pinned = previous;
                self.pin_error = Some(pin_error_for_platform());
            }
        }
        cx.notify();
    }
}

/// Whether an `Escape` action bubbling out of the Notes editor should blur it.
/// Only blurs while the textarea owns focus so unrelated controls or modals are
/// unaffected.
fn should_blur_notes_editor(editor_focused: bool) -> bool {
    editor_focused
}

/// Debug builds: `smoke:notes-capture` paints the whole Notes body in the
/// window's marker colour from its first frame, so one frame of it in a
/// recording is found.
#[cfg(debug_assertions)]
pub const SMOKE_MARKER_ENV: &str = "VIDEORC_NOTES_SMOKE_MARKER";

#[cfg(debug_assertions)]
fn smoke_marker() -> Option<gpui::Rgba> {
    std::env::var(SMOKE_MARKER_ENV)
        .is_ok_and(|value| value == "1")
        .then(|| gpui::Rgba::try_from(WindowRole::Notes.smoke_marker()).ok())
        .flatten()
}

/// The teleprompter area: the editor, then a cover over it that asks for the
/// arrow. The window is hidden from capture but the pointer is not, so an
/// I-beam (or the Option crosshair) over "empty" space would show viewers that
/// notes are there (Electron's `cursor-default` on the Notes textarea). The
/// cover is painted after the editor, so its arrow wins over the editor's
/// cursor; its hitbox does not block the mouse, so clicks, drag-select,
/// right-click and scroll still reach the editor, and the keyboard is
/// untouched.
fn notes_body(editor: Textarea) -> gpui::Div {
    div()
        .relative()
        .flex_1()
        .min_h(px(0.))
        .px(px(22.))
        .py(px(20.))
        .child(editor)
        .child(div().absolute().inset_0().cursor_default())
}

/// Electron's unavailable vs failed: platforms without Keep on top are
/// unavailable; a platform that tried and failed is failed.
fn pin_error_for_platform() -> PinError {
    if cfg!(target_os = "macos") {
        PinError::Failed
    } else {
        PinError::Unavailable
    }
}

/// `NSWindow.sharingType` as it is now (debug builds on a Mac).
fn smoke_sharing_type(window: &Window) -> Option<&'static str> {
    #[cfg(all(debug_assertions, target_os = "macos"))]
    return crate::platform::macos::window_sharing_type(window);
    #[cfg(not(all(debug_assertions, target_os = "macos")))]
    {
        let _ = window;
        None
    }
}

use crate::app::tab_focus::TabRoot as _;

/// The word on recordings in a status bar, with why as its tooltip.
pub(super) fn capture_line(
    id: &'static str,
    words: &'static str,
    why: Option<&'static str>,
) -> gpui::Stateful<gpui::Div> {
    let line = div()
        .id(id)
        .min_w(px(0.))
        .overflow_hidden()
        .whitespace_nowrap()
        .child(static_text(words));
    match why {
        Some(why) => line.tooltip(tooltip(why)),
        None => line,
    }
}

impl Render for Notes {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.play.is_some() {
            let play = self.render_play(window, cx);
            return div()
                .size_full()
                .tab_root(cx)
                .child(WindowFrame::new().child(play))
                .into_any_element();
        }
        let t = theme::resolve(None, window, cx);
        let mac = cfg!(target_os = "macos");
        let scale = self.scale;
        let count = notes::word_count(&self.text.read(cx).value());
        let empty = count == 0;
        let words = notes::words_label(count);
        let save_words = self.save.words();
        let pinned = self.pinned;
        let pin_error = self.pin_error;
        let this = cx.entity().downgrade();
        let text_size = scale.px();

        // The footer's words reach the accessibility tree: the count and the capture line as text (a plain string has no
        // node), the save state as a status (its name is its words, and a change of it is announced).
        let mut status = StatusBar::new().leading(div().child(static_text(words)));
        if !self.load_failed {
            status = status.leading(
                div()
                    .id("notes-save-state")
                    .role(Role::Status)
                    .aria_label(save_words)
                    .child(save_words),
            );
        }
        if !self.is_exposed() {
            status = status.leading(capture_line(
                "notes-capture",
                self.capture_words(),
                self.capture_tooltip(),
            ));
        }
        status = status
            .child(
                SegmentedControl::new("notes-text-size")
                    .small(true)
                    .manual(true)
                    .accessibility_label(TEXT_SIZE)
                    .value(Some(scale.id()))
                    .option(
                        Segment::new(FontScale::Sm.id(), FontScale::Sm.label())
                            .tooltip(FontScale::Sm.aria_label()),
                    )
                    .option(
                        Segment::new(FontScale::Md.id(), FontScale::Md.label())
                            .tooltip(FontScale::Md.aria_label()),
                    )
                    .option(
                        Segment::new(FontScale::Lg.id(), FontScale::Lg.label())
                            .tooltip(FontScale::Lg.aria_label()),
                    )
                    .option(
                        Segment::new(FontScale::Xl.id(), FontScale::Xl.letter())
                            .tooltip(FontScale::Xl.aria_label()),
                    )
                    .on_change({
                        let this = this.clone();
                        move |value, _, app| {
                            if let Some(scale) = FontScale::parse(value.as_ref()) {
                                let _ = this.update(app, |this, cx| {
                                    this.set_scale(scale, cx);
                                });
                            }
                        }
                    }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .children(pin_error.map(|error| {
                        div()
                            .id("notes-pin-error")
                            .role(Role::Status)
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .text_size(px(11.))
                            .text_color(hsla(t.foreground))
                            .child(icon(IconName::XCircleFill, 12., hsla(t.destructive)))
                            .child(static_text(error.words()))
                    }))
                    .child(
                        PinWindowButton::new("notes-keep-on-top")
                            .status_bar()
                            .pinned(pinned)
                            .on_pinned_change({
                                let this = this.clone();
                                move |next, _, window, app| {
                                    let _ = this.update(app, |this, cx| {
                                        this.set_pinned(next, window, cx);
                                    });
                                }
                            }),
                    ),
            );

        let mut root = div()
            .size_full()
            .flex()
            .flex_col()
            .track_focus(&self.focus)
            .key_context(play::EDIT_CONTEXT)
            .on_action(cx.listener(|this, _: &PlayNotes, window, cx| this.play(window, cx)))
            .font_family(FONT);
        #[cfg(debug_assertions)]
        if let Some(marker) = smoke_marker() {
            root = root.bg(marker);
        }
        root = root
            .child(crate::app::titlebar::wrap_header(
                WindowHeader::new(WINDOW_NAME).mac(mac).child(
                    crate::app::titlebar::stop_double_click(
                        Button::new("notes-play")
                            .label(PLAY)
                            .icon(IconName::PlayFill)
                            .disabled(self.load_failed || empty)
                            .tooltip_with_action(if empty { PLAY_EMPTY } else { PLAY }, &PlayNotes)
                            .on_click(cx.listener(|this, _, window, cx| this.play(window, cx))),
                    ),
                ),
            ))
            .child(
                notes_body(
                    Textarea::new("notes-body", &self.text)
                        .plain(true)
                        .disabled(self.load_failed)
                        .text_size(px(text_size))
                        .accessibility_label(ARIA_LABEL)
                        .ground(t.glass_solid),
                )
                .on_action(cx.listener(|this, _: &Escape, window, cx| {
                    this.blur_editor(window, cx);
                })),
            );

        if self.is_exposed() {
            root = root.child(self.exposed_alert("notes-capture-exposed", hsla(t.border)));
        }
        if self.load_failed {
            root = root.child(
                div()
                    .id("notes-load-error")
                    .role(Role::Status)
                    .flex_none()
                    .w_full()
                    .px(px(12.))
                    .py(px(4.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .border_t_1()
                    .border_color(hsla(t.border))
                    .child(icon(IconName::XCircleFill, 14., hsla(t.destructive)))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .text_size(px(12.))
                            .child(static_text(LOAD_FAILED)),
                    )
                    .child(
                        Button::new("notes-load-retry")
                            .label(RETRY)
                            .variant(ButtonVariant::Outline)
                            .size(ButtonSize::Xs)
                            .on_click(
                                cx.listener(|this, _, window, cx| this.retry_load(window, cx)),
                            ),
                    ),
            );
        }
        if self.save == SaveState::Failed && !self.load_failed {
            root = root.child(
                div()
                    .id("notes-save-error")
                    .role(Role::Status)
                    .flex_none()
                    .w_full()
                    .px(px(12.))
                    .py(px(4.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .border_t_1()
                    .border_color(hsla(t.border))
                    .child(icon(IconName::XCircleFill, 14., hsla(t.destructive)))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .text_size(px(12.))
                            .child(static_text(SAVE_FAILED)),
                    )
                    .child(
                        Button::new("notes-save-retry")
                            .label(RETRY)
                            .variant(ButtonVariant::Outline)
                            .size(ButtonSize::Xs)
                            .on_click(
                                cx.listener(|this, _, window, cx| this.retry_save(window, cx)),
                            ),
                    ),
            );
        }

        div()
            .size_full()
            .tab_root(cx)
            .child(WindowFrame::new().child(root.child(status)))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Action, KeyBinding, KeyContext, Keymap, Keystroke};

    #[test]
    fn notes_editor_escape_blurs_only_when_focused() {
        assert!(should_blur_notes_editor(true));
        assert!(!should_blur_notes_editor(false));
    }

    #[test]
    fn escape_action_is_dispatched_in_input_context_without_affecting_other_contexts() {
        let mut keymap = Keymap::default();
        keymap.add_bindings([KeyBinding::new("escape", Escape, Some("Input"))]);

        let (in_editor, _) = keymap.bindings_for_input(
            &[Keystroke::parse("escape").unwrap()],
            &[KeyContext::parse("TabRoot Input").unwrap()],
        );
        assert_eq!(in_editor[0].action().name(), Escape.name());

        let (outside_editor, _) = keymap.bindings_for_input(
            &[Keystroke::parse("escape").unwrap()],
            &[KeyContext::parse("TabRoot").unwrap()],
        );
        assert!(
            outside_editor.is_empty(),
            "Escape outside Input must stay free for dialogs and modals"
        );
    }

    struct Body {
        state: gpui::Entity<TextareaState>,
        covered: bool,
    }

    impl Render for Body {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let editor = Textarea::new("notes-body", &self.state).plain(true);
            let body = if self.covered {
                notes_body(editor)
            } else {
                div()
                    .flex_1()
                    .min_h(px(0.))
                    .px(px(22.))
                    .py(px(20.))
                    .child(editor)
            };
            div().size_full().flex().flex_col().child(body)
        }
    }

    fn mount(
        cx: &mut gpui::TestAppContext,
        covered: bool,
    ) -> (gpui::Entity<TextareaState>, &mut gpui::VisualTestContext) {
        cx.update(|cx| {
            gpui_base::LayoutDirection::Ltr.set_global(cx);
            gpui_base::init(cx);
        });
        let (view, window) = cx.add_window_view(|window, cx| {
            let state =
                cx.new(|cx| TextareaState::new(window, cx).default_value("Say hello to chat"));
            Body { state, covered }
        });
        // Without the pointer over it, the window never hands its cursor to
        // the platform and every test reads the platform's default arrow.
        window.simulate_pointer_over_window();
        window.run_until_parked();
        let state = view.read_with(window, |body, _| body.state.clone());
        (state, window)
    }

    /// Over the notes text (inside the padding, on the first line).
    fn over_text() -> gpui::Point<gpui::Pixels> {
        gpui::point(px(40.), px(28.))
    }

    #[gpui::test]
    fn notes_text_keeps_the_arrow_cursor(cx: &mut gpui::TestAppContext) {
        let (_, window) = mount(cx, true);
        window.simulate_mouse_move(over_text(), None, gpui::Modifiers::none());
        window.run_until_parked();
        assert_eq!(window.cursor_style(), gpui::CursorStyle::Arrow);

        // Option turns a multi-line editor's cursor into a crosshair; not here.
        window.simulate_mouse_move(over_text(), None, gpui::Modifiers::alt());
        window.run_until_parked();
        assert_eq!(window.cursor_style(), gpui::CursorStyle::Arrow);
    }

    #[gpui::test]
    fn bare_editor_shows_the_i_beam(cx: &mut gpui::TestAppContext) {
        // The control: without the cover the same editor asks for the I-beam,
        // so the arrow above is the cover's doing.
        let (_, window) = mount(cx, false);
        window.simulate_mouse_move(over_text(), None, gpui::Modifiers::none());
        window.run_until_parked();
        assert_eq!(window.cursor_style(), gpui::CursorStyle::IBeam);
    }

    #[gpui::test]
    fn notes_text_still_takes_clicks_and_typing_under_the_cover(cx: &mut gpui::TestAppContext) {
        let (state, window) = mount(cx, true);
        window.simulate_click(over_text(), gpui::Modifiers::none());
        window.run_until_parked();
        window.update(|window, cx| {
            assert!(
                state.read(cx).focus_handle(cx).is_focused(window),
                "a click through the cover focuses the editor"
            );
        });
        window.simulate_keystrokes("secondary-a");
        window.simulate_input("Wave");
        window.run_until_parked();
        state.read_with(window, |state, _| {
            assert_eq!(state.value().to_string(), "Wave");
        });
    }
}
