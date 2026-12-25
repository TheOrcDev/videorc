//! My avatars (`buddy-library-section.tsx`, plan 170 D16): the official five
//! and the account's own, newest first, the active one marked. Use makes one
//! the avatar; Rename, Edit personality and Delete act on your own; Make it
//! Alive on one that does not move uses it, then opens the Alive creator.
//! Nothing toasts: the card and the look are the confirmation.

use crate::screens::dialogs::submit_on_enter;
use gpui::{
    AnyElement, Context, Focusable, ImageSource, ObjectFit, SharedString, Window, div, img,
    prelude::*, px,
};
use videorc_app_core::buddy::copy as words;
use videorc_app_core::buddy::library::{
    CONTEXT_MAX_CHARS, Card, CardKind, EditKind, NAME_MAX_CHARS, PERSONALITY_MAX_CHARS,
    alive_tag_distinguishes, busy_line, invitation_visible, library_view, save_offer, text_length,
};
use videorc_kit::alert::{Alert, AlertVariant};
use videorc_kit::badge::{Badge, BadgeVariant};
use videorc_kit::button::{Button, ButtonSize, ButtonVariant};
use videorc_kit::dialog::{Dialog, DialogSize};
use videorc_kit::icon::{IconName, icon};
use videorc_kit::input::Input;
use videorc_kit::kebab_menu::{KebabMenu, KebabMenuItem, KebabReveal};
use videorc_kit::label::{static_text, static_text_with_id};
use videorc_kit::media_card::MediaCard;
use videorc_kit::page::Gallery;
use videorc_kit::panel_section::PanelSection;
use videorc_kit::skeleton::Skeleton;
use videorc_kit::spinner::Spinner;
use videorc_kit::tabular_nums::TabularNums;
use videorc_kit::textarea::Textarea;
use videorc_kit::theme::{self, TypeScale, hsla, with_alpha};
use videorc_kit::tokens::{Theme, radius, text};

use super::{AvatarScreen, pictures};

/// `BuddyPictureCard`'s `p-1.5 gap-1.5` on `MediaCard`.
const CARD_PADDING: f32 = 6.;

