//! Alert: a flush inline status row on the row radius
//! (`components/ui/alert.tsx`), never a card. One neutral fill for every
//! tone, the icon in the tone and the text monochrome: a tone never tints
//! the row, as it never tints a toast.
//!
//! - The variant is the tone and brings its own icon, at Phosphor's fill
//!   weight. [`Alert::icon`] swaps in a subject's own mark (the microphone, a
//!   platform) and [`Alert::no_icon`] drops it.
//! - Destructive is the one assertive alert (AccessKit's alert role); every
//!   other variant is a polite status line (the status role).
//! - `Quiet` is a neutral note in secondary text. `Locked` says why the
//!   controls under it are off.
//! - A title alone is a message and reads in regular weight; a title over a
//!   description is a heading and reads in medium.

use gpui::{
    AnyElement, App, ElementId, FontWeight, IntoElement, Role, SharedString, Window, div,
    prelude::*, px,
};

use crate::{
    icon::{IconName, icon},
    theme::{Appearance, hsla, resolve, with_alpha},
    tokens::{Color, Theme, radius},
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AlertVariant {
    #[default]
    Default,
    /// The one assertive alert.
    Destructive,
    /// Why the controls under it are off.
    Locked,
    /// A neutral note in secondary text.
    Quiet,
    Success,
    Warning,
}

impl AlertVariant {
    /// The tone's own glyph, from the icon registry's meanings.
    pub fn icon(self) -> IconName {
        match self {
            AlertVariant::Default | AlertVariant::Quiet => IconName::InfoFill,
            AlertVariant::Destructive => IconName::XCircleFill,
            AlertVariant::Locked => IconName::LockFill,
            AlertVariant::Success => IconName::CheckCircleFill,
            AlertVariant::Warning => IconName::WarningFill,
        }
    }

    /// The live-region role the alert announces with.
    pub fn role(self) -> Role {
        if self == AlertVariant::Destructive {
            Role::Alert
        } else {
            Role::Status
        }
    }

    /// The icon's colour: the tone, or secondary text for the neutral tones.
    fn icon_color(self, t: &Theme) -> Color {
        match self {
            AlertVariant::Destructive => t.destructive,
            AlertVariant::Success => t.success,
            AlertVariant::Warning => t.warning,
            AlertVariant::Default | AlertVariant::Locked | AlertVariant::Quiet => {
                t.muted_foreground
            }
        }
    }

    /// The title's colour: secondary for a quiet note or a locked reason.
    fn title_color(self, t: &Theme) -> Color {
        match self {
            AlertVariant::Locked | AlertVariant::Quiet => t.muted_foreground,
            _ => t.foreground,
        }
    }
}

enum AlertIcon {
    Tone,
    /// A subject's glyph, drawn as the tone's own is (fill weight, tone ink).
    Glyph(IconName),
    Own(AnyElement),
    None,
}

#[derive(IntoElement)]
pub struct Alert {
    id: ElementId,
    variant: AlertVariant,
    role: Option<Role>,
    icon: AlertIcon,
    title: Option<SharedString>,
    description: Option<AnyElement>,
    action: Option<AnyElement>,
    /// Controls on the title's own line (`flex flex-wrap items-center
    /// gap-x-3`), in flow: the row grows to them.
    inline_action: Option<AnyElement>,
    appearance: Option<Appearance>,
}

impl Alert {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Alert {
            id: id.into(),
            variant: AlertVariant::Default,
            role: None,
            icon: AlertIcon::Tone,
            title: None,
            description: None,
            action: None,
            inline_action: None,
            appearance: None,
        }
    }

    pub fn variant(mut self, variant: AlertVariant) -> Self {
        self.variant = variant;
        self
    }

    /// Overrides the variant's default live-region role (for example, an
    /// assertive `Role::Alert` on a warning runtime notice).
    pub fn role(mut self, role: Role) -> Self {
        self.role = Some(role);
        self
    }

    /// `AlertTitle`: the message, or the heading over a description.
    pub fn title(mut self, title: impl Into<SharedString>) -> Self {
        self.title = Some(title.into());
        self
    }

    /// `AlertDescription`: secondary text under the title (words, or words
    /// with a link).
    pub fn description(mut self, description: impl IntoElement) -> Self {
        self.description = Some(description.into_any_element());
        self
    }

    /// `AlertAction`: a trailing control in its own column. The text wraps
    /// before the action; when space is tight, the action wraps below it.
    pub fn action(mut self, action: impl IntoElement) -> Self {
        debug_assert!(
            self.action.is_none(),
            "Alert::action already has a value. Pass one row with every button."
        );
        self.action = Some(action.into_any_element());
        self
    }

    /// Controls on the title's line, in flow, as Avatar's invitation draws
    /// them (`col-start-2 flex flex-wrap items-center gap-x-3 gap-y-1.5`, the
    /// alert `pr-3`): the title takes the rest of the line and the row grows
    /// to the controls (Start and × at `xs` make it 46 px). Wraps under the
    /// title when the line is too narrow.
    pub fn inline_action(mut self, action: impl IntoElement) -> Self {
        debug_assert!(
            self.inline_action.is_none(),
            "Alert::inline_action already has a value. Pass one row with every button."
        );
        self.inline_action = Some(action.into_any_element());
        self
    }

    /// A subject's glyph in place of the tone's (Sparkle, UploadSimple,
    /// ArrowsClockwise), at Phosphor's fill weight in the tone's colour, as
    /// Electron's `icon` prop draws every alert icon (`weight="fill"`).
    pub fn glyph(mut self, name: IconName) -> Self {
        self.icon = AlertIcon::Glyph(name);
        self
    }

    /// A subject's own mark in place of the tone's icon, 16 px, drawn as
    /// given (a platform's brand mark).
    pub fn icon(mut self, icon: impl IntoElement) -> Self {
        self.icon = AlertIcon::Own(icon.into_any_element());
        self
    }

    /// No leading icon.
    pub fn no_icon(mut self) -> Self {
        self.icon = AlertIcon::None;
        self
    }

    /// Draws in this appearance instead of the window's (the gallery).
    pub fn appearance(mut self, appearance: Appearance) -> Self {
        self.appearance = Some(appearance);
        self
    }
}

