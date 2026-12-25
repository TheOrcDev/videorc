//! Phone remote listener: the ONLY socket Videorc binds off-loopback.
//!
//! This is deliberately its own `Router`. The main backend router also serves
//! preview frames, session posters, compositor status, and OAuth callbacks;
//! none of that may ever be reachable from the network, and a separate router
//! makes that structural instead of a per-route promise. The listener exists
//! only while Phone remote is enabled — disabled means the port is closed.
//!
//! Auth and framing live in `remote_lan.rs`; after the handshake the socket
//! joins the normal websocket session as `BackendRole::Remote` (hard method
//! allowlist, locked event filter). Renderer and admin tokens mean nothing
//! here: this handler never consults them.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::atomic::Ordering;
use std::time::Instant;

use axum::Router;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{ConnectInfo, Request, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use serde::{Deserialize, Serialize};

use crate::backend_authority::BackendRole;
use crate::remote_lan::{
    self, ClientHello, FirewallCheck, HandshakeError, LAN_PORT_SCAN, LAN_PREFERRED_PORT,
    LAN_PROTOCOL, LanCut, LanSession, MAX_FRAME_BYTES, MAX_LAN_CLIENTS, MAX_PRE_AUTH_FRAME_BYTES,
    SessionVerifier,
};
use crate::state::AppState;

const INDEX_HTML: &str = include_str!("../remote_web/index.html");
const APP_JS: &str = include_str!("../remote_web/app.js");
const APP_CSS: &str = include_str!("../remote_web/app.css");
const REMOTE_CLIENT_JS: &str = include_str!("../remote_web/remote-client.js");
const HMAC_JS: &str = include_str!("../remote_web/hmac.js");
/// Plan 267 P2: the Stage group's keys (pure, over `state.room`).
const STAGE_JS: &str = include_str!("../remote_web/stage.js");
/// Read-only Notes helpers for the phone remote (pure, no user data).
const NOTES_JS: &str = include_str!("../remote_web/notes.js");
const MANIFEST: &str = include_str!("../remote_web/manifest.webmanifest");
const ICON_SVG: &str = include_str!("../remote_web/icon.svg");
/// YouTube's official icon, the same file the desktop app shows (plan 165,
/// Google's ToS report III.F.2a): one copy in the repo, never redrawn.
const YOUTUBE_ICON_SVG: &str = include_str!(
    "../../../apps/desktop/src/renderer/src/assets/brand/youtube/youtube-icon-red.svg"
);
/// X's mark and verified checks from X's partner icon kit, the same files the
/// desktop app shows (plan 167). White mark: the phone's tiles are dark.
const X_LOGO_SVG: &str =
    include_str!("../../../apps/desktop/src/renderer/src/assets/brand/x/x-logo-white.svg");
const X_VERIFIED_BLUE_SVG: &str =
    include_str!("../../../apps/desktop/src/renderer/src/assets/brand/x/verified-premium-blue.svg");
const X_VERIFIED_BUSINESS_SVG: &str = include_str!(
    "../../../apps/desktop/src/renderer/src/assets/brand/x/verified-business-gold.svg"
);
const X_VERIFIED_GOVERNMENT_SVG: &str = include_str!(
    "../../../apps/desktop/src/renderer/src/assets/brand/x/verified-government-gray.svg"
);
/// The chrome ground under the page (plan 208 S6, D13): the S1 stills the
/// desktop's windows sit on, the same files, never a copy that can drift.
const CHROME_GROUND_DARK_WEBP: &[u8] =
    include_bytes!("../../../assets/backgrounds/chrome-ground-dark.webp");
const CHROME_GROUND_LIGHT_WEBP: &[u8] =
    include_bytes!("../../../assets/backgrounds/chrome-ground-light.webp");

/// Same-origin only, no third-party requests, no framing. `ws:` is spelled
/// out because older WebKit does not fold websockets into `'self'`.
const CONTENT_SECURITY_POLICY: &str = "default-src 'self'; connect-src 'self' ws:; \
     img-src 'self' data:; style-src 'self'; script-src 'self'; base-uri 'none'; \
     form-action 'none'; frame-ancestors 'none'";

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteLanDeviceStatus {
    pub id: String,
    pub name: String,
    pub created_at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_seen_at: Option<String>,
    pub connected: bool,
    /// Plan 267 P3: `full` or `producer`.
    pub role: remote_lan::LanRole,
    /// Whether this phone is allowed to read Notes while Notes sharing is on.
    pub notes_allowed: bool,
}

/// Renderer/admin-only. Carries no key material: device keys never leave the
/// backend, and the pairing URL is returned only by `remote.lan.pairing.begin`.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteLanStatus {
    pub enabled: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
    pub addresses: Vec<String>,
    pub devices: Vec<RemoteLanDeviceStatus>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bind_error: Option<String>,
    /// Windows' firewall blocks this program, so no phone gets through. Left
    /// out when nothing says so, which is no promise that one does.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub firewall_blocks: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pairing_expires_at: Option<String>,
    /// Off until the user enables read-only Notes on paired phones.
    pub notes_enabled: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteLanPairing {
    pub url: String,
    pub address: String,
    pub addresses: Vec<String>,
    pub expires_at: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BeginPairingParams {
    #[serde(default)]
    pub address: Option<String>,
}

/// `remote.lan.devices.role` (plan 267 P3).
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceRoleParams {
    pub id: String,
    pub role: remote_lan::LanRole,
}

/// `remote.lan.notes.set`: turn read-only Notes on paired phones on or off.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetNotesEnabledParams {
    pub enabled: bool,
}

/// `remote.lan.devices.notes`: allow or hide Notes for one paired phone.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceNotesParams {
    pub id: String,
    pub allowed: bool,
}

/// `remote.lan.notes.publish`: desktop-published live Notes text & prompter
/// position. `text` and `font_scale` may be omitted on teleprompter position
/// ticks so playback does not resend the full script body at 4 Hz. Never
/// logged, never emitted on the global event bus.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PublishNotesParams {
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub font_scale: Option<String>,
    #[serde(default)]
    pub prompter: Option<remote_lan::LanNotesPrompter>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceParams {
    pub id: String,
    #[serde(default)]
    pub name: Option<String>,
}

pub fn status(state: &AppState) -> RemoteLanStatus {
    let mut runtime = state
        .remote_lan
        .runtime
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let pairing_expires_at = runtime
        .live_pairing(Instant::now())
        .map(|ticket| ticket.expires_at_wall.to_rfc3339());
    RemoteLanStatus {
        enabled: runtime.persisted.enabled,
        port: runtime.bound_port,
        addresses: if runtime.persisted.enabled {
            remote_lan::lan_addresses()
        } else {
            Vec::new()
        },
        devices: runtime
            .persisted
            .devices
            .iter()
            .map(|device| RemoteLanDeviceStatus {
                id: device.id.clone(),
                name: device.name.clone(),
                created_at: device.created_at.clone(),
                last_seen_at: device.last_seen_at.clone(),
                connected: runtime.connected.get(&device.id).copied().unwrap_or(0) > 0,
                role: device.role,
                notes_allowed: remote_lan::device_notes_allowed(device),
            })
            .collect(),
        bind_error: runtime.bind_error.clone(),
        firewall_blocks: runtime.firewall_blocks,
        pairing_expires_at,
        notes_enabled: runtime.persisted.notes_enabled,
    }
}

fn publish_status(state: &AppState) -> RemoteLanStatus {
    let status = status(state);
    state.emit_event("remote.lan.status", status.clone());
    status
}

/// Reads Windows' firewall rules beside everything else and says so when the
/// answer changed. Nobody waits for it. Elsewhere there is nothing to read.
pub fn check_firewall(state: &AppState) {
    if cfg!(target_os = "windows") {
        check_firewall_with(state, crate::remote_lan_firewall::blocks_this_program);
    }
}

