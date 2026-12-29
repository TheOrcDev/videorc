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
/// Measured on macOS 15 (2026-12-29): a look answers "not found", and only
/// saving answers this. Whichever comes, there
/// is no entry of it, so nothing is saved, nothing is left, and a key lasts
/// until Videorc closes.
const NO_IDENTITY: i32 = -34018;

pub struct Keychain;

/// The keychain, or why it can't be opened now. A build without Videorc's
/// identity usually gets it as well and is refused at its first save.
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

/// No entry here, or no place where this build could ever have made one.
fn nothing_there(code: i32) -> bool {
    code == NOT_FOUND || code == NO_IDENTITY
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
            Err(error) if nothing_there(error.code()) => Ok(None),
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
            Err(error) if nothing_there(error.code()) => Ok(()),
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
    /// that has no identity: a save is refused, nothing is left, nothing asks.
    /// The codes are in the message, because only a Mac knows them.
    #[test]
    fn a_build_without_videorcs_identity_keeps_nothing() {
        const TEST: &str = "ai.key.test-invented";
        let code = |answer: Result<(), Error>| answer.map_or_else(|error| error.code(), |()| 0);
        let looked = code(generic_password(place(TEST)).map(drop));
        let mut keychain = Keychain;
        let saved = keychain.write(TEST, "invented, never a key");
        let read = keychain.read(TEST);
        let removed = keychain.remove(TEST);
        let after = code(generic_password(place(TEST)).map(drop));
        let answers = format!(
            "looked {looked}, saved {saved:?}, read {read:?}, removed {removed:?}, after {after}"
        );
        eprintln!("the Mac's keychain without an identity: {answers}");
        assert_eq!(saved, Err(refused(NO_IDENTITY)), "{answers}");
        assert_eq!(read, Ok(None), "{answers}");
        assert_eq!(removed, Ok(()), "{answers}");
        assert!(open().is_ok(), "{answers}");
    }
}
