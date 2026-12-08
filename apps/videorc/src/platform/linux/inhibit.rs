//! The display sleep guard's D-Bus calls (plan 260 S2.6c): the core's
//! `InhibitBus` (`desktop::linux::sleep_inhibit`, which picks the route and
//! keeps the holds) over the Inhibit portal and `org.freedesktop.ScreenSaver`.

use std::collections::HashMap;
use std::sync::Arc;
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
}

impl DbusInhibit {
    pub fn new(bus: Arc<Bus>) -> Self {
        Self { bus }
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

impl InhibitBus for DbusInhibit {
    fn portal_inhibit(&mut self, flags: u32, reason: &str) -> Result<String, InhibitError> {
        let connection = self.bus.connection();
        let reason = reason.to_string();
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
                    tokio::spawn(async move {
                        let _ = tokio::time::timeout(
                            CALL_DEADLINE,
                            close_request(&connection, handle.as_str()),
                        )
                        .await;
                    });
                    return Err(error);
                }
                Ok(handle.as_str().to_string())
            })
            .map_err(classify)
    }

    fn portal_release(&mut self, handle: &str) -> Result<(), InhibitError> {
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
