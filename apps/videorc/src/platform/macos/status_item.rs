//! The menu bar item (plan 265): an `NSStatusItem` with Videorc's state as
//! its picture and a menu to start and stop recording. The model is the
//! core's (`videorc_app_core::desktop::status_item`); this module only hands
//! it to AppKit and reads it back for the smokes.
//!
//! - A click on the item opens its menu (`setMenu`), on either button. The
//!   item itself has no action: nothing starts a recording but the Start
//!   recording entry.
//! - Every entry that runs something has our own target
//!   ([`StatusItemTarget`]) and our own selector (`statusItemCommand:`), with
//!   the command in its `tag`. Never a nil target and never GPUI's
//!   `handleGPUIMenuItem:`: GPUI's delegate routes by tag into its own menu
//!   actions and would run the wrong one.
//! - The target only sends the command on a channel (`app::status_item`
//!   runs it); it never calls back into GPUI.
//!
//! Main thread only: the item, its menu and its pictures live in a
//! thread-local, which also keeps them retained (a released item leaves the
//! menu bar).

use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, Ordering};

use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, NSObject, NSObjectProtocol, ProtocolObject, Sel};
use objc2::{
    AllocAnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel,
};
use objc2_app_kit::{
    NSColor, NSImage, NSMenu, NSMenuDelegate, NSMenuItem, NSStatusBar, NSStatusItem,
    NSVariableStatusItemLength,
};
use objc2_foundation::{NSArray, NSNumber, NSString, NSUserDefaults};
use serde_json::{Value, json};
use tokio::sync::mpsc::UnboundedSender;
use videorc_app_core::desktop::status_item::{
    APP_NAME, OpenedStop, StatusItemClick, StatusItemCommand, StatusItemEntry, StatusItemIcon,
    StatusItemModel, fallback_title,
};

use crate::smoke::StatusItemClickPhase;

/// Keeps the person's ⌘-drag position across launches.
const AUTOSAVE_NAME: &str = "videorc.menu-bar-item";

/// Where AppKit keeps the ⌘-drag position of the item named
/// [`AUTOSAVE_NAME`], in the app's own user defaults.
fn preferred_position_key() -> Retained<NSString> {
    NSString::from_str(&format!("NSStatusItem Preferred Position {AUTOSAVE_NAME}"))
}

/// The action every command entry sends to [`StatusItemTarget`].
fn command_selector() -> Sel {
    sel!(statusItemCommand:)
}

pub struct TargetIvars {
    sender: UnboundedSender<StatusItemClick>,
}

define_class!(
    /// Every command entry's target: reads the entry's tag and sends its
    /// command. No GPUI here; `app::status_item` runs the command.
    #[unsafe(super(NSObject))]
    #[name = "VideorcGpuiStatusItemTarget"]
    #[ivars = TargetIvars]
    pub struct StatusItemTarget;

    impl StatusItemTarget {
        #[unsafe(method(statusItemCommand:))]
        fn status_item_command(&self, sender: Option<&AnyObject>) {
            let Some(sender) = sender else {
                return;
            };
            // SAFETY: AppKit sends the `NSMenuItem` that fired (the smoke's
            // `performActionForItemAtIndex:` does too); `tag` is its
            // `NSInteger` property.
            let tag: isize = unsafe { msg_send![sender, tag] };
            if let Some(command) = StatusItemCommand::from_tag(tag) {
                // What the menu's Stop was for as it opened: the Stop runs
                // later, on the GPUI side, and must not reach a newer one.
                let _ = self.ivars().sender.send(StatusItemClick {
                    command,
                    opened: opened_stop(),
                });
            }
        }
    }
);

impl StatusItemTarget {
    fn new(sender: UnboundedSender<StatusItemClick>) -> Retained<Self> {
        let this = Self::alloc().set_ivars(TargetIvars { sender });
        // SAFETY: NSObject's designated initializer on a fresh allocation.
        unsafe { msg_send![super(this), init] }
    }
}

