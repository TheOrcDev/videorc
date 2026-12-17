//! Sidekick starts with the live chat (owner fix list item 13).
//!
//! The engine runs only after `cohost.start`, which Electron's Studio sends
//! from an app-wide effect. This entity is that effect for the GPUI app: the
//! Sidekick page (always built with the main window) feeds it what decides
//! a start, it sends the call, and the Stream Manager's Sidekick pane reads
//! where the start stands ("Starting…", or a failure with Retry). The state
//! machine is app-core's ([`SidekickStart`]); this only sends, answers and
//! runs the clock.

use std::sync::Arc;
use std::time::Instant;

use gpui::{App, AppContext, Context, Entity, Global};
use videorc_app_core::stream_manager::buddy::CohostState;
use videorc_app_core::stream_manager::sidekick_start::{
    START_METHOD, SidekickStart, StartCall, StartInputs, StartPresence,
};
use videorc_app_core::{BackendClient, Studio};

type AppStudio = Studio<BackendClient>;

/// Sidekick's start, shared by the main window and the Stream Manager.
pub struct SidekickStarter {
    studio: Arc<AppStudio>,
    runtime: tokio::runtime::Handle,
    machine: SidekickStart,
    inputs: StartInputs,
    /// The armed timeout; a newer arm (or a finished start) disarms it.
    timer_mark: u64,
}

struct StarterGlobal(Entity<SidekickStarter>);

impl Global for StarterGlobal {}

/// The one starter, made on the first call; later calls get it.
pub fn install(
    studio: Arc<AppStudio>,
    runtime: tokio::runtime::Handle,
    cx: &mut App,
) -> Entity<SidekickStarter> {
    if let Some(global) = cx.try_global::<StarterGlobal>() {
        return global.0.clone();
    }
    let starter = cx.new(|_| SidekickStarter {
        studio,
        runtime,
        machine: SidekickStart::default(),
        inputs: StartInputs::default(),
        timer_mark: 0,
    });
    cx.set_global(StarterGlobal(starter.clone()));
    starter
}

/// The starter, once [`install`] ran.
pub fn shared(cx: &App) -> Option<Entity<SidekickStarter>> {
    cx.try_global::<StarterGlobal>()
        .map(|global| global.0.clone())
}

impl SidekickStarter {
    /// What the pane shows for the start.
    pub fn presence(&self) -> StartPresence {
        self.machine.presence()
    }

    /// The inputs as they are now; sends when the wanted start changed.
    pub fn set_inputs(&mut self, inputs: StartInputs, cx: &mut Context<Self>) {
        if inputs == self.inputs {
            return;
        }
        self.inputs = inputs;
        let before = self.machine.presence();
        if let Some(call) = self.machine.update(&self.inputs, Instant::now()) {
            self.send(call, cx);
        }
        if self.machine.presence() != before {
            cx.notify();
        }
    }

    /// The backend came back: what ran is gone, start again.
    pub fn reconnected(&mut self, inputs: StartInputs, cx: &mut Context<Self>) {
        self.inputs = inputs;
        self.machine.reconnected();
        if let Some(call) = self.machine.update(&self.inputs, Instant::now()) {
            self.send(call, cx);
        }
        cx.notify();
    }

    /// A pushed `cohost.state`.
    pub fn observe(&mut self, state: &CohostState, cx: &mut Context<Self>) {
        let before = self.machine.presence();
        self.machine.observe(state);
        if self.machine.presence() != before {
            cx.notify();
        }
    }

    /// Retry on the failure's alert.
    pub fn retry(&mut self, cx: &mut Context<Self>) {
        if let Some(call) = self.machine.retry(Instant::now()) {
            self.send(call, cx);
            cx.notify();
        }
    }

    fn send(&mut self, call: StartCall, cx: &mut Context<Self>) {
        let title = self
            .studio
            .details_now()
            .draft
            .map(|draft| draft.title)
            .filter(|title| !title.trim().is_empty());
        let params = call.params(title.as_deref());
        let backend = self.studio.backend().clone();
        let job = self
            .runtime
            .spawn(async move { backend.request(START_METHOD, params).await });
        let attempt = call.attempt;
        cx.spawn(async move |this, cx| {
            let answer = job.await;
            let _ = this.update(cx, |starter, cx| {
                match answer {
                    Ok(Ok(value)) => {
                        let state =
                            serde_json::from_value::<CohostState>(value).unwrap_or_default();
                        starter.machine.answered(attempt, Ok(&state));
                    }
                    Ok(Err(error)) => starter.machine.answered(attempt, Err(&error)),
                    // The runtime dropped the call: the clock still ends it.
                    Err(_) => return,
                }
                cx.notify();
            });
        })
        .detach();
        self.arm_timeout(cx);
    }

    /// One timer per start: at the deadline a start still waiting fails.
    fn arm_timeout(&mut self, cx: &mut Context<Self>) {
        let Some(deadline) = self.machine.deadline() else {
            return;
        };
        self.timer_mark += 1;
        let mark = self.timer_mark;
        let wait = deadline.saturating_duration_since(Instant::now());
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            let _ = this.update(cx, |starter, cx| {
                if starter.timer_mark == mark && starter.machine.tick(Instant::now()) {
                    cx.notify();
                }
            });
        })
        .detach();
    }
}
