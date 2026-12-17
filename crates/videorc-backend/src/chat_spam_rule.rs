//! Videorc's own first-pass spam check for live chat (owner fix list item 12).
//!
//! Sidekick's co-host pass is the only other source of spam flags, and it
//! runs only while Sidekick is on and the AI answers. Viewer-bot ads ("Best
//! viewers with streamboo .com") land on a first chat in seconds, so this
//! check runs on every delivered message, locally, with no network and no
//! model. It only marks a message: a flag never removes anything; removal
//! stays the streamer's own action.
//!
//! The check is deliberately narrow. A site named in passing ("I found you
//! on youtube.com") or praise ("best stream", "you have the best viewers")
//! is never spam on its own. What it catches:
//! - the names of viewer-bot services seen in these ads,
//! - ad phrases ("cheap viewers", "buy followers") with a link, or alone as
//!   a first chat,
//! - a link written to dodge link filters ("name .com", "name dot com",
//!   "name(.)com") with an ad word or as a first chat,
//! - a first chat that is a plain link plus an ad word.

/// The confidence a flag carries (the Stream Manager's Sensitivity filter
/// reads it): a named service or an ad with a link shows at every setting;
/// the softer patterns hide under Relaxed (0.85).
const CONFIDENCE_SURE: f64 = 0.9;
const CONFIDENCE_FIRST_CHAT_AD: f64 = 0.75;
const CONFIDENCE_HIDDEN_LINK: f64 = 0.7;
const CONFIDENCE_FIRST_CHAT_LINK: f64 = 0.65;

pub const REASON_VIEWER_BOT_AD: &str = "Viewer-bot ad, caught by Videorc's spam check";
pub const REASON_HIDDEN_LINK: &str = "Hidden link, caught by Videorc's spam check";
pub const REASON_FIRST_CHAT_LINK: &str = "Ad link in a first chat, caught by Videorc's spam check";

/// Viewer-bot services named in real chat ads. A word that contains one is
/// enough ("streamboo.com", "dogehype").
const SERVICE_NAMES: &[&str] = &["streamboo", "dogehype", "bigfollows"];

/// Ad phrases that are an ad wherever they appear: alone in a first chat they
/// flag. Each word also matches its plural ("viewer" matches "viewers").
const STRONG_AD_PHRASES: &[&[&str]] = &[
    &["cheap", "viewer"],
    &["cheap", "follower"],
    &["cheap", "sub"],
    &["cheap", "subscriber"],
    &["buy", "viewer"],
    &["buy", "follower"],
    &["buy", "sub"],
    &["buy", "subscriber"],
    &["free", "viewer"],
    &["free", "follower"],
    &["get", "viewer"],
    &["get", "follower"],
    &["real", "viewer"],
    &["follower", "and", "viewer"],
    &["viewer", "and", "follower"],
    &["boost", "your", "stream"],
    &["boost", "your", "channel"],
    &["promote", "your", "stream"],
    &["promote", "your", "channel"],
    &["grow", "your", "channel"],
    &["grow", "your", "stream"],
    &["wanna", "become", "famous"],
    &["want", "to", "become", "famous"],
    &["viewbot"],
    &["view", "bot"],
    &["viewer", "bot"],
];

/// Phrases that are praise as often as an ad ("you have the best viewers"):
/// they flag only beside a link.
const WEAK_AD_PHRASES: &[&[&str]] = &[&["best", "viewer"], &["more", "viewer"]];

/// Words that make a link (or a hidden one) read as an ad.
const PROMO_WORDS: &[&str] = &[
    "viewer",
    "follower",
    "sub",
    "subscriber",
    "view",
    "promo",
    "promote",
    "promotion",
    "boost",
    "cheap",
    "buy",
    "free",
    "grow",
    "famous",
    "discount",
    "offer",
];

/// Endings a link in these ads uses.
const TLDS: &[&str] = &[
    "com", "net", "org", "io", "co", "ru", "xyz", "shop", "store", "top", "live", "tv", "gg", "me",
    "biz", "info", "site", "online", "pro", "club", "app", "cc", "su", "fun", "vip", "icu",
];

/// Words that never name a site before "dot com" ("the dot com bubble").
const NOT_A_SITE: &[&str] = &[
    "the", "a", "an", "this", "that", "any", "some", "old", "big", "my", "your", "his", "her",
    "their", "our", "its",
];

/// What the check decided about one message.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SpamVerdict {
    pub reason: &'static str,
    pub confidence: f64,
}

/// One piece of a message: a run of letters, digits and hyphens, or a single
/// other character. `spaced` says whitespace came right before it.
#[derive(Debug)]
struct Piece {
    text: String,
    spaced: bool,
}

impl Piece {
    fn is_word(&self) -> bool {
        self.text.chars().all(is_word_char)
    }
}

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '-'
}

