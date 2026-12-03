//! Guests → Room's "On the program" (`guests-tab.tsx` RoomProgramOptIns,
//! plan 249 S4/S9; P902–P905): the room's avatar and graphics on a managed
//! show's program, their one home. Each switch shows what the room reports
//! (never an optimistic flip) and sends `cloud.room.presentation.set`
//! (or the avatar's guest opt-in) through the talk-show room host.
//!
//! Also the people's pictures on their rows (`PersonThumb`, P917), read from
//! the same host.

use std::sync::Arc;

use gpui::{
    AnyElement, App, Context, Entity, RenderImage, Role, SharedString, div, prelude::*, px,
};
use videorc_app_core::guests::program::{
    OptInRow, RoomProgramOptInsView, is_managed_show, room_program_opt_ins,
};
use videorc_app_core::guests::view::RoomPerson;
use videorc_app_core::studio::room_media::RoomMedia;
use videorc_app_core::studio::room_presentation::RoomPresentation;
use videorc_kit::icon::{IconName, icon};
use videorc_kit::section_label::SectionLabel;
use videorc_kit::settings_row::{SettingsGroup, SettingsRow};
use videorc_kit::status_dot::StatusDot;
use videorc_kit::switch::Switch;
use videorc_kit::theme::hsla;
use videorc_kit::tokens::Theme;
use videorc_kit::tooltip::tooltip;

use super::{GuestsPanel, tone_to_status};
use crate::screens::studio::show_stage::person_thumb;
use crate::screens::studio::talk_show_host::TalkShowRoomHost;

const ON_THE_PROGRAM: &str = "On the program";
const AVATAR: &str = "Avatar";
const AVATAR_ON_THE_PROGRAM: &str = "Avatar on the program";
const AVATAR_TO_GUESTS: &str = "Show the avatar to guests";
const GRAPHICS: &str = "Graphics";
const GRAPHICS_ON_THE_PROGRAM: &str = "Graphics on the program";

/// Which switch a row holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OptIn {
    Avatar,
    AvatarGuests,
    Graphics,
}

impl OptIn {
    /// The row's and the switch's ui-driver ids (Electron's test ids).
    fn ids(self) -> (&'static str, &'static str) {
        match self {
            Self::Avatar => ("guests-program-avatar", "guests-program-avatar-switch"),
            Self::AvatarGuests => (
                "guests-program-avatar-guests",
                "guests-program-avatar-guests-switch",
            ),
            Self::Graphics => ("guests-program-graphics", "guests-program-graphics-switch"),
        }
    }
}

/// A person's thumb state from the room's media: (camera off, talking).
/// The host's camera is the room's camera; a guest's is what they publish.
pub(super) fn thumb_state(identity: &str, host: bool, media: Option<&RoomMedia>) -> (bool, bool) {
    if host {
        return (media.is_some_and(|media| !media.camera), false);
    }
    let remote =
        media.and_then(|media| media.people.iter().find(|entry| entry.identity == identity));
    (
        remote.is_some_and(|remote| remote.camera_off),
        remote.is_some_and(|remote| remote.speaking),
    )
}

impl GuestsPanel {
    /// Wire the talk-show host: the switches read what the room reports and
    /// send through it; the rows draw its pictures.
    pub fn bind_room_host(&mut self, host: Entity<TalkShowRoomHost>, cx: &mut Context<Self>) {
        cx.observe(&host, |_, _, cx| cx.notify()).detach();
        self.room_host = Some(host);
        cx.notify();
    }

    fn presentation(&self, cx: &App) -> RoomPresentation {
        self.room_host
            .as_ref()
            .map(|host| host.read(cx).room_presentation().clone())
            .unwrap_or_default()
    }

    fn managed_show(&self) -> bool {
        let node = self
            .studio
            .cloud_now()
            .status
            .and_then(|status| status.show)
            .map(|show| show.node_id);
        is_managed_show(node.as_deref())
    }

