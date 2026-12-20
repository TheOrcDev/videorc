//! Twitch / Kick category combobox (`CategoryCombobox`, P753-P757).

use std::time::Duration;

use gpui::{AnyElement, Context, Entity, Focusable, SharedString, Window, div, prelude::*, px};
use gpui_base::input::InputEvent;
use videorc_app_core::livestream::copy as page_copy;
use videorc_app_core::livestream::details;
use videorc_kit::button::{Button, ButtonVariant};
use videorc_kit::input::{Input, InputState};
use videorc_kit::label::static_text_with_id;
use videorc_kit::list_row::ListRow;
use videorc_kit::popover::Popover;
use videorc_kit::settings_row::SettingsRow;
use videorc_kit::theme::{self, TypeScale, hsla};
use videorc_kit::tokens::text;

use super::DestinationsPanel;

/// Electron `CategoryCombobox` debounce delay before searching the platform.
const CATEGORY_SEARCH_DEBOUNCE: Duration = Duration::from_millis(300);

pub(super) struct CategoryPicker {
    pub search: Entity<InputState>,
    pub open: bool,
    pub query: String,
    pub search_epoch: u64,
}

/// The results list's height cap, so a long search scrolls inside the
/// popover instead of running off the window (Electron `max-h-72`-ish).
const CATEGORY_LIST_MAX_HEIGHT: f32 = 240.;

