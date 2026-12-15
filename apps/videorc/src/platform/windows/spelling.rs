//! P1510 (#3076): Windows's spelling for a text field's right-click menu,
//! as `videorc_kit::input::text_menu::Spelling`. It asks the Windows Spell
//! Checking API (`ISpellCheckerFactory` / `ISpellChecker`), the checker
//! Chromium's Windows spellchecker, and so Electron's menu, uses, in the
//! user's languages (Settings → Time & language → Language & region) that
//! have a Windows dictionary.
//!
//! The checkers open on the first right-click, on the main thread, and stay
//! open. They hold a COM reference of their own on that thread
//! ([`Checkers`]): the kit keeps the provider in a GPUI global, and GPUI
//! drops its globals after `WindowsPlatform::drop` has already called
//! `OleUninitialize`, so without it the checkers would be released after the
//! apartment closed. Without a dictionary for any of the user's languages
//! there is no spelling, and the menu shows only the edit rows, as before.

use std::cell::OnceCell;

use windows::System::UserProfile::GlobalizationPreferences;
use windows::Win32::Globalization::{
    CORRECTIVE_ACTION_GET_SUGGESTIONS, CORRECTIVE_ACTION_REPLACE, IEnumSpellingError,
    ISpellChecker, ISpellCheckerFactory, ISpellingError, SpellCheckerFactory,
};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
    CoTaskMemFree, CoUninitialize, IEnumString,
};
use windows::core::{HSTRING, PWSTR};
use windows_sys::Win32::Globalization::{
    GetUserDefaultLocaleName, GetUserPreferredUILanguages, MUI_LANGUAGE_NAME,
};

/// At most this many dictionaries: Electron's menu checks the first few of
/// the user's languages, and each one costs a lookup per right-click.
const MAX_LANGUAGES: usize = 3;

pub struct WindowsSpelling {
    checkers: OnceCell<Checkers>,
}

/// The open checkers and the COM reference that keeps their apartment open.
/// `CoInitializeEx` on a thread that's already initialised (GPUI's
/// `OleInitialize`) answers S_FALSE and still counts, so `Drop` releases the
/// checkers first and then gives that reference back, wherever GPUI's own
/// `OleUninitialize` fell.
struct Checkers {
    list: Vec<ISpellChecker>,
    /// This thread's COM reference is ours to give back (S_OK or S_FALSE);
    /// false when the thread is in another apartment (RPC_E_CHANGED_MODE),
    /// where COM is usable but the reference isn't ours.
    com: bool,
}

impl Checkers {
    fn open() -> Self {
        // SAFETY: on the thread that will use and drop the checkers (the main
        // thread); balanced by `Drop`.
        let com = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok();
        Checkers {
            list: open_checkers(),
            com,
        }
    }
}

impl Drop for Checkers {
    fn drop(&mut self) {
        // Every `ISpellChecker` released while the apartment is still open.
        self.list.clear();
        if self.com {
            // SAFETY: gives back the reference `open` took, on the same thread.
            unsafe { CoUninitialize() };
        }
    }
}

impl WindowsSpelling {
    pub fn new() -> Self {
        WindowsSpelling {
            checkers: OnceCell::new(),
        }
    }
}

impl videorc_kit::input::text_menu::Spelling for WindowsSpelling {
    fn check(&self, word: &str) -> Option<Vec<String>> {
        let word = word.trim();
        if word.is_empty() {
            return None;
        }
        let checkers = &self.checkers.get_or_init(Checkers::open).list;
        if checkers.is_empty() {
            return None;
        }
        let word = HSTRING::from(word);
        let verdicts = checkers
            .iter()
            .map(|checker| check_one(checker, &word))
            .collect();
        merge_verdicts(verdicts)
    }
}

/// What one language says of a word: `None` when it's spelled right (or the
/// checker couldn't answer), else its guesses, possibly none.
type Verdict = Option<Vec<String>>;

/// A word is misspelled only when every language flags it (a word that's
/// right in one of the user's languages isn't marked), with the languages'
/// guesses in order and without repeats. The kit's menu shows the first five.
fn merge_verdicts(verdicts: Vec<Verdict>) -> Option<Vec<String>> {
    if verdicts.is_empty() {
        return None;
    }
    let mut guesses: Vec<String> = Vec::new();
    for verdict in verdicts {
        for guess in verdict? {
            if !guesses.contains(&guess) {
                guesses.push(guess);
            }
        }
    }
    Some(guesses)
}

