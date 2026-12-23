//! Notes playing its text (plan 281 S1): the same window, read-only, with the
//! text moving up past the reading marks.
//!
//! The rules are the core's (`notes::prompter`), the page is the kit's
//! (`prompter`). This holds the timer between them: it sleeps until the next
//! device pixel is due, asks the core how far the text moved, and changes the
//! picture only when it did. Paused, there is no timer.
//!
//! A step moves the text the window already painted (`sliding`) and draws
//! nothing again. The window is drawn about once a second, for the time left,
//! and the header, the buttons and the status are cached views of their own so
//! that draws only what changed.

use std::time::{Duration, Instant};

use gpui::{
    App, AppContext, Context, Entity, FocusHandle, Focusable, KeyBinding, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, Role, ScrollEvent, SharedString, StyleRefinement,
    Task, WeakEntity, Window, WindowVisibility, actions, div, prelude::*, px,
};
use videorc_app_core::notes::{
    self, BACK_LINE, EDIT, FASTER, FontScale, MOTION, MOTION_LINES, MOTION_SMOOTH, NOTES_CHANGED,
    PACE, PAUSE, PLAY, PLAY_AGAIN, PLAY_ANYWAY, PLAY_EXPOSED_BODY, PLAY_EXPOSED_TITLE, PLAY_NAME,
    SLOWER, TEXT_SIZE, WINDOW_NAME,
    prompter::{Motion, Move, Page, PlayState, Player, Settings},
};
use videorc_kit::{
    alert::Alert,
    button::{Button, ButtonSize, ButtonVariant},
    icon::IconName,
    label::static_text_with_id,
    pin_window_button::PinWindowButton,
    prompter::{Moved, PrompterState},
    segmented_control::{Segment, SegmentedControl},
    status_bar::StatusBar,
    tabular_nums::TabularNums as _,
    theme::{self, hsla},
    tokens::size,
    window_frame::WindowHeader,
};

use super::window::Notes;
use super::window::capture_line;

actions!(
    videorc_notes,
    [
        /// ⌘Enter in the editor.
        PlayNotes,
        PlayOrPause,
        LineBack,
        LineForward,
        ParagraphBack,
        ParagraphForward,
        PaceDown,
        PaceUp,
        ToTheTop,
        BackToEditing,
    ]
);

/// The play view's key context. The theme's plain D is off in it
/// (`app::menus`): mid-take it would light up the reader's face.
pub const PLAY_CONTEXT: &str = "NotesPlayer";
/// The page itself, inside it: Space is Play and Pause there, and presses the
/// button everywhere else.
const PAGE_CONTEXT: &str = "NotesPage";
/// The question before a text plays in a window that can't be hidden.
const ASK_CONTEXT: &str = "NotesPlayAsk";
/// The editor's side of the window, around its text field.
pub const EDIT_CONTEXT: &str = "NotesEditor";

pub fn bind_keys(cx: &mut App) {
    let play = Some(PLAY_CONTEXT);
    cx.bind_keys([
        KeyBinding::new(secondary!("enter"), PlayNotes, Some("NotesEditor > Input")),
        KeyBinding::new(secondary!("enter"), PlayNotes, Some(EDIT_CONTEXT)),
        KeyBinding::new("space", PlayOrPause, Some(PAGE_CONTEXT)),
        KeyBinding::new("up", LineBack, play),
        KeyBinding::new("down", LineForward, play),
        // Clickers send Page Up and Page Down, or the arrows.
        KeyBinding::new("pageup", ParagraphBack, play),
        KeyBinding::new("pagedown", ParagraphForward, play),
        KeyBinding::new("left", ParagraphBack, play),
        KeyBinding::new("right", ParagraphForward, play),
        KeyBinding::new("-", PaceDown, play),
        KeyBinding::new("=", PaceUp, play),
        KeyBinding::new("+", PaceUp, play),
        KeyBinding::new("shift-=", PaceUp, play),
        KeyBinding::new("home", ToTheTop, play),
        KeyBinding::new(secondary!("up"), ToTheTop, play),
        KeyBinding::new("escape", BackToEditing, play),
        KeyBinding::new("escape", BackToEditing, Some(ASK_CONTEXT)),
    ]);
}

/// Under this width the controls take two rows.
const WIDE: f32 = 600.0;
const CONTROLS_ROW: f32 = 44.0;
const PROGRESS: f32 = 2.0;
/// A press that moved less is a click.
const CLICK: f32 = 4.0;
/// A new pace is kept once the reader let go of the key.
const SETTINGS_REST: Duration = Duration::from_millis(500);
/// The most nodes a script is given to assistive technology in.
const SPOKEN_PARTS: usize = 500;

/// The play view's state, while it is up.
pub struct Play {
    page: Entity<PrompterState>,
    player: Player,
    words: f32,
    header: Entity<Header>,
    progress: Entity<Progress>,
    controls: Entity<Controls>,
    status: Entity<Status>,
    script: Entity<Script>,
    focus: FocusHandle,
    timer: Option<Task<()>>,
    /// Holds the display awake while the text moves.
    awake: Option<crate::app::sleep::Awake>,
    press: Option<Press>,
    /// The window can't be hidden and nobody said that is fine yet.
    asks_first: bool,
    note: Option<&'static str>,
    controls_at: Instant,
    /// Settings not on disk yet, and the wait before they are.
    unsaved: Option<Task<()>>,
}

struct Press {
    from: f32,
    last: f32,
    moved: bool,
}

/// What the buttons show, compared so they redraw only when one of these
/// changed.
#[derive(Clone, PartialEq)]
struct Shown {
    state: PlayState,
    wpm: u32,
    scale: FontScale,
    motion: Motion,
    wide: bool,
}

/// What the status bar says, compared the same way. The time left changes
/// every second, which is why the buttons aren't in here.
#[derive(Clone, PartialEq)]
struct Told {
    state: PlayState,
    note: Option<&'static str>,
    left: String,
    /// The word on recordings, and why.
    capture: &'static str,
    capture_why: Option<&'static str>,
    pinned: bool,
}

