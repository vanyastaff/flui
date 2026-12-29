//! The menus an application puts into the system's own menu bar (ADR-0557 §3,
//! §8, §9, §12).
//!
//! A window that has such a bar
//! ([`WindowCapabilities::menu_bar`](crate::WindowCapabilities::menu_bar)) is given a
//! [`MenuBarPicture`] by [`WindowCommand::MenuBar`](crate::WindowCommand::MenuBar).
//! It asks its [`WindowHandler`](crate::WindowHandler) whether an entry can be
//! chosen as its menu opens, and tells the choice as an id, which the
//! [`MenuTable`] that drew the picture turns back into the command.

use std::sync::Arc;

use flui_foundation::IdExhausted;

use super::{
    Menu, MenuCommand, MenuEntry, MenuEntryId, MenuError, MenuPicture, MenuTable, PictureEntry,
    PictureKind,
};

/// Which menu of the bar this is, as the system arranges them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[expect(
    clippy::exhaustive_enums,
    reason = "every host places every menu: a new one is a change each host makes"
)]
pub enum BarPlace {
    /// Documents.
    File,
    /// What changes the content.
    Edit,
    /// How the content is shown.
    View,
    /// One of the application's own, after View and in the order given.
    Own,
    /// The windows of the application.
    Window,
    /// How the application is used.
    Help,
}

/// The menus of a bar with the application's own commands in them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MenuBarMenus<C> {
    /// The settings and the quitting, where the application has them, then a
    /// submenu for each place.
    all: Menu<C>,
    has_settings: bool,
    has_quit: bool,
    places: Vec<BarPlace>,
}

impl<C> MenuBarMenus<C> {
    /// A bar of `menus`, each with its place, its title and its entries, and
    /// the commands that open the settings and quit, which a system keeps in a
    /// menu of its own.
    ///
    /// # Errors
    ///
    /// [`MenuError`] for a menu no system would show as it is written; the
    /// bar as a whole counts as one menu, and its titles as labels.
    pub fn try_new(
        settings: Option<MenuCommand<C>>,
        quit: Option<MenuCommand<C>>,
        menus: impl IntoIterator<Item = (BarPlace, Arc<str>, Vec<MenuEntry<C>>)>,
    ) -> Result<Self, MenuError> {
        let (has_settings, has_quit) = (settings.is_some(), quit.is_some());
        let mut places = Vec::new();
        let menus = menus.into_iter().map(|(place, title, entries)| {
            places.push(place);
            MenuEntry::submenu(title, entries)
        });
        let single = settings.into_iter().chain(quit).map(MenuEntry::from);
        let all = Menu::try_new(single.chain(menus))?;
        Ok(Self {
            all,
            has_settings,
            has_quit,
            places,
        })
    }
}

/// What the system draws of a [`MenuBarMenus`].
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct MenuBarPicture {
    /// The command that opens the settings.
    pub settings: Option<PictureEntry>,
    /// The command that quits.
    pub quit: Option<PictureEntry>,
    /// The menus, in the order they were given.
    pub menus: Arc<[BarMenuPicture]>,
}

/// One menu of a [`MenuBarPicture`].
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct BarMenuPicture {
    /// Where it stands.
    pub place: BarPlace,
    /// Its title. A menu the system has a title for shows that one.
    pub title: Arc<str>,
    /// Its entries.
    pub menu: MenuPicture,
}

/// What the user did in the system's menu bar while it showed a window's menus.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum MenuBarEvent {
    /// The user went to the bar, or pressed a key that the system looks for in it,
    /// and what is asked and chosen next is of the menus as they are now. May come
    /// several times before a choice, and with none after it.
    Opened,
    /// The user chose this entry of them.
    Chosen(MenuEntryId),
}

impl<C: Clone + Eq> MenuTable<C> {
    /// The picture of `bar`, whose commands this table answers for from now on,
    /// as [`draw`](Self::draw) does for one menu.
    ///
    /// # Errors
    ///
    /// [`IdExhausted`] once the process has used every id.
    pub fn draw_bar(&mut self, bar: &MenuBarMenus<C>) -> Result<MenuBarPicture, IdExhausted> {
        let drawn = self.draw(&bar.all)?;
        let mut entries = drawn.entries().iter();
        let mut single = |is_there: bool| {
            let entry = is_there.then(|| entries.next());
            entry.flatten().cloned()
        };
        let (settings, quit) = (single(bar.has_settings), single(bar.has_quit));
        let menus = entries.zip(&bar.places).filter_map(|(entry, &place)| {
            let PictureKind::Submenu { label, entries } = &entry.kind else {
                return None;
            };
            Some(BarMenuPicture {
                place,
                title: Arc::clone(label),
                menu: MenuPicture {
                    entries: Arc::clone(entries),
                },
            })
        });
        Ok(MenuBarPicture {
            settings,
            quit,
            menus: menus.collect(),
        })
    }
}
