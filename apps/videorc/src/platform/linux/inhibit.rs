//! The display sleep guard's D-Bus calls (plan 260 S2.6c): the core's
//! `InhibitBus` (`desktop::linux::sleep_inhibit`, which picks the route and
//! keeps the holds) over the Inhibit portal and `org.freedesktop.ScreenSaver`.

use std::collections::{HashMap, VecDeque};
use std::future::Future;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ashpd::zbus;
use ashpd::zvariant::{OwnedObjectPath, OwnedValue, Value};
use futures_util::TryStreamExt;
use videorc_app_core::desktop::linux::sleep_inhibit::{InhibitBus, InhibitError};

use super::bus::{Bus, CALL_DEADLINE};

const PORTAL: &str = "org.freedesktop.portal.Desktop";
const PORTAL_PATH: &str = "/org/freedesktop/portal/desktop";
const PORTAL_REQUEST: &str = "org.freedesktop.portal.Request";
const SCREENSAVER: &str = "org.freedesktop.ScreenSaver";
const SCREENSAVER_PATH: &str = "/org/freedesktop/ScreenSaver";
const MAX_PENDING_CLOSE: usize = 16;
const CLOSE_RETRY_WINDOW: Duration = Duration::from_secs(30);

/// A bus error that means "nobody here implements this", not a failure.
fn missing(error: &str) -> bool {
    [
        "ServiceUnknown",
        "UnknownMethod",
        "UnknownInterface",
        "UnknownObject",
        "NotSupported",
        "no session bus",
    ]
    .iter()
    .any(|name| error.contains(name))
}

fn classify(error: String) -> InhibitError {
    if missing(&error) {
        InhibitError::NotAvailable
    } else {
        InhibitError::Failed(error)
    }
}

pub struct DbusInhibit {
    bus: Arc<Bus>,
    pending_close: Arc<PendingClose>,
}

impl DbusInhibit {
    pub fn new(bus: Arc<Bus>) -> Self {
        Self {
            bus,
            pending_close: Arc::default(),
        }
    }

    fn retry_pending_close(&self) {
        let requests = self.pending_close.snapshot();
        if requests.is_empty() {
            return;
        }
        let pending = Arc::clone(&self.pending_close);
        let connection = self.bus.connection();
        self.bus.spawn(async move {
            let _ = retry_pending_requests(connection, pending, requests).await;
        });
    }
}

impl Drop for DbusInhibit {
    fn drop(&mut self) {
        let requests = self.pending_close.snapshot();
        if requests.is_empty() {
            return;
        }
        let pending = Arc::clone(&self.pending_close);
        let connection = self.bus.connection();
        // Make the last attempt before releasing our reference to the bus runtime.
        let _ = self.bus.call(CALL_DEADLINE, async move {
            retry_pending_requests(connection, pending, requests).await
        });
    }
}

async fn retry_pending_requests(
    connection: impl Future<Output = Result<zbus::Connection, String>>,
    pending: Arc<PendingClose>,
    requests: Vec<Arc<PendingRequest>>,
) -> Result<(), String> {
    tokio::time::timeout(CALL_DEADLINE, async move {
        let connection = connection.await?;
        futures_util::future::join_all(requests.iter().map(|request| {
            pending.try_close(request, bounded_close(&connection, &request.handle))
        }))
        .await;
        Ok(())
    })
    .await
    .map_err(|_| "timed out retrying portal Inhibit closes".to_string())?
}

#[derive(Default)]
struct PendingClose {
    requests: Mutex<VecDeque<Arc<PendingRequest>>>,
}

struct PendingRequest {
    handle: String,
    // Serialize background and release-time closes of the same request.
    closed: tokio::sync::Mutex<bool>,
}

impl PendingClose {
    fn remember(&self, handle: String) -> Arc<PendingRequest> {
        let request = Arc::new(PendingRequest {
            handle,
            closed: tokio::sync::Mutex::new(false),
        });
        let mut requests = self.requests.lock().unwrap();
        if requests.len() == MAX_PENDING_CLOSE {
            // An evicted request's own background task can still finish its retries.
            requests.pop_front();
        }
        requests.push_back(Arc::clone(&request));
        request
    }

