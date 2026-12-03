//! Which backend events a view's loop hops to the UI thread for.
//!
//! The backend sends every client every event: ~70 a second with a live
//! preview (`preview.frameReady` alone is 30), ~20 with nothing drawn. A
//! loop that hops to the UI thread (`this.update`) for each of them wakes it
//! for events it then ignores, about 25 loops at once. Each loop checks its
//! own list first and hops only for an event its handler reads.

use videorc_app_core::BackendEvent;

/// The connection's own news: a new backend, a closed one, or events lost
/// on the way. A loop that re-reads its state on a new connection, or after
/// lost events, takes these.
pub fn is_connection(event: &BackendEvent) -> bool {
    matches!(
        event,
        BackendEvent::Ready(_)
            | BackendEvent::ConnectionClosed { .. }
            | BackendEvent::EventsLagged(_)
            | BackendEvent::ClientLagged { .. }
    )
}

/// An untyped event with one of these names.
pub fn is_named(event: &BackendEvent, names: &[&str]) -> bool {
    matches!(event, BackendEvent::Untyped { event, .. } if names.contains(&event.as_str()))
}

/// The connection's news, or one of these untyped events.
pub fn wants(event: &BackendEvent, names: &[&str]) -> bool {
    is_connection(event) || is_named(event, names)
}

#[cfg(test)]
mod tests {
    use serde_json::Value;
    use videorc_app_core::client::EventsLagged;

    use super::*;

    fn untyped(name: &str) -> BackendEvent {
        BackendEvent::Untyped {
            event: name.to_string(),
            payload: Value::Null,
        }
    }

    #[test]
    fn a_loop_takes_its_names_and_the_connection_news_only() {
        let names = ["sounds.changed", "sounds.playback"];
        assert!(wants(&untyped("sounds.changed"), &names));
        assert!(wants(&untyped("sounds.playback"), &names));
        assert!(!wants(&untyped("preview.frameReady"), &names));
        assert!(!wants(&untyped("audio.levels"), &names));
        assert!(!wants(&untyped("diagnostics.stats"), &names));
        assert!(wants(&BackendEvent::ClientLagged { skipped: 3 }, &names));
        assert!(wants(
            &BackendEvent::EventsLagged(EventsLagged {
                skipped: 1,
                occurred_at: String::new(),
            }),
            &names
        ));
        assert!(!is_named(
            &BackendEvent::ClientLagged { skipped: 3 },
            &names
        ));
    }
}
