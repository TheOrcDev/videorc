//! Tokens in the Secret Service (plan 260 S2.6c): the core's `SecretBackend`
//! (`desktop::linux::secret_store`, which probes, bounds and refuses) over
//! `org.freedesktop.secrets` (GNOME Keyring, KWallet 6, KeePassXC).
//!
//! The items carry keyring-rs's attributes (`service`, `username`, `target`)
//! so the `keyring` crate plan 260 names for macOS and Windows reads the same
//! items if Linux moves onto it. Secrets cross the session bus encrypted with
//! the Secret Service's `dh-ietf1024-sha256-aes128-cbc-pkcs7` session
//! (plan 285 S2).
//!
//! The startup and Health probes never open a prompt. A store, read or delete
//! of a real secret can finish the keyring's unlock or delete prompt.

use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use aes::Aes128;
use ashpd::zbus;
use ashpd::zvariant::{OwnedObjectPath, OwnedValue, Value};
use cbc::cipher::block_padding::Pkcs7;
use cbc::cipher::{BlockDecryptMut, BlockEncryptMut, KeyIvInit};
use futures_util::StreamExt;
use hkdf::Hkdf;
use num_bigint::BigUint;
use sha2::Sha256;
use videorc_app_core::desktop::linux::secret_store::{
    PROBE_ACCOUNT, SECRET_SERVICE_NAME, SecretBackend, SecretError,
};
use zeroize::Zeroizing;

use super::bus::{Bus, CALL_DEADLINE};

const SERVICE: &str = "org.freedesktop.secrets";
const SERVICE_PATH: &str = "/org/freedesktop/secrets";
const SERVICE_INTERFACE: &str = "org.freedesktop.Secret.Service";
const COLLECTION_INTERFACE: &str = "org.freedesktop.Secret.Collection";
const ITEM_INTERFACE: &str = "org.freedesktop.Secret.Item";
const SESSION_INTERFACE: &str = "org.freedesktop.Secret.Session";
const PROMPT_INTERFACE: &str = "org.freedesktop.Secret.Prompt";
/// The Secret Service encrypted-transfer algorithm (RFC 2409 Group 2 + HKDF-SHA256 + AES-128-CBC).
const ENCRYPTED_ALGORITHM: &str = "dh-ietf1024-sha256-aes128-cbc-pkcs7";
/// RFC 2409 Section 6.2 Second Oakley Group 1024-bit MODP safe prime.
const DH_PRIME_BYTES: [u8; 128] = [
    0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xc9, 0x0f, 0xda, 0xa2, 0x21, 0x68, 0xc2, 0x34,
    0xc4, 0xc6, 0x62, 0x8b, 0x80, 0xdc, 0x1c, 0xd1, 0x29, 0x02, 0x4e, 0x08, 0x8a, 0x67, 0xcc, 0x74,
    0x02, 0x0b, 0xbe, 0xa6, 0x3b, 0x13, 0x9b, 0x22, 0x51, 0x4a, 0x08, 0x79, 0x8e, 0x34, 0x04, 0xdd,
    0xef, 0x95, 0x19, 0xb3, 0xcd, 0x3a, 0x43, 0x1b, 0x30, 0x2b, 0x0a, 0x6d, 0xf2, 0x5f, 0x14, 0x37,
    0x4f, 0xe1, 0x35, 0x6d, 0x6d, 0x51, 0xc2, 0x45, 0xe4, 0x85, 0xb5, 0x76, 0x62, 0x5e, 0x7e, 0xc6,
    0xf4, 0x4c, 0x42, 0xe9, 0xa6, 0x37, 0xed, 0x6b, 0x0b, 0xff, 0x5c, 0xb6, 0xf4, 0x06, 0xb7, 0xed,
    0xee, 0x38, 0x6b, 0xfb, 0x5a, 0x89, 0x9f, 0xa5, 0xae, 0x9f, 0x24, 0x11, 0x7c, 0x4b, 0x1f, 0xe6,
    0x49, 0x28, 0x66, 0x51, 0xec, 0xe6, 0x53, 0x81, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
];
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

/// A locked database beside an open one, where an entry may be.
fn one_unchecked() -> SecretError {
    SecretError::NoStorageAccess(
        "a locked keyring database could not be checked; unlock or close other databases and try again"
            .to_string(),
    )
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
    /// Never opens a password window, for a start, where nobody asked: it
    /// reads what is open and changes nothing.
    quiet: bool,
}

impl SecretService {
    pub fn new(bus: Arc<Bus>) -> Self {
        Self { bus, quiet: false }
    }

    /// A service whose reads refuse whatever they would have to ask for.
    pub fn quiet(bus: Arc<Bus>) -> Self {
        Self { bus, quiet: true }
    }

    fn opaque_locked_count(&self) -> u32 {
        self.run(0, |connection| async move {
            opaque_locked_collections(&connection)
                .await
                .map(|collections| collections.len().min(16) as u32)
        })
        .unwrap_or(0)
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

/// Thin seam over `org.freedesktop.secrets` so `store`, `read`, `remove` and
/// session negotiation can be exercised against a fake keyring in unit tests
/// without a live session D-Bus daemon.
trait SecretBus: Clone + Send + Sync + 'static {
    fn read_default_collection(
        &self,
    ) -> impl Future<Output = Result<Option<OwnedObjectPath>, SecretError>> + Send;
    fn list_collections(
        &self,
    ) -> impl Future<Output = Result<Vec<OwnedObjectPath>, SecretError>> + Send;
    fn collection_locked(
        &self,
        path: &OwnedObjectPath,
    ) -> impl Future<Output = Result<bool, SecretError>> + Send;
    fn collection_items(
        &self,
        path: &OwnedObjectPath,
    ) -> impl Future<Output = Result<Vec<OwnedObjectPath>, SecretError>> + Send;
    fn unlock_paths(
        &self,
        paths: &[OwnedObjectPath],
    ) -> impl Future<Output = Result<(Vec<OwnedObjectPath>, OwnedObjectPath), SecretError>> + Send;
    fn complete_prompt(
        &self,
        path: &OwnedObjectPath,
    ) -> impl Future<Output = Result<OwnedValue, SecretError>> + Send;
    fn dismiss_prompt(&self, path: &OwnedObjectPath) -> impl Future<Output = ()> + Send;
    fn open_session(
        &self,
        algorithm: &str,
        input: OwnedValue,
    ) -> impl Future<Output = Result<(OwnedValue, OwnedObjectPath), SecretError>> + Send;
    fn close_session(&self, session: &OwnedObjectPath) -> impl Future<Output = ()> + Send;
    fn search_collection_items(
        &self,
        collection: &OwnedObjectPath,
        attributes: HashMap<String, String>,
    ) -> impl Future<Output = Result<Vec<OwnedObjectPath>, SecretError>> + Send;
    fn search_service_items(
        &self,
        attributes: HashMap<String, String>,
    ) -> impl Future<Output = Result<(Vec<OwnedObjectPath>, Vec<OwnedObjectPath>), SecretError>> + Send;
    fn create_item(
        &self,
        collection: &OwnedObjectPath,
        label: String,
        attributes: HashMap<String, String>,
        session: OwnedObjectPath,
        parameters: Vec<u8>,
        value: Vec<u8>,
    ) -> impl Future<Output = Result<(OwnedObjectPath, OwnedObjectPath), SecretError>> + Send;
    fn get_secret(
        &self,
        item: &OwnedObjectPath,
        session: &OwnedObjectPath,
    ) -> impl Future<Output = Result<(OwnedObjectPath, Vec<u8>, Vec<u8>, String), SecretError>> + Send;
    fn delete_item(
        &self,
        item: &OwnedObjectPath,
    ) -> impl Future<Output = Result<OwnedObjectPath, SecretError>> + Send;
}

impl SecretBus for zbus::Connection {
    async fn read_default_collection(&self) -> Result<Option<OwnedObjectPath>, SecretError> {
        let service = zbus::Proxy::new(self, SERVICE, SERVICE_PATH, SERVICE_INTERFACE)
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

    async fn list_collections(&self) -> Result<Vec<OwnedObjectPath>, SecretError> {
        let service = zbus::Proxy::new(self, SERVICE, SERVICE_PATH, SERVICE_INTERFACE)
            .await
            .map_err(secret_error)?;
        service
            .get_property("Collections")
            .await
            .map_err(secret_error)
    }

    async fn collection_locked(&self, path: &OwnedObjectPath) -> Result<bool, SecretError> {
        let collection = zbus::Proxy::new(self, SERVICE, path.as_str(), COLLECTION_INTERFACE)
            .await
            .map_err(secret_error)?;
        collection
            .get_property("Locked")
            .await
            .map_err(secret_error)
    }

    async fn collection_items(
        &self,
        path: &OwnedObjectPath,
    ) -> Result<Vec<OwnedObjectPath>, SecretError> {
        let collection = zbus::Proxy::new(self, SERVICE, path.as_str(), COLLECTION_INTERFACE)
            .await
            .map_err(secret_error)?;
        collection.get_property("Items").await.map_err(secret_error)
    }

    async fn unlock_paths(
        &self,
        paths: &[OwnedObjectPath],
    ) -> Result<(Vec<OwnedObjectPath>, OwnedObjectPath), SecretError> {
        let reply = self
            .call_method(
                Some(SERVICE),
                SERVICE_PATH,
                Some(SERVICE_INTERFACE),
                "Unlock",
                &(paths,),
            )
            .await
            .map_err(secret_error)?;
        reply.body().deserialize().map_err(secret_error)
    }

    async fn complete_prompt(&self, path: &OwnedObjectPath) -> Result<OwnedValue, SecretError> {
        let prompt = zbus::Proxy::new(self, SERVICE, path.as_str(), PROMPT_INTERFACE)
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
                self.dismiss_prompt(path).await;
                Err(SecretError::NoStorageAccess(
                    "the keyring prompt timed out".to_string(),
                ))
            }
        }
    }

    async fn dismiss_prompt(&self, path: &OwnedObjectPath) {
        let _ = tokio::time::timeout(
            CALL_DEADLINE,
            self.call_method(
                Some(SERVICE),
                path.as_str(),
                Some(PROMPT_INTERFACE),
                "Dismiss",
                &(),
            ),
        )
        .await;
    }

    async fn open_session(
        &self,
        algorithm: &str,
        input: OwnedValue,
    ) -> Result<(OwnedValue, OwnedObjectPath), SecretError> {
        let reply = self
            .call_method(
                Some(SERVICE),
                SERVICE_PATH,
                Some(SERVICE_INTERFACE),
                "OpenSession",
                &(algorithm, input),
            )
            .await
            .map_err(secret_error)?;
        reply.body().deserialize().map_err(secret_error)
    }

