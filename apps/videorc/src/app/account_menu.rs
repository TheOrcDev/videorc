//! The sidebar's account row and its menu (P024–P034, with P025's dot; Electron's
//! `account-menu-trigger.tsx` and `account-menu-body.tsx`): the trigger
//! shows the account's name or "Sign in"; the menu's header names the
//! account and its plan, then Account or Sign in, View Premium, Health,
//! Settings, and Sign out, locked while recording or live, with its reason
//! under it. Only the Videorc account is here, never a platform account.
//!
//! The picture is Electron's `AvatarCircle`: the account's `avatarUrl`
//! through the backend's allowlisted avatar cache (`chatImages.cache`,
//! never hot-linked), and its initials while that loads, when there is
//! none, or when the cache refuses it ([`AccountFace`]).

use std::time::Duration;

use gpui::{App, FontWeight, ImageSource, WeakEntity, Window, div, prelude::*, px};
use videorc_app_core::accounts::{Account, AccountsState, MenuItem as Row, copy, menu_items};
use videorc_app_core::buddy::community::avatar_retry_delay;
use videorc_app_core::chat::overlay::monogram_initials;
use videorc_app_core::nav::PageId;
use videorc_app_core::studio::scenes_section::session_active;
use videorc_kit::{
    avatar::Avatar,
    badge::{Badge, BadgeVariant},
    button::{Button, ButtonVariant},
    dropdown_menu::{DropdownMenu, Menu, MenuHeader, MenuItem, MenuItemTone},
    icon::{IconName, icon},
    status_dot::{StatusDot, StatusTone},
    theme::{TypeScale, hsla},
    tokens::{Theme, text},
};

use super::accounts::{self, Shared};
use super::shell::Shell;
use crate::screens::chat_media::Picture;

/// The account's picture as the cache has it (`useCachedAvatar` for
/// `account.avatarUrl`): which URL it follows, its picture, and how many
/// times the cache has refused it.
#[derive(Default)]
pub struct AccountFace {
    url: Option<String>,
    picture: Option<Picture>,
    failures: usize,
}

impl AccountFace {
    /// Follows the account's `avatarUrl`. When it changed: the old picture
    /// (to release) and the URL to fetch, if there is one.
    pub fn follow(&mut self, account: &Account) -> (Option<Picture>, Option<String>) {
        let next = account.avatar_url();
        if self.url.as_deref() == next {
            return (None, None);
        }
        self.url = next.map(str::to_owned);
        self.failures = 0;
        let old = self.picture.take();
        if self.url.is_some() {
            self.picture = Some(Picture::Loading);
        }
        (old, self.url.clone())
    }

    /// A fetch for `url` ended. A refusal is asked again after 5, 20 and
    /// 60 s (`CHAT_IMAGE_NULL_RETRY_DELAYS_MS`), then left as the initials;
    /// the delay is the answer. An answer for a URL the account no longer
    /// has is dropped.
    pub fn settle(&mut self, url: &str, picture: Option<Picture>) -> Option<Duration> {
        if self.url.as_deref() != Some(url) {
            return None;
        }
        match picture {
            Some(picture) => {
                self.picture = Some(picture);
                self.failures = 0;
                None
            }
            None => {
                self.picture = Some(Picture::Failed);
                let delay = avatar_retry_delay(self.failures);
                self.failures += 1;
                delay
            }
        }
    }

    /// Still on `url` and still refused: ask again.
    pub fn retries(&self, url: &str) -> bool {
        self.url.as_deref() == Some(url) && matches!(self.picture, Some(Picture::Failed))
    }

    /// The picture to draw, once the cache has it.
    pub fn image(&self) -> Option<ImageSource> {
        self.picture.as_ref().and_then(Picture::ready)
    }
}

/// What the account's face draws.
enum FaceContent {
    Picture(ImageSource),
    Initials(String),
}

/// `AvatarCircle`'s choice: the picture once it has loaded, the name's
/// initials (`monogramInitials`) until then and without one.
fn face_content(name: &str, image: Option<ImageSource>) -> FaceContent {
    match image {
        Some(image) => FaceContent::Picture(image),
        None => FaceContent::Initials(monogram_initials(name)),
    }
}

/// `AvatarCircle`: the kit's avatar with the picture, or its initials.
pub fn face(name: &str, image: Option<ImageSource>) -> Avatar {
    match face_content(name, image) {
        FaceContent::Picture(image) => Avatar::new(monogram_initials(name)).image(image),
        FaceContent::Initials(initials) => Avatar::new(initials),
    }
}

/// A recording or livestream runs (or starts, or stops): Sign out waits.
fn live(cx: &App) -> bool {
    cx.try_global::<Shared>()
        .is_some_and(|shared| session_active(&shared.studio.snapshot()))
}

