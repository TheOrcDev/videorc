//! Avatar ⌘7/⌘8 (plan 260 Phase 3, L3): the character on the stream, from
//! `videorc_app_core::buddy`, drawn with `videorc-kit`. Words and layout
//! match Electron's `tabs/avatar-tab.tsx`: a tab strip with Profile and
//! Greetings; Profile leads with the status row, then My avatars.
//!
//! Still to land, each in its own PR: Name and personality, the look
//! (Still/Alive, Test, the living preview), Reactions and Motion, Greetings,
//! the onboarding dialog and the Alive creator.

mod bubble;
mod consent;
mod creator;
mod creator_view;
mod files;
mod gate;
mod greetings;
mod library;
mod look;
mod onboarding;
mod onboarding_view;
mod persona;
pub(crate) mod pictures;
pub(crate) mod preview;
mod reactions;
#[cfg(debug_assertions)]
mod smoke_seed;
mod status;
mod test_dialog;

use std::path::PathBuf;
use std::sync::Arc;

use gpui::{Context, EventEmitter, Window, div, prelude::*};
use serde_json::{Value, json};
use videorc_app_core::buddy::chat::display_name;
use videorc_app_core::buddy::copy as words;
use videorc_app_core::buddy::library::{EditForm, EditKind, LibraryState};
use videorc_app_core::nav::PageId;
use videorc_app_core::stream_manager::buddy::CohostSettingsView;
use videorc_app_core::studio::families;
use videorc_app_core::studio::ui_local::UiLocal;
use videorc_app_core::user_error::{Failure, UserErrorContext, user_error_message};
use videorc_app_core::{BackendClient, BackendEvent, Studio};
use videorc_kit::dialog::DialogHandle;
use videorc_kit::input::InputState;
use videorc_kit::page::{ConfigGrid, PageStack};
use videorc_kit::page_tabs::PageTabs;
use videorc_kit::textarea::TextareaState;
use videorc_kit::theme::{self, FONT, hsla};
use videorc_protocol::cohost::CohostPersona;

use status::Placement;

pub type AppStudio = Studio<BackendClient>;

/// The events the page follows; `main.rs` adds them to the client's filter.
/// `account.changed` is already there (Settings').
pub const EVENTS: [&str; 9] = [
    videorc_app_core::buddy::look::PROGRESS_EVENT,
    videorc_app_core::buddy::look::DRAFT_EVENT,
    creator_view::IDENTITY_READ_EVENT,
    creator_view::SHEET_GENERATED_EVENT,
    creator_view::BUILD_PROGRESS_EVENT,
    LIBRARY_CHANGED_EVENT,
    SETTINGS_CHANGED_EVENT,
    videorc_app_core::chat::overlay::LAYOUT_EVENT,
    ENTITLEMENTS_UPDATED,
];
const LIBRARY_CHANGED_EVENT: &str = "cohost.library.changed";
/// Premium changed: the create gates read again.
const ENTITLEMENTS_UPDATED: &str = "entitlements.updated";
const SETTINGS_CHANGED_EVENT: &str = "cohost.settings.changed";

/// A refused library call, as one sentence (`problemOf`,
/// `use-buddy-library.ts`).
const UPDATE_THE_LIBRARY: UserErrorContext = UserErrorContext {
    action: "update",
    object: "your avatar library",
};

/// Opens another page (Place on Scene).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OpenPage(pub PageId);

impl EventEmitter<OpenPage> for AvatarScreen {}

/// Opens a Sidekick tab (Greetings' "Sidekick → Chat").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OpenSidekickTab(pub usize);

impl EventEmitter<OpenSidekickTab> for AvatarScreen {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tab {
    Profile,
    Greetings,
}

impl Tab {
    fn id(self) -> &'static str {
        match self {
            Self::Profile => "profile",
            Self::Greetings => "greetings",
        }
    }

    fn index(self) -> usize {
        match self {
            Self::Profile => 0,
            Self::Greetings => 1,
        }
    }

    fn from_index(index: usize) -> Self {
        if index == 1 {
            Self::Greetings
        } else {
            Self::Profile
        }
    }

    fn from_id(id: &str) -> Self {
        if id == "greetings" {
            Self::Greetings
        } else {
            Self::Profile
        }
    }
}

/// The library call in flight: one at a time (`pending`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Pending {
    Sync,
    Use,
    Update,
    Delete,
    SaveToLibrary,
}

/// The Rename or Edit personality dialog's fields.
struct EditDialog {
    form_kind: EditKind,
    avatar_id: String,
    saved_name: String,
    saved_personality: String,
    saved_context: String,
    name: gpui::Entity<InputState>,
    personality: gpui::Entity<TextareaState>,
    context: gpui::Entity<TextareaState>,
    /// The refusal shows only for a save asked from this form.
    refused: bool,
}

