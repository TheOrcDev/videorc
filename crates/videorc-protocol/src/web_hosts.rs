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
