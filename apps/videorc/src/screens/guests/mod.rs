//! Guests ⌘7 (plan 260 Phase 3, L4): Room, Invite link and Who's here from
//! `videorc_app_core::guests::view` and `wire`, drawn with `videorc-kit`.
//! Words match Electron's guests-tab / guests-view. Separate files (cloud ISO)
//! is plan 249 S22 / P932–P936.

mod iso;
mod program;

use std::sync::Arc;

use gpui::{
    AnyElement, App, Context, Entity, Focusable, SharedString, Window, div, prelude::*, px,
};
use videorc_app_core::guests::channels;
use videorc_app_core::guests::view::{
    self as guests, CloudRoomFacts, GUEST_NAME_MAX_CHARS, GuestsAccess, ManagedOutputProfile,
    NEW_LINK_AFTER_BAN, RoomPerson, ScreenShareAction, Tone, ban_guest_copy, close_room_asks_first,
    declined_line, guest_consent_line, guest_screen_share, guests_access, mic_toggle_label,
    new_link_asks_first, output_profile_chips, quality_status, remove_guest_copy,
    renamed_guest_name, request_device, request_title, room_counts, room_is_full, room_limits,
    room_limits_line, room_people, room_phase_label, unmute_hint,
};
use videorc_app_core::guests::wire::{RecordingStatus, RoomPhase, RoomRequest, RoomStatus};
use videorc_app_core::livestream::cloud_status::CloudStatus;
use videorc_app_core::livestream::copy as livestream_copy;
use videorc_app_core::livestream::talk_show_outputs;
use videorc_app_core::livestream::targets;
use videorc_app_core::notices::{NoticeCommand, ToastRequest};
use videorc_app_core::{BackendClient, Studio};
use videorc_kit::alert::{Alert, AlertVariant};
use videorc_kit::badge::{Badge, BadgeVariant};
use videorc_kit::button::{Button, ButtonSize, ButtonVariant};
use videorc_kit::dialog::{Dialog, DialogHandle, DialogSize};
use videorc_kit::empty::Empty;
use videorc_kit::icon::{IconName, icon};
use videorc_kit::input::{Input, InputState};
use videorc_kit::input_group::{InputGroup, InputGroupAddon};
use videorc_kit::kebab_menu::{KebabMenu, KebabMenuItem, KebabReveal};
use videorc_kit::list_row::{GroupedList, ListRow};
use videorc_kit::panel_section::PanelSection;
use videorc_kit::scroll_area::ScrollArea;
use videorc_kit::settings_row::{SettingsGroup, SettingsRow};
use videorc_kit::status_dot::{StatusDot, StatusTone};
use videorc_kit::switch::Switch;
use videorc_kit::theme::{self, FONT, TypeScale, hsla};
use videorc_kit::tokens::{radius, text};
use videorc_kit::tooltip::tooltip;

use crate::screens::dialogs::submit_on_enter;
use crate::screens::studio::show_stage::PERSON_ROW_PX;
use crate::screens::studio::talk_show_host::TalkShowRoomHost;

pub type AppStudio = Studio<BackendClient>;

const ROOM_SECTION: &str = "Room";
const ROOM_DESCRIPTION: &str = "Guests join from a link in their browser. Nothing to install.";
const INVITE_SECTION: &str = "Invite link";
const WHOS_HERE: &str = "Who's here";
const OPENING: &str = "Opening…";
const CLOSING: &str = "Closing…";
const COPY: &str = "Copy";
const COPIED: &str = "Copied";
const NEW_LINK: &str = "New link";
const MAKING: &str = "Making…";
const MAKE_A_NEW_LINK: &str = "Make a new link?";
const INVITE_PLACEHOLDER: &str = "The link appears when the room opens.";
const INVITE_ARIA: &str = "Invite link";
const WANTS_TO_JOIN: &str = "Wants to join";
const ON_STAGE: &str = "On stage";
const BACKSTAGE: &str = "Backstage";
const LET_IN: &str = "Let in";
const DECLINE: &str = "Decline";
const CANCEL: &str = "Cancel";
const CLOSE_ROOM_CONFIRM_TITLE: &str = "Close the room?";
const OFFLINE_LOCK: &str = "Videorc is reconnecting. These controls come back in a moment.";
const CONSENT_PREFIX: &str = "Guests read this before they ask to join: “";
const CONSENT_SUFFIX: &str = "”";
const RENAME_TITLE: &str = "Rename guest";
const RENAME_NAME: &str = "Name";
const RENAME_DESCRIPTION: &str = "Viewers see it under their tile, and so does the guest.";
const SAVE: &str = "Save";
const REMOVING: &str = "Removing…";
const BANNING: &str = "Banning…";
const UNMUTE_TOAST_ID: &str = "videorc-guests-unmute";
const NEW_LINK_TOAST_ID: &str = "videorc-guests-new-link";

fn cloud_facts(status: Option<&CloudStatus>) -> Option<CloudRoomFacts> {
    status.map(|status| CloudRoomFacts {
        entitled: status.entitled,
        plan: status.plan.clone(),
        allowance: status.allowance.clone(),
        room: status.room.as_ref().and_then(RoomStatus::from_value),
        recording: status
            .recording
            .as_ref()
            .and_then(RecordingStatus::from_value),
    })
}

fn asking_badge(count: usize) -> String {
    if count == 1 {
        "1 wants to join".into()
    } else {
        format!("{count} want to join")
    }
}

fn tone_to_status(tone: Tone) -> StatusTone {
    match tone {
        Tone::Good => StatusTone::Good,
        Tone::Warn => StatusTone::Warn,
        Tone::Error => StatusTone::Error,
        Tone::Live => StatusTone::Live,
        Tone::Neutral => StatusTone::Neutral,
    }
}

/// The room's reported profile in L1's full shape (`talk_show_outputs`), for
/// Electron's exact sentence ("… in a 60 fps stream, …, AAC 160 kbps").
fn full_output_profile(
    status: Option<&CloudStatus>,
) -> Option<talk_show_outputs::ManagedOutputProfile> {
    status
        .and_then(|s| s.show.as_ref())
        .and_then(|show| show.output_profile.as_ref())
        .and_then(|value| serde_json::from_value(value.clone()).ok())
}

fn output_profile(status: Option<&CloudStatus>) -> Option<ManagedOutputProfile> {
    status
        .and_then(|s| s.show.as_ref())
        .and_then(|show| show.output_profile.as_ref())
        .and_then(|value| serde_json::from_value(value.clone()).ok())
}

