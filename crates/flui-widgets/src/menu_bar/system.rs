//! The menus of a [`MenuBar`](super::MenuBar) in the system's own menu bar
//! (ADR-0557 §3, §8, §9, §12).
//!
//! The system draws a picture of the menus and asks about an entry as its menu
//! opens. What an entry does stays here: the choice comes back as an id, and is
//! performed where the user works, as an entry of the strip is.

use std::cell::RefCell;
use std::rc::{Rc, Weak};
use std::sync::Arc;

use flui_interaction::focus::FocusNode;
use flui_platform::menu::{
    MenuBarEvent, MenuBarMenus, MenuBarPicture, MenuChoice, MenuCommand, MenuEntryId, MenuError,
    MenuTable,
};
use flui_view::prelude::*;
use flui_view::{WindowMenuBar, WriterSource};

use super::strip::{Bar, BoundKeys, Place};
use super::{BarMenu, Stands};
use crate::interaction::page_actions::ShownMarks;
use crate::interaction::{GestureCommand, MenuEntry, MenuItem};

/// A command of the bar as the table of ids tells one from another.
#[derive(Clone, Debug)]
struct MenuCommandKey(GestureCommand);

impl PartialEq for MenuCommandKey {
    fn eq(&self, other: &Self) -> bool {
        self.0.same_command(&other.0)
    }
}

impl Eq for MenuCommandKey {}

/// The bar's place in the system.
pub(super) struct SystemBar {
    /// Until the bar is unmounted.
    window: RefCell<Option<WindowMenuBar>>,
    table: RefCell<MenuTable<MenuCommandKey>>,
    /// The picture the window was given last.
    given: RefCell<Option<MenuBarPicture>>,
    /// Where the user worked as they went to the bar.
    user: RefCell<Option<UserPlace>>,
    writer: WriterSource,
}

#[derive(Clone)]
struct UserPlace {
    node: Option<Weak<FocusNode>>,
    pages: ShownMarks,
}

impl SystemBar {
    /// The system's bar for the window of `ctx`, with `bar` to hear of it.
    /// None where the menus belong in the window.
    pub(super) fn claim(ctx: &dyn LifecycleContext, bar: &Weak<Bar>) -> Option<Self> {
        let (heard, asked) = (Weak::clone(bar), Weak::clone(bar));
        let window = ctx.window()?.claim_menu_bar(
            move |event| {
                if let Some(bar) = heard.upgrade() {
                    bar.system_event(event);
                }
            },
            move |id| {
                let bar = asked.upgrade();
                let item = bar.and_then(|bar| bar.system_item(id));
                item.is_some_and(|item| item.is_enabled())
            },
        );
        Some(Self {
            window: RefCell::new(Some(window.ok()?)),
            table: RefCell::new(MenuTable::new()),
            given: RefCell::new(None),
            user: RefCell::new(None),
            writer: ctx.writer_source(),
        })
    }

    /// Take the menus out of the bar.
    pub(super) fn leave(&self) {
        drop(self.window.take());
        drop(self.user.take());
    }

    /// Give the system `menus`, whose commands are bound to `keys`, unless it
    /// shows them already.
    pub(super) fn publish(&self, menus: &[BarMenu], keys: &BoundKeys) {
        let menus = match system_menus(menus, keys) {
            Ok(menus) => menus,
            Err(error) => {
                tracing::error!(%error, "the system's menu bar keeps the menus it had");
                return;
            }
        };
        let drawn = self.table.borrow_mut().draw_bar(&menus);
        let picture = match drawn {
            Ok(picture) => picture,
            Err(error) => {
                tracing::error!(%error, "the system's menu bar keeps the menus it had");
                return;
            }
        };
        let shown = {
            let window = self.window.borrow();
            let Some(window) = window.as_ref() else {
                return;
            };
            window.show(picture.clone())
        };
        match shown {
            Ok(()) => drop(self.given.replace(Some(picture))),
            Err(error) => tracing::debug!(%error, "the window took no menus for the system's bar"),
        }
    }
}

impl Bar {
    fn system_event(self: &Rc<Self>, event: MenuBarEvent) {
        let Some(system) = &self.system else {
            return;
        };
        match event {
            MenuBarEvent::Opened => {
                let node = self.primary_focus();
                let user = UserPlace {
                    node: node.as_ref().map(Rc::downgrade),
                    pages: self.shown_marks(),
                };
                drop(system.user.replace(Some(user)));
                let given = system.given.borrow().clone();
                if let Some(given) = given {
                    system.table.borrow_mut().opened_bar(&given);
                }
            }
            MenuBarEvent::Chosen(id) => {
                let item = self.system_item(id);
                drop(system.user.take());
                system.table.borrow_mut().closed();
                let Some(item) = item else {
                    tracing::debug!(?id, "what was chosen in the menu bar is gone");
                    return;
                };
                let _ = system.writer.write(|ctx| item.perform(ctx));
            }
            _ => {}
        }
    }

    /// The entry the system knows as `id`, acting where the user worked as they
    /// went to the bar. None for one long gone, and where that place is.
    fn system_item(&self, id: MenuEntryId) -> Option<MenuItem> {
        let system = self.system.as_ref()?;
        let choice = system.table.borrow().choice(id);
        let MenuChoice::Command(MenuCommandKey(command)) = choice else {
            return None;
        };
        let user = system.user.borrow().clone();
        let place = match user {
            Some(user) => {
                let node = match user.node {
                    // Another place would be a guess: the entry was shown for that one.
                    Some(node) => Some(node.upgrade().filter(|node| node.is_attached())?),
                    None => None,
                };
                Place::new(node, user.pages)
            }
            None => Place::new(self.primary_focus(), self.shown_marks()),
        };
        Some(place.of(MenuItem::new(command, self.own_chain())))
    }
}

/// `menus` as the system takes them, each command with the first of its keys.
fn system_menus(
    menus: &[BarMenu],
    keys: &BoundKeys,
) -> Result<MenuBarMenus<MenuCommandKey>, MenuError> {
    let (mut settings, mut quit) = (None, None);
    let mut placed = Vec::new();
    for (menu, keys) in menus.iter().zip(keys.iter()) {
        let mut keys = keys.iter();
        let mut draw = |command: &GestureCommand| {
            let key = keys.next().and_then(|keys| keys.first());
            let mut drawn = MenuCommand::new(command.label(), MenuCommandKey(command.clone()));
            if let Some(key) = key {
                drawn = drawn.key(key.menu_key());
            }
            match command.mark() {
                Some(is_set) => drawn.checked(is_set),
                None => drawn,
            }
        };
        let single = |draw: &mut dyn FnMut(&GestureCommand) -> MenuCommand<MenuCommandKey>| {
            menu.commands().next().map(draw)
        };
        match menu.stands {
            Stands::Settings => settings = single(&mut draw),
            Stands::Quit => quit = single(&mut draw),
            Stands::At(place) => {
                let entries = MenuEntry::for_system(&menu.entries, &mut draw);
                placed.push((place, Arc::from(&*menu.title), entries));
            }
        }
    }
    MenuBarMenus::try_new(settings, quit, placed)
}