/// The script as assistive technology reads it: its paragraphs in order, as
/// they stand. A view of its own, so a step of the text doesn't build it again.
struct Script {
    text: SharedString,
}

impl Render for Script {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let parts = spoken_parts(&self.text);
        div()
            .size_full()
            .overflow_hidden()
            .children(parts.into_iter().enumerate().map(|(index, words)| {
                div()
                    .id(("notes-paragraph", index))
                    .role(Role::Paragraph)
                    .aria_label(words)
            }))
    }
}

/// The paragraphs with words in them, a very long script's several to a part.
fn spoken_parts(text: &str) -> Vec<String> {
    let lines: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    lines
        .chunks(lines.len().div_ceil(SPOKEN_PARTS).max(1))
        .map(|lines| lines.join("\n"))
        .collect()
}

struct Header {
    notes: WeakEntity<Notes>,
}

impl Render for Header {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let notes = self.notes.clone();
        // Edit sits where Play was: one place to go in and out.
        let edit = Button::new("notes-edit")
            .label(EDIT)
            .variant(ButtonVariant::Secondary)
            .tooltip_with_action(EDIT, &BackToEditing)
            .on_click(move |_, window, cx| {
                let _ = notes.update(cx, |notes, cx| notes.stop_playing(window, cx));
            });
        crate::app::titlebar::wrap_header(
            WindowHeader::new(WINDOW_NAME)
                .mac(cfg!(target_os = "macos"))
                .child(crate::app::titlebar::stop_double_click(edit)),
        )
    }
}

impl Play {
    pub fn new(
        text: String,
        caret: usize,
        scale: FontScale,
        settings: Settings,
        asks_first: bool,
        window: &mut Window,
        cx: &mut Context<Notes>,
    ) -> Self {
        let words = notes::prompter::spoken_words(&text);
        let start = notes::prompter::start_from(&text, caret);
        let text = SharedString::from(text);
        let script = cx.new(|_| Script { text: text.clone() });
        let page = cx.new(|_| PrompterState::new(text).slides_with(super::sliding::SLIDING));
        page.update(cx, |page, cx| {
            page.set_text_size(scale.px(), cx);
            page.set_place(start, window, cx);
        });
        let focus = cx.focus_handle().tab_stop(true);
        window.focus(&focus, cx);
        let notes = cx.entity().downgrade();
        Self {
            page,
            player: Player::new(settings),
            words,
            header: cx.new(|_| Header {
                notes: notes.clone(),
            }),
            progress: cx.new(|_| Progress(0)),
            controls: cx.new(|_| Controls {
                notes: notes.clone(),
                shown: None,
            }),
            status: cx.new(|_| Status { notes, told: None }),
            script,
            focus,
            timer: None,
            awake: None,
            press: None,
            asks_first,
            note: None,
            controls_at: Instant::now(),
            unsaved: None,
        }
    }

    pub fn settings(&self) -> Settings {
        self.player.settings()
    }

    fn page_now(&self, cx: &App) -> Option<Page> {
        let page = self.page.read(cx);
        Some(Page {
            line_height: page.line_height()?,
            words_per_line: page.words_per_line(self.words)?,
            to_next_step: page.to_next_step()?,
            step: page.step()?,
        })
    }

    /// For the smokes and the performance bench.
    pub fn smoke_state(&self, window: &mut Window, cx: &mut App) -> serde_json::Value {
        let page = self.page_now(cx);
        let (place, remaining, draws, paints) = self.page.update(cx, |state, _| {
            let (place, remaining) = (state.place(window), state.remaining(window));
            (place, remaining, state.draws(), state.paints())
        });
        serde_json::json!({
            "state": match self.player.state() {
                PlayState::Counting => "counting",
                PlayState::Playing => "playing",
                PlayState::Paused => "paused",
                PlayState::Ended => "ended",
            },
            "asksFirst": self.asks_first,
            "note": self.note,
            "wordsPerMinute": self.player.wpm(),
            "motion": self.player.motion().id(),
            "place": place,
            "remainingPx": remaining,
            "secondsLeft": page.map(|page| self.player.time_left(remaining, &page).as_secs_f32()),
            "draws": draws,
            // The rest of them moved what was painted.
            "paints": paints,
            "timerRuns": self.timer.is_some(),
        })
    }
}

impl Notes {
    /// Play: the text as it stands, from the caret's line, counted in.
    pub(super) fn play(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.play.is_some() || self.load_failed {
            return;
        }
        let editor = self.text.read(cx);
        let (text, caret) = (editor.value().to_string(), editor.cursor());
        if text.trim().is_empty() {
            return;
        }
        let settings = notes::prompter::load_settings(&self.frame.prefs(), cx.reduce_motion());
        // Windows and a Mac hide the window; where nothing can, say so before
        // the first time.
        let asks_first = !self.capture_protected && !self.exposure_accepted;
        let play = Play::new(text, caret, self.scale, settings, asks_first, window, cx);
        self.play = Some(play);
        if !asks_first {
            self.start_playing(window, cx);
        }
        self.refresh_controls(window, cx);
        cx.notify();
    }

    fn start_playing(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(play) = &mut self.play {
            play.asks_first = false;
            play.player.start(Instant::now());
        }
        self.run_timer(window, cx);
        self.sync_phone_play(window, cx, true);
    }

    /// Back to the editor, with the caret on the line that was being read.
    pub(super) fn stop_playing(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.flush_play_settings();
        let Some(play) = self.play.take() else {
            return;
        };
        let place = play.page.update(cx, |page, _| page.place(window));
        self.text.update(cx, |text, cx| {
            text.set_selected_range(place..place, cx);
        });
        if super::phone::is_enabled(cx) {
            let value = notes::clamp_text(&self.text.read(cx).value());
            super::phone::publish_editor_now(&value, self.scale, cx);
        }
        self.text.read(cx).focus_handle(cx).focus(window, cx);
        cx.notify();
    }