fn pieces(text: &str) -> Vec<Piece> {
    let mut out: Vec<Piece> = Vec::new();
    let mut spaced = false;
    let mut word = String::new();
    let mut word_spaced = false;
    for c in text.chars() {
        if is_word_char(c) {
            if word.is_empty() {
                word_spaced = spaced;
            }
            word.push(c);
            spaced = false;
            continue;
        }
        if !word.is_empty() {
            out.push(Piece {
                text: std::mem::take(&mut word),
                spaced: word_spaced,
            });
        }
        if c.is_whitespace() {
            spaced = true;
        } else {
            out.push(Piece {
                text: c.to_string(),
                spaced,
            });
            spaced = false;
        }
    }
    if !word.is_empty() {
        out.push(Piece {
            text: word,
            spaced: word_spaced,
        });
    }
    out
}

/// The words alone, for the phrase checks.
fn words(pieces: &[Piece]) -> Vec<&str> {
    pieces
        .iter()
        .filter(|piece| piece.is_word())
        .map(|piece| piece.text.trim_matches('-'))
        .filter(|word| !word.is_empty())
        .collect()
}

/// `word` is `wanted` or its plural.
fn word_matches(word: &str, wanted: &str) -> bool {
    word == wanted || word.strip_suffix('s') == Some(wanted)
}

