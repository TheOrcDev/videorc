//! P1510: macOS's spelling for a text field's right-click menu
//! (`NSSpellChecker`, the checker AppKit's own fields and Chromium's macOS
//! spellchecker use), as `videorc_kit::input::text_menu::Spelling`.

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{class, msg_send};
use objc2_foundation::{NSArray, NSRange, NSString};

/// `NSNotFound`: `NSIntegerMax`.
const NOT_FOUND: usize = isize::MAX as usize;

pub struct MacSpelling;

impl videorc_kit::input::text_menu::Spelling for MacSpelling {
    fn check(&self, word: &str) -> Option<Vec<String>> {
        if word.trim().is_empty() {
            return None;
        }
        // SAFETY: AppKit's shared checker and its documented selectors with
        // an NSString, on the main thread (the menu is built while it draws).
        unsafe {
            let checker: Option<Retained<AnyObject>> =
                msg_send![class!(NSSpellChecker), sharedSpellChecker];
            let checker = checker?;
            let string = NSString::from_str(word);
            let misspelled: NSRange =
                msg_send![&*checker, checkSpellingOfString: &*string, startingAt: 0isize];
            if misspelled.location == NOT_FOUND || misspelled.length == 0 {
                return None;
            }
            let guesses: Option<Retained<NSArray<NSString>>> = msg_send![
                &*checker,
                guessesForWordRange: misspelled,
                inString: &*string,
                language: None::<&NSString>,
                inSpellDocumentWithTag: 0isize
            ];
            Some(
                guesses
                    .map(|guesses| guesses.iter().map(|guess| guess.to_string()).collect())
                    .unwrap_or_default(),
            )
        }
    }
}