enum Pending {
    Rename {
        guest_id: String,
        name: String,
        input: Entity<InputState>,
    },
    Remove {
        guest_id: String,
        name: String,
    },
    Ban {
        guest_id: String,
        name: String,
    },
    /// Plan 267 G2: end a guest's own channel.
    StopChannel {
        guest_id: String,
        name: String,
    },
}

/// Plan 267 G2: a guest's own channel on their row.
struct ChannelView {
    chip: String,
    failed: bool,
    problem: Option<String>,
    can_stop: bool,
}

fn channel_view(room: Option<&RoomStatus>, person: &RoomPerson) -> Option<ChannelView> {
    let room = room?;
    let guest_id = person.guest_id.as_deref()?;
    let chip = channels::guest_channel_chip(room, guest_id)?;
    Some(ChannelView {
        chip,
        failed: channels::guest_channel_failed(room, guest_id),
        problem: channels::guest_channel_problem(room, guest_id),
        can_stop: channels::guest_channel_can_stop(room, guest_id),
    })
}

pub struct GuestsPanel {
    studio: Arc<AppStudio>,
    runtime: tokio::runtime::Handle,
    facts: Option<CloudRoomFacts>,
    profile: Option<ManagedOutputProfile>,
    full_profile: Option<talk_show_outputs::ManagedOutputProfile>,
    /// Invite link's read-only field.
    invite: Option<Entity<InputState>>,
    /// `talkShowOutputPlan`: what a room would open with now, or why not.
    output_plan: talk_show_outputs::TalkShowOutputPlan,
    connected: bool,
    /// Debug-only (`guests-page-offline`): drawn as if the engine were
    /// reconnecting, over a connected one.
    smoke_offline: bool,
    session_active: bool,
    opening: bool,
    closing: bool,
    rotating: bool,
    copied: bool,
    busy: bool,
    new_link: DialogHandle,
    close_confirm: DialogHandle,
    rename: DialogHandle,
    confirm: DialogHandle,
    pending: Option<Pending>,
    // Separate files (cloud ISO).
    iso_for_show: Option<String>,
    iso_answer: Option<videorc_app_core::guests::iso::IsoAnswer>,
    iso_status_code: Option<String>,
    iso_status_failed: bool,
    iso_busy: bool,
    iso_asking: bool,
    iso_agreed: bool,
    iso_enable_error: Option<String>,
    iso_row_error: Option<String>,
    iso_enable: DialogHandle,
    iso_close_enable: bool,
    iso_load_generation: u64,
    /// The talk-show room host: "On the program" reads and sends through
    /// it, and the people's thumbs draw its pictures (bound once it exists).
    room_host: Option<Entity<TalkShowRoomHost>>,
}

impl GuestsPanel {
    pub fn new(
        studio: Arc<AppStudio>,
        runtime: tokio::runtime::Handle,
        cx: &mut Context<Self>,
    ) -> Self {
        // Before the first look below: a receiver made in its task counts
        // what changed until that task's first turn as seen, and with nothing
        // after it the page would keep showing what was.
        let mut cloud_rx = studio.cloud();
        let mut studio_rx = studio.watch();
        cx.spawn(async move |this, cx| {
            loop {
                tokio::select! {
                    changed = cloud_rx.changed() => if changed.is_err() { break },
                    changed = studio_rx.changed() => if changed.is_err() { break },
                }
                let _ = this.update(cx, |panel, cx| panel.rebuild(cx));
            }
        })
        .detach();
        let output_plan =
            talk_show_outputs::talk_show_output_plan(&studio.snapshot().settings.capture_doc);
        let mut panel = Self {
            studio,
            runtime,
            facts: None,
            profile: None,
            full_profile: None,
            invite: None,
            output_plan,
            connected: false,
            smoke_offline: false,
            session_active: false,
            opening: false,
            closing: false,
            rotating: false,
            copied: false,
            busy: false,
            new_link: DialogHandle::new(false),
            close_confirm: DialogHandle::new(false),
            rename: DialogHandle::new(false),
            confirm: DialogHandle::new(false),
            pending: None,
            iso_for_show: None,
            iso_answer: None,
            iso_status_code: None,
            iso_status_failed: false,
            iso_busy: false,
            iso_asking: false,
            iso_agreed: false,
            iso_enable_error: None,
            iso_row_error: None,
            iso_enable: DialogHandle::new(false),
            iso_close_enable: false,
            iso_load_generation: 0,
            room_host: None,
        };
        panel.rebuild(cx);
        panel
    }

    /// The invite link's field, holding the room's link (or empty, so its
    /// placeholder shows).
    fn invite_input(
        &mut self,
        url: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<InputState> {
        let input = self
            .invite
            .get_or_insert_with(|| {
                cx.new(|cx| InputState::new(window, cx).placeholder(INVITE_PLACEHOLDER))
            })
            .clone();
        if input.read(cx).value().as_ref() != url {
            let url = url.to_string();
            input.update(cx, |input, cx| input.set_value(url, window, cx));
        }
        input
    }

    fn rebuild(&mut self, cx: &mut Context<Self>) {
        let cloud = self.studio.cloud_now();
        let snapshot = self.studio.snapshot();
        let facts = cloud_facts(cloud.status.as_ref());
        let profile = output_profile(cloud.status.as_ref());
        let full_profile = full_output_profile(cloud.status.as_ref());
        let output_plan = talk_show_outputs::talk_show_output_plan(&snapshot.settings.capture_doc);
        let connected = self.studio.is_connected();
        let session_active = snapshot.session.is_session_active();
        if self.facts != facts
            || self.profile != profile
            || self.full_profile != full_profile
            || self.output_plan != output_plan
            || self.connected != connected
            || self.session_active != session_active
        {
            self.facts = facts;
            self.profile = profile;
            self.full_profile = full_profile;
            self.output_plan = output_plan;
            self.connected = connected;
            self.session_active = session_active;
            let phase = self
                .facts
                .as_ref()
                .and_then(|f| f.room.as_ref())
                .map(|r| r.phase);
            if phase == Some(RoomPhase::Open) || phase == Some(RoomPhase::Closed) {
                self.opening = false;
            }
            if phase == Some(RoomPhase::Closed) {
                self.closing = false;
            }
            cx.notify();
        }
        self.sync_iso_show(cx);
        if self.connected
            && self
                .room()
                .is_some_and(|room| room.phase == RoomPhase::Open)
            && self.iso_answer.is_none()
            && self.iso_status_code.is_none()
            && !self.iso_status_failed
            && self.show_id().is_some()
        {
            self.load_iso(cx);
        }
    }

    fn room(&self) -> Option<&RoomStatus> {
        self.facts.as_ref().and_then(|f| f.room.as_ref())
    }

    fn host_identity(&self) -> Option<String> {
        let status = self.studio.cloud_now().status?;
        let show_id = status.show.as_ref()?.id.as_str();
        let open = self.room().is_some_and(|r| r.phase == RoomPhase::Open);
        open.then(|| format!("host:{show_id}"))
    }

    fn open_room(&mut self, cx: &mut Context<Self>) {
        if self.opening {
            return;
        }
        self.opening = true;
        cx.notify();
        let studio = self.studio.clone();
        let runtime = self.runtime.clone();
        let snapshot = studio.snapshot();
        let platforms: Vec<String> = {
            let mut seen = std::collections::BTreeSet::new();
            targets::targets(&snapshot.settings.capture_doc)
                .into_iter()
                .filter(|t| t.enabled)
                .filter_map(|t| seen.insert(t.platform.clone()).then_some(t.platform))
                .collect()
        };
        let title = studio
            .details_now()
            .draft
            .as_ref()
            .map(|d| d.title.trim().to_string())
            .filter(|t| !t.is_empty());
        cx.spawn(async move |this, cx| {
            runtime
                .spawn(async move { studio.open_talk_room(title, platforms).await })
                .await
                .ok();
            let _ = this.update(cx, |this, cx| {
                this.opening = false;
                this.rebuild(cx);
            });
        })
        .detach();
    }

    fn ask_or_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.closing {
            return;
        }
        if close_room_asks_first(self.facts.as_ref()) {
            self.close_confirm.open(window, cx);
            cx.notify();
        } else {
            self.close_room(window, cx);
        }
    }