define_class!(
    /// The menu's delegate: AppKit asks it as the menu opens, and the Stop
    /// entry stays with the session shown then ([`OpenedStop`]). GPUI's main
    /// queue runs while a menu tracks, so [`update`] can change the rows
    /// under the pointer.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "VideorcGpuiStatusItemMenuDelegate"]
    pub struct StatusItemMenuDelegate;

    unsafe impl NSObjectProtocol for StatusItemMenuDelegate {}

    unsafe impl NSMenuDelegate for StatusItemMenuDelegate {
        #[unsafe(method(menuWillOpen:))]
        fn menu_will_open(&self, _menu: &NSMenu) {
            INSTALLED.with(|cell| {
                if let Ok(mut slot) = cell.try_borrow_mut()
                    && let Some(installed) = slot.as_mut()
                {
                    installed.opened = installed
                        .model
                        .as_ref()
                        .map(OpenedStop::on)
                        .unwrap_or_default();
                }
            });
        }
    }
);

impl StatusItemMenuDelegate {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(());
        // SAFETY: NSObject's designated initializer on a fresh allocation.
        unsafe { msg_send![super(this), init] }
    }
}

/// What is in the menu bar while the item shows.
struct Installed {
    item: Retained<NSStatusItem>,
    menu: Retained<NSMenu>,
    target: Retained<StatusItemTarget>,
    /// Kept here: the menu holds its delegate weakly.
    _delegate: Retained<StatusItemMenuDelegate>,
    /// What the open menu's Stop is for.
    opened: OpenedStop,
    /// The model the menu and the button show now.
    model: Option<StatusItemModel>,
    /// The picture's state, and whether an SF Symbol drew it (false: the
    /// button's words stand in).
    icon: Option<(StatusItemIcon, bool)>,
}

thread_local! {
    static INSTALLED: RefCell<Option<Installed>> = const { RefCell::new(None) };
}

/// What the menu's Stop entry was for as it opened. Never panics on a
/// borrowed slot (a click delivered while the item is being changed reads
/// nothing, and a Stop then does nothing).
fn opened_stop() -> OpenedStop {
    INSTALLED
        .with(|cell| Some(cell.try_borrow().ok()?.as_ref()?.opened.clone()))
        .unwrap_or_default()
}

/// Each fallback is said once per run, not at every state change.
static SYMBOL_MISSING_LOGGED: AtomicBool = AtomicBool::new(false);
static TINT_MISSING_LOGGED: AtomicBool = AtomicBool::new(false);

/// Puts the item in the menu bar, its commands sent on `sender`. True when
/// it shows (already showing included); false off the main thread.
pub fn install(sender: UnboundedSender<StatusItemClick>) -> bool {
    let Some(mtm) = MainThreadMarker::new() else {
        return false;
    };
    if is_installed() {
        return true;
    }
    let item = NSStatusBar::systemStatusBar().statusItemWithLength(NSVariableStatusItemLength);
    item.setAutosaveName(Some(&NSString::from_str(AUTOSAVE_NAME)));
    let menu = NSMenu::new(mtm);
    // Our entries say whether they are enabled; AppKit's validation would
    // ask the responder chain (GPUI's delegate) instead.
    menu.setAutoenablesItems(false);
    let delegate = StatusItemMenuDelegate::new(mtm);
    menu.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
    item.setMenu(Some(&menu));
    item.setVisible(true);
    let target = StatusItemTarget::new(sender);
    INSTALLED.with_borrow_mut(|slot| {
        *slot = Some(Installed {
            item,
            menu,
            target,
            _delegate: delegate,
            opened: OpenedStop::default(),
            model: None,
            icon: None,
        });
    });
    true
}

