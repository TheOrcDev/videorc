//! Backend transport roles and the command admission policy.
//!
//! Electron main receives the admin credential from the private backend
//! bootstrap pipe and must never forward it to preload. Renderers receive a
//! separate least-privilege credential. Method admission happens before JSON
//! parameters are interpreted or side effects begin.

use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackendRole {
    Renderer,
    Admin,
    /// Remote-control clients (Stream Deck plugin, Companion, ...). Hard
    /// allowlist: `remote.describe` + `remote.intent` only, and the event
    /// stream is locked to `remote.state`/`remote.ack` at connection setup.
    /// Assume hostile local software probes the port — everything else 403s.
    Remote,
    /// AI agents (plan 209). An agent token opens the `/mcp` router on the
    /// Agents listener and nothing else: `/ws` never authenticates one, and
    /// this role is admitted to no websocket method at all. Agent tools run
    /// through the catalog's executors, never through RPC admission.
    Agent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MethodAdmissionError {
    AdminOnly,
    RendererOnly,
    SmokeDisabled,
}

impl MethodAdmissionError {
    pub fn code(self) -> &'static str {
        match self {
            Self::AdminOnly | Self::RendererOnly => "forbidden-method",
            Self::SmokeDisabled => "smoke-method-disabled",
        }
    }

    pub fn message(self) -> &'static str {
        match self {
            Self::AdminOnly => "This backend method is restricted to Electron main.",
            Self::RendererOnly => "This backend method is restricted to the Studio window.",
            Self::SmokeDisabled => "This smoke/test backend method is unavailable in this process.",
        }
    }
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BackendBootstrap {
    pub host: String,
    pub port: u16,
    /// Renderer-scoped credential. This is the only backend secret preload may
    /// receive.
    pub token: String,
    /// Main-process credential. Electron strips this field before logging,
    /// emitting smoke markers, or notifying any renderer.
    pub admin_token: String,
    pub pid: u32,
    /// This backend's kernel start time (S4.M1 follow-up): the identity the
    /// token-free proofs bind to, so a client can tell this backend from any
    /// process holding its port later. `None` where it can't be read.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub start: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent_pid: Option<u32>,
    /// Where this backend keeps the files the renderer shows by basename
    /// (`videorc-asset://screen|banner/<file>`). Main serves those hosts from
    /// these roots instead of re-deriving them: on Linux the backend's data
    /// dir is `~/.videorc` while Electron's userData is `~/.config/Videorc`,
    /// so every takeover read "Missing" and banners never drew in the preview
    /// (release test 146, plan 0005).
    pub managed_asset_roots: ManagedAssetRoots,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ManagedAssetRoots {
    pub screens: String,
    pub banners: String,
    /// The soundboard's `Sounds` folder (plan 189), served as
    /// `videorc-asset://sound/<file>` to the monitor (release test 147,
    /// plan 0002: it 404'd on Linux, so "Hear sounds yourself" was silent).
    pub sounds: String,
}

pub fn authenticate_backend_token(
    supplied: &str,
    renderer_token: &str,
    admin_token: &str,
) -> Option<BackendRole> {
    if constant_time_equal(supplied.as_bytes(), admin_token.as_bytes()) {
        Some(BackendRole::Admin)
    } else if constant_time_equal(supplied.as_bytes(), renderer_token.as_bytes()) {
        Some(BackendRole::Renderer)
    } else {
        None
    }
}

pub(crate) fn constant_time_equal(left: &[u8], right: &[u8]) -> bool {
    let mut different = left.len() ^ right.len();
    let width = left.len().max(right.len());
    for index in 0..width {
        let a = left.get(index).copied().unwrap_or(0);
        let b = right.get(index).copied().unwrap_or(0);
        different |= usize::from(a ^ b);
    }
    different == 0
}

pub fn authorize_backend_method(
    role: BackendRole,
    method: &str,
    smoke_rpc_enabled: bool,
) -> Result<(), MethodAdmissionError> {
    // Plan 209 D19, Security: the Agent role reaches no RPC, smoke methods
    // included. Its only door is the `/mcp` router on the Agents listener,
    // which calls the catalog's executors directly.
    if role == BackendRole::Agent {
        return Err(MethodAdmissionError::AdminOnly);
    }

    if renderer_smoke_method(method) {
        if role == BackendRole::Remote {
            return Err(MethodAdmissionError::AdminOnly);
        }
        if !cfg!(debug_assertions) || !smoke_rpc_enabled {
            return Err(MethodAdmissionError::SmokeDisabled);
        }
        // These maintained smokes must run on the renderer-role socket: the
        // lane probe shares the renderer's real dispatcher, while capture
        // recovery uses the same public connection marker as the TCC-owned
        // app. The exact allowlist is compiled inert in release builds and
        // still requires the explicit smoke runtime switch in debug builds.
        return Ok(());
    }

    if smoke_or_test_method(method) {
        if role != BackendRole::Admin {
            return Err(MethodAdmissionError::AdminOnly);
        }
        if !cfg!(debug_assertions) || !smoke_rpc_enabled {
            return Err(MethodAdmissionError::SmokeDisabled);
        }
        return Ok(());
    }

    if role == BackendRole::Remote {
        // Default-deny: the remote surface is an allowlist, never a blocklist.
        return if remote_allowed_method(method) {
            Ok(())
        } else {
            Err(MethodAdmissionError::AdminOnly)
        };
    }

    if admin_only_method(method) && role != BackendRole::Admin {
        return Err(MethodAdmissionError::AdminOnly);
    }
    if renderer_only_method(method) && role != BackendRole::Renderer {
        return Err(MethodAdmissionError::RendererOnly);
    }
    Ok(())
}

/// Plan 209 S3: the Studio listens for agent intents, answers them and
/// publishes the agent projection. Main never executes an intent, so an
/// admin socket cannot listen for or ack one; remote sockets are already
/// refused by their allowlist.
fn renderer_only_method(method: &str) -> bool {
    matches!(
        method,
        "agent.intent.listen"
            | "agent.intent.ack"
            | "agent.surface.publish"
            // Plan 266 D2: only the GPUI Studio answers an ask card.
            | "agent.confirm.answer"
            | "cloud.speech.sync"
            | "cloud.speech.audio"
            | "cloud.speech.overlay"
            // Guest captions: the room renderer's guest mix, captions only.
            | "cloud.speech.guests.sync"
            | "cloud.speech.guests.audio"
            // Plan 224: the one answer that carries a LiveKit token goes to
            // the renderer that joins the room, never to a remote or main.
            | "cloud.room.token.refresh"
            | "cloud.show.handOff"
            | "cloud.show.check"
            // Plan 249 S24: the room renderer's accepted presentation, its
            // desired facts and the kept presentation read back.
            | "cloud.presentation.accepted"
            | "cloud.controller.desired"
            | "cloud.presentation.restore"
            // Plan 253 S7: only the room renderer measures the room.
            | "cloud.room.latency.report"
            // Plan 249 S11: only the room renderer asks for room HTML layers.
            | "cloud.htmlLayers.want"
            // Plan 260 S1.8 (P391): the room's avatar content, for the
            // Studio's Program preview.
            | "cloud.room.avatar.get"
    )
}

fn renderer_smoke_method(method: &str) -> bool {
    matches!(
        method,
        "test.commandLanes.accountMaintenance.block"
            | "test.commandLanes.accountMaintenance.status"
            | "test.commandLanes.accountMaintenance.release"
            | "test.commandLanes.liveControl.block"
            | "test.captureRecovery.injectCameraDeliveryDegradation"
            | "test.captureRecovery.injectScreenDeliveryDegradation"
            | "test.captureRecovery.cameraCadenceEvidence"
            | "test.captureRecovery.screenCadenceEvidence"
            // Plan 094 (S4): the quota drill seeds a fake-API YouTube account
            // and forces the breaker's expiry from the renderer-role smoke
            // socket; the handler also requires the loopback API override.
            | "test.youtubeQuota.forceExpiry"
            | "test.youtubeQuota.seedAccount"
            // Plan 140 (S9): the drill sets the daily budget to prove a
            // removal sheds at 100% without a request.
            | "test.youtubeQuota.setBudget"
            // Plan 258 S3: smoke:camera-background holds the camera effect
            // stage's segment worker to prove the cover takes over (D6).
            | "test.cameraBackground.segmentationStall"
            // Plan 279 M2b: the app's camera lines, pictured in the lab.
            | "test.cameras.forceState"
            // Plan 234: the managed overlay smoke uses the app's renderer
            // socket and the same runtime switch as the other smoke seams.
            | "cloud.overlay.set"
            | "cloud.overlay.clear"
    )
}

fn remote_allowed_method(method: &str) -> bool {
    matches!(
        method,
        "remote.describe" | "remote.intent" | "remote.chat.snapshot"
    )
}

/// Constant-time check of a supplied token against the (optional, runtime-
/// rotatable) remote-control token. Disabled surface or absent token never
/// authenticates.
pub fn authenticate_remote_token(supplied: &str, remote_token: Option<&str>) -> bool {
    match remote_token {
        Some(token) if !token.is_empty() => {
            constant_time_equal(supplied.as_bytes(), token.as_bytes())
        }
        _ => false,
    }
}

fn smoke_or_test_method(method: &str) -> bool {
    method == "encoder_bridge.synthetic_record"
        || method == "recording.start_test"
        || method.starts_with("test.")
        || method.contains(".test.")
        || method.ends_with(".test")
}

fn admin_only_method(method: &str) -> bool {
    method.starts_with("resource.capability.")
        || method.starts_with("resource.admin.")
        || matches!(
            method,
            "account.auth.begin_intent"
                | "account.refresh"
                | "account.sign_out"
                | "account.windows_pilot_update_token"
                | "compositor.scene.update"
                // Plan 214 A4: only main knows the extension's activation or
                // the Windows setup step; the renderer never forges it.
                | "virtualCamera.platform.report"
                // Plan 232: only main hosts the overlay pages; the renderer
                // never says how one stands.
                | "htmlOverlays.host.report"
                | "preview.surface.take_native_host_commands"
                | "sessions.delete.resolve"
                | "sessions.delete.complete"
                | "sessions.delete.complete_admin"
                // Plan 168 S-A3: only main, which copied and sized the
                // folder, registers a pet pack.
                | "cohost.pet.import"
                // Plan 260 S1.5d: OBS's setup, its recording folder and the
                // stream key; main hands the renderer what it may see.
                | "obs.discover"
                | "obs.read"
                | "obs.readStreamKey"
                // Plan 260 S1.5c: it writes a bridge path into another app's
                // config; only main knows where its own bridge is.
                | "agents.config.add"
                // Plan 285: a person's own AI key goes in from the app itself,
                // never from a page that draws other people's chat.
                | "ai.keys.set"
                | "ai.keys.remove"
                | "ai.keys.check"
                | "ai.keys.choose"
        )
}

/// Only debug admin sockets admitted by the explicit smoke runtime switch may
/// use a caller-selected binary. Renderer and release requests always resolve
/// to the trusted bundled/default executable.
pub fn ffmpeg_override_allowed(role: BackendRole, smoke_rpc_enabled: bool) -> bool {
    cfg!(debug_assertions) && role == BackendRole::Admin && smoke_rpc_enabled
}

pub fn resolve_trusted_ffmpeg_path(
    requested: Option<&str>,
    role: BackendRole,
    smoke_rpc_enabled: bool,
) -> String {
    if ffmpeg_override_allowed(role, smoke_rpc_enabled) {
        crate::ffmpeg::resolve_ffmpeg_path_ref(requested)
    } else {
        crate::ffmpeg::default_ffmpeg_path()
    }
}

pub fn scrub_untrusted_ffmpeg_paths(
    value: &mut serde_json::Value,
    role: BackendRole,
    smoke_rpc_enabled: bool,
) {
    if ffmpeg_override_allowed(role, smoke_rpc_enabled) {
        return;
    }
    scrub_ffmpeg_paths_recursive(value);
}

fn scrub_ffmpeg_paths_recursive(value: &mut serde_json::Value) {
    match value {
        serde_json::Value::Object(object) => {
            object.remove("ffmpegPath");
            for child in object.values_mut() {
                scrub_ffmpeg_paths_recursive(child);
            }
        }
        serde_json::Value::Array(array) => {
            for child in array {
                scrub_ffmpeg_paths_recursive(child);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cloud_continuation_mutations_are_renderer_only() {
        for method in ["cloud.show.handOff", "cloud.show.check"] {
            assert_eq!(
                authorize_backend_method(BackendRole::Renderer, method, false),
                Ok(())
            );
            assert_eq!(
                authorize_backend_method(BackendRole::Admin, method, false),
                Err(MethodAdmissionError::RendererOnly)
            );
            assert!(authorize_backend_method(BackendRole::Remote, method, false).is_err());
        }
    }

    /// Plan 253 S7: only the room renderer measures the room.
    #[test]
    fn the_rooms_latency_report_is_renderer_only() {
        let method = "cloud.room.latency.report";
        assert_eq!(
            authorize_backend_method(BackendRole::Renderer, method, false),
            Ok(())
        );
        assert_eq!(
            authorize_backend_method(BackendRole::Admin, method, false),
            Err(MethodAdmissionError::RendererOnly)
        );
        assert!(authorize_backend_method(BackendRole::Remote, method, false).is_err());
        assert!(authorize_backend_method(BackendRole::Agent, method, false).is_err());
    }

    #[test]
    fn app_window_resolution_is_local_studio_authority() {
        for role in [BackendRole::Renderer, BackendRole::Admin] {
            assert!(authorize_backend_method(role, "sources.resolve_app_window", false).is_ok());
            assert!(authorize_backend_method(role, "sources.app_previews", false).is_ok());
            assert!(authorize_backend_method(role, "sources.scene_pictures", false).is_ok());
        }
        for role in [BackendRole::Remote, BackendRole::Agent] {
            assert!(authorize_backend_method(role, "sources.resolve_app_window", false).is_err());
            assert!(authorize_backend_method(role, "sources.app_previews", false).is_err());
            assert!(authorize_backend_method(role, "sources.scene_pictures", false).is_err());
        }
    }

    #[test]
    fn renderer_and_admin_credentials_are_distinct_roles() {
        assert_eq!(
            authenticate_backend_token("renderer-secret", "renderer-secret", "admin-secret"),
            Some(BackendRole::Renderer)
        );
        assert_eq!(
            authenticate_backend_token("admin-secret", "renderer-secret", "admin-secret"),
            Some(BackendRole::Admin)
        );
        assert_eq!(
            authenticate_backend_token("forged", "renderer-secret", "admin-secret"),
            None
        );
    }

    #[test]
    fn renderer_is_default_denied_for_admin_and_smoke_namespaces() {
        for method in [
            "resource.capability.issue",
            "resource.capability.revoke",
            "resource.admin.any_future_method",
            "sessions.delete.resolve",
            "preview.surface.take_native_host_commands",
            "compositor.scene.update",
            "account.auth.begin_intent",
            "account.refresh",
            "account.sign_out",
            "account.windows_pilot_update_token",
            "encoder_bridge.synthetic_record",
            "recording.start_test",
            "captions.test.inject-audio",
            "audio.test.disconnect",
            "audio.test.inject-pcm",
            "test.future.mutation",
        ] {
            assert_eq!(
                authorize_backend_method(BackendRole::Renderer, method, true),
                Err(MethodAdmissionError::AdminOnly),
                "renderer unexpectedly admitted {method}"
            );
        }
    }

    #[test]
    fn renderer_command_lane_smoke_seam_requires_debug_and_explicit_opt_in() {
        for method in [
            "test.commandLanes.accountMaintenance.block",
            "test.commandLanes.accountMaintenance.status",
            "test.commandLanes.accountMaintenance.release",
            "test.commandLanes.liveControl.block",
            "test.captureRecovery.injectCameraDeliveryDegradation",
            "test.captureRecovery.injectScreenDeliveryDegradation",
            "test.captureRecovery.cameraCadenceEvidence",
            "test.captureRecovery.screenCadenceEvidence",
            "test.youtubeQuota.forceExpiry",
            "test.youtubeQuota.seedAccount",
            "test.youtubeQuota.setBudget",
            "test.cameraBackground.segmentationStall",
        ] {
            assert_eq!(
                authorize_backend_method(BackendRole::Renderer, method, false),
                Err(MethodAdmissionError::SmokeDisabled),
                "renderer seam must stay inert without the runtime switch"
            );
            let admitted = authorize_backend_method(BackendRole::Renderer, method, true);
            if cfg!(debug_assertions) {
                assert_eq!(admitted, Ok(()), "debug smoke should admit {method}");
            } else {
                assert_eq!(admitted, Err(MethodAdmissionError::SmokeDisabled));
            }
            assert_eq!(
                authorize_backend_method(BackendRole::Remote, method, true),
                Err(MethodAdmissionError::AdminOnly),
                "remote-control clients must never reach {method}"
            );
        }
    }

    #[test]
    fn smoke_methods_need_debug_build_and_explicit_runtime_switch() {
        for method in [
            "encoder_bridge.synthetic_record",
            "test.commandLanes.accountMaintenance.block",
            "test.commandLanes.accountMaintenance.status",
            "test.commandLanes.accountMaintenance.release",
            "test.commandLanes.liveControl.block",
            "test.captureRecovery.injectCameraDeliveryDegradation",
            "test.captureRecovery.injectScreenDeliveryDegradation",
            "test.captureRecovery.cameraCadenceEvidence",
            "test.captureRecovery.screenCadenceEvidence",
            "test.youtubeQuota.forceExpiry",
            "test.youtubeQuota.seedAccount",
            "test.youtubeQuota.setBudget",
            "test.cameraBackground.segmentationStall",
        ] {
            assert_eq!(
                authorize_backend_method(BackendRole::Admin, method, false),
                Err(MethodAdmissionError::SmokeDisabled),
                "{method} must require the explicit smoke switch"
            );
            let admitted = authorize_backend_method(BackendRole::Admin, method, true);
            if cfg!(debug_assertions) {
                assert_eq!(admitted, Ok(()), "debug smoke should admit {method}");
            } else {
                assert_eq!(
                    admitted,
                    Err(MethodAdmissionError::SmokeDisabled),
                    "release builds must never admit {method}"
                );
            }
        }
    }

    #[test]
    fn cloud_overlay_smoke_methods_require_debug_and_the_command_server() {
        for method in ["cloud.overlay.set", "cloud.overlay.clear"] {
            for role in [BackendRole::Admin, BackendRole::Renderer] {
                assert_eq!(
                    authorize_backend_method(role, method, false),
                    Err(MethodAdmissionError::SmokeDisabled)
                );
                assert_eq!(
                    authorize_backend_method(role, method, true),
                    if cfg!(debug_assertions) {
                        Ok(())
                    } else {
                        Err(MethodAdmissionError::SmokeDisabled)
                    }
                );
            }
            for role in [BackendRole::Remote, BackendRole::Agent] {
                assert_eq!(
                    authorize_backend_method(role, method, true),
                    Err(MethodAdmissionError::AdminOnly)
                );
            }
        }
    }

    #[test]
    fn renderer_ffmpeg_override_is_removed_recursively() {
        let mut params = serde_json::json!({
            "ffmpegPath": "/tmp/arbitrary-sentinel",
            "output": { "ffmpegPath": "C:\\\\sentinel.exe" },
            "untouched": true
        });
        scrub_untrusted_ffmpeg_paths(&mut params, BackendRole::Renderer, true);
        assert_eq!(
            params,
            serde_json::json!({ "output": {}, "untouched": true })
        );
    }

    #[test]
    fn release_policy_never_allows_arbitrary_ffmpeg_override() {
        if !cfg!(debug_assertions) {
            assert!(!ffmpeg_override_allowed(BackendRole::Admin, true));
        }
        assert!(!ffmpeg_override_allowed(BackendRole::Renderer, true));
    }

    #[test]
    fn arbitrary_executable_sentinel_never_becomes_renderer_process_authority() {
        let sentinel = if cfg!(windows) {
            r"C:\temp\videorc-arbitrary-sentinel.exe"
        } else {
            "/tmp/videorc-arbitrary-sentinel"
        };
        let resolved = resolve_trusted_ffmpeg_path(Some(sentinel), BackendRole::Renderer, true);
        assert_ne!(resolved, sentinel);
        assert_eq!(resolved, crate::ffmpeg::default_ffmpeg_path());
    }

    #[test]
    fn serialized_renderer_connection_never_contains_admin_secret() {
        let public = crate::protocol::BackendConnection {
            host: "127.0.0.1".to_string(),
            port: 7777,
            token: "renderer-only".to_string(),
            pid: 42,
            parent_pid: None,
        };
        let serialized = serde_json::to_string(&public).unwrap();
        assert!(serialized.contains("renderer-only"));
        assert!(!serialized.contains("admin"));
        assert!(!serialized.contains("adminToken"));
    }
}

#[cfg(test)]
mod remote_role_tests {
    use super::*;

    #[test]
    fn remote_role_is_a_hard_allowlist() {
        for allowed in ["remote.describe", "remote.intent", "remote.chat.snapshot"] {
            assert!(authorize_backend_method(BackendRole::Remote, allowed, false).is_ok());
        }
        // The public repo assumption: hostile local software probes the port.
        for forbidden in [
            "session.start",
            "session.stop",
            "sessions.delete.resolve",
            "account.auth.begin_intent",
            "account.sign_out",
            "recordings.list",
            "health.ping",
            "preview.surface.status",
            "remote.control.enable",
            "remote.control.regenerate",
            "remote.lan.enable",
            "remote.lan.status",
            "remote.lan.pairing.begin",
            "remote.lan.devices.revoke",
            // Plan 267 P3: a phone can never change its own role.
            "remote.lan.devices.role",
            // Notes sharing and per-phone Notes grants stay desktop-only;
            // a phone can never enable Notes, grant itself access, or edit Notes.
            "remote.lan.notes.set",
            "remote.lan.devices.notes",
            "remote.lan.notes.publish",
            "liveChat.snapshot",
            "liveChat.send",
            "liveChat.moderation.request",
            "liveChat.moderation.confirm",
            "liveChat.moderation.cancel",
            "liveChat.moderationOperations.list",
            "comments.highlight.set",
            "remote.surface.publish",
            "remote.intent.ack",
            "resource.capability.mint",
            "test.anything",
        ] {
            assert!(
                authorize_backend_method(BackendRole::Remote, forbidden, false).is_err(),
                "remote role must not reach {forbidden}"
            );
        }
    }

    /// Plan 210 S7: Hide screen is the Studio window's and main's. The remote
    /// (Stream Deck, phone) and agent roles never reach it; agents get a
    /// hide-only tool through the renderer in S8.
    #[test]
    fn hide_screen_methods_admit_renderer_and_admin_only() {
        for method in [
            "screen.hide",
            "screen.show",
            "screen.privacy.get",
            "screen.protectedWindows.set",
        ] {
            assert!(authorize_backend_method(BackendRole::Renderer, method, false).is_ok());
            assert!(authorize_backend_method(BackendRole::Admin, method, false).is_ok());
            assert!(
                authorize_backend_method(BackendRole::Remote, method, false).is_err(),
                "remote role must not reach {method}"
            );
            assert!(
                authorize_backend_method(BackendRole::Agent, method, true).is_err(),
                "agent role must not reach {method}"
            );
        }
    }

    /// Plan 214 A4: the switch and the status are the Studio's and main's;
    /// the platform report is main's alone. Remote and agent roles never
    /// reach any of them.
    #[test]
    fn virtual_camera_methods_admit_renderer_and_admin_the_report_admin_only() {
        for method in ["virtualCamera.status", "virtualCamera.set"] {
            assert!(authorize_backend_method(BackendRole::Renderer, method, false).is_ok());
            assert!(authorize_backend_method(BackendRole::Admin, method, false).is_ok());
            assert!(authorize_backend_method(BackendRole::Remote, method, false).is_err());
            assert!(authorize_backend_method(BackendRole::Agent, method, true).is_err());
        }
        let report = "virtualCamera.platform.report";
        assert!(authorize_backend_method(BackendRole::Admin, report, false).is_ok());
        assert!(authorize_backend_method(BackendRole::Renderer, report, false).is_err());
        assert!(authorize_backend_method(BackendRole::Remote, report, false).is_err());
        assert!(authorize_backend_method(BackendRole::Agent, report, true).is_err());
    }

    /// Plan 209 D19: the remote allowlist is byte-identical to `dc1309cb`.
    /// The Agent role is a new door, never a wider old one.
    #[test]
    fn remote_allowlist_is_pinned_to_dc1309cb() {
        let source = include_str!("backend_authority.rs");
        assert!(
            source.contains(
                "fn remote_allowed_method(method: &str) -> bool {\n    matches!(\n        method,\n        \"remote.describe\" | \"remote.intent\" | \"remote.chat.snapshot\"\n    )\n}"
            ),
            "the remote allowlist changed; plan 209 forbids widening it"
        );
        for allowed in ["remote.describe", "remote.intent", "remote.chat.snapshot"] {
            assert!(remote_allowed_method(allowed));
        }
    }

    /// Plan 278 F3b: no remote, phone or agent starts a download or reads
    /// which models are here.
    #[test]
    fn the_model_store_is_on_no_allowlist() {
        for method in ["models.status", "models.ensure", "models.remove"] {
            assert!(!remote_allowed_method(method), "{method}");
        }
        assert!(!crate::remote_lan::LAN_EVENTS.contains(&crate::model_store::MODELS_CHANGED_EVENT));
        let catalog = include_str!("../../../protocol-fixtures/agent-tools.json");
        assert!(!catalog.contains("models."), "an agent tool names models.*");
    }

    #[test]
    fn agent_role_reaches_no_websocket_method() {
        for method in [
            "models.status",
            "models.ensure",
            "models.remove",
            "remote.describe",
            "remote.intent",
            "remote.chat.snapshot",
            "agents.status",
            "agents.create",
            "agent.intent.listen",
            "agent.intent.ack",
            "agent.surface.publish",
            "session.start",
            "sessions.list",
            "banners.show",
            "session.marker.create",
            "health.ping",
            "test.anything",
            "test.commandLanes.liveControl.block",
            "events.setIncluded",
        ] {
            assert!(
                authorize_backend_method(BackendRole::Agent, method, true).is_err(),
                "agent role must not reach {method}"
            );
        }
    }

    #[test]
    fn agent_intent_ack_and_surface_publish_are_renderer_only() {
        for method in [
            "agent.intent.listen",
            "agent.intent.ack",
            "agent.surface.publish",
        ] {
            assert_eq!(
                authorize_backend_method(BackendRole::Renderer, method, false),
                Ok(())
            );
            assert_eq!(
                authorize_backend_method(BackendRole::Admin, method, false),
                Err(MethodAdmissionError::RendererOnly)
            );
            assert_eq!(
                authorize_backend_method(BackendRole::Remote, method, false),
                Err(MethodAdmissionError::AdminOnly)
            );
            assert_eq!(
                authorize_backend_method(BackendRole::Agent, method, false),
                Err(MethodAdmissionError::AdminOnly)
            );
        }
        assert_eq!(
            MethodAdmissionError::RendererOnly.code(),
            "forbidden-method"
        );
        // The admin RPCs for the Agents section stay renderer-and-admin.
        for method in [
            "agents.status",
            "agents.enable",
            "agents.create",
            "agents.stop",
        ] {
            assert_eq!(
                authorize_backend_method(BackendRole::Admin, method, false),
                Ok(())
            );
            assert_eq!(
                authorize_backend_method(BackendRole::Renderer, method, false),
                Ok(())
            );
        }
    }

    #[test]
    fn remote_token_authentication_is_optional_and_exact() {
        assert!(authenticate_remote_token("tok", Some("tok")));
        assert!(!authenticate_remote_token("tok", Some("other")));
        assert!(!authenticate_remote_token("tok", Some("")));
        assert!(!authenticate_remote_token("tok", None));
        // The renderer/admin tokens never authenticate as remote implicitly.
        assert_eq!(
            authenticate_backend_token("remote-tok", "renderer", "admin"),
            None
        );
    }
}
