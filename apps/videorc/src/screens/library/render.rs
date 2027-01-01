use super::*;
use gpui::{Focusable, FontWeight, Role, ScrollHandle, SharedString, div, prelude::*, px};
use videorc_app_core::library::{
    copy,
    noise::{self, NoiseCleanupAction, latest_job_for_session},
};
use videorc_app_core::notices::NoticeCommand;
use videorc_kit::tabular_nums::TabularNums;
use videorc_kit::{
    Checkbox, CheckboxChecked, MenuShortcut,
    alert::{Alert, AlertVariant},
    badge::{Badge, BadgeVariant},
    button::{Button, ButtonSize, ButtonVariant},
    chrome::ring_outline,
    dialog::{Dialog, DialogSize},
    empty::Empty,
    icon::{IconName, icon},
    input::Input,
    input_group::{InputGroup, InputGroupAddon},
    kebab_context_menu::KebabContextMenu,
    kebab_menu::{KebabMenu, KebabMenuItem},
    scroll_area::ScrollArea,
    select::Select,
    spinner::Spinner,
    status_dot::{StatusDot, StatusTone},
    theme::{self, TypeScale, hsla, with_alpha},
    tokens::{Theme, radius, size, text},
    tooltip::tooltip,
};
/// The width a notice takes from the window's right edge: its 356 px card,
/// 16 px from the edge, the close button on its corner, and 8 px of air.
const NOTICE_ROOM: f32 = 16. + 356. + 7. + 8.;

impl LibraryScreen {
    fn change<E: 'static>(
        cx: &Context<Self>,
        f: impl Fn(&mut Self, &E, &mut Window, &mut Context<Self>) + 'static,
    ) -> impl Fn(E, &mut Window, &mut gpui::App) + 'static {
        let weak = cx.entity().downgrade();
        move |value, window, cx| {
            let _ = weak.update(cx, |this, cx| f(this, &value, window, cx));
        }
    }

    fn select_all(&mut self, checked: bool, cx: &mut Context<Self>) {
        self.ui.selection.selected = if checked {
            self.view()
                .rows
                .into_iter()
                .filter(|r| r.selectable)
                .map(|r| r.id)
                .collect()
        } else {
            Vec::new()
        };
        cx.notify();
    }
    fn keys(&mut self, event: &gpui::KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        // Inputs, menus, the checkbox and the dialog own their own keys.
        if !self.focus.is_focused(window) {
            return;
        }
        let key = match event.keystroke.key.as_str() {
            "up" => "ArrowUp",
            "down" => "ArrowDown",
            "home" => "Home",
            "end" => "End",
            "space" => " ",
            "enter" => "Enter",
            "escape" => "Escape",
            "backspace" => "Backspace",
            "delete" => "Delete",
            other => other,
        };
        let m = event.keystroke.modifiers;
        let Some(command) = v::key_command(
            key,
            m.shift,
            if cfg!(target_os = "macos") {
                m.platform
            } else {
                m.control
            },
            m.alt,
        ) else {
            return;
        };
        let rows = self.view().rows;
        let ordered = rows.iter().map(|r| r.id.clone()).collect::<Vec<_>>();
        let active = self.ui.active.clone().or_else(|| ordered.first().cloned());
        match command {
            v::KeyCommand::Move { step, extend } => {
                if let Some(id) = v::row_after_move(&ordered, active.as_deref(), step) {
                    self.ui.active = Some(id.clone());
                    if extend {
                        self.pick(&id, v::PickModifier::Range, cx);
                    }
                    self.show(Some(id));
                }
            }
            v::KeyCommand::Toggle => {
                if let Some(id) = active {
                    self.pick(&id, v::PickModifier::Toggle, cx);
                    self.show(Some(id));
                }
            }
            v::KeyCommand::SelectAll => self.select_all(true, cx),
            v::KeyCommand::Clear => self.ui.selection.selected.clear(),
            v::KeyCommand::Rename => {
                if let Some(id) = active {
                    self.action(id, MenuId::Rename, window, cx);
                }
            }
            v::KeyCommand::Delete => {
                self.ask_delete(self.ui.selection.selected.clone(), window, cx)
            }
        }
        self.keyboard_focus = true;
        cx.stop_propagation();
        cx.notify();
    }
    fn menu(&self, row: &p::RowView, cx: &mut Context<Self>) -> Vec<KebabMenuItem> {
        let mut group = 0;
        row.menu
            .iter()
            .map(|item| {
                if item.separated {
                    group += 1;
                }
                // Every item has its action (`actions.rs` matches each
                // `MenuId`, with no catch-all).
                let weak = cx.entity().downgrade();
                let id = row.id.clone();
                let action = item.id;
                let item_icon = item.icon;
                let item =
                    KebabMenuItem::new(item.id.as_str(), item.label.clone(), move |window, cx| {
                        let _ =
                            weak.update(cx, |this, cx| this.action(id.clone(), action, window, cx));
                    })
                    .disabled(item.disabled || row.menu_disabled || self.busy.contains(&row.id))
                    .disabled_reason(item.reason.clone().unwrap_or_else(|| {
                        if row.menu_disabled {
                            "Videorc is reconnecting…".into()
                        } else {
                            "This recording isn't ready for that action.".into()
                        }
                    }))
                    .destructive(item.destructive)
                    .group(group.to_string());
                // Electron's row menu (`library-tab.tsx`): each item's icon,
                // and Rename's and Delete's keys.
                let item = match menu_icon(action, item_icon) {
                    Some(name) => item.icon(move |ink| icon(name, 16., ink)),
                    None => item,
                };
                match action {
                    MenuId::Rename => item.shortcut(MenuShortcut::Keys("enter")),
                    MenuId::Delete => {
                        item.shortcut(MenuShortcut::Keys(if cfg!(target_os = "macos") {
                            "cmd-backspace"
                        } else {
                            "ctrl-backspace"
                        }))
                    }
                    _ => item,
                }
            })
            .collect()
    }
    fn posters(&mut self, rows: &[p::RowView], cx: &mut Context<Self>) {
        // The first 150 rows' posters, keyed by both id and backend
        // duration/version, from the app-wide cache (`app::posters`). Never
        // put the authenticated poster URL in the scene or diagnostics.
        let keys = rows
            .iter()
            .take(150)
            .filter_map(|row| match row.poster {
                p::PosterView::Picture { version } => Some((row.id.clone(), version)),
                _ => None,
            })
            .collect::<Vec<_>>();
        self.posters
            .update(cx, |posters, cx| posters.want(POSTER_USER, keys, cx));
    }
    /// The footer's free space: the chosen folder's facts, read again when
    /// the folder or the number of recordings changes, as Electron's effect
    /// on `outputDirectoryHandle` and `sessions.length`.
    fn free_space(&mut self, cx: &mut Context<Self>) {
        let Some(folder) = self.studio.snapshot().recordings_folder.folder else {
            self.free_space_read = None;
            return;
        };
        let key = (folder.path, self.core.data().sessions.len());
        if self.free_space_read.as_ref() == Some(&key) {
            return;
        }
        self.free_space_read = Some(key);
        let studio = self.studio.clone();
        let job = self.runtime.spawn(async move {
            studio.read_recordings_folder_facts().await;
        });
        cx.spawn(async move |this, cx| {
            let _ = job.await;
            let _ = this.update(cx, |_, cx| cx.notify());
        })
        .detach();
    }
}

