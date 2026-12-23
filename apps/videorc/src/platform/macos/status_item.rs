//! The menu bar item (plan 265): an `NSStatusItem` with Videorc's state as
//! its picture and a menu of quick actions. The model is the
//! core's (`videorc_app_core::desktop::status_item`); this module only hands
//! it to AppKit and reads it back for the smokes.
//!
//! - A click on the item opens its menu (`setMenu`), on either button. The
//!   item itself has no action: nothing starts a recording but the Start
//!   recording entry.
//! - Every entry that runs something has our own target
//!   ([`StatusItemTarget`]) and our own selector (`statusItemCommand:`), with
//!   the command in its `tag` (and a scene's id in its `representedObject`).
//!   Never a nil target and never GPUI's
//!   `handleGPUIMenuItem:`: GPUI's delegate routes by tag into its own menu
//!   actions and would run the wrong one.
//! - The target only sends the command on a channel (`app::status_item`
//!   runs it); it never calls back into GPUI.
//! - While the menu is open its rows keep their places and what they do
//!   (`StatusItemModel::held_open`), and nothing is rebuilt: a rebuild would
//!   close the scenes' submenu and move the rows under the pointer. The
//!   latest model waits for [`settle`].
//!
//! Main thread only: the item, its menu and its pictures live in a
//! thread-local, which also keeps them retained (a released item leaves the
//! menu bar).

use std::cell::RefCell;

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Bool, NSObject, NSObjectProtocol, ProtocolObject, Sel};
use objc2::{
    AllocAnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel,
};
use objc2_app_kit::{
    NSAffineTransformNSAppKitAdditions, NSApplication, NSBezierPath, NSColor,
    NSControlStateValueOff, NSControlStateValueOn, NSGraphicsContext, NSImage, NSImageCacheMode,
    NSLineCapStyle, NSMenu, NSMenuDelegate, NSMenuItem, NSStatusBar, NSStatusItem,
    NSVariableStatusItemLength, NSWindingRule, NSWindow, NSWindowNumberListOptions,
};
use objc2_foundation::{
    NSAffineTransform, NSNumber, NSPoint, NSRect, NSSize, NSString, NSUserDefaults,
};
use serde_json::{Value, json};
use tokio::sync::mpsc::UnboundedSender;
use videorc_app_core::desktop::menu_bar_picture::{self, MARK_SIZE, PathStep, Point, RedShape};
use videorc_app_core::desktop::status_item::{
    APP_NAME, OpenedMenu, StatusItemClick, StatusItemCommand, StatusItemEntry, StatusItemEvent,
    StatusItemIcon, StatusItemModel, StatusItemScene,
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
    sender: UnboundedSender<StatusItemEvent>,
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
                // Only a scene's row carries an object: its id.
                let scene = (command == StatusItemCommand::SwitchScene)
                    .then(|| scene_of(sender))
                    .flatten();
                // What the menu's Stop was for as it opened: the Stop runs
                // later, on the GPUI side, and must not reach a newer one.
                let _ = self
                    .ivars()
                    .sender
                    .send(StatusItemEvent::Click(StatusItemClick {
                        command,
                        opened: opened_menu(),
                        scene,
                    }));
            }
        }
    }
);

impl StatusItemTarget {
    fn new(sender: UnboundedSender<StatusItemEvent>) -> Retained<Self> {
        let this = Self::alloc().set_ivars(TargetIvars { sender });
        // SAFETY: NSObject's designated initializer on a fresh allocation.
        unsafe { msg_send![super(this), init] }
    }

    fn tell(&self, event: StatusItemEvent) {
        let _ = self.ivars().sender.send(event);
    }
}

/// The scene's id a Switch scene row carries (`representedObject`).
fn scene_of(sender: &AnyObject) -> Option<String> {
    // SAFETY: `sender` is the `NSMenuItem` that fired; the property is an
    // object or nil, and only a string is read from it.
    let object: Option<Retained<AnyObject>> = unsafe { msg_send![sender, representedObject] };
    let id = object?.downcast::<NSString>().ok()?;
    Some(id.to_string())
}