impl EditDialog {
    fn form(&self, cx: &gpui::App) -> EditForm {
        EditForm {
            kind: self.form_kind.clone(),
            avatar_id: self.avatar_id.clone(),
            saved_name: self.saved_name.clone(),
            saved_personality: self.saved_personality.clone(),
            saved_context: self.saved_context.clone(),
            name: self.name.read(cx).value().to_string(),
            personality: self.personality.read(cx).value().to_string(),
            context: self.context.read(cx).value().to_string(),
        }
    }
}

/// The Delete confirm's target.
struct DeleteTarget {
    avatar_id: String,
    name: String,
    refused: bool,
}

pub struct AvatarScreen {
    studio: Arc<AppStudio>,
    runtime: tokio::runtime::Handle,
    /// The backend that is ready now: Import moves… registers the copied
    /// pack on its admin credential (`cohost.pet.import` is admin-only).
    backend: tokio::sync::watch::Receiver<videorc_app_core::BackendState>,
    user_data_dir: PathBuf,
    tab: Tab,
    active: bool,
    persona: Option<CohostPersona>,
    /// "About you": the avatar's notes (`cohost.settings` `notes`).
    notes: Option<String>,
    persona_fields: Option<persona::PersonaFields>,
    /// `autoChat`: the greetings live in it.
    auto_chat: Option<videorc_protocol::cohost::CohostAutoChat>,
    greeting_editor: Option<greetings::GreetingEditor>,
    /// The last failed persona save, and the section that shows it.
    save_error: Option<(reactions::SaveSection, String)>,
    /// `cohost.pet.list`: the worn pack's reactions.
    packs: Vec<reactions::PackSummary>,
    /// The same list as the moves list shows it (name, source, poses).
    pack_rows: Vec<look::PackRow>,
    packs_loaded: bool,
    packs_error: Option<String>,
    /// The Look section: the look's state, Alive's actions, its dialogs.
    look_ui: look::LookUi,
    /// The living preview beside Look, and the draft's.
    preview: gpui::Entity<preview::PetPreview>,
    draft_preview: gpui::Entity<preview::PetPreview>,
    bubbles: bubble::Bubbles,
    test: test_dialog::TestUi,
    motion: Option<reactions::MotionWidgets>,
    placement: Option<Placement>,
    library: Option<LibraryState>,
    /// `aiCapabilities.cohost.buddyLibrary.alive`: the web keeps imports.
    /// `ai.capabilities.get`: what the web offers (the gates, the lines).
    capabilities: Option<Value>,
    /// Signed in: the app's one account store (`app::accounts`, the
    /// sidebar's and Electron's `account`) when it is installed; only
    /// without it does `refresh` read `account.get`. Premium (`liveCohost`)
    /// and its upgrade link come from `entitlements.get`.
    signed_in: bool,
    /// `signed_in` follows the account store.
    follows_account: bool,
    entitled: bool,
    upgrade_url: Option<String>,
    /// Cloud AI consent (`families::ai_consent`).
    consented: bool,
    consent_handle: DialogHandle,
    consent_want_open: bool,
    consent_was_open: bool,
    /// The first `cohost.library.get` has not answered.
    loading: bool,
    pending: Option<Pending>,
    /// The last refused call, in words.
    problem: Option<String>,
    /// A refused automatic sync stays quiet.
    quiet_problem: Option<String>,
    invitation_dismissed: bool,
    /// The four-step onboarding: what was typed survives closing it.
    onboarding: Option<onboarding::Onboarding>,
    /// The Alive creator, over Profile while it is open.
    creator: Option<creator::Creator>,
    /// Make it Alive on a card that is not the active one: used first, then
    /// the creator opens once the backend says it is the avatar.
    alive_for: Option<String>,
    edit: Option<EditDialog>,
    edit_handle: DialogHandle,
    edit_want_open: bool,
    edit_was_open: bool,
    delete: Option<DeleteTarget>,
    delete_handle: DialogHandle,
    delete_want_open: bool,
    delete_was_open: bool,
    #[cfg(debug_assertions)]
    smoke_avatar_seed: Option<videorc_app_core::studio::SmokeAvatarParitySeed>,
}

