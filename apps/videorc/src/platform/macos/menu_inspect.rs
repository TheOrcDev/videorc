//! macOS `[NSApp mainMenu]` inspection and invocation for smoke verification
//! (`app-menu`, `app-menu-activate`, `app-menu-key`; P1494-P1508).

use std::ptr;

use objc2::runtime::{AnyObject, Bool};
use objc2::{class, msg_send};
use objc2_foundation::{NSPoint, NSString};
use serde_json::{Value, json};

const SHIFT_MASK: usize = 1 << 17;
const CONTROL_MASK: usize = 1 << 18;
const OPTION_MASK: usize = 1 << 19;
const COMMAND_MASK: usize = 1 << 20;
const NS_EVENT_TYPE_KEY_DOWN: usize = 10;

unsafe fn nsstring_to_rust(ptr: *mut NSString) -> String {
    if ptr.is_null() {
        String::new()
    } else {
        unsafe { (&*ptr).to_string() }
    }
}

fn modifiers_json(mask: usize) -> Vec<&'static str> {
    let mut out = Vec::new();
    if mask & CONTROL_MASK != 0 {
        out.push("ctrl");
    }
    if mask & OPTION_MASK != 0 {
        out.push("alt");
    }
    if mask & SHIFT_MASK != 0 {
        out.push("shift");
    }
    if mask & COMMAND_MASK != 0 {
        out.push("cmd");
    }
    out
}

fn modifiers_mask(mods: &[String]) -> Result<usize, String> {
    let mut mask = 0usize;
    for m in mods {
        match m.to_ascii_lowercase().as_str() {
            "cmd" | "command" | "meta" | "super" | "secondary" => mask |= COMMAND_MASK,
            "shift" => mask |= SHIFT_MASK,
            "alt" | "option" => mask |= OPTION_MASK,
            "ctrl" | "control" => mask |= CONTROL_MASK,
            other => return Err(format!("app-menu-key: unknown modifier {other:?}.")),
        }
    }
    Ok(mask)
}

unsafe fn read_menu(menu: *mut AnyObject, depth: usize) -> Value {
    if menu.is_null() || depth > 4 {
        return json!([]);
    }
    // SAFETY: live NSMenu on the main thread; update runs validateMenuItem:.
    unsafe {
        let _: () = msg_send![menu, update];
        let count: isize = msg_send![menu, numberOfItems];
        let mut items = Vec::new();
        for idx in 0..count {
            let item: *mut AnyObject = msg_send![menu, itemAtIndex: idx];
            if item.is_null() {
                continue;
            }
            let sep: Bool = msg_send![item, isSeparatorItem];
            if sep.as_bool() {
                items.push(json!({ "separator": true }));
                continue;
            }
            let title = nsstring_to_rust(msg_send![item, title]);
            let enabled: Bool = msg_send![item, isEnabled];
            let key = nsstring_to_rust(msg_send![item, keyEquivalent]);
            let mask: usize = msg_send![item, keyEquivalentModifierMask];
            let submenu: *mut AnyObject = msg_send![item, submenu];
            let has_submenu = !submenu.is_null();
            let children = if has_submenu {
                read_menu(submenu, depth + 1)
            } else {
                Value::Null
            };
            items.push(json!({
                "title": title,
                "enabled": enabled.as_bool(),
                "keyEquivalent": key,
                "modifiers": modifiers_json(mask),
                "hasSubmenu": has_submenu,
                "items": children,
            }));
        }
        Value::Array(items)
    }
}

/// Serializes `[NSApp mainMenu]` and its submenus.
pub fn snapshot_main_menu() -> Result<Value, String> {
    // SAFETY: AppKit shared application on the main thread.
    unsafe {
        let app: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication];
        let main_menu: *mut AnyObject = msg_send![app, mainMenu];
        if main_menu.is_null() {
            return Err("app-menu: NSApp mainMenu is null.".into());
        }
        Ok(json!({ "menus": read_menu(main_menu, 0) }))
    }
}

