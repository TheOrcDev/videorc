//! Plan 266 M0b: an agent's tool sets and its "Ask before public or
//! hard-to-undo actions" switch, on Connect an agent… and on each agent's
//! row (Tool sets…). The backend keeps them (`agents.create`,
//! `agents.update`); this is the streamer's control, never an agent's.

use std::rc::Rc;
use std::sync::Arc;

use gpui::{App, AppContext, Context, Entity, IntoElement, Window, div, prelude::*, px};
use serde_json::Value;
use videorc_app_core::settings_page::agents::{
    self, AgentSummary, TOOL_SETS, refusal_message, toggled_sets, update_params,
};
use videorc_app_core::user_error::{Failure, UserErrorContext, user_error_message};
use videorc_app_core::{BackendClient, Studio};
use videorc_kit::{
    alert::{Alert, AlertVariant},
    button::{Button, ButtonVariant},
    dialog::{Dialog, DialogHandle, DialogSize},
    list_row::GroupedList,
    settings_row::SettingsRow,
    switch::Switch,
};

/// A set turned on or off.
pub type OnSet = Rc<dyn Fn(&'static str, bool, &mut Window, &mut App)>;
/// The switch flipped.
pub type OnAsk = Rc<dyn Fn(bool, &mut Window, &mut App)>;

/// The eight sets as switch rows, then the Ask-first switch. One builder for
/// Connect and the Tool sets sheet, so the two never drift.
pub fn tool_set_rows(
    prefix: &'static str,
    sets: &[String],
    ask_first: bool,
    disabled: bool,
    on_set: OnSet,
    on_ask: OnAsk,
) -> impl IntoElement {
    let mut list = GroupedList::new().label(agents::copy::TOOL_SETS);
    for (index, (id, label, description)) in TOOL_SETS.iter().enumerate() {
        let on = sets.iter().any(|set| set == id);
        let on_set = on_set.clone();
        let id: &'static str = id;
        list = list.item(
            SettingsRow::new((prefix, index), *label)
                .description(*description)
                .child(
                    Switch::new((prefix, index + 100))
                        .accessibility_label(*label)
                        .checked(on)
                        .disabled(disabled)
                        .on_change(move |next, window, cx| on_set(id, next, window, cx)),
                ),
        );
    }
    let ask = GroupedList::new().item(
        SettingsRow::new((prefix, 200_usize), agents::copy::ASK_FIRST)
            .description(agents::copy::ASK_FIRST_DESCRIPTION)
            .child(
                Switch::new((prefix, 201_usize))
                    .accessibility_label(agents::copy::ASK_FIRST)
                    .checked(ask_first)
                    .disabled(disabled)
                    .on_change(move |next, window, cx| on_ask(next, window, cx)),
            ),
    );
    div().flex().flex_col().gap(px(12.)).child(list).child(ask)
}

/// Tool sets… on an agent's row: change its sets and its switch.
pub struct AgentToolSetsDialog {
    handle: DialogHandle,
    studio: Arc<Studio<BackendClient>>,
    runtime: tokio::runtime::Handle,
    agent_id: String,
    agent_name: String,
    sets: Vec<String>,
    /// The sets the sheet opened with (R5: unchanged sets aren't sent).
    opened_sets: Vec<String>,
    ask_first: bool,
    plan_209_only: bool,
    pending: bool,
    error: Option<String>,
    /// Bumped at every open: an answer for an earlier one is dropped.
    epoch: u64,
}

impl AgentToolSetsDialog {
    pub fn new(studio: Arc<Studio<BackendClient>>, runtime: tokio::runtime::Handle) -> Self {
        Self {
            handle: DialogHandle::new(false),
            studio,
            runtime,
            agent_id: String::new(),
            agent_name: String::new(),
            sets: Vec::new(),
            opened_sets: Vec::new(),
            ask_first: false,
            plan_209_only: false,
            pending: false,
            error: None,
            epoch: 0,
        }
    }

    pub fn open(&mut self, agent: &AgentSummary, window: &mut Window, cx: &mut Context<Self>) {
        self.epoch += 1;
        self.agent_id = agent.id.clone();
        self.agent_name = agent.name.clone();
        self.sets = agent.tool_sets.clone();
        self.opened_sets = agent.tool_sets.clone();
        self.ask_first = agent.ask_first;
        self.plan_209_only = agent.plan_209_only;
        self.pending = false;
        self.error = None;
        self.handle.open(window, cx);
        cx.notify();
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.send(false, window, cx);
    }

    /// `widen`: the plan 209 note's "Give it the newer tools" (R5: only this
    /// widens a pre-266 agent; a Save with the same sets keeps its grant).
    fn send(&mut self, widen: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.pending {
            return;
        }
        if self.sets.is_empty() {
            self.error = Some(agents::copy::NO_SET.to_string());
            cx.notify();
            return;
        }
        self.pending = true;
        self.error = None;
        let params = if widen {
            agents::widen_params(&self.agent_id, &self.sets, self.ask_first)
        } else {
            update_params(
                &self.agent_id,
                &self.sets,
                &self.opened_sets,
                self.ask_first,
            )
        };
        let backend = self.studio.backend().clone();
        let epoch = self.epoch;
        let job = self.runtime.spawn(async move {
            backend
                .request("agents.update", params)
                .await
                .map(|_: Value| ())
                .map_err(|error| {
                    refusal_message(Some(error.code.as_str()), &error.message).unwrap_or_else(
                        || {
                            let copy = user_error_message(
                                Failure::Rpc(&error),
                                Some(UserErrorContext {
                                    action: "save",
                                    object: "the agent's tool sets",
                                }),
                            );
                            format!("{}. {}", copy.title, copy.description)
                        },
                    )
                })
        });
        cx.spawn_in(window, async move |this, cx| {
            let answer = job.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if this.epoch != epoch {
                    return;
                }
                this.pending = false;
                match answer {
                    Ok(Ok(())) => this.handle.close(window, cx),
                    Ok(Err(message)) => this.error = Some(message),
                    Err(_) => this.error = Some("Couldn't save. Try again.".to_string()),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

impl Render for AgentToolSetsDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let entity = cx.entity();
        let on_set: OnSet = {
            let entity = entity.clone();
            Rc::new(move |set, on, _, cx| {
                entity.update(cx, |this, cx| {
                    this.sets = toggled_sets(&this.sets, set, on);
                    this.error = None;
                    cx.notify();
                })
            })
        };
        let on_ask: OnAsk = Rc::new(move |on, _, cx| {
            entity.update(cx, |this, cx| {
                this.ask_first = on;
                cx.notify();
            })
        });
        let mut body = div().flex().flex_col().gap(px(12.));
        if self.plan_209_only {
            body = body.child(
                Alert::new("agent-tool-sets-plan-209")
                    .variant(AlertVariant::Default)
                    .title(agents::copy::PLAN_209_NOTE)
                    .action(
                        Button::new("agent-tool-sets-widen")
                            .label(agents::copy::GIVE_NEWER_TOOLS)
                            .variant(ButtonVariant::Outline)
                            .disabled(self.pending || self.sets.is_empty())
                            .on_click(
                                cx.listener(|this, _, window, cx| this.send(true, window, cx)),
                            ),
                    ),
            );
        }
        body = body.child(tool_set_rows(
            "agent-tool-sets",
            &self.sets,
            self.ask_first,
            self.pending,
            on_set,
            on_ask,
        ));
        if let Some(error) = self.error.clone() {
            body = body.child(
                Alert::new("agent-tool-sets-error")
                    .variant(AlertVariant::Warning)
                    .title(error),
            );
        }
        Dialog::new(
            "agent-tool-sets",
            &self.handle,
            agents::copy::tool_sets_title(&self.agent_name),
        )
        .description(agents::copy::TOOL_SETS_DESCRIPTION)
        .size(DialogSize::Lg)
        .child(body)
        .footer(
            Button::new("agent-tool-sets-cancel")
                .label(agents::copy::CANCEL)
                .variant(ButtonVariant::Ghost)
                .disabled(self.pending)
                .on_click(cx.listener(|this, _, window, cx| {
                    this.epoch += 1;
                    this.handle.close(window, cx);
                    cx.notify();
                })),
        )
        .footer(
            Button::new("agent-tool-sets-save")
                .label(if self.pending {
                    agents::copy::SAVING
                } else {
                    agents::copy::SAVE
                })
                .disabled(self.pending || self.sets.is_empty())
                .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
        )
    }
}

/// The Settings screen's door: one sheet for the screen.
pub fn dialog(
    studio: Arc<Studio<BackendClient>>,
    runtime: tokio::runtime::Handle,
    cx: &mut App,
) -> Entity<AgentToolSetsDialog> {
    cx.new(|_| AgentToolSetsDialog::new(studio, runtime))
}