impl RenderOnce for Alert {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = resolve(self.appearance, window, cx);
        let variant = self.variant;
        // Plain GPUI text is not an AccessKit node. Name the live region
        // with its visible title so assistive technology announces it.
        let accessible_title = self.title.clone();
        let has_description = self.description.is_some();
        let leading = match self.icon {
            AlertIcon::Tone => {
                Some(icon(variant.icon(), 16.0, hsla(variant.icon_color(t))).into_any_element())
            }
            AlertIcon::Glyph(name) => {
                Some(icon(name.filled(), 16.0, hsla(variant.icon_color(t))).into_any_element())
            }
            AlertIcon::Own(mark) => Some(mark),
            AlertIcon::None => None,
        };
        // Electron lays the alert out as a grid whose icon spans two rows
        // (`*:[svg]:row-span-2`): beside a single line of text the second row
        // is empty but its `gap-0.5` stays, so the row is 42 px, not 40.
        let lines = usize::from(self.title.is_some()) + usize::from(has_description);
        let empty_row = leading.is_some() && lines == 1;
        // The 16 px icon sits 2 px down, on the first line of 20 px text.
        let leading = leading.map(|mark| {
            div()
                .flex_none()
                .mt(px(2.0))
                .size(px(16.0))
                .flex()
                .items_center()
                .justify_center()
                .child(mark)
        });
        let inline_action = self.inline_action;
        let body = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(2.0))
            .children(self.title.map(|title| {
                let title = div()
                    .text_color(hsla(variant.title_color(t)))
                    .font_weight(if has_description {
                        FontWeight::MEDIUM
                    } else {
                        FontWeight::NORMAL
                    })
                    .child(title);
                match inline_action {
                    Some(action) => div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_x(px(12.0))
                        .gap_y(px(6.0))
                        .child(title.flex_1().min_w_0())
                        .child(div().flex().items_center().gap(px(4.0)).child(action)),
                    None => title,
                }
            }))
            .children(self.description.map(|description| {
                div()
                    .text_color(hsla(t.muted_foreground))
                    .child(description)
            }));
        let has_action = self.action.is_some();
        // Reserve the action's intrinsic width, not a fixed text inset.
        // A useful text column keeps a long action on the next line when
        // narrow; on wide alerts both columns share the row.
        let message = div()
            .flex_1()
            .min_w_0()
            .when(has_action, |message| message.flex_basis(px(240.0)))
            .flex()
            .items_start()
            .gap(px(10.0))
            .children(leading)
            .child(body);
        div()
            .id(self.id)
            .role(self.role.unwrap_or_else(|| variant.role()))
            .when_some(accessible_title, |alert, title| alert.aria_label(title))
            .relative()
            .w_full()
            .flex()
            .flex_wrap()
            .items_start()
            .gap_x(px(10.0))
            .gap_y(px(8.0))
            .px(px(12.0))
            .pt(px(10.0))
            .pb(px(if empty_row { 12.0 } else { 10.0 }))
            .rounded(px(radius::ROW))
            .bg(hsla(with_alpha(t.foreground, 0.04)))
            .text_color(hsla(t.foreground))
            .text_size(px(14.0))
            .line_height(px(20.0))
            .child(message)
            .children(
                self.action
                    .map(|action| div().flex_none().max_w_full().ml_auto().child(action)),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(debug_assertions)]
    #[test]
    #[should_panic(expected = "Alert::action already has a value. Pass one row with every button.")]
    fn action_rejects_repeated_calls() {
        Alert::new("repeated-action").action(div()).action(div());
    }

    #[cfg(debug_assertions)]
    #[test]
    #[should_panic(
        expected = "Alert::inline_action already has a value. Pass one row with every button."
    )]
    fn inline_action_rejects_repeated_calls() {
        Alert::new("repeated-inline-action")
            .inline_action(div())
            .inline_action(div());
    }

    #[test]
    fn only_destructive_is_assertive() {
        for variant in [
            AlertVariant::Default,
            AlertVariant::Locked,
            AlertVariant::Quiet,
            AlertVariant::Success,
            AlertVariant::Warning,
        ] {
            assert_eq!(variant.role(), Role::Status, "{variant:?}");
        }
        assert_eq!(AlertVariant::Destructive.role(), Role::Alert);
    }

    #[test]
    fn explicit_role_overrides_variant_default() {
        let alert = Alert::new("runtime-warning")
            .variant(AlertVariant::Warning)
            .role(Role::Alert);
        assert_eq!(alert.role, Some(Role::Alert));
        let default_alert = Alert::new("default-warning").variant(AlertVariant::Warning);
        assert_eq!(default_alert.role, None);
    }

    #[test]
    fn each_tone_brings_its_glyph() {
        assert_eq!(AlertVariant::Default.icon(), IconName::InfoFill);
        assert_eq!(AlertVariant::Quiet.icon(), IconName::InfoFill);
        assert_eq!(AlertVariant::Destructive.icon(), IconName::XCircleFill);
        assert_eq!(AlertVariant::Locked.icon(), IconName::LockFill);
        assert_eq!(AlertVariant::Success.icon(), IconName::CheckCircleFill);
        assert_eq!(AlertVariant::Warning.icon(), IconName::WarningFill);
    }

    #[test]
    fn a_tone_never_tints_the_row_or_its_text() {
        let t = Appearance::DARK.theme();
        for variant in [
            AlertVariant::Default,
            AlertVariant::Destructive,
            AlertVariant::Success,
            AlertVariant::Warning,
        ] {
            assert_eq!(variant.title_color(t), t.foreground, "{variant:?}");
        }
        assert_eq!(AlertVariant::Quiet.title_color(t), t.muted_foreground);
        assert_eq!(AlertVariant::Locked.title_color(t), t.muted_foreground);
        assert_eq!(AlertVariant::Destructive.icon_color(t), t.destructive);
        assert_eq!(AlertVariant::Quiet.icon_color(t), t.muted_foreground);
    }
}
