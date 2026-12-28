//! Chat rows and their menus (P966–P969, P1268): ManagerRow chrome, the ⋯
//! menu from `pane::row_menu`, and the person right-click menu (About /
//! Same person / Mark as bot). A click on the row and ⋯ Highlight put the
//! message on stream; a right-click on a link in the words opens the same
//! menu with the link's part (Open link / Copy link) above the person's.
//! Remove from chat runs the Studio's moderation request after the 3 s Undo
//! toast.

use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    AnyElement, App, IntoElement, Role, SharedString, Toggled, Window, div, prelude::*, px,
};
use videorc_app_core::buddy::community::{X_SELF_LINK_REASON, chat_row_person};
use videorc_app_core::chat::highlight::{
    RowHighlight, RowPhase, RowSurface, StatusChip, row_surface,
};
use videorc_app_core::chat::model::{LiveChatMessage, LiveChatProviderState};
use videorc_app_core::stream_manager::links::ChatLink;
use videorc_app_core::stream_manager::pane::{
    self, RowAction, RowMenuInputs, copy_text, row_menu, row_menu_label,
};
use videorc_app_core::stream_manager::removal::{
    ModerationOperation, remove_from_chat_available, remove_from_chat_blocked_reason,
};
use videorc_app_core::stream_manager::rows::{ManagerRow, RowMark};
use videorc_kit::tabular_nums::TabularNums;
use videorc_kit::{
    ChatPlatform,
    avatar::Avatar,
    badge::{Badge, BadgeVariant},
    chrome::focus_ring,
    context_menu::ContextMenu,
    dropdown_menu::{Menu, MenuItem},
    icon::{IconName, icon},
    kebab_menu::{KebabMenu, KebabMenuItem, KebabReveal},
    platform_glyph::{PlatformMark, VerifiedCheck, VerifiedKind},
    theme::hsla,
    tokens::{Theme, radius},
    tooltip::tooltip,
};

use super::person_card::PersonCardTarget;
use crate::screens::chat_media::{self, BodyExtras, Picture};

/// Person-menu words (Electron `ChatPersonMenu`).
const SAME_PERSON: &str = "Same person as…";
const MARK_AS_BOT: &str = "Mark as bot";

/// What a row's click and its ⋯ Highlight ask the pane for, by message id.
pub type OnHighlight = Rc<dyn Fn(&str, &mut Window, &mut App)>;
/// ⋯ Reply (`R`), by author name.
pub type OnReply = Rc<dyn Fn(&str, &mut Window, &mut App)>;
/// ⋯ Copy / Copy link, with text and optional link-failure flag.
pub type OnCopy = Rc<dyn Fn(String, bool, &mut Window, &mut App)>;
/// ⋯ Open link, with raw href validated through `openable_chat_link`.
pub type OnOpenLink = Rc<dyn Fn(String, &mut Window, &mut App)>;
/// ⋯ Remove from chat, by message id.
pub type OnRemove = Rc<dyn Fn(&str, &mut Window, &mut App)>;
/// Focusing or clicking a row selects it in the roving chat list (P966).
pub type OnSelectRow = Rc<dyn Fn(&str, &mut Window, &mut App)>;
/// Right-click "About {name}" / "Same person as…" (P968, P1006).
pub type OnPerson = Rc<dyn Fn(PersonCardTarget, bool, &mut Window, &mut App)>;
/// Right-click "Mark as bot" (P969).
pub type OnMarkAsBot = Rc<dyn Fn(PersonCardTarget, &mut Window, &mut App)>;

/// Bundled row callbacks passed from `ChatPane` into `chat_row`.
#[derive(Clone)]
pub(super) struct RowCallbacks {
    pub on_highlight: OnHighlight,
    pub on_reply: OnReply,
    pub on_copy: OnCopy,
    pub on_open_link: OnOpenLink,
    pub on_remove: OnRemove,
    pub on_select: OnSelectRow,
    pub on_person: OnPerson,
    pub on_mark_as_bot: OnMarkAsBot,
}

/// What a link's right-click menu runs, in the Stream Manager's chat and in
/// the Studio's.
#[derive(Clone)]
pub(crate) struct LinkMenuCallbacks {
    pub on_open_link: OnOpenLink,
    pub on_copy: OnCopy,
    pub on_person: OnPerson,
    pub on_mark_as_bot: OnMarkAsBot,
}