impl AvatarScreen {
    pub fn new(
        studio: Arc<AppStudio>,
        runtime: tokio::runtime::Handle,
        backend: tokio::sync::watch::Receiver<videorc_app_core::BackendState>,
        user_data_dir: PathBuf,
        cx: &mut Context<Self>,
    ) -> Self {
        let (preview, draft_preview) = look::new_previews(cx);
        let tab = Tab::from_id(UiLocal::in_dir(&user_data_dir).avatar_tab());
        let invitation_dismissed = studio.read_ui_settings(families::buddy_invitation_dismissed);
        let consented = studio.read_ui_settings(families::ai_consent);
        #[cfg(debug_assertions)]
        {
            let mut seed_rx = studio.smoke_avatar_parity();
            cx.spawn(async move |this, cx| {
                while seed_rx.changed().await.is_ok() {
                    let seed = seed_rx.borrow_and_update().clone();
                    if this
                        .update(cx, |screen, cx| screen.apply_smoke_avatar_seed(seed, cx))
                        .is_err()
                    {
                        break;
                    }
                }
            })
            .detach();
        }
        #[cfg(debug_assertions)]
        let initial_smoke_seed = studio.smoke_avatar_parity_now();
        #[cfg_attr(not(debug_assertions), allow(unused_mut))]
        let mut screen = Self {
            studio,
            runtime,
            backend,
            user_data_dir,
            tab,
            active: false,
            persona: None,
            notes: None,
            persona_fields: None,
            auto_chat: None,
            greeting_editor: None,
            save_error: None,
            packs: Vec::new(),
            pack_rows: Vec::new(),
            packs_loaded: false,
            packs_error: None,
            look_ui: look::LookUi::new(),
            preview,
            draft_preview,
            bubbles: bubble::Bubbles::new(),
            test: test_dialog::TestUi::new(),
            motion: None,
            placement: None,
            library: None,
            capabilities: None,
            signed_in: false,
            follows_account: false,
            entitled: false,
            upgrade_url: None,
            consented,
            consent_handle: DialogHandle::new(false),
            consent_want_open: false,
            consent_was_open: false,
            loading: true,
            pending: None,
            problem: None,
            quiet_problem: None,
            invitation_dismissed,
            onboarding: None,
            creator: None,
            alive_for: None,
            edit: None,
            edit_handle: DialogHandle::new(false),
            edit_want_open: false,
            edit_was_open: false,
            delete: None,
            delete_handle: DialogHandle::new(false),
            delete_want_open: false,
            delete_was_open: false,
            #[cfg(debug_assertions)]
            smoke_avatar_seed: None,
        };
        screen.follow_account(cx);
        #[cfg(debug_assertions)]
        if initial_smoke_seed.is_some() {
            screen.apply_smoke_avatar_seed(initial_smoke_seed, cx);
        }
        // Subscribed before the first read (W189, as Sidekick in W187): a
        // `Ready` that lands between a read refused before the connection
        // and a later subscription was lost, and the page stayed on what it
        // read then.
        let events = screen.studio.backend().subscribe();
        screen.refresh(cx);
        screen.watch(events, cx);
        cx.on_release(|screen, cx| screen.release_creator_sheet(cx))
            .detach();
        screen
    }