    /// The section's state, on a managed show only.
    pub(super) fn program_opt_ins(
        &self,
        room_open: bool,
        page_disabled: bool,
        cx: &App,
    ) -> Option<RoomProgramOptInsView> {
        let presentation = self.presentation(cx);
        room_program_opt_ins(
            self.managed_show(),
            room_open,
            page_disabled,
            presentation.avatar.as_ref(),
            presentation.graphics.as_ref(),
        )
    }

    fn flip(&self, opt_in: OptIn, on: bool, cx: &mut App) {
        let Some(host) = self.room_host.clone() else {
            eprintln!("[videorc-app] Guests: the talk-show room host isn't mounted yet");
            return;
        };
        host.update(cx, |host, cx| match opt_in {
            OptIn::Avatar => host.set_room_presentation(None, Some(on), cx),
            OptIn::Graphics => host.set_room_presentation(Some(on), None, cx),
            OptIn::AvatarGuests => host.set_avatar_guests(on, cx),
        });
    }

    /// `guests-program`: "On the program" with its rows.
    pub(super) fn program_section(
        &self,
        view: RoomProgramOptInsView,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let entity = cx.entity();
        let reason = view.disabled_reason;
        let mut group = SettingsGroup::new().row(opt_in_row(
            OptIn::Avatar,
            AVATAR,
            AVATAR_ON_THE_PROGRAM,
            Some(IconName::Sparkle),
            &view.avatar,
            view.disabled,
            reason,
            &entity,
            t,
        ));
        // The guests' switch is no reason's: it is there only once the
        // avatar is on, in an open room.
        if let Some(guests) = &view.avatar_guests {
            group = group.row(opt_in_row(
                OptIn::AvatarGuests,
                AVATAR_TO_GUESTS,
                AVATAR_TO_GUESTS,
                None,
                guests,
                view.disabled,
                None,
                &entity,
                t,
            ));
        }
        group = group.row(opt_in_row(
            OptIn::Graphics,
            GRAPHICS,
            GRAPHICS_ON_THE_PROGRAM,
            Some(IconName::ImageSquare),
            &view.graphics,
            view.disabled,
            reason,
            &entity,
            t,
        ));
        // `FieldSet` + `FieldLegend variant="label"` (`mb-1.5 px-1`).
        div()
            .id("guests-program")
            .role(Role::Group)
            .aria_label(ON_THE_PROGRAM)
            .flex()
            .flex_col()
            .min_w(px(0.))
            .child(
                div()
                    .mb(px(6.))
                    .px(px(4.))
                    .child(SectionLabel::new(ON_THE_PROGRAM)),
            )
            .child(group)
            .into_any_element()
    }

    /// `PersonThumb` for a Guests row (P917): their camera, live, or the
    /// camera-off letter; a green rim while they talk.
    pub(super) fn person_thumb(&self, person: &RoomPerson, t: &Theme, cx: &App) -> AnyElement {
        let host = self.room_host.as_ref().map(|host| host.read(cx));
        let media = host.and_then(|host| host.room_media());
        let (camera_off, speaking) = thumb_state(&person.identity, person.host, media);
        let frame: Option<Arc<RenderImage>> = (!camera_off)
            .then(|| host.and_then(|host| host.person_picture(&person.identity, person.host)))
            .flatten();
        let state = if frame.is_some() {
            "Camera"
        } else if camera_off {
            "Camera off"
        } else {
            "No picture yet"
        };
        let label = if speaking {
            format!("{}: {state}, talking", person.name)
        } else {
            format!("{}: {state}", person.name)
        };
        div()
            .id(SharedString::from(format!(
                "guests-person-thumb-{}",
                person.identity
            )))
            .role(Role::Image)
            .aria_label(SharedString::from(label))
            .flex_none()
            .child(person_thumb(
                &person.identity,
                &person.name,
                frame,
                camera_off,
                speaking,
                t,
            ))
            .into_any_element()
    }
}