/// The menu, built while it shows.
#[allow(clippy::too_many_arguments)]
fn build_menu(
    account: &Account,
    picture: Option<ImageSource>,
    tier: &'static str,
    health: StatusTone,
    health_label: &str,
    health_pulse: bool,
    shell: &WeakEntity<Shell>,
    cx: &App,
) -> Menu {
    let signed_in = account.is_signed_in();
    let header = if signed_in {
        account.display_name()
    } else {
        copy::NOT_SIGNED_IN.to_string()
    };
    let locked = videorc_app_core::accounts::sign_out_disabled(account, live(cx));
    // `account-menu-body.tsx`: a 224 px menu (`w-56`) whose first row is
    // the name (or "Not signed in") with the plan's outline badge at the
    // right; signed in, the account's face leads it (`AvatarCircle`'s
    // default `size-6`, 24 px).
    let name = signed_in.then(|| header.clone());
    let mut head =
        MenuHeader::new(header).end(move || Badge::new(tier).variant(BadgeVariant::Outline));
    if let Some(name) = name {
        head = head.leading(move || face(&name, picture.clone()).sm());
    }
    let mut menu = Menu::new().width(224.).header(head);
    for row in menu_items(account) {
        menu = match row {
            Row::Account => menu.separator().item(
                MenuItem::new(copy::ACCOUNT)
                    .icon(|ink| icon(IconName::UserCircle, 16., ink))
                    .on_select(|_, cx| accounts::open_web(cx, |web| web.account())),
            ),
            Row::SignIn => menu.separator().item(
                MenuItem::new(copy::SIGN_IN)
                    .icon(|ink| icon(IconName::SignIn, 16., ink))
                    .on_select(|_, cx| accounts::sign_in(cx)),
            ),
            Row::ViewPremium => menu.item(
                MenuItem::new(copy::VIEW_PREMIUM)
                    .icon(|ink| icon(IconName::Sparkle, 16., ink))
                    .on_select(|_, cx| accounts::open_web(cx, |web| web.premium())),
            ),
            Row::Health => {
                let shell = shell.clone();
                let health_label = health_label.to_string();
                menu.separator().item(
                    MenuItem::new(copy::HEALTH)
                        .icon(|ink| icon(IconName::Pulse, 16., ink))
                        .end(move |_| {
                            StatusDot::new("account-menu-health")
                                .tone(health)
                                .label(health_label.clone())
                                .pulse(health_pulse)
                                .into_any_element()
                        })
                        .on_select(move |window, cx| {
                            let _ = shell.update(cx, |shell, cx| {
                                shell.open_page(PageId::Diagnostics, window, cx)
                            });
                        }),
                )
            }
            Row::Settings => {
                let shell = shell.clone();
                menu.item(
                    MenuItem::new(copy::SETTINGS)
                        .icon(|ink| icon(IconName::GearSix, 16., ink))
                        .on_select(move |window, cx| {
                            let _ = shell.update(cx, |shell, cx| {
                                shell.open_page(PageId::Settings, window, cx)
                            });
                        }),
                )
            }
            Row::SignOut => menu,
        };
    }
    if signed_in {
        menu = menu.separator().item(
            MenuItem::new(copy::SIGN_OUT)
                .tone(MenuItemTone::Destructive)
                .icon(|ink| icon(IconName::SignOut, 16., ink))
                .disabled(locked)
                .on_select(|_, cx| {
                    let live = live(cx);
                    accounts::sign_out(cx, live)
                }),
        );
        if locked {
            menu = menu.label(copy::SIGN_OUT_LOCKED);
        }
    }
    menu
}