impl RowCallbacks {
    fn link_menu(&self) -> LinkMenuCallbacks {
        LinkMenuCallbacks {
            on_open_link: self.on_open_link.clone(),
            on_copy: self.on_copy.clone(),
            on_person: self.on_person.clone(),
            on_mark_as_bot: self.on_mark_as_bot.clone(),
        }
    }
}

fn menu_icon(name: &'static str) -> IconName {
    match name {
        "livestream" => IconName::Broadcast,
        "send" => IconName::PaperPlaneRightFill,
        "user" => IconName::UserCircle,
        "external-link" => IconName::ArrowSquareOut,
        "copy" => IconName::Copy,
        "delete" => IconName::Trash,
        _ => IconName::DotsThreeBold,
    }
}

/// One chat row: body + ⋯ menu, wrapped in the person right-click menu.
#[allow(
    clippy::too_many_arguments,
    reason = "Explicit screen assembly inputs keep independent view state and callbacks visible"
)]
pub(super) fn chat_row(
    t: &Theme,
    message: &Arc<LiveChatMessage>,
    highlight: RowHighlight,
    live: bool,
    can_reply: bool,
    active_focused: bool,
    mention_names: &[String],
    providers: &[LiveChatProviderState],
    operation: Option<&ModerationOperation>,
    requesting: bool,
    pictures: &HashMap<String, Picture>,
    painted_images: &super::image_proof::PaintedImages,
    callbacks: &RowCallbacks,
    mark: Option<RowMark>,
) -> AnyElement {
    let surface = row_surface(&highlight);
    let mut view = ManagerRow::new(message, highlight, live, mention_names);
    view.mark = mark;
    let highlightable = view.row.highlightable;
    let person = chat_row_person(message);
    let person_target = person.as_ref().map(PersonCardTarget::of);
    let blocked = remove_from_chat_blocked_reason(message, providers);
    let eligible_for_removal = live && remove_from_chat_available(message, operation, requesting);
    let available = eligible_for_removal && blocked.is_none();
    let remove_reason = eligible_for_removal.then_some(blocked.as_deref()).flatten();
    let inputs = RowMenuInputs {
        highlightable,
        on_stream: view.row.phase == RowPhase::Live,
        can_reply,
        about_name: person.as_ref().map(|p| p.name.as_str()),
        removable: available,
        remove_reason,
    };
    let kebab_items: Vec<KebabMenuItem> = row_menu(message, inputs)
        .into_iter()
        .enumerate()
        .map(|(idx, item)| {
            let id: SharedString = match &item.action {
                RowAction::Highlight => "highlight".into(),
                RowAction::Reply => "reply".into(),
                RowAction::About => "about".into(),
                RowAction::OpenLink(_) => format!("open-link-{idx}").into(),
                RowAction::CopyLink(_) => format!("copy-link-{idx}").into(),
                RowAction::Copy => "copy".into(),
                RowAction::Remove => "remove".into(),
            };
            let action = item.action.clone();
            let icon_name = menu_icon(item.icon);
            let text = copy_text(message);
            let message_id = message.id.clone();
            let author_name = message.author_name.clone();
            let target = person_target.clone();
            let callbacks = callbacks.clone();
            let mut kebab = KebabMenuItem::new(id, item.label, move |window, app| match &action {
                RowAction::Highlight => (callbacks.on_highlight)(&message_id, window, app),
                RowAction::Reply => (callbacks.on_reply)(&author_name, window, app),
                RowAction::About => {
                    if let Some(target) = target.clone() {
                        (callbacks.on_person)(target, false, window, app);
                    }
                }
                RowAction::OpenLink(href) => (callbacks.on_open_link)(href.clone(), window, app),
                RowAction::CopyLink(href) => (callbacks.on_copy)(href.clone(), true, window, app),
                RowAction::Copy => (callbacks.on_copy)(text.clone(), false, window, app),
                RowAction::Remove => (callbacks.on_remove)(&message_id, window, app),
            })
            .icon(move |color| icon(icon_name, 14., color))
            .destructive(item.destructive)
            .disabled(item.disabled);
            if let Some(reason) = item.reason {
                kebab = kebab.disabled_reason(reason);
            }
            if item.separated {
                kebab = kebab.group("destructive");
            }
            kebab
        })
        .collect();

    let author = view.row.author.clone();
    let body = row_body(
        &view,
        &message.platform,
        live,
        pictures,
        painted_images,
        person_target.as_ref(),
        callbacks,
    );
    let message_id = message.id.clone();
    let on_select = callbacks.on_select.clone();
    let on_highlight = callbacks.on_highlight.clone();
    let row = div()
        .id(SharedString::from(format!("chat-row-{}", view.row.id)))
        .group(SharedString::from(format!("chat-row-{}", view.row.id)))
        .w_full()
        .flex()
        .items_start()
        .gap(px(2.))
        .px(px(4.))
        .py(px(4.))
        .rounded(px(radius::ROW))
        // On stream: the kit's muted fill, never an outline; it goes with
        // the card (owner fix list, 2026-12-17).
        .when(surface == RowSurface::OnStream, |row| row.bg(hsla(t.muted)))
        // The keyboard's ring only: a click selects the row without one.
        .when(active_focused, |row| row.shadow(vec![focus_ring(t)]))
        // The body is the click (`comment-row.tsx`'s plate); the ⋯ menu
        // beside it keeps its own.
        .child(
            div()
                .id(SharedString::from(format!("chat-row-body-{}", view.row.id)))
                .role(if highlightable {
                    Role::Button
                } else {
                    Role::ListItem
                })
                .aria_label(view.row.name.clone())
                .when(highlightable, |plate| {
                    plate
                        .aria_description(view.row.description.clone())
                        .aria_toggled(if view.row.phase == RowPhase::Live {
                            Toggled::True
                        } else {
                            Toggled::False
                        })
                        .cursor_pointer()
                })
                .flex_1()
                .min_w(px(0.))
                .on_click(move |_, window, app| {
                    on_select(&message_id, window, app);
                    if highlightable {
                        on_highlight(&message_id, window, app);
                    }
                })
                .child(body),
        )
        .child(
            KebabMenu::new(
                SharedString::from(format!("chat-row-menu-{}", view.row.id)),
                kebab_items,
            )
            .label(row_menu_label(&author))
            .reveal(KebabReveal::Hover),
        );

    let Some(target) = person_target else {
        return row.into_any_element();
    };
    let callbacks = callbacks.link_menu();

    ContextMenu::new(
        SharedString::from(format!("chat-person-{}", view.row.id)),
        row,
    )
    .menu(move |_, _| person_part(Menu::new(), target.clone(), &callbacks))
    .into_any_element()
}