/// Walks `[NSApp mainMenu]` along `path` and invokes `performActionForItemAtIndex:`.
/// For convenience, `"App"` as the first path segment matches top-level index 0.
pub fn activate_menu_item(path: &[String]) -> Result<Value, String> {
    if path.is_empty() {
        return Err("app-menu-activate needs a non-empty path.".into());
    }
    // SAFETY: AppKit shared application and NSMenu traversal on the main thread.
    unsafe {
        let app: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication];
        let mut current: *mut AnyObject = msg_send![app, mainMenu];
        if current.is_null() {
            return Err("app-menu-activate: NSApp mainMenu is null.".into());
        }
        for (step, segment) in path.iter().enumerate() {
            let _: () = msg_send![current, update];
            let count: isize = msg_send![current, numberOfItems];
            let mut found_idx: Option<isize> = None;
            let mut found_item: *mut AnyObject = ptr::null_mut();
            if step == 0 && segment == "App" && count > 0 {
                found_idx = Some(0);
                found_item = msg_send![current, itemAtIndex: 0isize];
            } else {
                for idx in 0..count {
                    let item: *mut AnyObject = msg_send![current, itemAtIndex: idx];
                    if item.is_null() {
                        continue;
                    }
                    let sep: Bool = msg_send![item, isSeparatorItem];
                    if sep.as_bool() {
                        continue;
                    }
                    let title = nsstring_to_rust(msg_send![item, title]);
                    if title == *segment {
                        found_idx = Some(idx);
                        found_item = item;
                        break;
                    }
                }
            }
            let (Some(idx), false) = (found_idx, found_item.is_null()) else {
                return Err(format!(
                    "app-menu-activate: no menu item named {segment:?} at step {step}."
                ));
            };
            if step + 1 == path.len() {
                let title = nsstring_to_rust(msg_send![found_item, title]);
                let enabled: Bool = msg_send![found_item, isEnabled];
                if !enabled.as_bool() {
                    return Err(format!("app-menu-activate: {title:?} is disabled."));
                }
                let _: () = msg_send![current, performActionForItemAtIndex: idx];
                return Ok(json!({ "activated": title, "path": path }));
            }
            let sub: *mut AnyObject = msg_send![found_item, submenu];
            if sub.is_null() {
                return Err(format!("app-menu-activate: {segment:?} has no submenu."));
            }
            current = sub;
        }
        Err("app-menu-activate: empty menu path.".into())
    }
}

/// Sends a synthetic key-equivalent event through `[[NSApp mainMenu] performKeyEquivalent:]`.
pub fn perform_menu_key(key: &str, modifiers: &[String]) -> Result<Value, String> {
    if key.is_empty() {
        return Err("app-menu-key needs a non-empty key.".into());
    }
    let mask = modifiers_mask(modifiers)?;
    let ns_chars = NSString::from_str(key);
    // SAFETY: AppKit shared application and synthetic NSEvent on the main thread.
    unsafe {
        let app: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication];
        let main_menu: *mut AnyObject = msg_send![app, mainMenu];
        if main_menu.is_null() {
            return Err("app-menu-key: NSApp mainMenu is null.".into());
        }
        let event: *mut AnyObject = msg_send![
            class!(NSEvent),
            keyEventWithType: NS_EVENT_TYPE_KEY_DOWN,
            location: NSPoint::new(0.0, 0.0),
            modifierFlags: mask,
            timestamp: 0.0f64,
            windowNumber: 0isize,
            context: ptr::null_mut::<AnyObject>(),
            characters: &*ns_chars,
            charactersIgnoringModifiers: &*ns_chars,
            isARepeat: Bool::NO,
            keyCode: 0u16
        ];
        if event.is_null() {
            return Err("app-menu-key: failed to build NSEvent.".into());
        }
        let handled: Bool = msg_send![main_menu, performKeyEquivalent: event];
        Ok(json!({ "handled": handled.as_bool(), "key": key, "modifiers": modifiers }))
    }
}
