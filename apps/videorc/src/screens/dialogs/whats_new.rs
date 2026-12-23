//! What's New dialog (P1433-P1435): shell-hosted over any workspace page so
//! post-update highlights wait until first-run setup finishes, and Settings ->
//! About reopens the same sheet.

use gpui::{AnyElement, Context, Window, div, prelude::*, px};
use serde_json::Value;
use videorc_app_core::settings_page::about::{self as a, WhatsNew, WhatsNewAction, copy as c};
use videorc_app_core::studio::families;
use videorc_kit::{
    button::{Button, ButtonVariant},
    dialog::{Dialog, DialogHandle},
    label::static_text,
    skeleton::Skeleton,
    theme::{self, TypeScale, hsla},
    tokens::text,
};
use videorc_protocol::web_hosts::{UPDATE_ORIGINS, is_unreachable};

use super::{DialogsHost, after_open_change};

pub(super) struct WhatsNewState {
    pub dialog: DialogHandle,
    pub loading: bool,
    pub auto_checked: bool,
    pub mark_on_close: Option<String>,
    pub current: Option<WhatsNew>,
    #[cfg(debug_assertions)]
    pub seeded: Option<WhatsNew>,
}

impl Default for WhatsNewState {
    fn default() -> Self {
        Self {
            dialog: DialogHandle::new(false),
            loading: false,
            auto_checked: false,
            mark_on_close: None,
            current: None,
            #[cfg(debug_assertions)]
            seeded: None,
        }
    }
}

impl DialogsHost {
    /// Post-update What's New check (P1433): runs once after settings hydrate
    /// and first-run setup is not open (DialogsHost only renders on Workspace).
    pub(super) fn sync_whats_new(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.whats_new.auto_checked {
            return;
        }
        let snapshot = self.studio.snapshot();
        if !snapshot.settings.hydrated {
            return;
        }
        self.whats_new.auto_checked = true;
        // Smoke runs stay offline and deterministic unless explicitly seeded.
        if std::env::var_os("VIDEORC_SMOKE_OUTPUT_DIR").is_some_and(|v| !v.is_empty()) {
            return;
        }
        let version = crate::app::update_feed::running_version();
        let last_seen = snapshot.settings.families.whats_new_last_seen.as_deref();
        match a::resolve_whats_new_action(&version, last_seen) {
            WhatsNewAction::Idle => {}
            WhatsNewAction::Initialize => {
                self.mark_whats_new_seen(&version);
            }
            WhatsNewAction::Check => {
                let last_seen = last_seen.map(str::to_string);
                let version_owned = version;
                let job = self.runtime.spawn(fetch_platform_entries());
                let window_handle = window.window_handle();
                cx.spawn(async move |entity, cx| {
                    let entries = job.await.ok().and_then(Result::ok).unwrap_or_default();
                    let unseen = entries_since(entries, last_seen.as_deref(), &version_owned);
                    let Some(whats_new) = WhatsNew::from_entries(unseen) else {
                        let _ = entity.update(cx, |this, _| {
                            this.mark_whats_new_seen(&version_owned);
                        });
                        return;
                    };
                    let _ = cx.update_window(window_handle, |_, window, cx| {
                        let _ = entity.update(cx, |this, cx| {
                            this.whats_new.loading = false;
                            this.whats_new.current = Some(whats_new);
                            this.whats_new.mark_on_close = Some(version_owned);
                            this.whats_new.dialog.open(window, cx);
                            cx.notify();
                        });
                    });
                })
                .detach();
            }
        }
    }