/// Shows `model`: the picture and the accessible name when they changed,
/// the entries' words and enabled states, and a rebuilt menu only when its
/// rows changed kind. Does nothing while the item is not installed.
pub fn update(model: &StatusItemModel) {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    INSTALLED.with_borrow_mut(|slot| {
        let Some(installed) = slot else {
            return;
        };
        if installed.model.as_ref() == Some(model) {
            return;
        }
        let previous = installed.model.take();
        let icon_changed = installed.icon.map(|(icon, _)| icon) != Some(model.icon);
        let label_changed = previous.as_ref().map(|it| it.label.as_str()) != Some(&model.label);
        if let Some(button) = installed.item.button(mtm) {
            if icon_changed {
                let drawn = match picture(model.icon) {
                    Some(image) => {
                        button.setImage(Some(&image));
                        button.setTitle(&NSString::from_str(""));
                        true
                    }
                    None => {
                        button.setImage(None);
                        button.setTitle(&NSString::from_str(fallback_title(model.icon)));
                        false
                    }
                };
                installed.icon = Some((model.icon, drawn));
            }
            if icon_changed || label_changed {
                let label = NSString::from_str(&model.label);
                button.setToolTip(Some(&label));
                // SAFETY: `setAccessibilityLabel:` is NSAccessibility's,
                // which every NSView (the button) implements; main thread.
                let _: () = unsafe { msg_send![&*button, setAccessibilityLabel: &*label] };
            }
        }
        match previous {
            Some(previous) if previous.same_shape(model) => {
                for (index, (before, now)) in
                    previous.entries.iter().zip(&model.entries).enumerate()
                {
                    if before == now {
                        continue;
                    }
                    if let Some(item) = installed.menu.itemAtIndex(index as isize) {
                        if let Some(title) = now.title() {
                            item.setTitle(&NSString::from_str(title));
                        }
                        item.setEnabled(now.enabled());
                    }
                }
            }
            _ => rebuild(&installed.menu, &installed.target, &model.entries, mtm),
        }
        installed.model = Some(model.clone());
    });
}

/// Takes the item out of the menu bar (Settings' switch turned off). Does
/// nothing when it is not there. Quitting never calls this: the process
/// ending takes the item away.
///
/// `removeStatusItem:` and the item's release each delete its saved ⌘-drag
/// position (probed on macOS 26, 2026-12-14, plan 265), so the position is
/// put back once the item is gone, and it returns where the person left it
/// when the switch is turned on.
pub fn remove() {
    if MainThreadMarker::new().is_none() {
        return;
    }
    let Some(installed) = INSTALLED.with_borrow_mut(Option::take) else {
        return;
    };
    let defaults = NSUserDefaults::standardUserDefaults();
    let key = preferred_position_key();
    let kept = defaults.objectForKey(&key);
    NSStatusBar::systemStatusBar().removeStatusItem(&installed.item);
    // Released first: the item's release forgets the position too.
    drop(installed);
    if let Some(kept) = kept {
        // SAFETY: the value AppKit itself stored under this key (a property
        // list number), written back unchanged; main thread.
        unsafe { defaults.setObject_forKey(Some(&kept), &key) };
    }
}

/// The domain the app's user defaults live in: the bundle's identifier, or
/// the executable's name for an unbundled dev build (CFPreferences' rule).
fn defaults_domain() -> String {
    objc2_foundation::NSBundle::mainBundle()
        .bundleIdentifier()
        .map(|id| id.to_string())
        .unwrap_or_else(|| {
            objc2_foundation::NSProcessInfo::processInfo()
                .processName()
                .to_string()
        })
}

/// The saved ⌘-drag position, when the person has one.
fn preferred_position() -> Option<f64> {
    let value = NSUserDefaults::standardUserDefaults().objectForKey(&preferred_position_key())?;
    let number = value.downcast::<NSNumber>().ok()?;
    Some(number.doubleValue())
}

/// Whether the item is in the menu bar.
pub fn is_installed() -> bool {
    INSTALLED.with_borrow(Option::is_some)
}

/// The menu's rows, built again: one `NSMenuItem` per entry.
fn rebuild(
    menu: &NSMenu,
    target: &StatusItemTarget,
    entries: &[StatusItemEntry],
    mtm: MainThreadMarker,
) {
    menu.removeAllItems();
    for entry in entries {
        let item = match entry {
            StatusItemEntry::Separator => NSMenuItem::separatorItem(mtm),
            StatusItemEntry::Line { title } => {
                // SAFETY: a plain item with no action; main thread.
                let item = unsafe {
                    NSMenuItem::initWithTitle_action_keyEquivalent(
                        mtm.alloc(),
                        &NSString::from_str(title),
                        None,
                        &NSString::from_str(""),
                    )
                };
                item.setEnabled(false);
                item
            }
            StatusItemEntry::Action {
                title,
                command,
                enabled,
            } => {
                // SAFETY: our selector, sent to our target (set below), which
                // implements it; main thread.
                let item = unsafe {
                    NSMenuItem::initWithTitle_action_keyEquivalent(
                        mtm.alloc(),
                        &NSString::from_str(title),
                        Some(command_selector()),
                        &NSString::from_str(""),
                    )
                };
                // SAFETY: the target is retained by `Installed` for as long
                // as the menu, which holds the item, is.
                unsafe { item.setTarget(Some(target)) };
                item.setTag(command.tag());
                item.setEnabled(*enabled);
                item
            }
        };
        menu.addItem(&item);
    }
}

