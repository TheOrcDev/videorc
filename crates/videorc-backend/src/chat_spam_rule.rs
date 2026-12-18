//! Videorc's own first-pass spam check for live chat (owner fix list item 12).
//!
//! Sidekick's co-host pass is the only other source of spam flags, and it
//! runs only while Sidekick is on and the AI answers. Viewer-bot ads ("Best
//! viewers with streamboo .com") land on a first chat in seconds, so this
//! check runs on every delivered message, locally, with no network and no
//! model. It only marks a message: a flag never removes anything; removal
//! stays the streamer's own action.
//!
//! A false mark costs more than a miss, so the check is narrow. Viewers asking
//! how to grow ("How do you get viewers?"), greeting the room ("hi to all the
//! followers and viewers!"), naming a site ("free on itch.io", "see you on
//! twitch.tv") or a technology (".NET", "dot net", ".app") are never spam. What
//! it marks:
//! - the name of a viewer-bot service seen in these ads, as a whole word, also
//!   spelled out ("s t r e a m b o o") or in lookalike letters (Cyrillic,
//!   fullwidth);
//! - an ad phrase ("best viewers", "cheap followers") beside a link written to
//!   dodge link filters ("name .com", "name dot com", "name(.)com");
//! - a selling phrase ("buy followers", "cheap viewers", "viewbot") beside a
//!   plain link.
//!
//! Every mark is sure enough (0.9) to show at every Sensitivity setting.

/// The confidence every mark carries (the Stream Manager's Sensitivity filter
/// reads it): above Relaxed's 0.85.
const CONFIDENCE: f64 = 0.9;

pub const REASON_VIEWER_BOT_AD: &str = "Viewer-bot ad, caught by Videorc's spam check";
pub const REASON_HIDDEN_LINK: &str = "Ad with a hidden link, caught by Videorc's spam check";

/// Viewer-bot services named in real chat ads, matched as whole words
/// ("streamboo", "streamboo.com", "@dogehype"; never "streambooth").
const SERVICE_NAMES: &[&str] = &["streamboo", "dogehype", "bigfollows"];

/// Phrases that sell viewers: an ad beside any link. Each word also matches
/// its plural ("viewer" matches "viewers"). Subs are left out: "buy subs on
/// twitch.tv" is how viewers support a streamer.
const SELLING_PHRASES: &[&[&str]] = &[
    &["cheap", "viewer"],
    &["cheap", "follower"],
    &["buy", "viewer"],
    &["buy", "follower"],
    &["free", "viewer"],
    &["free", "follower"],
    &["viewbot"],
    &["view", "bot"],
    &["viewer", "bot"],
    &["boost", "your", "stream"],
    &["boost", "your", "channel"],
    &["promote", "your", "stream"],
    &["promote", "your", "channel"],
];

/// Phrases a viewer says as often as an ad does ("How do you get viewers?",
/// "you have the best viewers"): an ad only beside a hidden link.
const GROWTH_PHRASES: &[&[&str]] = &[
    &["best", "viewer"],
    &["more", "viewer"],
    &["get", "viewer"],
    &["get", "follower"],
    &["real", "viewer"],
    &["follower", "and", "viewer"],
    &["viewer", "and", "follower"],
    &["grow", "your", "channel"],
    &["grow", "your", "stream"],
    &["become", "famous"],
];

/// Endings a link in these ads uses.
const TLDS: &[&str] = &[
    "com", "net", "org", "io", "co", "ru", "xyz", "shop", "store", "top", "live", "tv", "gg", "me",
    "biz", "info", "site", "online", "pro", "club", "app", "cc", "su", "fun", "vip", "icu",
];

/// Sites viewers name in normal chat, never a link an ad hides: the stream
/// platforms' own ("see you on twitch.tv", "on kick .com") and a search
/// ("ask google dot com"). Subdomains count too ("help.twitch.tv").
const KNOWN_SITES: &[(&str, &str)] = &[
    ("twitch", "tv"),
    ("youtube", "com"),
    ("kick", "com"),
    ("x", "com"),
    ("twitter", "com"),
    ("tiktok", "com"),
    ("facebook", "com"),
    ("instagram", "com"),
    ("discord", "com"),
    ("google", "com"),
];

