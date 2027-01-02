//! Settings is a projection of app-core; writes go through the Studio or
//! the backend, never through a second settings file. Only the selected tab
//! is device-local. The kit owns every control and section.
mod about;
pub mod agent_tool_sets;
mod ai_keys;
pub mod connect_agent;
mod general;
mod obs;
#[cfg(debug_assertions)]
pub use obs::SmokeObsSeed;
mod permissions;
mod phone;
mod remote;
mod setup;
mod shortcuts;

use crate::app::permissions::Permissions;
use gpui::{App, Context, EventEmitter, Window, prelude::*};
use serde_json::{Value, json};
use std::{path::PathBuf, sync::Arc};
use videorc_app_core::client::RpcError;
use videorc_app_core::settings_page::{self as view, ChatEmotes, Loaded, SettingsTab, UsageStats};
use videorc_app_core::settings_page::{
    agents::{ACTIVITY_ROWS, ActivityEntry, AgentsStatus, with_last_action},
    remote::{RemoteControlStatus, RemoteLanStatus},
};
use videorc_app_core::studio::ui_local::UiLocal;
use videorc_app_core::{BackendClient, BackendEvent, Studio};
use videorc_kit::dialog::DialogHandle;

pub const EVENTS: [&str; 6] = [
    "liveChat.emotes",
    "remote.control.status",
    "remote.lan.status",
    "agents.status",
    "agents.activity",
    "account.changed",
];
/// One log line per remote read that came back short: which read, its
/// method, and the RPC's code and message or the shape it didn't match.
/// Quoted text is cut (a status can carry a pairing token or an address), so
/// the line names the failure, never a value.
fn log_short_reads(
    remote: &Result<Value, RpcError>,
    phone: &Result<Value, RpcError>,
    agents: &Result<Value, RpcError>,
    activity: &Result<Value, RpcError>,
) {
    let activity_reason = match activity {
        Ok(value) => match value.get("entries") {
            Some(entries) => shape_reason::<Vec<ActivityEntry>>(entries),
            None => Some("unexpected shape: no entries".to_string()),
        },
        Err(error) => Some(rpc_reason(error)),
    };
    let reads = [
        (
            "remote control",
            "remote.control.status",
            short_reason::<RemoteControlStatus>(remote),
        ),
        (
            "phone remote",
            "remote.lan.status",
            short_reason::<RemoteLanStatus>(phone),
        ),
        (
            "agents",
            "agents.status",
            short_reason::<AgentsStatus>(agents),
        ),
        ("agent activity", "agents.activity.list", activity_reason),
    ];
    for (read, method, reason) in reads {
        if let Some(reason) = reason {
            eprintln!(
                "[videorc-app] settings: the {read} read came back short ({method}): {reason}"
            );
        }
    }
}

fn short_reason<T: serde::de::DeserializeOwned>(
    answer: &Result<Value, RpcError>,
) -> Option<String> {
    match answer {
        Ok(value) => shape_reason::<T>(value),
        Err(error) => Some(rpc_reason(error)),
    }
}

fn shape_reason<T: serde::de::DeserializeOwned>(value: &Value) -> Option<String> {
    serde_json::from_value::<T>(value.clone())
        .err()
        .map(|error| format!("unexpected shape: {}", without_quoted(&error.to_string())))
}

fn rpc_reason(error: &RpcError) -> String {
    format!("{}: {}", error.code, without_quoted(&error.message))
}

/// The text with every quoted run (`"…"`, `` `…` ``) cut to `…`.
fn without_quoted(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut open: Option<char> = None;
    for c in text.chars() {
        match open {
            Some(quote) if c == quote => {
                out.push('…');
                out.push(c);
                open = None;
            }
            Some(_) => {}
            None if c == '"' || c == '`' => {
                out.push(c);
                open = Some(c);
            }
            None => out.push(c),
        }
    }
    if open.is_some() {
        out.push('…');
    }
    out
}

/// The remote settings couldn't be read (`remote.control.status`,
/// `remote.lan.status`, `agents.status`, `agents.activity.list`).
const REMOTE_READ_FAILED: &str = "Couldn't read the remote settings. Reopen Settings to try again.";

pub struct Navigate(pub videorc_app_core::nav::PageId);
impl EventEmitter<Navigate> for SettingsScreen {}

/// Shell opens the full-window first-run setup (replay from Settings / ⌘K).
#[derive(Debug, Clone, Copy)]
pub struct OpenSetup;
impl EventEmitter<OpenSetup> for SettingsScreen {}

