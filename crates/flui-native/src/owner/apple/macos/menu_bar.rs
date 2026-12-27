//! The application's menu bar: the standard menus of [`standard_menus`] as `NSMenu`s,
//! while the loop runs (ADR-0535 §1).
//!
//! [`standard_menus`]: crate::owner::apple::standard_menus

use std::ffi::CString;

use objc2::rc::Retained;
use objc2::runtime::Sel;
use objc2::{MainThreadMarker, MainThreadOnly, Message};
use objc2_app_kit::{
    NSApplication, NSEventModifierFlags, NSMenu, NSMenuItem, NSRunningApplication,
};
use objc2_foundation::{NSBundle, NSString};

use crate::owner::apple::standard_menus::{Beside, Column, Named, Row, columns};

/// The bar this process installed; dropping it takes the bar away.
#[derive(Debug)]
pub(super) struct MenuBar {
    app: Retained<NSApplication>,
    bar: Retained<NSMenu>,
}

impl MenuBar {
    /// Install the standard menus, in the language macOS chose for the application;
    /// `None` in a process that has a main menu, which it keeps.
    pub(super) fn install(app: &NSApplication, main: MainThreadMarker) -> Option<Self> {
        if app.mainMenu().is_some() {
            return None;
        }
        let language = NSBundle::mainBundle()
            .preferredLocalizations()
            .firstObject()
            .map_or_default(|tag| tag.to_string());
        let name = NSRunningApplication::currentApplication()
            .localizedName()
            .map_or_default(|name| name.to_string());
        let bar = NSMenu::new(main);
        for column in columns(&language) {
            bar.addItem(&menu(app, &column, &name, main));
        }
        app.setMainMenu(Some(&bar));
        Some(Self {
            app: app.retain(),
            bar,
        })
    }
}

impl Drop for MenuBar {
    fn drop(&mut self) {
        let is_ours = self
            .app
            .mainMenu()
            .is_some_and(|now| Retained::as_ptr(&now) == Retained::as_ptr(&self.bar));
        if is_ours {
            self.app.setMainMenu(None);
            self.app.setServicesMenu(None);
            self.app.setWindowsMenu(None);
            self.app.setHelpMenu(None);
        }
    }
}

/// `column` as an item of the bar with its menu under it, told to AppKit where it
/// fills the menu.
fn menu(
    app: &NSApplication,
    column: &Column,
    name: &str,
    main: MainThreadMarker,
) -> Retained<NSMenuItem> {
    let title = NSString::from_str(column.title);
    let menu = NSMenu::initWithTitle(NSMenu::alloc(main), &title);
    for row in &column.rows {
        menu.addItem(&item(app, *row, name, main));
    }
    match column.named {
        Some(Named::Windows) => app.setWindowsMenu(Some(&menu)),
        Some(Named::Help) => app.setHelpMenu(Some(&menu)),
        None => {}
    }
    under(&title, &menu, main)
}

/// An item titled `title` that opens `menu`.
fn under(title: &NSString, menu: &NSMenu, main: MainThreadMarker) -> Retained<NSMenuItem> {
    let item = NSMenuItem::new(main);
    item.setTitle(title);
    item.setSubmenu(Some(menu));
    item
}

fn item(app: &NSApplication, row: Row, name: &str, main: MainThreadMarker) -> Retained<NSMenuItem> {
    match row {
        Row::Separator => NSMenuItem::separatorItem(main),
        Row::Services(title) => {
            let title = NSString::from_str(title);
            let services = NSMenu::initWithTitle(NSMenu::alloc(main), &title);
            app.setServicesMenu(Some(&services));
            under(&title, &services, main)
        }
        Row::Entry {
            title,
            selector,
            key,
        } => {
            let item = NSMenuItem::new(main);
            item.setTitle(&NSString::from_str(&title.replace("{}", name)));
            set_action(&item, selector);
            if let Some((letter, beside)) = key {
                item.setKeyEquivalent(&NSString::from_str(letter));
                item.setKeyEquivalentModifierMask(
                    NSEventModifierFlags::Command
                        | match beside {
                            Beside::Nothing => NSEventModifierFlags::empty(),
                            Beside::Shift => NSEventModifierFlags::Shift,
                            Beside::Option => NSEventModifierFlags::Option,
                            Beside::Control => NSEventModifierFlags::Control,
                        },
                );
            }
            item
        }
    }
}

/// `item` sends `selector` along the responder chain, whose first object that has it
/// acts for it and says whether the item is enabled.
fn set_action(item: &NSMenuItem, selector: &str) {
    let name = CString::new(selector).expect("BUG: a selector of the table has no zero");
    // SAFETY: each selector of the table is an action, which takes the sender alone.
    unsafe { item.setAction(Some(Sel::register(&name))) };
}