    fn close_room(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.closing {
            return;
        }
        self.closing = true;
        self.close_confirm.close(window, cx);
        cx.notify();
        let studio = self.studio.clone();
        let runtime = self.runtime.clone();
        cx.spawn(async move |this, cx| {
            runtime
                .spawn(async move { studio.close_talk_room().await })
                .await
                .ok();
            let _ = this.update(cx, |this, cx| {
                this.closing = false;
                this.rebuild(cx);
            });
        })
        .detach();
    }

    fn set_door(&self, open: bool) {
        let studio = self.studio.clone();
        self.runtime
            .spawn(async move { studio.set_talk_door(open).await });
    }

    /// Plan 267 G2: the host's "Guests can stream the show to their channels".
    fn set_guest_channels(&self, enabled: bool) {
        let studio = self.studio.clone();
        self.runtime
            .spawn(async move { studio.set_talk_guest_channels(enabled).await });
    }

    fn open_stop_channel(
        &mut self,
        person: &RoomPerson,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(guest_id) = person.guest_id.clone() else {
            return;
        };
        self.pending = Some(Pending::StopChannel {
            guest_id,
            name: person.name.clone(),
        });
        self.confirm.open(window, cx);
        cx.notify();
    }

    fn rotate_invite(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.rotating {
            return;
        }
        self.rotating = true;
        self.new_link.close(window, cx);
        cx.notify();
        let studio = self.studio.clone();
        let runtime = self.runtime.clone();
        cx.spawn(async move |this, cx| {
            runtime
                .spawn(async move { studio.rotate_talk_invite().await })
                .await
                .ok();
            let _ = this.update(cx, |this, cx| {
                this.rotating = false;
                this.rebuild(cx);
            });
        })
        .detach();
    }

