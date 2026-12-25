//! "Mark as bot" (P969) for the Stream Manager's chat and the Studio's: the
//! person is found first, and one Videorc hasn't remembered yet only gets a
//! word on when it will.

use gpui::{App, SharedString, Window};
use serde_json::{Value, json};
use videorc_app_core::BackendClient;
use videorc_app_core::client::RpcError;
use videorc_app_core::notices::NoticeCommand;
use videorc_app_core::user_error::{Failure, UserErrorContext, toast_user_error};
use videorc_kit::toast::{ToastData, ToastKind};

use super::person_card::PersonCardTarget;

/// The toast while nobody was marked: not remembered yet, or it failed.
pub const TOAST_ID: &str = "community-bot";
const UNDO: &str = "Undo";

/// `cohost.community.person`, then `cohost.community.update`: the marked
/// person's id, or none for one Videorc hasn't remembered yet.
pub async fn mark(
    backend: &BackendClient,
    target: &PersonCardTarget,
) -> Result<Option<String>, RpcError> {
    let person = backend
        .request(
            "cohost.community.person",
            json!({
                "platform": target.platform,
                "authorId": target.author_id,
                "name": target.name,
            }),
        )
        .await?;
    let id = person
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_string();
    if id.is_empty() {
        return Ok(None);
    }
    set_status(backend, &id, "bot").await?;
    Ok(Some(id))
}

/// The toast's Undo.
pub async fn unmark(backend: &BackendClient, person_id: &str) {
    let _ = set_status(backend, person_id, "normal").await;
}

async fn set_status(
    backend: &BackendClient,
    person_id: &str,
    status: &str,
) -> Result<Value, RpcError> {
    backend
        .request(
            "cohost.community.update",
            json!({ "personId": person_id, "status": status }),
        )
        .await
}

/// One toast per marked person.
pub fn marked_toast_id(person_id: &str) -> SharedString {
    SharedString::from(format!("{TOAST_ID}:{person_id}"))
}

pub fn marked_toast(name: &str, undo: impl Fn(&mut Window, &mut App) + 'static) -> ToastData {
    ToastData::new(ToastKind::Success, format!("{name} is marked as a bot"))
        .description("Bots get no welcome and never count as regulars.")
        .action(UNDO, undo)
}

pub fn not_remembered_toast(name: &str) -> ToastData {
    ToastData::new(
        ToastKind::Warning,
        format!("Videorc starts remembering {name} from their next message."),
    )
}

pub fn failed(error: &RpcError) -> Option<NoticeCommand> {
    toast_user_error(
        Failure::Rpc(error),
        UserErrorContext {
            action: "mark",
            object: "this viewer as a bot",
        },
        TOAST_ID,
    )
}