/// The sidebar's account row: its trigger, and the menu it opens.
/// `picture` is the account's face once the cache has it ([`AccountFace`]).
#[allow(clippy::too_many_arguments)]
pub fn row(
    state: &AccountsState,
    picture: Option<ImageSource>,
    needs_sign_in: bool,
    health: StatusTone,
    health_label: impl Into<String>,
    health_pulse: bool,
    shell: WeakEntity<Shell>,
    t: &Theme,
) -> impl IntoElement {
    let account = state.account.clone();
    let tier = state.tier_label();
    let name = account.display_name();
    let health_label = health_label.into();
    let trigger_face = if account.is_signed_in() {
        // `size-5`: a 20 px face, so the initials keep the 11 px floor.
        face(&name, picture.clone()).xs().into_any_element()
    } else {
        icon(IconName::UserCircle, 16., hsla(t.muted_foreground)).into_any_element()
    };
    // `ACCOUNT_MENU_TRIGGER_CLASS`: `h-7` with a 6 px side pad (`px-1.5`).
    let trigger = Button::new("account-menu-trigger")
        .variant(ButtonVariant::Ghost)
        .dense(true)
        .accessibility_label(name.clone())
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .min_w(px(0.))
                .child(trigger_face)
                // Electron's trigger (`account-menu-trigger.tsx`): a 28 px
                // row with the name at `text-xs font-medium`, 12/16 px.
                .child(
                    div()
                        .truncate()
                        .type_scale(text::META)
                        .font_weight(FontWeight::MEDIUM)
                        .child(name),
                )
                // P025: bare, so the trigger's name stays the words it shows;
                // the Go Live check, the toast and the chat row say why.
                .when(needs_sign_in, |row| {
                    row.child(StatusDot::new("account-needs-sign-in").tone(StatusTone::Warn))
                }),
        );
    DropdownMenu::new("account-menu")
        .trigger(trigger)
        .menu(move |_: &mut Window, cx: &mut App| {
            build_menu(
                &account,
                picture.clone(),
                tier,
                health,
                &health_label,
                health_pulse,
                &shell,
                cx,
            )
        })
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use gpui::{Image, ImageFormat};
    use videorc_protocol::{AccountStatus, VideorcAccountSnapshot};

    use super::*;

    const URL: &str = "https://videorc.com/api/account/avatar/u1/face.png";

    /// A 1×1 PNG: the fake account's picture.
    const TINY_PNG: &[u8] = &[
        0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1f,
        0x15, 0xc4, 0x89, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9c, 0x63, 0xf8,
        0xcf, 0xc0, 0xf0, 0x1f, 0x00, 0x05, 0x00, 0x01, 0xff, 0x89, 0x99, 0x3d, 0x1d, 0x00, 0x00,
        0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
    ];

    fn account(avatar_url: Option<&str>) -> Account {
        Account::from_snapshot(Some(&VideorcAccountSnapshot {
            status: AccountStatus::SignedIn,
            username: Some("fixture".into()),
            display_name: Some("Test Person".into()),
            email: None,
            avatar_url: avatar_url.map(str::to_string),
        }))
    }

    fn png() -> Picture {
        Picture::Ready {
            image: Arc::new(Image::from_bytes(ImageFormat::Png, TINY_PNG.to_vec())),
            route: None,
        }
    }

    #[test]
    fn an_account_with_a_picture_fetches_it_once_and_shows_it() {
        let mut state = AccountFace::default();
        let (old, fetch) = state.follow(&account(Some(URL)));
        assert!(old.is_none());
        assert_eq!(fetch.as_deref(), Some(URL));
        // Loading: the initials.
        assert!(state.image().is_none());
        // The same account again fetches nothing.
        assert_eq!(state.follow(&account(Some(URL))).1, None);
        assert_eq!(state.settle(URL, Some(png())), None);
        assert!(state.image().is_some());
    }

    #[test]
    fn no_picture_signed_out_or_a_refusal_shows_the_initials() {
        let mut state = AccountFace::default();
        assert_eq!(state.follow(&account(None)).1, None);
        assert!(state.image().is_none());
        assert_eq!(state.follow(&Account::SignedOut).1, None);
        assert!(state.image().is_none());

        // The cache refuses: asked again after 5, 20 and 60 s, then left.
        state.follow(&account(Some(URL)));
        let delays: Vec<_> = (0..4).map(|_| state.settle(URL, None)).collect();
        assert_eq!(
            delays,
            [
                Some(Duration::from_secs(5)),
                Some(Duration::from_secs(20)),
                Some(Duration::from_secs(60)),
                None
            ]
        );
        assert!(state.retries(URL));
        assert!(state.image().is_none());
    }

    #[test]
    fn a_changed_picture_drops_the_old_one_and_a_late_answer() {
        let mut state = AccountFace::default();
        state.follow(&account(Some(URL)));
        state.settle(URL, Some(png()));
        let next = "https://lh3.googleusercontent.com/a/face";
        let (old, fetch) = state.follow(&account(Some(next)));
        assert!(old.is_some_and(|old| old.ready().is_some()));
        assert_eq!(fetch.as_deref(), Some(next));
        // The old URL's answer arrives late: ignored.
        assert_eq!(state.settle(URL, Some(png())), None);
        assert!(state.image().is_none());
        assert!(!state.retries(URL));
        // Signing out forgets the picture.
        let (old, fetch) = state.follow(&Account::SignedOut);
        assert!(old.is_some());
        assert_eq!(fetch, None);
        assert!(state.image().is_none());
    }

    #[test]
    fn the_face_draws_the_picture_once_loaded_and_the_initials_otherwise() {
        // A loaded picture: drawn instead of the initials.
        assert!(matches!(
            face_content("Test Person", png().ready()),
            FaceContent::Picture(_)
        ));
        // None yet, none at all, or refused: Electron's monogram.
        let initials = |name: &str| match face_content(name, None) {
            FaceContent::Initials(initials) => initials,
            FaceContent::Picture(_) => panic!("a picture without one"),
        };
        assert_eq!(initials("Test Person"), "TP");
        assert_eq!(initials("@fixture"), "F");
        assert_eq!(initials(""), "?");
        // End to end through the state: loading, then loaded, then refused.
        let mut state = AccountFace::default();
        state.follow(&account(Some(URL)));
        assert!(matches!(
            face_content("Test Person", state.image()),
            FaceContent::Initials(_)
        ));
        state.settle(URL, Some(png()));
        assert!(matches!(
            face_content("Test Person", state.image()),
            FaceContent::Picture(_)
        ));
        state.follow(&account(Some("https://example.com/refused.png")));
        state.settle("https://example.com/refused.png", None);
        assert!(matches!(
            face_content("Test Person", state.image()),
            FaceContent::Initials(_)
        ));
    }
}