pub fn render_library(
    screen: &AvatarScreen,
    window: &mut Window,
    cx: &mut Context<AvatarScreen>,
) -> AnyElement {
    let t = theme::resolve(None, window, cx);
    let library = screen.library.as_ref();
    let persona = screen.persona.as_ref();
    let view = library_view(library, persona);
    let busy = busy_line(library, persona.map(|persona| persona.name.as_str()));
    let offer = save_offer(library, persona, screen.library_alive());
    let invitation = invitation_visible(library, persona, screen.invitation_dismissed);
    let working = screen.working();
    let entity = cx.entity();

    let mut actions = div().flex().items_center().gap(px(6.));
    if view.syncing {
        actions = actions.child(
            Spinner::new("avatar-library-syncing")
                .size(14.)
                .accessibility_label(words::LIBRARY_SYNCING),
        );
    }
    actions = actions.child(
        Button::new("avatar-library-new")
            .variant(ButtonVariant::Outline)
            .size(ButtonSize::Xs)
            .icon(IconName::Sparkle)
            .label(words::LIBRARY_NEW_BUDDY)
            .on_click({
                let entity = entity.clone();
                move |_, _, cx| entity.update(cx, |screen, cx| screen.open_onboarding(cx))
            }),
    );

    let mut column = div().flex().flex_col().gap(px(16.));

    if invitation {
        let start = entity.clone();
        let dismiss = entity.clone();
        column = column.child(
            Alert::new("avatar-library-invitation")
                .glyph(IconName::Sparkle)
                .title(words::LIBRARY_INVITATION)
                // Start and × in the body's row, as Electron draws them.
                .inline_action(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .child(
                            Button::new("avatar-library-invitation-start")
                                .variant(ButtonVariant::Outline)
                                .size(ButtonSize::Xs)
                                .label(words::LIBRARY_INVITATION_ACTION)
                                .on_click(move |_, _, cx| {
                                    start.update(cx, |screen, cx| screen.open_onboarding(cx))
                                }),
                        )
                        .child(
                            Button::new("avatar-library-invitation-dismiss")
                                .variant(ButtonVariant::Ghost)
                                .size(ButtonSize::IconXs)
                                .accessibility_label(words::LIBRARY_DISMISS)
                                .tooltip(words::LIBRARY_DISMISS)
                                .child(icon(IconName::X, 12., hsla(t.muted_foreground)))
                                .on_click(move |_, _, cx| {
                                    dismiss.update(cx, |screen, cx| screen.dismiss_invitation(cx))
                                }),
                        ),
                ),
        );
    }

    if let Some(name) = offer {
        let save = entity.clone();
        column = column.child(
            Alert::new("avatar-library-local-only")
                .glyph(IconName::UploadSimple)
                .title(words::library_local_only(&name))
                .inline_action(
                    Button::new("avatar-library-save-to-library")
                        .variant(ButtonVariant::Outline)
                        .size(ButtonSize::Xs)
                        .label(words::LIBRARY_SAVE_TO_LIBRARY)
                        .disabled(working)
                        .on_click(move |_, _, cx| {
                            save.update(cx, |screen, cx| screen.save_to_library(cx))
                        }),
                ),
        );
    }

    if let Some(line) = busy {
        column = column.child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .type_scale(text::META)
                .text_color(hsla(t.muted_foreground))
                .child(Spinner::new("avatar-library-busy").size(14.))
                .child(
                    div()
                        .min_w(px(0.))
                        .truncate()
                        .child(static_text_with_id("avatar-library-busy-line", line)),
                ),
        );
    }

    if let Some((id, name)) = view.picked_elsewhere.clone() {
        let use_it = entity.clone();
        column = column.child(
            Alert::new("avatar-library-picked-elsewhere")
                .glyph(IconName::ArrowsClockwise)
                .title(words::library_picked_elsewhere(&name))
                .inline_action(
                    Button::new("avatar-library-picked-elsewhere-use")
                        .variant(ButtonVariant::Outline)
                        .size(ButtonSize::Xs)
                        .label(words::LIBRARY_USE)
                        .disabled(working)
                        .on_click(move |_, _, cx| {
                            let id = id.clone();
                            use_it.update(cx, |screen, cx| screen.use_avatar(id, cx))
                        }),
                ),
        );
    }

    let official_tag = alive_tag_distinguishes(&view.official);
    let mut official = Gallery::new("avatar-library-official");
    for card in &view.official {
        official = official.child(card_element(screen, card, official_tag, working, t, cx));
    }
    column = column.child(group(
        words::LIBRARY_OFFICIAL,
        official.into_any_element(),
        t,
    ));

    let mine: Option<AnyElement> = if screen.loading {
        None
    } else if !view.signed_in {
        let sign_in = entity.clone();
        Some(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(12.))
                .child(
                    div()
                        .type_scale(text::META)
                        .text_color(hsla(t.muted_foreground))
                        .child(static_text(crate::app::accounts::videorc_words(
                            words::LIBRARY_SIGNED_OUT,
                            cx,
                        ))),
                )
                .child(
                    Button::new("avatar-library-sign-in")
                        .variant(ButtonVariant::Outline)
                        .size(ButtonSize::Xs)
                        .icon(IconName::SignIn)
                        .label(words::SIGN_IN)
                        .on_click(move |_, _, cx| {
                            sign_in.update(cx, |screen, cx| screen.sign_in(cx))
                        }),
                )
                .into_any_element(),
        )
    } else {
        match view.mine.as_ref() {
            None if view.syncing => Some(
                Gallery::new("avatar-library-mine-loading")
                    .child(placeholder("avatar-library-loading-1"))
                    .child(placeholder("avatar-library-loading-2"))
                    .into_any_element(),
            ),
            // Listing failed: the error below says why, never "empty".
            None if view.error.is_some() => None,
            None => Some(
                div()
                    .type_scale(text::META)
                    .text_color(hsla(t.muted_foreground))
                    .child(static_text(words::LIBRARY_UNAVAILABLE))
                    .into_any_element(),
            ),
            Some(cards) if cards.is_empty() => Some(
                div()
                    .type_scale(text::META)
                    .text_color(hsla(t.subtle))
                    .child(static_text(words::LIBRARY_EMPTY_MINE))
                    .into_any_element(),
            ),
            Some(cards) => {
                let tag = alive_tag_distinguishes(cards);
                let mut mine = Gallery::new("avatar-library-mine");
                for card in cards {
                    mine = mine.child(card_element(screen, card, tag, working, t, cx));
                }
                Some(mine.into_any_element())
            }
        }
    };
    column = column.child(group(
        words::LIBRARY_MINE,
        mine.unwrap_or_else(|| div().into_any_element()),
        t,
    ));

    // A failed sync or action is the section's (plan 174 G-7).
    let dialog_open = screen.edit_want_open || screen.delete_want_open;
    if !dialog_open && let Some(problem) = screen.shown_problem().or(view.error.clone()) {
        column = column.child(
            Alert::new("avatar-library-error")
                .variant(AlertVariant::Destructive)
                .title(problem),
        );
    }

    PanelSection::new("avatar-library")
        .title(words::LIBRARY_TITLE)
        .action(actions)
        .child(column)
        .into_any_element()
}