/// A `SettingsRow` with its switch; the room-shut reason on the switch's
/// hover (`DisabledReason`).
#[allow(clippy::too_many_arguments)]
fn opt_in_row(
    opt_in: OptIn,
    title: &'static str,
    switch_label: &'static str,
    leading_icon: Option<IconName>,
    row: &OptInRow,
    disabled: bool,
    reason: Option<&'static str>,
    entity: &Entity<GuestsPanel>,
    t: &Theme,
) -> SettingsRow {
    let (row_id, switch_id) = opt_in.ids();
    let switch = Switch::new(switch_id)
        .accessibility_label(switch_label)
        .checked(row.checked)
        .disabled(disabled)
        .on_change({
            let entity = entity.clone();
            move |on, _, cx| entity.update(cx, |panel, cx| panel.flip(opt_in, on, cx))
        });
    let control: AnyElement = match reason {
        Some(reason) => div()
            .id(SharedString::from(format!("{switch_id}-reason")))
            .child(switch)
            .tooltip(tooltip(reason))
            .into_any_element(),
        None => switch.into_any_element(),
    };
    // `OptInLabel`: the icon, the name, and the state as a dot (off needs
    // none: the switch says it).
    let leading = (leading_icon.is_some() || row.tone.is_some()).then(|| {
        div()
            .flex()
            .items_center()
            .gap(px(6.))
            .children(leading_icon.map(|name| icon(name, 16., hsla(t.muted_foreground))))
            .children(row.tone.map(|tone| {
                StatusDot::new(SharedString::from(format!("{row_id}-dot")))
                    .tone(tone_to_status(tone))
            }))
    });
    let mut settings = SettingsRow::new(row_id, title)
        .description(row.description.clone())
        .accessibility_label(switch_label);
    if let Some(leading) = leading {
        settings = settings.label_leading(leading);
    }
    settings.child(control)
}

#[cfg(test)]
mod tests {
    use super::*;
    use videorc_app_core::studio::room_media::RoomPerson as MediaPerson;

    fn media(camera: bool, people: Vec<MediaPerson>) -> RoomMedia {
        RoomMedia {
            camera,
            people,
            ..RoomMedia::default()
        }
    }

    fn remote(identity: &str, camera_off: bool, speaking: bool) -> MediaPerson {
        MediaPerson {
            identity: identity.into(),
            camera_off,
            speaking,
            ..MediaPerson::default()
        }
    }

    #[test]
    fn the_hosts_thumb_follows_the_rooms_camera() {
        let on = media(true, vec![]);
        let off = media(false, vec![]);
        assert_eq!(thumb_state("host:sh", true, Some(&on)), (false, false));
        assert_eq!(thumb_state("host:sh", true, Some(&off)), (true, false));
        // Before the room says anything, nothing is off.
        assert_eq!(thumb_state("host:sh", true, None), (false, false));
    }

    #[test]
    fn a_guests_thumb_reads_what_they_publish() {
        let room = media(
            true,
            vec![remote("g_ada", false, true), remote("g_grace", true, false)],
        );
        assert_eq!(thumb_state("g_ada", false, Some(&room)), (false, true));
        assert_eq!(thumb_state("g_grace", false, Some(&room)), (true, false));
        // Not in the room's media yet: no picture, not off.
        assert_eq!(thumb_state("g_bo", false, Some(&room)), (false, false));
    }

    #[test]
    fn each_switch_has_its_own_ids() {
        let ids = [OptIn::Avatar, OptIn::AvatarGuests, OptIn::Graphics].map(OptIn::ids);
        assert_eq!(
            ids[0],
            ("guests-program-avatar", "guests-program-avatar-switch")
        );
        assert_eq!(ids[1].0, "guests-program-avatar-guests");
        assert_eq!(ids[2].1, "guests-program-graphics-switch");
    }
}
