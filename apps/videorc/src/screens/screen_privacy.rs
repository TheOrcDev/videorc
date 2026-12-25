//! Hide screen's state for a view that shows it (`useScreenPrivacy`): read
//! now and on every connection, heard on every change. The Scenes, the Show
//! stage and the Stream Manager each mirror the engine's one state through
//! here, so whoever pressed (a button, the shortcut, `/hide`, a remote), all
//! of them say the same.

use std::sync::Arc;

use gpui::{Context, Task};
use serde_json::Value;
use tokio::sync::broadcast::error::RecvError;
use videorc_app_core::BackendEvent;
use videorc_app_core::studio::scene_on_stream::{
    HeardScreenPrivacy, SCREEN_PRIVACY_CHANGED_EVENT, SCREEN_PRIVACY_GET_METHOD,
};
use videorc_protocol::ScreenPrivacy;

use crate::screens::studio::transport::AppStudio;

/// What [`watch`] needs of the view.
pub trait ShowsScreenPrivacy: Sized + 'static {
    fn heard_privacy(&mut self) -> &mut HeardScreenPrivacy;
    fn privacy_moved(&mut self, cx: &mut Context<Self>);
}

/// The view keeps the task: dropped with it, it ends there. Detached, it read
/// every backend event after its view was gone, until the screen was hidden
/// or shown again.
#[must_use]
pub fn watch<V: ShowsScreenPrivacy>(
    view: &mut V,
    studio: Arc<AppStudio>,
    runtime: tokio::runtime::Handle,
    cx: &mut Context<V>,
) -> Task<()> {
    let mut events = studio.backend().subscribe();
    read(view, &studio, &runtime, cx);
    cx.spawn(async move |this, cx| {
        loop {
            let event = match events.recv().await {
                Ok(event) => Some(event),
                // Fell behind: read the state again.
                Err(RecvError::Lagged(_)) => None,
                Err(RecvError::Closed) => break,
            };
            // Only what the match below reads hops to the UI thread.
            if let Some(event) = &event
                && !crate::app::backend_events::wants(event, &[SCREEN_PRIVACY_CHANGED_EVENT])
            {
                continue;
            }
            let alive = this.update(cx, |view, cx| {
                match event {
                    Some(BackendEvent::Ready(_)) => view.heard_privacy().reconnected(),
                    None
                    | Some(BackendEvent::EventsLagged(_))
                    | Some(BackendEvent::ClientLagged { .. }) => {}
                    Some(BackendEvent::Untyped { event, payload })
                        if event == SCREEN_PRIVACY_CHANGED_EVENT =>
                    {
                        if let Ok(privacy) = serde_json::from_value::<ScreenPrivacy>(payload)
                            && view.heard_privacy().told(privacy)
                        {
                            view.privacy_moved(cx);
                        }
                    }
                    Some(_) => return,
                }
                read(view, &studio, &runtime, cx);
            });
            if alive.is_err() {
                break;
            }
        }
    })
}

/// The answer to the view's own press.
pub fn answered<V: ShowsScreenPrivacy>(view: &mut V, privacy: ScreenPrivacy, cx: &mut Context<V>) {
    if view.heard_privacy().answered(privacy) {
        view.privacy_moved(cx);
    }
}

/// `screen.privacy.get`; a change heard meanwhile wins over the answer.
fn read<V: ShowsScreenPrivacy>(
    view: &mut V,
    studio: &Arc<AppStudio>,
    runtime: &tokio::runtime::Handle,
    cx: &mut Context<V>,
) {
    let started = view.heard_privacy().start_read();
    let studio = studio.clone();
    let job = runtime.spawn(async move {
        studio
            .backend()
            .request(SCREEN_PRIVACY_GET_METHOD, Value::Null)
            .await
    });
    cx.spawn(async move |this, cx| {
        let Ok(Ok(value)) = job.await else {
            return;
        };
        let Ok(privacy) = serde_json::from_value::<ScreenPrivacy>(value) else {
            return;
        };
        this.update(cx, |view, cx| {
            if view.heard_privacy().read(started, privacy) {
                view.privacy_moved(cx);
            }
        })
        .ok();
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use gpui::{AppContext as _, TestAppContext};
    use videorc_app_core::{BackendClient, BackendState, ClientConfig, Studio, StudioConfig};

    use super::*;

    struct View {
        heard: HeardScreenPrivacy,
        _follow: Option<Task<()>>,
    }

    impl ShowsScreenPrivacy for View {
        fn heard_privacy(&mut self) -> &mut HeardScreenPrivacy {
            &mut self.heard
        }

        fn privacy_moved(&mut self, _: &mut Context<Self>) {}
    }

    #[gpui::test]
    fn it_listens_for_as_long_as_its_view_lives(cx: &mut TestAppContext) {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _entered = runtime.enter();
        let (_backend, state) = tokio::sync::watch::channel(BackendState::Starting {
            generation: 0,
            attempt: None,
        });
        let (client, _) = BackendClient::start(state, ClientConfig::default());
        let client = Arc::new(client);
        let studio = Arc::new(Studio::new(client.clone(), StudioConfig::default()));
        let before = client.subscriber_count();
        let view = cx.new(|cx| {
            let mut view = View {
                heard: HeardScreenPrivacy::default(),
                _follow: None,
            };
            view._follow = Some(watch(&mut view, studio, runtime.handle().clone(), cx));
            view
        });
        cx.run_until_parked();
        assert_eq!(client.subscriber_count(), before + 1);
        cx.update(|_| drop(view));
        cx.run_until_parked();
        assert_eq!(client.subscriber_count(), before);
    }
}
