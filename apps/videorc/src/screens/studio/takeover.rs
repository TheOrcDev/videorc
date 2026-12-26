//! The Takeover section (`session-panel.tsx`'s `TakeoverSection`): the
//! takeover on-air switch, its one home (the Images page manages the
//! images; this flips them). It works mid-session: a takeover only needs the
//! backend, and it replaces the output whatever the scene.

use std::sync::Arc;

use gpui::{
    AnyElement, Context, EventEmitter, FontWeight, Hsla, SharedString, TextRun, Window, div,
    prelude::*, px,
};
use videorc_app_core::nav::PageId;
use videorc_app_core::studio::countdown as countdown_view;
use videorc_app_core::studio::fixed_picture;
use videorc_app_core::studio::video_takeover;
use videorc_app_core::studio::{StudioBackend, connection_blocked_reason};
use videorc_app_core::{BackendClient, BackendEvent, StudioSnapshot};
use videorc_kit::icon::{IconName, icon};
use videorc_kit::input::{Input, InputState};
use videorc_kit::label::{static_text, static_text_with_id};
use videorc_kit::popover::Popover;
use videorc_kit::select::Select;
use videorc_kit::theme::{self, TypeScale, hsla};
use videorc_kit::tokens::text;
use videorc_kit::{Button, ButtonSize, ButtonVariant, PanelSection};
use videorc_protocol::{ScreenPlayback, StreamScreen, StreamScreenStatus};

use super::transport::{AppStudio, OpenPage};
use crate::app::bridge::Mirror;

pub const TITLE: &str = "Takeover";
pub const EMPTY: &str = "No takeovers yet.";
pub const ADD_IN_IMAGES: &str = "Add in Images";
/// `OpenPageCog label="Open Images"`.
pub const OPEN_IMAGES: &str = "Open Images";
pub const IDLE_HINT: &str =
    "Click a takeover to cover the output. Works while you’re recording or live.";

/// One takeover button.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TakeoverButton {
    pub id: String,
    pub name: String,
    /// On air: the button is filled, and a click returns to the scene.
    pub active: bool,
    /// Plan 268: a video takeover (the play icon).
    pub video: bool,
    /// The words on the button: the name, cut with "…" to fit the panel
    /// (smoke 2026-12-20); the full name is its tooltip and its label for
    /// screen readers.
    pub label: String,
}

/// The widest a takeover button's words may be: the inspector's widest
/// (320) less the panel's padding (32) and the button's own pads, icon and
/// gap (48).
pub const TAKEOVER_LABEL_MAX_PX: f32 = super::layout::INSPECTOR_MAX_PX - 80.;

/// `words`, or the longest start of it that fits `max` with "…" after it.
pub fn fit_label(words: &str, max: f32, measure: impl Fn(&str) -> f32) -> String {
    if measure(words) <= max {
        return words.to_string();
    }
    let ends: Vec<usize> = words
        .char_indices()
        .map(|(index, _)| index)
        .skip(1)
        .chain(std::iter::once(words.len()))
        .collect();
    // The longest prefix (by characters) whose cut form fits.
    let (mut low, mut high) = (0usize, ends.len());
    while low < high {
        let mid = (low + high).div_ceil(2);
        let cut = format!("{}…", words[..ends[mid - 1]].trim_end());
        if measure(&cut) <= max {
            low = mid;
        } else {
            high = mid - 1;
        }
    }
    if low == 0 {
        return "…".to_string();
    }
    format!("{}…", words[..ends[low - 1]].trim_end())
}

