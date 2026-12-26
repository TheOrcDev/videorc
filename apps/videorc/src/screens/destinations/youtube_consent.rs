//! YouTube consent before OAuth (`YouTubeConsentDialog`, P730–P733).
//! Connect opens this when [`videorc_app_core::accounts::needs_consent`];
//! Continue calls [`crate::app::accounts::connect_provider`] (Destinations
//! shows its own browser wait on the card). Disconnect asks first (P720),
//! then [`crate::app::accounts::disconnect_provider`].

use gpui::{AnyElement, App, Context, Entity, Window, div, prelude::*, px};
use videorc_app_core::accounts::{self, WebLinks};
use videorc_app_core::livestream::copy as page_copy;
use videorc_app_core::livestream::setup::{self, Question, SignInWait};
use videorc_kit::button::{Button, ButtonVariant};
use videorc_kit::checkbox::{Checkbox, CheckboxChecked};
use videorc_kit::dialog::{Dialog, DialogHandle};
use videorc_kit::theme::{self, TypeScale, hsla};
use videorc_kit::tokens::text;

use crate::app::accounts as app_accounts;
use crate::screens::dialogs::after_open_change;

use super::DestinationsPanel;

impl DestinationsPanel {
    pub(crate) fn open_youtube_consent(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.youtube_consent_accepted = false;
        self.youtube_consent.open(window, cx);
        cx.notify();
    }

    pub(crate) fn close_youtube_consent(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.youtube_consent_accepted = false;
        if self.youtube_consent.is_open() {
            self.youtube_consent.close(window, cx);
        }
        cx.notify();
    }

    pub(super) fn youtube_consent_dialog(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        consent_dialog(
            cx.entity(),
            &self.youtube_consent,
            self.youtube_consent_accepted,
            ConsentHandlers {
                agree: |this: &mut Self, on, cx| {
                    this.youtube_consent_accepted = on;
                    cx.notify();
                },
                cancel: |this, window, cx| this.close_youtube_consent(window, cx),
                proceed: |this, window, cx| {
                    this.close_youtube_consent(window, cx);
                    this.connect_platform("youtube", cx);
                },
            },
            window,
            cx,
        )
    }

    /// Connect a destination: YouTube opens consent first (`needs_consent`).
    pub(super) fn begin_connect(
        &mut self,
        platform: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if accounts::needs_consent(&platform) {
            self.open_youtube_consent(window, cx);
            return;
        }
        self.connect_platform(&platform, cx);
    }

    /// The permissions row's Reconnect (`permissionReconnectOptions`): asks
    /// for every optional permission, the only place Kick's moderation
    /// permission is asked for. Connect's scopes never include it, so the
    /// row's warning could never clear (bug hunt 12-19 #7).
    pub(super) fn begin_permission_reconnect(
        &mut self,
        platform: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if accounts::needs_consent(&platform) {
            self.open_youtube_consent(window, cx);
            return;
        }
        self.sign_in(
            &platform,
            sign_in_scopes(&platform, SignInAsk::Permissions),
            cx,
        );
    }

    /// `connect_provider` with Destinations' own browser-wait card
    /// (`shows_browser_step: true`).
    pub(super) fn connect_platform(&mut self, platform: &str, cx: &mut Context<Self>) {
        self.sign_in(platform, sign_in_scopes(platform, SignInAsk::Connect), cx);
    }

    fn sign_in(&mut self, platform: &str, scopes: Vec<&'static str>, cx: &mut Context<Self>) {
        let from = setup::account_version(self.studio.platforms_now().account(platform));
        self.memory.sign_in.insert(
            platform.to_string(),
            SignInWait {
                from: from.clone(),
                url: None,
                copied: false,
            },
        );
        self.rebuild_from_studio();
        cx.notify();

        let platform_owned = platform.to_string();
        let entity = cx.entity();
        app_accounts::connect_provider(cx, platform, scopes, true, move |page, cx| {
            entity.update(cx, |this, cx| {
                match page {
                    Some(url) => {
                        if let Some(wait) = this.memory.sign_in.get_mut(&platform_owned)
                            && wait.from == from
                        {
                            wait.url = Some(url);
                        }
                    }
                    None => {
                        this.memory.sign_in.remove(&platform_owned);
                    }
                }
                this.rebuild(cx);
            });
        });
    }