/// A card still loading (`aspect-[3/4] rounded-row`).
fn placeholder(id: &'static str) -> impl IntoElement {
    Skeleton::new(id)
        .w_full()
        .aspect_ratio(3. / 4.)
        .rounded(px(radius::ROW))
}

/// "Official" / "Made by you" (`LibraryGroup`): an 11 px label over its cards.
fn group(label: &'static str, body: AnyElement, t: &Theme) -> impl IntoElement {
    div()
        .flex()
        .flex_col()
        .gap(px(6.))
        .child(
            div()
                .px(px(2.))
                .type_scale(text::LABEL)
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(hsla(t.subtle))
                .child(static_text(label)),
        )
        .child(body)
}

/// One avatar (`BuddyCard` on `BuddyPictureCard`): its idle pose, name and
/// what it is like, then Use and a menu with the rest. The active one is
/// marked by the card itself; "Alive" shows only where it tells cards apart.
fn card_element(
    screen: &AvatarScreen,
    card: &Card,
    alive_tag: bool,
    working: bool,
    t: &Theme,
    cx: &mut Context<AvatarScreen>,
) -> AnyElement {
    let entity = cx.entity();
    let picture: Option<ImageSource> = match (card.slug.as_deref(), card.idle_url.as_deref()) {
        (Some(slug), _) => pictures::official_idle(slug).map(Into::into),
        (None, Some(url)) => pictures::managed_path(&screen.user_data_dir, url).map(Into::into),
        (None, None) => None,
    };
    let key = card.id.replace([':', '/'], "-");

    // `aspect-square` inside the card's padding and hairline, on
    // `bg-foreground/[0.04]`.
    let frame = div()
        .relative()
        .w_full()
        .aspect_square()
        .overflow_hidden()
        .rounded(px(radius::CHIP))
        .bg(hsla(with_alpha(t.foreground, 0.04)))
        .map(|frame| match picture {
            // `object-contain p-1.5`: GPUI's img ignores its own padding,
            // so a padded box holds it.
            Some(picture) => frame.child(
                div()
                    .size_full()
                    .p(px(6.))
                    .child(img(picture).size_full().object_fit(ObjectFit::Contain)),
            ),
            None => frame.child(
                Skeleton::new(SharedString::from(format!("avatar-card-picture-{key}"))).size_full(),
            ),
        })
        .when(card.busy, |frame| {
            frame.child(div().absolute().top(px(6.)).right(px(6.)).child(
                Spinner::new(SharedString::from(format!("avatar-card-busy-{key}"))).size(14.),
            ))
        });

    let mut title = div().flex().min_w(px(0.)).items_center().gap(px(6.)).child(
        div()
            .flex_1()
            .min_w(px(0.))
            .truncate()
            .text_size(px(14.))
            .line_height(px(20.))
            .font_weight(gpui::FontWeight::MEDIUM)
            .text_color(hsla(t.foreground))
            .child(static_text_with_id(
                SharedString::from(format!("avatar-card-{key}/name")),
                card.name.clone(),
            )),
    );
    if alive_tag && card.alive {
        title = title.child(Badge::new(words::LIBRARY_ALIVE).variant(BadgeVariant::Outline));
    }
    if card.active {
        title = title.child(Badge::new(words::LIBRARY_ACTIVE).variant(BadgeVariant::Outline));
    }

    let mut words_block = div()
        .flex()
        .flex_col()
        .min_w(px(0.))
        .gap(px(2.))
        .px(px(2.))
        .child(title);
    if !card.subtitle.is_empty() {
        // `line-clamp-2 min-h-8`: a one-line tagline keeps two lines' room,
        // so the cards' words start level.
        words_block = words_block.child(
            div()
                .line_clamp(2)
                .text_ellipsis()
                .min_h(px(32.))
                .type_scale(text::META)
                .text_color(hsla(t.muted_foreground))
                .child(static_text_with_id(
                    SharedString::from(format!("avatar-card-{key}/subtitle")),
                    card.subtitle.clone(),
                )),
        );
    }
    if let Some(detail) = card.detail() {
        words_block = words_block.child(
            div()
                .line_clamp(3)
                .text_ellipsis()
                .type_scale(text::META)
                .text_color(hsla(t.muted_foreground))
                .child(static_text_with_id(
                    SharedString::from(format!("avatar-card-{key}/detail")),
                    detail.to_string(),
                )),
        );
    }

    let menu = card.has_menu();
    let mut footer = div().flex().items_center().gap(px(4.));
    if !card.active {
        let id = card.id.clone();
        let use_it = entity.clone();
        footer = footer.child(
            div().flex_1().child(
                Button::new(SharedString::from(format!("avatar-card-use-{key}")))
                    .variant(ButtonVariant::Outline)
                    .size(ButtonSize::Xs)
                    .label(words::LIBRARY_USE)
                    .accessibility_label(words::library_use_label(&card.name))
                    .disabled(working)
                    .on_click(move |_, _, cx| {
                        let id = id.clone();
                        use_it.update(cx, |screen, cx| screen.use_avatar(id, cx))
                    }),
            ),
        );
    } else if menu {
        footer = footer.child(div().flex_1());
    }
    if menu {
        footer = footer.child(
            KebabMenu::new(
                SharedString::from(format!("avatar-card-more-{key}")),
                card_menu(card, entity.clone()),
            )
            .label(words::library_more_label(&card.name))
            .disabled(working)
            .reveal(KebabReveal::Always),
        );
    }

    // `MediaCard`, `selected` for the one in use (the chrome plate); not a
    // button: Use and the menu act.
    MediaCard::new(SharedString::from(format!("avatar-card-{key}")))
        .selected(card.active)
        .gap(px(CARD_PADDING))
        .p(px(CARD_PADDING))
        .child(frame)
        .child(words_block)
        .when(!card.active || menu, |element| element.child(footer))
        .into_any_element()
}