    fn snapshot(&self) -> Vec<Arc<PendingRequest>> {
        self.requests.lock().unwrap().iter().cloned().collect()
    }

    async fn try_close(
        &self,
        request: &Arc<PendingRequest>,
        close: impl Future<Output = bool>,
    ) -> bool {
        let mut closed = request.closed.lock().await;
        if !*closed && close.await {
            *closed = true;
            self.requests
                .lock()
                .unwrap()
                .retain(|pending| !Arc::ptr_eq(pending, request));
        }
        *closed
    }

    async fn close_with_backoff(
        &self,
        connection: &zbus::Connection,
        request: &Arc<PendingRequest>,
    ) {
        let _ = tokio::time::timeout(CLOSE_RETRY_WINDOW, async {
            let mut backoff = Duration::from_millis(250);
            while !self
                .try_close(request, bounded_close(connection, &request.handle))
                .await
            {
                tokio::time::sleep(backoff).await;
                backoff = (backoff * 2).min(Duration::from_secs(2));
            }
        })
        .await;
    }
}

async fn request_inhibit(
    connection: &zbus::Connection,
    flags: u32,
    reason: &str,
) -> Result<(zbus::Message, zbus::MessageStream), zbus::Error> {
    // Listen before calling Inhibit so a fast Response is queued even if the
    // portal chooses the request path itself.
    let rule = zbus::MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .sender(PORTAL)?
        .interface(PORTAL_REQUEST)?
        .member("Response")?
        .build();
    let responses = zbus::MessageStream::for_match_rule(rule, connection, None).await?;
    let mut options: HashMap<&str, Value<'_>> = HashMap::new();
    options.insert("reason", Value::from(reason));
    let reply = connection
        .call_method(
            Some(PORTAL),
            PORTAL_PATH,
            Some("org.freedesktop.portal.Inhibit"),
            "Inhibit",
            &("", flags, options),
        )
        .await?;
    Ok((reply, responses))
}

async fn wait_for_response(
    reply: &zbus::Message,
    handle: &OwnedObjectPath,
    mut responses: zbus::MessageStream,
) -> Result<(), String> {
    let reply_header = reply.header();
    while let Some(response) = responses
        .try_next()
        .await
        .map_err(|error| error.to_string())?
    {
        let header = response.header();
        if header.path().map(|path| path.as_str()) != Some(handle.as_str())
            || header.sender() != reply_header.sender()
        {
            continue;
        }
        let (code, _): (u32, HashMap<String, OwnedValue>) = response
            .body()
            .deserialize()
            .map_err(|error| error.to_string())?;
        return if code == 0 {
            Ok(())
        } else {
            Err(format!("Inhibit request returned response code {code}"))
        };
    }
    Err("the portal closed before sending an Inhibit response".to_string())
}

async fn close_request(connection: &zbus::Connection, handle: &str) -> Result<(), String> {
    connection
        .call_method(Some(PORTAL), handle, Some(PORTAL_REQUEST), "Close", &())
        .await
        .map(|_| ())
        .map_err(|error| error.to_string())
}

async fn bounded_close(connection: &zbus::Connection, handle: &str) -> bool {
    matches!(
        tokio::time::timeout(CALL_DEADLINE, close_request(connection, handle)).await,
        Ok(Ok(()))
    )
}

