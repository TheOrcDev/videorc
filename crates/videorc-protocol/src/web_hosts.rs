//! Videorc's own web hosts, and when the second one is used (W105).
//!
//! Some networks block `videorc.com` by name. `videorc.app` is the same
//! site from the same deploy, so the app may use it instead. The list is
//! fixed here: a host never comes from a reply, a redirect or a setting, and
//! an account token goes to these two and nowhere else.
//!
//! The second host is used only when the first cannot be reached. A host
//! that answers badly (a certificate for another name, a 401, a 500) was
//! reached, and the app stays with it.

use std::error::Error;
use std::io::ErrorKind;

/// The hosts, in the order they are tried. `www` matters: the bare names
/// redirect, and a bearer token does not survive a redirect to another host.
///
/// The account's requests keep to this order, so nothing changes for people
/// who are signed in and can reach the first host.
pub const WEB_ORIGINS: [&str; 2] = ["https://www.videorc.com", "https://www.videorc.app"];

/// The same hosts for updates, What's new and downloads, which carry no
/// account: `videorc.app` opens in every country, so it is the normal host
/// and `videorc.com` its backup (owner, 2026-12-23).
pub const UPDATE_ORIGINS: [&str; 2] = [WEB_ORIGINS[1], WEB_ORIGINS[0]];

/// `raw` as one of [`WEB_ORIGINS`], compared whole.
pub fn known_web_origin(raw: &str) -> Option<&'static str> {
    WEB_ORIGINS.into_iter().find(|origin| *origin == raw)
}

/// A page of Videorc's own site as it should be opened now: on `origin`
/// when that is the second host, else as it is. Any other address, and a
/// name that only looks like ours, is left alone.
pub fn page_on(url: &str, origin: Option<&str>) -> String {
    if origin == Some(WEB_ORIGINS[1]) {
        for first in [WEB_ORIGINS[0], "https://videorc.com"] {
            if let Some(rest) = url.strip_prefix(first)
                && (rest.is_empty() || rest.starts_with(['/', '?', '#']))
            {
                return format!("{}{rest}", WEB_ORIGINS[1]);
            }
        }
    }
    url.to_string()
}

/// A guest's invite link as the app shows, copies and hands it on: always on
/// `videorc.app`, which opens in every country. The guest opens it on their
/// own network, so whether this computer reaches `videorc.com` says nothing
/// about them. Both hosts serve the same room, so a link already sent on
/// `videorc.com` keeps working. A development server's link stays as it is.
pub fn guest_link(url: &str) -> String {
    page_on(url, Some(UPDATE_ORIGINS[0]))
}

/// The app's own words that name the site ("open videorc.com/live/continue"),
/// naming the one its links and codes open now ([`page_on`]). Only for text
/// the app itself writes, never for a guest link or a chat message.
pub fn words_on(text: &str, origin: Option<&str>) -> String {
    if origin == Some(WEB_ORIGINS[1]) {
        text.replace("videorc.com", "videorc.app")
    } else {
        text.to_string()
    }
}

/// The kind of an I/O fault, or of the one it wraps: a reset during the TLS
/// handshake arrives inside a second `io::Error`, which `Error::source`
/// steps over.
fn never_connected(error: &std::io::Error) -> bool {
    matches!(
        error.kind(),
        ErrorKind::ConnectionRefused
            | ErrorKind::ConnectionReset
            | ErrorKind::ConnectionAborted
            | ErrorKind::NotConnected
            | ErrorKind::BrokenPipe
            | ErrorKind::TimedOut
            | ErrorKind::UnexpectedEof
            | ErrorKind::HostUnreachable
            | ErrorKind::NetworkUnreachable
            | ErrorKind::NetworkDown
    ) || error
        .get_ref()
        .and_then(|inner| inner.downcast_ref::<std::io::Error>())
        .is_some_and(never_connected)
}