    fn copy_invite(&mut self, cx: &mut Context<Self>) {
        let Some(url) = self.room().and_then(|r| r.invite_url.clone()) else {
            return;
        };
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(url));
        self.copied = true;
        cx.notify();
        let entity = cx.entity();
        cx.spawn(async move |_, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_secs(2))
                .await;
            entity.update(cx, |this, cx| {
                this.copied = false;
                cx.notify();
            });
        })
        .detach();
    }

    fn decide(&self, request_id: String, decision: &'static str) {
        let studio = self.studio.clone();
        self.runtime.spawn(async move {
            studio.decide_talk_guest(&request_id, decision).await;
        });
    }

    fn toast_info(&self, id: &str, title: String) {
        self.studio.post_press_answers(vec![NoticeCommand::Show(
            ToastRequest::info(title).id(id).finish(),
        )]);
    }

    fn act_guest(
        &mut self,
        guest_id: String,
        action: &'static str,
        name: Option<String>,
        after: Option<(&'static str, String)>,
        cx: &mut Context<Self>,
    ) {
        if self.busy {
            return;
        }
        self.busy = true;
        cx.notify();
        let studio = self.studio.clone();
        let runtime = self.runtime.clone();
        cx.spawn(async move |this, cx| {
            let ok = runtime
                .spawn(async move { studio.act_talk_guest(&guest_id, action, name).await })
                .await
                .unwrap_or(false);
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                if ok && let Some((id, title)) = after {
                    this.toast_info(id, title);
                }

                this.rebuild(cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn toggle_mute(&mut self, person: &RoomPerson, cx: &mut Context<Self>) {
        let Some(guest_id) = person.guest_id.clone() else {
            return;
        };
        let action = if person.muted { "unmute" } else { "mute" };
        let after = (action == "unmute").then(|| (UNMUTE_TOAST_ID, unmute_hint(&person.name)));
        self.act_guest(guest_id, action, None, after, cx);
    }

    fn toggle_screen_share(&mut self, person: &RoomPerson, cx: &mut Context<Self>) {
        let Some(guest_id) = person.guest_id.clone() else {
            return;
        };
        let action = match guest_screen_share(person).action {
            ScreenShareAction::Allow => "allow-screen-share",
            ScreenShareAction::Disallow => "disallow-screen-share",
        };
        self.act_guest(guest_id, action, None, None, cx);
    }

    fn open_rename(&mut self, person: &RoomPerson, window: &mut Window, cx: &mut Context<Self>) {
        let Some(guest_id) = person.guest_id.clone() else {
            return;
        };
        let name = person.name.clone();
        let input = cx.new(|cx| {
            let mut input = InputState::new(window, cx)
                .validate(|value, _| value.encode_utf16().count() <= GUEST_NAME_MAX_CHARS);
            input.set_value(name.clone(), window, cx);
            input
        });
        cx.observe(&input, |_, _, cx| cx.notify()).detach();
        self.pending = Some(Pending::Rename {
            guest_id,
            name,
            input,
        });
        self.rename.open(window, cx);
        cx.notify();
    }

    fn open_remove(&mut self, person: &RoomPerson, window: &mut Window, cx: &mut Context<Self>) {
        let Some(guest_id) = person.guest_id.clone() else {
            return;
        };
        self.pending = Some(Pending::Remove {
            guest_id,
            name: person.name.clone(),
        });
        self.confirm.open(window, cx);
        cx.notify();
    }

    fn open_ban(&mut self, person: &RoomPerson, window: &mut Window, cx: &mut Context<Self>) {
        let Some(guest_id) = person.guest_id.clone() else {
            return;
        };
        self.pending = Some(Pending::Ban {
            guest_id,
            name: person.name.clone(),
        });
        self.confirm.open(window, cx);
        cx.notify();
    }

    fn clear_pending(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.rename.close(window, cx);
        self.confirm.close(window, cx);
        self.pending = None;
        cx.notify();
    }

    /// Save in Rename guest, from the button or Enter: only what the button
    /// would take (not while a guest action is in flight, and only a new
    /// name), so Enter never closes the dialog under a write or on nothing.
    fn submit_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Pending::Rename { name, input, .. }) = &self.pending else {
            return;
        };
        let typed: String = input.read(cx).value().to_string();
        if self.busy || renamed_guest_name(name, &typed).is_none() {
            return;
        }
        self.run_pending(window, cx);
    }

    fn run_pending(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(pending) = self.pending.take() else {
            return;
        };
        self.rename.close(window, cx);
        self.confirm.close(window, cx);
        match pending {
            Pending::Rename {
                guest_id,
                name,
                input,
            } => {
                let typed: String = input.read(cx).value().to_string();
                let Some(next) = renamed_guest_name(&name, &typed) else {
                    self.pending = Some(Pending::Rename {
                        guest_id,
                        name,
                        input,
                    });
                    return;
                };
                self.act_guest(guest_id, "rename", Some(next), None, cx);
            }
            Pending::Remove { guest_id, .. } => {
                self.act_guest(guest_id, "remove", None, None, cx);
            }
            Pending::Ban { guest_id, .. } => {
                self.act_guest(
                    guest_id,
                    "ban",
                    None,
                    Some((NEW_LINK_TOAST_ID, NEW_LINK_AFTER_BAN.into())),
                    cx,
                );
            }
            Pending::StopChannel { guest_id, .. } => {
                self.act_guest(guest_id, "stop-channel", None, None, cx);
            }
        }
        cx.notify();
    }
}

impl GuestsPanel {
    /// Debug-only (`guests-page-offline`): the page as if the engine were
    /// reconnecting (P896's offline alert), over a connected one.
    #[cfg(debug_assertions)]
    pub(crate) fn smoke_set_offline(&mut self, offline: bool, cx: &mut Context<Self>) {
        self.smoke_offline = offline;
        cx.notify();
    }
}

impl Render for GuestsPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.flush_iso_dialogs(window, cx);
        let t = theme::current(window, cx).theme();
        let access = guests_access(self.facts.as_ref());
        let room = self.room().cloned();
        let phase = room.as_ref().map(|r| r.phase).unwrap_or(RoomPhase::Closed);
        let room_open = phase == RoomPhase::Open;
        let locked = matches!(access, GuestsAccess::Locked { .. });
        let offline = !self.connected || self.smoke_offline;
        let session_locked = self.session_active && phase == RoomPhase::Closed;
        // `!roomOpen && !!outputPlan.problem`: a room that can't open with
        // these settings doesn't offer to.
        let disabled = offline
            || locked
            || session_locked
            || (!room_open && self.output_plan.problem.is_some());
        let room_pending = self.opening || phase == RoomPhase::Opening;
        let limits = room_limits(self.facts.as_ref());
        let limits_line = room_limits_line(limits);
        let host = self.host_identity();
        let people = room_people(room.as_ref(), host.as_deref(), None);
        let counts = room_counts(room.as_ref(), &people);
        let full = room_open && room_is_full(&people, limits);
        let requests = room
            .as_ref()
            .map(|r| r.requests.clone())
            .unwrap_or_default();
        let declined = declined_line(room.as_ref().map(|r| r.declined_count).unwrap_or(0));
        let chips = output_profile_chips(self.profile.as_ref());
        let profile_line =
            talk_show_outputs::managed_profile_description(self.full_profile.as_ref());
        let entity = cx.entity();

        let mut notices = div().flex().flex_col().gap(px(8.));
        if offline {
            notices = notices.child(
                Alert::new("guests-offline")
                    .variant(AlertVariant::Locked)
                    .title(OFFLINE_LOCK),
            );
        } else if let GuestsAccess::Locked { reason, upsell } = access {
            let mut alert = Alert::new("guests-lock")
                .variant(AlertVariant::Locked)
                .title(reason);
            if upsell {
                alert = alert.action(
                    Button::new("guests-premium")
                        .label(livestream_copy::VIEW_PREMIUM)
                        .variant(ButtonVariant::Outline)
                        .on_click(|_, _, cx| {
                            crate::app::accounts::open_videorc_page(
                                "https://videorc.com/account",
                                cx,
                            )
                        }),
                );
            }
            notices = notices.child(alert);
        } else if session_locked {
            notices = notices.child(
                Alert::new("guests-session-lock")
                    .variant(AlertVariant::Locked)
                    .title(guests::ROOM_WAITS_FOR_SESSION),
            );
        }

        let phase_label = room_phase_label(room.as_ref());
        let mut room_trailing = div().flex().items_center().gap(px(8.)).flex_wrap();
        if room_open {
            if counts.asking > 0 {
                room_trailing = room_trailing
                    .child(Badge::new(asking_badge(counts.asking)).variant(BadgeVariant::Warning));
            }
            room_trailing = room_trailing
                .child(
                    Badge::new(format!("{} on stage", counts.on_stage))
                        .variant(BadgeVariant::Outline),
                )
                .child(
                    Badge::new(format!("{} backstage", counts.backstage))
                        .variant(BadgeVariant::Outline),
                );
        }
        if room_open || phase == RoomPhase::Closing {
            room_trailing = room_trailing.child(
                Button::new("guests-close-room")
                    .label(if self.closing || phase == RoomPhase::Closing {
                        CLOSING
                    } else {
                        guests::CLOSE_THE_ROOM_LABEL
                    })
                    .variant(ButtonVariant::Outline)
                    .disabled(disabled || self.closing || phase == RoomPhase::Closing)
                    .on_click({
                        let entity = entity.clone();
                        move |_, window, cx| {
                            entity.update(cx, |this, cx| this.ask_or_close(window, cx))
                        }
                    }),
            );
        } else {
            room_trailing = room_trailing.child(
                Button::new("guests-open-room")
                    .label(if room_pending {
                        OPENING
                    } else {
                        guests::OPEN_THE_ROOM_LABEL
                    })
                    .disabled(disabled || room_pending)
                    .on_click({
                        let entity = entity.clone();
                        move |_, _, cx| entity.update(cx, |this, cx| this.open_room(cx))
                    }),
            );
        }

        // `StatusDot` before the phase ("● Room closed"), pulsing while it
        // opens or closes; the counts and the button trail.
        let room_row = SettingsRow::new("guests-room-row", phase_label)
            .label_leading(
                StatusDot::new("guests-phase")
                    .tone(if room_open {
                        StatusTone::Good
                    } else {
                        StatusTone::Neutral
                    })
                    .pulse(room_pending || phase == RoomPhase::Closing),
            )
            .description_balanced(guests::ROOM_BACKSTAGE_TIME_LINE)
            .child(room_trailing);

        let mut room_section = PanelSection::new("guests-room")
            .title(ROOM_SECTION)
            .description_text(ROOM_DESCRIPTION)
            .child(notices)
            .child(SettingsGroup::new().row(room_row));
        if room_open && !chips.is_empty() {
            let mut sends = div()
                .flex()
                .min_w(px(0.))
                .flex_wrap()
                .items_center()
                .gap(px(6.))
                .px(px(4.))
                .type_scale(text::META)
                .text_color(hsla(t.muted_foreground))
                .child(videorc_kit::label::static_text("Sends"));
            for (index, chip) in chips.iter().enumerate() {
                sends = sends.child(Badge::new(chip.facts.join(" · ")).variant(if chip.differs {
                    BadgeVariant::Warning
                } else {
                    BadgeVariant::Outline
                }));
                let _ = index;
            }
            room_section = room_section.child(
                sends
                    .id("cloud-output-profile")
                    .tooltip(tooltip(profile_line.clone())),
            );
        } else if !room_open || self.full_profile.is_some() {
            // `FieldDescription`: what the room will send (or why it can't
            // open) before it opens; what it reported once open.
            room_section = room_section.child(
                div()
                    .type_scale(text::META)
                    .text_color(hsla(t.muted_foreground))
                    .child(videorc_kit::label::static_text_with_id(
                        "guests-output-plan",
                        if room_open {
                            profile_line.clone()
                        } else {
                            self.output_plan.description.clone()
                        },
                    )),
            );
        }
        // Plan 249 S4/S9: a managed show's program takes the room's avatar
        // and graphics once the streamer turns them on here.
        if let Some(view) = self.program_opt_ins(room_open, disabled, cx) {
            room_section = room_section.child(self.program_section(view, t, cx));
        }
        if let Some(message) = room.as_ref().and_then(|r| r.message.clone()) {
            room_section = room_section.child(
                Alert::new("guests-room-message")
                    .variant(AlertVariant::Warning)
                    .title(message),
            );
        }

        let invite_url = room
            .as_ref()
            .and_then(|r| r.invite_url.clone())
            .unwrap_or_default();
        // U12: a closed room's link lets nobody in, so Copy waits with New
        // link, and the reason is on screen as well as on hover.
        let no_link = invite_url.is_empty() || !room_open;
        let link_reason = !disabled && no_link;
        let invite_input = self.invite_input(&invite_url, window, cx);
        let mut invite = PanelSection::new("guests-invite").title(INVITE_SECTION);
        if let Some(line) = &limits_line {
            invite = invite.description_text(line.clone());
        }
        invite = invite
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    // `InputGroup` with a read-only input: it selects and
                    // copies, never edits.
                    .child(
                        div().flex_1().min_w(px(0.)).child(
                            InputGroup::new("guests-invite-url", &invite_input)
                                .start(InputGroupAddon::start().child(icon(
                                    IconName::LinkSimple,
                                    16.,
                                    hsla(t.muted_foreground),
                                )))
                                .readonly(true)
                                .disabled(disabled || no_link)
                                .accessibility_label(INVITE_ARIA),
                        ),
                    )
                    .child(
                        Button::new("guests-invite-copy")
                            .label(if self.copied { COPIED } else { COPY })
                            .icon(if self.copied {
                                IconName::Check
                            } else {
                                IconName::Copy
                            })
                            .variant(ButtonVariant::Secondary)
                            .disabled(disabled || no_link)
                            .when(link_reason, |b| {
                                b.tooltip(guests::OPEN_THE_ROOM_FIRST)
                                    .accessibility_description(guests::OPEN_THE_ROOM_FIRST)
                            })
                            .on_click({
                                let entity = entity.clone();
                                move |_, _, cx| entity.update(cx, |this, cx| this.copy_invite(cx))
                            }),
                    )
                    .child(
                        Button::new("guests-invite-rotate")
                            .label(if self.rotating { MAKING } else { NEW_LINK })
                            .icon(IconName::ArrowClockwise)
                            .variant(ButtonVariant::Outline)
                            .disabled(disabled || !room_open || self.rotating)
                            .when(!disabled && !room_open, |b| {
                                b.tooltip(guests::OPEN_THE_ROOM_FIRST)
                                    .accessibility_description(guests::OPEN_THE_ROOM_FIRST)
                            })
                            .on_click({
                                let entity = entity.clone();
                                move |_, window, cx| {
                                    entity.update(cx, |this, cx| {
                                        if new_link_asks_first(this.room()) {
                                            this.new_link.open(window, cx);
                                        } else {
                                            this.rotate_invite(window, cx);
                                        }
                                    })
                                }
                            }),
                    ),
            )
            .when(link_reason, |section| {
                section.child(
                    div()
                        .type_scale(text::META)
                        .text_color(hsla(t.muted_foreground))
                        .child(videorc_kit::label::static_text_with_id(
                            "guests-invite-reason",
                            guests::OPEN_THE_ROOM_FIRST,
                        )),
                )
            })
            .child({
                let mut group = SettingsGroup::new().row(
                    SettingsRow::new("guests-door", guests::DOOR_SWITCH_LABEL)
                        .description_balanced(guests::DOOR_SWITCH_DESCRIPTION)
                        .child(
                            Switch::new("guests-door-switch")
                                .accessibility_label(guests::DOOR_SWITCH_LABEL)
                                .checked(room.as_ref().is_some_and(|r| r.door_open))
                                .disabled(disabled || !room_open)
                                .on_change({
                                    let entity = entity.clone();
                                    move |open, _, cx| {
                                        entity.update(cx, |this, _| this.set_door(open))
                                    }
                                }),
                        ),
                );
                // Plan 267 G2: only while the web offers guest channels.
                if let Some(on) = room.as_ref().and_then(channels::guest_channels_switch) {
                    group = group.row(
                        SettingsRow::new("guests-channels", channels::SWITCH_LABEL)
                            .description_balanced(channels::SWITCH_DESCRIPTION)
                            .child(
                                Switch::new("guests-channels-switch")
                                    .accessibility_label(channels::SWITCH_LABEL)
                                    .checked(on)
                                    .disabled(disabled || !room_open)
                                    .on_change({
                                        let entity = entity.clone();
                                        move |enabled, _, cx| {
                                            entity.update(cx, |this, _| {
                                                this.set_guest_channels(enabled)
                                            })
                                        }
                                    }),
                            ),
                    );
                }
                group
            })
            .child(
                div()
                    .type_scale(text::META)
                    .text_color(hsla(t.muted_foreground))
                    .child(videorc_kit::label::static_text_with_id(
                        "guests-consent",
                        format!(
                            "{CONSENT_PREFIX}{}{CONSENT_SUFFIX}",
                            guest_consent_line(
                                room.as_ref().map(|r| r.platforms.as_slice()).unwrap_or(&[])
                            )
                        ),
                    )),
            );

        let mut people_section = PanelSection::new("guests-people").title(WHOS_HERE);
        if full {
            people_section = people_section.child(
                Alert::new("guests-room-full")
                    .variant(AlertVariant::Quiet)
                    .title(guests::ROOM_FULL_LINE),
            );
        }
        let guests_only: Vec<&RoomPerson> = people.iter().filter(|p| !p.host).collect();
        if requests.is_empty() && guests_only.is_empty() {
            // `Empty className="rounded-row border border-border bg-inset p-5"`.
            people_section = people_section.child(
                div()
                    .rounded(px(radius::ROW))
                    .border_1()
                    .border_color(hsla(t.border))
                    .bg(hsla(t.inset))
                    .p(px(20.))
                    .child(Empty::new().description(guests::NOBODY_YET)),
            );
            if let Some(line) = declined {
                // The empty and the listed branches never both draw.
                people_section = people_section.child(
                    div()
                        .type_scale(text::META)
                        .text_color(hsla(t.muted_foreground))
                        .child(videorc_kit::label::static_text_with_id(
                            "guests-declined",
                            line,
                        )),
                );
            }
        } else {
            let on_stage: Vec<&RoomPerson> =
                people.iter().filter(|p| p.host || p.on_stage).collect();
            let backstage: Vec<&RoomPerson> =
                people.iter().filter(|p| !p.host && !p.on_stage).collect();
            if !requests.is_empty() {
                let mut list =
                    GroupedList::new().label(format!("{WANTS_TO_JOIN} · {}", requests.len()));
                for request in &requests {
                    list = list.item(request_row(request, disabled, &entity));
                }
                people_section = people_section.child(list);
            }
            if !on_stage.is_empty() {
                let mut list = GroupedList::new().label(format!("{ON_STAGE} · {}", on_stage.len()));
                for person in on_stage {
                    let thumb = self.person_thumb(person, t, cx);
                    let channel = channel_view(room.as_ref(), person);
                    list = list.item(person_row(
                        person,
                        disabled || self.busy,
                        &entity,
                        thumb,
                        channel,
                    ));
                }
                people_section = people_section.child(list);
            }
            if !backstage.is_empty() {
                let mut list =
                    GroupedList::new().label(format!("{BACKSTAGE} · {}", backstage.len()));
                for person in backstage {
                    let thumb = self.person_thumb(person, t, cx);
                    let channel = channel_view(room.as_ref(), person);
                    list = list.item(person_row(
                        person,
                        disabled || self.busy,
                        &entity,
                        thumb,
                        channel,
                    ));
                }
                people_section = people_section.child(list);
            }
            if let Some(line) = declined {
                // The empty and the listed branches never both draw.
                people_section = people_section.child(
                    div()
                        .type_scale(text::META)
                        .text_color(hsla(t.muted_foreground))
                        .child(videorc_kit::label::static_text_with_id(
                            "guests-declined",
                            line,
                        )),
                );
            }
        }

        let new_link_dialog = Dialog::new("guests-new-link", &self.new_link, MAKE_A_NEW_LINK)
            .size(DialogSize::Sm)
            .description(guests::NEW_LINK_CONFIRM_DESCRIPTION)
            .footer(
                Button::new("guests-new-link-cancel")
                    .label(CANCEL)
                    .variant(ButtonVariant::Ghost)
                    .on_click({
                        let entity = entity.clone();
                        move |_, window, cx| {
                            entity.update(cx, |this, cx| this.new_link.close(window, cx))
                        }
                    }),
            )
            .footer(
                Button::new("guests-new-link-confirm")
                    .label(if self.rotating { MAKING } else { NEW_LINK })
                    .disabled(self.rotating)
                    .on_click({
                        let entity = entity.clone();
                        move |_, window, cx| {
                            entity.update(cx, |this, cx| this.rotate_invite(window, cx))
                        }
                    }),
            );

        let close_dialog = Dialog::new(
            "guests-close-room-confirm",
            &self.close_confirm,
            CLOSE_ROOM_CONFIRM_TITLE,
        )
        .size(DialogSize::Sm)
        .description(guests::CLOSE_ROOM_CONFIRM_DESCRIPTION)
        .footer(
            Button::new("guests-close-cancel")
                .label(CANCEL)
                .variant(ButtonVariant::Ghost)
                .on_click({
                    let entity = entity.clone();
                    move |_, window, cx| {
                        entity.update(cx, |this, cx| this.close_confirm.close(window, cx))
                    }
                }),
        )
        .footer(
            Button::new("guests-close-confirm")
                .label(if self.closing {
                    CLOSING
                } else {
                    guests::CLOSE_THE_ROOM_LABEL
                })
                .disabled(self.closing)
                .on_click({
                    let entity = entity.clone();
                    move |_, window, cx| entity.update(cx, |this, cx| this.close_room(window, cx))
                }),
        );

        let moderation = moderation_dialogs(self, &entity, cx);

        div()
            .id("guests-page")
            .flex()
            .flex_col()
            .size_full()
            .min_h(px(0.))
            .font_family(FONT)
            .bg(hsla(t.glass_solid))
            .text_color(hsla(t.foreground))
            .type_scale(text::META)
            .child(
                // `PageStack`: flush sections under the toolbar, each with
                // its own gutter and the hairline between them.
                ScrollArea::new("guests-scroll").child(
                    div()
                        .flex()
                        .flex_col()
                        .child(room_section)
                        .child(invite)
                        .child(people_section)
                        .child(self.iso_section(room_open, offline, &entity)),
                ),
            )
            .child(new_link_dialog)
            .child(close_dialog)
            .child(self.iso_enable_dialog(&entity, cx))
            .children(moderation)
    }
}