/// The person's part of a row's right-click menu, added to `menu`: the whole
/// menu beside a link, and what follows the link's part on one.
fn person_part(menu: Menu, target: PersonCardTarget, callbacks: &LinkMenuCallbacks) -> Menu {
    let on_person = callbacks.on_person.clone();
    let on_mark_as_bot = callbacks.on_mark_as_bot.clone();
    let x = target.platform == "x";
    let name = target.name.clone();
    let about_target = target.clone();
    let link_target = target.clone();
    let bot_target = target;
    let on_link = on_person.clone();
    let mut same = MenuItem::new(SAME_PERSON)
        .disabled(x)
        .on_select(move |window, cx| {
            on_link(link_target.clone(), true, window, cx);
        });
    if x {
        same = same.disabled_reason(X_SELF_LINK_REASON);
    }
    menu.label(name.clone())
        .item(
            MenuItem::new(format!("About {name}")).on_select(move |window, cx| {
                on_person(about_target.clone(), false, window, cx);
            }),
        )
        .item(same)
        .item(MenuItem::new(MARK_AS_BOT).on_select(move |window, cx| {
            on_mark_as_bot(bot_target.clone(), window, cx);
        }))
}

/// The right-click menu on a link: where it goes, Open link and Copy link
/// (`comment-row.tsx`'s `ChatLink`, plan 151 D10), then the person's part
/// under a line. Electron shows the link's part alone; the owner asked for
/// both in one menu (2026-12-24). A left click on the link stays the row's.
fn link_menu(
    link: &ChatLink,
    person: Option<&PersonCardTarget>,
    callbacks: &LinkMenuCallbacks,
) -> Menu {
    let open = callbacks.on_open_link.clone();
    let copy = callbacks.on_copy.clone();
    let open_href = link.href.clone();
    let copy_href = link.href.clone();
    let menu = Menu::new()
        .label(link.host.clone())
        .item(
            MenuItem::new(pane::copy::OPEN_LINK)
                .icon(|color| icon(menu_icon("external-link"), 14., color))
                .on_select(move |window, cx| open(open_href.clone(), window, cx)),
        )
        .item(
            MenuItem::new(pane::copy::COPY_LINK)
                .icon(|color| icon(menu_icon("copy"), 14., color))
                .on_select(move |window, cx| copy(copy_href.clone(), true, window, cx)),
        );
    match person {
        Some(target) => person_part(menu.separator(), target.clone(), callbacks),
        None => menu,
    }
}