fn check_firewall_with(state: &AppState, blocks: fn(u16) -> bool) {
    {
        let Ok(mut runtime) = state.remote_lan.runtime.lock() else {
            return;
        };
        if runtime.bound_port.is_none() {
            return;
        }
        if runtime.firewall_check != FirewallCheck::Idle {
            runtime.firewall_check = FirewallCheck::RunningThenAgain;
            return;
        }
        runtime.firewall_check = FirewallCheck::Running;
    }
    let state = state.clone();
    tokio::spawn(async move {
        loop {
            let port = state
                .remote_lan
                .runtime
                .lock()
                .ok()
                .and_then(|runtime| runtime.bound_port);
            let blocked = match port {
                Some(port) => tokio::task::spawn_blocking(move || blocks(port))
                    .await
                    .unwrap_or(false),
                None => false,
            };
            let (changed, again) = {
                let Ok(mut runtime) = state.remote_lan.runtime.lock() else {
                    return;
                };
                // Turned off or moved meanwhile: that answer is for a port
                // nobody listens on any more.
                let current = runtime.bound_port == port;
                let changed = current && runtime.firewall_blocks != blocked;
                if changed {
                    runtime.firewall_blocks = blocked;
                }
                let again = runtime.firewall_check == FirewallCheck::RunningThenAgain;
                runtime.firewall_check = if again {
                    FirewallCheck::Running
                } else {
                    FirewallCheck::Idle
                };
                (changed, again)
            };
            if changed {
                publish_status(&state);
            }
            if !again {
                return;
            }
        }
    });
}

fn persist(state: &AppState) -> anyhow::Result<()> {
    let persisted = state
        .remote_lan
        .runtime
        .lock()
        .map_err(|_| anyhow::anyhow!("Phone remote state unavailable."))?
        .persisted
        .clone();
    persisted.persist()
}

async fn bind_lan_listener(preferred: u16) -> Result<tokio::net::TcpListener, String> {
    let mut candidates = vec![preferred];
    candidates.extend(
        (LAN_PREFERRED_PORT..LAN_PREFERRED_PORT + LAN_PORT_SCAN).filter(|port| *port != preferred),
    );
    let mut last_error = String::new();
    for port in &candidates {
        match tokio::net::TcpListener::bind((Ipv4Addr::UNSPECIFIED, *port)).await {
            Ok(listener) => return Ok(listener),
            Err(error) => last_error = error.to_string(),
        }
    }
    // Explicit failure, never a silent random port: a bookmark or home-screen
    // icon can only ever find a stable one.
    Err(format!(
        "Ports {}–{} are all in use ({last_error}). Quit the app using them and turn Phone remote on again.",
        LAN_PREFERRED_PORT,
        LAN_PREFERRED_PORT + LAN_PORT_SCAN - 1
    ))
}

/// Bind and serve if Phone remote is enabled. Idempotent.
pub async fn start_if_enabled(state: &AppState) {
    let (enabled, preferred) = {
        let runtime = state
            .remote_lan
            .runtime
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        (
            runtime.persisted.enabled && runtime.bound_port.is_none(),
            runtime.persisted.port.unwrap_or(LAN_PREFERRED_PORT),
        )
    };
    let remote_control_enabled = state
        .remote_control
        .lock()
        .map(|runtime| runtime.enabled)
        .unwrap_or(false);
    if !enabled || !remote_control_enabled {
        return;
    }
    match bind_lan_listener(preferred).await {
        Ok(listener) => {
            let port = listener
                .local_addr()
                .map(|addr| addr.port())
                .unwrap_or(preferred);
            let (shutdown_tx, shutdown_rx) = tokio::sync::oneshot::channel::<()>();
            let port_changed = {
                let mut runtime = state
                    .remote_lan
                    .runtime
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                runtime.bound_port = Some(port);
                runtime.bind_error = None;
                let changed = runtime.persisted.port != Some(port);
                runtime.persisted.port = Some(port);
                changed
            };
            if let Ok(mut server) = state.remote_lan.server.lock() {
                *server = Some(shutdown_tx);
            }
            if port_changed && let Err(error) = persist(state) {
                tracing::warn!("Could not persist the phone-remote port: {error:#}");
            }
            let app = lan_router(state.clone());
            let serve_state = state.clone();
            tokio::spawn(async move {
                let served = axum::serve(
                    listener,
                    app.into_make_service_with_connect_info::<SocketAddr>(),
                )
                .with_graceful_shutdown(async move {
                    let _ = shutdown_rx.await;
                })
                .await;
                if let Err(error) = &served {
                    tracing::warn!("Phone remote listener failed: {error}");
                }
                // A clean shutdown was already accounted for by `stop` — and a
                // fast off/on may have re-bound the port by now. Only a serve
                // FAILURE clears the live port here.
                if served.is_err()
                    && let Ok(mut runtime) = serve_state.remote_lan.runtime.lock()
                    && runtime.bound_port == Some(port)
                {
                    runtime.bound_port = None;
                }
            });
            state.emit_log("info", format!("Phone remote listening on port {port}."));
            check_firewall(state);
        }
        Err(message) => {
            state.emit_log("warn", format!("Phone remote could not start: {message}"));
            if let Ok(mut runtime) = state.remote_lan.runtime.lock() {
                runtime.bind_error = Some(message);
            }
        }
    }
}

/// Close the port and cut every phone. Does not change the persisted toggle.
pub fn stop(state: &AppState) {
    if let Ok(mut server) = state.remote_lan.server.lock()
        && let Some(shutdown) = server.take()
    {
        let _ = shutdown.send(());
    }
    if let Ok(mut runtime) = state.remote_lan.runtime.lock() {
        runtime.bound_port = None;
        runtime.bind_error = None;
        runtime.firewall_blocks = false;
        runtime.pairing = None;
    }
    let _ = state.remote_lan.cuts.send(LanCut::All);
}

pub async fn enable(state: &AppState) -> anyhow::Result<RemoteLanStatus> {
    {
        let mut runtime = state
            .remote_lan
            .runtime
            .lock()
            .map_err(|_| anyhow::anyhow!("Phone remote state unavailable."))?;
        runtime.persisted.enabled = true;
    }
    persist(state)?;
    start_if_enabled(state).await;
    Ok(publish_status(state))
}

pub fn disable(state: &AppState) -> anyhow::Result<RemoteLanStatus> {
    {
        let mut runtime = state
            .remote_lan
            .runtime
            .lock()
            .map_err(|_| anyhow::anyhow!("Phone remote state unavailable."))?;
        runtime.persisted.enabled = false;
        // Fail closed under the `runtime` lock so a concurrent `publish_notes`
        // cannot observe `enabled == true` and leave text in memory after clear.
        // Lock order is strictly `runtime` -> `notes_tx` everywhere.
        state.remote_lan.clear_notes();
    }
    stop(state);
    persist(state)?;
    Ok(publish_status(state))
}

pub fn begin_pairing(
    state: &AppState,
    params: BeginPairingParams,
) -> Result<RemoteLanPairing, String> {
    let addresses = remote_lan::lan_addresses();
    let mut runtime = state
        .remote_lan
        .runtime
        .lock()
        .map_err(|_| "Phone remote state unavailable.".to_string())?;
    let Some(port) = runtime.bound_port else {
        return Err(runtime
            .bind_error
            .clone()
            .unwrap_or_else(|| "Turn Phone remote on first.".to_string()));
    };
    let address = match params.address {
        // Only ever encode an address this machine actually holds.
        Some(address) if addresses.contains(&address) => address,
        Some(_) => return Err("That network address is no longer available.".to_string()),
        None => addresses.first().cloned().ok_or_else(|| {
            "No Wi-Fi or Ethernet network found. Connect this computer to the same network as your phone."
                .to_string()
        })?,
    };
    let ticket = runtime.begin_pairing(Instant::now());
    let pairing = RemoteLanPairing {
        url: format!("http://{address}:{port}/#{}", ticket.fragment()),
        address,
        addresses,
        expires_at: ticket.expires_at_wall.to_rfc3339(),
    };
    drop(runtime);
    publish_status(state);
    Ok(pairing)
}