define_class!(
    /// The menu's delegate: AppKit asks it as the menu opens, and the Stop
    /// entry stays with the session shown then ([`OpenedMenu`]). GPUI's main
    /// queue runs while a menu tracks, so [`update`] can change the rows
    /// under the pointer.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "VideorcGpuiStatusItemMenuDelegate"]
    pub struct StatusItemMenuDelegate;

    unsafe impl NSObjectProtocol for StatusItemMenuDelegate {}

    unsafe impl NSMenuDelegate for StatusItemMenuDelegate {
        /// AppKit asks this just before it opens the menu, the one moment
        /// rows may change: a menu opened again before the app's [`settle`]
        /// ran must not show the last opening's held rows.
        #[unsafe(method(menuNeedsUpdate:))]
        fn menu_needs_update(&self, _menu: &NSMenu) {
            if INSTALLED.with(|cell| cell.try_borrow_mut().is_ok()) {
                settle();
            }
        }

        #[unsafe(method(menuWillOpen:))]
        fn menu_will_open(&self, _menu: &NSMenu) {
            INSTALLED.with(|cell| {
                if let Ok(mut slot) = cell.try_borrow_mut()
                    && let Some(installed) = slot.as_mut()
                {
                    installed.opened = installed
                        .model
                        .as_ref()
                        .map(OpenedMenu::on)
                        .unwrap_or_default();
                    installed.held = installed.model.clone();
                    installed.target.tell(StatusItemEvent::Opened);
                }
            });
        }

        /// AppKit closes the menu before it sends the picked row's action,
        /// so nothing is rebuilt here: the app calls [`settle`] on a later
        /// turn of the main queue. `opened` stays for that action.
        #[unsafe(method(menuDidClose:))]
        fn menu_did_close(&self, _menu: &NSMenu) {
            INSTALLED.with(|cell| {
                if let Ok(mut slot) = cell.try_borrow_mut()
                    && let Some(installed) = slot.as_mut()
                {
                    installed.held = None;
                    installed.target.tell(StatusItemEvent::Closed);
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
    opened: OpenedMenu,
    /// The model the menu opened on, while it is open.
    held: Option<StatusItemModel>,
    /// The latest model, while the rows of a menu that opened on an earlier
    /// one stay as they were.
    waiting: Option<StatusItemModel>,
    /// The model the menu and the button show now.
    model: Option<StatusItemModel>,
    /// The state the picture shows.
    icon: Option<StatusItemIcon>,
}

thread_local! {
    static INSTALLED: RefCell<Option<Installed>> = const { RefCell::new(None) };
}

/// What the menu's Stop entry was for as it opened. Never panics on a
/// borrowed slot (a click delivered while the item is being changed reads
/// nothing, and a Stop then does nothing).
fn opened_menu() -> OpenedMenu {
    INSTALLED
        .with(|cell| Some(cell.try_borrow().ok()?.as_ref()?.opened.clone()))
        .unwrap_or_default()
}

/// Puts the item in the menu bar, its commands sent on `sender`. True when
/// it shows (already showing included); false off the main thread.
pub fn install(sender: UnboundedSender<StatusItemEvent>) -> bool {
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
            opened: OpenedMenu::default(),
            held: None,
            waiting: None,
            model: None,
            icon: None,
        });
    });
    true
}

/// The menu closed: shows what changed while it was open.
pub fn settle() {
    let waiting = INSTALLED.with_borrow_mut(|slot| {
        let installed = slot.as_mut()?;
        // Opened again meanwhile: the next close settles it.
        installed
            .held
            .is_none()
            .then(|| installed.waiting.take())
            .flatten()
    });
    if let Some(model) = waiting {
        update(&model);
    }
}

/// Shows `model`: the picture and the accessible name when they changed,
/// the entries' words, ticks and enabled states, and a rebuilt menu only when
/// its rows changed kind, which waits while the menu is open. Does nothing
/// while the item is not installed.
pub fn update(model: &StatusItemModel) {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    INSTALLED.with_borrow_mut(|slot| {
        let Some(installed) = slot else {
            return;
        };
        let held = installed.held.as_ref().map(|held| held.held_open(model));
        installed.waiting = held.is_some().then(|| model.clone());
        let model = held.as_ref().unwrap_or(model);
        if installed.model.as_ref() == Some(model) {
            return;
        }
        let previous = installed.model.take();
        let icon_changed = installed.icon != Some(model.icon);
        let label_changed = previous.as_ref().map(|it| it.label.as_str()) != Some(&model.label);
        if let Some(button) = installed.item.button(mtm) {
            if icon_changed {
                button.setImage(Some(&picture(model.icon)));
                installed.icon = Some(model.icon);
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
                        set_row(&item, now);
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
    // An open menu goes with its item. The slot is empty already, so its
    // delegate finds nothing to do.
    installed.menu.cancelTrackingWithoutAnimation();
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

/// Sets a row's words, state, tick and command in place, on an item built
/// for the same kind of entry.
fn set_row(item: &NSMenuItem, entry: &StatusItemEntry) {
    if let Some(title) = entry.title() {
        item.setTitle(&NSString::from_str(title));
    }
    item.setEnabled(entry.enabled());
    match entry {
        StatusItemEntry::Action {
            command, checked, ..
        } => {
            item.setTag(command.tag());
            set_tick(item, *checked);
        }
        StatusItemEntry::Scenes { scenes, .. } => {
            let Some(menu) = item.submenu() else {
                return;
            };
            for (index, scene) in scenes.iter().enumerate() {
                if let Some(item) = menu.itemAtIndex(index as isize) {
                    set_scene(&item, scene);
                }
            }
        }
        StatusItemEntry::Line { .. } | StatusItemEntry::Separator => {}
    }
}

fn set_scene(item: &NSMenuItem, scene: &StatusItemScene) {
    item.setTitle(&NSString::from_str(&scene.name));
    item.setEnabled(scene.enabled);
    set_tick(item, scene.current);
}

/// The system's own tick, which VoiceOver reads too.
fn set_tick(item: &NSMenuItem, on: bool) {
    item.setState(if on {
        NSControlStateValueOn
    } else {
        NSControlStateValueOff
    });
}

/// A row that runs `command` on our target.
fn command_item(
    target: &StatusItemTarget,
    title: &str,
    command: StatusItemCommand,
    mtm: MainThreadMarker,
) -> Retained<NSMenuItem> {
    // SAFETY: our selector, sent to our target (set below), which implements
    // it; main thread.
    let item = unsafe {
        NSMenuItem::initWithTitle_action_keyEquivalent(
            mtm.alloc(),
            &NSString::from_str(title),
            Some(command_selector()),
            &NSString::from_str(""),
        )
    };
    // SAFETY: the target is retained by `Installed` for as long as the menu,
    // which holds the item, is.
    unsafe { item.setTarget(Some(target)) };
    item.setTag(command.tag());
    item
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
            StatusItemEntry::Action { title, command, .. } => {
                command_item(target, title, *command, mtm)
            }
            StatusItemEntry::Scenes { title, scenes, .. } => {
                let submenu = NSMenu::new(mtm);
                submenu.setAutoenablesItems(false);
                for scene in scenes {
                    let item =
                        command_item(target, &scene.name, StatusItemCommand::SwitchScene, mtm);
                    let id = NSString::from_str(&scene.id);
                    // SAFETY: the property takes any object and retains it;
                    // main thread.
                    let _: () = unsafe { msg_send![&*item, setRepresentedObject: &*id] };
                    set_scene(&item, scene);
                    submenu.addItem(&item);
                }
                // SAFETY: a plain item with no action of its own; main thread.
                let item = unsafe {
                    NSMenuItem::initWithTitle_action_keyEquivalent(
                        mtm.alloc(),
                        &NSString::from_str(title),
                        None,
                        &NSString::from_str(""),
                    )
                };
                item.setSubmenu(Some(&submenu));
                item
            }
        };
        set_row(&item, entry);
        menu.addItem(&item);
    }
}

/// Videorc's mark for `icon` (`desktop::menu_bar_picture`), drawn at the
/// display's own scale. At idle a template, which the menu bar tints. While
/// recording or on air it can't be one, as its dot or waves are red, so the
/// mark takes the label colour of the menu bar it is drawn in.
fn picture(icon: StatusItemIcon) -> Retained<NSImage> {
    let picture = menu_bar_picture::picture(icon);
    let mark = menu_bar_picture::mark();
    let template = picture.red.is_empty();
    let draw = block2::RcBlock::new(move |into: NSRect| {
        // AppKit may draw straight into the button, at a place and size of
        // its own.
        NSGraphicsContext::saveGraphicsState_class();
        let place = NSAffineTransform::transform();
        place.translateXBy_yBy(into.origin.x, into.origin.y);
        place.scaleXBy_yBy(
            into.size.width / picture.width,
            into.size.height / MARK_SIZE,
        );
        place.concat();
        // A template is only a mask, so its ink is solid: the label colour
        // lets some of the bar through and would dim it twice.
        if template {
            NSColor::blackColor().setFill();
        } else {
            NSColor::labelColor().setFill();
        }
        mark_path(&mark, picture.mark_x).fill();
        let red = NSColor::systemRedColor();
        red.setFill();
        red.setStroke();
        for shape in picture.red {
            draw_red(shape);
        }
        NSGraphicsContext::restoreGraphicsState_class();
        Bool::YES
    });
    let image = NSImage::imageWithSize_flipped_drawingHandler(
        NSSize::new(picture.width, MARK_SIZE),
        true,
        &draw,
    );
    // Drawn anew each time: the menu bar can turn from light to dark.
    image.setCacheMode(NSImageCacheMode::Never);
    image.setTemplate(template);
    image.setAccessibilityDescription(Some(&NSString::from_str(APP_NAME)));
    image
}

fn mark_path(steps: &[PathStep], mark_x: f64) -> Retained<NSBezierPath> {
    let at = |(x, y): Point| NSPoint::new(x + mark_x, y);
    let path = NSBezierPath::bezierPath();
    path.setWindingRule(NSWindingRule::EvenOdd);
    for step in steps {
        match *step {
            PathStep::Move(to) => path.moveToPoint(at(to)),
            PathStep::Line(to) => path.lineToPoint(at(to)),
            PathStep::Curve(a, b, to) => {
                path.curveToPoint_controlPoint1_controlPoint2(at(to), at(a), at(b));
            }
            PathStep::Close => path.closePath(),
        }
    }
    path
}

fn draw_red(shape: &RedShape) {
    match *shape {
        RedShape::Dot { center, radius } => {
            let (x, y) = center;
            NSBezierPath::bezierPathWithOvalInRect(NSRect::new(
                NSPoint::new(x - radius, y - radius),
                NSSize::new(radius * 2.0, radius * 2.0),
            ))
            .fill();
        }
        RedShape::Wave {
            center,
            radius,
            from,
            to,
            width,
        } => {
            let path = NSBezierPath::bezierPath();
            path.setLineWidth(width);
            path.setLineCapStyle(NSLineCapStyle::Round);
            path.appendBezierPathWithArcWithCenter_radius_startAngle_endAngle(
                NSPoint::new(center.0, center.1),
                radius,
                from,
                to,
            );
            path.stroke();
        }
    }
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
            "icon": installed.icon.map(StatusItemIcon::as_str),
            // AppKit's own image: a template is drawn in the menu bar's
            // colour, so a picture with red in it must not be one.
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
            "app": windows_json(mtm),
        })
    }))
}