/// Shell opens What's New from Settings -> About (P1435).
#[derive(Debug, Clone, Copy)]
pub struct OpenWhatsNew;
impl EventEmitter<OpenWhatsNew> for SettingsScreen {}

pub struct SettingsScreen {
    studio: Arc<Studio<BackendClient>>,
    backend: tokio::sync::watch::Receiver<videorc_app_core::supervisor::BackendState>,
    runtime: tokio::runtime::Handle,
    permissions: Arc<Permissions>,
    local_dir: PathBuf,
    os_release: Option<String>,
    applied_theme: Option<videorc_app_core::nav::ThemeChoice>,
    tab: SettingsTab,
    chat: Loaded<ChatEmotes>,
    usage: Loaded<UsageStats>,
    /// The SRT input switch's last refusal (plan 255).
    srt_error: Option<String>,
    models_error: Option<String>,
    remote: Option<RemoteControlStatus>,
    phone: Option<RemoteLanStatus>,
    agents: Option<AgentsStatus>,
    activity: Option<Vec<ActivityEntry>>,
    activity_filter: Option<String>,
    error: Option<String>,
    busy: bool,
    // A read cannot replace a newer event, write or connection. Events
    // invalidate only their own field, so an active agent cannot cause
    // endless full-page reads; commands and reconnects invalidate the batch.
    revision: u64,
    event_revisions: [u64; 6],
    reading: bool,
    read_again: bool,
    pending_permission: Option<videorc_app_core::desktop::permissions::SystemPermissionPane>,
    confirm: DialogHandle,
    rename: DialogHandle,
    pair: DialogHandle,
    phone_edit: Option<(
        videorc_app_core::settings_page::remote::RemoteLanDevice,
        gpui::Entity<videorc_kit::input::InputState>,
    )>,
    pairing: Option<(
        videorc_app_core::settings_page::remote::RemoteLanPairing,
        i64,
    )>,
    pairing_revealed: bool,
    pairing_link_copied: bool,
    pair_need_open: bool,
    pair_need_close: bool,
    pair_tick_generation: u64,
    confirmation: Option<remote::Confirmation>,
    obs: obs::ObsImport,
    hotkeys: crate::app::hotkeys::Hotkeys,
    shortcut: shortcuts::Recorder,
    applied_shortcuts: Option<Value>,
    setup: setup::Replay,
    account: Option<videorc_app_core::protocol::VideorcAccountSnapshot>,
    /// Connect an agent… (P1424, P1425), made on first use.
    connect_agent: Option<gpui::Entity<connect_agent::ConnectAgentDialog>>,
    /// Plan 266: an agent's Tool sets…, made on first use.
    agent_tool_sets: Option<gpui::Entity<agent_tool_sets::AgentToolSetsDialog>>,
    /// The agent bridge as Settings last read it: the Agents section and the
    /// Connect dialog share this one answer (P1420).
    agent_bridge: Option<videorc_app_core::desktop::agent_bridge::BridgeInfo>,
    /// Plan 285: a person's own AI keys. Hidden while they are switched off.
    ai: gpui::Entity<ai_keys::AiKeysPage>,
}

