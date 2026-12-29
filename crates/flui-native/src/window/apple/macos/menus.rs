//! The menus a window has in the application's menu bar (ADR-0557 §8 to §11).

use std::cell::{OnceCell, RefCell};
use std::rc::Rc;

use flui_platform::menu::{MenuBarEvent, MenuBarPicture, MenuEntryId};

use super::MacOSWindow;
use crate::owner::apple::macos::menu_bar::MenuBar;

/// What a window has in the bar.
#[derive(Debug, Default)]
pub(super) struct Menus {
    /// Bound as the window is shown; a window built without a platform has none.
    bar: OnceCell<Rc<MenuBar>>,
    shown: RefCell<Option<MenuBarPicture>>,
}

impl Menus {
    pub(super) fn bind(&self, bar: &Rc<MenuBar>) {
        let bound = self.bar.set(Rc::clone(bar));
        debug_assert!(bound.is_ok(), "BUG: a window is shown once");
    }
}

impl MacOSWindow {
    /// `WindowCommand::MenuBar`.
    pub(super) fn set_menus(&self, menus: Option<MenuBarPicture>) {
        self.menus.shown.replace(menus);
        if let Some(bar) = self.menus.bar.get() {
            bar.changed(self.id, self.menus.shown.borrow().as_ref());
        }
    }

    /// The window became the key one: the bar is its.
    pub(super) fn take_menu_bar(&self) {
        if let Some(bar) = self.menus.bar.get() {
            bar.became_key(self.id, self.menus.shown.borrow().as_ref());
        }
    }

    /// The window closed.
    pub(super) fn leave_menu_bar(&self) {
        if let Some(bar) = self.menus.bar.get() {
            bar.closed(self.id);
        }
    }

    /// The user did `event` in the bar with this window's menus in it.
    pub(crate) fn menu_bar_event(&self, event: MenuBarEvent) {
        self.delivery.dispatch_menu_bar(event);
    }

    /// Whether the menu bar is offered a key that the content of this window left or hears next.
    pub(crate) fn offers_the_handlers_key(&self) -> bool {
        self.view.offers_the_handlers_key()
    }

    /// Whether entry `id` of them can be chosen: none under a sheet of the window.
    pub(crate) fn is_menu_entry_enabled(&self, id: MenuEntryId) -> bool {
        self.ns_window.attachedSheet().is_none() && self.delivery.is_menu_entry_enabled(id)
    }
}