impl InhibitBus for DbusInhibit {
    fn portal_inhibit(&mut self, flags: u32, reason: &str) -> Result<String, InhibitError> {
        let connection = self.bus.connection();
        let reason = reason.to_string();
        let pending_close = Arc::clone(&self.pending_close);
        self.bus
            .call(CALL_DEADLINE + Duration::from_secs(1), async move {
                let deadline = tokio::time::Instant::now() + CALL_DEADLINE;
                let (connection, reply, responses) = tokio::time::timeout_at(deadline, async {
                    let connection = connection.await?;
                    let (reply, responses) = request_inhibit(&connection, flags, &reason)
                        .await
                        .map_err(|error| error.to_string())?;
                    Ok::<_, String>((connection, reply, responses))
                })
                .await
                .map_err(|_| "the portal didn't answer the Inhibit call in time".to_string())??;
                let handle: OwnedObjectPath = reply
                    .body()
                    .deserialize()
                    .map_err(|error: zbus::Error| error.to_string())?;
                let response = tokio::time::timeout_at(
                    deadline,
                    wait_for_response(&reply, &handle, responses),
                )
                .await
                .unwrap_or_else(|_| Err("timed out waiting for the Inhibit response".to_string()));
                if let Err(error) = response {
                    // KDE can reject Close until its backend has finished creating the request.
                    let request = pending_close.remember(handle.as_str().to_string());
                    tokio::spawn(async move {
                        pending_close
                            .close_with_backoff(&connection, &request)
                            .await;
                    });
                    return Err(error);
                }
                Ok(handle.as_str().to_string())
            })
            .map_err(classify)
    }

    fn portal_release(&mut self, handle: &str) -> Result<(), InhibitError> {
        self.retry_pending_close();
        let connection = self.bus.connection();
        let handle = handle.to_string();
        self.bus
            .call(CALL_DEADLINE, async move {
                let connection = connection.await?;
                close_request(&connection, &handle).await
            })
            .map_err(classify)
    }

    fn screensaver_inhibit(&mut self, app: &str, reason: &str) -> Result<u32, InhibitError> {
        let connection = self.bus.connection();
        let (app, reason) = (app.to_string(), reason.to_string());
        self.bus
            .call(CALL_DEADLINE, async move {
                let connection = connection.await?;
                let reply = connection
                    .call_method(
                        Some(SCREENSAVER),
                        SCREENSAVER_PATH,
                        Some(SCREENSAVER),
                        "Inhibit",
                        &(app.as_str(), reason.as_str()),
                    )
                    .await
                    .map_err(|error| error.to_string())?;
                reply
                    .body()
                    .deserialize::<u32>()
                    .map_err(|error| error.to_string())
            })
            .map_err(classify)
    }

    fn screensaver_release(&mut self, cookie: u32) -> Result<(), InhibitError> {
        self.retry_pending_close();
        let connection = self.bus.connection();
        self.bus
            .call(CALL_DEADLINE, async move {
                let connection = connection.await?;
                connection
                    .call_method(
                        Some(SCREENSAVER),
                        SCREENSAVER_PATH,
                        Some(SCREENSAVER),
                        "UnInhibit",
                        &(cookie,),
                    )
                    .await
                    .map(|_| ())
                    .map_err(|error| error.to_string())
            })
            .map_err(classify)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn failed_close_remains_pending_until_a_retry_succeeds() {
        let pending = PendingClose::default();
        let request = pending.remember("/test/request".into());

        assert!(!pending.try_close(&request, std::future::ready(false)).await);
        assert_eq!(pending.snapshot()[0].handle, "/test/request");

        assert!(pending.try_close(&request, std::future::ready(true)).await);
        assert!(pending.snapshot().is_empty());
    }

    #[test]
    fn pending_close_retains_only_the_most_recent_requests() {
        let pending = PendingClose::default();
        for index in 0..=MAX_PENDING_CLOSE {
            pending.remember(format!("/test/request/{index}"));
        }

        let requests = pending.snapshot();
        assert_eq!(requests.len(), MAX_PENDING_CLOSE);
        assert_eq!(requests[0].handle, "/test/request/1");
        assert_eq!(
            requests[MAX_PENDING_CLOSE - 1].handle,
            format!("/test/request/{MAX_PENDING_CLOSE}")
        );
    }

    #[test]
    fn a_missing_service_is_not_a_failure() {
        assert_eq!(
            classify("org.freedesktop.DBus.Error.ServiceUnknown: no such name".into()),
            InhibitError::NotAvailable
        );
        assert_eq!(
            classify("no session bus: connection refused".into()),
            InhibitError::NotAvailable
        );
        assert_eq!(
            classify("org.freedesktop.portal.Error.Failed: denied".into()),
            InhibitError::Failed("org.freedesktop.portal.Error.Failed: denied".into())
        );
    }
}