/// How a red symbol is painted.
#[derive(Clone, Copy)]
enum Red {
    /// Every layer in the one red: the on-air waves and their dot.
    Palette,
    /// The primary layer in red, the others in lighter reds: the recording
    /// symbol's disc and its dot read apart. One palette red would paint
    /// both, a solid red dot.
    Hierarchical,
}

/// The SF Symbol for `icon` (macOS 11+; the app's floor is 12): a template
/// ring at idle, which the menu bar tints; red while Record is lit or on
/// air. `None` when AppKit has no such symbol.
fn picture(icon: StatusItemIcon) -> Option<Retained<NSImage>> {
    let (name, red) = match icon {
        StatusItemIcon::Idle => ("record.circle", None),
        StatusItemIcon::Recording => ("record.circle.fill", Some(Red::Hierarchical)),
        StatusItemIcon::OnAir => ("dot.radiowaves.left.and.right", Some(Red::Palette)),
    };
    let description = NSString::from_str(APP_NAME);
    let Some(image) = NSImage::imageWithSystemSymbolName_accessibilityDescription(
        &NSString::from_str(name),
        Some(&description),
    ) else {
        if !SYMBOL_MISSING_LOGGED.swap(true, Ordering::Relaxed) {
            eprintln!(
                "[videorc-app] The menu bar item has no {name:?} symbol; it shows its name instead."
            );
        }
        return None;
    };
    let Some(red) = red else {
        image.setTemplate(true);
        return Some(image);
    };
    match tinted_red(&image, red) {
        Some(tinted) => {
            tinted.setTemplate(false);
            Some(tinted)
        }
        None => {
            if !TINT_MISSING_LOGGED.swap(true, Ordering::Relaxed) {
                eprintln!(
                    "[videorc-app] The menu bar item could not tint {name:?} red; it shows in the menu bar's colour."
                );
            }
            image.setTemplate(true);
            Some(image)
        }
    }
}

/// `image` drawn in the system red (`NSImageSymbolConfiguration
/// configurationWithPaletteColors:` or `configurationWithHierarchicalColor:`,
/// both macOS 12).
fn tinted_red(image: &NSImage, red: Red) -> Option<Retained<NSImage>> {
    let class = AnyClass::get(c"NSImageSymbolConfiguration")?;
    let config: Option<Retained<AnyObject>> = match red {
        Red::Palette => {
            let colors = NSArray::from_retained_slice(&[NSColor::systemRedColor()]);
            // SAFETY: a class method that answers an autoreleased
            // configuration (or nil before macOS 12); main thread.
            unsafe { msg_send![class, configurationWithPaletteColors: &*colors] }
        }
        Red::Hierarchical => {
            let color = NSColor::systemRedColor();
            // SAFETY: as above, with one NSColor.
            unsafe { msg_send![class, configurationWithHierarchicalColor: &*color] }
        }
    };
    let config = config?;
    // SAFETY: NSImage's `imageWithSymbolConfiguration:` (macOS 11) answers a
    // new image or nil; main thread.
    unsafe { msg_send![image, imageWithSymbolConfiguration: &*config] }
}