/// Words that never name a site before a hidden ending ("the .net
/// framework", "in .NET", "the dot com bubble").
const NOT_A_SITE: &[&str] = &[
    "the", "a", "an", "in", "on", "at", "to", "for", "of", "and", "or", "with", "this", "that",
    "any", "some", "old", "big", "new", "my", "your", "his", "her", "their", "our", "its", "use",
    "using", "learn", "learning", "code", "coding",
];

/// What the check decided about one message.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SpamVerdict {
    pub reason: &'static str,
    pub confidence: f64,
}

/// A lookalike letter folded to the ASCII letter it imitates (Cyrillic and
/// Greek letters ads use to slip past filters). Input is lower case.
fn lookalike(c: char) -> char {
    match c {
        'а' | 'α' => 'a',
        'в' => 'b',
        'с' | 'ϲ' => 'c',
        'ԁ' => 'd',
        'е' | 'ё' | 'ε' => 'e',
        'һ' | 'н' => 'h',
        'і' | 'ї' | 'ι' => 'i',
        'ј' => 'j',
        'к' | 'κ' => 'k',
        'м' => 'm',
        'о' | 'ο' => 'o',
        'р' | 'ρ' => 'p',
        'ԛ' => 'q',
        'ѕ' => 's',
        'т' | 'τ' => 't',
        'υ' => 'u',
        'ν' => 'v',
        'ԝ' => 'w',
        'х' | 'χ' => 'x',
        'у' => 'y',
        other => other,
    }
}

/// Lower case with lookalikes folded: fullwidth forms to ASCII, the other
/// full stops to '.', zero-width marks dropped, Cyrillic and Greek lookalike
/// letters to the Latin ones.
fn fold(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        let c = match c {
            '\u{FF01}'..='\u{FF5E}' => char::from_u32(c as u32 - 0xFEE0).unwrap_or(c),
            '\u{3002}' | '\u{FF61}' | '\u{2024}' | '\u{FE52}' => '.',
            '\u{200B}'..='\u{200D}' | '\u{2060}' | '\u{FEFF}' => continue,
            other => other,
        };
        for lower in c.to_lowercase() {
            out.push(lookalike(lower));
        }
    }
    out
}

/// One piece of a message: a run of letters, digits and hyphens, or a single
/// other character. `spaced` says whitespace came right before it.
#[derive(Debug, Clone)]
struct Piece {
    text: String,
    spaced: bool,
}

impl Piece {
    fn is_word(&self) -> bool {
        self.text.chars().all(is_word_char)
    }

    fn is_single_letter(&self) -> bool {
        let mut chars = self.text.chars();
        matches!((chars.next(), chars.next()), (Some(c), None) if c.is_alphanumeric())
    }
}

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '-'
}