fn check_one(checker: &ISpellChecker, word: &HSTRING) -> Verdict {
    // SAFETY: COM calls on the thread the checker was made on (the main
    // thread); every string the API hands back is freed once, by `take`.
    unsafe {
        let errors: IEnumSpellingError = checker.Check(word).ok()?;
        let mut error: Option<ISpellingError> = None;
        // S_OK with an error, S_FALSE (and no error) at the end.
        if errors.Next(&mut error).is_err() {
            return None;
        }
        let error = error?;
        let action = error.CorrectiveAction().ok()?;
        if action == CORRECTIVE_ACTION_REPLACE {
            return Some(
                error
                    .Replacement()
                    .ok()
                    .and_then(|text| take(text))
                    .into_iter()
                    .collect(),
            );
        }
        if action != CORRECTIVE_ACTION_GET_SUGGESTIONS {
            // DELETE (a repeated word) or NONE: nothing a single word's
            // menu could offer.
            return None;
        }
        let Ok(suggestions) = checker.Suggest(word) else {
            return Some(Vec::new());
        };
        Some(strings(&suggestions))
    }
}

/// Every string an `IEnumString` lists.
unsafe fn strings(list: &IEnumString) -> Vec<String> {
    let mut out = Vec::new();
    loop {
        let mut item = [PWSTR::null()];
        let mut fetched = 0u32;
        // SAFETY: one slot, filled by the enumerator and freed by `take`.
        let hr = unsafe { list.Next(&mut item, Some(&mut fetched)) };
        if hr.is_err() || fetched == 0 {
            break;
        }
        // SAFETY: the enumerator's string, handed over to us.
        if let Some(text) = unsafe { take(item[0]) } {
            out.push(text);
        }
    }
    out
}

/// A string the API allocated with `CoTaskMemAlloc`, read and freed.
///
/// # Safety
/// `text` is null or a NUL-terminated string the caller owns, allocated with
/// `CoTaskMemAlloc` and used nowhere after this call.
unsafe fn take(text: PWSTR) -> Option<String> {
    if text.is_null() {
        return None;
    }
    // SAFETY: the caller's promise above; freed once here.
    unsafe {
        let value = text.to_string().ok();
        CoTaskMemFree(Some(text.0 as *const _));
        value.filter(|value| !value.is_empty())
    }
}

/// One checker per user language with a Windows dictionary, in the user's
/// order, at most [`MAX_LANGUAGES`].
fn open_checkers() -> Vec<ISpellChecker> {
    // SAFETY: COM is initialised on this thread (GPUI's `OleInitialize`,
    // and `Checkers::open`'s own reference).
    let factory: ISpellCheckerFactory =
        match unsafe { CoCreateInstance(&SpellCheckerFactory, None, CLSCTX_INPROC_SERVER) } {
            Ok(factory) => factory,
            Err(error) => {
                eprintln!("[videorc-app] spelling: no Windows spell checker ({error})");
                return Vec::new();
            }
        };
    let mut checkers = Vec::new();
    for tag in spelling_languages(user_languages()) {
        if checkers.len() == MAX_LANGUAGES {
            break;
        }
        let tag = HSTRING::from(tag.as_str());
        // SAFETY: as above; `tag` outlives both calls.
        let supported = unsafe { factory.IsSupported(&tag) }.is_ok_and(|yes| yes.as_bool());
        if !supported {
            continue;
        }
        if let Ok(checker) = unsafe { factory.CreateSpellChecker(&tag) } {
            checkers.push(checker);
        }
    }
    if checkers.is_empty() {
        eprintln!("[videorc-app] spelling: no Windows dictionary for the user's languages");
    }
    checkers
}

/// The tags to try, in order, without repeats (case ignored, as BCP 47
/// does).
fn spelling_languages(candidates: Vec<String>) -> Vec<String> {
    let mut tags: Vec<String> = Vec::new();
    for tag in candidates {
        let tag = tag.trim().to_string();
        if tag.is_empty() || tags.iter().any(|seen| seen.eq_ignore_ascii_case(&tag)) {
            continue;
        }
        tags.push(tag);
    }
    tags
}

/// Settings' Preferred languages (Time & language → Language & region),
/// which include languages added for typing and spelling only; then the
/// display languages and the user locale, in case that list can't be read.
fn user_languages() -> Vec<String> {
    let mut out = preferred_languages();
    out.extend(preferred_ui_languages());
    let mut name = [0u16; 85];
    // SAFETY: the buffer and its length in UTF-16 units are ours.
    let len = unsafe { GetUserDefaultLocaleName(name.as_mut_ptr(), name.len() as i32) };
    if len > 1 {
        out.push(String::from_utf16_lossy(&name[..len as usize - 1]));
    }
    out
}

/// WinRT's `GlobalizationPreferences.Languages`: the user's Preferred
/// languages as BCP 47 tags, most preferred first.
fn preferred_languages() -> Vec<String> {
    let Ok(list) = GlobalizationPreferences::Languages() else {
        return Vec::new();
    };
    let count = list.Size().unwrap_or(0);
    (0..count)
        .filter_map(|index| list.GetAt(index).ok())
        .map(|tag| tag.to_string())
        .collect()
}