impl DestinationsPanel {
    /// Makes `platform`'s picker once. Twitch and Kick each keep their own,
    /// so both rows can be open in "Details for each destination" at once
    /// without replacing each other on every render.
    pub(super) fn ensure_category_picker(
        &mut self,
        platform: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.category_pickers.contains_key(platform) {
            return;
        }
        let search =
            cx.new(|cx| InputState::new(window, cx).placeholder(page_copy::SEARCH_CATEGORIES));
        let platform_owned = platform.to_string();
        cx.subscribe(&search, move |this, state, event: &InputEvent, cx| {
            if !matches!(event, InputEvent::Change) {
                return;
            }
            let query = state.read(cx).value().to_string();
            let epoch = if let Some(picker) = this.category_pickers.get_mut(&platform_owned) {
                picker.query = query.clone();
                picker.search_epoch = picker.search_epoch.wrapping_add(1);
                picker.search_epoch
            } else {
                return;
            };
            let platform = platform_owned.clone();
            let studio = this.studio.clone();
            if query.trim().chars().count() < 2 {
                this.runtime.spawn(async move {
                    studio.search_categories(&platform, &query).await;
                });
            } else {
                cx.spawn(async move |this, cx| {
                    cx.background_executor()
                        .timer(CATEGORY_SEARCH_DEBOUNCE)
                        .await;
                    let _ = this.update(cx, |this, _| {
                        let still_latest = this
                            .category_pickers
                            .get(&platform)
                            .is_some_and(|p| p.search_epoch == epoch);
                        if !still_latest {
                            return;
                        }
                        let platform = platform.clone();
                        let query = query.clone();
                        let studio = this.studio.clone();
                        this.runtime.spawn(async move {
                            studio.search_categories(&platform, &query).await;
                        });
                    });
                })
                .detach();
            }
            cx.notify();
        })
        .detach();
        self.category_pickers.insert(
            platform.to_string(),
            CategoryPicker {
                search,
                open: false,
                query: String::new(),
                search_epoch: 0,
            },
        );
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "Explicit screen assembly inputs keep independent view state and callbacks visible"
    )]
    pub(super) fn category_row(
        &mut self,
        platform: &str,
        label: &str,
        selected_id: Option<&str>,
        selected_name: Option<&str>,
        disabled: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.ensure_category_picker(platform, window, cx);
        let Some(picker) = self.category_pickers.get(platform) else {
            return div().into_any_element();
        };
        let search_state = self.studio.details_now().category_search(platform);
        let status = details::category_status(
            &picker.query,
            search_state.pending,
            search_state.results.len(),
            search_state.searched.as_deref(),
        );
        let value_label = selected_name
            .filter(|name| !name.is_empty())
            .map(|name| name.to_string())
            .unwrap_or_else(|| page_copy::CHOOSE_CATEGORY.to_string());
        let open = picker.open;
        let entity = cx.entity();
        let platform_owned = platform.to_string();
        let results = if picker.query.trim().chars().count() >= 2 && status.is_none() {
            search_state.results
        } else {
            Vec::new()
        };
        let search = picker.search.clone();
        let t = *theme::current(window, cx).theme();
        let has_selected = selected_id.is_some();
        let selected_id = selected_id.map(str::to_string);
        let id = format!("category-{platform}");

        let popover = Popover::new(id)
            .open(open)
            .width(288.)
            .flush()
            .on_open_change({
                let entity = entity.clone();
                let search = search.clone();
                let platform = platform_owned.clone();
                move |now, window, cx| {
                    entity.update(cx, |this, cx| {
                        if let Some(picker) = this.category_pickers.get_mut(&platform) {
                            picker.open = now;
                            if !now {
                                picker.search_epoch = picker.search_epoch.wrapping_add(1);
                            }
                        }
                        if now {
                            search.read(cx).focus_handle(cx).focus(window, cx);
                        }
                        cx.notify();
                    });
                }
            })
            .trigger(
                Button::new(format!("category-trigger-{platform}"))
                    .label(value_label)
                    .variant(ButtonVariant::Outline)
                    .disabled(disabled),
            )
            .content({
                let entity = entity.clone();
                let platform = platform_owned.clone();
                move |_window, _cx| {
                    let mut body = div().flex().flex_col().child(
                        div()
                            .p(px(8.))
                            .border_b_1()
                            .border_color(hsla(t.border))
                            .child(
                                Input::new(format!("category-search-{platform}"), &search)
                                    .accessibility_label(page_copy::SEARCH_CATEGORIES),
                            ),
                    );
                    if let Some(status) = &status {
                        body = body.child(
                            div()
                                .id(SharedString::from(format!(
                                    "category-status-wrap-{platform}"
                                )))
                                .role(gpui::Role::Status)
                                .px(px(12.))
                                .py(px(10.))
                                .type_scale(text::META)
                                .text_color(hsla(t.muted_foreground))
                                .child(static_text_with_id(
                                    SharedString::from(format!("category-status-{platform}")),
                                    status.clone(),
                                )),
                        );
                    }
                    if !results.is_empty() {
                        // The list scrolls inside the popover's content, never
                        // the popover box itself (its glass fill would scroll
                        // away, #3230).
                        let mut list = div()
                            .id(SharedString::from(format!("category-list-{platform}")))
                            .max_h(px(CATEGORY_LIST_MAX_HEIGHT))
                            .overflow_y_scroll()
                            .flex()
                            .flex_col()
                            .p(px(4.));
                        for (id, name) in &results {
                            let selected = selected_id.as_deref() == Some(id.as_str());
                            let id = id.clone();
                            let name = name.clone();
                            let entity = entity.clone();
                            let platform = platform.clone();
                            list = list.child(
                                ListRow::new(
                                    SharedString::from(format!("category-pick-{platform}-{id}")),
                                    name.clone(),
                                )
                                .compact(true)
                                .selected(selected)
                                .on_click(move |_, _, cx| {
                                    entity.update(cx, |this, cx| {
                                        this.pick_category(
                                            platform.clone(),
                                            id.clone(),
                                            name.clone(),
                                        );
                                        if let Some(picker) =
                                            this.category_pickers.get_mut(&platform)
                                        {
                                            picker.open = false;
                                        }
                                        cx.notify();
                                    });
                                }),
                            );
                        }
                        body = body.child(list);
                    }
                    if has_selected {
                        let entity = entity.clone();
                        let platform = platform.clone();
                        body = body.child(
                            div()
                                .p(px(8.))
                                .border_t_1()
                                .border_color(hsla(t.border))
                                .child(
                                    Button::new(format!("category-clear-{platform}"))
                                        .label(page_copy::CLEAR_CATEGORY)
                                        .variant(ButtonVariant::Outline)
                                        .on_click(move |_, _, cx| {
                                            entity.update(cx, |this, cx| {
                                                this.clear_category(platform.clone());
                                                if let Some(picker) =
                                                    this.category_pickers.get_mut(&platform)
                                                {
                                                    picker.open = false;
                                                }
                                                cx.notify();
                                            });
                                        }),
                                ),
                        );
                    }
                    body.into_any_element()
                }
            });

        SettingsRow::new(format!("category-row-{platform}"), label.to_string())
            .child(popover)
            .into_any_element()
    }

    fn pick_category(&mut self, platform: String, id: String, name: String) {
        self.studio.patch_target_metadata_draft(&platform, |draft| {
            if platform == "kick" {
                draft.kick_category_id = id.parse().ok();
                draft.kick_category_name = Some(name);
            } else {
                draft.twitch_category_id = Some(id);
                draft.twitch_category_name = Some(name);
            }
        });
        self.details_dirty = true;
    }

    fn clear_category(&mut self, platform: String) {
        self.studio.patch_target_metadata_draft(&platform, |draft| {
            if platform == "kick" {
                draft.kick_category_id = None;
                draft.kick_category_name = None;
            } else {
                draft.twitch_category_id = None;
                draft.twitch_category_name = None;
            }
        });
        self.details_dirty = true;
    }
}