    /// Runs the timer while something moves, and only then.
    fn run_timer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(play) = &mut self.play else {
            return;
        };
        if !play.player.state().is_running() {
            play.awake = None;
            play.timer = None;
            self.refresh_controls(window, cx);
            return;
        }
        play.awake
            .get_or_insert_with(crate::app::sleep::Awake::hold);
        // A running one looks again soon enough by itself.
        play.timer.get_or_insert_with(|| {
            cx.spawn_in(window, async move |this, cx| {
                loop {
                    let again = this
                        .update_in(cx, |notes, window, cx| notes.play_tick(window, cx))
                        .ok()
                        .flatten();
                    let Some(again) = again else {
                        break;
                    };
                    cx.foreground_executor().timer(again).await;
                }
            })
        });
        self.refresh_controls(window, cx);
    }

    fn play_tick(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<Duration> {
        let play = self.play.as_mut()?;
        let now = Instant::now();
        let visible = window.visibility() != WindowVisibility::Hidden;
        let (before, count) = (play.player.state(), play.player.count(now));
        let page = play.page_now(cx);
        let tick = play.player.tick(page.as_ref(), visible, now);
        let moved = play.page.update(cx, |page, _| match tick.page {
            Move::None => Moved::default(),
            Move::By(by) => page.advance(by, window),
            Move::Line => page.step_rows(1, window),
        });
        if moved.at_end {
            play.player.end();
        }
        let state = play.player.state();
        if state != before || play.controls_at.elapsed() >= Duration::from_secs(1) {
            self.refresh_controls(window, cx);
        }
        // The count-in's number is this view's.
        if state != before || count.is_some() {
            cx.notify();
        }
        // A step moves the text already painted; the window is drawn again only
        // when that runs out, or for something else in it. So this comes last:
        // when anything above draws the window, that shows the step too.
        if moved.redraw
            && let Some(play) = &self.play
        {
            play.page.update(cx, |page, cx| {
                if !page.slide(&moved, window) {
                    cx.notify();
                }
            });
        }
        self.sync_phone_play(window, cx, state != before);
        let play = self.play.as_mut()?;
        if !play.player.state().is_running() {
            play.awake = None;
            play.timer = None;
            return None;
        }
        tick.again
    }

    pub(super) fn refresh_controls(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (scale, pinned) = (self.scale, self.pinned);
        let (capture, capture_why) = (self.capture_words(), self.capture_tooltip());
        let Some(play) = &mut self.play else {
            return;
        };
        play.controls_at = Instant::now();
        let page = play.page_now(cx);
        let (place, remaining, length) = play.page.update(cx, |state, _| {
            (
                state.place(window),
                state.remaining(window),
                state.text().trim_end().len(),
            )
        });
        let state = play.player.state();
        let progress = match state {
            PlayState::Ended => 1_000,
            _ => (place * 1_000 / length.max(1)) as u32,
        };
        let told = Told {
            state,
            note: play.note,
            left: page.map_or_else(String::new, |page| {
                notes::prompter::time_left_label(play.player.time_left(remaining, &page))
            }),
            capture,
            capture_why,
            pinned,
        };
        let shown = Shown {
            state,
            wpm: play.player.wpm(),
            scale,
            motion: play.player.motion(),
            wide: f32::from(window.viewport_size().width) >= WIDE,
        };
        play.progress.update(cx, |line, cx| {
            if line.0 != progress {
                line.0 = progress;
                cx.notify();
            }
        });
        play.status.update(cx, |status, cx| {
            if status.told.as_ref() != Some(&told) {
                status.told = Some(told);
                cx.notify();
            }
        });
        play.controls.update(cx, |controls, cx| {
            if controls.shown.as_ref() != Some(&shown) {
                controls.shown = Some(shown);
                cx.notify();
            }
        });
    }

    /// The reader did something: `act` on the page and the player, then what
    /// it means for the state, the timer and the controls.
    fn reader(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        act: impl FnOnce(&mut PrompterState, &mut Player, &mut Window) -> Moved,
    ) {
        let Some(play) = &mut self.play else {
            return;
        };
        if play.asks_first {
            return;
        }
        play.note = None;
        let player = &mut play.player;
        play.page.update(cx, |page, cx| {
            let moved = act(page, player, window);
            if moved.redraw {
                cx.notify();
            }
        });
        self.run_timer(window, cx);
        self.sync_phone_play(window, cx, true);
        cx.notify();
    }

    /// Current text, font scale and (if actively playing) teleprompter state
    /// for the paired Phone Remote.
    pub(super) fn phone_snapshot(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<(String, FontScale, Option<super::phone::PrompterUpdate>)> {
        if self.load_failed {
            return None;
        }
        let text = notes::clamp_text(&self.text.read(cx).value());
        let prompter = self.play.as_ref().filter(|p| !p.asks_first).map(|play| {
            let (place, length) = play.page.update(cx, |state, _| {
                (state.place(window), state.text().trim_end().len())
            });
            let state = play.player.state();
            let progress = match state {
                PlayState::Ended => 1_000,
                _ => (place * 1_000 / length.max(1)) as u32,
            };
            super::phone::PrompterUpdate {
                state,
                place_bytes: place,
                progress,
                words_per_minute: play.player.wpm(),
                count: play.player.count(Instant::now()),
            }
        });
        Some((text, self.scale, prompter))
    }

    fn sync_phone_play(&self, window: &mut Window, cx: &mut Context<Self>, force: bool) {
        let Some(play) = self.play.as_ref().filter(|p| !p.asks_first) else {
            return;
        };
        if !super::phone::wants_prompter_tick(
            play.player.state(),
            play.player.count(Instant::now()),
            force,
            cx,
        ) {
            return;
        }
        let Some((text, scale, Some(prompter))) = self.phone_snapshot(window, cx) else {
            return;
        };
        super::phone::publish_prompter(&text, scale, prompter, force, cx);
    }

    /// The answer to the question, by its own button only.
    fn play_anyway(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.play.as_ref().is_some_and(|play| play.asks_first) {
            self.exposure_accepted = true;
            self.start_playing(window, cx);
            self.focus_page(window, cx);
            cx.notify();
        }
    }

    /// Hidden or exposed changed. A question about being seen that isn't true
    /// any more answers itself.
    #[cfg(target_os = "linux")]
    pub(super) fn protection_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.capture_protected && self.play.as_ref().is_some_and(|play| play.asks_first) {
            self.start_playing(window, cx);
            self.focus_page(window, cx);
        }
        self.refresh_controls(window, cx);
    }

    pub(super) fn play_or_pause(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.reader(window, cx, |page, player, window| {
            if player.toggle(Instant::now()) {
                return page.to_top(window);
            }
            Moved::default()
        });
    }

    fn go(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        go: impl FnOnce(&mut PrompterState, &mut Window) -> Moved,
    ) {
        self.reader(window, cx, |page, player, window| {
            let moved = go(page, window);
            player.jumped(moved.at_end);
            moved
        });
    }

    pub(super) fn line_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.go(window, cx, |page, window| page.step_rows(-1, window));
    }

    pub(super) fn back_to_top(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.go(window, cx, |page, window| page.to_top(window));
    }

    pub(super) fn change_pace(&mut self, steps: i32, window: &mut Window, cx: &mut Context<Self>) {
        self.reader(window, cx, |_, player, _| {
            player.change_pace(steps, Instant::now());
            Moved::default()
        });
        self.save_play_settings(cx);
    }

    fn set_motion(&mut self, motion: Motion, window: &mut Window, cx: &mut Context<Self>) {
        self.reader(window, cx, |_, player, _| {
            player.set_motion(motion);
            Moved::default()
        });
        self.save_play_settings(cx);
    }

    fn save_play_settings(&mut self, cx: &mut Context<Self>) {
        if let Some(play) = &mut self.play {
            play.unsaved = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(SETTINGS_REST).await;
                let _ = this.update(cx, |notes, _| notes.flush_play_settings());
            }));
        }
    }

    pub(super) fn flush_play_settings(&mut self) {
        if let Some(play) = &mut self.play
            && play.unsaved.take().is_some()
        {
            // A setting that isn't kept costs a click next time, no text.
            let _ = notes::prompter::save_settings(&self.frame.prefs(), play.settings());
        }
    }

    /// The byte the reader is at, for the caret.
    pub(super) fn played_place(&self, window: &mut Window, cx: &mut App) -> Option<usize> {
        let play = self.play.as_ref()?;
        Some(play.page.update(cx, |page, _| page.place(window)))
    }

    /// The size control, here and in the editor: the same words stay on the
    /// reading line.
    pub(super) fn scale_played_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let size = self.scale.px();
        if let Some(play) = &mut self.play {
            play.page
                .update(cx, |page, cx| page.set_text_size(size, cx));
            self.refresh_controls(window, cx);
        }
    }

    /// The text changed under the reader (an agent's Notes tool): added at the
    /// end, it plays on; anything else waits at the top.
    pub(super) fn played_text_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(play) = &mut self.play else {
            return;
        };
        let text = self.text.read(cx).value().to_string();
        let before = play.page.read(cx).text().clone();
        if *before == *text {
            return;
        }
        // Nothing left to read: the empty editor says so.
        if text.trim().is_empty() {
            self.stop_playing(window, cx);
            return;
        }
        let added = text.starts_with(before.trim_end());
        let text = SharedString::from(text);
        play.script.update(cx, |script, cx| {
            script.text = text.clone();
            cx.notify();
        });
        play.words = notes::prompter::spoken_words(&text);
        play.page
            .update(cx, |page, cx| page.set_text(text, added, window, cx));
        if !added {
            play.player.pause();
            play.note = Some(NOTES_CHANGED);
        }
        self.run_timer(window, cx);
        self.sync_phone_play(window, cx, true);
        cx.notify();
    }

    fn page_wheel(&mut self, event: &ScrollEvent, window: &mut Window, cx: &mut Context<Self>) {
        let line = px(self.scale.px());
        let by = -f32::from(event.delta.pixel_delta(line).y);
        self.drag_page(by, window, cx);
    }

    fn drag_page(&mut self, by: f32, window: &mut Window, cx: &mut Context<Self>) {
        self.reader(window, cx, |page, player, window| {
            let moved = page.advance(by, window);
            player.held(Instant::now());
            player.jumped(moved.at_end);
            moved
        });
    }

    fn page_pressed(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(play) = &mut self.play {
            let y = f32::from(event.position.y);
            play.press = Some(Press {
                from: y,
                last: y,
                moved: false,
            });
            window.focus(&play.focus, cx);
        }
    }

    fn page_dragged(
        &mut self,
        event: &MouseMoveEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(press) = self.play.as_mut().and_then(|play| play.press.as_mut()) else {
            return;
        };
        if event.pressed_button != Some(MouseButton::Left) {
            self.play.as_mut().expect("checked").press = None;
            return;
        }
        let y = f32::from(event.position.y);
        press.moved |= (y - press.from).abs() >= CLICK;
        if press.moved {
            let by = press.last - y;
            press.last = y;
            self.drag_page(by, window, cx);
        }
    }

    fn page_released(&mut self, event: &MouseUpEvent, window: &mut Window, cx: &mut Context<Self>) {
        let press = self.play.as_mut().and_then(|play| play.press.take());
        if press.is_some_and(|press| !press.moved) {
            let y = f32::from(event.position.y);
            self.go(window, cx, |page, window| {
                let y = y - page.top();
                page.jump_to(y, window)
            });
        }
    }

    /// After a click on a control the keys are the play view's again, so Space
    /// always pauses.
    fn focus_page(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(play) = &self.play {
            window.focus(&play.focus, cx);
        }
    }

    pub(super) fn render_play(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let t = theme::resolve(None, window, cx);
        // A new width can move the controls to two rows.
        let wide = f32::from(window.viewport_size().width) >= WIDE;
        let play = self.play.as_ref().expect("the play view is up");
        if play
            .controls
            .read(cx)
            .shown
            .as_ref()
            .is_some_and(|shown| shown.wide != wide)
        {
            self.refresh_controls(window, cx);
        }
        let play = self.play.as_ref().expect("the play view is up");
        let rows = if wide { 1.0 } else { 2.0 };
        let full = || StyleRefinement::default().w_full().flex_none();
        let count = play.player.count(Instant::now());
        if play.asks_first {
            return div()
                .size_full()
                .flex()
                .flex_col()
                .key_context(ASK_CONTEXT)
                .track_focus(&play.focus)
                .on_action(
                    cx.listener(|this, _: &BackToEditing, window, cx| {
                        this.stop_playing(window, cx)
                    }),
                )
                .child(play.header.clone().cached(full().h(px(size::TOOLBAR))))
                .child(self.asks_first(cx));
        }
        let on = |act: fn(&mut Self, &mut Window, &mut Context<Self>)| {
            move |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
                act(this, window, cx)
            }
        };
        macro_rules! key {
            ($action:ty, $act:expr) => {{
                let act = on($act);
                cx.listener(move |this, _: &$action, window, cx| act(this, window, cx))
            }};
        }
        div()
            .size_full()
            .flex()
            .flex_col()
            .key_context(PLAY_CONTEXT)
            .on_action(key!(PlayOrPause, |this, window, cx| this
                .play_or_pause(window, cx)))
            .on_action(key!(LineBack, |this, window, cx| this.line_back(window, cx)))
            .on_action(key!(LineForward, |this, window, cx| {
                this.go(window, cx, |page, window| page.step_rows(1, window));
            }))
            .on_action(key!(ParagraphBack, |this, window, cx| {
                this.go(window, cx, |page, window| {
                    page.step_paragraph(false, window)
                });
            }))
            .on_action(key!(ParagraphForward, |this, window, cx| {
                this.go(window, cx, |page, window| page.step_paragraph(true, window));
            }))
            .on_action(key!(PaceDown, |this, window, cx| this
                .change_pace(-1, window, cx)))
            .on_action(key!(PaceUp, |this, window, cx| this.change_pace(1, window, cx)))
            .on_action(key!(ToTheTop, |this, window, cx| this.back_to_top(window, cx)))
            .on_action(key!(BackToEditing, |this, window, cx| this
                .stop_playing(window, cx)))
            .child(play.header.clone().cached(full().h(px(size::TOOLBAR))))
            .child(
                div()
                    .id("notes-page")
                    .role(Role::Document)
                    .aria_label(PLAY_NAME)
                    .key_context(PAGE_CONTEXT)
                    .track_focus(&play.focus)
                    .relative()
                    .flex_1()
                    .min_h(px(0.))
                    // The arrow, as over the editor: the pointer is recorded.
                    .cursor_default()
                    .on_scroll(cx.listener(Self::page_wheel))
                    .on_mouse_down(MouseButton::Left, cx.listener(Self::page_pressed))
                    .on_mouse_move(cx.listener(Self::page_dragged))
                    .on_mouse_up(MouseButton::Left, cx.listener(Self::page_released))
                    .child(
                        play.script.clone().cached(
                            StyleRefinement::default()
                                .absolute()
                                .top_0()
                                .left_0()
                                .size_full(),
                        ),
                    )
                    .child(play.page.clone())
                    .children(count.map(|count| {
                        div()
                            .absolute()
                            .inset_0()
                            // Nobody moves a text they can't see.
                            .occlude()
                            .flex()
                            .items_center()
                            .justify_center()
                            .bg(hsla(t.glass_solid))
                            .text_size(px(96.))
                            .text_color(hsla(t.foreground))
                            .tabular_nums()
                            .child(static_text_with_id("notes-count", count.to_string()))
                    })),
            )
            // Not after "Play anyway": then it was said and answered.
            .children(
                (self.is_exposed() && !self.exposure_accepted)
                    .then(|| self.exposed_alert("notes-play-lost", hsla(t.border))),
            )
            .child(play.progress.clone().cached(full().h(px(PROGRESS))))
            .child(
                play.controls
                    .clone()
                    .cached(full().h(px(CONTROLS_ROW * rows))),
            )
            .child(play.status.clone().cached(full().h(px(size::STATUS_BAR))))
    }

    /// Where the system can't hide the window: said once, before the text
    /// first plays.
    fn asks_first(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        div()
            .flex_1()
            .min_h(px(0.))
            .flex()
            .items_center()
            .justify_center()
            .p(px(24.))
            .child(
                div()
                    .max_w(px(440.))
                    .flex()
                    .flex_col()
                    .gap(px(12.))
                    .child(
                        Alert::new("notes-play-exposed")
                            .title(PLAY_EXPOSED_TITLE)
                            .description(static_text_with_id(
                                "notes-play-exposed-body",
                                PLAY_EXPOSED_BODY,
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .gap(px(8.))
                            .child(
                                Button::new("notes-play-back")
                                    .label(EDIT)
                                    .variant(ButtonVariant::Ghost)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.stop_playing(window, cx);
                                    })),
                            )
                            .child(
                                Button::new("notes-play-anyway")
                                    .label(PLAY_ANYWAY)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.play_anyway(window, cx);
                                    })),
                            ),
                    ),
            )
    }

    /// `notes-window-play`: what the smokes and the bench drive.
    pub fn smoke_play(
        &mut self,
        params: &serde_json::Map<String, serde_json::Value>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        match params.get("action").and_then(serde_json::Value::as_str) {
            None | Some("state") => {}
            Some("play") => self.play(window, cx),
            Some("anyway") => self.play_anyway(window, cx),
            Some("toggle") => self.play_or_pause(window, cx),
            Some("edit") => self.stop_playing(window, cx),
            Some("back") => self.line_back(window, cx),
            Some("forward") => self.go(window, cx, |page, window| page.step_rows(1, window)),
            Some("top") => self.back_to_top(window, cx),
            Some("faster") => self.change_pace(1, window, cx),
            Some("slower") => self.change_pace(-1, window, cx),
            Some("lines") => self.set_motion(Motion::Lines, window, cx),
            Some("smooth") => self.set_motion(Motion::Smooth, window, cx),
            Some(other) => {
                return Err(format!("notes-window-play has no action {other:?}."));
            }
        }
        Ok(())
    }
}