pub fn cancel_pairing(state: &AppState) -> RemoteLanStatus {
    if let Ok(mut runtime) = state.remote_lan.runtime.lock() {
        runtime.cancel_pairing();
    }
    publish_status(state)
}

pub fn revoke_device(state: &AppState, params: DeviceParams) -> anyhow::Result<RemoteLanStatus> {
    let removed = state
        .remote_lan
        .runtime
        .lock()
        .map_err(|_| anyhow::anyhow!("Phone remote state unavailable."))?
        .revoke_device(&params.id);
    if removed {
        // Cut only this phone before persisting so a secret-store failure
        // cannot keep a revoked phone live; Stream Deck and other phones stay up.
        let _ = state.remote_lan.cuts.send(LanCut::Device(params.id));
        persist(state)?;
    }
    Ok(publish_status(state))
}

/// Plan 267 P3: a device becomes a producer or gets full control back. Its
/// open sockets are cut, so the page reconnects and learns its role from
/// `ready`; the refusal itself reads the role live, frame by frame.
pub fn set_device_role(
    state: &AppState,
    params: DeviceRoleParams,
) -> anyhow::Result<RemoteLanStatus> {
    let changed = state
        .remote_lan
        .runtime
        .lock()
        .map_err(|_| anyhow::anyhow!("Phone remote state unavailable."))?
        .set_device_role(&params.id, params.role);
    if changed {
        state.remote_lan.notify_notes_policy_changed();
        let _ = state.remote_lan.cuts.send(LanCut::Device(params.id));
        persist(state)?;
    }
    Ok(publish_status(state))
}

/// Turn read-only Notes on paired phones on or off. Turning it off wipes the
/// backend's in-memory text and pushes a clear frame to every connected phone
/// immediately (before persisting, so a secret-store error still clears phones).
pub fn set_notes_enabled(
    state: &AppState,
    params: SetNotesEnabledParams,
) -> anyhow::Result<RemoteLanStatus> {
    let changed = {
        let mut runtime = state
            .remote_lan
            .runtime
            .lock()
            .map_err(|_| anyhow::anyhow!("Phone remote state unavailable."))?;
        let changed = runtime.persisted.notes_enabled != params.enabled;
        runtime.persisted.notes_enabled = params.enabled;
        if !params.enabled {
            // Clear under the `runtime` lock so a concurrent `publish_notes`
            // cannot observe `notes_enabled == true` and store text after clear.
            state.remote_lan.clear_notes();
        }
        changed
    };
    if !params.enabled {
        if changed {
            persist(state)?;
        }
    } else {
        if changed {
            persist(state)?;
        }
        state.remote_lan.notify_notes_policy_changed();
    }
    Ok(publish_status(state))
}

/// Allow or hide Notes for a single paired phone. Takes effect immediately on
/// open sockets (pushes Notes or clears them at once without dropping chat or
/// controls). Hiding notifies phones before persisting so a secret-store error
/// cannot leave Notes on screen.
pub fn set_device_notes(
    state: &AppState,
    params: DeviceNotesParams,
) -> anyhow::Result<RemoteLanStatus> {
    let changed = state
        .remote_lan
        .runtime
        .lock()
        .map_err(|_| anyhow::anyhow!("Phone remote state unavailable."))?
        .set_device_notes(&params.id, params.allowed);
    if changed {
        if !params.allowed {
            state.remote_lan.notify_notes_policy_changed();
            persist(state)?;
        } else {
            persist(state)?;
            state.remote_lan.notify_notes_policy_changed();
        }
    }
    Ok(publish_status(state))
}

/// Store the latest Notes snapshot for authorized paired phones. If Notes
/// sharing is off, keeps the snapshot empty (defense in depth). Holds the
/// `runtime` lock across the publish so a concurrent turn-off / disable can
/// never clear before this write lands and leave note text in memory. Never
/// logs note text and never emits on the global event bus.
pub fn publish_notes(state: &AppState, params: PublishNotesParams) {
    let Ok(runtime) = state.remote_lan.runtime.lock() else {
        return;
    };
    if !(runtime.persisted.enabled && runtime.persisted.notes_enabled) {
        if !state.remote_lan.notes_tx.borrow().text.is_empty() {
            state.remote_lan.clear_notes();
        }
        return;
    }
    state.remote_lan.publish_notes(
        params.text.as_deref(),
        params.font_scale.as_deref(),
        params.prompter,
    );
}

/// Whether `device_id` may read Notes right now (live check per socket send).
pub(crate) fn device_may_read_notes(state: &AppState, device_id: &str) -> bool {
    state
        .remote_lan
        .runtime
        .lock()
        .map(|runtime| runtime.device_may_read_notes(device_id))
        .unwrap_or(false)
}

/// Plan 267 P3: whether a phone's frame is a key its role may not send.
/// Read live, so a role change applies to the very next frame. A device the
/// runtime no longer knows (revoked, its socket not closed yet) and an
/// unreadable runtime send no key at all.
pub(crate) fn producer_denial(state: &AppState, device_id: &str, text: &str) -> Option<String> {
    let role = state
        .remote_lan
        .runtime
        .lock()
        .ok()
        .and_then(|runtime| runtime.device_role(device_id));
    match role {
        Some(remote_lan::LanRole::Full) => None,
        Some(remote_lan::LanRole::Producer) => remote_lan::producer_denial(text),
        None => remote_lan::intent_denial(text),
    }
}

pub fn rename_device(state: &AppState, params: DeviceParams) -> anyhow::Result<RemoteLanStatus> {
    let renamed = state
        .remote_lan
        .runtime
        .lock()
        .map_err(|_| anyhow::anyhow!("Phone remote state unavailable."))?
        .rename_device(&params.id, params.name.as_deref().unwrap_or_default());
    if renamed {
        persist(state)?;
    }
    Ok(publish_status(state))
}

pub fn lan_router(state: AppState) -> Router {
    Router::new()
        .route(
            "/",
            get(|| async { asset("text/html; charset=utf-8", INDEX_HTML) }),
        )
        .route(
            "/app.js",
            get(|| async { asset("text/javascript; charset=utf-8", APP_JS) }),
        )
        .route(
            "/remote-client.js",
            get(|| async { asset("text/javascript; charset=utf-8", REMOTE_CLIENT_JS) }),
        )
        .route(
            "/hmac.js",
            get(|| async { asset("text/javascript; charset=utf-8", HMAC_JS) }),
        )
        .route(
            "/stage.js",
            get(|| async { asset("text/javascript; charset=utf-8", STAGE_JS) }),
        )
        .route(
            "/notes.js",
            get(|| async { asset("text/javascript; charset=utf-8", NOTES_JS) }),
        )
        .route(
            "/app.css",
            get(|| async { asset("text/css; charset=utf-8", APP_CSS) }),
        )
        .route(
            "/manifest.webmanifest",
            get(|| async { asset("application/manifest+json", MANIFEST) }),
        )
        .route(
            "/icon.svg",
            get(|| async { asset("image/svg+xml", ICON_SVG) }),
        )
        .route(
            "/youtube-icon.svg",
            get(|| async { asset("image/svg+xml", YOUTUBE_ICON_SVG) }),
        )
        .route(
            "/x-logo.svg",
            get(|| async { asset("image/svg+xml", X_LOGO_SVG) }),
        )
        .route(
            "/x-verified-blue.svg",
            get(|| async { asset("image/svg+xml", X_VERIFIED_BLUE_SVG) }),
        )
        .route(
            "/x-verified-business.svg",
            get(|| async { asset("image/svg+xml", X_VERIFIED_BUSINESS_SVG) }),
        )
        .route(
            "/x-verified-government.svg",
            get(|| async { asset("image/svg+xml", X_VERIFIED_GOVERNMENT_SVG) }),
        )
        .route(
            "/chrome-ground-dark.webp",
            get(|| async { asset("image/webp", CHROME_GROUND_DARK_WEBP) }),
        )
        .route(
            "/chrome-ground-light.webp",
            get(|| async { asset("image/webp", CHROME_GROUND_LIGHT_WEBP) }),
        )
        .route("/ws", get(lan_ws_handler))
        .layer(axum::middleware::from_fn(guard_and_harden))
        .with_state(state)
}