// The table's columns (`LIBRARY_COLUMNS` in `library-tab.tsx`): select 2rem,
// name, scene 8rem, duration 5.5rem, size 5.5rem, file 4.5rem and actions
// 8rem (13rem from a 1280 px window, where Reduce noise shows its words).
const COLUMN_SELECT: f32 = 32.;
const COLUMN_SCENE: f32 = 128.;
const COLUMN_DURATION: f32 = 88.;
const COLUMN_SIZE: f32 = 88.;
const COLUMN_FILE: f32 = 72.;
const COLUMN_ACTIONS: f32 = 128.;
const COLUMN_ACTIONS_WIDE: f32 = 208.;
/// `min-[1280px]`: the window width where the actions column widens.
const WIDE_WINDOW: f32 = 1280.;
/// `LIBRARY_POSTER_CLASS`: the 72 × 40 poster frame.
const POSTER_WIDTH: f32 = 72.;
const POSTER_HEIGHT: f32 = 40.;
/// Between the poster and the title.
const POSTER_GAP: f32 = 12.;

/// One header or body row's cells on the table's columns, `gap-2 px-gutter`.
fn columns(actions_width: f32, cells: [gpui::AnyElement; 7]) -> gpui::Div {
    let [select, name, scene, duration, bytes, file, actions] = cells;
    div()
        .w_full()
        .flex()
        .items_center()
        .gap(px(8.))
        .px(px(size::GUTTER))
        .child(
            div()
                .flex_none()
                .w(px(COLUMN_SELECT))
                .flex()
                .items_center()
                .child(select),
        )
        .child(div().flex_1().min_w(px(0.)).child(name))
        .child(
            div()
                .flex_none()
                .w(px(COLUMN_SCENE))
                .min_w(px(0.))
                .overflow_hidden()
                // A flex cell, so a badge keeps its own width (`w-fit`).
                .flex()
                .items_center()
                .child(scene),
        )
        .child(div().flex_none().w(px(COLUMN_DURATION)).child(duration))
        .child(div().flex_none().w(px(COLUMN_SIZE)).child(bytes))
        .child(
            div()
                .flex_none()
                .w(px(COLUMN_FILE))
                .flex()
                .items_center()
                .child(file),
        )
        .child(
            div()
                .flex_none()
                .w(px(actions_width))
                .flex()
                .items_center()
                .justify_end()
                .child(actions),
        )
}

/// Electron's `DisabledReason` around the header's checkbox: why it is off,
/// on hover and on keyboard focus. The Checkbox's own reason is a line under
/// it, which made the header taller and moved the whole list while recording.
/// A disabled control takes no focus, so its cell is the Tab stop, and a
/// screen reader reads the reason as its description.
fn held(
    label: &'static str,
    reason: &'static str,
    control: impl IntoElement,
    t: &'static Theme,
    window: &mut Window,
    cx: &mut gpui::App,
) -> gpui::AnyElement {
    let focus = window
        .use_keyed_state("library-held-focus", cx, |_, cx| {
            cx.focus_handle().tab_stop(true)
        })
        .read(cx)
        .clone();
    let focused = focus.is_focused(window) && window.last_input_was_keyboard();
    // GPUI's tooltip follows only the pointer: on focus the same one is
    // drawn here, over the rows, so it takes no room from them.
    let shown = focused.then(|| {
        let words = window
            .use_keyed_state(
                SharedString::from(format!("library-held-{reason}")),
                cx,
                |window, cx| tooltip(reason)(window, cx),
            )
            .read(cx)
            .clone();
        // As wide as a tooltip gets: the words wrap to this box, and the
        // cell itself is only as wide as the checkbox.
        div().absolute().top(px(22.)).left_0().w(px(320.)).child(
            gpui::deferred(
                gpui::anchored()
                    .snap_to_window_with_margin(px(8.))
                    .child(div().debug_selector(|| "held-reason".into()).child(words)),
            )
            .with_priority(1),
        )
    });
    div()
        .id("library-held")
        .role(Role::Group)
        .aria_label(label)
        .aria_description(reason)
        .track_focus(&focus)
        .relative()
        .tooltip(tooltip(reason))
        .child(control)
        .children(focused.then(|| ring_outline(t.ring, radius::CHIP)))
        .children(shown)
        .into_any_element()
}

/// Electron's `fromRowControl`: a press on one of the row's own controls
/// (its checkbox, Play, the noise cleanup button, ⋯) stays with that
/// control, so the row's click (pick, double-click Play) never runs under
/// it and the selection bar doesn't push the rows (W190). It stops the
/// press, not the click, so the wrapper adds no accessible Click of its own.
fn row_control<E: InteractiveElement>(control: E) -> E {
    control.on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
}

fn status_tone(tone: p::StatusTone) -> StatusTone {
    match tone {
        p::StatusTone::Neutral => StatusTone::Neutral,
        p::StatusTone::Good => StatusTone::Good,
        p::StatusTone::Warn => StatusTone::Warn,
        p::StatusTone::Error => StatusTone::Error,
        p::StatusTone::Live => StatusTone::Live,
    }
}