    pub(super) fn cancel_sign_in(&mut self, platform: &str, cx: &mut Context<Self>) {
        self.memory.sign_in.remove(platform);
        self.rebuild(cx);
    }

    pub(super) fn copy_sign_in_link(&mut self, platform: &str, cx: &mut Context<Self>) {
        let Some(wait) = self.memory.sign_in.get_mut(platform) else {
            return;
        };
        let Some(url) = wait.url.clone() else {
            return;
        };
        wait.copied = true;
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(url));
        self.rebuild(cx);
    }

    /// Ask before Disconnect (P720), then [`app_accounts::disconnect_provider`].
    pub(super) fn ask_disconnect(
        &mut self,
        platform: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.disconnect_platform = Some(platform);
        self.disconnect_confirm.open(window, cx);
        cx.notify();
    }

    pub(super) fn close_disconnect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.disconnect_platform = None;
        if self.disconnect_confirm.is_open() {
            self.disconnect_confirm.close(window, cx);
        }
        cx.notify();
    }

    pub(super) fn confirm_disconnect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(platform) = self.disconnect_platform.take() {
            self.memory.sign_in.remove(&platform);
            app_accounts::disconnect_provider(cx, &platform);
        }
        if self.disconnect_confirm.is_open() {
            self.disconnect_confirm.close(window, cx);
        }
        self.rebuild(cx);
    }

    pub(super) fn disconnect_dialog(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(platform) = &self.disconnect_platform else {
            return div().into_any_element();
        };
        if !self.disconnect_confirm.is_open() {
            return div().into_any_element();
        }
        let Some(words) = setup::question_view(
            &Question::Disconnect {
                platform: platform.clone(),
            },
            &[],
        ) else {
            return div().into_any_element();
        };
        let entity = cx.entity();
        let _ = window;
        Dialog::new("dest-disconnect", &self.disconnect_confirm, words.title)
            .description(words.description)
            .alert()
            .on_open_change({
                let entity = entity.clone();
                move |open, _, window, cx| {
                    if !open {
                        // Escape / backdrop — same as Cancel.
                        after_open_change(&entity.downgrade(), window, cx, |this, window, cx| {
                            this.close_disconnect(window, cx)
                        });
                    }
                }
            })
            .footer(
                Button::new("dest-disconnect-cancel")
                    .label(page_copy::CANCEL)
                    .variant(ButtonVariant::Outline)
                    .on_click({
                        let entity = entity.clone();
                        move |_, window, cx| {
                            entity.update(cx, |this, cx| this.close_disconnect(window, cx));
                        }
                    }),
            )
            .footer(
                Button::new("dest-disconnect-confirm")
                    .label(words.confirm)
                    .variant(ButtonVariant::Destructive)
                    .on_click({
                        let entity = entity.clone();
                        move |_, window, cx| {
                            entity.update(cx, |this, cx| this.confirm_disconnect(window, cx));
                        }
                    }),
            )
            .into_any_element()
    }
}

/// What the consent dialog's controls do to the view that shows it.
pub(crate) struct ConsentHandlers<T: 'static> {
    /// The "I agree" checkbox.
    pub agree: fn(&mut T, bool, &mut Context<T>),
    /// Cancel, Escape or the backdrop.
    pub cancel: fn(&mut T, &mut Window, &mut Context<T>),
    /// Continue to Google.
    pub proceed: fn(&mut T, &mut Window, &mut Context<T>),
}