/// Puts [`link_menu`] around each link of the row `row_id` (`chat_media`'s
/// [`LinkMenu`](chat_media::LinkMenu)).
pub(crate) fn with_link_menu(
    row_id: &str,
    person: Option<&PersonCardTarget>,
    callbacks: LinkMenuCallbacks,
) -> impl Fn(usize, &ChatLink, AnyElement) -> AnyElement + use<> {
    let row_id = row_id.to_string();
    let person = person.cloned();
    move |index, link, words| {
        let key = format!("chat-link-{row_id}-{index}");
        let (link, person, callbacks) = (link.clone(), person.clone(), callbacks.clone());
        ContextMenu::new(SharedString::from(key), words)
            .menu(move |_, _| link_menu(&link, person.as_ref(), &callbacks))
            .into_any_element()
    }
}

/// `CohostMarks`' flag chip (`comment-row.tsx`): the flag's kind in a
/// badge, destructive when high and outlined otherwise, its reason on hover,
/// and a suggested action's words beside it. Only flags reach the rows.
fn flag_chip(row_id: &str, mark: &RowMark) -> AnyElement {
    let chip = div()
        .id(SharedString::from(format!("chat-row-flag-{row_id}")))
        .flex_none()
        .max_w(px(160.))
        .aria_label(format!("{}: {}", mark.text, mark.hint))
        .child(Badge::new(mark.text.clone()).variant(if mark.high {
            BadgeVariant::Destructive
        } else {
            BadgeVariant::Outline
        }));
    let chip = if mark.hint.is_empty() {
        chip
    } else {
        chip.tooltip(tooltip(mark.hint.clone()))
    };
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(4.))
        .child(chip)
        .when(!mark.action.is_empty(), |line| {
            line.child(
                div()
                    .flex_none()
                    .text_size(px(11.))
                    .opacity(0.7)
                    .child(mark.action.clone()),
            )
        })
        .into_any_element()
}