/// How far the text is, in thousandths, so a step of it is no change.
struct Progress(u32);

/// The buttons under the page.
struct Controls {
    notes: WeakEntity<Notes>,
    shown: Option<Shown>,
}

/// The status bar.
struct Status {
    notes: WeakEntity<Notes>,
    told: Option<Told>,
}

impl Controls {
    /// A control's click, which then gives the keys back to the page. Pressed
    /// with the keyboard, it keeps them.
    fn act(
        &self,
        act: impl Fn(&mut Notes, &mut Window, &mut Context<Notes>) + 'static,
    ) -> impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static {
        let notes = self.notes.clone();
        move |click, window, cx| {
            let _ = notes.update(cx, |notes, cx| {
                act(notes, window, cx);
                if !click.is_keyboard() {
                    notes.focus_page(window, cx);
                }
            });
        }
    }
}

impl Render for Controls {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme::resolve(None, window, cx);
        let Some(shown) = self.shown.clone() else {
            return div().size_full();
        };
        let (word, icon) = match shown.state {
            PlayState::Counting | PlayState::Playing => (PAUSE, IconName::PauseFill),
            PlayState::Paused => (PLAY, IconName::PlayFill),
            PlayState::Ended => (PLAY_AGAIN, IconName::PlayFill),
        };
        let play = Button::new("notes-play")
            .label(word)
            .icon(icon)
            .tooltip_with_action(word, &PlayOrPause)
            .on_click(self.act(Notes::play_or_pause));
        let back = Button::new("notes-back")
            .icon(IconName::ArrowUp)
            .size(ButtonSize::Icon)
            .variant(ButtonVariant::Secondary)
            .accessibility_label(BACK_LINE)
            .tooltip_with_action(BACK_LINE, &LineBack)
            .on_click(self.act(Notes::line_back));
        let slower = Button::new("notes-slower")
            .label("\u{2212}")
            .size(ButtonSize::Icon)
            .variant(ButtonVariant::Secondary)
            .accessibility_label(SLOWER)
            .tooltip_with_action(SLOWER, &PaceDown)
            .on_click(self.act(|notes, window, cx| {
                notes.change_pace(-1, window, cx);
            }));
        let faster = Button::new("notes-faster")
            .label("+")
            .size(ButtonSize::Icon)
            .variant(ButtonVariant::Secondary)
            .accessibility_label(FASTER)
            .tooltip_with_action(FASTER, &PaceUp)
            .on_click(self.act(|notes, window, cx| {
                notes.change_pace(1, window, cx);
            }));
        let pace = div()
            .id("notes-pace")
            .role(Role::Status)
            .aria_label(format!("{PACE}: {} words a minute", shown.wpm))
            .w(px(64.))
            .flex_none()
            .text_center()
            .text_size(px(13.))
            .text_color(hsla(t.foreground))
            .tabular_nums()
            .child(format!("{} wpm", shown.wpm));
        let mut sizes = SegmentedControl::new("notes-play-size")
            .small(true)
            .manual(true)
            .accessibility_label(TEXT_SIZE)
            .value(Some(shown.scale.id()));
        for scale in FontScale::ALL {
            sizes =
                sizes.option(Segment::new(scale.id(), scale.letter()).tooltip(scale.aria_label()));
        }
        let sizes = sizes.on_change({
            let notes = self.notes.clone();
            move |value, window, cx| {
                if let Some(scale) = FontScale::parse(value.as_ref()) {
                    let _ = notes.update(cx, |notes, cx| {
                        notes.set_scale(scale, cx);
                        notes.scale_played_text(window, cx);
                        notes.focus_page(window, cx);
                    });
                }
            }
        });
        let motion = SegmentedControl::new("notes-motion")
            .small(true)
            .manual(true)
            .accessibility_label(MOTION)
            .value(Some(shown.motion.id()))
            .option(Segment::new(Motion::Smooth.id(), MOTION_SMOOTH))
            .option(Segment::new(Motion::Lines.id(), MOTION_LINES))
            .on_change({
                let notes = self.notes.clone();
                move |value, window, cx| {
                    if let Some(motion) = Motion::parse(value.as_ref()) {
                        let _ = notes.update(cx, |notes, cx| {
                            notes.set_motion(motion, window, cx);
                            notes.focus_page(window, cx);
                        });
                    }
                }
            });
        let row = || {
            div()
                .flex_none()
                .w_full()
                .h(px(CONTROLS_ROW))
                .px(px(12.))
                .flex()
                .items_center()
                .gap(px(8.))
        };
        let first = row().child(play).child(back).child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .ml(px(8.))
                .child(slower)
                .child(pace)
                .child(faster),
        );
        let rows = if shown.wide {
            vec![first.child(div().flex_1()).child(sizes).child(motion)]
        } else {
            vec![
                first,
                row().child(sizes).child(div().flex_1()).child(motion),
            ]
        };
        div().size_full().flex().flex_col().children(rows)
    }
}

