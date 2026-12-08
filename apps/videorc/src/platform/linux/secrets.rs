//! Tokens in the Secret Service (plan 260 S2.6c): the core's `SecretBackend`
//! (`desktop::linux::secret_store`, which probes, bounds and refuses) over
//! `org.freedesktop.secrets` (GNOME Keyring, KWallet 6, KeePassXC).
//!
//! The items carry keyring-rs's attributes (`service`, `username`, `target`)
//! so the `keyring` crate plan 260 names for macOS and Windows reads the same
//! items if Linux moves onto it. The transfer is the spec's `plain` session:
//! the bytes cross the session bus only, as with libsecret's default.
//!
//! The startup and Health probes never open a prompt. A store or read of a
//! real secret can finish the keyring's unlock prompt.

use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use ashpd::zbus;
use ashpd::zvariant::{OwnedObjectPath, OwnedValue, Value};
use futures_util::StreamExt;
use videorc_app_core::desktop::linux::secret_store::{
    PROBE_ACCOUNT, SECRET_SERVICE_NAME, SecretBackend, SecretError,
};

use super::bus::{Bus, CALL_DEADLINE};

const SERVICE: &str = "org.freedesktop.secrets";
const SERVICE_PATH: &str = "/org/freedesktop/secrets";
const SERVICE_INTERFACE: &str = "org.freedesktop.Secret.Service";
const COLLECTION_INTERFACE: &str = "org.freedesktop.Secret.Collection";
const ITEM_INTERFACE: &str = "org.freedesktop.Secret.Item";
const SESSION_INTERFACE: &str = "org.freedesktop.Secret.Session";
const PROMPT_INTERFACE: &str = "org.freedesktop.Secret.Prompt";
/// The Secret Service uses "/" for an absent object.
const NO_OBJECT: &str = "/";
/// Give the user time to enter a wallet password.
const PROMPT_DEADLINE: Duration = Duration::from_secs(60);

/// keyring-rs's `target` when none is given.
const TARGET: &str = "default";

/// How the service's refusals read to the core.
fn secret_error(error: impl std::fmt::Display) -> SecretError {
    let text = error.to_string();
    let no_access = [
        "IsLocked",
        "NoSession",
        "ServiceUnknown",
        "UnknownObject",
        "NoSuchObject",
        "no session bus",
        "didn't answer",
        "locked",
    ]
    .iter()
    .any(|marker| text.contains(marker));
    if no_access {
        SecretError::NoStorageAccess(text)
    } else {
        SecretError::Platform(text)
    }
}

fn locked() -> SecretError {
    SecretError::NoStorageAccess("the keyring is locked".to_string())
}

/// The item's label in the keyring's own list.
fn label(account: &str) -> String {
    format!("{SECRET_SERVICE_NAME} ({account})")
}

pub struct SecretService {
    bus: Arc<Bus>,
}

impl SecretService {
    pub fn new(bus: Arc<Bus>) -> Self {
        Self { bus }
    }

    fn run<T, F, Fut>(&self, prompts: u32, work: F) -> Result<T, SecretError>
    where
        T: Send + 'static,
        F: FnOnce(zbus::Connection) -> Fut + Send + 'static,
        Fut: Future<Output = Result<T, SecretError>> + Send + 'static,
    {
        let connection = self.bus.connection();
        let deadline = CALL_DEADLINE + (PROMPT_DEADLINE + CALL_DEADLINE) * prompts;
        self.bus
            .call(deadline + Duration::from_secs(1), async move {
                tokio::time::timeout(deadline, async move {
                    let connection = connection.await?;
                    Ok(work(connection).await)
                })
                .await
                .map_err(|_| "the Secret Service didn't answer in time".to_string())?
            })
            .map_err(secret_error)?
    }
}

async fn default_collection(
    connection: &zbus::Connection,
) -> Result<Option<OwnedObjectPath>, SecretError> {
    let service = zbus::Proxy::new(connection, SERVICE, SERVICE_PATH, SERVICE_INTERFACE)
        .await
        .map_err(secret_error)?;
    let alias: OwnedObjectPath = service
        .call("ReadAlias", &("default",))
        .await
        .map_err(secret_error)?;
    if alias.as_str() != NO_OBJECT {
        return Ok(Some(alias));
    }
    let collections: Vec<OwnedObjectPath> = service
        .get_property("Collections")
        .await
        .map_err(secret_error)?;
    Ok(collections.into_iter().next())
}