/// `CommentContent` at the Stream Manager's comfortable density: the 40 px
/// avatar (picture, else the monogram), then the name line closed by the
/// 20 px platform mark on the far right, then the words at 15 px.
fn row_body(
    view: &ManagerRow,
    platform: &str,
    live: bool,
    pictures: &HashMap<String, Picture>,
    painted_images: &super::image_proof::PaintedImages,
    person: Option<&PersonCardTarget>,
    callbacks: &RowCallbacks,
) -> AnyElement {
    let with_link_menu = with_link_menu(&view.row.id, person, callbacks.link_menu());
    let observe = |url: &str, slot, element| {
        painted_images.observe(&view.row.id, slot, pictures.get(url), element)
    };
    // While live the time waits for the pointer, like the row's ⋯ (plan 057,
    // D3): a clock on every row is noise mid-stream.
    let group = SharedString::from(format!("chat-row-{}", view.row.id));
    let picture = view
        .row
        .avatar_url
        .as_ref()
        .and_then(|url| pictures.get(url).and_then(Picture::ready));
    let avatar = match picture {
        Some(image) => Avatar::new(view.row.initials.clone()).lg().image(image),
        None => Avatar::new(view.row.initials.clone()).lg(),
    };
    let avatar = match view.row.avatar_url.as_deref() {
        Some(url) => observe(url, "avatar-image", avatar.into_any_element()),
        None => avatar.into_any_element(),
    };
    let affiliation = view.affiliation.as_ref().and_then(|(url, label)| {
        let image = pictures.get(url)?.ready()?;
        Some(observe(
            url,
            "comment-affiliation",
            gpui::img(image)
                .id(SharedString::from(format!(
                    "chat-affiliation-{}",
                    view.row.id
                )))
                .size(px(16.))
                .flex_none()
                .rounded(px(radius::CHIP))
                .object_fit(gpui::ObjectFit::Cover)
                .aria_label(label.clone())
                .into_any_element(),
        ))
    });
    let name_line = div()
        .w_full()
        .min_w(px(0.))
        .flex()
        .items_center()
        .gap(px(6.))
        .child(
            div()
                .min_w(px(0.))
                .overflow_hidden()
                .text_ellipsis()
                .whitespace_nowrap()
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_size(px(14.))
                .line_height(px(20.))
                .child(view.row.author.clone()),
        )
        // X's verified check after the name (`VerifiedCheck`: X's own badge).
        .children(view.verified.map(|(kind, _)| {
            VerifiedCheck::new(
                SharedString::from(format!("verified-{}", view.row.id)),
                match kind {
                    "business" => VerifiedKind::Business,
                    "government" => VerifiedKind::Government,
                    _ => VerifiedKind::Blue,
                },
            )
        }))
        .children(affiliation)
        .children(
            view.roles
                .iter()
                .map(|role| Badge::new(*role).variant(BadgeVariant::Outline)),
        )
        .when(view.first_chat, |line| {
            line.child(Badge::new("First chat").variant(BadgeVariant::Outline))
        })
        .when(view.mentioned, |line| line.child(Badge::new("@you")))
        .children(view.mark.as_ref().map(|mark| flag_chip(&view.row.id, mark)))
        .child(div().flex_1())
        .when(!view.time.is_empty(), |line| {
            line.child(
                div()
                    .flex_none()
                    .text_size(px(11.))
                    .opacity(0.7)
                    .tabular_nums()
                    .when(live, |time| {
                        time.opacity(0.)
                            .group_hover(group.clone(), |style| style.opacity(0.7))
                    })
                    .child(view.time.clone()),
            )
        })
        // The highlight's chips sit just before the platform mark, so the
        // mark never moves when one shows (owner fix list, 2026-12-17).
        .children(view.row.chips.iter().map(|(label, chip)| {
            div()
                .flex_none()
                .child(Badge::new(*label).variant(status_chip_variant(*chip)))
        }))
        // The platform mark closes the line on the far right (plan 165).
        .child(
            div()
                .flex_none()
                .ml(px(4.))
                .child(PlatformMark::new(chat_platform(platform)).size(20.)),
        );
    div()
        .w_full()
        .flex()
        .items_start()
        .gap(px(12.))
        .child(div().flex_none().mt(px(2.)).child(avatar))
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(name_line)
                .when_some(view.reply.clone(), |col, reply| {
                    col.child(div().text_size(px(12.)).opacity(0.7).child(reply))
                })
                .when_some(view.notice.clone(), |col, notice| {
                    col.child(div().text_size(px(15.)).italic().child(notice))
                })
                // P198: emotes and GIFs as pictures (Electron CommentMessageBody).
                .child(chat_media::message_body_observed(
                    &view.pieces,
                    &view.gifs,
                    pictures,
                    15.,
                    96.,
                    BodyExtras {
                        observer: Some(&observe),
                        link_menu: Some(&with_link_menu),
                        ..BodyExtras::default()
                    },
                )),
        )
        .into_any_element()
}

/// A highlight chip's Badge: On stream is the kit's green-dot status chip,
/// dark like every other chip on the dark app.
pub(super) fn status_chip_variant(chip: StatusChip) -> BadgeVariant {
    match chip {
        StatusChip::Neutral => BadgeVariant::Default,
        StatusChip::OnStream => BadgeVariant::Success,
        StatusChip::Destructive => BadgeVariant::Destructive,
    }
}

/// `ChatPlatformIcon`'s platform: the backend's id, anything else custom.
pub(super) fn chat_platform(platform: &str) -> ChatPlatform {
    match platform {
        "youtube" => ChatPlatform::Youtube,
        "twitch" => ChatPlatform::Twitch,
        "kick" => ChatPlatform::Kick,
        "x" => ChatPlatform::X,
        "facebook" => ChatPlatform::Facebook,
        "tiktok" => ChatPlatform::Tiktok,
        "instagram" => ChatPlatform::Instagram,
        _ => ChatPlatform::Custom,
    }
}