/// Rename and Edit personality for your own; Make it Alive where it does
/// not move; Delete last, in its own group.
fn card_menu(card: &Card, entity: gpui::Entity<AvatarScreen>) -> Vec<KebabMenuItem> {
    let mut items = Vec::new();
    if card.kind == CardKind::Mine {
        let (rename, id) = (entity.clone(), card.id.clone());
        items.push(
            KebabMenuItem::new("rename", words::LIBRARY_RENAME, move |window, cx| {
                let id = id.clone();
                rename.update(cx, |screen, cx| {
                    screen.open_edit(EditKind::Rename, id, window, cx)
                })
            })
            .icon(|ink| icon(IconName::PencilSimple, 16., ink)),
        );
        let (edit, id) = (entity.clone(), card.id.clone());
        items.push(
            KebabMenuItem::new(
                "edit-personality",
                words::LIBRARY_EDIT_PERSONALITY,
                move |window, cx| {
                    let id = id.clone();
                    edit.update(cx, |screen, cx| {
                        screen.open_edit(EditKind::Personality, id, window, cx)
                    })
                },
            )
            .icon(|ink| icon(IconName::NotePencil, 16., ink)),
        );
    }
    if card.can_make_alive {
        let (alive, id, active) = (entity.clone(), card.id.clone(), card.active);
        items.push(
            KebabMenuItem::new("make-alive", words::LIBRARY_MAKE_ALIVE, move |_, cx| {
                let id = id.clone();
                alive.update(cx, |screen, cx| screen.make_alive(id, active, cx))
            })
            .icon(|ink| icon(IconName::Sparkle, 16., ink)),
        );
    }
    if card.kind == CardKind::Mine {
        let (delete, id, name) = (entity, card.id.clone(), card.name.clone());
        items.push(
            KebabMenuItem::new("delete", words::LIBRARY_DELETE, move |_, cx| {
                let (id, name) = (id.clone(), name.clone());
                delete.update(cx, |screen, cx| screen.ask_delete(id, name, cx))
            })
            .icon(|ink| icon(IconName::Trash, 16., ink))
            .destructive(true),
        );
    }
    items
}