/// Videorc's windows and where they stand, for the smoke's Open Notes and Open
/// Stream Manager: `order` is every app's window numbers on this Space, front
/// to back. Numbers only: no other app's name or title is read.
fn windows_json(mtm: MainThreadMarker) -> Value {
    let app = NSApplication::sharedApplication(mtm);
    let windows: Vec<Value> = app
        .windows()
        .iter()
        .filter(|window| !window.title().is_empty())
        .map(|window| {
            json!({
                "title": window.title().to_string(),
                "number": window.windowNumber(),
                "key": window.isKeyWindow(),
                "visible": window.isVisible(),
                "minimized": window.isMiniaturized(),
            })
        })
        .collect();
    let order: Vec<i64> =
        NSWindow::windowNumbersWithOptions(NSWindowNumberListOptions::AllApplications, mtm)
            .map(|numbers| numbers.iter().map(|number| number.as_i64()).collect())
            .unwrap_or_default();
    json!({ "active": app.isActive(), "windows": windows, "order": order })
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
            "checked": item.state() == NSControlStateValueOn,
            "command": command.map(StatusItemCommand::as_str),
            "entries": item.submenu().map(|menu| read_entries(&menu, target)),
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
    // `performActionForItemAtIndex:` opens and closes nothing, so the menu's
    // own delegate hears of both from here, in AppKit's order.
    let delegate = menu
        .delegate()
        .ok_or("The menu bar item's menu has no delegate.")?;
    if phase != StatusItemClickPhase::Pick {
        // SAFETY: our delegate implements it; main thread.
        let _: () = unsafe { msg_send![&*delegate, menuNeedsUpdate: &*menu] };
    }
    // A scene is picked in its submenu, by its name.
    let named = |menu: &NSMenu| {
        (0..menu.numberOfItems()).find(|index| {
            menu.itemAtIndex(*index)
                .is_some_and(|item| !item.isSeparatorItem() && item.title().to_string() == title)
        })
    };
    let holder = std::iter::once(menu.clone())
        .chain((0..menu.numberOfItems()).filter_map(|index| menu.itemAtIndex(index)?.submenu()))
        .find_map(|menu| named(&menu).map(|index| (menu, index)));
    if let Some((holder, index)) = holder
        && let Some(item) = holder.itemAtIndex(index)
    {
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
            // SAFETY: our delegate implements it; main thread.
            let _: () = unsafe { msg_send![&*delegate, menuWillOpen: &*menu] };
        }
        if phase == StatusItemClickPhase::Open {
            return Ok(json!({ "opened": title, "command": command.as_str() }));
        }
        // SAFETY: our delegate implements it; main thread.
        let _: () = unsafe { msg_send![&*delegate, menuDidClose: &*menu] };
        holder.performActionForItemAtIndex(index);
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
        scene: Option<Retained<NSString>>,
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

            #[unsafe(method_id(representedObject))]
            fn represented_object(&self) -> Option<Retained<NSString>> {
                self.ivars().scene.clone()
            }
        }
    );

    fn fake_item(tag: isize) -> Retained<FakeItem> {
        // A scene's id on every item: only Switch scene may read it.
        let scene = Some(NSString::from_str("scene-b"));
        let this = FakeItem::alloc().set_ivars(FakeItemIvars { tag, scene });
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
                Ok(StatusItemEvent::Click(StatusItemClick {
                    command,
                    // No item in this thread: no session known.
                    opened: OpenedMenu::default(),
                    scene: (command == StatusItemCommand::SwitchScene)
                        .then(|| "scene-b".to_string()),
                }))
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
            hidden_since: None,
        });
        settle();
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
    /// `icon`'s picture at one pixel a point, as RGBA rows, drawn as on a
    /// light or a dark menu bar, `inset` points in from every edge.
    fn pixels(icon: StatusItemIcon, dark: bool, inset: usize) -> Vec<Vec<[u8; 4]>> {
        use objc2_app_kit::{
            NSAppearance, NSAppearanceNameAqua, NSAppearanceNameDarkAqua, NSBitmapImageRep,
            NSDeviceRGBColorSpace,
        };
        let image = picture(icon);
        let size = image.size();
        let wide = size.width as usize + inset * 2;
        let high = size.height as usize + inset * 2;
        // SAFETY: AppKit allocates the planes itself (null), 8-bit RGBA.
        let bitmap = unsafe {
            NSBitmapImageRep::initWithBitmapDataPlanes_pixelsWide_pixelsHigh_bitsPerSample_samplesPerPixel_hasAlpha_isPlanar_colorSpaceName_bytesPerRow_bitsPerPixel(
                NSBitmapImageRep::alloc(),
                std::ptr::null_mut(),
                wide as isize,
                high as isize,
                8,
                4,
                true,
                false,
                NSDeviceRGBColorSpace,
                0,
                32,
            )
        }
        .expect("a bitmap");
        // SAFETY: AppKit's own constants.
        let name = unsafe {
            if dark {
                NSAppearanceNameDarkAqua
            } else {
                NSAppearanceNameAqua
            }
        };
        let context = NSGraphicsContext::graphicsContextWithBitmapImageRep(&bitmap)
            .expect("a context on the bitmap");
        let draw = block2::RcBlock::new(|| {
            NSGraphicsContext::saveGraphicsState_class();
            NSGraphicsContext::setCurrentContext(Some(&context));
            image.drawInRect(NSRect::new(NSPoint::new(inset as f64, inset as f64), size));
            context.flushGraphics();
            NSGraphicsContext::restoreGraphicsState_class();
        });
        NSAppearance::appearanceNamed(name)
            .expect("the system's appearance")
            .performAsCurrentDrawingAppearance(&draw);
        let stride = bitmap.bytesPerRow() as usize;
        // SAFETY: the bitmap owns `high` rows of `stride` bytes and lives
        // until the copy is made.
        let bytes = unsafe { std::slice::from_raw_parts(bitmap.bitmapData(), stride * high) };
        bytes
            .chunks_exact(stride)
            .map(|row| row[..wide * 4].as_chunks::<4>().0.to_vec())
            .collect()
    }

    #[test]
    fn the_logo_takes_the_menu_bars_colour_and_the_dot_stays_red() {
        assert!(picture(StatusItemIcon::Idle).isTemplate());
        let idle = pixels(StatusItemIcon::Idle, false, 0);
        assert_eq!(idle[4][9][3], 255, "a template's ink is solid");
        for dark in [false, true] {
            let rows = pixels(StatusItemIcon::Recording, dark, 0);
            let forehead = rows[4][9];
            assert!(forehead[3] > 180, "the mark is painted: {forehead:?}");
            assert_eq!(forehead[0] > 128, dark, "readable on the bar: {forehead:?}");
            assert_eq!(rows[8][11][3], 0, "the round eye is a hole");
            let dot = rows[14][17];
            assert!(dot[0] > 180 && dot[1] < 110, "the dot is red: {dot:?}");
        }
        for icon in [StatusItemIcon::Recording, StatusItemIcon::OnAir] {
            assert!(!picture(icon).isTemplate(), "a template has no red");
        }
        // On air: a red wave on each side, and the same forehead.
        let rows = pixels(StatusItemIcon::OnAir, false, 0);
        for x in [1, 24] {
            assert!(rows[8][x][0] > 100 && rows[8][x][1] < 110, "wave at {x}");
        }
        assert_eq!(
            rows[4][13],
            pixels(StatusItemIcon::Recording, false, 0)[4][9]
        );
    }
    /// The button may be larger than the picture: the picture keeps its shape
    /// wherever AppKit puts it.
    #[test]
    fn the_picture_is_drawn_where_the_button_puts_it() {
        for icon in [
            StatusItemIcon::Idle,
            StatusItemIcon::Recording,
            StatusItemIcon::OnAir,
        ] {
            let at_the_corner = pixels(icon, false, 0);
            let moved = pixels(icon, false, 3);
            for (y, row) in moved.iter().enumerate() {
                for (x, pixel) in row.iter().enumerate() {
                    let expected = y
                        .checked_sub(3)
                        .and_then(|y| at_the_corner.get(y)?.get(x.checked_sub(3)?))
                        .copied()
                        .unwrap_or_default();
                    assert_eq!(*pixel, expected, "{icon:?} at {x}, {y}");
                }
            }
        }
    }
}