/// `YouTubeConsentDialog` (P730–P733, and first run's P1485): the policy
/// links, the agreement, then Cancel or Continue to Google, for any view
/// that asks before YouTube's sign-in.
pub(crate) fn consent_dialog<T: 'static>(
    entity: Entity<T>,
    handle: &DialogHandle,
    accepted: bool,
    handlers: ConsentHandlers<T>,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    if !handle.is_open() {
        return div().into_any_element();
    }
    let t = theme::current(window, cx).theme();
    let links = cx
        .try_global::<app_accounts::Shared>()
        .map(|shared| shared.web.clone())
        .unwrap_or_else(WebLinks::production);
    let page = |path: &str| app_accounts::videorc_page(&format!("{}{path}", links.origin), cx);
    let privacy = page("/privacy");
    let terms = page("/terms");
    let ConsentHandlers {
        agree,
        cancel,
        proceed,
    } = handlers;

    Dialog::new("youtube-consent", handle, page_copy::YOUTUBE_CONSENT_TITLE)
        .description(page_copy::YOUTUBE_CONSENT_DESCRIPTION)
        .on_open_change({
            let entity = entity.clone();
            move |open, _, window, cx| {
                if !open {
                    // Escape / backdrop — same as Cancel.
                    after_open_change(&entity.downgrade(), window, cx, move |this, window, cx| {
                        cancel(this, window, cx)
                    });
                }
            }
        })
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap(px(12.))
                .child(link_button(
                    "yt-privacy",
                    page_copy::PRIVACY_POLICY,
                    privacy,
                ))
                .child(link_button("yt-terms", page_copy::VIDEORC_TERMS, terms))
                .child(link_button(
                    "yt-yt-terms",
                    page_copy::YOUTUBE_TERMS,
                    page_copy::YOUTUBE_TERMS_URL,
                ))
                .child(link_button(
                    "yt-google",
                    page_copy::GOOGLE_PRIVACY,
                    page_copy::GOOGLE_PRIVACY_URL,
                )),
        )
        .child(
            div()
                .flex()
                .items_start()
                .gap(px(8.))
                .child(
                    Checkbox::new("youtube-consent-agree")
                        .accessibility_label(page_copy::YOUTUBE_CONSENT_AGREE)
                        .checked(accepted)
                        .on_change({
                            let entity = entity.clone();
                            move |state, _, cx| {
                                let on = matches!(state, CheckboxChecked::Checked);
                                entity.update(cx, |this, cx| agree(this, on, cx));
                            }
                        }),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .type_scale(text::META)
                        .text_color(hsla(t.foreground))
                        .child(page_copy::YOUTUBE_CONSENT_AGREE),
                ),
        )
        .footer(
            Button::new("youtube-consent-cancel")
                .label(page_copy::CANCEL)
                .variant(ButtonVariant::Outline)
                .on_click({
                    let entity = entity.clone();
                    move |_, window, cx| {
                        entity.update(cx, |this, cx| cancel(this, window, cx));
                    }
                }),
        )
        .footer(
            Button::new("youtube-consent-continue")
                .label(page_copy::CONTINUE_TO_GOOGLE)
                .variant(ButtonVariant::Default)
                .disabled(!accepted)
                .on_click(move |_, window, cx| {
                    entity.update(cx, |this, cx| proceed(this, window, cx));
                }),
        )
        .into_any_element()
}

fn link_button(id: &'static str, label: &'static str, url: impl Into<String>) -> Button {
    let url = url.into();
    Button::new(id)
        .label(label)
        .variant(ButtonVariant::Ghost)
        .on_click(move |_, _, cx| cx.open_url(&url))
}

/// Why a Destinations sign-in opens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SignInAsk {
    /// Connect (`platformConnectOptions`).
    Connect,
    /// The missing-permissions row's Reconnect (`permissionReconnectOptions`).
    Permissions,
}

fn sign_in_scopes(platform: &str, ask: SignInAsk) -> Vec<&'static str> {
    match ask {
        SignInAsk::Connect => accounts::connect_scopes(platform),
        SignInAsk::Permissions => {
            videorc_app_core::livestream::accounts::permission_reconnect_scopes(platform)
        }
    }
}

#[cfg(test)]
mod sign_in_tests {
    use super::*;

    #[test]
    fn kick_permissions_reconnect_asks_for_the_moderation_scope_connect_never_does() {
        let scope = videorc_app_core::livestream::accounts::KICK_MODERATION_SCOPE;
        assert!(!sign_in_scopes("kick", SignInAsk::Connect).contains(&scope));
        assert!(sign_in_scopes("kick", SignInAsk::Permissions).contains(&scope));
        // Twitch's Connect already asks for everything the row needs.
        assert_eq!(
            sign_in_scopes("twitch", SignInAsk::Connect),
            sign_in_scopes("twitch", SignInAsk::Permissions)
        );
    }
}