impl LibraryScreen {
    /// `runNoiseCleanupAction`, for the row's direct button and its ⋯ menu:
    /// Upgrade opens Premium, Start queues the cleanup, Cancel (the menu's
    /// only) stops it, and the cleaned copy or its source opens in the
    /// Library.
    pub(super) fn noise_action(
        &mut self,
        id: &str,
        action: NoiseCleanupAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match action {
            NoiseCleanupAction::Upgrade => {
                crate::app::accounts::open_web(cx, |web| web.premium());
            }
            NoiseCleanupAction::OpenOutput => {
                let data = self.core.data();
                let output = latest_job_for_session(&data.noise_jobs, id)
                    .and_then(|job| job.output_session_id.clone());
                if let Some(output) = output {
                    self.focus_session(Some(output.as_str()), window, cx);
                }
            }
            NoiseCleanupAction::ShowSource => {
                let source = self
                    .core
                    .data()
                    .sessions
                    .iter()
                    .find(|session| session.id == id)
                    .and_then(|session| session.derived_from_session_id.clone());
                if let Some(source) = source {
                    self.focus_session(Some(source.as_str()), window, cx);
                }
            }
            // The row shows the job's progress: that is the confirmation
            // (J2-11). A refusal is the press's toast.
            NoiseCleanupAction::Start => {
                let core = self.core.clone();
                let session_id = id.to_string();
                self.task(
                    async move { Ok(core.start_noise_cleanup(&session_id).await) },
                    {
                        let session_id = id.to_string();
                        move |this, result, _| match result {
                            Ok(answer) => this.noise_press_answered(
                                &session_id,
                                noise::Press::Start,
                                answer.map(|_| ()),
                            ),
                            Err(error) => this.message = Some(error),
                        }
                    },
                    cx,
                );
            }
            // Cancel lives in the row's menu, never on the direct button.
            NoiseCleanupAction::Cancel => {
                let data = self.core.data();
                let Some(job_id) =
                    latest_job_for_session(&data.noise_jobs, id).map(|job| job.id.clone())
                else {
                    return;
                };
                let core = self.core.clone();
                let session_id = id.to_string();
                self.task(
                    async move { Ok(core.cancel_noise_cleanup(&job_id).await) },
                    move |this, result, _| match result {
                        // `noiseCleanupCancellationNotice`: canceled only
                        // once the backend says so.
                        Ok(Ok(job)) => this.studio.post_press_answers(vec![NoticeCommand::Show(
                            noise::cancellation_toast(&session_id, &job),
                        )]),
                        Ok(Err(error)) => {
                            this.noise_press_answered(&session_id, noise::Press::Cancel, Err(error))
                        }
                        Err(error) => this.message = Some(error),
                    },
                    cx,
                );
            }
        }
    }

    /// A noise cleanup press's answer: nothing when it went through (the
    /// row says so), else `toastUserError`'s toast, the raw text logged.
    fn noise_press_answered(
        &self,
        session_id: &str,
        press: noise::Press,
        answer: Result<(), videorc_app_core::client::RpcError>,
    ) {
        let Err(error) = answer else {
            return;
        };
        eprintln!(
            "[videorc-app] Noise cleanup: {} failed ({}): {}",
            error.method, error.code, error.message
        );
        if let Some(command) = noise::press_failed_toast(session_id, press, &error) {
            self.studio.post_press_answers(vec![command]);
        }
    }

    /// `SessionPoster`: the live dot, the poster, or the video file glyph in
    /// the 72 × 40 frame (`rounded-row border bg-muted/30`).
    fn poster_cell(&self, row: &p::RowView, t: &Theme, cx: &gpui::App) -> gpui::Div {
        let frame = crate::app::posters::frame(POSTER_WIDTH, POSTER_HEIGHT, t);
        match row.poster {
            p::PosterView::Live { tone, pulse } => frame.child(
                StatusDot::new(SharedString::from(format!("poster-dot-{}", row.id)))
                    .tone(status_tone(tone))
                    .pulse(pulse),
            ),
            p::PosterView::Picture { version } => frame.child(crate::app::posters::picture(
                self.posters.read(cx).get(&row.id, version),
                t,
            )),
            p::PosterView::Glyph => {
                frame.child(icon(IconName::FileVideo, 16., hsla(t.muted_foreground)))
            }
            // W50: a voice take's poster is the still background; say what
            // it holds instead.
            p::PosterView::Voice => frame.child(
                div()
                    .id(SharedString::from(format!("poster-voice-{}", row.id)))
                    .role(Role::Image)
                    .aria_label("Voice only")
                    .child(icon(IconName::Waveform, 16., hsla(t.muted_foreground))),
            ),
        }
    }
}

impl Render for LibraryScreen {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme::current(window, cx).theme();
        let root = div()
            .id("library-page")
            .role(Role::Group)
            .aria_label("Library")
            .size_full()
            .flex()
            .flex_col()
            .type_scale(text::LABEL)
            .text_color(hsla(t.foreground));
        // The title is the shell's toolbar band (#2206), not the page's.
        if self.cloud_shown {
            let cloud = self.cloud_body(t, cx);
            let tabs = self.tabs(cx).child(
                div()
                    .flex_1()
                    .min_h(px(0.))
                    .flex()
                    .flex_col()
                    .p(px(size::GUTTER))
                    .child(cloud),
            );
            return root.child(tabs).child(self.markers_dialog_view(cx));
        }
        self.free_space(cx);
        let view = self.view();
        self.posters(&view.rows, cx);
        let wide = window.viewport_size().width >= px(WIDE_WINDOW);
        let actions_width = if wide {
            COLUMN_ACTIONS_WIDE
        } else {
            COLUMN_ACTIONS
        };
        let muted = hsla(t.muted_foreground);
        let ink = hsla(t.foreground);