/// Rename (sm) or Edit personality with About you (lg). Save is on only
/// when something changed and every field is in bounds.
pub fn edit_dialog(
    screen: &AvatarScreen,
    window: &mut Window,
    cx: &mut Context<AvatarScreen>,
) -> AnyElement {
    let t = theme::resolve(None, window, cx);
    let Some(edit) = screen.edit.as_ref() else {
        return div().into_any_element();
    };
    let rename = edit.form_kind == EditKind::Rename;
    let saving = screen.pending == Some(super::Pending::Update);
    let can_save = edit.form(cx).update_params().is_some();
    let problem = if edit.refused {
        screen.problem.clone()
    } else {
        None
    };
    let entity = cx.entity();
    let cancel = entity.clone();
    let field_label = |label: &'static str| {
        div()
            .text_size(px(14.))
            .line_height(px(20.))
            .font_weight(gpui::FontWeight::MEDIUM)
            .child(static_text(label))
    };
    let help = |line: SharedString| {
        div()
            .type_scale(text::META)
            .text_color(hsla(t.muted_foreground))
            .child(static_text(line))
    };

    let mut body = div().flex().flex_col().gap(px(20.));
    if rename {
        let name = edit.name.read(cx).value();
        body = body.child(
            div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(field_label(words::NAME_LABEL))
                // Enter saves, as the button does, and never closes the
                // dialog under a save in flight (`save_edit` waits for the
                // backend's answer; Win11 VM grind B1). The Edit personality
                // mode's Textareas keep Enter for a new line.
                .child(submit_on_enter(
                    {
                        let entity = entity.clone();
                        move |_, _, cx| entity.update(cx, |screen, cx| screen.save_edit(cx))
                    },
                    Input::new("avatar-library-name", &edit.name)
                        .accessibility_label(words::NAME_LABEL)
                        .invalid(text_length(name.trim()) > NAME_MAX_CHARS),
                ))
                .child(help(words::NAME_HELP.into())),
        );
    } else {
        let personality = text_length(&edit.personality.read(cx).value());
        let context = text_length(&edit.context.read(cx).value());
        body = body
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(field_label(words::PERSONALITY_LABEL))
                    .child(
                        Textarea::new("avatar-library-personality", &edit.personality)
                            .accessibility_label(words::PERSONALITY_LABEL)
                            .invalid(personality > PERSONALITY_MAX_CHARS),
                    )
                    .child(
                        div().flex().justify_end().child(
                            help(words::counter(personality, PERSONALITY_MAX_CHARS).into())
                                .tabular_nums(),
                        ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(field_label(words::ABOUT_LABEL))
                    .child(
                        Textarea::new("avatar-library-about", &edit.context)
                            .accessibility_label(words::ABOUT_LABEL)
                            .invalid(context > CONTEXT_MAX_CHARS),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(help(words::ABOUT_HELP.into()))
                            .child(div().flex_1())
                            .child(
                                help(words::counter(context, CONTEXT_MAX_CHARS).into())
                                    .tabular_nums(),
                            ),
                    ),
            );
    }
    if let Some(problem) = problem {
        body = body.child(
            div()
                .type_scale(text::META)
                .text_color(hsla(t.destructive))
                .child(problem),
        );
    }

    let title = if rename {
        words::LIBRARY_RENAME
    } else {
        words::LIBRARY_EDIT_PERSONALITY
    };
    // The first field takes focus as it opens, as Electron's `autoFocus`.
    let first_field = if rename {
        edit.name.focus_handle(cx)
    } else {
        edit.personality.focus_handle(cx)
    };
    Dialog::new("avatar-library-edit", &screen.edit_handle, title)
        .initial_focus(first_field)
        .size(if rename {
            DialogSize::Sm
        } else {
            DialogSize::Lg
        })
        .child(body)
        .footer(
            Button::new("avatar-library-edit-cancel")
                .variant(ButtonVariant::Ghost)
                .label(words::LIBRARY_CANCEL)
                .disabled(saving)
                .on_click(move |_, _, cx| cancel.update(cx, |screen, cx| screen.close_edit(cx))),
        )
        // Enter on the focused button saves too (never Cancel).
        .footer(submit_on_enter(
            {
                let entity = entity.clone();
                move |_, _, cx| entity.update(cx, |screen, cx| screen.save_edit(cx))
            },
            Button::new("avatar-library-save")
                .label(if saving { words::SAVING } else { words::SAVE })
                .disabled(!can_save || saving)
                .on_click(move |_, _, cx| entity.update(cx, |screen, cx| screen.save_edit(cx))),
        ))
        .into_any_element()
}

