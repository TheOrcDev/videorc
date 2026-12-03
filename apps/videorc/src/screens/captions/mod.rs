//! Captions ⌘4 and the Captions reader (plan 260 Phase 3, L2): the page,
//! the reader window, and the caption feed both read.
//!
//! - `feed`: the lines, the plan's lock, and captions starting and
//!   stopping with a session.
//! - `burn`: the caption bar on the stream and the recording.
//! - `page`: the caption preview, Live captions and the host transcript.
//! - `reader`: the ⇧⌘C window.

pub mod burn;
pub mod feed;
pub mod page;
pub mod reader;

use gpui::{App, AppContext, Entity, Global, IntoElement, Role, div, prelude::*, px};

/// The backend events the caption feed reads: the main client's include
/// list must carry them, or the page, the reader and the caption bar on the
/// outputs never hear a line (`overlays.layout` rides with the chat's list).
pub const EVENTS: [&str; 3] = [
    videorc_app_core::captions::methods::UPDATE_EVENT,
    videorc_app_core::captions::methods::CLEARED_EVENT,
    videorc_app_core::captions::methods::ENTITLEMENTS_EVENT,
];
use std::sync::Arc;

/// The page, built once with the feed, for the main window's shell.
pub struct PageGlobal(pub Entity<page::CaptionsPanel>);

impl Global for PageGlobal {}

/// The feed and the page. Call once, before the main window opens.
pub fn install(studio: Arc<feed::AppStudio>, runtime: tokio::runtime::Handle, cx: &mut App) {
    let feed = feed::install(studio, runtime.clone(), cx);
    let page = cx.new(|cx| page::CaptionsPanel::new(feed, runtime, cx));
    cx.set_global(PageGlobal(page));
}

/// The page, once [`install`] ran.
pub fn page(cx: &App) -> Option<Entity<page::CaptionsPanel>> {
    cx.try_global::<PageGlobal>().map(|global| global.0.clone())
}

/// Announce settled captions without drawing a second caption on screen.
fn caption_announcement(id: &'static str, text: String) -> impl IntoElement {
    div()
        .id(id)
        .role(Role::Status)
        .aria_label(text)
        .a11y_synthetic_children(|builder| {
            builder
                .parent_node()
                .set_live(gpui::accesskit::Live::Polite);
        })
        .absolute()
        .size(px(1.))
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Context, Render, TestAppContext, Window};
    use videorc_app_core::smoke::{gpui_tree::parse_gpui_tree, ui_tree::UiSelector};

    struct SettledCaption;

    impl Render for SettledCaption {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            caption_announcement("test-announcement", "The last caption.".into())
        }
    }

    #[gpui::test]
    fn a_settled_caption_has_a_named_status_node(cx: &mut TestAppContext) {
        let (_, window) = cx.add_window_view(|_, _| SettledCaption);
        window.update(|window, _| window.activate_a11y_in_process());
        window.run_until_parked();
        let dump = window.update(|window, _| window.debug_a11y_tree_json().unwrap());
        let tree = parse_gpui_tree(&dump).unwrap();
        let status = UiSelector::label("The last caption.").find(&tree).unwrap();
        assert_eq!(status.role, "status");
    }
}