/// `GetUserPreferredUILanguages`: the user's display languages as BCP 47
/// names, most preferred first. Languages without a display language pack
/// aren't in it.
fn preferred_ui_languages() -> Vec<String> {
    let mut count = 0u32;
    let mut len = 0u32;
    // SAFETY: the first call only sizes the buffer.
    let sized = unsafe {
        GetUserPreferredUILanguages(
            MUI_LANGUAGE_NAME,
            &mut count,
            std::ptr::null_mut(),
            &mut len,
        )
    };
    if sized == 0 || len == 0 {
        return Vec::new();
    }
    let mut buffer = vec![0u16; len as usize];
    // SAFETY: `buffer` holds `len` UTF-16 units, as the first call asked.
    let filled = unsafe {
        GetUserPreferredUILanguages(MUI_LANGUAGE_NAME, &mut count, buffer.as_mut_ptr(), &mut len)
    };
    if filled == 0 {
        return Vec::new();
    }
    multi_sz(&buffer)
}

/// A double-NUL-terminated list of strings.
fn multi_sz(buffer: &[u16]) -> Vec<String> {
    buffer
        .split(|unit| *unit == 0)
        .take_while(|part| !part.is_empty())
        .map(String::from_utf16_lossy)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn guesses(words: &[&str]) -> Verdict {
        Some(words.iter().map(|word| word.to_string()).collect())
    }

    #[test]
    fn a_word_right_in_any_language_is_not_misspelled() {
        assert_eq!(merge_verdicts(Vec::new()), None);
        assert_eq!(merge_verdicts(vec![None]), None);
        assert_eq!(merge_verdicts(vec![guesses(&["receive"]), None]), None);
    }

    #[test]
    fn guesses_follow_the_languages_order_without_repeats() {
        assert_eq!(
            merge_verdicts(vec![
                guesses(&["colour", "color"]),
                guesses(&["color", "coloured"])
            ]),
            guesses(&["colour", "color", "coloured"])
        );
        // Flagged with no guesses: the menu says "No Guesses Found".
        assert_eq!(merge_verdicts(vec![guesses(&[])]), guesses(&[]));
    }

    #[test]
    fn languages_keep_the_users_order_once_each() {
        assert_eq!(
            spelling_languages(vec![
                "en-GB".into(),
                "fr-FR".into(),
                " ".into(),
                "en-gb".into(),
                "en-US".into(),
            ]),
            vec!["en-GB", "fr-FR", "en-US"]
        );
    }

    #[test]
    fn a_multi_sz_list_reads_up_to_its_double_nul() {
        let wide: Vec<u16> = "en-US\0fr-FR\0\0".encode_utf16().collect();
        assert_eq!(multi_sz(&wide), vec!["en-US", "fr-FR"]);
        assert!(multi_sz(&[0, 0]).is_empty());
    }

    /// The real checker, where Windows has an English dictionary (every
    /// Windows 11 install with English in its language list).
    #[test]
    #[ignore = "needs a Windows English dictionary; run by hand"]
    fn the_windows_checker_flags_recieve_and_offers_receive() {
        use videorc_kit::input::text_menu::Spelling;
        // GPUI's order: the platform initialises COM (`OleInitialize`) ...
        // SAFETY: this test thread's own COM, given back below.
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }
            .ok()
            .expect("COM on the test thread");
        let spelling = WindowsSpelling::new();
        assert_eq!(spelling.check("receive"), None);
        let guesses = spelling.check("recieve").expect("recieve is misspelled");
        assert!(
            guesses.iter().any(|guess| guess == "receive"),
            "{guesses:?}"
        );
        // ... then `WindowsPlatform::drop` uninitialises it before the
        // globals (and so this provider) drop. The checkers' own reference
        // keeps the apartment open until they're released.
        // SAFETY: gives back the reference taken above, on this thread.
        unsafe { CoUninitialize() };
        drop(spelling);
    }

    /// Settings' Preferred languages read from a desktop app (no package
    /// identity), and the user locale's language is among the tags tried.
    #[test]
    #[ignore = "reads this PC's language settings; run by hand"]
    fn the_preferred_languages_read_on_this_pc() {
        let preferred = preferred_languages();
        assert!(!preferred.is_empty(), "no Preferred languages");
        let tags = spelling_languages(user_languages());
        eprintln!("preferred {preferred:?}, tried {tags:?}");
        assert_eq!(tags.first(), preferred.first());
    }

    /// No checker is opened before the first right-click, so a provider
    /// that was never used takes no COM reference and gives none back.
    #[test]
    fn an_unused_provider_opens_nothing() {
        let spelling = WindowsSpelling::new();
        assert!(spelling.checkers.get().is_none());
        drop(spelling);
    }
}