        // `PaneStrip` filter bar: filter · sort · search, then Import… and
        // Open Studio.
        let mut filter = Select::new("library-filter")
            .accessibility_label(copy::FILTER_LABEL)
            .width(160.)
            .value(Some(view.filter_index.to_string().into()));
        for value in v::LibraryFilter::ALL {
            filter = filter.option(value.index().to_string(), value.label());
        }
        let mut sort = Select::new("library-sort")
            .accessibility_label(copy::SORT_LABEL)
            .width(144.)
            .value(Some(view.sort_index.to_string().into()));
        for value in v::LibrarySort::ALL {
            sort = sort.option(value.index().to_string(), value.label());
        }
        let toolbar = div()
            .flex_none()
            .px(px(size::GUTTER))
            .py(px(8.))
            .border_b_1()
            .border_color(hsla(t.border))
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(8.))
            .child(
                filter.on_change(Self::change(cx, |this, value: &SharedString, _, cx| {
                    this.show(None);
                    this.ui.change_view(
                        &this.core.data().sessions,
                        value.parse().ok().and_then(v::LibraryFilter::from_index),
                        None,
                    );
                    cx.notify();
                })),
            )
            .child(
                sort.on_change(Self::change(cx, |this, value: &SharedString, _, cx| {
                    if let Some(sort) = value.parse().ok().and_then(v::LibrarySort::from_index) {
                        this.ui.sort = sort;
                        this.show(None);
                        cx.notify();
                    }
                })),
            )
            .child(
                div().flex_1().min_w(px(192.)).child(
                    InputGroup::new("library-search", &self.search)
                        .start(InputGroupAddon::start().child(icon(
                            IconName::MagnifyingGlass,
                            16.,
                            muted,
                        )))
                        .accessibility_label(copy::SEARCH_LABEL),
                ),
            )
            .child({
                let label = if view.importing {
                    copy::IMPORTING
                } else {
                    copy::IMPORT
                };
                Button::new("library-import")
                    .variant(ButtonVariant::Outline)
                    .accessibility_label(label)
                    .disabled(view.importing || !self.core.data().online)
                    .child(icon(IconName::UploadSimple, 16., ink))
                    .child(label)
                    .on_click(cx.listener(|this, _, window, cx| this.import(window, cx)))
            })
            .child(
                Button::new("library-open-studio")
                    .variant(ButtonVariant::Outline)
                    .accessibility_label(copy::OPEN_STUDIO)
                    .child(icon(IconName::VideoCamera, 16., ink))
                    .child(copy::OPEN_STUDIO)
                    .on_click(cx.listener(|_, _, _, cx| {
                        cx.emit(Navigate(videorc_app_core::nav::PageId::Studio))
                    })),
            );

        let mut panel = div()
            .flex_1()
            .min_h(px(0.))
            .flex()
            .flex_col()
            // `PageHeader`: the description, `px-gutter pt-3 pb-1 text-xs`.
            .child(
                div()
                    .flex_none()
                    .px(px(size::GUTTER))
                    .pt(px(12.))
                    .pb(px(4.))
                    .text_size(px(12.))
                    .line_height(px(16.))
                    .font_weight(FontWeight::NORMAL)
                    .text_color(muted)
                    .child(copy::DESCRIPTION),
            )
            .child(toolbar);

        // The selection bar: the checkbox column's one bulk action, shown
        // while something is selected.
        if view.selected_count > 0 {
            panel = panel.child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .px(px(size::GUTTER))
                    .py(px(6.))
                    .border_b_1()
                    .border_color(hsla(t.border))
                    .text_size(px(14.))
                    .line_height(px(20.))
                    .font_weight(FontWeight::NORMAL)
                    .child(
                        div()
                            .text_color(muted)
                            .child(videorc_kit::label::static_text_with_id(
                                "library-selected-count",
                                format!("{} selected", view.selected_count),
                            )),
                    )
                    .child(
                        Button::new("library-delete-selected")
                            .variant(ButtonVariant::Destructive)
                            .accessibility_label(copy::DELETE)
                            .disabled(view.bulk_hold.is_some())
                            .child(icon(IconName::Trash, 16., hsla(t.destructive)))
                            .child(copy::DELETE)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.ask_delete(this.ui.selection.selected.clone(), window, cx)
                            })),
                    )
                    .child(
                        Button::new("library-clear-selected")
                            .variant(ButtonVariant::Outline)
                            .label(copy::CLEAR_SELECTION)
                            .on_click(cx.listener(|this, _, _, cx| this.select_all(false, cx))),
                    )
                    .children(view.bulk_hold.map(|reason| {
                        div().type_scale(text::META).text_color(muted).child(
                            videorc_kit::label::static_text_with_id("library-bulk-hold", reason),
                        )
                    })),
            );
        }
        if view.offline_alert && view.list_state != v::ListState::Offline {
            panel = panel.child(
                div()
                    .flex_none()
                    .px(px(size::GUTTER))
                    .pt(px(8.))
                    .child(Alert::new("library-offline").title("Videorc is reconnecting…")),
            );
        }
        if let Some(message) = &self.message {
            panel = panel.child(
                div()
                    .flex_none()
                    .px(px(size::GUTTER))
                    .pt(px(8.))
                    .child(Alert::new("library-message").title(message.clone())),
            );
        }
        if let Some(partial) = &view.partial_notice {
            panel = panel.child(
                div().flex_none().px(px(size::GUTTER)).pt(px(8.)).child(
                    Alert::new("library-partial")
                        .variant(AlertVariant::Quiet)
                        .title(partial.clone())
                        .action(
                            Button::new("library-load-all")
                                .variant(ButtonVariant::Outline)
                                .size(ButtonSize::Xs)
                                .label(view.load_all_label)
                                .disabled(!view.load_all_enabled)
                                .on_click(cx.listener(|this, _, _, cx| this.load(true, cx))),
                        ),
                ),
            );
        }

        match view.list_state {
            v::ListState::Loading => {
                panel = panel.child(
                    Empty::new().child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .text_color(muted)
                            .child(
                                Spinner::new("library-loading")
                                    .accessibility_label(copy::LOADING_RECORDINGS),
                            )
                            .child(copy::LOADING_RECORDINGS),
                    ),
                );
            }
            v::ListState::Offline => {
                panel = panel.child(
                    div()
                        .px(px(size::GUTTER))
                        .py(px(16.))
                        .child(Alert::new("library-offline").title("Videorc is reconnecting…")),
                );
            }
            v::ListState::Empty => {
                panel = panel.child(
                    Empty::new()
                        .title(copy::EMPTY_TITLE)
                        .description(copy::EMPTY_DESCRIPTION),
                );
            }
            _ => {}
        }
        if let Some(clear) = view.no_match {
            panel = panel.child(
                Empty::new().title(copy::NO_MATCH_TITLE).child(
                    Button::new("library-clear-query")
                        .variant(ButtonVariant::Outline)
                        .label(clear)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.show(None);
                            this.ui.change_view(
                                &this.core.data().sessions,
                                Some(v::LibraryFilter::All),
                                Some(String::new()),
                            );
                            this.search
                                .update(cx, |input, cx| input.set_value("", window, cx));
                            cx.notify();
                        })),
                ),
            );
        }

        if !view.rows.is_empty() {
            let all = match view.select_all {
                v::SelectAllState::All => CheckboxChecked::Checked,
                v::SelectAllState::Some => CheckboxChecked::Mixed,
                v::SelectAllState::None => CheckboxChecked::Unchecked,
            };
            let select_all = Checkbox::new("library-select-all")
                .state(all)
                .disabled(!view.select_all_enabled)
                .accessibility_label(copy::SELECT_ALL_LABEL)
                .on_change(Self::change(cx, |this, next: &CheckboxChecked, _, cx| {
                    this.select_all(*next == CheckboxChecked::Checked, cx)
                }));
            let select_all = if view.select_all_enabled {
                select_all.into_any_element()
            } else {
                let reason = view.bulk_hold.unwrap_or("No recordings can be selected.");
                held(copy::SELECT_ALL_LABEL, reason, select_all, t, window, cx)
            };
            // `LIBRARY_HEADER_CLASS`: tertiary labels on a hairline.
            let header = div()
                .flex_none()
                .py(px(8.))
                .border_b_1()
                .border_color(hsla(t.border))
                .type_scale(text::META)
                .font_weight(FontWeight::MEDIUM)
                .text_color(muted)
                .child(columns(
                    actions_width,
                    [
                        select_all,
                        div()
                            .child(videorc_kit::label::static_text_with_id(
                                "library-column-name",
                                copy::COLUMN_NAME,
                            ))
                            .into_any_element(),
                        div()
                            .child(videorc_kit::label::static_text_with_id(
                                "library-column-scene",
                                copy::COLUMN_SCENE,
                            ))
                            .into_any_element(),
                        div()
                            .child(videorc_kit::label::static_text_with_id(
                                "library-column-duration",
                                copy::COLUMN_DURATION,
                            ))
                            .into_any_element(),
                        div()
                            .child(videorc_kit::label::static_text_with_id(
                                "library-column-size",
                                copy::COLUMN_SIZE,
                            ))
                            .into_any_element(),
                        div()
                            .child(videorc_kit::label::static_text_with_id(
                                "library-column-file",
                                copy::COLUMN_FILE,
                            ))
                            .into_any_element(),
                        div()
                            .child(videorc_kit::label::static_text_with_id(
                                "library-column-actions",
                                copy::COLUMN_ACTIONS,
                            ))
                            .into_any_element(),
                    ],
                ));
            let focused = self.focus.is_focused(window);
            let total = view.rows.len();
            // Kept by the list, not the page: a Library left and opened again
            // starts at its top.
            self.scroll = window
                .use_keyed_state("library-rows-scroll", cx, |_, _| ScrollHandle::new())
                .read(cx)
                .clone();
            self.keep_place(&view.rows);
            let places = self
                .row_heights
                .borrow()
                .places(view.rows.iter().map(|row| row.id.as_str()));
            self.scroll_to_shown_row(&view.rows, &places, window);
            let drawn = places.drawn(
                -f32::from(self.scroll.offset().y),
                f32::from(window.viewport_size().height),
            );
            // The row the list's focus speaks for is always there.
            let away = view
                .rows
                .iter()
                .position(|row| row.active)
                .filter(|index| !drawn.contains(index));
            let ids: Vec<String> = view.rows[drawn.clone()]
                .iter()
                .map(|row| row.id.clone())
                .collect();
            let last = view.rows.last().map(|row| row.id.clone());
            let heights = self.row_heights.clone();
            let at = |top: f32| div().absolute().top(px(top)).left_0().right_0();
            let row = |index: usize, cx: &mut Context<Self>| {
                self.row(
                    &view.rows[index],
                    (index, total),
                    focused,
                    actions_width,
                    t,
                    cx,
                )
            };
            let mut block =
                at(places.top(drawn.start)).on_children_prepainted(move |drawn, window, _| {
                    let drawn = ids
                        .iter()
                        .map(String::as_str)
                        .zip(drawn.iter().map(|bounds| f32::from(bounds.size.height)));
                    if heights.borrow_mut().measured(drawn, last.as_deref()) {
                        window.on_next_frame(|window, _| window.refresh());
                    }
                });
            for index in drawn.clone() {
                block = block.child(row(index, cx));
            }
            let away = away.map(|index| (index, at(places.top(index)).child(row(index, cx))));
            let (before, after) = match away {
                Some((index, away)) if index < drawn.start => (Some(away), None),
                Some((_, away)) => (None, Some(away)),
                None => (None, None),
            };
            let rows = div()
                .id("library-recording-list")
                .role(Role::List)
                .aria_label("Recordings")
                // Only the rows near the view are nodes: the list says how
                // many there are, and each row which one it is.
                .aria_size_of_set(total)
                .relative()
                .w_full()
                .h(px(places.height()))
                // Scrolling takes over from a row still waiting to be shown.
                .on_scroll(cx.listener(|this, _, _, _| this.show(None)))
                .children(before)
                .child(block)
                .children(after);
            panel = panel.child(header).child(
                div().flex_1().min_h(px(0.)).child(
                    ScrollArea::new("library-scroll")
                        .handle(self.scroll.clone())
                        .child(rows),
                ),
            );
        }
        // The honest storage footer: real totals, and Load more beside them,
        // left of where the window's notices stand: "Recording saved" stays
        // until it is closed, and over the button it took its click.
        if view.footer.is_some() || view.load_more.is_some() {
            panel = panel.child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .px(px(size::GUTTER))
                    .when(view.load_more.is_some(), |footer| {
                        footer.pr(px(NOTICE_ROOM))
                    })
                    .py(px(8.))
                    .border_t_1()
                    .border_color(hsla(t.border))
                    .type_scale(text::META)
                    .text_color(muted)
                    .child(
                        div()
                            .min_w(px(0.))
                            .truncate()
                            .children(view.footer.clone().map(|footer| {
                                videorc_kit::label::static_text_with_id("library-footer", footer)
                            })),
                    )
                    .children(view.load_more.map(|label| {
                        Button::new("library-load-more")
                            .variant(ButtonVariant::Outline)
                            .size(ButtonSize::Xs)
                            .label(label)
                            .disabled(!view.load_more_enabled)
                            .on_click(cx.listener(|this, _, _, cx| this.load(false, cx)))
                    })),
            );
        }

        let mut root = root
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::keys))
            .child(self.tabs(cx).child(panel));
        if let Some(rename) = view.rename {
            root = root.child(
                Dialog::new("library-rename", &self.rename_dialog, copy::RENAME_TITLE)
                    .description(copy::RENAME_DESCRIPTION)
                    .size(DialogSize::Sm)
                    // The name field takes focus as it opens (Radix's first
                    // field), so typing renames at once.
                    .initial_focus(self.rename_input.focus_handle(cx))
                    // Enter renames (Win11 VM grind B1).
                    .child(crate::screens::dialogs::submit_on_enter(
                        cx.listener(|this, _, window, cx| this.rename(window, cx)),
                        Input::new("library-name", &self.rename_input)
                            .accessibility_label(copy::RECORDING_NAME_LABEL),
                    ))
                    .footer(
                        Button::new("library-rename-cancel")
                            .label(copy::CANCEL)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.rename_dialog.close(window, cx)
                            })),
                    )
                    // Enter on the focused button renames too (never Cancel).
                    .footer(crate::screens::dialogs::submit_on_enter(
                        cx.listener(|this, _, window, cx| this.rename(window, cx)),
                        Button::new("library-rename-save")
                            .label(copy::RENAME)
                            .disabled(!rename.can_submit)
                            .on_click(cx.listener(|this, _, window, cx| this.rename(window, cx))),
                    )),
            );
        }
        if let Some(delete) = view.delete {
            root = root.child(
                Dialog::new("library-delete", &self.delete_dialog, delete.title)
                    .description(delete.description)
                    .size(DialogSize::Sm)
                    .alert()
                    .child(div().children(delete.names.into_iter().map(|name| div().child(name))))
                    .footer(
                        Button::new("library-delete-cancel")
                            .label(copy::CANCEL)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.delete_dialog.close(window, cx)
                            })),
                    )
                    .footer(
                        Button::new("library-delete-confirm")
                            .label(delete.confirm_label)
                            .disabled(delete.confirm_disabled)
                            .variant(ButtonVariant::Destructive)
                            .on_click(cx.listener(|this, _, window, cx| this.delete(window, cx))),
                    ),
            );
        }
        root.child(self.player.clone())
    }
}