fn split_pieces(text: &str) -> Vec<Piece> {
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

/// A word spelled out a letter at a time ("s t r e a m b o o", "c o m"): three
/// or more single letters in a row become the one word.
fn join_spelled_out(pieces: Vec<Piece>) -> Vec<Piece> {
    let mut out: Vec<Piece> = Vec::with_capacity(pieces.len());
    let mut index = 0;
    while index < pieces.len() {
        let mut end = index;
        while end < pieces.len() && pieces[end].is_single_letter() {
            end += 1;
        }
        if end - index >= 3 {
            out.push(Piece {
                text: pieces[index..end].iter().map(|p| p.text.as_str()).collect(),
                spaced: pieces[index].spaced,
            });
            index = end;
        } else {
            out.push(pieces[index].clone());
            index += 1;
        }
    }
    out
}

fn pieces(text: &str) -> Vec<Piece> {
    join_spelled_out(split_pieces(&fold(text)))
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
    /// A plain link: `name.com`, `https://name.com/…`, `www.name.com`.
    plain: bool,
    /// A link written to dodge filters, after a real name: `name .com`,
    /// `name dot com`, `name(.)com`, `name [dot] com`.
    hidden: bool,
}

/// A word that can name a site before a hidden ending: three letters or more
/// and no everyday word ("in .NET", "the .net framework" name nothing).
fn names_a_site(piece: &Piece) -> bool {
    piece.is_word()
        && piece.text.chars().filter(|c| c.is_alphanumeric()).count() >= 3
        && !NOT_A_SITE.contains(&piece.text.as_str())
}

/// Every `name <separator> tld` in the message, plain or hidden.
fn links(pieces: &[Piece]) -> Links {
    let mut found = Links::default();
    for (index, piece) in pieces.iter().enumerate() {
        if !piece.is_word() || !piece.text.chars().any(char::is_alphanumeric) {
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
        if KNOWN_SITES.contains(&(piece.text.as_str(), tld.text.as_str())) {
            continue;
        }
        let bracketed = opener.is_some() || closer.is_some();
        if dot_word || bracketed || separator_spaced {
            // "name dot com", "name(.)com", "name .com", "name . com". A space
            // only after the dot ("it. me") is the end of a sentence.
            if names_a_site(piece) {
                found.hidden = true;
            }
        } else if !tld.spaced {
            found.plain = true;
        }
    }
    found
}

/// A viewer-bot service named as a whole word.
fn names_a_service(words: &[&str]) -> bool {
    words.iter().any(|word| SERVICE_NAMES.contains(word))
}

/// Classify one message.
pub fn classify(text: &str) -> Option<SpamVerdict> {
    let pieces = pieces(text);
    let words = words(&pieces);
    if words.is_empty() {
        return None;
    }
    let verdict = |reason| {
        Some(SpamVerdict {
            reason,
            confidence: CONFIDENCE,
        })
    };
    if names_a_service(&words) {
        return verdict(REASON_VIEWER_BOT_AD);
    }
    let links = links(&pieces);
    let selling = has_phrase(&words, SELLING_PHRASES);
    if links.hidden && (selling || has_phrase(&words, GROWTH_PHRASES)) {
        return verdict(REASON_HIDDEN_LINK);
    }
    if links.plain && selling {
        return verdict(REASON_VIEWER_BOT_AD);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reason(text: &str) -> Option<&'static str> {
        classify(text).map(|verdict| verdict.reason)
    }

    /// The ad from the owner's stream on 17 Dec, the shapes these ads take
    /// elsewhere, and the dodges the review named: spelled out, lookalike
    /// letters, fullwidth, other full stops.
    #[test]
    fn viewer_bot_ads_are_spam() {
        for text in [
            "Best viewers with streamboo .com",
            "Best viewers on streamboo dot com",
            "best viewers on streamboo(.)com",
            "streamboo [.] com",
            "STREAMBOO.COM best viewers",
            "Cheap viewers and followers at dogehype",
            "Wanna become famous? Buy followers, primes and viewers on bigfollows .com",
            "s t r e a m b o o dot com",
            "Best viewers with s t r e a m b o o . c o m",
            "ѕtrеаmbоо .com",
            "Best viewers with ѕtreamboo .com",
            "Best viewers with ｓｔｒｅａｍｂｏｏ．ｃｏｍ",
            "streamboo．com",
            "streamboo。com",
            "stream\u{200B}boo .com",
            "streamboo dot c o m",
            "@dogehype",
            "streamboo's viewers",
            "best viewers on twitch.tv with streamboo .com",
        ] {
            assert_eq!(reason(text), Some(REASON_VIEWER_BOT_AD), "{text:?}");
        }
    }

    #[test]
    fn an_ad_phrase_beside_a_hidden_link_is_spam() {
        for text in [
            "Hello! Cheap viewers on viewz .shop",
            "best viewers at goodviews . store",
            "Best viewers on boostly dоt com",
            "get viewers fast at growthy{.}io",
            "buy followers at shopname [dot] net",
        ] {
            assert_eq!(reason(text), Some(REASON_HIDDEN_LINK), "{text:?}");
        }
    }

    #[test]
    fn a_selling_phrase_beside_a_plain_link_is_spam() {
        for text in [
            "Buy viewers: https://cheapviews.example.com",
            "free followers here: growfast.xyz",
            "viewbot for your channel, viewzz.shop",
            // An invite is a link like any other.
            "Cheap viewers and followers, join discord.gg/abcd",
        ] {
            assert_eq!(reason(text), Some(REASON_VIEWER_BOT_AD), "{text:?}");
        }
    }

    #[test]
    fn every_mark_shows_at_every_sensitivity() {
        let verdict = classify("Best viewers with streamboo .com").expect("spam");
        assert!(verdict.confidence >= 0.85, "{verdict:?}");
    }

    /// Normal chat, including every false mark the review found: growth
    /// questions, greetings, technologies, sites named in passing, praise
    /// beside a link, and a name that only starts like a service.
    #[test]
    fn normal_chat_is_never_flagged() {
        for text in [
            // Growth questions and greetings, never an ad on their own.
            "How do you get viewers?",
            "how did you grow your channel so fast?",
            "any tips to get followers?",
            "hi to all the followers and viewers!",
            "you need real viewers not bots",
            "Buy followers and viewers here",
            "You have the best viewers",
            "this chat has the best viewers <3",
            "How many viewers do you have?",
            "thanks for the follow, more viewers soon hopefully",
            // Technologies and domains talked about.
            "I code in .NET mostly",
            "the .net framework is free now",
            "learning dot net, any free course?",
            "I use dot net at work",
            "is the new .app domain worth it",
            "remember the dot com bubble",
            "my dot com days were fun",
            // Sites named in passing, with "free" or "view" nearby.
            "the game is free on itch.io",
            "socket.io is free and great",
            "free portfolio hosting on github.io",
            "see you on twitch.tv",
            "Great view from here, check imgur.com/abc",
            "got it at store.steampowered.com, free weekend",
            "I found you on youtube.com",
            "the docs at github.com are great",
            "go to videorc.com to get the app",
            "I bought it on amazon.com last week",
            "hello from twitch.tv chat",
            // Praise or growth beside a link.
            "best viewers ever on this channel, see you on twitch.tv",
            "more viewers than yesterday! twitch.tv/orc rising",
            "go to videorc.com to get more viewers lol",
            // Subs and bots talked about beside the platforms' own sites.
            "just buy subs on twitch.tv/orc to support him",
            "cheap subs with prime on twitch.tv",
            "on kick .com, he gets more viewers",
            "my brother's stream is on kick .com, he gets more viewers there",
            "how to get viewers? ask google dot com lol",
            "ask google dot com",
            "viewer bots are banned, see help.twitch.tv",
            "buy followers and you get banned, read twitch.tv/p/legal",
            "Free followers? lol no. see you on twitch.tv",
            "buy viewers? see www.youtube.com for the rules",
            "join our discord",
            "join our discord, link in the panel below",
            // A word that only starts like a service.
            "lol streambooth",
            "upstream boost is real",
            // Sentences and noise.
            "best stream ever!",
            "wow. me too",
            "ok. live now?",
            "lol it. com",
            "I am a b c fan",
            "first time here, love the stream",
            "",
            "!!!",
        ] {
            assert_eq!(classify(text), None, "{text:?}");
        }
    }

    #[test]
    fn folding_and_spelled_out_words_read_as_the_ascii_word() {
        assert_eq!(fold("ѕtrеаmbоо"), "streamboo");
        assert_eq!(fold("ＳＴＲＥＡＭ．ＣＯＭ"), "stream.com");
        let joined = pieces("s t r e a m b o o . c o m");
        let texts: Vec<&str> = joined.iter().map(|piece| piece.text.as_str()).collect();
        assert_eq!(texts, ["streamboo", ".", "com"]);
        // Two single letters stay apart: "a b" is no word.
        let texts: Vec<String> = pieces("a b").into_iter().map(|p| p.text).collect();
        assert_eq!(texts, ["a", "b"]);
    }

    #[test]
    fn pieces_keep_the_spacing_that_tells_a_hidden_link_from_a_sentence() {
        let found = links(&pieces("goodviews .com"));
        assert!(found.hidden && !found.plain);
        let found = links(&pieces("goodviews.com"));
        assert!(found.plain && !found.hidden);
        assert_eq!(links(&pieces("so. me")), Links::default());
        assert!(links(&pieces("www.example.org/path")).plain);
        // The platforms' own sites are no link, plain or hidden.
        assert_eq!(links(&pieces("twitch.tv/orc")), Links::default());
        assert_eq!(links(&pieces("help.twitch.tv")), Links::default());
        assert_eq!(links(&pieces("www.youtube.com")), Links::default());
        assert_eq!(links(&pieces("kick .com")), Links::default());
        assert_eq!(links(&pieces("google dot com")), Links::default());
        // A technology is no hidden link: the word before names nothing.
        assert_eq!(links(&pieces("in .net")), Links::default());
        assert_eq!(links(&pieces("the .app domain")), Links::default());
    }
}
