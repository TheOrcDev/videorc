//! Point's app side (plan 274 S1): the Point here key's request and the
//! words the key's shortcut row shows. The Studio control, its settings and
//! the status chip arrive in S2.
//!
//! The backend owns the state: every change goes out as `point.changed`
//! (its own too: a mark coming and going, Hide screen), so the app shows what
//! the backend holds, never what it asked for.

use serde_json::Value;
pub use videorc_protocol::{PointLook, PointStatus};

use super::{Studio, StudioBackend};
use crate::client::RpcError;

pub const MARK_METHOD: &str = "point.mark";
pub const GET_METHOD: &str = "point.get";
pub const SET_METHOD: &str = "point.set";
pub const CLEAR_METHOD: &str = "point.clear";
/// The backend's event for every change.
pub const CHANGED_EVENT: &str = "point.changed";

/// The feature's name, as the UI and the glossary write it (plan 274 D1).
pub const NAME: &str = "Point";
/// The key's name in Settings → Shortcuts.
pub const KEY_LABEL: &str = "Point here";
/// The status bar chip while a mark is up (S2).
pub const CHIP_LABEL: &str = "Pointing";

fn parse_status(value: &Value) -> Option<PointStatus> {
    serde_json::from_value(value.clone()).ok()
}

impl<B: StudioBackend> Studio<B> {
    /// The Point here key: a mark at the pointer now. Free (D5): it needs
    /// no Premium. The backend refuses, with the reason, while a mark can't
    /// show (Hide screen, a takeover, no screen in the scene).
    pub async fn point_here(&self) -> Result<PointStatus, RpcError> {
        let answer = self
            .backend()
            .scene_request(MARK_METHOD, Value::Null)
            .await?;
        parse_status(&answer).ok_or_else(|| {
            RpcError::new(MARK_METHOD, "invalid-response", "Point answered no status.")
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_d1_words() {
        assert_eq!(NAME, "Point");
        assert_eq!(KEY_LABEL, "Point here");
        assert_eq!(CHIP_LABEL, "Pointing");
    }

    #[test]
    fn a_status_reads_as_the_backend_writes_it() {
        let status = parse_status(&serde_json::json!({
            "enabled": false,
            "look": "circle",
            "holdMs": 3000,
            "reduceMotion": false,
            "available": true,
            "marking": true,
            "hearing": { "on": false }
        }))
        .expect("status");
        assert!(status.marking && status.available);
        assert_eq!(status.look, PointLook::Circle);
        assert!(parse_status(&serde_json::json!({ "on": true })).is_none());
    }
}