fn no_collection() -> SecretError {
    SecretError::NoStorageAccess("the keyring has no collection".to_string())
}

async fn collection_proxy<'path>(
    connection: &zbus::Connection,
    path: &'path OwnedObjectPath,
) -> Result<zbus::Proxy<'path>, SecretError> {
    zbus::Proxy::new(connection, SERVICE, path.as_str(), COLLECTION_INTERFACE)
        .await
        .map_err(secret_error)
}

async fn collection_locked(collection: &zbus::Proxy<'_>) -> Result<bool, SecretError> {
    collection
        .get_property("Locked")
        .await
        .map_err(secret_error)
}

async fn dismiss_prompt(connection: &zbus::Connection, path: &OwnedObjectPath) {
    let _ = tokio::time::timeout(
        CALL_DEADLINE,
        connection.call_method(
            Some(SERVICE),
            path.as_str(),
            Some(PROMPT_INTERFACE),
            "Dismiss",
            &(),
        ),
    )
    .await;
}

async fn complete_prompt(
    connection: &zbus::Connection,
    path: &OwnedObjectPath,
) -> Result<OwnedValue, SecretError> {
    let prompt = zbus::Proxy::new(connection, SERVICE, path.as_str(), PROMPT_INTERFACE)
        .await
        .map_err(secret_error)?;
    let completed = tokio::time::timeout(PROMPT_DEADLINE, async {
        // A prompt can complete before the method reply reaches us.
        let mut signals = prompt
            .receive_signal("Completed")
            .await
            .map_err(secret_error)?;
        let _: () = prompt.call("Prompt", &("",)).await.map_err(secret_error)?;
        let signal = signals.next().await.ok_or_else(|| {
            SecretError::NoStorageAccess("the keyring closed its prompt".to_string())
        })?;
        let (dismissed, result): (bool, OwnedValue) =
            signal.body().deserialize().map_err(secret_error)?;
        if dismissed {
            return Err(SecretError::NoStorageAccess(
                "the keyring prompt was dismissed".to_string(),
            ));
        }
        Ok(result)
    })
    .await;
    match completed {
        Ok(result) => result,
        Err(_) => {
            dismiss_prompt(connection, path).await;
            Err(SecretError::NoStorageAccess(
                "the keyring prompt timed out".to_string(),
            ))
        }
    }
}

async fn unlock(
    connection: &zbus::Connection,
    paths: &[OwnedObjectPath],
) -> Result<(), SecretError> {
    let reply = connection
        .call_method(
            Some(SERVICE),
            SERVICE_PATH,
            Some(SERVICE_INTERFACE),
            "Unlock",
            &(paths,),
        )
        .await
        .map_err(secret_error)?;
    let (unlocked, prompt): (Vec<OwnedObjectPath>, OwnedObjectPath) =
        reply.body().deserialize().map_err(secret_error)?;
    if prompt.as_str() != NO_OBJECT {
        // Unlock reports immediate grants in the reply and deferred grants
        // in Completed. A completed prompt can still grant no access.
        let result = complete_prompt(connection, &prompt).await?;
        let granted = Vec::<OwnedObjectPath>::try_from(result).map_err(secret_error)?;
        if !granted.is_empty() {
            return Ok(());
        }
    }
    if unlocked.is_empty() {
        return Err(locked());
    }
    Ok(())
}

struct SessionGuard {
    path: OwnedObjectPath,
    runtime: tokio::runtime::Handle,
    cleanup: Option<Pin<Box<dyn Future<Output = ()> + Send>>>,
}

impl SessionGuard {
    fn new(path: OwnedObjectPath, cleanup: impl Future<Output = ()> + Send + 'static) -> Self {
        Self {
            path,
            runtime: tokio::runtime::Handle::current(),
            cleanup: Some(Box::pin(cleanup)),
        }
    }

    fn spawn_close(&mut self) -> Option<tokio::task::JoinHandle<()>> {
        let cleanup = self.cleanup.take()?;
        Some(self.runtime.spawn(async move {
            let _ = tokio::time::timeout(CALL_DEADLINE, cleanup).await;
        }))
    }

    async fn close(mut self) {
        // The task keeps running if the caller's deadline expires during Close.
        if let Some(task) = self.spawn_close() {
            let _ = task.await;
        }
    }
}

impl Drop for SessionGuard {
    fn drop(&mut self) {
        drop(self.spawn_close());
    }
}