/// Offline shell samples so row + menu chrome is reviewable; the chat
/// driver replaces this list once live messages arrive.
pub fn shell_messages() -> Vec<Arc<LiveChatMessage>> {
    vec![
        Arc::new(LiveChatMessage {
            id: "shell-1".into(),
            session_id: "shell".into(),
            platform: "youtube".into(),
            author_name: "Ada".into(),
            message_text: "Ship it!".into(),
            event_type: "message".into(),
            received_at: "2026-11-25T00:00:00Z".into(),
            ..LiveChatMessage::default()
        }),
        Arc::new(LiveChatMessage {
            id: "shell-2".into(),
            session_id: "shell".into(),
            platform: "twitch".into(),
            author_name: "Bo".into(),
            message_text: "hello @orc".into(),
            event_type: "message".into(),
            received_at: "2026-11-25T00:01:00Z".into(),
            ..LiveChatMessage::default()
        }),
    ]
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use gpui::{Context, Modifiers, MouseButton, Render, TestAppContext, VisualTestContext, point};
    use videorc_kit::theme::resolve;

    use super::*;

    type Calls = Rc<RefCell<Vec<String>>>;

    /// One live row at a narrow Stream Manager's width, its callbacks
    /// written down.
    struct OneRow {
        message: Arc<LiveChatMessage>,
        callbacks: RowCallbacks,
    }

    impl Render for OneRow {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let t = resolve(None, window, cx);
            div().w(px(420.)).h(px(400.)).child(chat_row(
                t,
                &self.message,
                RowHighlight::default(),
                true,
                true,
                false,
                &[],
                &[],
                None,
                false,
                &HashMap::new(),
                &super::super::image_proof::PaintedImages::default(),
                &self.callbacks,
                None,
            ))
        }
    }

    fn recorder(calls: &Calls) -> RowCallbacks {
        let note = |name: &'static str| {
            let calls = calls.clone();
            move |what: &str| calls.borrow_mut().push(format!("{name} {what}"))
        };
        let (highlight, reply, copy) = (note("highlight"), note("reply"), note("copy"));
        let (open, remove, select) = (note("open"), note("remove"), note("select"));
        let (person, bot) = (note("person"), note("bot"));
        RowCallbacks {
            on_highlight: Rc::new(move |id, _, _| highlight(id)),
            on_reply: Rc::new(move |author, _, _| reply(author)),
            on_copy: Rc::new(move |text, _, _, _| copy(&text)),
            on_open_link: Rc::new(move |href, _, _| open(&href)),
            on_remove: Rc::new(move |id, _, _| remove(id)),
            on_select: Rc::new(move |id, _, _| select(id)),
            on_person: Rc::new(move |target, same, _, _| {
                let what = if same { "same as" } else { "about" };
                person(&format!("{what} {}", target.name));
            }),
            on_mark_as_bot: Rc::new(move |target, _, _| bot(&target.name)),
        }
    }

    fn mount<'a>(cx: &'a mut TestAppContext, words: &str) -> (Calls, &'a mut VisualTestContext) {
        mount_from(cx, "twitch", Some("ada-1"), words)
    }

    fn mount_from<'a>(
        cx: &'a mut TestAppContext,
        platform: &str,
        author_id: Option<&str>,
        words: &str,
    ) -> (Calls, &'a mut VisualTestContext) {
        cx.update(videorc_kit::init);
        let calls = Calls::default();
        let message = Arc::new(LiveChatMessage {
            id: "m1".into(),
            platform: platform.into(),
            author_id: author_id.map(str::to_string),
            author_name: "Ada".into(),
            message_text: words.into(),
            event_type: "message".into(),
            ..LiveChatMessage::default()
        });
        let callbacks = recorder(&calls);
        let (_, window) = cx.add_window_view(|_, _| OneRow { message, callbacks });
        window.run_until_parked();
        (calls, window)
    }

    fn right_click_link(window: &mut VisualTestContext, selector: &'static str) {
        let link = window.debug_bounds(selector).expect("the link was drawn");
        window.simulate_mouse_down(link.center(), MouseButton::Right, Modifiers::none());
        window.run_until_parked();
    }

    /// What each row of the link's menu does, from the top by keyboard, and
    /// that one more step down is the first row again.
    fn keyboard_walk(calls: &Calls, window: &mut VisualTestContext, rows: usize) -> Vec<String> {
        (1..=rows + 1)
            .map(|downs| {
                right_click_link(window, "chat-link-0");
                window.simulate_keystrokes(&format!("{}enter", "down ".repeat(downs)));
                window.run_until_parked();
                let done = calls.borrow_mut().split_off(0);
                assert_eq!(done.len(), 1, "one row, one action: {done:?}");
                done[0].clone()
            })
            .collect()
    }

    #[gpui::test]
    fn a_right_click_on_a_link_has_the_links_part_then_the_persons(cx: &mut TestAppContext) {
        let (calls, window) = mount(cx, "videorc.com");
        assert_eq!(
            keyboard_walk(&calls, window, 5),
            [
                "open https://videorc.com",
                "copy https://videorc.com",
                "person about Ada",
                "person same as Ada",
                "bot Ada",
                "open https://videorc.com",
            ]
        );
        // Escape closes it and does nothing.
        right_click_link(window, "chat-link-0");
        window.simulate_keystrokes("down escape");
        window.run_until_parked();
        assert!(calls.borrow().is_empty());
    }

    #[gpui::test]
    fn on_x_same_person_stays_disabled_in_the_links_menu(cx: &mut TestAppContext) {
        let (calls, window) = mount_from(cx, "x", Some("ada-1"), "videorc.com");
        assert_eq!(
            keyboard_walk(&calls, window, 4),
            [
                "open https://videorc.com",
                "copy https://videorc.com",
                "person about Ada",
                "bot Ada",
                "open https://videorc.com",
            ]
        );
    }

    #[gpui::test]
    fn a_link_with_no_viewer_behind_it_has_the_links_part_alone(cx: &mut TestAppContext) {
        let (calls, window) = mount_from(cx, "twitch", None, "videorc.com");
        assert_eq!(
            keyboard_walk(&calls, window, 2),
            [
                "open https://videorc.com",
                "copy https://videorc.com",
                "open https://videorc.com",
            ]
        );
    }

    #[gpui::test]
    fn each_link_in_a_message_has_its_own_menu(cx: &mut TestAppContext) {
        // Pieces: "see ", the first link, " or ", the second.
        let (calls, window) = mount(cx, "see videorc.com/a or www.example.com");
        for (selector, keys, wanted) in [
            ("chat-link-1", "down enter", "open https://videorc.com/a"),
            (
                "chat-link-1",
                "down down enter",
                "copy https://videorc.com/a",
            ),
            ("chat-link-3", "down enter", "open https://www.example.com"),
            (
                "chat-link-3",
                "down down enter",
                "copy https://www.example.com",
            ),
        ] {
            right_click_link(window, selector);
            window.simulate_keystrokes(keys);
            window.run_until_parked();
            assert_eq!(calls.borrow_mut().split_off(0), [wanted]);
        }
    }

    #[gpui::test]
    fn a_click_in_the_links_menu_is_not_a_click_on_the_row(cx: &mut TestAppContext) {
        let (calls, window) = mount(cx, "videorc.com");
        let link = window.debug_bounds("chat-link-0").unwrap();
        // A left click on the link is still the row's.
        window.simulate_click(link.center(), Modifiers::none());
        assert_eq!(
            calls.borrow_mut().split_off(0),
            ["select m1", "highlight m1"]
        );
        right_click_link(window, "chat-link-0");
        let menu = window.debug_bounds("menu-scroll").expect("the menu opened");
        // The last row: Mark as bot.
        let last = point(menu.center().x, menu.bottom() - px(16.));
        window.simulate_click(last, Modifiers::none());
        window.run_until_parked();
        assert_eq!(calls.borrow_mut().split_off(0), ["bot Ada"]);
    }

    #[gpui::test]
    fn a_right_click_beside_the_link_is_the_persons(cx: &mut TestAppContext) {
        let (calls, window) = mount(cx, "videorc.com");
        let link = window.debug_bounds("chat-link-0").unwrap();
        let beside = point(link.right() + px(40.), link.center().y);
        window.simulate_mouse_down(beside, MouseButton::Right, Modifiers::none());
        window.run_until_parked();
        window.simulate_keystrokes("down enter");
        window.run_until_parked();
        assert_eq!(calls.borrow_mut().split_off(0), ["person about Ada"]);
    }

    #[gpui::test]
    fn a_long_link_still_wraps_inside_the_row(cx: &mut TestAppContext) {
        let (_, window) = mount(
            cx,
            "https://example.com/a/very/long/path/without/any/spaces/at/all/to/break/on",
        );
        let link = window.debug_bounds("chat-link-0").unwrap();
        assert!(link.right() <= px(420.), "{link:?}");
        assert!(link.size.height >= px(30.), "{link:?}");
    }
}