/// The width `words` take on a default Button (14 px, medium).
fn button_text_width(window: &Window, words: &str, ink: Hsla) -> f32 {
    if words.is_empty() {
        return 0.;
    }
    let mut font = gpui::font(videorc_kit::FONT);
    font.weight = FontWeight::MEDIUM;
    let run = TextRun {
        len: words.len(),
        font,
        color: ink,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    f32::from(
        window
            .text_system()
            .shape_line(SharedString::from(words.to_string()), px(14.), &[run], None)
            .width(),
    )
}

/// `useTakeovers`: the takeovers that can go on air, and the line that says
/// what a click does.
#[derive(Debug, Clone, PartialEq)]
pub struct TakeoverView {
    pub buttons: Vec<TakeoverButton>,
    /// The buttons are off while Videorc is away, and say why.
    pub disconnected: Option<String>,
    pub hint: String,
    /// Plan 268: how far the video takeover on air is, 0 to 1.
    pub progress: Option<f32>,
}

impl TakeoverView {
    pub fn of(
        screens: &[StreamScreen],
        active: Option<&StreamScreen>,
        disconnected: Option<&str>,
        playback: Option<&ScreenPlayback>,
    ) -> Self {
        let buttons = screens
            .iter()
            .filter(|screen| screen.status != StreamScreenStatus::Missing)
            .map(|screen| TakeoverButton {
                id: screen.id.clone(),
                name: screen.name.clone(),
                active: active.is_some_and(|on| on.id == screen.id),
                video: screen.is_video(),
                label: screen.name.clone(),
            })
            .collect();
        let playing = active.and_then(|on| video_takeover::playback_for(on, playback));
        let hint = match (disconnected, active) {
            (Some(reason), _) => {
                format!("{reason} Takeovers work once Videorc is connected.")
            }
            (None, Some(on)) => match playing {
                Some(playback) => video_takeover::playing_hint(&on.name, playback),
                None => format!("{} is covering the output. Click it to return.", on.name),
            },
            (None, None) => IDLE_HINT.to_string(),
        };
        Self {
            buttons,
            disconnected: disconnected.map(str::to_string),
            hint,
            progress: playing
                .filter(|playback| !playback.loop_playback)
                .map(video_takeover::progress),
        }
    }
}

/// What the section follows from the snapshot: the connection's reason, and
/// which connection it is (a new one holds a fresh list).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TakeoverLink {
    pub disconnected: Option<&'static str>,
    pub generation: u64,
    #[cfg(debug_assertions)]
    pub empty_for_smoke: bool,
}

impl TakeoverLink {
    pub fn of(snapshot: &StudioSnapshot) -> Self {
        Self {
            disconnected: connection_blocked_reason(&snapshot.connection),
            generation: snapshot.connection_generation,
            #[cfg(debug_assertions)]
            empty_for_smoke: snapshot.smoke_empty_takeovers,
        }
    }
}

/// The backend's takeover news (`use-studio.tsx` follows both): the list
/// after an import, rename, reorder or delete anywhere, and the takeover on
/// air after a Stream Deck, phone remote or agent flips it.
/// Plan 268 adds where the video takeover on air is and the countdown.
pub const EVENTS: [&str; 4] = [
    "screens.changed",
    "screens.active.changed",
    video_takeover::PLAYBACK_EVENT,
    countdown_view::CHANGED_EVENT,
];

/// What one takeover event says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TakeoverNews {
    Screens(Vec<StreamScreen>),
    Active(Option<StreamScreen>),
    /// Plan 268: the video takeover's position, or `None` when it stopped.
    Playback(Option<ScreenPlayback>),
    /// Plan 268: the countdown's state.
    Countdown(countdown_view::CountdownStatus),
}

impl TakeoverNews {
    /// The news in `event`, or None for another event or a payload that
    /// doesn't read (the next refresh puts it right).
    pub fn of(event: &str, payload: serde_json::Value) -> Option<Self> {
        match event {
            "screens.changed" => serde_json::from_value(payload).ok().map(Self::Screens),
            "screens.active.changed" => serde_json::from_value(payload).ok().map(Self::Active),
            video_takeover::PLAYBACK_EVENT => {
                serde_json::from_value(payload).ok().map(Self::Playback)
            }
            countdown_view::CHANGED_EVENT => {
                serde_json::from_value(payload).ok().map(Self::Countdown)
            }
            _ => None,
        }
    }
}