impl LibraryScreen {
    /// A refresh puts new recordings in above the view and takes deleted ones
    /// out: the list scrolls by their height, so what the user looks at stays
    /// where it is. A list at its top stays there and shows what is new.
    fn keep_place(&mut self, rows: &[p::RowView]) {
        let (filter, sort, query, before) = &self.listed;
        let same_view = (*filter, *sort, query) == (self.ui.filter, self.ui.sort, &self.ui.query);
        if same_view && before.iter().eq(rows.iter().map(|row| &row.id)) {
            return;
        }
        let ids: Vec<String> = rows.iter().map(|row| row.id.clone()).collect();
        // A new filter, sort or search is another list, with no place to keep.
        if same_view {
            let offset = self.scroll.offset();
            let scrolled = -f32::from(offset.y);
            let moved = self.row_heights.borrow().moved(before, &ids, scrolled);
            if moved != 0. {
                let to = px(-(scrolled + moved).max(0.));
                self.scroll.set_offset(gpui::point(offset.x, to));
                // Not the user's scrolling, which would end the wait for a
                // row still to be shown.
                if let Some(from) = &mut self.show_from {
                    *from += to - offset.y;
                }
            }
        }
        self.listed = (self.ui.filter, self.ui.sort, self.ui.query.clone(), ids);
    }