/// "Delete {name}?" (the confirm recipe): it closes only once the backend
/// accepted; a refusal shows inside it.
pub fn delete_dialog(
    screen: &AvatarScreen,
    window: &mut Window,
    cx: &mut Context<AvatarScreen>,
) -> AnyElement {
    let t = theme::resolve(None, window, cx);
    let Some(target) = screen.delete.as_ref() else {
        return div().into_any_element();
    };
    let deleting = screen.pending == Some(super::Pending::Delete);
    let problem = if target.refused && !deleting {
        screen.problem.clone()
    } else {
        None
    };
    let entity = cx.entity();
    let cancel = entity.clone();
    let mut dialog = Dialog::new(
        "avatar-library-delete",
        &screen.delete_handle,
        words::library_delete_title(&target.name),
    )
    .description(words::LIBRARY_DELETE_BODY)
    .alert();
    if let Some(problem) = problem {
        dialog = dialog.child(
            div()
                .type_scale(text::META)
                .text_color(hsla(t.destructive))
                .child(problem),
        );
    }
    dialog
        .footer(
            Button::new("avatar-library-delete-cancel")
                .variant(ButtonVariant::Ghost)
                .label(words::LIBRARY_CANCEL)
                .disabled(deleting)
                .on_click(move |_, _, cx| cancel.update(cx, |screen, cx| screen.cancel_delete(cx))),
        )
        .footer(
            Button::new("avatar-library-delete-confirm")
                .variant(ButtonVariant::Destructive)
                .label(if deleting {
                    words::DELETING
                } else {
                    words::LIBRARY_DELETE
                })
                .disabled(deleting)
                .on_click(move |_, _, cx| {
                    entity.update(cx, |screen, cx| screen.confirm_delete(cx))
                }),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use gpui::{Entity, Render, TestAppContext, VisualTestContext, div, prelude::*};
    use videorc_app_core::smoke::gpui_tree::parse_gpui_tree;
    use videorc_app_core::smoke::ui_tree::UiNode;
    use videorc_kit::dialog::{Dialog, DialogHandle};
    use videorc_kit::input::{Input, InputState};

    /// A page with a "Name" field and a dialog over it with a "Name" field of
    /// its own, as Avatar's Profile under My avatars → Rename.
    struct PageWithDialog {
        page_name: Entity<InputState>,
        dialog_name: Entity<InputState>,
        handle: DialogHandle,
    }

    impl Render for PageWithDialog {
        fn render(
            &mut self,
            _: &mut gpui::Window,
            _: &mut gpui::Context<Self>,
        ) -> impl IntoElement {
            div()
                .id("page")
                .size_full()
                .child(Input::new("avatar-name", &self.page_name).accessibility_label("Name"))
                .child(
                    Dialog::new("rename", &self.handle, "Rename").child(
                        Input::new("avatar-library-name", &self.dialog_name)
                            .accessibility_label("Name"),
                    ),
                )
        }
    }

    /// A dialog with a Select and a button with a tooltip, over a page with a
    /// field, beside the shell's toast layer (exposed behind a modal).
    struct DialogWithPopups {
        page_name: Entity<InputState>,
        handle: DialogHandle,
    }

    impl Render for DialogWithPopups {
        fn render(
            &mut self,
            _: &mut gpui::Window,
            _: &mut gpui::Context<Self>,
        ) -> impl IntoElement {
            use gpui::accesskit::Role;
            use videorc_kit::button::Button;
            use videorc_kit::select::Select;
            div()
                .id("page")
                .size_full()
                .child(Input::new("avatar-name", &self.page_name).accessibility_label("Name"))
                .child(
                    Dialog::new("go-live", &self.handle, "Go live")
                        .child(
                            Select::new("privacy")
                                .accessibility_label("Privacy")
                                .option("public", "Public")
                                .option("unlisted", "Unlisted")
                                .value(Some("public".into())),
                        )
                        .child(
                            Button::new("record")
                                .label("Record")
                                .tooltip("Start recording"),
                        ),
                )
                .child(
                    div()
                        .id("toast-layer")
                        .absolute()
                        .inset_0()
                        .aria_exposed_behind_modal()
                        .child(div().id("toast").role(Role::Status).aria_label("Saved")),
                )
        }
    }

    /// A cached view holding a button with a tooltip: drawn again from its
    /// cache while it is not notified.
    struct CachedRecord;

    impl Render for CachedRecord {
        fn render(
            &mut self,
            _: &mut gpui::Window,
            _: &mut gpui::Context<Self>,
        ) -> impl IntoElement {
            use videorc_kit::button::Button;
            div().size_full().child(
                Button::new("record")
                    .label("Record")
                    .tooltip("Start recording"),
            )
        }
    }

    /// A dialog over a page whose body is the cached view.
    struct DialogWithCachedChild {
        page_name: Entity<InputState>,
        handle: DialogHandle,
        child: Entity<CachedRecord>,
    }

    impl Render for DialogWithCachedChild {
        fn render(
            &mut self,
            _: &mut gpui::Window,
            _: &mut gpui::Context<Self>,
        ) -> impl IntoElement {
            use gpui::{StyleRefinement, px};
            div()
                .id("page")
                .size_full()
                .child(Input::new("avatar-name", &self.page_name).accessibility_label("Name"))
                .child(
                    Dialog::new("go-live", &self.handle, "Go live").child(
                        self.child
                            .clone()
                            .cached(StyleRefinement::default().w(px(200.)).h(px(40.))),
                    ),
                )
        }
    }

    /// Every node with this name, hidden or not (what a screen reader's
    /// virtual cursor walks), and whether it sits in a dialog. Both fields
    /// carry gpui-base's one element id (`input-state`), so where they sit is
    /// what tells them apart.
    fn named<'a>(
        node: &'a UiNode,
        label: &str,
        in_dialog: bool,
        out: &mut Vec<(&'a UiNode, bool)>,
    ) {
        if node.label == label {
            out.push((node, in_dialog));
        }
        let in_dialog = in_dialog || node.role == "dialog";
        for child in &node.children {
            named(child, label, in_dialog, out);
        }
    }

    fn tree(window: &mut VisualTestContext) -> UiNode {
        window.run_until_parked();
        let dump = window.update(|window, _| window.debug_a11y_tree_json().unwrap());
        parse_gpui_tree(&dump).unwrap()
    }

    /// Where each "Name" field is: `true` for the dialog's, `false` for the
    /// page's.
    fn names(window: &mut VisualTestContext) -> Vec<bool> {
        let tree = tree(window);
        let mut found = Vec::new();
        named(&tree, "Name", false, &mut found);
        found.into_iter().map(|(_, in_dialog)| in_dialog).collect()
    }

    fn find<'a>(tree: &'a UiNode, label: &str) -> Vec<&'a UiNode> {
        let mut found = Vec::new();
        named(tree, label, false, &mut found);
        found.into_iter().map(|(node, _)| node).collect()
    }

    /// W193 review (Neon): a popup or tooltip a dialog opens is drawn after
    /// it (a deferred draw, a tooltip), yet is inside it: an open Select's
    /// list and options, with focus on them, and a tooltip stay in the tree.
    /// The toast layer stays too (a toast answering a press in the dialog
    /// is still announced); the page behind stays out.
    #[gpui::test]
    fn a_dialogs_popups_tooltips_and_the_toasts_stay_with_assistive_technology(
        cx: &mut TestAppContext,
    ) {
        use gpui::{Modifiers, accesskit::Action, point, px};

        cx.update(videorc_kit::init);
        let (view, window) = cx.add_window_view(|window, cx| DialogWithPopups {
            page_name: cx.new(|cx| InputState::new(window, cx)),
            handle: DialogHandle::new(false),
        });
        window.update(|window, _| window.activate_a11y_in_process());
        window.run_until_parked();
        let handle = view.read_with(window, |view, _| view.handle.clone());
        window.update(|window, cx| handle.open(window, cx));
        let open = tree(window);
        assert!(
            find(&open, "Name").is_empty(),
            "the page is behind the dialog"
        );
        assert_eq!(find(&open, "Saved").len(), 1, "the toast stays");

        // The Select opens (as VoiceOver's press does): its list and options
        // are in the tree and focus is in the list.
        assert!(window.update(|window, cx| window.simulate_a11y_action(
            "Privacy",
            Action::Click,
            cx
        )));
        let listed = tree(window);
        let list: Vec<&UiNode> = {
            let mut all = Vec::new();
            fn walk<'a>(node: &'a UiNode, out: &mut Vec<&'a UiNode>) {
                out.push(node);
                node.children.iter().for_each(|child| walk(child, out));
            }
            walk(&listed, &mut all);
            all
        };
        let listbox = list
            .iter()
            .find(|node| node.role == "list-box")
            .expect("the open Select's list is in the tree");
        let options: Vec<&str> = listbox
            .children
            .iter()
            .map(|node| node.label.as_str())
            .collect();
        assert!(
            options.contains(&"Public") && options.contains(&"Unlisted"),
            "{options:?}"
        );
        assert!(
            listbox.focused || listbox.children.iter().any(|option| option.focused),
            "focus (or the active option) is in the list, not moved back to the dialog"
        );
        assert_eq!(find(&listed, "Saved").len(), 1);
        assert!(find(&listed, "Name").is_empty());

        // Closed again, the pointer rests on Record: its tooltip shows.
        window.simulate_keystrokes("escape");
        let closed = tree(window);
        let record = find(&closed, "Record")
            .into_iter()
            .find_map(|node| node.bounds)
            .expect("Record has bounds");
        let center = point(
            px((record.x + record.width / 2.0) as f32),
            px((record.y + record.height / 2.0) as f32),
        );
        window.simulate_mouse_move(center, None, Modifiers::none());
        window
            .executor()
            .advance_clock(std::time::Duration::from_secs(2));
        window.run_until_parked();
        let tipped = tree(window);
        assert_eq!(
            find(&tipped, "Start recording").len(),
            1,
            "the tooltip over a control in the dialog is in the tree"
        );
        assert!(find(&tipped, "Name").is_empty());
    }

    /// W193 review (Neon): a cached view inside a dialog, drawn again from its
    /// cache while the dialog redraws, still has its tooltip in the dialog:
    /// the tooltip is prepainted fresh every frame, so it keeps the scope the
    /// cache is replayed in.
    #[gpui::test]
    fn a_cached_views_tooltip_stays_in_the_dialog(cx: &mut TestAppContext) {
        use gpui::{Modifiers, point, px};

        cx.update(videorc_kit::init);
        let (view, window) = cx.add_window_view(|window, cx| DialogWithCachedChild {
            page_name: cx.new(|cx| InputState::new(window, cx)),
            handle: DialogHandle::new(false),
            child: cx.new(|_| CachedRecord),
        });
        window.update(|window, _| window.activate_a11y_in_process());
        window.run_until_parked();
        let handle = view.read_with(window, |view, _| view.handle.clone());
        window.update(|window, cx| handle.open(window, cx));
        let open = tree(window);
        let record = find(&open, "Record")
            .into_iter()
            .find_map(|node| node.bounds)
            .expect("Record has bounds");
        let center = point(
            px((record.x + record.width / 2.0) as f32),
            px((record.y + record.height / 2.0) as f32),
        );
        window.simulate_mouse_move(center, None, Modifiers::none());
        window
            .executor()
            .advance_clock(std::time::Duration::from_secs(2));
        assert_eq!(find(&tree(window), "Start recording").len(), 1);

        // The dialog's view redraws; the cached one is not notified, so its
        // prepaint (and the tooltip request) comes from its cache.
        view.update(window, |_, cx| cx.notify());
        let redrawn = tree(window);
        assert_eq!(
            find(&redrawn, "Start recording").len(),
            1,
            "the tooltip stays in the dialog's scope"
        );
        assert!(find(&redrawn, "Name").is_empty(), "the page stays behind");
    }

    /// W193: an open dialog leaves the page behind it out of the
    /// accessibility tree (Radix's `aria-hidden` on the rest of the page), so
    /// a screen reader finds one "Name" field, the dialog's; closed, the
    /// page's is back.
    #[gpui::test]
    fn an_open_dialog_hides_the_page_behind_it_from_assistive_technology(cx: &mut TestAppContext) {
        cx.update(videorc_kit::init);
        let (view, window) = cx.add_window_view(|window, cx| PageWithDialog {
            page_name: cx.new(|cx| InputState::new(window, cx)),
            dialog_name: cx.new(|cx| InputState::new(window, cx)),
            handle: DialogHandle::new(false),
        });
        window.update(|window, _| window.activate_a11y_in_process());
        window.run_until_parked();

        assert_eq!(names(window), vec![false], "closed: only the page's field");

        let handle = view.read_with(window, |view, _| view.handle.clone());
        window.update(|window, cx| handle.open(window, cx));
        assert_eq!(names(window), vec![true], "open: only the dialog's field");
        let open = tree(window);
        let mut dialogs = Vec::new();
        named(&open, "Rename", false, &mut dialogs);
        assert!(
            dialogs.iter().any(|(node, _)| node.role == "dialog"),
            "the dialog itself stays, named"
        );

        window.update(|window, cx| handle.close(window, cx));
        assert!(
            names(window).contains(&false),
            "closed again: the page's field is back"
        );
    }
}