fn has_phrase(words: &[&str], phrases: &[&[&str]]) -> bool {
    phrases.iter().any(|phrase| {
        words.windows(phrase.len()).any(|window| {
            window
                .iter()
                .zip(phrase.iter())
                .all(|(word, wanted)| word_matches(word, wanted))
        })
    })
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct Links {
    /// A plain link: `name.com`, `https://…`, `www.…`.
    plain: bool,
    /// A link written to dodge filters: `name .com`, `name dot com`,
    /// `name(.)com`, `name [dot] com`.
    hidden: bool,
}

fn is_site_word(piece: &Piece) -> bool {
    piece.is_word() && piece.text.chars().any(char::is_alphanumeric)
}

/// Every `name <separator> tld` in the message, plain or hidden.
fn links(pieces: &[Piece]) -> Links {
    let mut found = Links::default();
    for (index, piece) in pieces.iter().enumerate() {
        if piece.is_word() && matches!(piece.text.as_str(), "http" | "https" | "www") {
            let next = pieces.get(index + 1).map(|next| next.text.as_str());
            if matches!(next, Some(":" | ".")) {
                found.plain = true;
            }
        }
        if !is_site_word(piece) {
            continue;
        }
        let mut cursor = index + 1;
        let opener = pieces
            .get(cursor)
            .filter(|next| matches!(next.text.as_str(), "(" | "[" | "{"));
        if opener.is_some() {
            cursor += 1;
        }
        let Some(separator) = pieces.get(cursor) else {
            continue;
        };
        let dot_word = separator.text == "dot";
        if separator.text != "." && !dot_word {
            continue;
        }
        let separator_spaced = separator.spaced;
        cursor += 1;
        let closer = pieces
            .get(cursor)
            .filter(|next| matches!(next.text.as_str(), ")" | "]" | "}"));
        if closer.is_some() {
            cursor += 1;
        }
        let Some(tld) = pieces.get(cursor) else {
            continue;
        };
        if !tld.is_word() || !TLDS.contains(&tld.text.as_str()) {
            continue;
        }
        let bracketed = opener.is_some() || closer.is_some();
        if dot_word {
            // "name dot com": a word written out, so spaces are expected.
            if !NOT_A_SITE.contains(&piece.text.as_str()) && piece.text.chars().count() >= 3 {
                found.hidden = true;
            }
        } else if bracketed || separator_spaced {
            // "name(.)com", "name .com", "name . com". A space only after the
            // dot ("it. me") is the end of a sentence, never a link.
            found.hidden = true;
        } else if !tld.spaced {
            found.plain = true;
        }
    }
    found
}

/// A named viewer-bot service in any word ("streamboo.com", "@dogehype").
fn names_a_service(text: &str) -> bool {
    text.split_whitespace().any(|chunk| {
        let letters: String = chunk.chars().filter(|c| c.is_alphanumeric()).collect();
        SERVICE_NAMES.iter().any(|name| letters.contains(name))
    })
}

/// Classify one message. `first_chat` is the author's first message in the
/// channel (the row's "First chat" badge).
pub fn classify(text: &str, first_chat: bool) -> Option<SpamVerdict> {
    let lower = text.to_lowercase();
    let pieces = pieces(&lower);
    let words = words(&pieces);
    if words.is_empty() {
        return None;
    }
    let links = links(&pieces);
    let any_link = links.plain || links.hidden;
    let strong_ad = has_phrase(&words, STRONG_AD_PHRASES);
    let weak_ad = has_phrase(&words, WEAK_AD_PHRASES);
    let promo = words
        .iter()
        .any(|word| PROMO_WORDS.iter().any(|promo| word_matches(word, promo)));

    let verdict = |reason, confidence| Some(SpamVerdict { reason, confidence });
    if names_a_service(&lower) {
        return verdict(REASON_VIEWER_BOT_AD, CONFIDENCE_SURE);
    }
    if (strong_ad || weak_ad) && any_link {
        return verdict(REASON_VIEWER_BOT_AD, CONFIDENCE_SURE);
    }
    if strong_ad && first_chat {
        return verdict(REASON_VIEWER_BOT_AD, CONFIDENCE_FIRST_CHAT_AD);
    }
    if links.hidden && (promo || first_chat) {
        return verdict(REASON_HIDDEN_LINK, CONFIDENCE_HIDDEN_LINK);
    }
    if links.plain && promo && first_chat {
        return verdict(REASON_FIRST_CHAT_LINK, CONFIDENCE_FIRST_CHAT_LINK);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reason(text: &str, first_chat: bool) -> Option<&'static str> {
        classify(text, first_chat).map(|verdict| verdict.reason)
    }

    /// The ad from the owner's stream on 17 Dec, and the shapes these ads
    /// take in other channels.
    #[test]
    fn viewer_bot_ads_are_spam() {
        for (text, first_chat) in [
            ("Best viewers with streamboo .com", true),
            ("Best viewers with streamboo .com", false),
            ("Best viewers on streamboo dot com", false),
            ("best viewers on streamboo(.)com", false),
            ("Cheap viewers and followers at dogehype", false),
            (
                "Wanna become famous? Buy followers, primes and viewers on bigfollows .com",
                false,
            ),
            ("Hello! Cheap viewers on viewz .shop", false),
            ("Buy followers and viewers here", true),
            ("Promote your stream today, real viewers guaranteed", true),
            ("best viewers at goodviews . store", false),
            ("Get viewers: https://cheapviews.example.com", false),
            ("STREAMBOO.COM best viewers", false),
        ] {
            assert_eq!(
                reason(text, first_chat),
                Some(REASON_VIEWER_BOT_AD),
                "{text:?} (first chat: {first_chat})"
            );
        }
    }

    #[test]
    fn the_owners_sample_is_sure_enough_for_every_sensitivity() {
        let verdict = classify("Best viewers with streamboo .com", true).expect("spam");
        assert!(verdict.confidence >= 0.85, "{verdict:?}");
    }

    #[test]
    fn hidden_links_are_spam_with_an_ad_word_or_as_a_first_chat() {
        for text in [
            "check mysite dot com for free stuff",
            "promo at shopname [dot] net",
            "grow fast with growthy{.}io",
        ] {
            assert_eq!(reason(text, false), Some(REASON_HIDDEN_LINK), "{text:?}");
        }
        assert_eq!(
            reason("hey come to mysite .com", true),
            Some(REASON_HIDDEN_LINK)
        );
        // Not a first chat and no ad word: only a mark-worthy pattern, so it
        // stays quiet.
        assert_eq!(reason("hey come to mysite .com", false), None);
    }

    #[test]
    fn a_first_chat_that_is_a_link_and_an_ad_is_spam() {
        assert_eq!(
            reason("free giveaway at growfast.xyz", true),
            Some(REASON_FIRST_CHAT_LINK)
        );
        assert_eq!(reason("free giveaway at growfast.xyz", false), None);
        // An ad phrase with a link is an ad, first chat or not.
        assert_eq!(
            reason("free followers here: growfast.xyz", false),
            Some(REASON_VIEWER_BOT_AD)
        );
    }

    /// Normal chat: a site named in passing, praise, sentences, a stream
    /// talking about its own viewers. None of it is spam.
    #[test]
    fn normal_chat_is_never_flagged() {
        for (text, first_chat) in [
            ("best stream ever!", true),
            ("best stream ever!", false),
            ("You have the best viewers", true),
            ("this chat has the best viewers <3", false),
            ("I found you on youtube.com", true),
            ("the docs at github.com are great", true),
            ("go to videorc.com to get the app", false),
            ("I bought it on amazon.com last week", true),
            ("wow. me too", true),
            ("ok. live now?", true),
            ("lol it. com", true),
            ("remember the dot com bubble", true),
            ("my dot com days were fun", false),
            ("How many viewers do you have?", true),
            ("thanks for the follow, more viewers soon hopefully", false),
            ("upstream boost is real", false),
            ("", true),
            ("!!!", true),
            ("first time here, love the stream", true),
            ("hello from twitch.tv chat", true),
        ] {
            assert_eq!(
                classify(text, first_chat),
                None,
                "{text:?} (first chat: {first_chat})"
            );
        }
    }

    #[test]
    fn pieces_keep_the_spacing_that_tells_a_hidden_link_from_a_sentence() {
        let found = links(&pieces("streamboo .com"));
        assert!(found.hidden && !found.plain);
        let found = links(&pieces("streamboo.com"));
        assert!(found.plain && !found.hidden);
        let found = links(&pieces("so. me"));
        assert_eq!(found, Links::default());
        let found = links(&pieces("www.example.org/path"));
        assert!(found.plain);
    }
}