    /// Scrolls to the row asked for: when the list has been laid out, so its
    /// height is known, and has the row (a recording just finished may not be
    /// listed yet). Then looks again, until the row stands in view.
    fn scroll_to_shown_row(
        &mut self,
        rows: &[p::RowView],
        places: &rows::Places,
        window: &mut Window,
    ) {
        let Some(id) = &self.show_row else {
            return;
        };
        let index = rows.iter().position(|row| row.id == *id);
        // The scrollbar sends the list no scroll event: a list that moved
        // while the row was not there yet was moved by the user. Unless it now
        // ends above where it stood (a taller window): then the layout put it
        // at its end.
        let at = self.scroll.offset().y;
        let end = -self.scroll.max_offset().y;
        if self.show_from.is_some_and(|from| {
            let at_new_end = from < end && f32::from(end - at).abs() < 1.;
            f32::from(from - at).abs() >= 1. && !at_new_end
        }) {
            self.show(None);
            return;
        }
        let Some(index) = index else {
            self.show_from = Some(at);
            return;
        };
        self.show_from = None;
        let view = self.scroll.bounds().size;
        if view.width <= px(0.) || view.height <= px(0.) {
            window.on_next_frame(|window, _| window.refresh());
            return;
        }
        let offset = self.scroll.offset();
        let scrolled = -f32::from(offset.y);
        let to = places.scroll_to_show(index, scrolled, f32::from(view.height));
        // The view's size is the last frame's, and this one may bring the
        // selection bar in: in place counts from the second look on.
        let in_place = (to - scrolled).abs() < 1.;
        if (in_place && self.show_tries > 0) || self.show_tries == 4 {
            self.show(None);
            return;
        }
        self.show_tries += 1;
        if !in_place {
            self.scroll.set_offset(gpui::point(offset.x, px(-to)));
        }
        window.on_next_frame(|window, _| window.refresh());
    }