fn asset(content_type: &'static str, body: impl IntoResponse) -> Response {
    ([(header::CONTENT_TYPE, content_type)], body).into_response()
}

/// `Host` must be an address literal (or localhost). A DNS-rebinding page
/// reaches us under its own hostname and is refused before any route runs.
fn host_is_address_literal(headers: &HeaderMap) -> bool {
    let Some(host) = headers
        .get(header::HOST)
        .and_then(|value| value.to_str().ok())
    else {
        return false;
    };
    let name = host.rsplit_once(':').map_or(host, |(name, port)| {
        if port.chars().all(|character| character.is_ascii_digit()) {
            name
        } else {
            host
        }
    });
    name == "localhost" || name.parse::<Ipv4Addr>().is_ok()
}

/// A browser always sends `Origin` on a websocket upgrade; it must be this
/// listener's own origin. Native clients send none.
fn origin_is_same_site(headers: &HeaderMap) -> bool {
    let Some(origin) = headers.get(header::ORIGIN) else {
        return true;
    };
    let (Ok(origin), Some(Ok(host))) = (
        origin.to_str(),
        headers.get(header::HOST).map(|value| value.to_str()),
    ) else {
        return false;
    };
    origin == format!("http://{host}")
}

async fn guard_and_harden(request: Request, next: Next) -> Response {
    if !host_is_address_literal(request.headers()) {
        return StatusCode::MISDIRECTED_REQUEST.into_response();
    }
    let mut response = next.run(request).await;
    let headers = response.headers_mut();
    for (name, value) in [
        (header::CONTENT_SECURITY_POLICY, CONTENT_SECURITY_POLICY),
        (header::CACHE_CONTROL, "no-store"),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        (header::REFERRER_POLICY, "no-referrer"),
        (header::X_FRAME_OPTIONS, "DENY"),
    ] {
        headers.insert(name, HeaderValue::from_static(value));
    }
    response
}