fn moderation_dialogs(
    panel: &GuestsPanel,
    entity: &Entity<GuestsPanel>,
    cx: &App,
) -> Vec<gpui::AnyElement> {
    let mut out = Vec::new();
    match &panel.pending {
        Some(Pending::Rename { name, input, .. }) => {
            let typed: String = input.read(cx).value().to_string();
            let next = renamed_guest_name(name, &typed);
            let entity = entity.clone();
            out.push(
                Dialog::new("guest-rename-dialog", &panel.rename, RENAME_TITLE)
                    .size(DialogSize::Sm)
                    .description(RENAME_DESCRIPTION)
                    // Typing renames at once (Win11 VM grind B2).
                    .initial_focus(input.focus_handle(cx))
                    // Enter saves, as the button does (B1).
                    .child(submit_on_enter(
                        {
                            let entity = entity.clone();
                            move |_, window, cx| {
                                entity.update(cx, |this, cx| this.submit_rename(window, cx))
                            }
                        },
                        Input::new("guest-rename-name", input)
                            .accessibility_label(RENAME_NAME)
                            .disabled(panel.busy),
                    ))
                    .footer(
                        Button::new("guest-rename-cancel")
                            .label(CANCEL)
                            .variant(ButtonVariant::Ghost)
                            .on_click({
                                let entity = entity.clone();
                                move |_, window, cx| {
                                    entity.update(cx, |this, cx| this.clear_pending(window, cx))
                                }
                            }),
                    )
                    .footer(submit_on_enter(
                        {
                            let entity = entity.clone();
                            move |_, window, cx| {
                                entity.update(cx, |this, cx| this.submit_rename(window, cx))
                            }
                        },
                        Button::new("guest-rename-save")
                            .label(SAVE)
                            .disabled(panel.busy || next.is_none())
                            .on_click(move |_, window, cx| {
                                entity.update(cx, |this, cx| this.submit_rename(window, cx))
                            }),
                    ))
                    .into_any_element(),
            );
        }
        Some(Pending::Remove { name, .. }) => {
            let copy = remove_guest_copy(name);
            let entity = entity.clone();
            out.push(
                Dialog::new("guest-remove", &panel.confirm, copy.title.clone())
                    .size(DialogSize::Sm)
                    .description(copy.description.clone())
                    .footer(
                        Button::new("guest-remove-cancel")
                            .label(CANCEL)
                            .variant(ButtonVariant::Ghost)
                            .on_click({
                                let entity = entity.clone();
                                move |_, window, cx| {
                                    entity.update(cx, |this, cx| this.clear_pending(window, cx))
                                }
                            }),
                    )
                    .footer(
                        Button::new("guest-remove-confirm")
                            .label(if panel.busy {
                                REMOVING.into()
                            } else {
                                copy.confirm.clone()
                            })
                            .disabled(panel.busy)
                            .on_click(move |_, window, cx| {
                                entity.update(cx, |this, cx| this.run_pending(window, cx))
                            }),
                    )
                    .into_any_element(),
            );
        }
        Some(Pending::Ban { name, .. }) => {
            let copy = ban_guest_copy(name);
            let entity = entity.clone();
            out.push(
                Dialog::new("guest-ban", &panel.confirm, copy.title.clone())
                    .size(DialogSize::Sm)
                    .description(copy.description.clone())
                    .footer(
                        Button::new("guest-ban-cancel")
                            .label(CANCEL)
                            .variant(ButtonVariant::Ghost)
                            .on_click({
                                let entity = entity.clone();
                                move |_, window, cx| {
                                    entity.update(cx, |this, cx| this.clear_pending(window, cx))
                                }
                            }),
                    )
                    .footer(
                        Button::new("guest-ban-confirm")
                            .label(if panel.busy {
                                BANNING.into()
                            } else {
                                copy.confirm.clone()
                            })
                            .disabled(panel.busy)
                            .on_click(move |_, window, cx| {
                                entity.update(cx, |this, cx| this.run_pending(window, cx))
                            }),
                    )
                    .into_any_element(),
            );
        }
        Some(Pending::StopChannel { name, .. }) => {
            let copy = channels::stop_channel_copy(name);
            let entity = entity.clone();
            out.push(
                // A destructive question: the backdrop never dismisses it.
                Dialog::new("guest-stop-channel", &panel.confirm, copy.title.clone())
                    .alert()
                    .size(DialogSize::Sm)
                    .description(copy.description.clone())
                    .footer(
                        Button::new("guest-stop-channel-cancel")
                            .label(CANCEL)
                            .variant(ButtonVariant::Ghost)
                            .on_click({
                                let entity = entity.clone();
                                move |_, window, cx| {
                                    entity.update(cx, |this, cx| this.clear_pending(window, cx))
                                }
                            }),
                    )
                    .footer(
                        Button::new("guest-stop-channel-confirm")
                            .label(if panel.busy {
                                channels::STOPPING.into()
                            } else {
                                copy.confirm.clone()
                            })
                            .variant(ButtonVariant::Destructive)
                            .disabled(panel.busy)
                            .on_click(move |_, window, cx| {
                                entity.update(cx, |this, cx| this.run_pending(window, cx))
                            }),
                    )
                    .into_any_element(),
            );
        }
        None => {}
    }
    out
}