    /// `LibraryRow`: one recording on the table's columns
    /// (`LIBRARY_ROW_CLASS`: `border-b py-2`, the accent on hover and
    /// selection).
    #[allow(clippy::too_many_arguments)]
    fn row(
        &self,
        row: &p::RowView,
        (index, total): (usize, usize),
        focused: bool,
        actions_width: f32,
        t: &'static Theme,
        cx: &mut Context<Self>,
    ) -> KebabContextMenu {
        // Reduce noise shows its words where the actions column is wide.
        let wide = actions_width > COLUMN_ACTIONS;
        let muted = hsla(t.muted_foreground);
        let ink = hsla(t.foreground);
        let id = row.id.clone();
        let menu = self.menu(row, cx);
        // The row's own hold (W190): the selection bar's `bulk_hold` speaks
        // only for the picked rows, so with none picked a row under noise
        // cleanup read "in use". The fallback is for a row held for another
        // reason (the live take's own row).
        let reason = if !row.selectable {
            row.hold.unwrap_or("This recording is in use.")
        } else {
            ""
        };
        // Electron's row checkbox is only disabled: the hold's words live in
        // the ⋯ menu and the selection bar. The Checkbox's own reason line
        // spilled out of this narrow column under the poster, over the date
        // (W186), so the cell carries it on hover instead (`DisabledReason`:
        // a disabled control takes no hover).
        let selection = row_control(div().id(SharedString::from(format!("pick-cell-{id}"))))
            .when(!row.selectable, |cell| cell.tooltip(tooltip(reason)))
            .child(
                Checkbox::new(SharedString::from(format!("pick-{id}")))
                    .checked(row.selected)
                    .disabled(!row.selectable)
                    .accessibility_label(format!("Select {}", row.title))
                    .on_change(Self::change(cx, {
                        let id = id.clone();
                        move |this, _, _, cx| this.pick(&id, v::PickModifier::Toggle, cx)
                    })),
            );

        // Name: the poster, the title with its chips, and the meta line.
        let mut title_line = div().min_w(px(0.)).flex().items_center().gap(px(8.)).child(
            div()
                .min_w(px(0.))
                .truncate()
                .text_size(px(14.))
                .line_height(px(20.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(ink)
                .child(row.title.clone()),
        );
        if let Some(chip) = &row.clean_cut {
            let mut badge = Badge::new(chip.label.clone()).variant(BadgeVariant::Outline);
            if chip.working {
                badge = badge.icon(Spinner::new(SharedString::from(format!("cut-{id}"))).size(12.));
            }
            title_line = title_line.child(
                div()
                    .id(SharedString::from(format!("cut-chip-{id}")))
                    .flex_none()
                    .tooltip(tooltip(chip.hint.clone()))
                    .child(badge),
            );
        }
        if let Some(quality) = &row.quality {
            title_line = title_line.child(
                div()
                    .id(SharedString::from(format!("quality-{id}")))
                    .flex_none()
                    .tooltip(tooltip(quality.detail.clone()))
                    .child(Badge::new(quality.label.clone()).variant(BadgeVariant::Warning)),
            );
        }
        let name = div()
            .min_w(px(0.))
            .flex()
            .items_center()
            .gap(px(POSTER_GAP))
            .child(self.poster_cell(row, t, cx))
            .child(
                div()
                    .min_w(px(0.))
                    .flex()
                    .flex_col()
                    .child(title_line)
                    .child(
                        div()
                            .min_w(px(0.))
                            .truncate()
                            .type_scale(text::META)
                            .text_color(muted)
                            .child(videorc_kit::label::static_text_with_id(
                                SharedString::from(format!("meta-{id}")),
                                row.meta.clone(),
                            )),
                    ),
            );
        let scene = div().flex().children(
            row.scene
                .as_ref()
                .map(|scene| Badge::new(scene.text.clone()).variant(BadgeVariant::Outline)),
        );
        // The row's words are nodes of their own: a bare string is drawn but
        // never reaches the accessibility tree.
        let meta = |key: &str, words: String| {
            div().type_scale(text::META).text_color(muted).child(
                videorc_kit::label::static_text_with_id(
                    SharedString::from(format!("{key}-{id}")),
                    words,
                ),
            )
        };
        let file = match &row.file {
            p::FileCell::None => div().into_any_element(),
            p::FileCell::Live { label, tone, pulse } => {
                StatusDot::new(SharedString::from(format!("file-dot-{id}")))
                    .tone(status_tone(*tone))
                    .label(label.clone())
                    .pulse(*pulse)
                    .into_any_element()
            }
            p::FileCell::Finalizing(label) => Badge::new(label.clone())
                .variant(BadgeVariant::Outline)
                .icon(Spinner::new(SharedString::from(format!("file-spin-{id}"))).size(12.))
                .into_any_element(),
            p::FileCell::Problem { label, detail } => div()
                .id(SharedString::from(format!("file-problem-{id}")))
                .tooltip(tooltip(detail.clone()))
                .child(Badge::new(label.clone()).variant(BadgeVariant::Destructive))
                .into_any_element(),
            p::FileCell::Note { label, detail } => div()
                .id(SharedString::from(format!("file-note-{id}")))
                .tooltip(tooltip(detail.clone()))
                .child(Badge::new(label.clone()).variant(BadgeVariant::Outline))
                .into_any_element(),
            p::FileCell::Format(label) => Badge::new(label.clone())
                .variant(BadgeVariant::Outline)
                .into_any_element(),
        };

        // `RowActions`: Play, the noise cleanup button and ⋯.
        let play_off = row.play_reason.is_some() || row.menu_disabled;
        let play_id = id.clone();
        let play = Button::new(SharedString::from(format!("play-{id}")))
            .variant(ButtonVariant::Ghost)
            .size(ButtonSize::Icon)
            .accessibility_label(copy::PLAY_RECORDING)
            .disabled(play_off)
            .tooltip(row.play_reason.unwrap_or(copy::PLAY_IN_DEFAULT_PLAYER))
            .child(icon(
                IconName::PlayFill,
                16.,
                if play_off {
                    hsla(with_alpha(t.foreground, 0.5))
                } else {
                    ink
                },
            ))
            .on_click(
                cx.listener(move |this, _, _, cx| this.external_recording(play_id.clone(), cx)),
            );
        // U18: Reduce noise lives in the row's ⋯ menu. The row keeps a
        // button only while it says something: a cleanup that runs (its
        // spinner) or a cleaned copy to open.
        let noise = row
            .noise
            .as_ref()
            .filter(|noise| {
                noise.busy || noise.direct_action == Some(NoiseCleanupAction::OpenOutput)
            })
            .map(|noise| {
                let direct = noise.direct_action;
                let glyph_ink = if direct.is_some() {
                    ink
                } else {
                    hsla(with_alpha(t.foreground, 0.5))
                };
                let glyph = if noise.premium_locked {
                    icon(IconName::LockKey, 16., glyph_ink).into_any_element()
                } else if noise.busy {
                    Spinner::new(SharedString::from(format!("noise-spin-{id}")))
                        .size(16.)
                        .into_any_element()
                } else {
                    icon(IconName::WaveformSlash, 16., glyph_ink).into_any_element()
                };
                let label = noise.direct_label.clone().unwrap_or_default();
                let mut button = Button::new(SharedString::from(format!("noise-{id}")))
                    .variant(ButtonVariant::Outline)
                    .disabled(direct.is_none())
                    .accessibility_label(if direct == Some(NoiseCleanupAction::OpenOutput) {
                        format!("Open cleaned copy for {}", row.title)
                    } else {
                        format!("Clean up noise in {}", row.title)
                    })
                    .child(glyph);
                button = if wide {
                    button.child(label)
                } else {
                    button.size(ButtonSize::Icon)
                };
                if let Some(help) = noise
                    .disabled_reason
                    .map(str::to_string)
                    .or_else(|| noise.detail.clone())
                {
                    // U17: the reason is read with the button, not only on hover.
                    if direct.is_none() {
                        button = button.accessibility_description(help.clone());
                    }
                    button = button.tooltip(help);
                }
                let noise_id = id.clone();
                button.on_click(cx.listener(move |this, _, window, cx| {
                    if let Some(action) = direct {
                        this.noise_action(&noise_id, action, window, cx);
                    }
                }))
            });
        let actions = div()
            .flex()
            .items_center()
            .justify_end()
            .gap(px(2.))
            .child(row_control(div().flex().child(play)))
            .children(noise.map(|noise| row_control(div().flex().child(noise))))
            .child(row_control(
                div().flex().child(
                    KebabMenu::new(SharedString::from(format!("actions-{id}")), menu.clone())
                        .label(copy::SESSION_ACTIONS)
                        .busy(row.menu_busy || self.busy.contains(&id)),
                ),
            ));

        // Under the whole row, from the title's edge: the Name column is no
        // wider than its poster in a small window (W135).
        let note = |kind: &str, line: &String| {
            div()
                .pl(px(size::GUTTER
                    + COLUMN_SELECT
                    + 8.
                    + POSTER_WIDTH
                    + POSTER_GAP))
                .pr(px(size::GUTTER))
                .type_scale(text::META)
                .text_color(muted)
                .child(videorc_kit::label::static_text_with_id(
                    SharedString::from(format!("{kind}-{}", row.id)),
                    line.clone(),
                ))
        };
        let ended_early = row.ended_early.as_ref();
        let ended_early = ended_early.map(|line| note("ended-early", line));
        let sound_missing = row.sound_missing.as_ref();
        let sound_missing = sound_missing.map(|line| note("sound-missing", line));
        // Electron's LIBRARY_ROW_CLASS: a picked or revealed row is tinted;
        // the active row only shows the inset focus ring, and only while the
        // list has focus from a key (`focus-visible`), not on opening.
        let highlight = row.selected || row.revealed;
        let ring = row.active && focused && self.keyboard_focus;
        let line = div()
            .id(SharedString::from(format!("session-{id}")))
            .debug_selector(|| format!("session-{id}"))
            .role(Role::ListItem)
            .aria_label(row.title.clone())
            // Counted from 0: each platform's adapter adds the 1.
            .aria_position_in_set(index)
            .aria_selected(row.selected)
            .when(row.active && focused, |line| line.aria_active_descendant())
            .w_full()
            .py(px(8.))
            .when(index + 1 < total, |line| {
                line.border_b_1().border_color(hsla(t.border))
            })
            .when(highlight, |line| line.bg(hsla(t.accent)))
            .when(ring, |line| {
                line.shadow(vec![videorc_kit::chrome::focus_ring(t)])
            })
            .hover(|style| style.bg(hsla(t.accent)))
            .child(columns(
                actions_width,
                [
                    selection.into_any_element(),
                    name.into_any_element(),
                    scene.into_any_element(),
                    meta("duration", row.duration.clone())
                        .tabular_nums()
                        .into_any_element(),
                    meta("size", row.size.clone())
                        .tabular_nums()
                        .into_any_element(),
                    file,
                    actions.into_any_element(),
                ],
            ))
            .children(ended_early)
            .children(sound_missing)
            .on_click(
                cx.listener(move |this, event: &gpui::ClickEvent, window, cx| {
                    let m = event.modifiers();
                    this.pick(
                        &id,
                        v::pick_modifier(
                            m.shift,
                            if cfg!(target_os = "macos") {
                                m.platform
                            } else {
                                m.control
                            },
                        ),
                        cx,
                    );
                    this.keyboard_focus = !matches!(event, gpui::ClickEvent::Mouse(_));
                    this.focus.focus(window, cx);
                    if matches!(event,gpui::ClickEvent::Mouse(event) if event.up.click_count==2) {
                        this.external_recording(id.clone(), cx);
                    }
                }),
            );
        // The right-click menu is the same list as ⋯.
        KebabContextMenu::new(
            SharedString::from(format!("context-{}", row.id)),
            menu,
            line,
        )
    }
}

/// Electron's icons for the row menu (`components/icons.tsx`): Play, the
/// Sidekick page's UserSound, Scissors for Clean cut, BookmarkSimple,
/// FolderOpen, WaveformSlash, FileVideo, ChatCircle, PencilSimple, Copy,
/// CheckCircle, ArrowCounterClockwise and Trash. Repair's Wrench isn't in
/// the kit's set yet.
/// The item's icon; `page` is app-core's name for it, which says when noise
/// cleanup is the Premium lock.
fn menu_icon(id: MenuId, page: &str) -> Option<IconName> {
    Some(match id {
        MenuId::NoiseCleanup if page == "lock" => IconName::LockKey,
        MenuId::Play => IconName::Play,
        MenuId::BuddyReport => IconName::UserSound,
        MenuId::CleanCut | MenuId::ReviewCleanCut => IconName::Scissors,
        MenuId::Markers => IconName::BookmarkSimple,
        MenuId::Reveal => IconName::FolderOpen,
        MenuId::NoiseCleanup => IconName::WaveformSlash,
        MenuId::ExportMp4 => IconName::FileVideo,
        MenuId::StreamManager => IconName::ChatCircle,
        MenuId::Rename => IconName::PencilSimple,
        MenuId::Duplicate => IconName::Copy,
        MenuId::Check => IconName::CheckCircle,
        MenuId::Restore => IconName::ArrowCounterClockwise,
        MenuId::Delete => IconName::Trash,
        MenuId::Repair => return None,
    })
}

#[cfg(test)]
mod tests {
    use std::{cell::Cell, rc::Rc};

    use gpui::{
        Context, IntoElement, Modifiers, Render, TestAppContext, VisualTestContext, Window, div,
        prelude::*, px,
    };
    use videorc_kit::{
        Checkbox,
        button::{Button, ButtonSize},
        kebab_menu::{KebabMenu, KebabMenuItem},
    };

    use super::row_control;

    /// A Library row's shape: the row picks on click; its checkbox, its
    /// noise cleanup button and ⋯ sit in `row_control`, as `row()` puts them.
    struct Row {
        picks: Rc<Cell<usize>>,
        presses: Rc<Cell<usize>>,
        toggles: Rc<Cell<usize>>,
    }

    impl Render for Row {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let picks = self.picks.clone();
            let presses = self.presses.clone();
            let toggles = self.toggles.clone();
            div()
                .id("session-a")
                .w(px(600.))
                .h(px(48.))
                .flex()
                .items_center()
                .gap(px(40.))
                .on_click(move |_, _, _| picks.set(picks.get() + 1))
                .child(
                    row_control(div().id("pick-cell-a").debug_selector(|| "pick".into())).child(
                        Checkbox::new("pick-a")
                            .on_change(move |_, _, _| toggles.set(toggles.get() + 1)),
                    ),
                )
                .child(
                    row_control(div().flex().debug_selector(|| "noise".into())).child(
                        Button::new("noise-a")
                            .size(ButtonSize::Icon)
                            .label("Reduce noise")
                            .on_click(move |_, _, _| presses.set(presses.get() + 1)),
                    ),
                )
                .child(
                    row_control(div().flex().debug_selector(|| "kebab".into())).child(
                        KebabMenu::new(
                            "actions-a",
                            vec![KebabMenuItem::new("rename", "Rename", |_, _| {})],
                        )
                        .label("Session actions"),
                    ),
                )
                .child(
                    div()
                        .w(px(200.))
                        .h(px(20.))
                        .debug_selector(|| "name".into()),
                )
        }
    }

    fn click(window: &mut VisualTestContext, selector: &'static str) {
        let bounds = window.debug_bounds(selector).expect(selector);
        window.simulate_click(bounds.center(), Modifiers::default());
        window.run_until_parked();
    }

    /// W190, Electron's `fromRowControl`: pressing a row's own button (here
    /// "Reduce noise"), its checkbox or ⋯ runs that control and never the
    /// row's pick, so the selection stays as it was; the row itself still
    /// picks on a click anywhere else.
    #[gpui::test]
    fn a_row_control_press_leaves_the_row_unpicked(cx: &mut TestAppContext) {
        cx.update(videorc_kit::init);
        let picks = Rc::new(Cell::new(0));
        let presses = Rc::new(Cell::new(0));
        let toggles = Rc::new(Cell::new(0));
        let (_, window) = cx.add_window_view(|_, _| Row {
            picks: picks.clone(),
            presses: presses.clone(),
            toggles: toggles.clone(),
        });
        window.run_until_parked();

        click(window, "noise");
        assert_eq!(presses.get(), 1, "the button ran");
        assert_eq!(picks.get(), 0, "the button's press did not pick the row");

        click(window, "pick");
        assert_eq!(toggles.get(), 1, "the checkbox toggled");
        assert_eq!(picks.get(), 0, "the checkbox did not also pick the row");

        click(window, "kebab");
        assert_eq!(picks.get(), 0, "⋯ did not pick the row");
        window.simulate_keystrokes("escape");
        window.run_until_parked();

        click(window, "name");
        assert_eq!(picks.get(), 1, "the row still picks on its own cells");
    }
}
