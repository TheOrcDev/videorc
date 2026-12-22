//! `screen.hide`, `screen.show` and `screen.privacy.get`: acted on the moment
//! they are read from the socket, never from a command lane.
//!
//! Hide screen is a privacy control, so it waits for nothing: not for a
//! Record, a stream or Clips that is starting or stopping, not for a takeover
//! or another command ahead of it, not for the disk. The socket's reader
//! closes or opens the gate itself ([`take_first`]) and only the rest (the
//! still into the capture stores, the answer, Focus zoom) runs after, in a
//! task of its own. The edges therefore happen in the order the presses were
//! read, and a Show can never overtake a Hide sent before it.

use crate::backend_authority::{BackendRole, authorize_backend_method};
use crate::protocol::{self, ClientCommand, ServerResponse};
use crate::screen_privacy::SCREEN_HIDE_UNAVAILABLE_LEGACY;
use crate::state::AppState;

/// The edge a command made, for what still has to follow it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Edge {
    /// How many hides that makes (`ScreenPrivacyView::span`).
    Hidden {
        hides: u64,
    },
    Shown,
}

/// A command whose effect on the gate has already happened.
#[derive(Debug)]
pub(crate) struct Applied {
    response: ServerResponse,
    edge: Option<Edge>,
}

/// Whether `method` is one of the three this module answers.
pub(crate) fn answers(method: &str) -> bool {
    matches!(method, "screen.hide" | "screen.show" | "screen.privacy.get")
}

/// The socket reader's door: acts on `text` now when it is one of the three
/// and `role` may send it. Anything else (`None`) goes on to the lanes, a
/// refused role included, which answer it as they always did.
pub(crate) fn take_first(state: &AppState, role: BackendRole, text: &str) -> Option<Applied> {
    // Every message a socket reads passes here: look before parsing.
    if !text.contains("\"screen.") {
        return None;
    }
    let command = serde_json::from_str::<ClientCommand>(text).ok()?;
    if !answers(&command.method)
        || authorize_backend_method(role, &command.method, state.smoke_rpc_enabled).is_err()
    {
        return None;
    }
    Some(apply(state, command))
}

/// Act on the command. Never awaits and takes only the gate's own locks.
pub(crate) fn apply(state: &AppState, command: ClientCommand) -> Applied {
    let answer = |response| Applied {
        response,
        edge: None,
    };
    let tell = |privacy: &protocol::ScreenPrivacy| {
        state.emit_event("screen.privacy.changed", privacy.clone());
    };
    match command.method.as_str() {
        "screen.hide" => {
            let params = match serde_json::from_value::<protocol::ScreenHideParams>(command.params)
            {
                Ok(params) => params,
                Err(error) => {
                    return answer(ServerResponse::error(
                        command.id,
                        "invalid-params",
                        error.to_string(),
                    ));
                }
            };
            match state.screen_privacy.hide_and_tell(
                params.reason,
                chrono::Utc::now().to_rfc3339(),
                tell,
            ) {
                Ok(privacy) => Applied {
                    // Generations count hides and shows: 1, 3, 5 are hides.
                    edge: Some(Edge::Hidden {
                        hides: privacy.generation.div_ceil(2),
                    }),
                    response: ServerResponse::ok(command.id, privacy),
                },
                // The legacy FFmpeg graph grabs the display itself and never
                // reads the gated stores: refuse, never succeed uncovered.
                Err(crate::screen_privacy::HideUnavailable) => answer(ServerResponse::error(
                    command.id,
                    "screen-hide-unavailable",
                    SCREEN_HIDE_UNAVAILABLE_LEGACY,
                )),
            }
        }
        method if !crate::rpc_params_are_empty(&command.params) => {
            let message = format!("{method} does not accept parameters");
            answer(ServerResponse::error(command.id, "invalid-params", message))
        }
        "screen.show" => {
            let privacy = state.screen_privacy.show_and_tell(tell);
            Applied {
                response: ServerResponse::ok(command.id, privacy),
                edge: Some(Edge::Shown),
            }
        }
        _ => {
            let mut privacy = state.screen_privacy.snapshot();
            if state.screen_privacy.display_is_read_directly() {
                privacy.unavailable = Some(SCREEN_HIDE_UNAVAILABLE_LEGACY.to_string());
            }
            answer(ServerResponse::ok(command.id, privacy))
        }
    }
}

impl Applied {
    /// The still into every capture's store (a hide), or the note that a held
    /// picture waits (a Show). Waits for nothing but the stores' own locks.
    pub(crate) async fn settle_stores(&self, state: &AppState) {
        let Some(edge) = self.edge else {
            return;
        };
        let state = state.clone();
        let settled = tokio::task::spawn_blocking(move || match edge {
            Edge::Hidden { .. } => crate::preview_screen::hold_screen_now(&state),
            Edge::Shown => crate::preview_screen::release_screen_now(&state),
        })
        .await;
        if let Err(error) = settled {
            tracing::error!("[hide-screen] the capture stores were not settled: {error}");
        }
    }

    /// Plan 269: a zoom ends with the hide, ticking or not, and can run again
    /// after a Show. A start can hold the compositor's lock, so this comes
    /// after the answer on a socket.
    pub(crate) async fn settle_zoom(edge: AppliedEdge, state: &AppState) {
        match edge.0 {
            Some(Edge::Hidden { hides }) => {
                crate::compositor::settle_focus_zoom_after_hide(state, hides).await;
            }
            Some(Edge::Shown) => crate::compositor::settle_focus_zoom(state).await,
            None => {}
        }
    }

    /// The answer, and the edge [`Self::settle_zoom`] still needs.
    pub(crate) fn into_answer(self) -> (ServerResponse, AppliedEdge) {
        (self.response, AppliedEdge(self.edge))
    }

    /// Everything that follows the edge, then the answer.
    pub(crate) async fn finish(self, state: &AppState) -> ServerResponse {
        self.settle_stores(state).await;
        let (response, edge) = self.into_answer();
        Self::settle_zoom(edge, state).await;
        response
    }
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct AppliedEdge(Option<Edge>);
