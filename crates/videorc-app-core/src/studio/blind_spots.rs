//! Blind spots' requests (plan 283): whether the backend should say where the
//! camera covers the screen, and the word that the outline is dark. The rules are in [`crate::blind_spots`].

use serde_json::json;

use super::{Studio, StudioBackend};
use crate::blind_spots::{BlindSpotsStatus, CLEARED_METHOD, SET_METHOD, parse_status};
use crate::client::RpcError;

impl<B: StudioBackend> Studio<B> {
    pub async fn set_blind_spots(&self, enabled: bool) -> Result<BlindSpotsStatus, RpcError> {
        let answer = self
            .backend()
            .scene_request(SET_METHOD, json!({ "enabled": enabled }))
            .await?;
        parse_status(&answer).ok_or_else(|| {
            RpcError::new(
                SET_METHOD,
                "invalid-response",
                "Blind spots answered no status.",
            )
        })
    }

    /// Answers [`BlindSpotsStatus::hold`].
    pub async fn blind_spots_cleared(&self, hold: u32) -> Result<(), RpcError> {
        self.backend()
            .scene_request(CLEARED_METHOD, json!({ "hold": hold }))
            .await
            .map(|_| ())
    }
}