fn request_row(
    request: &RoomRequest,
    disabled: bool,
    entity: &Entity<GuestsPanel>,
) -> impl IntoElement {
    let id = request.request_id.clone();
    let entity = entity.clone();
    div().child(
        ListRow::new(
            format!("guests-request-{}", request.request_id),
            request_title(request),
        )
        .context(request_device(request))
        .child(
            div()
                .flex()
                .gap(px(8.))
                .child(
                    Button::new(format!("guests-let-in-{id}"))
                        .label(LET_IN)
                        .disabled(disabled)
                        .on_click({
                            let entity = entity.clone();
                            let id = id.clone();
                            move |_, _, cx| {
                                entity.update(cx, |this, _| this.decide(id.clone(), "let-in"))
                            }
                        }),
                )
                .child(
                    Button::new(format!("guests-decline-{id}"))
                        .label(DECLINE)
                        .variant(ButtonVariant::Outline)
                        .disabled(disabled)
                        .on_click(move |_, _, cx| {
                            entity.update(cx, |this, _| this.decide(id.clone(), "decline"))
                        }),
                ),
        ),
    )
}

fn person_row(
    person: &RoomPerson,
    disabled: bool,
    entity: &Entity<GuestsPanel>,
    thumb: AnyElement,
    channel: Option<ChannelView>,
) -> impl IntoElement {
    let (tone, quality_label) = quality_status(person.quality);
    let mut trailing = div().flex().items_center().gap(px(8.));
    trailing = trailing.child(
        StatusDot::new(SharedString::from(format!(
            "guests-quality-{}",
            person.identity
        )))
        .tone(tone_to_status(tone))
        .label(quality_label),
    );
    if person.away {
        trailing = trailing.child(Badge::new("Away").variant(BadgeVariant::Warning));
    }
    if let Some((label, _)) = guests::guest_mic_status(person.mic, &person.name) {
        trailing = trailing.child(Badge::new(label).variant(BadgeVariant::Outline));
    }
    // Plan 267 G2: the guest's own channel, never one of the host's
    // destinations. A failed one says why in its tooltip.
    let can_stop_channel = channel.as_ref().is_some_and(|channel| channel.can_stop);
    if let Some(channel) = channel {
        let badge = Badge::new(channel.chip).variant(if channel.failed {
            BadgeVariant::Warning
        } else {
            BadgeVariant::Outline
        });
        trailing = trailing.child(match channel.problem {
            Some(problem) => div()
                .id(SharedString::from(format!(
                    "guests-channel-{}",
                    person.identity
                )))
                .tooltip(tooltip(problem))
                .child(badge)
                .into_any_element(),
            None => badge.into_any_element(),
        });
    }
    if let Some(guest_id) = person.guest_id.clone() {
        let _ = guest_id;
        let mute_label = mic_toggle_label(person, false);
        let share = guest_screen_share(person);
        let person_mute = person.clone();
        let person_share = person.clone();
        let person_rename = person.clone();
        let person_remove = person.clone();
        let person_ban = person.clone();
        let person_channel = person.clone();
        let entity_mute = entity.clone();
        let entity_share = entity.clone();
        trailing = trailing
            .child(
                Button::new(SharedString::from(format!(
                    "guests-mute-{}",
                    person.identity
                )))
                .label(mute_label)
                .size(ButtonSize::Xs)
                .variant(ButtonVariant::Outline)
                .disabled(disabled)
                .on_click(move |_, _, cx| {
                    entity_mute.update(cx, |this, cx| this.toggle_mute(&person_mute, cx))
                }),
            )
            .child(
                Button::new(SharedString::from(format!(
                    "guests-share-{}",
                    person.identity
                )))
                .label(share.action_label.clone())
                .size(ButtonSize::Xs)
                .variant(ButtonVariant::Outline)
                .disabled(disabled)
                .tooltip(share.hint.clone())
                .on_click(move |_, _, cx| {
                    entity_share.update(cx, |this, cx| this.toggle_screen_share(&person_share, cx))
                }),
            )
            .child(
                KebabMenu::new(
                    SharedString::from(format!("guests-more-{}", person.identity)),
                    vec![
                        {
                            let entity = entity.clone();
                            KebabMenuItem::new("rename", "Rename…", move |window, cx| {
                                entity.update(cx, |this, cx| {
                                    this.open_rename(&person_rename, window, cx)
                                })
                            })
                            .group("guest")
                        },
                        {
                            let entity = entity.clone();
                            KebabMenuItem::new("remove", "Remove…", move |window, cx| {
                                entity.update(cx, |this, cx| {
                                    this.open_remove(&person_remove, window, cx)
                                })
                            })
                            .destructive(true)
                        },
                        {
                            let entity = entity.clone();
                            KebabMenuItem::new("ban", "Ban…", move |window, cx| {
                                entity.update(cx, |this, cx| this.open_ban(&person_ban, window, cx))
                            })
                            .destructive(true)
                        },
                    ]
                    .into_iter()
                    .chain(can_stop_channel.then(|| {
                        let entity = entity.clone();
                        KebabMenuItem::new(
                            "stop-channel",
                            format!("{}…", channels::STOP_CHANNEL),
                            move |window, cx| {
                                entity.update(cx, |this, cx| {
                                    this.open_stop_channel(&person_channel, window, cx)
                                })
                            },
                        )
                        .destructive(true)
                    }))
                    .collect(),
                )
                .label(format!("More for {}", person.name))
                .reveal(KebabReveal::Hover)
                .disabled(disabled),
            );
    }
    // `PersonRow`: a row with a picture in it is 40 px (P917).
    ListRow::new(
        format!("guests-person-{}", person.identity),
        person.name.clone(),
    )
    .auto_height(true)
    .min_height(PERSON_ROW_PX)
    .py(6.)
    .leading(thumb)
    .context(if person.host {
        "Host"
    } else if person.on_stage {
        ON_STAGE
    } else {
        BACKSTAGE
    })
    .child(trailing)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_backend;
    use gpui::TestAppContext;
    use serde_json::json;
    use videorc_app_core::BackendEvent;

    /// The page, with `change` landing after its first look and before its
    /// task's first turn, and nothing after that.
    fn panel_then(
        cx: &mut TestAppContext,
        runtime: &tokio::runtime::Runtime,
        change: BackendEvent,
    ) -> Entity<GuestsPanel> {
        let _entered = runtime.enter();
        let (_backend, studio) = test_backend::studio_alone();
        let panel = cx.new(|cx| {
            let panel = GuestsPanel::new(studio.clone(), runtime.handle().clone(), cx);
            assert!(!panel.connected && panel.facts.is_none());
            test_backend::land(&studio, change);
            panel
        });
        cx.run_until_parked();
        panel
    }

    fn test_runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
    }

    #[gpui::test]
    fn a_connection_made_before_the_page_listened_still_shows(cx: &mut TestAppContext) {
        let runtime = test_runtime();
        let panel = panel_then(cx, &runtime, test_backend::ready());
        assert!(panel.read_with(cx, |panel, _| panel.connected));
    }

    #[gpui::test]
    fn a_cloud_status_sent_before_the_page_listened_still_shows(cx: &mut TestAppContext) {
        let runtime = test_runtime();
        let status = BackendEvent::Untyped {
            event: "cloud.state".into(),
            payload: json!({ "phase": "off", "entitled": true, "plan": "max" }),
        };
        let panel = panel_then(cx, &runtime, status);
        assert!(panel.read_with(cx, |panel, _| {
            panel.facts.as_ref().is_some_and(|facts| facts.entitled)
        }));
    }
}