async fn open_session(connection: &zbus::Connection) -> Result<SessionGuard, SecretError> {
    let reply = connection
        .call_method(
            Some(SERVICE),
            SERVICE_PATH,
            Some(SERVICE_INTERFACE),
            "OpenSession",
            &("plain", Value::from("")),
        )
        .await
        .map_err(secret_error)?;
    let (_, session): (OwnedValue, OwnedObjectPath) =
        reply.body().deserialize().map_err(secret_error)?;
    let connection = connection.clone();
    let path = session.clone();
    Ok(SessionGuard::new(session, async move {
        close_session(&connection, &path).await;
    }))
}

async fn close_session(connection: &zbus::Connection, session: &OwnedObjectPath) {
    let _ = connection
        .call_method(
            Some(SERVICE),
            session.as_str(),
            Some(SESSION_INTERFACE),
            "Close",
            &(),
        )
        .await;
}

/// The items for `account`: the unlocked ones and the locked ones.
async fn search(
    connection: &zbus::Connection,
    account: &str,
) -> Result<(Vec<OwnedObjectPath>, Vec<OwnedObjectPath>), SecretError> {
    let attributes: HashMap<&str, &str> = [
        ("service", SECRET_SERVICE_NAME),
        ("username", account),
        ("target", TARGET),
    ]
    .into_iter()
    .collect();
    if account == PROBE_ACCOUNT {
        // KeePassXC can open its own unlock dialog from Service.SearchItems.
        // The probe only needs the collection where it writes its test item.
        let path = default_collection(connection)
            .await?
            .ok_or_else(no_collection)?;
        let collection = collection_proxy(connection, &path).await?;
        if collection_locked(&collection).await? {
            return Err(locked());
        }
        let items = collection
            .call("SearchItems", &(attributes,))
            .await
            .map_err(secret_error)?;
        return Ok((items, Vec::new()));
    }
    let reply = connection
        .call_method(
            Some(SERVICE),
            SERVICE_PATH,
            Some(SERVICE_INTERFACE),
            "SearchItems",
            &(attributes,),
        )
        .await
        .map_err(secret_error)?;
    reply.body().deserialize().map_err(secret_error)
}

async fn store(
    connection: zbus::Connection,
    account: String,
    secret: Vec<u8>,
) -> Result<(), SecretError> {
    let interactive = account != PROBE_ACCOUNT;
    let collection = default_collection(&connection)
        .await?
        .ok_or_else(no_collection)?;
    let proxy = collection_proxy(&connection, &collection).await?;
    if collection_locked(&proxy).await? {
        if !interactive {
            return Err(locked());
        }
        unlock(&connection, std::slice::from_ref(&collection)).await?;
    }

    let session = open_session(&connection).await?;
    // CreateItem can defer the write to a prompt that still needs the session.
    let result = create_item(&proxy, &session.path, &account, secret, interactive).await;
    session.close().await;
    result
}

async fn create_item(
    collection: &zbus::Proxy<'_>,
    session: &OwnedObjectPath,
    account: &str,
    secret: Vec<u8>,
    interactive: bool,
) -> Result<(), SecretError> {
    let attributes: HashMap<&str, &str> = [
        ("service", SECRET_SERVICE_NAME),
        ("username", account),
        ("target", TARGET),
    ]
    .into_iter()
    .collect();
    let label = label(account);
    let mut properties: HashMap<&str, Value<'_>> = HashMap::new();
    properties.insert(
        "org.freedesktop.Secret.Item.Label",
        Value::from(label.as_str()),
    );
    properties.insert(
        "org.freedesktop.Secret.Item.Attributes",
        Value::from(attributes),
    );
    let (mut item, prompt): (OwnedObjectPath, OwnedObjectPath) = collection
        .call(
            "CreateItem",
            &(
                properties,
                (session.clone(), Vec::<u8>::new(), secret, "text/plain"),
                true,
            ),
        )
        .await
        .map_err(secret_error)?;
    if prompt.as_str() != NO_OBJECT {
        if !interactive {
            dismiss_prompt(collection.connection(), &prompt).await;
            return Err(locked());
        }
        let result = complete_prompt(collection.connection(), &prompt).await?;
        item = OwnedObjectPath::try_from(result).map_err(secret_error)?;
    }
    if item.as_str() == NO_OBJECT {
        return Err(locked());
    }
    Ok(())
}