/// Whether a request that got no answer at all could not reach the host.
///
/// `connecting` and `timed_out` are the HTTP client's own words
/// (`reqwest::Error::is_connect`, `is_timeout`). A name that does not
/// resolve, a refusal, a reset, a silent drop while connecting and no route
/// count. A reset also counts just after the handshake: one UAE provider
/// cuts there. A certificate the system does not trust, and any other TLS
/// fault, do not count: something answered. Nor does a slow answer.
pub fn is_unreachable(connecting: bool, timed_out: bool, error: &(dyn Error + 'static)) -> bool {
    if timed_out {
        return connecting;
    }
    let mut next = Some(error);
    while let Some(cause) = next {
        if cause
            .downcast_ref::<std::io::Error>()
            .is_some_and(never_connected)
        {
            return true;
        }
        // hyper's resolver error has no public type; this is its whole text.
        if cause.to_string().starts_with("dns error") {
            return true;
        }
        next = cause.source();
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io;

    #[test]
    fn the_list_is_https_and_matches_whole_origins_only() {
        for origin in WEB_ORIGINS {
            assert!(origin.starts_with("https://www.videorc."));
            assert_eq!(known_web_origin(origin), Some(origin));
        }
        for raw in [
            "",
            "https://videorc.app",
            "http://www.videorc.app",
            "https://www.videorc.app/",
            "https://www.videorc.app:8443",
            "https://www.videorc.app.evil.example",
            "https://user@www.videorc.app",
            "https://WWW.videorc.app",
        ] {
            assert_eq!(known_web_origin(raw), None, "{raw}");
        }
    }

    #[test]
    fn only_videorcs_own_pages_move_and_only_to_the_second_host() {
        let second = Some(WEB_ORIGINS[1]);
        for (url, moved) in [
            (
                "https://www.videorc.com/premium",
                "https://www.videorc.app/premium",
            ),
            (
                "https://videorc.com/account#cloud-recordings",
                "https://www.videorc.app/account#cloud-recordings",
            ),
            ("https://videorc.com", "https://www.videorc.app"),
        ] {
            assert_eq!(page_on(url, second), moved);
            for origin in [None, Some(WEB_ORIGINS[0]), Some("https://evil.example")] {
                assert_eq!(page_on(url, origin), url);
            }
        }
        for url in [
            "https://studio.youtube.com",
            "https://videorc.com.evil.example/premium",
            "https://videorc.com:8443/",
            "https://videorc.com@evil.example/",
            "http://videorc.com/premium",
            "https://www.videorc.app/premium",
        ] {
            assert_eq!(page_on(url, second), url);
        }
    }

    #[test]
    fn a_guest_link_opens_where_videorc_com_is_blocked() {
        for sent in [
            "https://www.videorc.com/guest/k7m2k7m2k7m2k7m2",
            "https://videorc.com/guest/k7m2k7m2k7m2k7m2",
            "https://www.videorc.app/guest/k7m2k7m2k7m2k7m2",
        ] {
            assert_eq!(
                guest_link(sent),
                "https://www.videorc.app/guest/k7m2k7m2k7m2k7m2"
            );
        }
        for other in [
            "http://127.0.0.1:4100/guest/k7m2k7m2k7m2k7m2",
            "https://videorc.com.evil.example/guest/k7m2k7m2k7m2k7m2",
        ] {
            assert_eq!(guest_link(other), other);
        }
    }

    #[test]
    fn words_and_links_name_the_same_site() {
        let words = "On your phone, open videorc.com/live/continue.";
        for origin in [None, Some(WEB_ORIGINS[0]), Some("https://evil.example")] {
            assert_eq!(words_on(words, origin), words);
        }
        let second = Some(WEB_ORIGINS[1]);
        assert_eq!(
            words_on(words, second),
            "On your phone, open videorc.app/live/continue."
        );
        let link = "https://www.videorc.com/live";
        assert_eq!(words_on(link, second), page_on(link, second));
    }

    #[test]
    fn no_answer_is_unreachable_and_a_bad_answer_is_not() {
        for kind in [
            ErrorKind::ConnectionRefused,
            ErrorKind::ConnectionReset,
            ErrorKind::TimedOut,
            ErrorKind::HostUnreachable,
            ErrorKind::UnexpectedEof,
        ] {
            let error = io::Error::from(kind);
            assert!(is_unreachable(true, false, &error), "{kind:?}");
            assert!(is_unreachable(false, false, &error), "{kind:?}");
            let wrapped = io::Error::other(error);
            assert!(is_unreachable(true, false, &wrapped), "wrapped {kind:?}");
        }
        assert!(is_unreachable(true, true, &io::Error::other("deadline")));
        assert!(is_unreachable(true, false, &io::Error::other("dns error")));
        // rustls faults arrive as InvalidData.
        let certificate = io::Error::new(
            ErrorKind::InvalidData,
            "invalid peer certificate: NotValidForName",
        );
        assert!(!is_unreachable(true, false, &certificate));
        // A slow answer from a host that was reached.
        assert!(!is_unreachable(false, true, &io::Error::other("slow")));
    }
}