    /// Signed in or out as the app's account store says, as it changes: the
    /// store follows `account.get`, `account.changed` and every reconnect,
    /// so the create gates never lock on a stale read while the sidebar
    /// shows the account.
    fn follow_account(&mut self, cx: &mut Context<Self>) {
        let Some(accounts) = cx
            .try_global::<crate::app::accounts::Shared>()
            .map(|shared| shared.accounts.clone())
        else {
            return;
        };
        self.follows_account = true;
        let mut account = accounts.watch();
        self.signed_in = account.borrow_and_update().account.is_signed_in();
        cx.spawn(async move |this, cx| {
            while account.changed().await.is_ok() {
                let signed_in = account.borrow_and_update().account.is_signed_in();
                let updated = this.update(cx, |screen, cx| {
                    // A parity seed holds the page as seeded (`refresh`).
                    #[cfg(debug_assertions)]
                    if screen.smoke_avatar_seed.is_some() {
                        return;
                    }
                    if screen.signed_in != signed_in {
                        screen.signed_in = signed_in;
                        cx.notify();
                    }
                });
                if updated.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    /// The shell says whether Avatar is the page on screen. Opening the page
    /// syncs the library, as opening Electron's section does.
    pub fn set_active(&mut self, active: bool, cx: &mut Context<Self>) {
        if self.active == active {
            return;
        }
        self.active = active;
        // The previews tick only while the page shows.
        self.preview
            .update(cx, |preview, cx| preview.set_active(active, cx));
        self.draft_preview
            .update(cx, |preview, cx| preview.set_active(active, cx));
        // A shortcut can leave the page with Test open: its preview holds the
        // largest sheet of them all.
        self.test.set_active(active, cx);
        self.sync_creator_preview(cx);
        if active {
            // Opening the page reads the persona and the greetings again,
            // as Electron's page reads the live settings: a first read sent
            // before the backend was ready leaves nothing behind.
            self.refresh(cx);
            self.sync(cx);
        }
    }

    fn watch(
        &self,
        mut events: tokio::sync::broadcast::Receiver<BackendEvent>,
        cx: &mut Context<Self>,
    ) {
        cx.spawn(async move |this, cx| {
            loop {
                match events.recv().await {
                    Ok(BackendEvent::Untyped { event, payload }) => match event.as_str() {
                        LIBRARY_CHANGED_EVENT => {
                            let library = serde_json::from_value::<LibraryState>(payload).ok();
                            let _ = this.update(cx, |screen, cx| {
                                if let Some(library) = library {
                                    screen.library_changed(library, cx);
                                }
                            });
                        }
                        // P1064: a sign-in or sign-out reads the page again
                        // (the signed-out empty state, the gates).
                        videorc_app_core::accounts::methods::CHANGED_EVENT => {
                            let _ = this.update(cx, |screen, cx| screen.refresh(cx));
                        }
                        videorc_app_core::chat::overlay::LAYOUT_EVENT => {
                            let placement = Placement::from_layout(&payload);
                            let _ = this.update(cx, |screen, cx| {
                                if placement.is_some() {
                                    screen.placement = placement;
                                    cx.notify();
                                }
                            });
                        }
                        videorc_app_core::buddy::look::PROGRESS_EVENT
                        | videorc_app_core::buddy::look::DRAFT_EVENT => {
                            let name = event.clone();
                            let _ =
                                this.update(cx, |screen, cx| screen.look_event(&name, payload, cx));
                        }
                        SETTINGS_CHANGED_EVENT | ENTITLEMENTS_UPDATED => {
                            let _ = this.update(cx, |screen, cx| screen.refresh(cx));
                        }
                        other => {
                            let _ = this
                                .update(cx, |screen, cx| screen.creator_event(other, payload, cx));
                        }
                    },
                    Ok(BackendEvent::Ready(_)) | Ok(BackendEvent::EventsLagged(_)) => {
                        let _ = this.update(cx, |screen, cx| screen.refresh(cx));
                    }
                    Ok(_) => {}
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                        let _ = this.update(cx, |screen, cx| screen.refresh(cx));
                    }
                    Err(_) => break,
                }
            }
        })
        .detach();
    }

    /// The persona, the cached library (no network) and the overlay's
    /// switches.
    fn refresh(&self, cx: &mut Context<Self>) {
        #[cfg(debug_assertions)]
        if self.smoke_avatar_seed.is_some() {
            return;
        }
        self.refresh_packs(cx);
        self.refresh_look(cx);
        // The settings land on their own: a slow read below (the web's
        // capabilities, the account) never holds back the persona, About
        // you and the greetings.
        let settings_backend = self.studio.backend().clone();
        let settings = self.runtime.spawn(async move {
            settings_backend
                .request("cohost.settings.get", json!({}))
                .await
                .ok()
                .and_then(|value| CohostSettingsView::from_json(&value))
        });
        cx.spawn(async move |this, cx| {
            let Ok(Some(settings)) = settings.await else {
                return;
            };
            let _ = this.update(cx, |screen, cx| {
                if settings.persona.is_some() {
                    screen.persona = settings.persona;
                }
                screen.notes = Some(settings.notes);
                if settings.auto_chat.is_some() {
                    screen.auto_chat = settings.auto_chat;
                }
                cx.notify();
            });
        })
        .detach();
        let studio = self.studio.clone();
        let read_account = !self.follows_account;
        let read = self.runtime.spawn(async move {
            let backend = studio.backend().clone();
            let library = backend
                .request("cohost.library.get", json!({}))
                .await
                .ok()
                .and_then(|value| serde_json::from_value::<LibraryState>(value).ok());
            let placement = studio
                .overlay_layout()
                .await
                .ok()
                .and_then(|layout| Placement::from_layout(&layout));
            let capabilities = backend.request("ai.capabilities.get", json!({})).await.ok();
            let account = if read_account {
                backend.request("account.get", json!({})).await.ok()
            } else {
                None
            };
            let entitlements = backend.request("entitlements.get", Value::Null).await.ok();
            (library, placement, capabilities, account, entitlements)
        });
        cx.spawn(async move |this, cx| {
            let Ok((library, placement, capabilities, account, entitlements)) = read.await else {
                return;
            };
            let _ = this.update(cx, |screen, cx| {
                if let Some(library) = library {
                    screen.library_changed(library, cx);
                }
                if capabilities.is_some() {
                    screen.capabilities = capabilities;
                }
                if let Some(account) = account {
                    screen.account_answered(&account);
                }
                if let Some(entitlements) = entitlements {
                    screen.entitlements_answered(&entitlements);
                }
                screen.consented = screen.studio.read_ui_settings(families::ai_consent);
                screen.loading = false;
                if placement.is_some() {
                    screen.placement = placement;
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn library_changed(&mut self, library: LibraryState, cx: &mut Context<Self>) {
        let ready = self.alive_for.as_ref().is_some_and(|id| {
            library.active_avatar_id.as_ref() == Some(id) && library.busy.is_none()
        });
        self.library = Some(library);
        self.loading = false;
        if ready {
            self.alive_for = None;
            self.open_alive_creator(cx);
        }
        cx.notify();
    }

    /// One library call: `true` once the backend accepted it. A refusal
    /// becomes the section's problem; a refused automatic sync stays quiet.
    fn call(
        &mut self,
        pending: Pending,
        method: &'static str,
        params: Value,
        then: impl FnOnce(&mut Self, bool, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        if self.pending.is_some() {
            return;
        }
        self.pending = Some(pending);
        cx.notify();
        let backend = self.studio.backend().clone();
        let request = self
            .runtime
            .spawn(async move { backend.request(method, params).await });
        cx.spawn(async move |this, cx| {
            let answer = request.await;
            let _ = this.update(cx, |screen, cx| {
                screen.pending = None;
                let accepted = match answer {
                    Ok(Ok(value)) => value.get("accepted").and_then(Value::as_bool) != Some(false),
                    Ok(Err(error)) => {
                        let copy =
                            user_error_message(Failure::Rpc(&error), Some(UPDATE_THE_LIBRARY));
                        let message = format!("{}. {}", copy.title, copy.description);
                        if pending == Pending::Sync {
                            screen.quiet_problem = Some(message.clone());
                        }
                        screen.problem = Some(message);
                        false
                    }
                    Err(_) => false,
                };
                if accepted {
                    screen.problem = None;
                }
                then(screen, accepted, cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn sync(&mut self, cx: &mut Context<Self>) {
        self.call(
            Pending::Sync,
            "cohost.library.sync",
            json!({ "reason": "tab" }),
            |_, _, _| {},
            cx,
        );
    }

    pub(crate) fn use_avatar(&mut self, avatar_id: String, cx: &mut Context<Self>) {
        self.call(
            Pending::Use,
            "cohost.library.use",
            json!({ "avatarId": avatar_id }),
            |_, _, _| {},
            cx,
        );
    }

    pub(crate) fn save_to_library(&mut self, cx: &mut Context<Self>) {
        self.call(
            Pending::SaveToLibrary,
            "cohost.library.saveToLibrary",
            json!({}),
            |_, _, _| {},
            cx,
        );
    }

    pub(crate) fn dismiss_invitation(&mut self, cx: &mut Context<Self>) {
        self.invitation_dismissed = true;
        let studio = self.studio.clone();
        self.runtime.spawn(async move {
            let _ = studio
                .write_settings(vec![families::write_buddy_invitation_dismissed()])
                .await;
        });
        cx.notify();
    }

    /// Make it Alive: the active card opens the creator at once; another is
    /// used first.
    pub(crate) fn make_alive(&mut self, avatar_id: String, active: bool, cx: &mut Context<Self>) {
        if active {
            self.open_alive_creator(cx);
            return;
        }
        let id = avatar_id.clone();
        self.call(
            Pending::Use,
            "cohost.library.use",
            json!({ "avatarId": avatar_id }),
            move |screen, accepted, _| {
                if accepted {
                    screen.alive_for = Some(id);
                }
            },
            cx,
        );
    }

    /// The Alive creator, over Profile (P1133 to P1149).
    fn open_alive_creator(&mut self, cx: &mut Context<Self>) {
        self.show_creator(None, cx);
    }

    /// The four-step onboarding at step 1 (P1077 to P1093).
    pub(crate) fn open_onboarding(&mut self, cx: &mut Context<Self>) {
        self.show_onboarding(1, cx);
    }

    /// P1064 and the gates' Sign in: the Videorc sign-in in the browser.
    pub(crate) fn sign_in(&mut self, cx: &mut Context<Self>) {
        crate::app::accounts::sign_in(cx);
    }

    pub(crate) fn open_page(&mut self, page: PageId, _window: &mut Window, cx: &mut Context<Self>) {
        cx.emit(OpenPage(page));
    }

    pub(crate) fn open_edit(
        &mut self,
        kind: EditKind,
        avatar_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let entry = self
            .library
            .as_ref()
            .and_then(|library| library.mine.as_ref())
            .and_then(|mine| mine.iter().find(|entry| entry.id == avatar_id))
            .cloned();
        let Some(entry) = entry else {
            return;
        };
        let name = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(words::NAME_PLACEHOLDER)
                .default_value(entry.name.clone())
        });
        let personality = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder(words::PERSONALITY_PLACEHOLDER)
                .default_value(entry.personality.clone())
        });
        let context = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder(words::ABOUT_PLACEHOLDER)
                .default_value(entry.context.clone())
        });
        cx.observe(&name, |_, _, cx| cx.notify()).detach();
        cx.observe(&personality, |_, _, cx| cx.notify()).detach();
        cx.observe(&context, |_, _, cx| cx.notify()).detach();
        self.edit = Some(EditDialog {
            form_kind: kind,
            avatar_id: entry.id,
            saved_name: entry.name,
            saved_personality: entry.personality,
            saved_context: entry.context,
            name,
            personality,
            context,
            refused: false,
        });
        self.edit_want_open = true;
        cx.notify();
    }

    pub(crate) fn close_edit(&mut self, cx: &mut Context<Self>) {
        self.edit_want_open = false;
        cx.notify();
    }

    /// Save: the dialog closes only once the backend accepted (plan 174
    /// G-24); a refusal shows inside it, the fields still filled.
    pub(crate) fn save_edit(&mut self, cx: &mut Context<Self>) {
        let Some(params) = self
            .edit
            .as_ref()
            .and_then(|edit| edit.form(cx).update_params())
        else {
            return;
        };
        if let Some(edit) = self.edit.as_mut() {
            edit.refused = false;
        }
        self.call(
            Pending::Update,
            "cohost.library.update",
            params,
            |screen, accepted, _| {
                if accepted {
                    screen.edit_want_open = false;
                } else if let Some(edit) = screen.edit.as_mut() {
                    edit.refused = true;
                }
            },
            cx,
        );
    }

    pub(crate) fn ask_delete(&mut self, avatar_id: String, name: String, cx: &mut Context<Self>) {
        self.delete = Some(DeleteTarget {
            avatar_id,
            name,
            refused: false,
        });
        self.delete_want_open = true;
        cx.notify();
    }

    pub(crate) fn cancel_delete(&mut self, cx: &mut Context<Self>) {
        if self.pending == Some(Pending::Delete) {
            return;
        }
        self.delete_want_open = false;
        cx.notify();
    }

    pub(crate) fn confirm_delete(&mut self, cx: &mut Context<Self>) {
        let Some(target) = self.delete.as_mut() else {
            return;
        };
        target.refused = false;
        let avatar_id = target.avatar_id.clone();
        self.call(
            Pending::Delete,
            "cohost.library.delete",
            json!({ "avatarId": avatar_id }),
            |screen, accepted, _| {
                if accepted {
                    screen.delete_want_open = false;
                } else if let Some(target) = screen.delete.as_mut() {
                    target.refused = true;
                }
            },
            cx,
        );
    }

    /// Opens and closes the two dialogs with the window; Escape or the
    /// backdrop closing one is a cancel.
    fn sync_dialogs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        sync_handle(
            &self.edit_handle,
            &mut self.edit_want_open,
            &mut self.edit_was_open,
            window,
            cx,
        );
        sync_handle(
            &self.delete_handle,
            &mut self.delete_want_open,
            &mut self.delete_was_open,
            window,
            cx,
        );
    }

    fn display_name(&self) -> String {
        display_name(self.persona.as_ref().map(|persona| persona.name.as_str()))
    }

    /// The avatar's own idle picture (`buddyPictureUrl`); None keeps the golem.
    fn persona_picture(&self) -> Option<PathBuf> {
        let idle = self.persona.as_ref()?.images.idle.as_deref()?;
        pictures::managed_path(&self.user_data_dir, idle)
    }

    fn working(&self) -> bool {
        self.pending.is_some()
            || self
                .library
                .as_ref()
                .is_some_and(|library| library.busy.is_some())
    }

    /// The problem the section shows: never a refused automatic sync.
    fn shown_problem(&self) -> Option<String> {
        let problem = self.problem.as_ref()?;
        (Some(problem) != self.quiet_problem.as_ref()).then(|| problem.clone())
    }

    /// `videorc://buddy` (P1519): Profile; Make it Alive (`alive=`) also
    /// opens the creator on the persona's idle picture, as Electron's
    /// `openAvatar('profile')` and `openBuddyPetCreator({ reference:
    /// 'persona-idle' })`.
    pub(crate) fn show_from_link(&mut self, open_creator: bool, cx: &mut Context<Self>) {
        self.select_tab(0, cx);
        if open_creator {
            self.show_creator(None, cx);
        }
    }

    pub(crate) fn select_tab(&mut self, index: usize, cx: &mut Context<Self>) {
        let tab = Tab::from_index(index);
        if self.tab == tab {
            return;
        }
        self.tab = tab;
        let _ = UiLocal::in_dir(&self.user_data_dir).set_avatar_tab(tab.id());
        self.sync_creator_preview(cx);
        cx.notify();
    }
}

fn sync_handle(
    handle: &DialogHandle,
    want_open: &mut bool,
    was_open: &mut bool,
    window: &mut Window,
    cx: &mut Context<AvatarScreen>,
) {
    if *want_open {
        if !handle.is_open() {
            if *was_open {
                // Closed by Escape or the backdrop.
                *want_open = false;
                *was_open = false;
            } else {
                handle.open(window, cx);
                *was_open = true;
            }
        }
    } else {
        if handle.is_open() {
            handle.close(window, cx);
        }
        *was_open = false;
    }
}

impl Render for AvatarScreen {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_dialogs(window, cx);
        self.ensure_persona_fields(window, cx);
        self.ensure_motion(window, cx);
        self.sync_consent(window, cx);
        self.sync_bubble_zoom(window, cx);
        self.sync_look_dialogs(window, cx);
        self.sync_test(window, cx);
        self.ensure_bubble(false, cx);
        self.sync_previews(cx);
        let t = theme::resolve(None, window, cx);
        let body = match self.tab {
            Tab::Profile if self.creator_open() => creator::render_creator(self, window, cx),
            // `PageStack`: the status row, then flush sections split by
            // hairlines, each with its own gutter; Reactions and Motion
            // share a `ConfigGrid` row.
            Tab::Profile => {
                // The grid decides its columns (it measures itself). Only
                // Reactions' bottom hairline depends on them: it divides the
                // halves stacked and gives way to the column rule side by
                // side. Building it is pure (no state registers), so it is
                // built both ways here and the grid keeps the matching one.
                let stacked = reactions::render_reactions(self, false, window, cx);
                let side_by_side = reactions::render_reactions(self, true, window, cx);
                let motion_section = reactions::render_motion(self, window, cx);
                let pet_settings = (stacked.is_some() || motion_section.is_some()).then(|| {
                    // The grid's own hairline closes it (`border-b`).
                    div().border_b_1().border_color(hsla(t.border)).child(
                        ConfigGrid::new("avatar-pet-settings").children_for(move |two_columns| {
                            let reactions_section =
                                if two_columns { side_by_side } else { stacked };
                            reactions_section
                                .into_iter()
                                .chain(motion_section)
                                .collect()
                        }),
                    )
                });
                PageStack::new()
                    .child(status::render_status(self, window, cx))
                    .child(library::render_library(self, window, cx))
                    .children(persona::render_persona(self, window, cx))
                    .children(look::render_look(self, window, cx))
                    .children(pet_settings)
                    .into_any_element()
            }
            Tab::Greetings => div()
                .flex()
                .flex_col()
                .children(greetings::render_greetings(self, window, cx))
                .into_any_element(),
        };

        let entity = cx.entity();
        let mut tabs = PageTabs::new("avatar-page", words::AVATAR_TABS_LABEL);
        for (_, label) in words::AVATAR_TABS {
            tabs = tabs.tab(label);
        }
        let tabs = tabs
            .selected(self.tab.index())
            .on_select(move |index, _, cx| {
                entity.update(cx, |screen, cx| screen.select_tab(index, cx));
            });

        div()
            .id("avatar-screen")
            .size_full()
            .flex()
            .flex_col()
            .font_family(FONT)
            .child(tabs.child(body))
            .child(library::edit_dialog(self, window, cx))
            .child(library::delete_dialog(self, window, cx))
            .child(persona::persona_dialogs(self, cx))
            .child(consent::consent_dialog(self, window, cx))
            .child(bubble::zoom_dialog(self, window, cx))
            .child(look::look_dialogs(self, cx))
            .child(test_dialog::test_dialog(self, window, cx))
            .child(onboarding::render_onboarding(self, window, cx))
    }
}

#[cfg(test)]
mod tests {
    use gpui::{AppContext as _, Entity, TestAppContext};
    use serde_json::json;
    use std::sync::Arc;
    use videorc_app_core::{
        BackendClient, BackendEvent, BackendState, ClientConfig, Studio, StudioConfig,
    };

    use crate::app::accounts::AppAccounts;

    /// Avatar over the app's account store, on a Studio whose backend never
    /// starts, so no read of the page's own runs. The caller enters the
    /// runtime and holds the backend's sender.
    fn avatar_over_the_store(
        runtime: &tokio::runtime::Runtime,
        name: &str,
        cx: &mut TestAppContext,
    ) -> (
        tokio::sync::watch::Sender<BackendState>,
        AppAccounts,
        Entity<super::AvatarScreen>,
    ) {
        let (backend_state, backend) = tokio::sync::watch::channel(BackendState::Starting {
            generation: 0,
            attempt: None,
        });
        let backend_rx = backend.clone();
        let (client, _) = BackendClient::start(backend.clone(), ClientConfig::default());
        let client = Arc::new(client);
        let studio = Arc::new(Studio::new(client.clone(), StudioConfig::default()));
        let handle = runtime.handle().clone();
        let accounts = crate::app::accounts::start(&handle, client, backend, studio.clone());
        cx.update(|cx| {
            crate::app::accounts::install(
                cx,
                crate::app::accounts::Shared {
                    accounts: accounts.clone(),
                    studio: studio.clone(),
                    runtime: handle.clone(),
                    web: crate::app::accounts::web_links(false),
                    development: false,
                },
            )
        });
        let user_data_dir =
            std::env::temp_dir().join(format!("videorc-{name}-{}", std::process::id()));
        let avatar =
            cx.new(|cx| super::AvatarScreen::new(studio, handle, backend_rx, user_data_dir, cx));
        cx.run_until_parked();
        (backend_state, accounts, avatar)
    }

    /// W193 (Electron's `autoFocus` in `buddy-library-section.tsx`): Rename
    /// opens with its Name field focused and Edit personality with its
    /// Personality field, each time, not the dialog with a Tab still to go.
    #[gpui::test]
    fn library_edit_dialogs_open_on_their_first_field(cx: &mut TestAppContext) {
        use super::EditKind;
        use gpui::Focusable as _;

        cx.update(videorc_kit::init);
        let runtime = runtime();
        let _entered = runtime.enter();
        let (_backend_state, _accounts, avatar) =
            avatar_over_the_store(&runtime, "w193-avatar-edit-focus", cx);
        let library = serde_json::from_value(json!({
            "signedIn": true,
            "mine": [{ "id": "mine-1", "name": "Grim", "personality": "Calm." }]
        }))
        .unwrap();
        avatar.update(cx, |screen, _| screen.library = Some(library));
        let shown = avatar.clone();
        let (_, window) = cx.add_window_view(|_, _| Host(shown));
        window.run_until_parked();

        // Twice each: the second open runs through the handle's own
        // open-change with fields built just before it.
        for kind in [
            EditKind::Rename,
            EditKind::Personality,
            EditKind::Rename,
            EditKind::Personality,
        ] {
            window.update(|window, cx| {
                avatar.update(cx, |screen, cx| {
                    screen.open_edit(kind.clone(), "mine-1".into(), window, cx)
                })
            });
            window.run_until_parked();
            let focused = window.update(|window, cx| {
                let screen = avatar.read(cx);
                let edit = screen.edit.as_ref().expect("the dialog's form");
                let field = match &kind {
                    EditKind::Rename => edit.name.focus_handle(cx),
                    _ => edit.personality.focus_handle(cx),
                };
                (screen.edit_handle.is_open(), field.is_focused(window))
            });
            assert_eq!(focused, (true, true), "{kind:?} opens on its first field");
            avatar.update(window, |screen, cx| screen.close_edit(cx));
            window.run_until_parked();
        }
    }

    /// The Avatar screen as a window's root.
    struct Host(Entity<super::AvatarScreen>);

    impl gpui::Render for Host {
        fn render(
            &mut self,
            _: &mut gpui::Window,
            _: &mut gpui::Context<Self>,
        ) -> impl gpui::IntoElement {
            self.0.clone()
        }
    }

    fn runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
    }

    fn sign_in(accounts: &AppAccounts) {
        accounts.on_event(&BackendEvent::Untyped {
            event: "account.changed".into(),
            payload: json!({
                "account": { "status": "signed-in", "username": "orc" },
                "reason": "signed-in"
            }),
        });
    }

    /// W189 (W187's Sidekick fix, for Avatar): the page's create gates read
    /// "signed in" from the app's one account store, as the sidebar does,
    /// not from a read of its own that could miss the backend's `Ready`.
    #[gpui::test]
    fn avatar_follows_the_apps_account_store(cx: &mut TestAppContext) {
        let runtime = runtime();
        let _entered = runtime.enter();
        let (_backend_state, accounts, avatar) =
            avatar_over_the_store(&runtime, "w189-avatar-account", cx);
        let signed_in =
            |cx: &mut TestAppContext| avatar.read_with(cx, |screen, _| screen.signed_in);
        assert!(!signed_in(cx), "the store starts signed out");
        assert!(avatar.read_with(cx, |screen, _| screen.follows_account));

        sign_in(&accounts);
        cx.run_until_parked();
        assert!(signed_in(cx), "Avatar follows the store's sign-in");

        accounts.on_event(&BackendEvent::Untyped {
            event: "account.changed".into(),
            payload: json!({ "account": { "status": "signed-out" }, "reason": "signed-out" }),
        });
        cx.run_until_parked();
        assert!(!signed_in(cx), "and its sign-out");
    }

    /// W189 review (Neon): clearing a parity seed that said signed out,
    /// while the store says signed in, gives the page the store's answer at
    /// once, not the seeded one until the next account change.
    #[cfg(debug_assertions)]
    #[gpui::test]
    fn clearing_the_parity_seed_takes_signed_in_from_the_store(cx: &mut TestAppContext) {
        use videorc_app_core::studio::SmokeAvatarParitySeed;
        let runtime = runtime();
        let _entered = runtime.enter();
        let (_backend_state, accounts, avatar) =
            avatar_over_the_store(&runtime, "w189-avatar-seed", cx);
        sign_in(&accounts);
        cx.run_until_parked();
        let signed_in =
            |cx: &mut TestAppContext| avatar.read_with(cx, |screen, _| screen.signed_in);
        assert!(signed_in(cx));

        avatar.update(cx, |screen, cx| {
            screen.apply_smoke_avatar_seed(
                Some(SmokeAvatarParitySeed {
                    signed_in: Some(false),
                    ..SmokeAvatarParitySeed::default()
                }),
                cx,
            )
        });
        cx.run_until_parked();
        assert!(!signed_in(cx), "the seed holds the page signed out");

        avatar.update(cx, |screen, cx| screen.apply_smoke_avatar_seed(None, cx));
        cx.run_until_parked();
        assert!(signed_in(cx), "cleared, the page says what the store says");
    }
}