async fn lan_ws_handler(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Response {
    if !origin_is_same_site(&headers) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let limited = state
        .remote_lan
        .runtime
        .lock()
        .map(|mut runtime| runtime.is_rate_limited(peer.ip(), Instant::now()))
        .unwrap_or(true);
    if limited {
        return StatusCode::TOO_MANY_REQUESTS.into_response();
    }
    if state.remote_lan.connected_clients.load(Ordering::Relaxed) >= MAX_LAN_CLIENTS {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    ws.max_message_size(MAX_FRAME_BYTES)
        .max_frame_size(MAX_FRAME_BYTES)
        .on_upgrade(move |socket| lan_session(socket, state, peer.ip()))
}

async fn send_json(socket: &mut WebSocket, value: serde_json::Value) -> bool {
    socket
        .send(Message::Text(value.to_string().into()))
        .await
        .is_ok()
}

async fn reject(socket: &mut WebSocket, error: HandshakeError) {
    let _ = send_json(
        socket,
        serde_json::json!({ "t": "error", "code": error.code(), "message": error.message() }),
    )
    .await;
    let _ = socket.send(Message::Close(None)).await;
}

/// Counts an authenticated phone for its whole lifetime; every exit path
/// (close, cut, panic) decrements through Drop.
struct LanClientGuard {
    state: AppState,
    device_id: String,
}

impl LanClientGuard {
    fn new(state: &AppState, device_id: &str) -> Self {
        state
            .remote_lan
            .connected_clients
            .fetch_add(1, Ordering::Relaxed);
        if let Ok(mut runtime) = state.remote_lan.runtime.lock() {
            *runtime.connected.entry(device_id.to_string()).or_default() += 1;
        }
        publish_status(state);
        Self {
            state: state.clone(),
            device_id: device_id.to_string(),
        }
    }
}

impl Drop for LanClientGuard {
    fn drop(&mut self) {
        self.state
            .remote_lan
            .connected_clients
            .fetch_sub(1, Ordering::Relaxed);
        if let Ok(mut runtime) = self.state.remote_lan.runtime.lock() {
            if let Some(count) = runtime.connected.get_mut(&self.device_id) {
                *count = count.saturating_sub(1);
                if *count == 0 {
                    runtime.connected.remove(&self.device_id);
                }
            }
            if let Some(device) = runtime
                .persisted
                .devices
                .iter_mut()
                .find(|device| device.id == self.device_id)
            {
                device.last_seen_at = Some(chrono::Utc::now().to_rfc3339());
            }
        }
        publish_status(&self.state);
    }
}

async fn lan_session(mut socket: WebSocket, state: AppState, peer: IpAddr) {
    // Subscribe BEFORE the handshake so a revoke racing the pairing cannot
    // slip between "authenticated" and "watching for cuts".
    let cuts = state.remote_lan.cuts.subscribe();
    let server_nonce = remote_lan::b64(&remote_lan::random_32());
    if !send_json(
        &mut socket,
        serde_json::json!({ "t": "hello", "protocol": LAN_PROTOCOL, "serverNonce": server_nonce }),
    )
    .await
    {
        return;
    }

    let frame = match tokio::time::timeout(remote_lan::AUTH_DEADLINE, socket.recv()).await {
        Ok(Some(Ok(Message::Text(text)))) if text.len() <= MAX_PRE_AUTH_FRAME_BYTES => text,
        Ok(Some(Ok(_))) => {
            reject(&mut socket, HandshakeError::Malformed).await;
            return;
        }
        // Deadline, close, or transport error: nothing worth answering.
        _ => return,
    };
    let Ok(hello) = serde_json::from_str::<ClientHello>(frame.as_str()) else {
        reject(&mut socket, HandshakeError::Malformed).await;
        return;
    };

    let outcome = {
        let mut runtime = state
            .remote_lan
            .runtime
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        runtime.complete_handshake(&hello, &server_nonce, peer, Instant::now())
    };
    let session = match outcome {
        Ok(session) => session,
        Err(error) => {
            tracing::info!("Phone remote handshake refused ({}).", error.code());
            reject(&mut socket, error).await;
            return;
        }
    };
    if session.newly_paired
        && let Err(error) = persist(&state)
    {
        // A device that would vanish on restart is worse than a failed pairing.
        tracing::warn!("Could not persist the newly paired phone: {error:#}");
        if let Ok(mut runtime) = state.remote_lan.runtime.lock() {
            runtime.revoke_device(&session.device_id);
        }
        reject(&mut socket, HandshakeError::Malformed).await;
        return;
    }

    if !send_json(
        &mut socket,
        serde_json::json!({
            "t": "ready",
            "protocol": LAN_PROTOCOL,
            "deviceId": session.device_id,
            "deviceName": session.device_name,
            "role": session.role,
            "notesAllowed": device_may_read_notes(&state, &session.device_id),
            "mac": session.ready_mac,
        }),
    )
    .await
    {
        return;
    }

    let _guard = LanClientGuard::new(&state, &session.device_id);
    if session.newly_paired {
        state.emit_event(
            "remote.lan.paired",
            serde_json::json!({ "deviceId": session.device_id, "deviceName": session.device_name }),
        );
    }
    crate::websocket_session_with_handler_role_and_redaction(
        socket,
        state.clone(),
        crate::production_websocket_command_handler(BackendRole::Remote),
        BackendRole::Remote,
        false,
        Some((
            LanSession {
                device_id: session.device_id.clone(),
                verifier: SessionVerifier::new(session.session_key),
            },
            cuts,
        )),
    )
    .await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::remote_lan::{b64, derive_device_key, derive_session_key, mac, random_32};
    use crate::storage::Database;
    use futures_util::{SinkExt, StreamExt};
    use std::time::Duration;
    use tokio_tungstenite::tungstenite::Message as WsMessage;

    type Socket = tokio_tungstenite::WebSocketStream<
        tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
    >;

    fn test_state() -> AppState {
        let (events, _) = tokio::sync::broadcast::channel(64);
        let state = AppState::new(
            "renderer-token".to_string(),
            1234,
            events,
            Database::open_in_memory_for_tests(),
        );
        // The test secret store is one process-global cache: a device paired
        // (and persisted) by a parallel test would otherwise be loaded here.
        *state.remote_lan.runtime.lock().unwrap() = crate::remote_lan::LanRuntime::default();
        state
    }

    async fn serve(state: &AppState) -> SocketAddr {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        if let Ok(mut runtime) = state.remote_lan.runtime.lock() {
            runtime.bound_port = Some(address.port());
        }
        let app = lan_router(state.clone());
        tokio::spawn(async move {
            axum::serve(
                listener,
                app.into_make_service_with_connect_info::<SocketAddr>(),
            )
            .await
            .unwrap();
        });
        address
    }

    async fn next_json(socket: &mut Socket) -> Option<serde_json::Value> {
        loop {
            let message = tokio::time::timeout(Duration::from_secs(5), socket.next())
                .await
                .expect("socket answered in time")?;
            match message {
                Ok(WsMessage::Text(text)) => return serde_json::from_str(&text).ok(),
                Ok(WsMessage::Close(_)) | Err(_) => return None,
                Ok(_) => {}
            }
        }
    }

    struct Phone {
        socket: Socket,
        session_key: [u8; 32],
        seq: u64,
        device_id: String,
    }

    impl Phone {
        async fn send_signed(&mut self, body: serde_json::Value) {
            self.seq += 1;
            let body = body.to_string();
            let frame = serde_json::json!({
                "seq": self.seq,
                "mac": b64(&mac(&self.session_key, &["frame", &self.seq.to_string(), &body])),
                "body": body,
            });
            self.socket
                .send(WsMessage::Text(frame.to_string().into()))
                .await
                .unwrap();
        }

        async fn response(&mut self, id: &str) -> serde_json::Value {
            loop {
                let message = next_json(&mut self.socket)
                    .await
                    .expect("socket stayed open");
                if message["id"] == id {
                    return message;
                }
            }
        }
    }

    async fn pair(state: &AppState, address: SocketAddr, name: &str) -> Phone {
        let ticket = state
            .remote_lan
            .runtime
            .lock()
            .unwrap()
            .begin_pairing(Instant::now());
        let (mut socket, _) = tokio_tungstenite::connect_async(format!("ws://{address}/ws"))
            .await
            .unwrap();
        let hello = next_json(&mut socket).await.unwrap();
        assert_eq!(hello["t"], "hello");
        assert_eq!(hello["protocol"], 2);
        let server_nonce = hello["serverNonce"].as_str().unwrap().to_string();
        let client_nonce = b64(&random_32());
        socket
            .send(WsMessage::Text(
                serde_json::json!({
                    "t": "pair",
                    "pairingId": ticket.id,
                    "clientNonce": client_nonce,
                    "deviceName": name,
                    "mac": b64(&mac(&ticket.secret, &["pair", &server_nonce, &client_nonce])),
                })
                .to_string()
                .into(),
            ))
            .await
            .unwrap();
        let ready = next_json(&mut socket).await.unwrap();
        assert_eq!(ready["t"], "ready", "{ready}");
        let device_key = derive_device_key(&ticket.secret, &server_nonce, &client_nonce);
        assert_eq!(
            ready["mac"],
            crate::remote_lan::ready_mac(&device_key, &server_nonce, &client_nonce),
            "the desktop proves it holds the key too"
        );
        Phone {
            socket,
            session_key: derive_session_key(&device_key, &server_nonce, &client_nonce),
            seq: 0,
            device_id: ready["deviceId"].as_str().unwrap().to_string(),
        }
    }

    #[tokio::test]
    async fn lan_router_serves_the_page_and_nothing_from_the_main_router() {
        let state = test_state();
        let address = serve(&state).await;
        let client = reqwest::Client::new();

        let page = client
            .get(format!("http://{address}/"))
            .send()
            .await
            .unwrap();
        assert_eq!(page.status(), 200);
        let csp = page.headers()["content-security-policy"].to_str().unwrap();
        assert!(csp.contains("default-src 'self'"));
        assert!(csp.contains("frame-ancestors 'none'"));
        assert_eq!(page.headers()["cache-control"], "no-store");
        assert_eq!(page.headers()["x-content-type-options"], "nosniff");

        // Plan 165: chat rows show YouTube's official icon file, unmodified.
        let youtube_icon = client
            .get(format!("http://{address}/youtube-icon.svg"))
            .send()
            .await
            .unwrap();
        assert_eq!(youtube_icon.status(), 200);
        assert_eq!(youtube_icon.headers()["content-type"], "image/svg+xml");
        assert_eq!(youtube_icon.text().await.unwrap(), YOUTUBE_ICON_SVG);
        assert!(YOUTUBE_ICON_SVG.contains("fill=\"rgb(100%, 0%, 19.999695%)\""));

        // Plan 167: X's mark and verified checks, X's kit files unmodified.
        for (path, body) in [
            ("/x-logo.svg", X_LOGO_SVG),
            ("/x-verified-blue.svg", X_VERIFIED_BLUE_SVG),
            ("/x-verified-business.svg", X_VERIFIED_BUSINESS_SVG),
            ("/x-verified-government.svg", X_VERIFIED_GOVERNMENT_SVG),
        ] {
            let response = client
                .get(format!("http://{address}{path}"))
                .send()
                .await
                .unwrap();
            assert_eq!(response.status(), 200, "{path}");
            assert_eq!(response.headers()["content-type"], "image/svg+xml");
            assert_eq!(response.text().await.unwrap(), body);
        }
        assert!(X_VERIFIED_BLUE_SVG.contains("#1d9bf0"));

        // Everything the loopback router serves must be structurally absent.
        for path in [
            "/health",
            "/preview/live.mjpeg",
            "/preview/live.jpg",
            "/preview/camera/live.png",
            "/preview/anything",
            "/sessions/abc/poster",
            "/compositor/status",
            "/oauth/callback",
        ] {
            let response = client
                .get(format!("http://{address}{path}"))
                .send()
                .await
                .unwrap();
            assert_eq!(response.status(), 404, "{path} must not exist on the LAN");
        }

        let rebound = client
            .get(format!("http://{address}/"))
            .header("host", "evil.example")
            .send()
            .await
            .unwrap();
        assert_eq!(rebound.status(), 421);
    }

    #[tokio::test]
    async fn lan_router_serves_the_chrome_ground_from_the_desktop_files() {
        let state = test_state();
        let address = serve(&state).await;
        let client = reqwest::Client::new();
        let assets = concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets/backgrounds");

        for (path, file) in [
            ("/chrome-ground-dark.webp", "chrome-ground-dark.webp"),
            ("/chrome-ground-light.webp", "chrome-ground-light.webp"),
        ] {
            let response = client
                .get(format!("http://{address}{path}"))
                .send()
                .await
                .unwrap();
            assert_eq!(response.status(), 200, "{path}");
            assert_eq!(response.headers()["content-type"], "image/webp", "{path}");
            // The same hardening as every other page asset.
            assert_eq!(response.headers()["cache-control"], "no-store", "{path}");
            assert_eq!(
                response.headers()["content-security-policy"],
                CONTENT_SECURITY_POLICY,
                "{path}"
            );
            let served = response.bytes().await.unwrap();
            // Plan 208 S1's still, byte for byte: the file at the repository
            // root that the desktop paints, never a copy.
            let on_disk = std::fs::read(format!("{assets}/{file}")).unwrap();
            assert_eq!(served.as_ref(), on_disk.as_slice(), "{path}");
            assert_eq!(&served[..4], b"RIFF", "{path}");
            assert_eq!(&served[8..12], b"WEBP", "{path}");
        }

        // A CSS background image is an image load: `img-src 'self'` covers
        // the ground without widening the policy.
        assert!(CONTENT_SECURITY_POLICY.contains("img-src 'self'"));
        assert!(APP_CSS.contains("url('/chrome-ground-dark.webp')"));
        assert!(APP_CSS.contains("url('/chrome-ground-light.webp')"));
    }

    #[tokio::test]
    async fn backend_tokens_mean_nothing_on_the_lan_socket() {
        let state = test_state();
        let address = serve(&state).await;
        for token in [state.token.clone(), state.admin_token.clone()] {
            let (mut socket, _) =
                tokio_tungstenite::connect_async(format!("ws://{address}/ws?token={token}"))
                    .await
                    .unwrap();
            assert_eq!(next_json(&mut socket).await.unwrap()["t"], "hello");
            // A protocol-1 style command instead of a handshake.
            socket
                .send(WsMessage::Text(
                    r#"{"id":"1","method":"remote.describe"}"#.into(),
                ))
                .await
                .unwrap();
            let answer = next_json(&mut socket).await.unwrap();
            assert_eq!(answer["t"], "error");
            assert!(next_json(&mut socket).await.is_none(), "socket must close");
        }

        let mut request =
            tokio_tungstenite::tungstenite::client::IntoClientRequest::into_client_request(
                format!("ws://{address}/ws"),
            )
            .unwrap();
        request
            .headers_mut()
            .insert("origin", "https://evil.example".parse().unwrap());
        assert!(
            tokio_tungstenite::connect_async(request).await.is_err(),
            "a cross-site page must not open the socket"
        );
    }

    #[tokio::test]
    async fn paired_phone_gets_the_remote_allowlist_projected_chat_and_no_renderer_token() {
        let state = test_state();
        let address = serve(&state).await;
        let mut phone = pair(&state, address, "iPhone · Safari").await;
        assert_eq!(
            state.remote_lan.connected_clients.load(Ordering::Relaxed),
            1
        );

        phone
            .send_signed(serde_json::json!({ "id": "d", "method": "remote.describe" }))
            .await;
        let mut seen = Vec::new();
        let describe = loop {
            let message = next_json(&mut phone.socket).await.unwrap();
            if message["id"] == "d" {
                break message;
            }
            seen.push(message);
        };
        assert_eq!(describe["ok"], true);
        assert!(
            seen.iter()
                .all(|message| message["event"] != "backend.ready"),
            "backend.ready carries the renderer token"
        );

        phone
            .send_signed(serde_json::json!({ "id": "s", "method": "session.start" }))
            .await;
        assert_eq!(
            phone.response("s").await["error"]["code"],
            "forbidden-method"
        );
        phone
            .send_signed(serde_json::json!({
                "id": "f", "method": "events.setIncluded", "params": { "events": ["liveChat.message"] }
            }))
            .await;
        assert_eq!(phone.response("f").await["ok"], false);

        phone
            .send_signed(serde_json::json!({ "id": "c", "method": "remote.chat.snapshot" }))
            .await;
        let snapshot = phone.response("c").await;
        assert_eq!(snapshot["ok"], true);
        assert!(snapshot["payload"]["messages"].is_array());
        assert_eq!(snapshot["payload"]["highlight"]["phase"], "idle");

        state.emit_event(
            "liveChat.message",
            serde_json::json!({
                "id": "twitch:1", "platform": "twitch", "authorId": "author-secret",
                "authorName": "Viewer", "authorAvatarUrl": "https://cdn.example/a.png",
                "sessionId": "session-secret", "messageText": "hi", "eventType": "message",
                "fragments": [], "isDeleted": false
            }),
        );
        let event = loop {
            let message = next_json(&mut phone.socket).await.unwrap();
            assert_ne!(message["event"], "liveChat.message", "raw chat leaked");
            if message["event"] == "remote.chat.message" {
                break message;
            }
        };
        assert_eq!(event["payload"]["message"]["authorName"], "Viewer");
        let raw = event.to_string();
        assert!(!raw.contains("secret") && !raw.contains("http"), "{raw}");
    }

    #[tokio::test]
    async fn unsigned_and_replayed_frames_end_the_socket() {
        let state = test_state();
        let address = serve(&state).await;

        let mut phone = pair(&state, address, "A").await;
        phone
            .socket
            .send(WsMessage::Text(
                r#"{"id":"1","method":"remote.describe"}"#.into(),
            ))
            .await
            .unwrap();
        assert!(next_json(&mut phone.socket).await.is_none());

        let mut phone = pair(&state, address, "B").await;
        phone
            .send_signed(serde_json::json!({ "id": "1", "method": "remote.describe" }))
            .await;
        assert_eq!(phone.response("1").await["ok"], true);
        phone.seq -= 1; // replay the accepted sequence number
        phone
            .send_signed(serde_json::json!({ "id": "2", "method": "remote.describe" }))
            .await;
        assert!(next_json(&mut phone.socket).await.is_none());
    }

    #[tokio::test]
    async fn revoke_cuts_one_phone_and_stop_cuts_the_rest() {
        let state = test_state();
        let address = serve(&state).await;
        let mut first = pair(&state, address, "First").await;
        let mut second = pair(&state, address, "Second").await;
        assert_eq!(status(&state).devices.len(), 2);
        assert!(status(&state).devices.iter().all(|device| device.connected));

        revoke_device(
            &state,
            DeviceParams {
                id: first.device_id.clone(),
                name: None,
            },
        )
        .unwrap();
        assert!(
            next_json(&mut first.socket).await.is_none(),
            "revoked phone drops"
        );

        second
            .send_signed(serde_json::json!({ "id": "alive", "method": "remote.describe" }))
            .await;
        assert_eq!(second.response("alive").await["ok"], true);
        assert_eq!(status(&state).devices.len(), 1);

        stop(&state);
        assert!(
            next_json(&mut second.socket).await.is_none(),
            "stop cuts everyone"
        );
        tokio::time::timeout(Duration::from_secs(5), async {
            while state.remote_lan.connected_clients.load(Ordering::Relaxed) != 0 {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("client count returns to zero");
    }

    /// Waits for the next pushed status and what it says about the firewall.
    async fn pushed_firewall(state: &AppState, ask: fn(u16) -> bool) -> bool {
        let mut events = state.events.subscribe();
        check_firewall_with(state, ask);
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let event = events.recv().await.unwrap();
                if event.event == "remote.lan.status" {
                    return event.payload["firewallBlocks"] == true;
                }
            }
        })
        .await
        .expect("a changed answer is pushed")
    }

    /// W235: Windows writes its Block rule while our bind goes on working.
    #[tokio::test]
    async fn a_firewall_block_reaches_the_status_and_goes_with_it() {
        let state = test_state();
        let wire = |state: &AppState| serde_json::to_value(status(state)).unwrap();
        // Off: nothing is read.
        check_firewall_with(&state, |_| panic!("nobody listens"));
        state.remote_lan.runtime.lock().unwrap().bound_port = Some(7420);
        assert!(wire(&state).get("firewallBlocks").is_none());

        assert!(pushed_firewall(&state, |port| port == 7420).await);
        assert_eq!(wire(&state)["firewallBlocks"], true);
        // Allowed in Windows meanwhile.
        assert!(!pushed_firewall(&state, |_| false).await);
        assert!(wire(&state).get("firewallBlocks").is_none());

        assert!(pushed_firewall(&state, |_| true).await);
        stop(&state);
        assert!(wire(&state).get("firewallBlocks").is_none());
    }

    /// The question is answered while an earlier read still runs: that read
    /// may have seen the old rules, so one more follows it.
    #[tokio::test]
    async fn asking_during_a_read_reads_once_more() {
        use std::sync::atomic::AtomicUsize;
        static READS: AtomicUsize = AtomicUsize::new(0);
        fn slow(_: u16) -> bool {
            std::thread::sleep(Duration::from_millis(50));
            READS.fetch_add(1, Ordering::SeqCst) == 1
        }
        let state = test_state();
        state.remote_lan.runtime.lock().unwrap().bound_port = Some(7420);
        for _ in 0..4 {
            check_firewall_with(&state, slow);
        }
        let idle =
            || state.remote_lan.runtime.lock().unwrap().firewall_check == FirewallCheck::Idle;
        tokio::time::timeout(Duration::from_secs(5), async {
            while !idle() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("the reads end");
        assert_eq!(READS.load(Ordering::SeqCst), 2, "four asks, two reads");
        assert!(status(&state).firewall_blocks, "the second answer stands");
    }

    #[test]
    fn status_never_serialises_key_material() {
        let state = test_state();
        {
            let mut runtime = state.remote_lan.runtime.lock().unwrap();
            runtime.persisted.enabled = true;
            runtime
                .persisted
                .devices
                .push(crate::remote_lan::LanDevice {
                    id: "device-1".to_string(),
                    name: "Pixel".to_string(),
                    key: "KEY-MATERIAL".to_string(),
                    created_at: "2026-09-18T10:00:00Z".to_string(),
                    last_seen_at: None,
                    role: crate::remote_lan::LanRole::Producer,
                    notes_allowed: None,
                });
            runtime.begin_pairing(Instant::now());
        }
        let serialized = serde_json::to_string(&status(&state)).unwrap();
        assert!(!serialized.contains("KEY-MATERIAL"));
        assert!(!serialized.contains("\"key\""));
        assert!(!serialized.contains("null"), "{serialized}");
        assert!(serialized.contains("pairingExpiresAt"));
        // Plan 267 P3: the role reaches Settings.
        assert!(serialized.contains(r#""role":"producer""#), "{serialized}");
    }

    fn headers(pairs: &[(&'static str, &'static str)]) -> HeaderMap {
        let mut headers = HeaderMap::new();
        for (name, value) in pairs {
            headers.insert(*name, HeaderValue::from_static(value));
        }
        headers
    }

    #[test]
    fn only_address_literal_hosts_are_served() {
        assert!(host_is_address_literal(&headers(&[(
            "host",
            "192.168.1.20:7420"
        )])));
        assert!(host_is_address_literal(&headers(&[("host", "10.0.0.2")])));
        assert!(host_is_address_literal(&headers(&[(
            "host",
            "localhost:7420"
        )])));
        // DNS rebinding arrives under the attacker's name.
        assert!(!host_is_address_literal(&headers(&[(
            "host",
            "evil.example:7420"
        )])));
        assert!(!host_is_address_literal(&headers(&[])));
    }

    #[test]
    fn websocket_origin_must_be_this_listener_or_absent() {
        assert!(origin_is_same_site(&headers(&[(
            "host",
            "192.168.1.20:7420"
        )])));
        assert!(origin_is_same_site(&headers(&[
            ("host", "192.168.1.20:7420"),
            ("origin", "http://192.168.1.20:7420"),
        ])));
        for origin in [
            "https://evil.example",
            "http://192.168.1.20:9999",
            "https://192.168.1.20:7420",
            "null",
        ] {
            let mut map = headers(&[("host", "192.168.1.20:7420")]);
            map.insert("origin", HeaderValue::from_str(origin).unwrap());
            assert!(!origin_is_same_site(&map), "{origin} must be refused");
        }
    }

    #[tokio::test]
    async fn notes_are_off_by_default_gated_for_producers_and_cleared_on_disable_or_revoke() {
        let state = test_state();
        state.remote_lan.runtime.lock().unwrap().persisted.enabled = true;
        let mut global_events = state.events.subscribe();
        let address = serve(&state).await;

        let mut full = pair(&state, address, "Host iPhone").await;
        // Notes is off by default: no unsolicited Notes frame is sent on connect.
        assert!(
            tokio::time::timeout(Duration::from_millis(100), full.socket.next())
                .await
                .is_err(),
            "no unsolicited Notes frame when Notes sharing is off"
        );

        // Publishing while Notes sharing is off must NOT store or deliver text.
        publish_notes(
            &state,
            PublishNotesParams {
                text: Some("SECRET_WHILE_OFF".into()),
                font_scale: Some("lg".into()),
                prompter: None,
            },
        );
        assert!(state.remote_lan.notes_tx.borrow().text.is_empty());

        // Pair a second phone and make it a Producer.
        let producer_paired = pair(&state, address, "Producer iPad").await;
        let producer_id = producer_paired.device_id.clone();
        set_device_role(
            &state,
            DeviceRoleParams {
                id: producer_id.clone(),
                role: crate::remote_lan::LanRole::Producer,
            },
        )
        .unwrap();
        // Wait for the old producer socket to close, then reconnect as Producer.
        drop(producer_paired);
        let producer_key = {
            let runtime = state.remote_lan.runtime.lock().unwrap();
            let dev = runtime
                .persisted
                .devices
                .iter()
                .find(|d| d.id == producer_id)
                .unwrap();
            crate::remote_lan::b64_decode_32(&dev.key).unwrap()
        };
        let (mut prod_socket, _) = tokio_tungstenite::connect_async(format!("ws://{address}/ws"))
            .await
            .unwrap();
        let hello = next_json(&mut prod_socket).await.unwrap();
        let server_nonce = hello["serverNonce"].as_str().unwrap().to_string();
        let client_nonce = b64(&random_32());
        let auth_mac = b64(&mac(&producer_key, &["auth", &server_nonce, &client_nonce]));
        prod_socket
            .send(WsMessage::Text(
                serde_json::json!({
                    "t": "auth",
                    "deviceId": producer_id,
                    "clientNonce": client_nonce,
                    "mac": auth_mac,
                })
                .to_string()
                .into(),
            ))
            .await
            .unwrap();
        let ready = next_json(&mut prod_socket).await.unwrap();
        assert_eq!(ready["t"], "ready");
        assert_eq!(ready["role"], "producer");
        assert_eq!(ready["notesAllowed"], false);

        // Turn Notes ON and publish live text + prompter position.
        set_notes_enabled(&state, SetNotesEnabledParams { enabled: true }).unwrap();
        let on_empty = next_json(&mut full.socket).await.unwrap();
        assert_eq!(on_empty["event"], "remote.notes");
        assert_eq!(on_empty["payload"]["allowed"], true);

        let secret = "PRIVATE_TELEPROMPTER_LINE_42";
        publish_notes(
            &state,
            PublishNotesParams {
                text: Some(secret.into()),
                font_scale: Some("xl".into()),
                prompter: Some(crate::remote_lan::LanNotesPrompter {
                    state: "playing".into(),
                    place_chars: 12,
                    progress: 400,
                    words_per_minute: 160,
                    count: None,
                }),
            },
        );
        let live = next_json(&mut full.socket).await.unwrap();
        assert_eq!(live["event"], "remote.notes");
        assert_eq!(live["payload"]["allowed"], true);
        assert_eq!(live["payload"]["text"], secret);
        assert_eq!(live["payload"]["fontScale"], "xl");
        assert_eq!(live["payload"]["prompter"]["state"], "playing");
        assert_eq!(live["payload"]["prompter"]["placeChars"], 12);

        // Position-only prompter tick omits `text` on the wire while keeping
        // the backend's stored text intact for new readers.
        publish_notes(
            &state,
            PublishNotesParams {
                text: None,
                font_scale: None,
                prompter: Some(crate::remote_lan::LanNotesPrompter {
                    state: "playing".into(),
                    place_chars: 24,
                    progress: 800,
                    words_per_minute: 160,
                    count: None,
                }),
            },
        );
        let delta = next_json(&mut full.socket).await.unwrap();
        assert_eq!(delta["event"], "remote.notes");
        assert_eq!(delta["payload"]["allowed"], true);
        assert!(
            delta["payload"].get("text").is_none(),
            "position-only tick must omit unchanged text: {delta}"
        );
        assert_eq!(delta["payload"]["prompter"]["placeChars"], 24);

        // Producer MUST NOT have received anything containing the secret.
        let prod_silent =
            tokio::time::timeout(Duration::from_millis(200), prod_socket.next()).await;
        assert!(
            prod_silent.is_err(),
            "Producer must not receive Notes updates until explicitly granted"
        );

        // Explicitly grant Notes to Producer -> receives live text at once.
        set_device_notes(
            &state,
            DeviceNotesParams {
                id: producer_id.clone(),
                allowed: true,
            },
        )
        .unwrap();
        let prod_granted = next_json(&mut prod_socket).await.unwrap();
        assert_eq!(prod_granted["event"], "remote.notes");
        assert_eq!(prod_granted["payload"]["allowed"], true);
        assert_eq!(prod_granted["payload"]["text"], secret);

        // Hide Notes for Producer -> cleared immediately.
        set_device_notes(
            &state,
            DeviceNotesParams {
                id: producer_id.clone(),
                allowed: false,
            },
        )
        .unwrap();
        let prod_cleared = next_json(&mut prod_socket).await.unwrap();
        assert_eq!(prod_cleared["event"], "remote.notes");
        assert_eq!(prod_cleared["payload"]["allowed"], false);
        assert_eq!(prod_cleared["payload"]["cleared"], true);

        // Phone cannot mutate Notes or change Notes settings.
        for forbidden in [
            "remote.lan.notes.set",
            "remote.lan.devices.notes",
            "remote.lan.notes.publish",
        ] {
            full.send_signed(serde_json::json!({ "id": forbidden, "method": forbidden }))
                .await;
            let resp = full.response(forbidden).await;
            assert_eq!(resp["ok"], false);
            assert_eq!(resp["error"]["code"], "forbidden-method");
        }

        // Turning Notes OFF clears Full phone immediately and wipes backend text.
        set_notes_enabled(&state, SetNotesEnabledParams { enabled: false }).unwrap();
        let full_cleared = next_json(&mut full.socket).await.unwrap();
        assert_eq!(full_cleared["event"], "remote.notes");
        assert_eq!(full_cleared["payload"]["allowed"], false);
        assert_eq!(full_cleared["payload"]["cleared"], true);
        assert!(state.remote_lan.notes_tx.borrow().text.is_empty());

        // Turn Notes back ON, publish, then revoke Full phone -> receives clear before close.
        set_notes_enabled(&state, SetNotesEnabledParams { enabled: true }).unwrap();
        let _ = next_json(&mut full.socket).await.unwrap();
        publish_notes(
            &state,
            PublishNotesParams {
                text: Some("BEFORE_REVOKE".into()),
                font_scale: Some("lg".into()),
                prompter: None,
            },
        );
        let before_revoke = next_json(&mut full.socket).await.unwrap();
        assert_eq!(before_revoke["payload"]["text"], "BEFORE_REVOKE");
        revoke_device(
            &state,
            DeviceParams {
                id: full.device_id.clone(),
                name: None,
            },
        )
        .unwrap();
        let clear_before_close = next_json(&mut full.socket).await.unwrap();
        assert_eq!(clear_before_close["event"], "remote.notes");
        assert_eq!(clear_before_close["payload"]["cleared"], true);
        assert!(next_json(&mut full.socket).await.is_none());

        // Verify Notes text NEVER entered the global ServerEvent bus.
        while let Ok(event) = global_events.try_recv() {
            let serialized = serde_json::to_string(&event).unwrap();
            assert!(!serialized.contains(secret), "global event leaked notes");
            assert!(
                !serialized.contains("BEFORE_REVOKE"),
                "global event leaked notes"
            );
            assert_ne!(event.event, "remote.notes");
        }
    }

    #[tokio::test]
    async fn disable_and_revoke_always_deliver_clear_frame_before_closing() {
        let state = test_state();
        let address = serve(&state).await;

        for round in 0..20 {
            {
                let mut runtime = state.remote_lan.runtime.lock().unwrap();
                runtime.persisted.enabled = true;
                runtime.persisted.notes_enabled = true;
            }
            let mut phone = pair(&state, address, &format!("Phone {round}")).await;
            // Initial allowed frame on connect.
            let initial = next_json(&mut phone.socket).await.unwrap();
            assert_eq!(initial["event"], "remote.notes");
            assert_eq!(initial["payload"]["allowed"], true);

            publish_notes(
                &state,
                PublishNotesParams {
                    text: Some(format!("SECRET_ROUND_{round}")),
                    font_scale: Some("lg".into()),
                    prompter: None,
                },
            );
            let live = next_json(&mut phone.socket).await.unwrap();
            assert_eq!(live["payload"]["text"], format!("SECRET_ROUND_{round}"));

            if round % 2 == 0 {
                // Disable Phone remote completely (clears notes AND cuts all).
                disable(&state).unwrap();
            } else {
                revoke_device(
                    &state,
                    DeviceParams {
                        id: phone.device_id.clone(),
                        name: None,
                    },
                )
                .unwrap();
            }

            let cleared = next_json(&mut phone.socket).await;
            assert!(
                cleared.as_ref().is_some_and(|frame| {
                    frame["event"] == "remote.notes"
                        && frame["payload"]["allowed"] == false
                        && frame["payload"]["cleared"] == true
                }),
                "round {round}: phone must receive clear frame before close, got {cleared:?}"
            );
            assert!(
                next_json(&mut phone.socket).await.is_none(),
                "round {round}: socket must close after clear frame"
            );
            // Remove device left over from `disable` rounds so we stay under the 16-device cap.
            let _ = state
                .remote_lan
                .runtime
                .lock()
                .unwrap()
                .revoke_device(&phone.device_id);
        }
    }

    #[test]
    fn turning_notes_off_during_concurrent_publishes_never_leaves_text_in_memory() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering};

        let state = test_state();
        for round in 0..200 {
            {
                let mut runtime = state.remote_lan.runtime.lock().unwrap();
                runtime.persisted.enabled = true;
                runtime.persisted.notes_enabled = true;
            }
            let stop_publishing = Arc::new(AtomicBool::new(false));
            let pub_state = state.clone();
            let pub_stop = stop_publishing.clone();
            let publisher = std::thread::spawn(move || {
                let mut tick = 0u32;
                while !pub_stop.load(Ordering::Relaxed) {
                    tick = tick.wrapping_add(1);
                    if tick.is_multiple_of(3) {
                        publish_notes(
                            &pub_state,
                            PublishNotesParams {
                                text: None,
                                font_scale: None,
                                prompter: Some(crate::remote_lan::LanNotesPrompter {
                                    state: "playing".into(),
                                    place_chars: tick as usize,
                                    progress: 500,
                                    words_per_minute: 150,
                                    count: None,
                                }),
                            },
                        );
                    } else {
                        publish_notes(
                            &pub_state,
                            PublishNotesParams {
                                text: Some(format!("CONCURRENT_SECRET_{round}_{tick}")),
                                font_scale: Some("lg".into()),
                                prompter: None,
                            },
                        );
                    }
                }
            });

            // Let the publisher run a few iterations, then turn Notes or Phone
            // remote off while publishes are actively racing.
            std::thread::yield_now();
            if round % 2 == 0 {
                set_notes_enabled(&state, SetNotesEnabledParams { enabled: false }).unwrap();
            } else {
                disable(&state).unwrap();
            }
            assert!(
                state.remote_lan.notes_tx.borrow().text.is_empty(),
                "round {round}: Notes text stayed in backend memory right after turn-off"
            );
            // Keep publisher racing briefly after turn-off too: nothing may land.
            std::thread::yield_now();
            stop_publishing.store(true, Ordering::Relaxed);
            publisher.join().unwrap();
            assert!(
                state.remote_lan.notes_tx.borrow().text.is_empty(),
                "round {round}: a racing publish_notes left text in backend memory after turn-off"
            );
        }
    }
}