/// The smoke's `status-item-state`: the item as AppKit has it.
pub fn state_json() -> Result<Value, String> {
    let Some(mtm) = MainThreadMarker::new() else {
        return Err("status-item-state must run on the macOS main thread.".into());
    };
    Ok(INSTALLED.with_borrow(|slot| {
        let Some(installed) = slot else {
            return json!({
                "present": false,
                "visible": false,
                "icon": null,
                "symbol": null,
                "template": null,
                "accessibilityLabel": null,
                "toolTip": null,
                "title": null,
                "autosaveName": null,
                "preferredPosition": preferred_position(),
                "defaultsDomain": defaults_domain(),
                "entries": [],
            });
        };
        let button = installed.item.button(mtm);
        let label = button.as_ref().and_then(|button| {
            // SAFETY: NSAccessibility's getter on the button; main thread.
            let label: Option<Retained<NSString>> =
                unsafe { msg_send![&**button, accessibilityLabel] };
            label.map(|label| label.to_string())
        });
        let tool_tip = button
            .as_ref()
            .and_then(|button| button.toolTip())
            .map(|tip| tip.to_string());
        let title = button.as_ref().map(|button| button.title().to_string());
        json!({
            "present": true,
            "visible": installed.item.isVisible(),
            "icon": installed.icon.map(|(icon, _)| icon.as_str()),
            "symbol": installed.icon.map(|(_, drawn)| drawn),
            // AppKit's own image: a template is drawn in the menu bar's
            // colour, so a lit picture must not be one (the red tint ran).
            "template": button
                .as_ref()
                .and_then(|button| button.image())
                .map(|image| image.isTemplate()),
            "accessibilityLabel": label,
            "toolTip": tool_tip,
            "title": title,
            "autosaveName": installed.item.autosaveName().to_string(),
            "preferredPosition": preferred_position(),
            "defaultsDomain": defaults_domain(),
            "entries": read_entries(&installed.menu, &installed.target),
        })
    }))
}

/// The menu's rows as AppKit has them: words, enabled state, and the
/// command an entry runs when it is ours (our target, our selector).
fn read_entries(menu: &NSMenu, target: &StatusItemTarget) -> Value {
    let ours: *const AnyObject = (target as *const StatusItemTarget).cast();
    let mut rows = Vec::new();
    for index in 0..menu.numberOfItems() {
        let Some(item) = menu.itemAtIndex(index) else {
            continue;
        };
        if item.isSeparatorItem() {
            rows.push(json!({ "separator": true }));
            continue;
        }
        let targeted = item
            .target()
            .is_some_and(|target| std::ptr::eq(&*target as *const AnyObject, ours));
        let command = (targeted && item.action() == Some(command_selector()))
            .then(|| StatusItemCommand::from_tag(item.tag()))
            .flatten();
        rows.push(json!({
            "separator": false,
            "title": item.title().to_string(),
            "enabled": item.isEnabled(),
            "command": command.map(StatusItemCommand::as_str),
        }));
    }
    Value::Array(rows)
}

/// The smoke's `status-item-activate`: opens the menu as far as its delegate
/// goes, then picks the entry named `title` as a click would
/// (`performActionForItemAtIndex:`), refusing one that is missing, dimmed, or
/// a line of words. `phase` does only the opening or only the pick, so the
/// smoke can change the session in between as a menu left open sees it.
pub fn activate(title: &str, phase: StatusItemClickPhase) -> Result<Value, String> {
    if MainThreadMarker::new().is_none() {
        return Err("status-item-activate must run on the macOS main thread.".into());
    }
    // Out of the slot first: the action runs our target, which must find
    // nothing borrowed.
    let menu = INSTALLED
        .with_borrow(|slot| slot.as_ref().map(|installed| installed.menu.clone()))
        .ok_or("The menu bar item is not in the menu bar.")?;
    for index in 0..menu.numberOfItems() {
        let Some(item) = menu.itemAtIndex(index) else {
            continue;
        };
        if item.isSeparatorItem() || item.title().to_string() != title {
            continue;
        }
        if !item.isEnabled() {
            return Err(format!(
                "The menu bar item's \"{title}\" entry is disabled."
            ));
        }
        let command = (item.action() == Some(command_selector()))
            .then(|| StatusItemCommand::from_tag(item.tag()))
            .flatten()
            .ok_or_else(|| format!("The menu bar item's \"{title}\" entry is not a command."))?;
        if phase != StatusItemClickPhase::Pick {
            // Only once the row is known to be there, so a refused request
            // leaves the last opening as it was.
            // `performActionForItemAtIndex:` opens nothing, so AppKit asks the
            // menu's own delegate nothing: ask it here.
            let delegate = menu
                .delegate()
                .ok_or("The menu bar item's menu has no delegate.")?;
            // SAFETY: our delegate implements it; main thread.
            let _: () = unsafe { msg_send![&*delegate, menuWillOpen: &*menu] };
        }
        if phase == StatusItemClickPhase::Open {
            return Ok(json!({ "opened": title, "command": command.as_str() }));
        }
        menu.performActionForItemAtIndex(index);
        return Ok(json!({ "activated": title, "command": command.as_str() }));
    }
    Err(format!("The menu bar item has no \"{title}\" entry."))
}