    /// Reopen What's New from Settings -> About (P1435).
    pub fn open_whats_new(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        #[cfg(debug_assertions)]
        if let Some(seeded) = self.whats_new.seeded.clone() {
            self.whats_new.loading = false;
            self.whats_new.current = Some(seeded);
            self.whats_new.mark_on_close = None;
            self.whats_new.dialog.open(window, cx);
            cx.notify();
            return;
        }
        if self.whats_new.loading {
            return;
        }
        self.whats_new.loading = true;
        self.whats_new.current = None;
        self.whats_new.mark_on_close = None;
        self.whats_new.dialog.open(window, cx);
        let job = self.runtime.spawn(fetch_platform_entries());
        cx.spawn(async move |entity, cx| {
            let entry = job
                .await
                .ok()
                .and_then(Result::ok)
                .and_then(|entries| entries.into_iter().next())
                .map(|entry| WhatsNew {
                    entry,
                    skipped: Vec::new(),
                });
            let _ = entity.update(cx, |this, cx| {
                this.whats_new.loading = false;
                this.whats_new.current = entry;
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    #[cfg(debug_assertions)]
    pub fn smoke_seed_whats_new(
        &mut self,
        whats_new: Option<WhatsNew>,
        open_now: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.whats_new.seeded = whats_new.clone();
        self.whats_new.loading = false;
        self.whats_new.mark_on_close = None;
        if open_now {
            self.whats_new.current = whats_new;
            if self.whats_new.current.is_some() {
                self.whats_new.dialog.open(window, cx);
            } else if self.whats_new.dialog.is_open() {
                self.whats_new.dialog.close(window, cx);
            }
        } else if whats_new.is_none() && self.whats_new.dialog.is_open() {
            self.whats_new.current = None;
            self.whats_new.dialog.close(window, cx);
        }
        cx.notify();
    }

    fn finish_whats_new(&mut self, cx: &mut Context<Self>) {
        self.whats_new.loading = false;
        if let Some(version) = self.whats_new.mark_on_close.take() {
            self.mark_whats_new_seen(&version);
        }
        cx.notify();
    }

    fn mark_whats_new_seen(&self, version: &str) {
        if version.is_empty() {
            return;
        }
        let studio = self.studio.clone();
        let version = version.to_string();
        self.runtime.spawn(async move {
            let _ = studio
                .write_settings(vec![families::mark_whats_new_seen(&version)])
                .await;
        });
    }

    pub(super) fn whats_new_dialog(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        if !self.whats_new.dialog.is_open() {
            return div().into_any_element();
        }
        let t = theme::current(window, cx).theme();
        let title = self
            .whats_new
            .current
            .as_ref()
            .map(|wn| c::whats_new_title(&wn.entry.version))
            .unwrap_or_else(|| c::WHATS_NEW_BUTTON.into());
        let host = cx.entity().downgrade();
        let mut dialog = Dialog::new("whats-new-dialog", &self.whats_new.dialog, title)
            .on_open_change(move |open, _, window, cx| {
                if !open {
                    after_open_change(&host, window, cx, |host, _, cx| {
                        host.finish_whats_new(cx);
                    });
                }
            });
        if self.whats_new.loading {
            dialog = dialog.child(Skeleton::new("notes-loading").h(px(80.)));
        } else if let Some(whats_new) = &self.whats_new.current {
            dialog = dialog.description(whats_new.entry.summary.clone());
            if !whats_new.entry.highlights.is_empty() {
                let mut list = div().flex().flex_col().gap(px(6.)).pl(px(8.));
                for line in &whats_new.entry.highlights {
                    list = list.child(
                        div()
                            .type_scale(text::META)
                            .text_color(hsla(t.foreground))
                            .child(static_text(format!("• {line}"))),
                    );
                }
                dialog = dialog.child(list);
            }
            if let Some(skipped) = a::skipped_releases_line(&whats_new.skipped) {
                dialog = dialog.child(
                    div()
                        .type_scale(text::META)
                        .text_color(hsla(t.muted_foreground))
                        .child(static_text(skipped)),
                );
            }
        } else {
            dialog = dialog.description(c::NOTES_UNAVAILABLE);
        }
        let (label, url) = self
            .whats_new
            .current
            .as_ref()
            .map(|whats_new| {
                (
                    c::FULL_RELEASE_NOTES,
                    a::release_notes_url(UPDATE_ORIGINS[0], &whats_new.entry.version),
                )
            })
            .unwrap_or_else(|| {
                (
                    c::OPEN_CHANGELOG,
                    a::web_link(UPDATE_ORIGINS[0], "changelog"),
                )
            });
        dialog
            .footer(
                Button::new("full-release-notes")
                    .label(label)
                    .variant(ButtonVariant::Ghost)
                    .on_click(move |_, _, cx| cx.open_url(&url)),
            )
            .footer(
                Button::new("notes-continue")
                    .label(c::CONTINUE)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.whats_new.dialog.close(window, cx);
                        this.finish_whats_new(cx);
                    })),
            )
            .into_any_element()
    }
}

/// The changelog entries to show after an update, newest first: newer than
/// the version seen last and not newer than the running one (a changelog on
/// the web can already list a release this app is not). Versions compare by
/// number like videorc-web's `?since=` filter, so a last seen version with no
/// entry of its own (`0.38.0` against `0.38.0-beta.1`, or a release with no
/// notes) still stops the list. No usable last seen version: the newest only.
fn entries_since(
    entries: Vec<a::ChangelogEntry>,
    last_seen: Option<&str>,
    running: &str,
) -> Vec<a::ChangelogEntry> {
    let running = a::changelog_version_key(running);
    let released = entries.into_iter().filter(|entry| {
        match (a::changelog_version_key(&entry.version), running) {
            (Some(version), Some(running)) => version <= running,
            (None, Some(_)) => false,
            (_, None) => true,
        }
    });
    let Some(seen) = last_seen.and_then(a::changelog_version_key) else {
        return released.take(1).collect();
    };
    released
        .filter(|entry| a::changelog_version_key(&entry.version).is_some_and(|v| v > seen))
        .collect()
}

async fn fetch_platform_entries() -> Result<Vec<a::ChangelogEntry>, ()> {
    let client = reqwest::Client::builder()
        .connect_timeout(std::time::Duration::from_secs(8))
        .timeout(std::time::Duration::from_secs(15))
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            if attempt.previous().len() < 3
                && attempt.url().scheme() == "https"
                && matches!(
                    attempt.url().host_str(),
                    Some("www.videorc.com" | "www.videorc.app")
                )
            {
                attempt.follow()
            } else {
                attempt.stop()
            }
        }))
        .build()
        .map_err(|_| ())?;
    let ask = |origin: &str| client.get(format!("{origin}/api/changelog")).send();
    let answer = match ask(UPDATE_ORIGINS[0]).await {
        Err(error) if is_unreachable(error.is_connect(), error.is_timeout(), &error) => {
            ask(UPDATE_ORIGINS[1]).await
        }
        answer => answer,
    };
    let mut response = answer.map_err(|_| ())?.error_for_status().map_err(|_| ())?;
    if !response.status().is_success() {
        return Err(());
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| ())? {
        if bytes.len() + chunk.len() > 1024 * 1024 {
            return Err(());
        }
        bytes.extend_from_slice(&chunk);
    }
    let raw: Value = serde_json::from_slice(&bytes).map_err(|_| ())?;
    let platform = a::changelog_platform(crate::app::hotkeys::node_platform()).ok_or(())?;
    Ok(a::entries_for_platform(
        a::parse_changelog_entries(&raw),
        platform,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(version: &str) -> a::ChangelogEntry {
        a::ChangelogEntry {
            version: version.into(),
            date: "2026-11-30".into(),
            channel: "beta".into(),
            title: format!("Videorc {version}"),
            summary: format!("Summary {version}"),
            highlights: vec![],
            platforms: vec!["macos".into()],
        }
    }

    fn versions(entries: &[a::ChangelogEntry]) -> Vec<&str> {
        entries.iter().map(|e| e.version.as_str()).collect()
    }

    fn history() -> Vec<a::ChangelogEntry> {
        [
            "0.38.0-beta.1",
            "0.38.0-alpha.1",
            "0.37.1-beta.1",
            "0.37.0-beta.1",
            "0.9.0-beta.1",
        ]
        .into_iter()
        .map(entry)
        .collect()
    }

    #[test]
    fn entries_since_stops_at_last_seen_version() {
        let all = vec![entry("0.39.0"), entry("0.38.1"), entry("0.38.0")];
        let unseen = entries_since(all, Some("0.38.0"), "0.39.0");
        assert_eq!(versions(&unseen), vec!["0.39.0", "0.38.1"]);
    }

    #[test]
    fn last_seen_missing_from_the_list_still_stops_it() {
        // 0.37.2 never had an entry: only what came after it shows.
        let unseen = entries_since(history(), Some("0.37.2"), "0.38.0");
        assert_eq!(versions(&unseen), vec!["0.38.0-beta.1", "0.38.0-alpha.1"]);
    }

    #[test]
    fn last_seen_in_the_app_version_form_matches_its_release_id() {
        // W218: the app stores `0.38.0`, the changelog says `0.38.0-beta.1`.
        let unseen = entries_since(history(), Some("0.37.1"), "0.38.0");
        assert_eq!(versions(&unseen), vec!["0.38.0-beta.1", "0.38.0-alpha.1"]);
        let unseen = entries_since(history(), Some("0.37.1-beta.1"), "0.38.0-beta.1");
        assert_eq!(versions(&unseen), vec!["0.38.0-beta.1", "0.38.0-alpha.1"]);
    }

    #[test]
    fn running_version_with_no_entry_shows_nothing_new() {
        // W218: 0.38.0 -> 0.38.1 with no 0.38.1 notes listed every release.
        let unseen = entries_since(history(), Some("0.38.0"), "0.38.1");
        assert!(unseen.is_empty(), "{:?}", versions(&unseen));
        assert!(a::WhatsNew::from_entries(unseen).is_none());
    }

    #[test]
    fn entries_newer_than_the_running_version_are_not_shown() {
        let mut all = vec![entry("0.40.0-beta.1"), entry("0.39.0-beta.1")];
        all.extend(history());
        let unseen = entries_since(all, Some("0.37.1"), "0.38.1");
        assert_eq!(versions(&unseen), vec!["0.38.0-beta.1", "0.38.0-alpha.1"]);
        // The running release's own pre-release entry is not newer than it.
        let all = vec![entry("0.39.0-beta.1"), entry("0.38.0-beta.1")];
        let unseen = entries_since(all, Some("0.38.0-beta.1"), "0.39.0");
        assert_eq!(versions(&unseen), vec!["0.39.0-beta.1"]);
    }

    #[test]
    fn no_usable_last_seen_shows_the_newest_released_entry_only() {
        let mut all = vec![entry("0.39.0-beta.1")];
        all.extend(history());
        assert_eq!(
            versions(&entries_since(all.clone(), None, "0.38.0")),
            vec!["0.38.0-beta.1"]
        );
        assert_eq!(
            versions(&entries_since(all, Some("not-a-version"), "0.38.0")),
            vec!["0.38.0-beta.1"]
        );
    }
}