impl Render for Progress {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme::resolve(None, window, cx);
        let done = gpui::relative(self.0 as f32 / 1_000.0);
        div()
            .size_full()
            .bg(hsla(t.border))
            .child(div().h_full().w(done).bg(hsla(t.muted_foreground)))
    }
}

impl Render for Status {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let Some(told) = self.told.clone() else {
            return div().size_full();
        };
        let state = told.note.unwrap_or(told.state.words());
        let mut status = StatusBar::new().leading(
            div()
                .id("notes-play-state")
                .role(Role::Status)
                .aria_label(state)
                .child(state),
        );
        if !told.left.is_empty() {
            status = status.leading(
                div()
                    .tabular_nums()
                    .child(static_text_with_id("notes-time-left", told.left)),
            );
        }
        status = status.leading(capture_line(
            "notes-play-hidden",
            told.capture,
            told.capture_why,
        ));
        status = status.child(
            PinWindowButton::new("notes-play-keep-on-top")
                .status_bar()
                .pinned(told.pinned)
                .on_pinned_change({
                    let notes = self.notes.clone();
                    move |next, _, window, cx| {
                        let _ = notes.update(cx, |notes, cx| {
                            notes.set_pinned(next, window, cx);
                            notes.refresh_controls(window, cx);
                            notes.focus_page(window, cx);
                        });
                    }
                }),
        );
        div().size_full().child(status)
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use gpui::{Keymap, Keystroke, TestAppContext, VisualTestContext, WindowHandle};
    use videorc_app_core::Logger;

