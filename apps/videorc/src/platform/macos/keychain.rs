//! A person's AI keys in the Mac's keychain (plan 285, S3): the newer one,
//! "data protection", which belongs to the signed app and never asks for a
//! password. The older login keychain asks at every differently signed build
//! (owner decision 2026-06-11), so it is never used here.
//!
//! The signed Videorc.app gets its place in it from its own identity
//! (`com.apple.application-identifier`, from its embedded profile). A build
//! without that has no store here, and a key then lasts until Videorc closes.
//! Entries stay on this Mac: they are in no iCloud keychain and in no backup
//! another Mac could read.

use security_framework::access_control::{ProtectionMode, SecAccessControl};
use security_framework::base::Error;
use security_framework::passwords::{
    PasswordOptions, delete_generic_password_options, generic_password,
    set_generic_password_options,
};
use videorc_app_core::ai_keys::{KeyVault, Opened};
use zeroize::Zeroize;

const SERVICE: &str = "Videorc AI keys";
/// Never written, only looked for.
const PROBE: &str = "ai.key.probe";

const NOT_FOUND: i32 = -25300;
/// This build isn't signed with an identity that has a place in the keychain.
const NO_IDENTITY: i32 = -34018;

pub struct Keychain;

/// The keychain, no store at all for a build without Videorc's identity, or
/// why it can't be opened now.
pub fn open() -> Opened<Keychain> {
    opened(generic_password(place(PROBE)).map(drop))
}

fn opened(looked: Result<(), Error>) -> Opened<Keychain> {
    match looked.map_err(|error| error.code()) {
        Ok(()) | Err(NOT_FOUND) => Ok(Some(Keychain)),
        Err(NO_IDENTITY) => Ok(None),
        Err(code) => Err(refused(code)),
    }
}

/// A number, because Apple's own text can name what was asked for.
fn refused(code: i32) -> String {
    format!("the keychain answered {code}")
}

fn place(account: &str) -> PasswordOptions {
    let mut place = PasswordOptions::new_generic_password(SERVICE, account);
    place.use_protected_keychain();
    place
}

impl KeyVault for Keychain {
    fn read(&mut self, account: &str) -> Result<Option<String>, String> {
        match generic_password(place(account)) {
            Ok(bytes) => String::from_utf8(bytes).map(Some).map_err(|error| {
                error.into_bytes().zeroize();
                "the entry isn't text".to_string()
            }),
            Err(error) if error.code() == NOT_FOUND => Ok(None),
            Err(error) => Err(refused(error.code())),
        }
    }

    /// The old entry goes first: an update would keep its old protection.
    fn write(&mut self, account: &str, value: &str) -> Result<(), String> {
        self.remove(account)?;
        let mut entry = place(account);
        entry.set_label("Videorc: AI key");
        // Readable while the screen is locked, because a stream goes on then.
        let here_only = SecAccessControl::create_with_protection(
            Some(ProtectionMode::AccessibleAfterFirstUnlockThisDeviceOnly),
            0,
        )
        .map_err(|error| refused(error.code()))?;
        entry.set_access_control(here_only);
        set_generic_password_options(value.as_bytes(), entry).map_err(|error| refused(error.code()))
    }

    fn remove(&mut self, account: &str) -> Result<(), String> {
        match delete_generic_password_options(place(account)) {
            Ok(()) => Ok(()),
            Err(error) if error.code() == NOT_FOUND => Ok(()),
            Err(error) => Err(refused(error.code())),
        }
    }

    /// It never asks the person, so a refusal is no reason to stop asking it.
    fn shut(&self) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_empty_place_is_open_and_a_refusal_is_not_empty() {
        assert!(matches!(opened(Ok(())), Ok(Some(_))));
        assert!(matches!(
            opened(Err(Error::from_code(NOT_FOUND))),
            Ok(Some(_))
        ));
        assert!(matches!(
            opened(Err(Error::from_code(NO_IDENTITY))),
            Ok(None)
        ));
        // Locked before the first unlock after a start.
        assert!(opened(Err(Error::from_code(-25308))).is_err());
    }

    /// The real keychain of the machine the tests run on, with a test build
    /// that has no identity: no store, no question, nothing written.
    #[test]
    fn a_build_without_videorcs_identity_has_no_store() {
        assert!(matches!(open(), Ok(None)));
    }
}
