//! The application's part of its Dock menu (ADR-0563 §3).
//!
//! The Dock asks for the menu each time the user opens it and puts it beside its own
//! entries. Each menu is made anew and each entry holds its link, so a choice opens
//! what the user read, though the application changed its entries meanwhile.

use flui_platform::capability::DockEntry;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Sel};
use objc2::{MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{NSMenu, NSMenuItem};
use objc2_foundation::NSString;

/// The menu of `entries`, each sending `action` to `target`; `None` for none.
///
/// # Safety
///
/// `target` answers `action`, a method that takes the menu item. The items hold the
/// target weakly.
pub(super) unsafe fn menu(
    entries: &[DockEntry],
    target: &AnyObject,
    action: Sel,
    main: MainThreadMarker,
) -> Option<Retained<NSMenu>> {
    if entries.is_empty() {
        return None;
    }
    let menu = NSMenu::new(main);
    for entry in entries {
        // SAFETY: the caller's contract on `action`, sent to `target` alone.
        let item = unsafe {
            NSMenuItem::initWithTitle_action_keyEquivalent(
                NSMenuItem::alloc(main),
                &NSString::from_str(&entry.title),
                Some(action),
                &NSString::new(),
            )
        };
        // SAFETY: the target is an object that answers `action`; the represented
        // object is a string, which `link` reads back.
        unsafe {
            item.setTarget(Some(target));
            item.setRepresentedObject(Some(&NSString::from_str(&entry.link)));
        }
        menu.addItem(&item);
    }
    Some(menu)
}

/// The link the chosen `item` opens.
pub(super) fn link(item: &NSMenuItem) -> Option<String> {
    let link = item.representedObject()?.downcast::<NSString>().ok()?;
    Some(link.to_string())
}