impl SettingsScreen {
    pub fn new(
        studio: Arc<Studio<BackendClient>>,
        backend: tokio::sync::watch::Receiver<videorc_app_core::supervisor::BackendState>,
        hotkeys: crate::app::hotkeys::Hotkeys,
        runtime: tokio::runtime::Handle,
        permissions: Arc<Permissions>,
        local_dir: PathBuf,
        cx: &mut Context<Self>,
    ) -> Self {
        let tab = SettingsTab::parse(UiLocal::in_dir(&local_dir).settings_tab())
            .unwrap_or(SettingsTab::General);
        let mut changes = studio.watch();
        cx.spawn(async move |entity, cx| {
            let relevant = |state: &videorc_app_core::studio::StudioSnapshot| {
                (
                    state.settings.theme.clone(),
                    state.settings.studio.doc().clone(),
                    state.settings.hydrated,
                    state.settings.revision,
                    state.sources.devices_revision,
                    state.session.phase,
                    videorc_app_core::studio::scenes_section::session_active(state),
                    state.connection_generation,
                    state.bootstrapped,
                    state
                        .scenes
                        .scenes
                        .iter()
                        .map(|scene| (scene.id.clone(), scene.name.clone()))
                        .collect::<Vec<_>>(),
                    state.srt_input.clone(),
                    state.models.clone(),
                )
            };
            let mut previous = relevant(&changes.borrow());
            while changes.changed().await.is_ok() {
                let next = relevant(&changes.borrow_and_update());
                if next == previous {
                    continue;
                }
                // A new connection (or the first bootstrap) reads the
                // backend's settings again: a read before it answers
                // "not connected" (the overnight diagnostic, 11-26).
                let connected_again = (next.7, next.8) != (previous.7, previous.8);
                previous = next;
                if entity
                    .update(cx, |this, cx| {
                        this.apply_theme(cx);
                        this.apply_shortcuts();
                        if connected_again {
                            this.refresh(cx);
                        }
                        cx.notify();
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        let mut events = studio.backend().subscribe();
        cx.spawn(async move |entity, cx| {
            loop {
                let event = events.recv().await;
                if matches!(event, Err(tokio::sync::broadcast::error::RecvError::Closed)) {
                    break;
                }
                // Only what the match below reads hops to the UI thread.
                if let Ok(event) = &event
                    && !crate::app::backend_events::wants(event, &EVENTS)
                {
                    continue;
                }
                if entity
                    .update(cx, |this, cx| {
                        // Every backend event lands here (~70 a second with a
                        // live preview); only the ones the page reads notify.
                        let mut changed = true;
                        match event {
                            Ok(BackendEvent::Untyped { event, payload })
                                if EVENTS.contains(&event.as_str()) =>
                            {
                                if let Some(index) = EVENTS.iter().position(|name| *name == event) {
                                    this.event_revisions[index] += 1;
                                }
                                match event.as_str() {
                                    "account.changed" => {
                                        this.account = payload
                                            .get("account")
                                            .cloned()
                                            .and_then(|v| serde_json::from_value(v).ok());
                                    }
                                    "liveChat.emotes" => {
                                        this.chat.value = serde_json::from_value(payload).ok();
                                        this.chat.error = this
                                            .chat
                                            .value
                                            .is_none()
                                            .then_some(view::copy::CHAT_READ_FAILED);
                                    }
                                    "remote.control.status" => {
                                        this.remote = serde_json::from_value(payload).ok()
                                    }
                                    "remote.lan.status" => {
                                        this.phone = serde_json::from_value(payload).ok()
                                    }
                                    "agents.activity" => {
                                        if let Ok(entry) =
                                            serde_json::from_value::<ActivityEntry>(payload)
                                        {
                                            if let Some(status) = &mut this.agents {
                                                with_last_action(status, &entry);
                                            }
                                            if this
                                                .activity_filter
                                                .as_ref()
                                                .is_none_or(|id| *id == entry.agent_id)
                                            {
                                                {
                                                    let rows =
                                                        this.activity.get_or_insert_with(Vec::new);
                                                    rows.retain(|row| row.id != entry.id);
                                                    rows.insert(0, entry);
                                                    rows.truncate(ACTIVITY_ROWS);
                                                }
                                            }
                                        }
                                    }
                                    "agents.status" => {
                                        this.agents = serde_json::from_value(payload).ok()
                                    }
                                    _ => {}
                                }
                            }
                            Ok(BackendEvent::ConnectionClosed { .. }) => {
                                this.revision += 1;
                                this.account = None;
                                this.chat = Loaded::default();
                                this.usage = Loaded::default();
                                this.remote = None;
                                this.phone = None;
                                this.agents = None;
                                this.activity = None;
                            }
                            Ok(
                                BackendEvent::Ready(_)
                                | BackendEvent::EventsLagged(_)
                                | BackendEvent::ClientLagged { .. },
                            )
                            | Err(_) => {
                                this.revision += 1;
                                this.remote = None;
                                this.phone = None;
                                this.agents = None;
                                this.activity = None;
                                this.refresh(cx);
                            }
                            _ => changed = false,
                        }
                        if changed {
                            cx.notify();
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        let os_release = std::process::Command::new("uname")
            .arg("-r")
            .output()
            .ok()
            .filter(|output| output.status.success())
            .and_then(|output| String::from_utf8(output.stdout).ok())
            .map(|s| s.trim().to_string());
        let ai = cx.new(|cx| {
            ai_keys::AiKeysPage::new(
                studio.clone(),
                crate::app::ai_keys::Engine::new(backend.clone()),
                runtime.clone(),
                cx,
            )
        });
        cx.observe(&ai, |_, _, cx| cx.notify()).detach();
        let mut this = Self {
            studio,
            backend,
            runtime,
            permissions,
            local_dir,
            os_release,
            applied_theme: None,
            tab,
            chat: Loaded::default(),
            usage: Loaded::default(),
            srt_error: None,
            models_error: None,
            remote: None,
            phone: None,
            agents: None,
            activity: None,
            activity_filter: None,
            error: None,
            busy: false,
            revision: 0,
            event_revisions: [0; 6],
            reading: false,
            read_again: false,
            pending_permission: None,
            confirm: DialogHandle::new(false),
            rename: DialogHandle::new(false),
            pair: DialogHandle::new(false),
            phone_edit: None,
            pairing: None,
            pairing_revealed: false,
            pairing_link_copied: false,
            pair_need_open: false,
            pair_need_close: false,
            pair_tick_generation: 0,
            confirmation: None,
            obs: obs::ObsImport::default(),
            hotkeys,
            shortcut: Default::default(),
            applied_shortcuts: None,
            setup: Default::default(),
            account: None,
            connect_agent: None,
            agent_tool_sets: None,
            agent_bridge: None,
            ai,
        };
        this.apply_theme(cx);
        this.apply_shortcuts();
        this.refresh(cx);
        this
    }

    pub fn select(&mut self, tab: SettingsTab, cx: &mut Context<Self>) {
        self.disarm_shortcut(cx);
        self.tab = tab;
        // The hidden tab isn't remembered: it may be gone at the next start.
        if tab == SettingsTab::Ai {
            self.refresh(cx);
            cx.notify();
            return;
        }
        // Reload before writing: other pages also own keys in ui-local.json.
        if UiLocal::in_dir(&self.local_dir)
            .set_settings_tab(tab.id())
            .is_err()
        {
            self.error = Some("Couldn't save the last Settings tab.".into());
        }
        self.refresh(cx);
        cx.notify();
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        self.permissions.recheck();
        // Electron reads the bridge when the store starts, connected or not.
        self.agent_bridge = connect_agent::read_bridge(cx);
        // Nothing to read before the engine is connected (Electron reads
        // once its socket is up); the connection's own change reads then.
        if !self.studio.is_connected() {
            return;
        }
        self.ai.update(cx, |ai, cx| ai.refresh(cx));
        if self.reading || self.busy {
            self.read_again = true;
            return;
        }
        self.reading = true;
        self.read_again = false;
        let revision = self.revision;
        let event_revisions = self.event_revisions;
        let client = self.studio.backend().clone();
        let studio = self.studio.clone();
        let activity_params = match &self.activity_filter {
            Some(id) => json!({"limit":ACTIVITY_ROWS, "agentId":id}),
            None => json!({"limit":ACTIVITY_ROWS}),
        };
        let refresh_devices = self.tab == SettingsTab::Permissions;
        let job = self.runtime.spawn(async move {
            if refresh_devices {
                let _ = studio.refresh_sources().await;
            }
            tokio::join!(
                client.request("liveChat.emotes.get", json!({})),
                client.request("usageStats.get", json!({})),
                client.request("remote.control.status", json!({})),
                client.request("remote.lan.status", json!({})),
                client.request("agents.status", json!({})),
                client.request("agents.activity.list", activity_params),
                client.request("account.get", json!({}))
            )
        });
        cx.spawn(async move |entity, cx| {
            let answer = job.await;
            let _ = entity.update(cx, |this, cx| {
                this.reading = false;
                if revision == this.revision
                    && let Ok((chat, usage, remote, phone, agents, activity, account)) = answer
                {
                    // Which remote read came back short, and why, before
                    // the answers are taken (the notice alone doesn't say).
                    log_short_reads(&remote, &phone, &agents, &activity);
                    if event_revisions[5] == this.event_revisions[5] {
                        this.account = account.ok().and_then(|v| serde_json::from_value(v).ok());
                    }
                    if event_revisions[0] == this.event_revisions[0] {
                        this.chat.value = chat.ok().and_then(|v| serde_json::from_value(v).ok());
                        this.chat.error = this
                            .chat
                            .value
                            .is_none()
                            .then_some(view::copy::CHAT_READ_FAILED);
                    }
                    this.usage.value = usage.ok().and_then(|v| serde_json::from_value(v).ok());
                    this.usage.error = this
                        .usage
                        .value
                        .is_none()
                        .then_some(view::copy::USAGE_READ_FAILED);
                    if event_revisions[1] == this.event_revisions[1] {
                        this.remote = remote.ok().and_then(|v| serde_json::from_value(v).ok());
                    }
                    if event_revisions[2] == this.event_revisions[2] {
                        this.phone = phone.ok().and_then(|v| serde_json::from_value(v).ok());
                    }
                    if event_revisions[3] == this.event_revisions[3] {
                        this.agents = agents.ok().and_then(|v| serde_json::from_value(v).ok());
                    }
                    let loaded: Option<Vec<ActivityEntry>> = activity
                        .ok()
                        .and_then(|value| value.get("entries").cloned())
                        .and_then(|value| serde_json::from_value(value).ok());
                    if event_revisions[4] == this.event_revisions[4] {
                        this.activity = loaded;
                    } else if let Some(loaded) = loaded {
                        let rows = this.activity.get_or_insert_with(Vec::new);
                        for row in loaded {
                            if !rows.iter().any(|recent| recent.id == row.id) {
                                rows.push(row);
                            }
                        }
                        rows.truncate(ACTIVITY_ROWS);
                    }
                    // The remote settings' one notice: set while a read
                    // came back short, cleared by the next whole read
                    // (opening Settings reads again), so a failure at
                    // startup doesn't stay for the session.
                    let short = this.remote.is_none()
                        || this.phone.is_none()
                        || this.agents.is_none()
                        || this.activity.is_none();
                    if short {
                        this.error = Some(REMOTE_READ_FAILED.into());
                    } else if this.error.as_deref() == Some(REMOTE_READ_FAILED) {
                        this.error = None;
                    }
                }

                if this.read_again {
                    this.refresh(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn request(
        &mut self,
        method: &'static str,
        params: Value,
        failure: &'static str,
        cx: &mut Context<Self>,
    ) {
        if self.busy || !self.studio.is_connected() {
            return;
        }
        self.busy = true;
        self.revision += 1;
        self.error = None;
        let client = self.studio.backend().clone();
        let job = self
            .runtime
            .spawn(async move { client.request(method, params).await.is_ok() });
        cx.spawn(async move |entity, cx| {
            let ok = job.await.unwrap_or(false);
            let _ = entity.update(cx, |this, cx| {
                this.busy = false;
                if !ok {
                    this.error = Some(failure.into());
                }
                this.refresh(cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// The SRT input switch: the camera list gains or loses the SRT Camera,
    /// so it reads again.
    fn set_srt_input(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.srt_error = None;
        let studio = self.studio.clone();
        let job = self.runtime.spawn(async move {
            let params = videorc_app_core::protocol::SrtInputSetParams {
                enabled: Some(enabled),
                ..Default::default()
            };
            let result = studio.set_srt_input(params).await;
            if result.is_ok() {
                let _ = studio.refresh_sources().await;
            }
            result
        });
        cx.spawn(async move |entity, cx| {
            let result = job.await.unwrap_or_else(|error| Err(error.to_string()));
            let _ = entity.update(cx, |this, cx| {
                this.srt_error = result.err();
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// On-device models: Remove (or Cancel) deletes, Try again downloads.
    fn change_model(&mut self, id: String, download: bool, cx: &mut Context<Self>) {
        self.models_error = None;
        let studio = self.studio.clone();
        let job = self.runtime.spawn(async move {
            if download {
                studio.ensure_model(&id).await
            } else {
                studio.remove_model(&id).await
            }
        });
        cx.spawn(async move |entity, cx| {
            let result = job.await.unwrap_or_else(|error| Err(error.to_string()));
            let _ = entity.update(cx, |this, cx| {
                this.models_error = result.err();
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn save_studio(&mut self, key: &'static str, value: bool, cx: &mut Context<Self>) {
        if self.busy || !self.studio.snapshot().settings.hydrated {
            return;
        }
        self.busy = true;
        self.error = None;
        let studio = self.studio.clone();
        let job = self.runtime.spawn(async move {
            studio
                .update_studio_settings(|settings| settings.set(key, json!(value)))
                .await
                .is_ok()
        });
        self.finish_save(job, cx);
    }

    fn finish_save(&mut self, job: tokio::task::JoinHandle<bool>, cx: &mut Context<Self>) {
        cx.spawn(async move |entity, cx| {
            let ok = job.await.unwrap_or(false);
            let _ = entity.update(cx, |this, cx| {
                this.busy = false;
                if !ok {
                    this.error = Some("Couldn't save the settings. Try again.".into());
                }
                if this.read_again {
                    this.refresh(cx);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn disabled(&self) -> bool {
        self.busy || !self.studio.is_connected()
    }
}

// Rendering stays in the screen; no kit control is copied here.
use gpui::{div, px};
use videorc_kit::{
    tabs::Tabs,
    theme::{self, FONT, TypeScale, hsla},
    tokens::{size, text},
};
impl Render for SettingsScreen {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.obs.state.open && !self.obs.dialog.is_open() && !self.obs.state.applying {
            self.obs.state.closed();
        }
        self.flush_pair_dialog(window, cx);
        let t = theme::current(window, cx).theme();
        let own_keys = self.ai.read(cx).shown();
        if self.tab == SettingsTab::Ai && !own_keys {
            self.tab = SettingsTab::General;
        }
        let strip = view::tabs(own_keys);
        let selected = strip.iter().position(|tab| *tab == self.tab).unwrap_or(0);
        let mut tabs = Tabs::new("settings-tabs").selected(selected);
        for tab in &strip {
            tabs = tabs.tab(tab.label());
        }
        let entity = cx.entity();
        let tabs = tabs.on_select(move |index, _, cx| {
            entity.update(cx, |this, cx| this.select(strip[index], cx))
        });
        let body = match self.tab {
            SettingsTab::General => self.general(window, cx),
            SettingsTab::Permissions => self.permission_page(window, cx),
            SettingsTab::Remote => self.remote_page(window, cx),
            SettingsTab::Ai => self.ai.update(cx, |ai, cx| ai.body(cx)),
            SettingsTab::About => self.about_page(window, cx),
            SettingsTab::Shortcuts => self.shortcuts_page(window, cx),
        };
        div()
            .id("settings-page")
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|this, _, _, cx| this.disarm_shortcut(cx)),
            )
            .flex()
            .flex_col()
            .size_full()
            .min_h(px(0.))
            .font_family(FONT)
            .bg(hsla(t.glass_solid))
            .text_color(hsla(t.foreground))
            .type_scale(text::META)
            .child(
                // A flex strip, so the tab list hugs its labels (`w-fit`,
                // sitting left) instead of stretching as a block child.
                div()
                    .flex_none()
                    .flex()
                    .px(px(size::GUTTER))
                    .py(px(8.))
                    .border_b_1()
                    .border_color(hsla(t.border))
                    .child(tabs),
            )
            .child(
                div().id(self.tab.id()).flex_1().min_h(px(0.)).child(
                    // `fill`: the content is at least the page's height, so a
                    // tab's column pair stretches and its rule runs to the
                    // foot (`CONFIG_GRID_PAIR`'s `flex-1 content-stretch`).
                    videorc_kit::scroll_area::ScrollArea::new(self.tab.id())
                        .fill(true)
                        .children(self.error.clone().map(|error| {
                            videorc_kit::alert::Alert::new("settings-error").title(error)
                        }))
                        .child(body),
                ),
            )
            .child(self.confirmation_dialog(cx))
            .child(self.rename_dialog(cx))
            .child(self.pair_dialog(window, cx))
            .children(self.connect_agent.clone())
            .children(self.agent_tool_sets.clone())
            .children(own_keys.then(|| self.ai.update(cx, |ai, cx| ai.dialogs(window, cx))))
            .child(self.obs_dialog(window, cx))
            .child(self.setup_dialog(window, cx))
    }
}

#[cfg(test)]
mod short_read_tests {
    use super::*;

    #[test]
    fn a_logged_reason_never_carries_a_quoted_value() {
        assert_eq!(
            without_quoted("invalid type: string \"secret-token\", expected u16"),
            "invalid type: string \"…\", expected u16"
        );
        assert_eq!(
            without_quoted("missing field `enabled`"),
            "missing field `…`"
        );
        assert_eq!(without_quoted("no quotes here"), "no quotes here");
        assert_eq!(without_quoted("cut \"off"), "cut \"…");
        let error = RpcError::new("agents.status", "timeout", "Timed out after 5s");
        assert_eq!(rpc_reason(&error), "timeout: Timed out after 5s");
        assert_eq!(
            shape_reason::<Vec<u32>>(&json!({"token": "abc"})).map(|r| r.contains("abc")),
            Some(false)
        );
    }
}