    async fn close_session(&self, session: &OwnedObjectPath) {
        let _ = self
            .call_method(
                Some(SERVICE),
                session.as_str(),
                Some(SESSION_INTERFACE),
                "Close",
                &(),
            )
            .await;
    }

    async fn search_collection_items(
        &self,
        collection: &OwnedObjectPath,
        attributes: HashMap<String, String>,
    ) -> Result<Vec<OwnedObjectPath>, SecretError> {
        let proxy = zbus::Proxy::new(self, SERVICE, collection.as_str(), COLLECTION_INTERFACE)
            .await
            .map_err(secret_error)?;
        proxy
            .call("SearchItems", &(attributes,))
            .await
            .map_err(secret_error)
    }

    async fn search_service_items(
        &self,
        attributes: HashMap<String, String>,
    ) -> Result<(Vec<OwnedObjectPath>, Vec<OwnedObjectPath>), SecretError> {
        let reply = self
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

    async fn create_item(
        &self,
        collection: &OwnedObjectPath,
        label: String,
        attributes: HashMap<String, String>,
        session: OwnedObjectPath,
        parameters: Vec<u8>,
        value: Vec<u8>,
    ) -> Result<(OwnedObjectPath, OwnedObjectPath), SecretError> {
        let proxy = zbus::Proxy::new(self, SERVICE, collection.as_str(), COLLECTION_INTERFACE)
            .await
            .map_err(secret_error)?;
        let mut properties: HashMap<&str, Value<'_>> = HashMap::new();
        properties.insert(
            "org.freedesktop.Secret.Item.Label",
            Value::from(label.as_str()),
        );
        properties.insert(
            "org.freedesktop.Secret.Item.Attributes",
            Value::from(attributes),
        );
        proxy
            .call(
                "CreateItem",
                &(properties, (session, parameters, value, "text/plain"), true),
            )
            .await
            .map_err(secret_error)
    }

    async fn get_secret(
        &self,
        item: &OwnedObjectPath,
        session: &OwnedObjectPath,
    ) -> Result<(OwnedObjectPath, Vec<u8>, Vec<u8>, String), SecretError> {
        let reply = self
            .call_method(
                Some(SERVICE),
                item.as_str(),
                Some(ITEM_INTERFACE),
                "GetSecret",
                &(session.clone(),),
            )
            .await
            .map_err(secret_error)?;
        reply.body().deserialize().map_err(secret_error)
    }

    async fn delete_item(&self, item: &OwnedObjectPath) -> Result<OwnedObjectPath, SecretError> {
        let reply = self
            .call_method(
                Some(SERVICE),
                item.as_str(),
                Some(ITEM_INTERFACE),
                "Delete",
                &(),
            )
            .await
            .map_err(secret_error)?;
        reply.body().deserialize().map_err(secret_error)
    }
}

fn no_collection() -> SecretError {
    SecretError::NoStorageAccess(
        "the keyring has no collection; no database is shared with other apps".to_string(),
    )
}

fn item_attributes(account: &str) -> HashMap<String, String> {
    [
        ("service".to_string(), SECRET_SERVICE_NAME.to_string()),
        ("username".to_string(), account.to_string()),
        ("target".to_string(), TARGET.to_string()),
    ]
    .into_iter()
    .collect()
}

async fn unlock<B: SecretBus>(bus: &B, paths: &[OwnedObjectPath]) -> Result<(), SecretError> {
    let (unlocked, prompt) = bus.unlock_paths(paths).await?;
    if prompt.as_str() != NO_OBJECT {
        // Unlock reports immediate grants in the reply and deferred grants
        // in Completed. A completed prompt can still grant no access.
        let result = bus.complete_prompt(&prompt).await?;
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

struct DhKeypair {
    private_bytes: Zeroizing<[u8; 128]>,
    public_bytes: Vec<u8>,
}

impl DhKeypair {
    fn generate() -> Result<Self, SecretError> {
        let prime = BigUint::from_bytes_be(&DH_PRIME_BYTES);
        let generator = BigUint::from(2u8);
        let mut private_bytes = Zeroizing::new([0u8; 128]);
        getrandom::fill(private_bytes.as_mut()).map_err(|error| {
            SecretError::Platform(format!("no random bytes for keyring session: {error}"))
        })?;
        // Keep the exponent in [2, prime - 2].
        private_bytes[0] &= 0x7f;
        private_bytes[127] |= 0x02;
        let private = BigUint::from_bytes_be(private_bytes.as_ref());
        let public_bytes = generator.modpow(&private, &prime).to_bytes_be();
        Ok(Self {
            private_bytes,
            public_bytes,
        })
    }

    fn derive_aes128_key(
        &self,
        peer_public_bytes: &[u8],
    ) -> Result<Zeroizing<[u8; 16]>, SecretError> {
        if peer_public_bytes.is_empty() || peer_public_bytes.len() > DH_PRIME_BYTES.len() {
            return Err(SecretError::Platform(
                "the keyring returned an invalid DH public key".to_string(),
            ));
        }
        let prime = BigUint::from_bytes_be(&DH_PRIME_BYTES);
        let one = BigUint::from(1u8);
        let peer_pub = BigUint::from_bytes_be(peer_public_bytes);
        if peer_pub <= one || peer_pub >= &prime - &one {
            return Err(SecretError::Platform(
                "the keyring returned an out-of-range DH public key".to_string(),
            ));
        }
        let private = BigUint::from_bytes_be(self.private_bytes.as_ref());
        let shared = Zeroizing::new(peer_pub.modpow(&private, &prime).to_bytes_be());
        let mut padded = Zeroizing::new([0u8; 128]);
        let start = padded.len().saturating_sub(shared.len());
        padded[start..].copy_from_slice(&shared);
        let mut key = Zeroizing::new([0u8; 16]);
        Hkdf::<Sha256>::new(None, padded.as_ref())
            .expand(&[], key.as_mut())
            .map_err(|_| SecretError::Platform("HKDF expansion failed".to_string()))?;
        Ok(key)
    }
}

fn encrypt_secret(key: &[u8; 16], plaintext: &[u8]) -> Result<(Vec<u8>, Vec<u8>), SecretError> {
    let mut iv = [0u8; 16];
    getrandom::fill(&mut iv).map_err(|error| {
        SecretError::Platform(format!("no random IV for keyring secret: {error}"))
    })?;
    let encryptor = cbc::Encryptor::<Aes128>::new_from_slices(key, &iv)
        .map_err(|_| SecretError::Platform("bad AES-128-CBC parameters".to_string()))?;
    let ciphertext = encryptor.encrypt_padded_vec_mut::<Pkcs7>(plaintext);
    Ok((iv.to_vec(), ciphertext))
}

fn decrypt_secret(key: &[u8; 16], iv: &[u8], ciphertext: &[u8]) -> Result<Vec<u8>, SecretError> {
    if iv.len() != 16 || ciphertext.is_empty() || !ciphertext.len().is_multiple_of(16) {
        return Err(SecretError::Platform(
            "the keyring returned malformed encrypted secret bytes".to_string(),
        ));
    }
    let decryptor = cbc::Decryptor::<Aes128>::new_from_slices(key, iv)
        .map_err(|_| SecretError::Platform("bad AES-128-CBC parameters".to_string()))?;
    decryptor
        .decrypt_padded_vec_mut::<Pkcs7>(ciphertext)
        .map_err(|_| SecretError::Platform("could not decrypt the keyring secret".to_string()))
}

struct SessionGuard {
    path: OwnedObjectPath,
    key: Zeroizing<[u8; 16]>,
    runtime: tokio::runtime::Handle,
    cleanup: Option<Pin<Box<dyn Future<Output = ()> + Send>>>,
}

impl SessionGuard {
    fn new(
        path: OwnedObjectPath,
        key: Zeroizing<[u8; 16]>,
        cleanup: impl Future<Output = ()> + Send + 'static,
    ) -> Self {
        Self {
            path,
            key,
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

async fn open_session<B: SecretBus>(bus: &B) -> Result<SessionGuard, SecretError> {
    let keypair = DhKeypair::generate()?;
    let input =
        OwnedValue::try_from(Value::from(keypair.public_bytes.as_slice())).map_err(secret_error)?;
    let (output, session) = bus.open_session(ENCRYPTED_ALGORITHM, input).await?;
    let peer_public = Vec::<u8>::try_from(output).map_err(secret_error)?;
    let key = match keypair.derive_aes128_key(&peer_public) {
        Ok(key) => key,
        Err(error) => {
            bus.close_session(&session).await;
            return Err(error);
        }
    };
    let bus = bus.clone();
    let path = session.clone();
    Ok(SessionGuard::new(session, key, async move {
        bus.close_session(&path).await;
    }))
}

/// The items for `account`: the unlocked ones and the locked ones.
async fn search<B: SecretBus>(
    bus: &B,
    account: &str,
) -> Result<(Vec<OwnedObjectPath>, Vec<OwnedObjectPath>), SecretError> {
    let attributes = item_attributes(account);
    if account == PROBE_ACCOUNT {
        // KeePassXC can open its own unlock dialog from Service.SearchItems.
        // The probe only needs the collection where it writes its test item.
        let path = bus
            .read_default_collection()
            .await?
            .ok_or_else(no_collection)?;
        if bus.collection_locked(&path).await? {
            return Err(locked());
        }
        let items = bus.search_collection_items(&path, attributes).await?;
        return Ok((items, Vec::new()));
    }
    bus.search_service_items(attributes).await
}

async fn store<B: SecretBus>(bus: B, account: String, secret: Vec<u8>) -> Result<(), SecretError> {
    let secret = Zeroizing::new(secret);
    let interactive = account != PROBE_ACCOUNT;
    if interactive {
        // KeePassXC hides items in locked databases (`Collection.Items` is empty
        // while locked). Unlock each opaque locked database one at a time before
        // saving so Save never triggers KeePassXC's multi-path prompt hang and
        // never adds a second copy into the open tab while an older copy sits
        // hidden in a locked database.
        let opaque_locked = opaque_locked_collections(&bus).await?;
        if !opaque_locked.is_empty() {
            unlock_opaque_collections(&bus, &opaque_locked).await?;
        }
        if !opaque_locked_collections(&bus).await?.is_empty() {
            return Err(SecretError::NoStorageAccess(
                "a locked keyring database could not be checked before saving; unlock or close other databases and try again"
                    .to_string(),
            ));
        }
    }
    let default_collection = bus
        .read_default_collection()
        .await?
        .ok_or_else(no_collection)?;
    if bus.collection_locked(&default_collection).await? {
        if !interactive {
            return Err(locked());
        }
        unlock(&bus, std::slice::from_ref(&default_collection)).await?;
    }
    if bus.collection_locked(&default_collection).await? {
        return Err(locked());
    }

    let mut target_collection = default_collection.clone();
    let mut stale_items = Vec::new();
    if interactive {
        let (mut unlocked, mut locked_items) = search(&bus, &account).await?;
        if !locked_items.is_empty() {
            unlock(&bus, &locked_items).await?;
            (unlocked, locked_items) = search(&bus, &account).await?;
        }
        if !locked_items.is_empty() {
            return Err(locked());
        }
        if !unlocked.is_empty() {
            let attrs = item_attributes(&account);
            let mut existing_in_default = false;
            let mut other_collections = Vec::new();
            for coll in bus.list_collections().await? {
                if bus.collection_locked(&coll).await? {
                    continue;
                }
                let found = bus.search_collection_items(&coll, attrs.clone()).await?;
                if found.is_empty() {
                    continue;
                }
                if coll == default_collection {
                    existing_in_default = true;
                } else {
                    other_collections.push((coll, found));
                }
            }
            if !existing_in_default && other_collections.len() == 1 {
                target_collection = other_collections.remove(0).0;
            } else {
                for (_, items) in other_collections {
                    stale_items.extend(items);
                }
            }
        }
    }

    let session = open_session(&bus).await?;
    let (parameters, ciphertext) = match encrypt_secret(&session.key, &secret) {
        Ok(encrypted) => encrypted,
        Err(error) => {
            session.close().await;
            return Err(error);
        }
    };
    // CreateItem can defer the write to a prompt that still needs the session.
    let result = create_item(
        &bus,
        &target_collection,
        &session.path,
        &account,
        parameters,
        ciphertext,
        interactive,
    )
    .await;
    session.close().await;
    result?;

    for item in &stale_items {
        let prompt = bus.delete_item(item).await?;
        if prompt.as_str() != NO_OBJECT {
            let _ = bus.complete_prompt(&prompt).await?;
        }
    }
    if !stale_items.is_empty() {
        let (remaining_unlocked, remaining_locked) = search(&bus, &account).await?;
        if !remaining_locked.is_empty() {
            return Err(locked());
        }
        if remaining_unlocked
            .iter()
            .any(|path| stale_items.contains(path))
        {
            return Err(SecretError::Platform(
                "the keyring kept a duplicate copy of the secret after saving".to_string(),
            ));
        }
    }
    Ok(())
}

async fn create_item<B: SecretBus>(
    bus: &B,
    collection: &OwnedObjectPath,
    session: &OwnedObjectPath,
    account: &str,
    parameters: Vec<u8>,
    ciphertext: Vec<u8>,
    interactive: bool,
) -> Result<(), SecretError> {
    let (mut item, prompt) = bus
        .create_item(
            collection,
            label(account),
            item_attributes(account),
            session.clone(),
            parameters,
            ciphertext,
        )
        .await?;
    if prompt.as_str() != NO_OBJECT {
        if !interactive {
            bus.dismiss_prompt(&prompt).await;
            return Err(locked());
        }
        let result = bus.complete_prompt(&prompt).await?;
        item = OwnedObjectPath::try_from(result).map_err(secret_error)?;
    }
    if item.as_str() == NO_OBJECT {
        return Err(locked());
    }
    Ok(())
}

async fn all_collections_locked<B: SecretBus>(bus: &B) -> Result<bool, SecretError> {
    let collections = bus.list_collections().await?;
    if collections.is_empty() {
        return Ok(false);
    }
    for path in &collections {
        if !bus.collection_locked(path).await? {
            return Ok(false);
        }
    }
    Ok(true)
}

async fn read<B: SecretBus>(bus: B, account: String) -> Result<Option<Vec<u8>>, SecretError> {
    // KeePassXC opens its own unlock prompt inside `Service.SearchItems` when
    // no database is open (Service.cpp:278), returning an empty list on cancel.
    // Unlock an opaque locked default collection before the first search ONLY
    // when every collection is locked, so cancelling Check asks once while an
    // already-open database holding the key stays unprompted.
    if account != PROBE_ACCOUNT {
        let max_rounds = bus.list_collections().await?.len();
        for _ in 0..max_rounds {
            if !all_collections_locked(&bus).await? {
                break;
            }
            let target = match bus.read_default_collection().await? {
                Some(path) => path,
                None => match bus.list_collections().await?.into_iter().next() {
                    Some(path) => path,
                    None => break,
                },
            };
            if !bus.collection_locked(&target).await?
                || !bus.collection_items(&target).await?.is_empty()
            {
                break;
            }
            unlock_opaque_collections(&bus, std::slice::from_ref(&target)).await?;
        }
        if bus.list_collections().await?.is_empty() {
            return Err(no_collection());
        }
    }
    let (mut unlocked, mut locked_items) = search(&bus, &account).await?;
    // KeePassXC cannot list items from a locked database. Unlock the default
    // collection when the service has no matches, then search for the item.
    if account != PROBE_ACCOUNT
        && unlocked.is_empty()
        && locked_items.is_empty()
        && let Some(path) = bus.read_default_collection().await?
        && bus.collection_locked(&path).await?
    {
        unlock_opaque_collections(&bus, std::slice::from_ref(&path)).await?;
        (unlocked, locked_items) = search(&bus, &account).await?;
    }
    if unlocked.is_empty() && !locked_items.is_empty() {
        if account == PROBE_ACCOUNT {
            return Err(locked());
        }
        unlock(&bus, &locked_items).await?;
        // A service may unlock the whole collection in response to item paths.
        (unlocked, locked_items) = search(&bus, &account).await?;
    }
    let Some(item) = unlocked.first() else {
        return if locked_items.is_empty() {
            if account != PROBE_ACCOUNT && !opaque_locked_collections(&bus).await?.is_empty() {
                Err(one_unchecked())
            } else {
                Ok(None)
            }
        } else {
            Err(locked())
        };
    };
    let session = open_session(&bus).await?;
    let reply = bus.get_secret(item, &session.path).await;
    let decrypted = reply
        .and_then(|(_, parameters, value, _)| decrypt_secret(&session.key, &parameters, &value));
    session.close().await;
    Ok(Some(decrypted?))
}

/// [`read`] without ever asking the person: what an unlock would be needed
/// for is refused, never called nothing.
async fn read_quietly<B: SecretBus>(
    bus: B,
    account: String,
) -> Result<Option<Vec<u8>>, SecretError> {
    // Before any search: KeePassXC opens its own window for a search while no
    // database is open or shared.
    if bus.list_collections().await?.is_empty() {
        return Err(no_collection());
    }
    if all_collections_locked(&bus).await? {
        return Err(locked());
    }
    let (unlocked, locked_items) = search(&bus, &account).await?;
    let Some(item) = unlocked.first() else {
        return if locked_items.is_empty() && opaque_locked_collections(&bus).await?.is_empty() {
            Ok(None)
        } else {
            // Only this entry is unknown: what is open can still be read.
            Err(one_unchecked())
        };
    };
    let session = open_session(&bus).await?;
    let reply = bus.get_secret(item, &session.path).await;
    let decrypted = reply
        .and_then(|(_, parameters, value, _)| decrypt_secret(&session.key, &parameters, &value));
    session.close().await;
    Ok(Some(decrypted?))
}

/// Locked collections that cannot list their items while locked (such as a
/// locked KeePassXC database, where `Items` is empty until unlocked).
/// GNOME Keyring lists items inside locked collections, so an unrelated locked
/// collection containing other apps' entries is not included.
async fn opaque_locked_collections<B: SecretBus>(
    bus: &B,
) -> Result<Vec<OwnedObjectPath>, SecretError> {
    let mut opaque = Vec::new();
    for path in bus.list_collections().await? {
        if bus.collection_locked(&path).await? && bus.collection_items(&path).await?.is_empty() {
            opaque.push(path);
        }
    }
    Ok(opaque)
}

/// Unlocks each opaque locked collection one path per `Service.Unlock` call
/// (default collection first when present). Passing multiple collection paths
/// in a single `Unlock` call hangs KeePassXC 2.8 after the first database
/// unlocks.
///
/// When a locked KeePassXC database is not shared with Secret Service,
/// unlocking it removes it from `Service.Collections` and reports the prompt as
/// dismissed; if the collection disappeared or is now unlocked, move on instead
/// of failing with a false "prompt was dismissed".
async fn unlock_opaque_collections<B: SecretBus>(
    bus: &B,
    opaque_locked: &[OwnedObjectPath],
) -> Result<(), SecretError> {
    let default = bus.read_default_collection().await?;
    let mut ordered = Vec::with_capacity(opaque_locked.len());
    if let Some(default_path) = default
        && opaque_locked.contains(&default_path)
    {
        ordered.push(default_path);
    }
    for path in opaque_locked {
        if !ordered.contains(path) {
            ordered.push(path.clone());
        }
    }
    for path in &ordered {
        let collections = bus.list_collections().await?;
        if !collections.contains(path) {
            continue;
        }
        if !bus.collection_locked(path).await.unwrap_or(false) {
            continue;
        }
        if let Err(error) = unlock(bus, std::slice::from_ref(path)).await {
            let still_present = bus.list_collections().await?.contains(path);
            if still_present && bus.collection_locked(path).await.unwrap_or(true) {
                return Err(error);
            }
        }
    }
    Ok(())
}

async fn remove<B: SecretBus>(bus: B, account: String) -> Result<(), SecretError> {
    let interactive = account != PROBE_ACCOUNT;
    // KeePassXC hides all items in any locked database (`Collection.Items` is
    // empty while locked) and opens its own unlock prompt inside
    // `Service.SearchItems` when no database is open (Service.cpp:278).
    // Unlock every opaque locked collection before the first search so
    // cancelling Remove asks once instead of twice and no copy in a locked
    // database is skipped.
    if interactive {
        let opaque_locked = opaque_locked_collections(&bus).await?;
        if !opaque_locked.is_empty() {
            unlock_opaque_collections(&bus, &opaque_locked).await?;
        }
        if bus.list_collections().await?.is_empty() {
            return Err(no_collection());
        }
    }
    let (mut unlocked, mut locked_items) = search(&bus, &account).await?;
    // Unlock any locked matches even when unlocked matches also exist so a
    // second copy in a locked collection is never left behind.
    if !locked_items.is_empty() {
        if !interactive {
            return Err(locked());
        }
        unlock(&bus, &locked_items).await?;
        (unlocked, locked_items) = search(&bus, &account).await?;
    }
    if !locked_items.is_empty() {
        return Err(locked());
    }
    for item in unlocked {
        let prompt = bus.delete_item(&item).await?;
        if prompt.as_str() != NO_OBJECT {
            if !interactive {
                bus.dismiss_prompt(&prompt).await;
                return Err(locked());
            }
            let _ = bus.complete_prompt(&prompt).await?;
        }
    }
    // Read back to prove no copy remained in any collection, and fail if an
    // opaque locked database could still hide a copy.
    if interactive && !opaque_locked_collections(&bus).await?.is_empty() {
        return Err(SecretError::NoStorageAccess(
            "a locked keyring database could not be checked after removal; unlock or close other databases and try again"
                .to_string(),
        ));
    }
    let (remaining_unlocked, remaining_locked) = search(&bus, &account).await?;
    if !remaining_locked.is_empty() {
        return Err(locked());
    }
    if !remaining_unlocked.is_empty() {
        return Err(SecretError::Platform(
            "the keyring kept a copy of the secret after removal".to_string(),
        ));
    }
    Ok(())
}

impl SecretBackend for SecretService {
    fn set(&mut self, account: &str, secret: &[u8]) -> Result<(), SecretError> {
        if self.quiet && account != PROBE_ACCOUNT {
            return Err(locked());
        }
        let prompts = if account == PROBE_ACCOUNT {
            0
        } else {
            self.opaque_locked_count().saturating_add(3)
        };
        let (account, secret) = (account.to_string(), secret.to_vec());
        self.run(prompts, move |connection| {
            store(connection, account, secret)
        })
    }

    fn get(&mut self, account: &str) -> Result<Option<Vec<u8>>, SecretError> {
        if self.quiet && account != PROBE_ACCOUNT {
            let account = account.to_string();
            return self.run(0, move |connection| read_quietly(connection, account));
        }
        let prompts = if account == PROBE_ACCOUNT {
            0
        } else {
            self.opaque_locked_count().saturating_add(2)
        };
        let account = account.to_string();
        self.run(prompts, move |connection| read(connection, account))
    }

    fn delete(&mut self, account: &str) -> Result<(), SecretError> {
        if self.quiet && account != PROBE_ACCOUNT {
            // Removing looks into locked databases, so it would ask.
            return Err(locked());
        }
        let prompts = if account == PROBE_ACCOUNT {
            0
        } else {
            self.opaque_locked_count().saturating_add(3)
        };
        let account = account.to_string();
        self.run(prompts, move |connection| remove(connection, account))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;

    struct FakeItem {
        path: OwnedObjectPath,
        collection: OwnedObjectPath,
        attributes: HashMap<String, String>,
        secret: Vec<u8>,
        /// Simulates a keyring that keeps a copy even after Delete.
        stubborn: bool,
    }

    enum PendingPrompt {
        Unlock(Vec<OwnedObjectPath>),
        Delete(OwnedObjectPath),
    }

    struct FakeSession {
        aes_key: Option<[u8; 16]>,
    }

    #[derive(Default)]
    struct FakeState {
        collection_order: Vec<OwnedObjectPath>,
        collections_locked: HashMap<OwnedObjectPath, bool>,
        default_collection: Option<OwnedObjectPath>,
        /// KeePassXC hides items in locked collections from SearchItems and `Collection.Items`.
        keepassxc_hides_locked: bool,
        require_delete_prompt: bool,
        /// Number of upcoming unlock prompts the user cancels before accepting.
        cancel_next_unlock_prompts: usize,
        /// Collections that stay locked even when an unlock prompt completes.
        refuse_unlock_collections: Vec<OwnedObjectPath>,
        /// KeePassXC 2.8 hangs multi-path Unlock prompts after unlocking the first DB.
        reject_multi_path_unlock: bool,
        /// KeePassXC opens its own unlock prompt inside Service.SearchItems when
        /// every database is locked (Service.cpp:278), returning empty on cancel.
        keepassxc_search_prompts_when_all_locked: bool,
        /// KeePassXC opens an empty unlock window inside Service.SearchItems
        /// when no shared collections remain on the bus (measured case 12).
        keepassxc_search_hangs_when_no_collections: bool,
        /// KeePassXC databases not shared with Secret Service: disappear on unlock
        /// and report the unlock prompt as dismissed.
        unshared_collections: Vec<OwnedObjectPath>,
        reject_plain_session: bool,
        items: Vec<FakeItem>,
        prompts: HashMap<OwnedObjectPath, PendingPrompt>,
        sessions: HashMap<OwnedObjectPath, FakeSession>,
        seen_wire_values: Vec<Vec<u8>>,
        seen_algorithms: Vec<String>,
        dismissed_prompts: Vec<OwnedObjectPath>,
        unlock_prompts_requested: usize,
        next_id: u64,
    }

    #[derive(Clone, Default)]
    struct FakeSecretBus {
        state: Arc<Mutex<FakeState>>,
    }

    impl FakeSecretBus {
        fn add_collection(&self, path: &str, locked: bool, is_default: bool) -> OwnedObjectPath {
            let path = OwnedObjectPath::try_from(path).unwrap();
            let mut state = self.state.lock().unwrap();
            if !state.collection_order.contains(&path) {
                state.collection_order.push(path.clone());
            }
            state.collections_locked.insert(path.clone(), locked);
            if is_default {
                state.default_collection = Some(path.clone());
            }
            path
        }

        fn add_other_app_item(&self, collection: &OwnedObjectPath, item_path: &str) {
            let mut state = self.state.lock().unwrap();
            let attributes = [
                ("service".to_string(), "OtherApp".to_string()),
                ("username".to_string(), "unrelated".to_string()),
            ]
            .into_iter()
            .collect();
            state.items.push(FakeItem {
                path: OwnedObjectPath::try_from(item_path).unwrap(),
                collection: collection.clone(),
                attributes,
                secret: b"unrelated-secret".to_vec(),
                stubborn: false,
            });
        }

        fn add_item(
            &self,
            collection: &OwnedObjectPath,
            item_path: &str,
            account: &str,
            secret: &[u8],
            stubborn: bool,
        ) {
            let mut state = self.state.lock().unwrap();
            state.items.push(FakeItem {
                path: OwnedObjectPath::try_from(item_path).unwrap(),
                collection: collection.clone(),
                attributes: item_attributes(account),
                secret: secret.to_vec(),
                stubborn,
            });
        }

        fn item_count(&self, account: &str) -> usize {
            let attrs = item_attributes(account);
            self.state
                .lock()
                .unwrap()
                .items
                .iter()
                .filter(|item| item.attributes == attrs)
                .count()
        }
    }

    fn test_dh_server_handshake(client_pub_bytes: &[u8]) -> (Vec<u8>, [u8; 16]) {
        let prime = BigUint::from_bytes_be(&DH_PRIME_BYTES);
        let generator = BigUint::from(2u8);
        let mut priv_bytes = [0u8; 128];
        getrandom::fill(&mut priv_bytes).unwrap();
        let server_priv = BigUint::from_bytes_be(&priv_bytes);
        let server_pub = generator.modpow(&server_priv, &prime);
        let client_pub = BigUint::from_bytes_be(client_pub_bytes);
        let shared = client_pub.modpow(&server_priv, &prime).to_bytes_be();
        let mut padded = [0u8; 128];
        padded[128 - shared.len()..].copy_from_slice(&shared);
        let mut aes_key = [0u8; 16];
        Hkdf::<Sha256>::new(None, &padded)
            .expand(&[], &mut aes_key)
            .unwrap();
        (server_pub.to_bytes_be(), aes_key)
    }

    impl SecretBus for FakeSecretBus {
        async fn read_default_collection(&self) -> Result<Option<OwnedObjectPath>, SecretError> {
            Ok(self.state.lock().unwrap().default_collection.clone())
        }

        async fn list_collections(&self) -> Result<Vec<OwnedObjectPath>, SecretError> {
            Ok(self.state.lock().unwrap().collection_order.clone())
        }

        async fn collection_locked(&self, path: &OwnedObjectPath) -> Result<bool, SecretError> {
            self.state
                .lock()
                .unwrap()
                .collections_locked
                .get(path)
                .copied()
                .ok_or_else(|| SecretError::NoStorageAccess("UnknownObject".to_string()))
        }

        async fn collection_items(
            &self,
            path: &OwnedObjectPath,
        ) -> Result<Vec<OwnedObjectPath>, SecretError> {
            let state = self.state.lock().unwrap();
            let is_locked = state.collections_locked.get(path).copied().unwrap_or(false);
            if is_locked && state.keepassxc_hides_locked {
                return Ok(Vec::new());
            }
            Ok(state
                .items
                .iter()
                .filter(|item| &item.collection == path)
                .map(|item| item.path.clone())
                .collect())
        }

        async fn unlock_paths(
            &self,
            paths: &[OwnedObjectPath],
        ) -> Result<(Vec<OwnedObjectPath>, OwnedObjectPath), SecretError> {
            let mut state = self.state.lock().unwrap();
            state.unlock_prompts_requested += 1;
            state.next_id += 1;
            let prompt =
                OwnedObjectPath::try_from(format!("/prompt/unlock/{}", state.next_id)).unwrap();
            state
                .prompts
                .insert(prompt.clone(), PendingPrompt::Unlock(paths.to_vec()));
            Ok((Vec::new(), prompt))
        }

        async fn complete_prompt(&self, path: &OwnedObjectPath) -> Result<OwnedValue, SecretError> {
            let mut state = self.state.lock().unwrap();
            let pending = state
                .prompts
                .remove(path)
                .ok_or_else(|| SecretError::NoStorageAccess("UnknownObject".to_string()))?;
            match pending {
                PendingPrompt::Unlock(paths) => {
                    if state.cancel_next_unlock_prompts > 0 {
                        state.cancel_next_unlock_prompts -= 1;
                        return Err(SecretError::NoStorageAccess(
                            "the keyring prompt was dismissed".to_string(),
                        ));
                    }
                    if state.reject_multi_path_unlock && paths.len() > 1 {
                        if let Some(first) = paths.first()
                            && let Some(flag) = state.collections_locked.get_mut(first)
                        {
                            *flag = false;
                        }
                        return Err(SecretError::NoStorageAccess(
                            "the keyring prompt timed out".to_string(),
                        ));
                    }
                    let mut unlocked = Vec::new();
                    let mut dismissed_unshared = false;
                    for target in paths {
                        if state.refuse_unlock_collections.contains(&target) {
                            continue;
                        }
                        if state.unshared_collections.contains(&target) {
                            state.collection_order.retain(|path| path != &target);
                            state.collections_locked.remove(&target);
                            if state.default_collection.as_ref() == Some(&target) {
                                state.default_collection = state.collection_order.first().cloned();
                            }
                            dismissed_unshared = true;
                            continue;
                        }
                        if let Some(flag) = state.collections_locked.get_mut(&target) {
                            *flag = false;
                            unlocked.push(target);
                        } else if let Some(col) = state
                            .items
                            .iter()
                            .find(|item| item.path == target)
                            .map(|item| item.collection.clone())
                        {
                            if state.refuse_unlock_collections.contains(&col) {
                                continue;
                            }
                            state.collections_locked.insert(col, false);
                            unlocked.push(target);
                        }
                    }
                    if dismissed_unshared && unlocked.is_empty() {
                        return Err(SecretError::NoStorageAccess(
                            "the keyring prompt was dismissed".to_string(),
                        ));
                    }
                    OwnedValue::try_from(Value::from(unlocked)).map_err(secret_error)
                }
                PendingPrompt::Delete(item_path) => {
                    state
                        .items
                        .retain(|item| item.path != item_path || item.stubborn);
                    OwnedValue::try_from(Value::from("")).map_err(secret_error)
                }
            }
        }

        async fn dismiss_prompt(&self, path: &OwnedObjectPath) {
            let mut state = self.state.lock().unwrap();
            state.prompts.remove(path);
            state.dismissed_prompts.push(path.clone());
        }

        async fn open_session(
            &self,
            algorithm: &str,
            input: OwnedValue,
        ) -> Result<(OwnedValue, OwnedObjectPath), SecretError> {
            let mut state = self.state.lock().unwrap();
            state.seen_algorithms.push(algorithm.to_string());
            if algorithm == "plain" && state.reject_plain_session {
                return Err(SecretError::Platform(
                    "plain session rejected by test".to_string(),
                ));
            }
            state.next_id += 1;
            let session_path =
                OwnedObjectPath::try_from(format!("/session/{}", state.next_id)).unwrap();
            if algorithm == "dh-ietf1024-sha256-aes128-cbc-pkcs7" {
                let client_pub = Vec::<u8>::try_from(input).map_err(secret_error)?;
                let (server_pub, aes_key) = test_dh_server_handshake(&client_pub);
                state.sessions.insert(
                    session_path.clone(),
                    FakeSession {
                        aes_key: Some(aes_key),
                    },
                );
                let out = OwnedValue::try_from(Value::from(server_pub)).map_err(secret_error)?;
                Ok((out, session_path))
            } else {
                state
                    .sessions
                    .insert(session_path.clone(), FakeSession { aes_key: None });
                let out = OwnedValue::try_from(Value::from("")).map_err(secret_error)?;
                Ok((out, session_path))
            }
        }

        async fn close_session(&self, session: &OwnedObjectPath) {
            self.state.lock().unwrap().sessions.remove(session);
        }

        async fn search_collection_items(
            &self,
            collection: &OwnedObjectPath,
            attributes: HashMap<String, String>,
        ) -> Result<Vec<OwnedObjectPath>, SecretError> {
            let state = self.state.lock().unwrap();
            Ok(state
                .items
                .iter()
                .filter(|item| &item.collection == collection && item.attributes == attributes)
                .map(|item| item.path.clone())
                .collect())
        }

        async fn search_service_items(
            &self,
            attributes: HashMap<String, String>,
        ) -> Result<(Vec<OwnedObjectPath>, Vec<OwnedObjectPath>), SecretError> {
            let mut state = self.state.lock().unwrap();
            if state.keepassxc_search_hangs_when_no_collections && state.collection_order.is_empty()
            {
                state.unlock_prompts_requested += 1;
                return Err(SecretError::NoStorageAccess(
                    "the keyring prompt timed out".to_string(),
                ));
            }
            if state.keepassxc_search_prompts_when_all_locked
                && !state.collections_locked.is_empty()
                && state.collections_locked.values().all(|locked| *locked)
            {
                state.unlock_prompts_requested += 1;
                if state.cancel_next_unlock_prompts > 0 {
                    state.cancel_next_unlock_prompts -= 1;
                    return Ok((Vec::new(), Vec::new()));
                }
            }
            let mut unlocked = Vec::new();
            let mut locked_items = Vec::new();
            for item in &state.items {
                if item.attributes != attributes {
                    continue;
                }
                let is_locked = state
                    .collections_locked
                    .get(&item.collection)
                    .copied()
                    .unwrap_or(false);
                if is_locked {
                    if !state.keepassxc_hides_locked {
                        locked_items.push(item.path.clone());
                    }
                } else {
                    unlocked.push(item.path.clone());
                }
            }
            Ok((unlocked, locked_items))
        }

        async fn create_item(
            &self,
            collection: &OwnedObjectPath,
            _label: String,
            attributes: HashMap<String, String>,
            session: OwnedObjectPath,
            parameters: Vec<u8>,
            value: Vec<u8>,
        ) -> Result<(OwnedObjectPath, OwnedObjectPath), SecretError> {
            let mut state = self.state.lock().unwrap();
            state.seen_wire_values.push(value.clone());
            let plaintext = match state.sessions.get(&session) {
                Some(FakeSession {
                    aes_key: Some(key), ..
                }) => cbc::Decryptor::<Aes128>::new_from_slices(key, &parameters)
                    .map_err(|_| SecretError::Platform("bad iv".to_string()))?
                    .decrypt_padded_vec_mut::<Pkcs7>(&value)
                    .map_err(|_| SecretError::Platform("bad ciphertext".to_string()))?,
                Some(FakeSession { aes_key: None, .. }) => value,
                None => return Err(SecretError::NoStorageAccess("NoSession".to_string())),
            };
            state.next_id += 1;
            let item_path = OwnedObjectPath::try_from(format!(
                "{}/item/{}",
                collection.as_str(),
                state.next_id
            ))
            .unwrap();
            state
                .items
                .retain(|item| !(&item.collection == collection && item.attributes == attributes));
            state.items.push(FakeItem {
                path: item_path.clone(),
                collection: collection.clone(),
                attributes,
                secret: plaintext,
                stubborn: false,
            });
            Ok((item_path, OwnedObjectPath::try_from(NO_OBJECT).unwrap()))
        }

        async fn get_secret(
            &self,
            item_path: &OwnedObjectPath,
            session: &OwnedObjectPath,
        ) -> Result<(OwnedObjectPath, Vec<u8>, Vec<u8>, String), SecretError> {
            let mut state = self.state.lock().unwrap();
            let plaintext = state
                .items
                .iter()
                .find(|item| &item.path == item_path)
                .map(|item| item.secret.clone())
                .ok_or_else(|| SecretError::NoStorageAccess("NoSuchObject".to_string()))?;
            let (params, wire) = match state.sessions.get(session) {
                Some(FakeSession {
                    aes_key: Some(key), ..
                }) => {
                    let mut iv = [0u8; 16];
                    getrandom::fill(&mut iv).unwrap();
                    let ct = cbc::Encryptor::<Aes128>::new_from_slices(key, &iv)
                        .unwrap()
                        .encrypt_padded_vec_mut::<Pkcs7>(&plaintext);
                    (iv.to_vec(), ct)
                }
                Some(FakeSession { aes_key: None, .. }) => (Vec::new(), plaintext),
                None => return Err(SecretError::NoStorageAccess("NoSession".to_string())),
            };
            state.seen_wire_values.push(wire.clone());
            Ok((session.clone(), params, wire, "text/plain".to_string()))
        }

        async fn delete_item(
            &self,
            item_path: &OwnedObjectPath,
        ) -> Result<OwnedObjectPath, SecretError> {
            let mut state = self.state.lock().unwrap();
            if state.require_delete_prompt {
                state.next_id += 1;
                let prompt =
                    OwnedObjectPath::try_from(format!("/prompt/delete/{}", state.next_id)).unwrap();
                state
                    .prompts
                    .insert(prompt.clone(), PendingPrompt::Delete(item_path.clone()));
                return Ok(prompt);
            }
            state
                .items
                .retain(|item| &item.path != item_path || item.stubborn);
            Ok(OwnedObjectPath::try_from(NO_OBJECT).unwrap())
        }
    }

    #[tokio::test]
    async fn a_timed_out_operation_closes_its_session() {
        let (closed, closed_rx) = tokio::sync::oneshot::channel();
        let path = OwnedObjectPath::try_from("/test/session").unwrap();
        let session = SessionGuard::new(path, Zeroizing::new([0u8; 16]), async move {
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

    #[tokio::test]
    async fn remove_unlocks_a_locked_keepassxc_database_and_deletes_its_item() {
        let bus = FakeSecretBus::default();
        bus.state.lock().unwrap().keepassxc_hides_locked = true;
        let default = bus.add_collection("/org/freedesktop/secrets/collection/default", true, true);
        bus.add_item(
            &default,
            "/org/freedesktop/secrets/collection/default/1",
            "ai-provider-test",
            b"invented-secret-keepass",
            false,
        );

        remove(bus.clone(), "ai-provider-test".to_string())
            .await
            .unwrap();
        assert_eq!(
            bus.item_count("ai-provider-test"),
            0,
            "locked KeePassXC item must be deleted, not silently skipped"
        );
    }

    #[tokio::test]
    async fn remove_deletes_both_copies_when_one_is_unlocked_and_one_is_locked() {
        let bus = FakeSecretBus::default();
        let login = bus.add_collection("/org/freedesktop/secrets/collection/login", false, true);
        let extra = bus.add_collection("/org/freedesktop/secrets/collection/extra", true, false);
        bus.add_item(
            &login,
            "/org/freedesktop/secrets/collection/login/1",
            "ai-provider-test",
            b"invented-secret-copy-1",
            false,
        );
        bus.add_item(
            &extra,
            "/org/freedesktop/secrets/collection/extra/2",
            "ai-provider-test",
            b"invented-secret-copy-2",
            false,
        );

        remove(bus.clone(), "ai-provider-test".to_string())
            .await
            .unwrap();
        assert_eq!(
            bus.item_count("ai-provider-test"),
            0,
            "both unlocked and locked copies must be removed"
        );
    }

    #[tokio::test]
    async fn remove_answers_an_item_delete_prompt_instead_of_dismissing_it() {
        let bus = FakeSecretBus::default();
        bus.state.lock().unwrap().require_delete_prompt = true;
        let login = bus.add_collection("/org/freedesktop/secrets/collection/login", false, true);
        bus.add_item(
            &login,
            "/org/freedesktop/secrets/collection/login/1",
            "ai-provider-test",
            b"invented-secret-prompt",
            false,
        );

        remove(bus.clone(), "ai-provider-test".to_string())
            .await
            .unwrap();
        assert_eq!(bus.item_count("ai-provider-test"), 0);
        assert!(bus.state.lock().unwrap().dismissed_prompts.is_empty());
    }

    #[tokio::test]
    async fn remove_fails_when_the_keyring_keeps_a_copy_after_delete() {
        let bus = FakeSecretBus::default();
        let login = bus.add_collection("/org/freedesktop/secrets/collection/login", false, true);
        bus.add_item(
            &login,
            "/org/freedesktop/secrets/collection/login/1",
            "ai-provider-test",
            b"invented-secret-stubborn",
            true,
        );

        let result = remove(bus.clone(), "ai-provider-test".to_string()).await;
        assert!(
            result.is_err(),
            "remove must fail when a copy remains in the keyring"
        );
    }

    #[tokio::test]
    async fn store_and_read_use_the_encrypted_secret_service_session() {
        let bus = FakeSecretBus::default();
        bus.state.lock().unwrap().reject_plain_session = true;
        let _login = bus.add_collection("/org/freedesktop/secrets/collection/login", false, true);
        let secret = b"invented-encrypted-roundtrip-value";

        store(bus.clone(), "ai-provider-test".to_string(), secret.to_vec())
            .await
            .unwrap();
        let read_back = read(bus.clone(), "ai-provider-test".to_string())
            .await
            .unwrap();
        assert_eq!(read_back.as_deref(), Some(secret.as_slice()));

        let state = bus.state.lock().unwrap();
        assert!(
            state
                .seen_algorithms
                .iter()
                .all(|alg| alg == "dh-ietf1024-sha256-aes128-cbc-pkcs7")
        );
        assert!(!state.seen_wire_values.is_empty());
        for wire in &state.seen_wire_values {
            assert_ne!(
                wire.as_slice(),
                secret.as_slice(),
                "plaintext secret must never cross the session bus"
            );
        }
    }

    #[tokio::test]
    async fn probe_remove_dismisses_prompts_and_never_opens_dialogs() {
        let bus = FakeSecretBus::default();
        bus.state.lock().unwrap().require_delete_prompt = true;
        let login = bus.add_collection("/org/freedesktop/secrets/collection/login", false, true);
        bus.add_item(
            &login,
            "/org/freedesktop/secrets/collection/login/1",
            PROBE_ACCOUNT,
            b"videorc keyring probe",
            false,
        );

        let err = remove(bus.clone(), PROBE_ACCOUNT.to_string())
            .await
            .unwrap_err();
        assert!(matches!(err, SecretError::NoStorageAccess(_)));
        assert_eq!(bus.state.lock().unwrap().dismissed_prompts.len(), 1);
    }

    #[tokio::test]
    async fn remove_unlocks_a_locked_non_default_keepassxc_database() {
        let bus = FakeSecretBus::default();
        bus.state.lock().unwrap().keepassxc_hides_locked = true;
        // Key sits in locked DB A while unlocked DB B is KeePassXC's active "default" tab.
        let db_a = bus.add_collection("/org/freedesktop/secrets/collection/db_a", true, false);
        let _db_b = bus.add_collection("/org/freedesktop/secrets/collection/db_b", false, true);
        bus.add_item(
            &db_a,
            "/org/freedesktop/secrets/collection/db_a/1",
            "ai-provider-test",
            b"invented-secret-in-locked-a",
            false,
        );

        // If the user dismisses the unlock prompt, remove must fail rather than
        // claiming success while a copy remains in locked DB A.
        bus.state.lock().unwrap().cancel_next_unlock_prompts = 1;
        assert!(
            remove(bus.clone(), "ai-provider-test".to_string())
                .await
                .is_err()
        );
        assert_eq!(bus.item_count("ai-provider-test"), 1);

        // Accepting the unlock prompt unlocks DB A and deletes the key.
        remove(bus.clone(), "ai-provider-test".to_string())
            .await
            .unwrap();
        assert_eq!(bus.item_count("ai-provider-test"), 0);
    }

    #[tokio::test]
    async fn remove_deletes_locked_default_copy_even_when_unlocked_tab_also_has_a_copy() {
        let bus = FakeSecretBus::default();
        bus.state.lock().unwrap().keepassxc_hides_locked = true;
        let db_a = bus.add_collection("/org/freedesktop/secrets/collection/db_a", true, true);
        let db_b = bus.add_collection("/org/freedesktop/secrets/collection/db_b", false, false);
        bus.add_item(
            &db_a,
            "/org/freedesktop/secrets/collection/db_a/1",
            "ai-provider-test",
            b"invented-secret-a",
            false,
        );
        bus.add_item(
            &db_b,
            "/org/freedesktop/secrets/collection/db_b/1",
            "ai-provider-test",
            b"invented-secret-b",
            false,
        );

        remove(bus.clone(), "ai-provider-test".to_string())
            .await
            .unwrap();
        assert_eq!(
            bus.item_count("ai-provider-test"),
            0,
            "both the unlocked tab copy and locked default DB copy must be removed"
        );
    }

    #[tokio::test]
    async fn remove_does_not_unlock_unrelated_locked_gnome_keyring_collection() {
        let bus = FakeSecretBus::default();
        // GNOME Keyring lists items inside locked collections (`keepassxc_hides_locked = false`).
        let login = bus.add_collection("/org/freedesktop/secrets/collection/login", false, true);
        let work = bus.add_collection("/org/freedesktop/secrets/collection/work", true, false);
        bus.add_item(
            &login,
            "/org/freedesktop/secrets/collection/login/1",
            "ai-provider-test",
            b"invented-secret-login",
            false,
        );
        bus.add_other_app_item(&work, "/org/freedesktop/secrets/collection/work/1");

        remove(bus.clone(), "ai-provider-test".to_string())
            .await
            .unwrap();
        assert_eq!(bus.item_count("ai-provider-test"), 0);
        assert_eq!(
            bus.state.lock().unwrap().unlock_prompts_requested,
            0,
            "unrelated locked GNOME Keyring collection must not trigger an unlock prompt"
        );
        assert_eq!(
            bus.state.lock().unwrap().collections_locked.get(&work),
            Some(&true)
        );
    }

    struct FakeSecretServiceBackend {
        bus: FakeSecretBus,
        runtime: tokio::runtime::Runtime,
    }

    impl SecretBackend for FakeSecretServiceBackend {
        fn set(&mut self, account: &str, secret: &[u8]) -> Result<(), SecretError> {
            self.runtime.block_on(store(
                self.bus.clone(),
                account.to_string(),
                secret.to_vec(),
            ))
        }

        fn get(&mut self, account: &str) -> Result<Option<Vec<u8>>, SecretError> {
            self.runtime
                .block_on(read(self.bus.clone(), account.to_string()))
        }

        fn delete(&mut self, account: &str) -> Result<(), SecretError> {
            self.runtime
                .block_on(remove(self.bus.clone(), account.to_string()))
        }
    }

    #[test]
    fn secret_store_forget_unlocks_keepassxc_locked_at_startup_and_retries_after_cancel() {
        use videorc_app_core::desktop::linux::secret_store::SecretStore;

        let bus = FakeSecretBus::default();
        bus.state.lock().unwrap().keepassxc_hides_locked = true;
        let default = bus.add_collection("/org/freedesktop/secrets/collection/default", true, true);
        bus.add_item(
            &default,
            "/org/freedesktop/secrets/collection/default/1",
            "ai-provider-test",
            b"invented-secret-through-store",
            false,
        );

        let backend = FakeSecretServiceBackend {
            bus: bus.clone(),
            runtime: tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap(),
        };
        // Startup probe sees the locked KeePassXC without opening a prompt.
        let mut store = SecretStore::new(backend);
        assert!(!store.status().available);
        assert_eq!(bus.state.lock().unwrap().unlock_prompts_requested, 0);

        // User cancels the first unlock prompt -> forget fails and leaves the item.
        bus.state.lock().unwrap().cancel_next_unlock_prompts = 1;
        assert!(store.forget("ai-provider-test").is_err());
        assert!(!store.status().available);
        assert_eq!(bus.item_count("ai-provider-test"), 1);

        // Second try still reaches remove(), unlocks KeePassXC, and deletes the item.
        store.forget("ai-provider-test").unwrap();
        assert!(store.status().available);
        assert_eq!(bus.item_count("ai-provider-test"), 0);
    }

    #[tokio::test]
    async fn read_reports_locked_database_instead_of_none_when_keepassxc_tab_behind_open_one_is_locked()
     {
        let bus = FakeSecretBus::default();
        bus.state.lock().unwrap().keepassxc_hides_locked = true;
        let db_a = bus.add_collection("/org/freedesktop/secrets/collection/db_a", true, false);
        let _db_b = bus.add_collection("/org/freedesktop/secrets/collection/db_b", false, true);
        bus.add_item(
            &db_a,
            "/org/freedesktop/secrets/collection/db_a/1",
            "ai-provider-test",
            b"invented-secret-in-locked-a",
            false,
        );

        let err = read(bus.clone(), "ai-provider-test".to_string())
            .await
            .expect_err("read must report a locked database instead of Ok(None)");
        assert!(
            matches!(&err, SecretError::NoStorageAccess(cause) if cause.contains("locked")),
            "expected locked NoStorageAccess error, got {err:?}"
        );
        assert_eq!(
            bus.state.lock().unwrap().unlock_prompts_requested,
            0,
            "read should report locked without prompting unrelated databases"
        );

        // Once the database is unlocked, read finds the key cleanly.
        bus.state
            .lock()
            .unwrap()
            .collections_locked
            .insert(db_a, false);
        let value = read(bus.clone(), "ai-provider-test".to_string())
            .await
            .unwrap();
        assert_eq!(
            value.as_deref(),
            Some(b"invented-secret-in-locked-a".as_slice())
        );
    }

    #[test]
    fn secret_store_unseal_reports_locked_keepassxc_database_behind_open_tab() {
        use videorc_app_core::desktop::linux::secret_store::SecretStore;

        let bus = FakeSecretBus::default();
        bus.state.lock().unwrap().keepassxc_hides_locked = true;
        let db_a = bus.add_collection("/org/freedesktop/secrets/collection/db_a", true, false);
        let _db_b = bus.add_collection("/org/freedesktop/secrets/collection/db_b", false, true);
        bus.add_item(
            &db_a,
            "/org/freedesktop/secrets/collection/db_a/1",
            "ai-provider-test",
            b"invented-secret-in-locked-a",
            false,
        );

        let backend = FakeSecretServiceBackend {
            bus: bus.clone(),
            runtime: tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap(),
        };
        let mut secret_store = SecretStore::new(backend);
        assert!(secret_store.status().available);

        let err = secret_store
            .unseal("ai-provider-test")
            .expect_err("unseal must not claim no key while a KeePassXC database is locked");
        assert!(
            err.cause.contains("locked"),
            "unexpected cause: {}",
            err.cause
        );

        bus.state
            .lock()
            .unwrap()
            .collections_locked
            .insert(db_a, false);
        assert_eq!(
            secret_store.unseal("ai-provider-test").unwrap().as_deref(),
            Some("invented-secret-in-locked-a")
        );
    }

    #[tokio::test]
    async fn store_asks_to_unlock_or_refuses_instead_of_adding_second_copy_with_locked_keepassxc_database()
     {
        let bus = FakeSecretBus::default();
        bus.state.lock().unwrap().keepassxc_hides_locked = true;
        let db_a = bus.add_collection("/org/freedesktop/secrets/collection/db_a", true, false);
        let db_b = bus.add_collection("/org/freedesktop/secrets/collection/db_b", false, true);
        bus.add_item(
            &db_a,
            "/org/freedesktop/secrets/collection/db_a/1",
            "ai-provider-test",
            b"old-invented-secret",
            false,
        );

        // User cancels the unlock prompt -> store refuses and adds no second copy.
        bus.state.lock().unwrap().cancel_next_unlock_prompts = 1;
        let err = store(
            bus.clone(),
            "ai-provider-test".to_string(),
            b"new-invented-secret".to_vec(),
        )
        .await
        .expect_err("cancelled unlock must refuse saving");
        assert!(matches!(err, SecretError::NoStorageAccess(_)));
        assert_eq!(bus.item_count("ai-provider-test"), 1);
        assert!(
            bus.search_collection_items(&db_b, item_attributes("ai-provider-test"))
                .await
                .unwrap()
                .is_empty(),
            "open tab must not receive a duplicate copy"
        );

        // User unlocks db_a on retry -> store replaces the existing copy in place.
        store(
            bus.clone(),
            "ai-provider-test".to_string(),
            b"new-invented-secret".to_vec(),
        )
        .await
        .unwrap();
        assert_eq!(
            bus.item_count("ai-provider-test"),
            1,
            "save must not leave a second copy across databases"
        );
        assert_eq!(
            read(bus.clone(), "ai-provider-test".to_string())
                .await
                .unwrap()
                .as_deref(),
            Some(b"new-invented-secret".as_slice())
        );
    }

    #[tokio::test]
    async fn store_refuses_when_only_one_of_two_locked_keepassxc_databases_is_unlocked() {
        let bus = FakeSecretBus::default();
        bus.state.lock().unwrap().keepassxc_hides_locked = true;
        let db_a = bus.add_collection("/org/freedesktop/secrets/collection/db_a", true, false);
        let _db_c = bus.add_collection("/org/freedesktop/secrets/collection/db_c", true, false);
        let db_b = bus.add_collection("/org/freedesktop/secrets/collection/db_b", false, true);
        bus.add_item(
            &db_a,
            "/org/freedesktop/secrets/collection/db_a/1",
            "ai-provider-test",
            b"old-invented-secret",
            false,
        );
        bus.state
            .lock()
            .unwrap()
            .refuse_unlock_collections
            .push(db_a);

        let err = store(
            bus.clone(),
            "ai-provider-test".to_string(),
            b"new-invented-secret".to_vec(),
        )
        .await
        .expect_err("store must refuse when another KeePassXC database stayed locked");
        assert!(matches!(err, SecretError::NoStorageAccess(_)));
        assert_eq!(bus.item_count("ai-provider-test"), 1);
        assert!(
            bus.search_collection_items(&db_b, item_attributes("ai-provider-test"))
                .await
                .unwrap()
                .is_empty()
        );
    }

    #[tokio::test]
    async fn store_cleans_up_duplicate_in_other_collection_when_default_also_has_a_copy() {
        let bus = FakeSecretBus::default();
        bus.state.lock().unwrap().keepassxc_hides_locked = true;
        let db_a = bus.add_collection("/org/freedesktop/secrets/collection/db_a", true, false);
        let db_b = bus.add_collection("/org/freedesktop/secrets/collection/db_b", false, true);
        bus.add_item(
            &db_a,
            "/org/freedesktop/secrets/collection/db_a/1",
            "ai-provider-test",
            b"old-invented-secret-a",
            false,
        );
        bus.add_item(
            &db_b,
            "/org/freedesktop/secrets/collection/db_b/1",
            "ai-provider-test",
            b"old-invented-secret-b",
            false,
        );

        store(
            bus.clone(),
            "ai-provider-test".to_string(),
            b"new-invented-secret".to_vec(),
        )
        .await
        .unwrap();
        assert_eq!(
            bus.item_count("ai-provider-test"),
            1,
            "stale copy in the other collection must be removed"
        );
        assert_eq!(
            read(bus.clone(), "ai-provider-test".to_string())
                .await
                .unwrap()
                .as_deref(),
            Some(b"new-invented-secret".as_slice())
        );
    }

    #[tokio::test]
    async fn read_and_store_do_not_prompt_or_fail_for_unrelated_locked_gnome_keyring_collection() {
        let bus = FakeSecretBus::default();
        let _login = bus.add_collection("/org/freedesktop/secrets/collection/login", false, true);
        let work = bus.add_collection("/org/freedesktop/secrets/collection/work", true, false);
        bus.add_other_app_item(&work, "/org/freedesktop/secrets/collection/work/1");

        assert_eq!(
            read(bus.clone(), "ai-provider-test".to_string())
                .await
                .unwrap(),
            None
        );
        assert_eq!(bus.state.lock().unwrap().unlock_prompts_requested, 0);
        assert_eq!(
            bus.state.lock().unwrap().collections_locked.get(&work),
            Some(&true)
        );

        store(
            bus.clone(),
            "ai-provider-test".to_string(),
            b"invented-gnome-secret".to_vec(),
        )
        .await
        .unwrap();
        assert_eq!(bus.state.lock().unwrap().unlock_prompts_requested, 0);
        assert_eq!(
            bus.state.lock().unwrap().collections_locked.get(&work),
            Some(&true)
        );
        assert_eq!(bus.item_count("ai-provider-test"), 1);
        assert_eq!(
            read(bus.clone(), "ai-provider-test".to_string())
                .await
                .unwrap()
                .as_deref(),
            Some(b"invented-gnome-secret".as_slice())
        );
    }

    #[tokio::test]
    async fn store_and_remove_unlock_multiple_locked_keepassxc_databases_one_at_a_time() {
        let bus = FakeSecretBus::default();
        {
            let mut state = bus.state.lock().unwrap();
            state.keepassxc_hides_locked = true;
            state.reject_multi_path_unlock = true;
        }
        let second = bus.add_collection("/org/freedesktop/secrets/collection/second", true, false);
        let shared = bus.add_collection("/org/freedesktop/secrets/collection/shared", true, true);

        store(
            bus.clone(),
            "ai-provider-test".to_string(),
            b"invented-two-db-secret".to_vec(),
        )
        .await
        .expect("store must unlock locked KeePassXC databases one at a time");
        assert_eq!(bus.state.lock().unwrap().unlock_prompts_requested, 2);
        assert_eq!(bus.item_count("ai-provider-test"), 1);
        assert_eq!(
            read(bus.clone(), "ai-provider-test".to_string())
                .await
                .unwrap()
                .as_deref(),
            Some(b"invented-two-db-secret".as_slice())
        );

        // Lock both databases again and verify remove also unlocks one at a time.
        {
            let mut state = bus.state.lock().unwrap();
            state.collections_locked.insert(second, true);
            state.collections_locked.insert(shared, true);
            state.unlock_prompts_requested = 0;
        }
        remove(bus.clone(), "ai-provider-test".to_string())
            .await
            .expect("remove must unlock locked KeePassXC databases one at a time");
        assert_eq!(bus.state.lock().unwrap().unlock_prompts_requested, 2);
        assert_eq!(bus.item_count("ai-provider-test"), 0);
    }

    #[tokio::test]
    async fn store_and_remove_succeed_when_locked_unshared_keepassxc_db_behind_open_one_disappears()
    {
        let bus = FakeSecretBus::default();
        bus.state.lock().unwrap().keepassxc_hides_locked = true;
        let private =
            bus.add_collection("/org/freedesktop/secrets/collection/private", true, false);
        let _shared = bus.add_collection("/org/freedesktop/secrets/collection/shared", false, true);
        bus.state
            .lock()
            .unwrap()
            .unshared_collections
            .push(private.clone());

        store(
            bus.clone(),
            "ai-provider-test".to_string(),
            b"invented-shared-secret".to_vec(),
        )
        .await
        .expect("disappeared unshared DB must not fail Save into the open shared DB");
        assert_eq!(bus.item_count("ai-provider-test"), 1);
        assert!(
            !bus.state
                .lock()
                .unwrap()
                .collection_order
                .contains(&private)
        );
        assert_eq!(
            read(bus.clone(), "ai-provider-test".to_string())
                .await
                .unwrap()
                .as_deref(),
            Some(b"invented-shared-secret".as_slice())
        );

        // Add another locked unshared DB behind the open shared DB and verify remove succeeds too.
        let private2 =
            bus.add_collection("/org/freedesktop/secrets/collection/private2", true, false);
        bus.state
            .lock()
            .unwrap()
            .unshared_collections
            .push(private2);
        remove(bus.clone(), "ai-provider-test".to_string())
            .await
            .expect("disappeared unshared DB must not fail Remove on the open shared DB");
        assert_eq!(bus.item_count("ai-provider-test"), 0);
    }

    #[tokio::test]
    async fn store_reports_no_shared_database_when_only_locked_unshared_keepassxc_db_disappears() {
        let bus = FakeSecretBus::default();
        bus.state.lock().unwrap().keepassxc_hides_locked = true;
        let private = bus.add_collection("/org/freedesktop/secrets/collection/private", true, true);
        bus.state.lock().unwrap().unshared_collections.push(private);

        let err = store(
            bus.clone(),
            "ai-provider-test".to_string(),
            b"invented-secret".to_vec(),
        )
        .await
        .expect_err("Save must fail when the only DB is not shared with other apps");
        assert!(
            matches!(
                &err,
                SecretError::NoStorageAccess(cause)
                    if cause.contains("no database is shared with other apps")
            ),
            "expected no-shared-database cause, got {err:?}"
        );
        assert_eq!(bus.item_count("ai-provider-test"), 0);
    }

    #[tokio::test]
    async fn read_unlocks_locked_keepassxc_default_before_searching_so_cancel_prompts_once() {
        let bus = FakeSecretBus::default();
        {
            let mut state = bus.state.lock().unwrap();
            state.keepassxc_hides_locked = true;
            state.keepassxc_search_prompts_when_all_locked = true;
        }
        let shared = bus.add_collection("/org/freedesktop/secrets/collection/shared", true, true);
        bus.add_item(
            &shared,
            "/org/freedesktop/secrets/collection/shared/1",
            "ai-provider-test",
            b"invented-cancel-once-secret",
            false,
        );

        // Cancelling Read when every KeePassXC DB is locked must prompt once,
        // never twice (SearchItems would open its own prompt if called first).
        bus.state.lock().unwrap().cancel_next_unlock_prompts = 2;
        let err = read(bus.clone(), "ai-provider-test".to_string())
            .await
            .expect_err("cancelled read must fail");
        assert!(matches!(err, SecretError::NoStorageAccess(_)));
        assert_eq!(
            bus.state.lock().unwrap().unlock_prompts_requested,
            1,
            "cancelled read must only prompt once"
        );

        // Accepting on the next try unlocks and reads the key.
        bus.state.lock().unwrap().cancel_next_unlock_prompts = 0;
        assert_eq!(
            read(bus.clone(), "ai-provider-test".to_string())
                .await
                .unwrap()
                .as_deref(),
            Some(b"invented-cancel-once-secret".as_slice())
        );
    }

    #[tokio::test]
    async fn remove_unlocks_locked_keepassxc_before_searching_so_cancel_prompts_once() {
        let bus = FakeSecretBus::default();
        {
            let mut state = bus.state.lock().unwrap();
            state.keepassxc_hides_locked = true;
            state.keepassxc_search_prompts_when_all_locked = true;
        }
        let shared = bus.add_collection("/org/freedesktop/secrets/collection/shared", true, true);
        bus.add_item(
            &shared,
            "/org/freedesktop/secrets/collection/shared/1",
            "ai-provider-test",
            b"invented-cancel-once-secret",
            false,
        );

        // Cancelling Remove when every KeePassXC DB is locked must prompt once.
        bus.state.lock().unwrap().cancel_next_unlock_prompts = 2;
        let err = remove(bus.clone(), "ai-provider-test".to_string())
            .await
            .expect_err("cancelled remove must fail");
        assert!(matches!(err, SecretError::NoStorageAccess(_)));
        assert_eq!(
            bus.state.lock().unwrap().unlock_prompts_requested,
            1,
            "cancelled remove must only prompt once"
        );

        // Accepting on the next try unlocks and removes the key.
        bus.state.lock().unwrap().cancel_next_unlock_prompts = 0;
        remove(bus.clone(), "ai-provider-test".to_string())
            .await
            .unwrap();
        assert_eq!(bus.item_count("ai-provider-test"), 0);
    }

    #[tokio::test]
    async fn read_finds_key_in_open_keepassxc_database_without_prompting_locked_default() {
        let bus = FakeSecretBus::default();
        {
            let mut state = bus.state.lock().unwrap();
            state.keepassxc_hides_locked = true;
            state.keepassxc_search_prompts_when_all_locked = true;
        }
        let _locked_default = bus.add_collection(
            "/org/freedesktop/secrets/collection/locked_default",
            true,
            true,
        );
        let open_db =
            bus.add_collection("/org/freedesktop/secrets/collection/open_db", false, false);
        bus.add_item(
            &open_db,
            "/org/freedesktop/secrets/collection/open_db/1",
            "ai-provider-test",
            b"invented-open-db-secret",
            false,
        );

        assert_eq!(
            read(bus.clone(), "ai-provider-test".to_string())
                .await
                .unwrap()
                .as_deref(),
            Some(b"invented-open-db-secret".as_slice())
        );
        assert_eq!(
            bus.state.lock().unwrap().unlock_prompts_requested,
            0,
            "read must not prompt when an open DB already holds the key"
        );
    }

    #[tokio::test]
    async fn read_reports_no_shared_database_when_only_locked_unshared_keepassxc_db_disappears() {
        let bus = FakeSecretBus::default();
        {
            let mut state = bus.state.lock().unwrap();
            state.keepassxc_hides_locked = true;
            state.keepassxc_search_hangs_when_no_collections = true;
        }
        let private = bus.add_collection("/org/freedesktop/secrets/collection/private", true, true);
        bus.state.lock().unwrap().unshared_collections.push(private);

        let err = read(bus.clone(), "ai-provider-test".to_string())
            .await
            .expect_err("Check must stop with no_collection when no shared DB remains");
        assert!(
            matches!(
                &err,
                SecretError::NoStorageAccess(cause)
                    if cause.contains("no database is shared with other apps")
            ),
            "expected no-shared-database cause, got {err:?}"
        );
        assert_eq!(
            bus.state.lock().unwrap().unlock_prompts_requested,
            1,
            "Check must not call Service.SearchItems once no shared DB remains"
        );
    }

    #[tokio::test]
    async fn remove_reports_no_shared_database_when_only_locked_unshared_keepassxc_db_disappears() {
        let bus = FakeSecretBus::default();
        {
            let mut state = bus.state.lock().unwrap();
            state.keepassxc_hides_locked = true;
            state.keepassxc_search_hangs_when_no_collections = true;
        }
        let private = bus.add_collection("/org/freedesktop/secrets/collection/private", true, true);
        bus.state.lock().unwrap().unshared_collections.push(private);

        let err = remove(bus.clone(), "ai-provider-test".to_string())
            .await
            .expect_err("Remove must stop with no_collection when no shared DB remains");
        assert!(
            matches!(
                &err,
                SecretError::NoStorageAccess(cause)
                    if cause.contains("no database is shared with other apps")
            ),
            "expected no-shared-database cause, got {err:?}"
        );
        assert_eq!(
            bus.state.lock().unwrap().unlock_prompts_requested,
            1,
            "Remove must not call Service.SearchItems once no shared DB remains"
        );
    }

    #[tokio::test]
    async fn read_reports_no_shared_database_when_two_locked_unshared_keepassxc_dbs_disappear() {
        let bus = FakeSecretBus::default();
        {
            let mut state = bus.state.lock().unwrap();
            state.keepassxc_hides_locked = true;
            state.keepassxc_search_prompts_when_all_locked = true;
            state.keepassxc_search_hangs_when_no_collections = true;
        }
        let private1 =
            bus.add_collection("/org/freedesktop/secrets/collection/private1", true, true);
        let private2 =
            bus.add_collection("/org/freedesktop/secrets/collection/private2", true, false);
        {
            let mut state = bus.state.lock().unwrap();
            state.unshared_collections.push(private1);
            state.unshared_collections.push(private2);
        }

        let err = read(bus.clone(), "ai-provider-test".to_string())
            .await
            .expect_err("Check must stop with no_collection when both unshared DBs vanish");
        assert!(
            matches!(
                &err,
                SecretError::NoStorageAccess(cause)
                    if cause.contains("no database is shared with other apps")
            ),
            "expected no-shared-database cause, got {err:?}"
        );
        assert_eq!(
            bus.state.lock().unwrap().unlock_prompts_requested,
            2,
            "Check must prompt once per locked unshared DB and stop before searching"
        );
    }

    /// The review of #3607, 3: at the start nothing may ask, whatever is
    /// locked, and nothing locked is called empty.
    #[tokio::test]
    async fn a_quiet_read_never_asks() {
        let account = || "ai-provider-test".to_string();
        let asked = |bus: &FakeSecretBus| bus.state.lock().unwrap().unlock_prompts_requested;

        // GNOME Keyring: the default is open, the entry is in a locked one.
        let gnome = FakeSecretBus::default();
        gnome.add_collection("/org/freedesktop/secrets/collection/login", false, true);
        let second =
            gnome.add_collection("/org/freedesktop/secrets/collection/second", true, false);
        gnome.add_item(
            &second,
            "/org/freedesktop/secrets/collection/second/1",
            "ai-provider-test",
            b"invented-quiet-secret",
            false,
        );
        assert!(read_quietly(gnome.clone(), account()).await.is_err());
        assert_eq!(asked(&gnome), 0);

        // KeePassXC: everything locked, then one open beside a locked one.
        for open_one in [false, true] {
            let keepassxc = FakeSecretBus::default();
            {
                let mut state = keepassxc.state.lock().unwrap();
                state.keepassxc_hides_locked = true;
                state.keepassxc_search_prompts_when_all_locked = true;
            }
            keepassxc.add_collection("/org/freedesktop/secrets/collection/shared", true, true);
            if open_one {
                keepassxc.add_collection("/org/freedesktop/secrets/collection/open", false, false);
            }
            let refused = read_quietly(keepassxc.clone(), account())
                .await
                .unwrap_err();
            // Beside an open database the look goes on with the next entry.
            assert_eq!(refused == one_unchecked(), open_one);
            assert_eq!(asked(&keepassxc), 0);
        }

        // No database at all: no search, which would open an empty window.
        let nothing = FakeSecretBus::default();
        nothing
            .state
            .lock()
            .unwrap()
            .keepassxc_search_hangs_when_no_collections = true;
        assert!(read_quietly(nothing, account()).await.is_err());

        // What is open is read as always.
        let open = FakeSecretBus::default();
        let login = open.add_collection("/org/freedesktop/secrets/collection/login", false, true);
        assert_eq!(read_quietly(open.clone(), account()).await.unwrap(), None);
        open.add_item(
            &login,
            "/org/freedesktop/secrets/collection/login/1",
            "ai-provider-test",
            b"invented-quiet-secret",
            false,
        );
        assert_eq!(
            read_quietly(open, account()).await.unwrap().as_deref(),
            Some(b"invented-quiet-secret".as_slice())
        );
    }
}