async fn read(
    connection: zbus::Connection,
    account: String,
) -> Result<Option<Vec<u8>>, SecretError> {
    let (mut unlocked, mut locked_items) = search(&connection, &account).await?;
    // KeePassXC cannot list items from a locked database. Unlock the default
    // collection when the service has no matches, then search for the item.
    if account != PROBE_ACCOUNT
        && unlocked.is_empty()
        && locked_items.is_empty()
        && let Some(path) = default_collection(&connection).await?
        && collection_locked(&collection_proxy(&connection, &path).await?).await?
    {
        unlock(&connection, std::slice::from_ref(&path)).await?;
        (unlocked, locked_items) = search(&connection, &account).await?;
    }
    if unlocked.is_empty() && !locked_items.is_empty() {
        if account == PROBE_ACCOUNT {
            return Err(locked());
        }
        unlock(&connection, &locked_items).await?;
        // A service may unlock the whole collection in response to item paths.
        (unlocked, locked_items) = search(&connection, &account).await?;
    }
    let Some(item) = unlocked.first() else {
        return if locked_items.is_empty() {
            Ok(None)
        } else {
            Err(locked())
        };
    };
    let session = open_session(&connection).await?;
    let reply = connection
        .call_method(
            Some(SERVICE),
            item.as_str(),
            Some(ITEM_INTERFACE),
            "GetSecret",
            &(session.path.clone(),),
        )
        .await
        .map_err(secret_error);
    session.close().await;
    let (_, _, value, _): (OwnedObjectPath, Vec<u8>, Vec<u8>, String) =
        reply?.body().deserialize().map_err(secret_error)?;
    Ok(Some(value))
}

async fn remove(connection: zbus::Connection, account: String) -> Result<(), SecretError> {
    let (unlocked, locked_items) = search(&connection, &account).await?;
    if unlocked.is_empty() && !locked_items.is_empty() {
        return Err(locked());
    }
    for item in unlocked {
        let reply = connection
            .call_method(
                Some(SERVICE),
                item.as_str(),
                Some(ITEM_INTERFACE),
                "Delete",
                &(),
            )
            .await
            .map_err(secret_error)?;
        let prompt: OwnedObjectPath = reply.body().deserialize().map_err(secret_error)?;
        if prompt.as_str() != NO_OBJECT {
            dismiss_prompt(&connection, &prompt).await;
            return Err(locked());
        }
    }
    Ok(())
}

impl SecretBackend for SecretService {
    fn set(&mut self, account: &str, secret: &[u8]) -> Result<(), SecretError> {
        let prompts = if account == PROBE_ACCOUNT { 0 } else { 2 };
        let (account, secret) = (account.to_string(), secret.to_vec());
        self.run(prompts, move |connection| {
            store(connection, account, secret)
        })
    }

    fn get(&mut self, account: &str) -> Result<Option<Vec<u8>>, SecretError> {
        let prompts = if account == PROBE_ACCOUNT { 0 } else { 2 };
        let account = account.to_string();
        self.run(prompts, move |connection| read(connection, account))
    }

    fn delete(&mut self, account: &str) -> Result<(), SecretError> {
        let account = account.to_string();
        self.run(0, move |connection| remove(connection, account))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_timed_out_operation_closes_its_session() {
        let (closed, closed_rx) = tokio::sync::oneshot::channel();
        let path = OwnedObjectPath::try_from("/test/session").unwrap();
        let session = SessionGuard::new(path, async move {
            closed.send(()).unwrap();
        });
        let result = tokio::time::timeout(Duration::ZERO, async move {
            let _session = session;
            std::future::pending::<()>().await;
        })
        .await;

        assert!(result.is_err());
        tokio::time::timeout(CALL_DEADLINE, closed_rx)
            .await
            .unwrap()
            .unwrap();
    }

    #[test]
    fn a_locked_or_missing_keyring_is_no_access_and_the_rest_is_a_failure() {
        assert!(matches!(
            secret_error(
                "org.freedesktop.Secret.Error.IsLocked: Cannot create an item in a locked collection"
            ),
            SecretError::NoStorageAccess(_)
        ));
        assert!(matches!(
            secret_error("org.freedesktop.DBus.Error.ServiceUnknown: The name is not activatable"),
            SecretError::NoStorageAccess(_)
        ));
        assert!(matches!(
            secret_error("org.freedesktop.DBus.Error.InvalidArgs: bad attributes"),
            SecretError::Platform(_)
        ));
        assert_eq!(label("account-session"), "Videorc (account-session)");
    }
}