pub struct TakeoverSection {
    /// Plan 268 C2: the scenes the countdown can end on.
    studio: Arc<AppStudio>,
    backend: Arc<BackendClient>,
    runtime: tokio::runtime::Handle,
    link: gpui::Entity<Mirror<TakeoverLink>>,
    screens: Vec<StreamScreen>,
    active: Option<StreamScreen>,
    /// Plan 268: where the video takeover on air is.
    playback: Option<ScreenPlayback>,
    /// Plan 268 C2: the countdown, its popover and its setup.
    countdown: countdown_view::CountdownStatus,
    countdown_open: bool,
    countdown_title: Option<gpui::Entity<InputState>>,
    countdown_length_ms: u64,
    countdown_behind: String,
    countdown_ends: Option<String>,
    countdown_error: Option<String>,
}

impl EventEmitter<OpenPage> for TakeoverSection {}

impl TakeoverSection {
    pub fn new(
        studio: Arc<AppStudio>,
        backend: Arc<BackendClient>,
        runtime: tokio::runtime::Handle,
        link: gpui::Entity<Mirror<TakeoverLink>>,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe(&link, |section, link, cx| {
            if link.read(cx).value().disconnected.is_none() {
                section.refresh(cx);
            }
            cx.notify();
        })
        .detach();
        let mut events = backend.subscribe();
        cx.spawn(async move |this, cx| {
            loop {
                let event = match events.recv().await {
                    Ok(event) => event,
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                };
                // Only the takeover news hops to the UI thread.
                if !crate::app::backend_events::is_named(&event, &EVENTS) {
                    continue;
                }
                let BackendEvent::Untyped { event, payload } = event else {
                    continue;
                };
                let Some(news) = TakeoverNews::of(&event, payload) else {
                    continue;
                };
                if this
                    .update(cx, |section, cx| section.apply(news, cx))
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        let mut section = Self {
            studio,
            backend,
            runtime,
            link,
            screens: Vec::new(),
            active: None,
            playback: None,
            countdown: countdown_view::CountdownStatus::default(),
            countdown_open: false,
            countdown_title: None,
            countdown_length_ms: countdown_view::DEFAULT_LENGTH_MS,
            countdown_behind: countdown_view::STILL_VALUE.to_string(),
            countdown_ends: None,
            countdown_error: None,
        };
        section.refresh(cx);
        section
    }

    /// Reads the takeovers and the one on air again.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let backend = self.backend.clone();
        let read = self.runtime.spawn(async move {
            let screens = backend.screens_list().await;
            let active = backend.screens_active().await;
            // Plan 268: a countdown holding 0:00 sends no more news, so a
            // reconnect reads it to keep Stop in reach.
            let countdown = backend
                .request(countdown_view::STATUS_METHOD, serde_json::json!({}))
                .await;
            (screens, active, countdown)
        });
        cx.spawn(async move |this, cx| {
            let Ok((screens, active, countdown)) = read.await else {
                return;
            };
            this.update(cx, |section, cx| {
                if let Ok(status) = countdown {
                    section.countdown = countdown_view::status_from_answer(status);
                }
                match screens {
                    Ok(screens) => section.screens = screens,
                    Err(error) => eprintln!("[videorc-app] Takeover list: {error}"),
                }
                match active {
                    Ok(active) => section.active = active,
                    Err(error) => eprintln!("[videorc-app] Takeover on air: {error}"),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn apply(&mut self, news: TakeoverNews, cx: &mut Context<Self>) {
        match news {
            TakeoverNews::Screens(screens) => self.screens = screens,
            TakeoverNews::Active(active) => {
                // A playback for a takeover no longer on air is over.
                if self
                    .playback
                    .as_ref()
                    .is_some_and(|p| active.as_ref().is_none_or(|on| on.id != p.screen_id))
                {
                    self.playback = None;
                }
                self.active = active;
            }
            TakeoverNews::Playback(playback) => self.playback = playback,
            TakeoverNews::Countdown(countdown) => self.countdown = countdown,
        }
        cx.notify();
    }

    /// Puts `id` on air, or returns to the scene when it already is.
    fn flip(&mut self, id: String, active: bool, cx: &mut Context<Self>) {
        let backend = self.backend.clone();
        let answer = self.runtime.spawn(async move {
            if active {
                backend.screens_clear().await.map(|()| None)
            } else {
                backend.screens_activate(&id).await.map(Some)
            }
        });
        cx.spawn(async move |this, cx| {
            let Ok(answer) = answer.await else {
                return;
            };
            this.update(cx, |section, cx| match answer {
                Ok(on_air) => {
                    section.active = on_air;
                    cx.notify();
                }
                Err(error) => {
                    eprintln!("[videorc-app] Takeover: {error}");
                    if error.code == fixed_picture::TAKEOVER_REFUSED_CODE {
                        section
                            .studio
                            .post_notice(vec![fixed_picture::takeover_notice()]);
                    }
                    section.refresh(cx);
                }
            })
            .ok();
        })
        .detach();
    }
}

impl TakeoverSection {
    fn render_default(
        &mut self,
        theme: &videorc_kit::tokens::Theme,
        view: TakeoverView,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let muted = hsla(theme.muted_foreground);
        let ghost_ink = hsla(theme.foreground);
        let outline_ink = hsla(theme.foreground);
        let default_ink = hsla(theme.chrome_fill_ink);
        let countdown = self.countdown_popover(view.disconnected.is_some(), cx);
        let section = PanelSection::new("studio-takeover").title(TITLE).action(
            div()
                .flex()
                .items_center()
                .gap(px(4.))
                .child(countdown)
                .child(
                    Button::new("takeover-open-images")
                        .variant(ButtonVariant::Ghost)
                        .size(ButtonSize::IconXs)
                        .accessibility_label(OPEN_IMAGES)
                        .tooltip(OPEN_IMAGES)
                        .child(icon(IconName::GearSix, 16., ghost_ink))
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(OpenPage::of(PageId::Assets)))),
                ),
        );
        if view.buttons.is_empty() {
            return section
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .type_scale(text::META)
                        .text_color(muted)
                        .child(icon(IconName::ImageSquare, 14., muted))
                        .child(div().min_w_0().child(static_text(EMPTY)))
                        .child(
                            Button::new("takeover-add-in-images")
                                .variant(ButtonVariant::Outline)
                                .size(ButtonSize::Xs)
                                .label(ADD_IN_IMAGES)
                                .on_click(
                                    cx.listener(|_, _, _, cx| {
                                        cx.emit(OpenPage::of(PageId::Assets))
                                    }),
                                ),
                        ),
                )
                .into_any_element();
        }
        let disconnected = view.disconnected.clone();
        let mut row = div().flex().flex_wrap().gap(px(6.));
        for (index, button) in view.buttons.into_iter().enumerate() {
            let TakeoverButton {
                id,
                name,
                active,
                video,
                label,
            } = button;
            let cut = label != name;
            let ink: Hsla = if active { default_ink } else { outline_ink };
            row = row.child(
                Button::new(("takeover", index))
                    .variant(if active {
                        ButtonVariant::Default
                    } else {
                        ButtonVariant::Outline
                    })
                    .accessibility_label(name.clone())
                    .child(icon(
                        if video {
                            IconName::Play
                        } else {
                            IconName::ImageSquare
                        },
                        16.,
                        ink,
                    ))
                    .child(label)
                    .disabled(disconnected.is_some())
                    .when(cut && disconnected.is_none(), |button| {
                        button.tooltip(name.clone())
                    })
                    .when_some(disconnected.clone(), |button, reason| {
                        button.tooltip(reason)
                    })
                    .on_click(
                        cx.listener(move |section, _, _, cx| section.flip(id.clone(), active, cx)),
                    ),
            );
        }
        // Plan 268: a thin bar under the buttons while a video plays (the
        // sound pad's bar).
        let progress = view.progress.map(|progress| {
            div()
                .id("takeover-progress")
                .h(px(2.))
                .w_full()
                .rounded_full()
                .bg(hsla(theme.muted))
                .child(
                    div()
                        .h_full()
                        .rounded_full()
                        .bg(hsla(theme.foreground))
                        .w(gpui::relative(progress)),
                )
        });
        section
            .child(row)
            .children(progress)
            .child(
                div()
                    .min_h(px(32.))
                    .type_scale(text::META)
                    .text_color(muted)
                    // Words a screen reader reads, as Electron's line is.
                    .child(static_text_with_id("takeover-hint", view.hint)),
            )
            .into_any_element()
    }
}

/// Plan 268 C2: the countdown's popover in the Takeover header.
impl TakeoverSection {
    fn countdown_popover(&mut self, disconnected: bool, cx: &mut Context<Self>) -> AnyElement {
        let entity = cx.entity().downgrade();
        let content_entity = entity.clone();
        let running = self.countdown.running;
        let label: SharedString = if running {
            countdown_view::format_clock(self.countdown.remaining_ms).into()
        } else {
            countdown_view::COUNTDOWN.into()
        };
        Popover::new("takeover-countdown")
            .open(self.countdown_open)
            .width(320.)
            .on_open_change(move |open, _, cx| {
                let _ = entity.update(cx, |section, cx| {
                    section.countdown_open = open;
                    section.countdown_error = None;
                    cx.notify();
                });
            })
            .trigger(
                Button::new("takeover-countdown-trigger")
                    .variant(ButtonVariant::Ghost)
                    .size(ButtonSize::Xs)
                    .icon(IconName::ArrowCounterClockwise)
                    .label(label.clone())
                    .accessibility_label(countdown_view::COUNTDOWN)
                    .disabled(disconnected),
            )
            .content(move |window, cx| {
                content_entity
                    .update(cx, |section, cx| section.countdown_body(window, cx))
                    .unwrap_or_else(|_| div().into_any_element())
            })
            .into_any_element()
    }

    fn countdown_body(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = theme::resolve(None, window, cx);
        let muted = hsla(t.muted_foreground);
        let label = |words: &'static str| {
            div()
                .type_scale(text::META)
                .text_color(muted)
                .child(static_text(words))
        };
        if self.countdown.running {
            let clock = countdown_view::format_clock(self.countdown.remaining_ms);
            return div()
                .flex()
                .flex_col()
                .gap(px(10.))
                .child(label(countdown_view::COUNTDOWN))
                .child(div().type_scale(text::SECTION).child(static_text_with_id(
                    "countdown-clock",
                    format!(
                        "{} · {clock}",
                        if self.countdown.title.is_empty() {
                            countdown_view::COUNTDOWN.to_string()
                        } else {
                            self.countdown.title.clone()
                        }
                    ),
                )))
                .child(
                    div()
                        .flex()
                        .gap(px(6.))
                        .child(
                            Button::new("countdown-add-minute")
                                .variant(ButtonVariant::Outline)
                                .size(ButtonSize::Xs)
                                .label(countdown_view::ADD_MINUTE)
                                .on_click(cx.listener(|section, _, _, cx| {
                                    section.countdown_request(
                                        "countdown.extend",
                                        serde_json::json!({ "deltaMs": 60_000 }),
                                        cx,
                                    );
                                })),
                        )
                        .child(
                            Button::new("countdown-stop")
                                .variant(ButtonVariant::Outline)
                                .size(ButtonSize::Xs)
                                .label(countdown_view::STOP)
                                .on_click(cx.listener(|section, _, _, cx| {
                                    section.countdown_request(
                                        "countdown.stop",
                                        serde_json::json!({}),
                                        cx,
                                    );
                                })),
                        ),
                )
                .into_any_element();
        }

        let title = self
            .countdown_title
            .get_or_insert_with(|| {
                cx.new(|cx| {
                    let mut state =
                        InputState::new(window, cx).placeholder(countdown_view::DEFAULT_TITLE);
                    state.set_value(countdown_view::DEFAULT_TITLE, window, cx);
                    state
                })
            })
            .clone();
        let scenes = self.studio.scenes();
        let ends = self
            .countdown_ends
            .clone()
            .or_else(|| scenes.on_stream_id.clone())
            .unwrap_or_else(|| countdown_view::STAY_VALUE.to_string());
        let stay = ends == countdown_view::STAY_VALUE;

        let mut chips = div().flex().flex_wrap().gap(px(6.));
        for minutes in countdown_view::LENGTH_CHIPS_MIN {
            let ms = minutes * 60_000;
            let selected = self.countdown_length_ms == ms;
            chips = chips.child(
                Button::new(SharedString::from(format!("countdown-length-{minutes}")))
                    .variant(if selected {
                        ButtonVariant::Default
                    } else {
                        ButtonVariant::Outline
                    })
                    .size(ButtonSize::Xs)
                    .label(countdown_view::chip_label(minutes))
                    .on_click(cx.listener(move |section, _, _, cx| {
                        section.countdown_length_ms = ms;
                        cx.notify();
                    })),
            );
        }

        let mut behind = Select::new("countdown-behind")
            .accessibility_label(countdown_view::BEHIND_LABEL)
            .full_width(true)
            .value(Some(SharedString::from(self.countdown_behind.clone())))
            .option(countdown_view::STILL_VALUE, countdown_view::STILL)
            .on_change({
                let entity = cx.entity().downgrade();
                move |value, _, cx| {
                    let _ = entity.update(cx, |section, cx| {
                        section.countdown_behind = value.to_string();
                        cx.notify();
                    });
                }
            });
        for screen in self
            .screens
            .iter()
            .filter(|screen| screen.status == StreamScreenStatus::Ready && !screen.is_video())
        {
            behind = behind.option(screen.id.clone(), screen.name.clone());
        }

        let mut when = Select::new("countdown-ends")
            .accessibility_label(countdown_view::WHEN_IT_ENDS)
            .full_width(true)
            .value(Some(SharedString::from(ends.clone())));
        for scene in &scenes.scenes {
            when = when.option(scene.id.clone(), format!("Show scene: {}", scene.name));
        }
        when = when
            .option(countdown_view::STAY_VALUE, countdown_view::STAY)
            .on_change({
                let entity = cx.entity().downgrade();
                move |value, _, cx| {
                    let _ = entity.update(cx, |section, cx| {
                        section.countdown_ends = Some(value.to_string());
                        cx.notify();
                    });
                }
            });

        let error = self.countdown_error.clone();
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(label(countdown_view::TITLE_LABEL))
            .child(Input::new("countdown-title", &title))
            .child(label(countdown_view::LENGTH_LABEL))
            .child(chips)
            .child(label(countdown_view::BEHIND_LABEL))
            .child(behind)
            .child(label(countdown_view::WHEN_IT_ENDS))
            .child(when)
            .child(
                div()
                    .type_scale(text::META)
                    .text_color(muted)
                    .child(static_text(if stay {
                        countdown_view::STAY_LINE
                    } else {
                        countdown_view::ENDS_LINE
                    })),
            )
            .children(error.map(|error| {
                div()
                    .type_scale(text::META)
                    .text_color(muted)
                    .child(static_text_with_id("countdown-error", error))
            }))
            .child(
                Button::new("countdown-start")
                    .variant(ButtonVariant::Default)
                    .label(countdown_view::START)
                    .on_click(cx.listener(move |section, _, _, cx| {
                        let title = section
                            .countdown_title
                            .as_ref()
                            .map(|input| input.read(cx).value().to_string())
                            .unwrap_or_default();
                        let params = countdown_view::start_params(
                            &title,
                            section.countdown_length_ms,
                            &section.countdown_behind,
                            &ends,
                        );
                        section.countdown_request("countdown.start", params, cx);
                    })),
            )
            .into_any_element()
    }

    /// One countdown request; the answer is the new status, a refusal its
    /// sentence in the popover.
    fn countdown_request(
        &mut self,
        method: &'static str,
        params: serde_json::Value,
        cx: &mut Context<Self>,
    ) {
        let backend = self.backend.clone();
        let answer = self
            .runtime
            .spawn(async move { backend.request(method, params).await });
        cx.spawn(async move |this, cx| {
            let Ok(answer) = answer.await else {
                return;
            };
            this.update(cx, |section, cx| {
                match answer {
                    Ok(value) => {
                        section.countdown = serde_json::from_value(value).unwrap_or_default();
                        section.countdown_error = None;
                    }
                    Err(error) => section.countdown_error = Some(error.message),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}

impl Render for TakeoverSection {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = theme::resolve(None, window, cx);
        let link = self.link.read(cx).value().clone();
        #[cfg(debug_assertions)]
        let view = if link.empty_for_smoke {
            TakeoverView::of(&[], None, link.disconnected, None)
        } else {
            TakeoverView::of(
                &self.screens,
                self.active.as_ref(),
                link.disconnected,
                self.playback.as_ref(),
            )
        };
        #[cfg(not(debug_assertions))]
        let view = TakeoverView::of(
            &self.screens,
            self.active.as_ref(),
            link.disconnected,
            self.playback.as_ref(),
        );
        let mut view = view;
        let ink = hsla(theme.foreground);
        for button in &mut view.buttons {
            button.label = fit_label(&button.name, TAKEOVER_LABEL_MAX_PX, |words| {
                button_text_width(window, words, ink)
            });
        }
        self.render_default(theme, view, cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn screen(id: &str, name: &str, status: StreamScreenStatus) -> StreamScreen {
        StreamScreen {
            id: id.to_string(),
            name: name.to_string(),
            image_path: String::new(),
            thumbnail_path: None,
            sort_order: 0,
            status,
            created_at: String::new(),
            updated_at: String::new(),
            video: None,
        }
    }

    #[test]
    fn the_list_and_the_takeover_on_air_follow_their_events() {
        let intro = screen("a", "Intro", StreamScreenStatus::Ready);
        let list = serde_json::to_value(vec![intro.clone()]).unwrap();
        assert_eq!(
            TakeoverNews::of("screens.changed", list),
            Some(TakeoverNews::Screens(vec![intro.clone()]))
        );
        let on_air = serde_json::to_value(Some(intro.clone())).unwrap();
        assert_eq!(
            TakeoverNews::of("screens.active.changed", on_air),
            Some(TakeoverNews::Active(Some(intro)))
        );
        // Back to the scene: the active takeover is null.
        assert_eq!(
            TakeoverNews::of("screens.active.changed", serde_json::Value::Null),
            Some(TakeoverNews::Active(None))
        );
        assert_eq!(
            TakeoverNews::of("banners.changed", serde_json::json!([])),
            None
        );
        // Both are on the Studio's include list, so the socket hears them.
        for name in EVENTS {
            assert!(videorc_app_core::studio::STUDIO_EVENTS.contains(&name));
        }
    }

    /// Review fix: the section follows the video's position and the
    /// countdown, including the playback ending (`null`).
    #[test]
    fn playback_and_countdown_news_read() {
        let playing = serde_json::json!({
            "screenId": "a", "positionMs": 1000, "durationMs": 42000,
            "playing": true, "loopPlayback": false
        });
        assert!(matches!(
            TakeoverNews::of(video_takeover::PLAYBACK_EVENT, playing),
            Some(TakeoverNews::Playback(Some(_)))
        ));
        assert_eq!(
            TakeoverNews::of(video_takeover::PLAYBACK_EVENT, serde_json::Value::Null),
            Some(TakeoverNews::Playback(None))
        );
        let Some(TakeoverNews::Countdown(status)) = TakeoverNews::of(
            countdown_view::CHANGED_EVENT,
            serde_json::json!({ "running": true, "title": "Starting soon", "remainingMs": 0 }),
        ) else {
            panic!("countdown news");
        };
        assert!(status.running);
    }

    #[test]
    fn missing_takeovers_never_show() {
        let screens = [
            screen("a", "Intro", StreamScreenStatus::Ready),
            screen("b", "Gone", StreamScreenStatus::Missing),
        ];
        let view = TakeoverView::of(&screens, None, None, None);
        let names: Vec<_> = view.buttons.iter().map(|b| b.name.as_str()).collect();
        assert_eq!(names, ["Intro"]);
        assert_eq!(view.hint, IDLE_HINT);
    }

    #[test]
    fn the_hint_names_the_takeover_on_air() {
        let intro = screen("a", "Intro", StreamScreenStatus::Ready);
        let view = TakeoverView::of(std::slice::from_ref(&intro), Some(&intro), None, None);
        assert!(view.buttons[0].active);
        assert_eq!(
            view.hint,
            "Intro is covering the output. Click it to return."
        );
    }

    #[test]
    fn away_says_why_and_turns_the_buttons_off() {
        let intro = screen("a", "Intro", StreamScreenStatus::Ready);
        let view = TakeoverView::of(
            std::slice::from_ref(&intro),
            Some(&intro),
            Some("Videorc is reconnecting."),
            None,
        );
        assert_eq!(
            view.disconnected.as_deref(),
            Some("Videorc is reconnecting.")
        );
        assert_eq!(
            view.hint,
            "Videorc is reconnecting. Takeovers work once Videorc is connected."
        );
    }

    #[test]
    fn a_playing_video_says_whats_left_and_shows_its_progress() {
        let mut intro = screen("a", "Intro", StreamScreenStatus::Ready);
        intro.video = Some(videorc_protocol::StreamScreenVideo {
            file_path: String::new(),
            duration_ms: 42_000,
            width: 1920,
            height: 1080,
            fps_milli: 30_000,
            audio_path: None,
            audio_offset_ms: 0,
            level_db: 0.0,
            volume_db: 0.0,
            loop_playback: false,
        });
        let playback = ScreenPlayback {
            screen_id: "a".into(),
            position_ms: 21_000,
            duration_ms: 42_000,
            playing: true,
            loop_playback: false,
        };
        let view = TakeoverView::of(
            std::slice::from_ref(&intro),
            Some(&intro),
            None,
            Some(&playback),
        );
        assert!(view.buttons[0].video);
        assert_eq!(
            view.hint,
            "Intro is playing · 0:21 left. Click it to return."
        );
        assert_eq!(view.progress, Some(0.5));
        // Another takeover's playback is not this one's.
        let other = ScreenPlayback {
            screen_id: "b".into(),
            ..playback
        };
        let view = TakeoverView::of(
            std::slice::from_ref(&intro),
            Some(&intro),
            None,
            Some(&other),
        );
        assert_eq!(view.progress, None);
        assert_eq!(
            view.hint,
            "Intro is covering the output. Click it to return."
        );
    }

    /// Smoke 2026-12-20: a long takeover name is cut with "…" to the panel's
    /// width; a short one is left alone; the cut never splits a character.
    #[test]
    fn a_long_takeover_name_is_cut_to_fit_the_panel() {
        // 7 px a character, like the system font at 14 px on average.
        let measure = |words: &str| words.chars().count() as f32 * 7.;
        let short = "Be Right Back";
        assert_eq!(fit_label(short, TAKEOVER_LABEL_MAX_PX, measure), short);
        let long = "Technical Difficulties Please Stand By While We Fix The Stream";
        let cut = fit_label(long, TAKEOVER_LABEL_MAX_PX, measure);
        assert!(cut.ends_with('…'), "{cut}");
        assert!(measure(&cut) <= TAKEOVER_LABEL_MAX_PX, "{cut}");
        assert!(long.starts_with(cut.trim_end_matches('…')));
        // As long as fits: within two characters of the limit.
        assert!(measure(&cut) > TAKEOVER_LABEL_MAX_PX - 14., "{cut}");
        // Multi-byte names cut on character boundaries.
        let emoji = "🎬".repeat(60);
        let cut = fit_label(&emoji, TAKEOVER_LABEL_MAX_PX, measure);
        assert!(cut.ends_with('…'));
        assert_eq!(fit_label("Anything", 1., measure), "…");
        // The view carries the full name for the tooltip and screen readers.
        let screens = [screen("a", long, StreamScreenStatus::Ready)];
        let view = TakeoverView::of(&screens, None, None, None);
        assert_eq!(view.buttons[0].name, long);
    }
}