    use super::*;
    use crate::screens::notes::frame::NotesFrame;

    const TEXT: &str = "Hi, and welcome back.\n\nI am reading every word of this, and it goes on \
        for a while so that it wraps.\n\nThe end.";

    /// A folder of its own for each test, gone after it.
    struct Folder(std::path::PathBuf);

    impl Folder {
        fn new() -> Self {
            static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
            let next = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "videorc-notes-play-test-{}-{next}",
                std::process::id()
            ));
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn open<'a>(
        cx: &'a mut TestAppContext,
        dir: &Path,
        text: &str,
    ) -> (WindowHandle<Notes>, &'a mut VisualTestContext) {
        // The app writes no window files under a test run's environment, so
        // the text is typed, as a person would.
        let frame = NotesFrame::new(dir, Logger::silent());
        cx.update(|cx| {
            gpui_base::LayoutDirection::Ltr.set_global(cx);
            gpui_base::init(cx);
            crate::app::tab_focus::init(cx);
            let _ = crate::app::hide::HideFromStream::install(cx);
            bind_keys(cx);
        });
        let handle = cx.add_window(|window, cx| Notes::new(frame, window, cx));
        let window = VisualTestContext::from_window(handle.into(), cx).into_mut();
        let text = text.to_string();
        handle
            .update(window, |notes, window, cx| {
                notes.exposure_accepted = true;
                notes
                    .text
                    .update(cx, |state, cx| state.set_value(text, window, cx));
            })
            .unwrap();
        window.run_until_parked();
        (handle, window)
    }

    fn state(handle: &WindowHandle<Notes>, window: &mut VisualTestContext) -> Option<PlayState> {
        handle
            .read_with(window, |notes, _| {
                notes.play.as_ref().map(|play| play.player.state())
            })
            .unwrap()
    }

    #[gpui::test]
    fn play_space_and_escape(cx: &mut TestAppContext) {
        let dir = Folder::new();
        let (handle, window) = open(cx, &dir.0, TEXT);
        handle
            .update(window, |notes, window, cx| notes.play(window, cx))
            .unwrap();
        window.run_until_parked();
        assert_eq!(state(&handle, window), Some(PlayState::Counting));
        window.simulate_keystrokes("space");
        assert_eq!(state(&handle, window), Some(PlayState::Paused));
        window.simulate_keystrokes("space");
        assert_eq!(state(&handle, window), Some(PlayState::Playing));
        window.simulate_keystrokes("space pagedown escape");
        window.run_until_parked();
        assert_eq!(state(&handle, window), None);
        handle
            .read_with(window, |notes, cx| {
                let editor = notes.text.read(cx);
                assert_eq!(editor.cursor(), 23, "the caret is on the line being read");
                assert_eq!(editor.value().to_string(), TEXT, "nothing was typed");
            })
            .unwrap();
    }

    #[gpui::test]
    fn paused_there_is_no_timer_and_no_hold_on_the_display(cx: &mut TestAppContext) {
        let dir = Folder::new();
        let (handle, window) = open(cx, &dir.0, TEXT);
        let running = |window: &mut VisualTestContext| {
            handle
                .read_with(window, |notes, _| {
                    let play = notes.play.as_ref().unwrap();
                    (play.timer.is_some(), play.awake.is_some())
                })
                .unwrap()
        };
        handle
            .update(window, |notes, window, cx| notes.play(window, cx))
            .unwrap();
        assert_eq!(running(window), (true, true));
        window.simulate_keystrokes("space");
        assert_eq!(running(window), (false, false));
    }

    #[gpui::test]
    fn a_key_while_playing_keeps_the_timer_and_the_display_awake(cx: &mut TestAppContext) {
        let dir = Folder::new();
        let (handle, window) = open(cx, &dir.0, TEXT);
        handle
            .update(window, |notes, window, cx| notes.play(window, cx))
            .unwrap();
        for keys in ["space space", "=", "up", "down", "pagedown"] {
            window.simulate_keystrokes(keys);
            handle
                .read_with(window, |notes, _| {
                    let play = notes.play.as_ref().unwrap();
                    assert_eq!(play.player.state(), PlayState::Playing, "{keys}");
                    assert!(play.timer.is_some() && play.awake.is_some(), "{keys}");
                })
                .unwrap();
        }
    }

    #[gpui::test]
    fn space_presses_a_focused_button_and_plays_on_the_page(cx: &mut TestAppContext) {
        let dir = Folder::new();
        let (handle, window) = open(cx, &dir.0, TEXT);
        handle
            .update(window, |notes, window, cx| notes.play(window, cx))
            .unwrap();
        window.run_until_parked();
        window.simulate_keystrokes("space");
        assert_eq!(state(&handle, window), Some(PlayState::Paused));
        // Edit, in the header before the page.
        window.simulate_keystrokes("shift-tab space");
        window.simulate_event(gpui::KeyUpEvent {
            keystroke: Keystroke::parse("space").unwrap(),
        });
        window.run_until_parked();
        assert_eq!(state(&handle, window), None, "back in the editor");
    }

    #[gpui::test]
    fn the_last_words_going_away_ends_it(cx: &mut TestAppContext) {
        let dir = Folder::new();
        let (handle, window) = open(cx, &dir.0, TEXT);
        handle
            .update(window, |notes, window, cx| {
                notes.play(window, cx);
                notes.replace_text(" \n".into(), window, cx);
                assert!(notes.play.is_none());
            })
            .unwrap();
    }

    #[test]
    fn a_long_script_is_spoken_in_a_few_hundred_parts() {
        assert_eq!(spoken_parts("One.\n\n Two. \n"), ["One.", "Two."]);
        assert!(spoken_parts(" \n").is_empty());
        let parts = spoken_parts(&"A line.\n".repeat(50_000));
        assert!(parts.len() <= SPOKEN_PARTS);
        assert_eq!(
            parts.iter().map(|part| part.lines().count()).sum::<usize>(),
            50_000
        );
    }

    #[gpui::test]
    fn nothing_to_read_and_no_word_from_the_user_never_play(cx: &mut TestAppContext) {
        let dir = Folder::new();
        let (handle, window) = open(cx, &dir.0, " \n ");
        handle
            .update(window, |notes, window, cx| notes.play(window, cx))
            .unwrap();
        assert_eq!(state(&handle, window), None);

        // A window the system can't hide asks once before the text moves.
        handle
            .update(window, |notes, window, cx| {
                notes.exposure_accepted = false;
                notes.capture_protected = false;
                notes
                    .text
                    .update(cx, |state, cx| state.set_value(TEXT, window, cx));
                notes.play(window, cx);
                assert!(notes.play.as_ref().unwrap().asks_first);
                notes.line_back(window, cx);
                notes.play_or_pause(window, cx);
                assert!(notes.play.as_ref().unwrap().timer.is_none());
                assert!(!notes.exposure_accepted, "only its button says yes");
                notes.play_anyway(window, cx);
                assert!(notes.play.as_ref().unwrap().timer.is_some());
                notes.stop_playing(window, cx);
                notes.play(window, cx);
                assert!(!notes.play.as_ref().unwrap().asks_first, "once");
            })
            .unwrap();
    }

    #[gpui::test]
    fn an_agents_words_play_on_when_added_and_wait_when_replaced(cx: &mut TestAppContext) {
        let dir = Folder::new();
        let (handle, window) = open(cx, &dir.0, TEXT);
        handle
            .update(window, |notes, window, cx| notes.play(window, cx))
            .unwrap();
        window.simulate_keystrokes("space space");
        let write = |text: String, window: &mut VisualTestContext| {
            handle
                .update(window, |notes, window, cx| {
                    notes.replace_text(text, window, cx);
                })
                .unwrap();
            window.run_until_parked();
            handle
                .read_with(window, |notes, cx| {
                    let play = notes.play.as_ref().unwrap();
                    (
                        play.player.state(),
                        play.note,
                        play.page.read(cx).text().to_string(),
                    )
                })
                .unwrap()
        };
        let added = format!("{TEXT}\nOne more.");
        assert_eq!(
            write(added.clone(), window),
            (PlayState::Playing, None, added)
        );
        assert_eq!(
            write("Other words.".into(), window),
            (
                PlayState::Paused,
                Some(NOTES_CHANGED),
                "Other words.".to_string()
            )
        );
    }

    /// The play view's plain keys reach no one else's action, and the app's
    /// plain keys do nothing in it (D flips the theme elsewhere).
    #[gpui::test]
    fn plain_keys_belong_to_the_play_view_there(cx: &mut TestAppContext) {
        let mut keymap = Keymap::default();
        keymap.add_bindings(crate::app::menus::shell_bindings());
        keymap.add_bindings(cx.update(|cx| {
            crate::app::menus::menu_less_bindings(cx, &crate::app::menus::windows(), true)
        }));
        let context = |names: &str| {
            [
                gpui::KeyContext::parse("TabRoot").unwrap(),
                gpui::KeyContext::parse(names).unwrap(),
            ]
        };
        for key in ["d", "space", "up", "-", "=", "pageup", "home", "escape"] {
            let typed = [Keystroke::parse(key).unwrap()];
            let (taken, _) = keymap.bindings_for_input(&typed, &context(PLAY_CONTEXT));
            assert!(
                taken.is_empty(),
                "{key} does something else in the play view"
            );
        }
        let (theme, _) =
            keymap.bindings_for_input(&[Keystroke::parse("d").unwrap()], &context("Studio"));
        assert_eq!(theme.len(), 1, "and still does elsewhere");
    }

    #[gpui::test]
    fn closing_notes_while_playing_clears_prompter_on_phone(cx: &mut TestAppContext) {
        let dir = Folder::new();
        let (handle, window) = open(cx, &dir.0, TEXT);
        let published = window.update(|_, cx| super::super::phone::install_test_recorder(cx));
        handle
            .update(window, |notes, window, cx| {
                notes.play(window, cx);
                assert!(notes.play.is_some());
            })
            .unwrap();
        window.run_until_parked();
        assert!(
            published
                .lock()
                .unwrap()
                .last()
                .is_some_and(|payload| payload["prompter"].is_object()),
            "starting teleprompter play should publish prompter state to the phone"
        );

        handle
            .update(window, |notes, window, cx| notes.closing(window, cx))
            .unwrap();
        window.run_until_parked();
        let last = published.lock().unwrap().last().cloned();
        assert!(
            last.as_ref()
                .is_some_and(|payload| payload["prompter"].is_null()),
            "closing Notes while playing must publish prompter: null so the phone leaves Playing, got {last:?}"
        );
    }
}