#[cfg(test)]
mod tests {
    use objc2::{ClassType, define_class};
    use tokio::sync::mpsc::unbounded_channel;

    use super::*;

    pub struct FakeItemIvars {
        tag: isize,
    }

    define_class!(
        /// Stands in for the `NSMenuItem` AppKit sends (`NSMenuItem` itself
        /// is main-thread only, and test threads never are).
        #[unsafe(super(NSObject))]
        #[name = "VideorcGpuiStatusItemTestSender"]
        #[ivars = FakeItemIvars]
        struct FakeItem;

        impl FakeItem {
            #[unsafe(method(tag))]
            fn tag(&self) -> isize {
                self.ivars().tag
            }
        }
    );

    fn fake_item(tag: isize) -> Retained<FakeItem> {
        let this = FakeItem::alloc().set_ivars(FakeItemIvars { tag });
        unsafe { msg_send![super(this), init] }
    }

    #[test]
    fn the_target_sends_the_command_its_entry_carries() {
        let (sender, mut commands) = unbounded_channel();
        let target = StatusItemTarget::new(sender);
        for command in StatusItemCommand::ALL {
            let item = fake_item(command.tag());
            unsafe {
                let _: () = msg_send![&*target, statusItemCommand: &*item];
            }
            assert_eq!(
                commands.try_recv(),
                Ok(StatusItemClick {
                    command,
                    // No item in this thread: no session known.
                    opened: OpenedStop::default(),
                })
            );
        }
    }

    #[test]
    fn a_foreign_tag_or_no_sender_sends_nothing() {
        let (sender, mut commands) = unbounded_channel();
        let target = StatusItemTarget::new(sender);
        // AppKit's default tag, and a GPUI menu action's index.
        for tag in [0, 42, -1] {
            let item = fake_item(tag);
            unsafe {
                let _: () = msg_send![&*target, statusItemCommand: &*item];
            }
        }
        unsafe {
            let _: () = msg_send![&*target, statusItemCommand: std::ptr::null::<AnyObject>()];
        }
        assert!(commands.try_recv().is_err());
    }

    #[test]
    fn the_target_answers_our_selector_only() {
        let class = StatusItemTarget::class();
        assert!(class.instance_method(command_selector()).is_some());
        // GPUI's selector stays its own delegate's.
        assert!(class.instance_method(sel!(handleGPUIMenuItem:)).is_none());
    }

    #[test]
    fn off_the_main_thread_nothing_is_installed() {
        // Test threads are never the process's main thread.
        let (sender, _commands) = unbounded_channel();
        assert!(!install(sender));
        assert!(!is_installed());
        update(&StatusItemModel {
            icon: StatusItemIcon::Idle,
            label: "Videorc, Ready".into(),
            entries: Vec::new(),
            pulse: false,
            stop_target: None,
            recording_run: None,
            offers_stop: false,
        });
        remove();
        assert_eq!(
            state_json().unwrap_err(),
            "status-item-state must run on the macOS main thread."
        );
        assert_eq!(
            activate("Start recording", StatusItemClickPhase::Whole).unwrap_err(),
            "status-item-activate must run on the macOS main thread."
        );
    }

    #[test]
    fn a_missing_symbol_still_leaves_words_in_the_menu_bar() {
        for icon in [
            StatusItemIcon::Idle,
            StatusItemIcon::Recording,
            StatusItemIcon::OnAir,
        ] {
            assert!(fallback_title(icon).contains("Videorc"), "{icon:?}");
        }
        assert_ne!(
            fallback_title(StatusItemIcon::Idle),
            fallback_title(StatusItemIcon::Recording),
            "lit reads differently from idle without colour"
        );
    }
}
