//! A native menu as a value (ADR-0534).
//!
//! [`Menu`] is what an application writes: commands of its own type, separators
//! and submenus. The system gets a [`MenuPicture`] of it, labels and ids alone,
//! and answers with an id, which [`MenuTable`] turns back into the command.

mod bar;
mod table;

use std::num::NonZeroU32;
use std::sync::Arc;

use crate::input::keyboard::{Key, Modifiers};

pub use bar::{BarMenuPicture, BarPlace, MenuBarEvent, MenuBarMenus, MenuBarPicture};
pub use table::{MenuChoice, MenuTable};

/// A native menu: a value, compared, cloned and tested as data.
///
/// ```
/// use flui_platform::menu::{Menu, MenuCommand, MenuEntry};
///
/// #[derive(Clone, PartialEq, Eq)]
/// enum Command {
///     Open,
///     Pause,
///     Resume,
///     Quit,
/// }
///
/// let paused = false;
/// let menu = Menu::try_new([
///     MenuCommand::new("Open", Command::Open).default_command().into(),
///     if paused {
///         MenuCommand::new("Resume", Command::Resume).into()
///     } else {
///         MenuCommand::new("Pause", Command::Pause).into()
///     },
///     MenuEntry::Separator,
///     MenuCommand::new("Quit", Command::Quit).into(),
/// ])?;
/// # Ok::<(), flui_platform::menu::MenuError>(())
/// ```
///
/// A choice is told by the command, not by the label, and may come from a menu
/// opened before the last change. So a command says what it does: with `Pause`
/// and `Resume` a menu that still reads "Pause" pauses, where one command
/// `Toggle` with two labels would do the opposite of what the user read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Menu<C> {
    entries: Vec<MenuEntry<C>>,
}

impl<C> Menu<C> {
    /// The most entries a menu has, those of its submenus and its separators
    /// included.
    pub const MAX_ENTRIES: usize = 512;

    /// How many menus an entry may lie in: 1 for one of the menu itself.
    pub const MAX_DEPTH: usize = 5;

    /// The most bytes of one label.
    pub const MAX_LABEL: usize = 256;

    /// A menu of `entries`, from the top.
    ///
    /// # Errors
    ///
    /// [`MenuError`] for a menu no system would show as it is written.
    pub fn try_new(entries: impl IntoIterator<Item = MenuEntry<C>>) -> Result<Self, MenuError> {
        let mut told = MenuCheck::default();
        let mut kept = Vec::new();
        // One at a time, so an endless iterator is refused rather than collected.
        for entry in entries {
            told.check(&entry, 1)?;
            kept.push(entry);
        }
        Ok(Self { entries: kept })
    }

    /// The entries, from the top.
    #[must_use]
    pub fn entries(&self) -> &[MenuEntry<C>] {
        &self.entries
    }
}

/// What the check of a menu has met so far.
#[derive(Default)]
struct MenuCheck {
    entries: usize,
    has_default: bool,
}

impl MenuCheck {
    fn check<C>(&mut self, entry: &MenuEntry<C>, depth: usize) -> Result<(), MenuError> {
        self.entries += 1;
        if self.entries > Menu::<C>::MAX_ENTRIES {
            return Err(MenuError::TooManyEntries);
        }
        if depth > Menu::<C>::MAX_DEPTH {
            return Err(MenuError::TooDeep);
        }
        match entry {
            MenuEntry::Separator => Ok(()),
            MenuEntry::Command(command) => {
                if command.is_default && std::mem::replace(&mut self.has_default, true) {
                    return Err(MenuError::TwoDefaults(command.label.to_string()));
                }
                Self::check_label::<C>(&command.label)
            }
            MenuEntry::Submenu { label, entries } => {
                Self::check_label::<C>(label)?;
                entries
                    .iter()
                    .try_for_each(|entry| self.check(entry, depth + 1))
            }
        }
    }

    fn check_label<C>(label: &str) -> Result<(), MenuError> {
        if label.trim().is_empty() {
            Err(MenuError::EmptyLabel)
        } else if label.len() > Menu::<C>::MAX_LABEL {
            Err(MenuError::LongLabel)
        } else if label.contains(char::is_control) {
            Err(MenuError::ControlInLabel(label.to_owned()))
        } else {
            Ok(())
        }
    }
}

/// Why a menu is refused.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum MenuError {
    /// An entry nobody could read, or a screen reader say.
    #[error("a menu entry has an empty label")]
    EmptyLabel,
    /// A label longer than [`Menu::MAX_LABEL`].
    #[error("a menu label is longer than {} bytes", Menu::<()>::MAX_LABEL)]
    LongLabel,
    /// A label with a control character, a tab or a line break among them:
    /// Windows sets what follows a tab in a column of its own.
    #[error("the menu label {0:?} has a control character")]
    ControlInLabel(String),
    /// More than [`Menu::MAX_ENTRIES`] entries.
    #[error("a menu has more than {} entries", Menu::<()>::MAX_ENTRIES)]
    TooManyEntries,
    /// Submenus deeper than [`Menu::MAX_DEPTH`].
    #[error("a menu is deeper than {}", Menu::<()>::MAX_DEPTH)]
    TooDeep,
    /// A second [default command](MenuCommand::default_command), by its label.
    #[error("{0:?} is a second default command of its menu")]
    TwoDefaults(String),
}

/// One entry of a [`Menu`].
#[derive(Clone, Debug, PartialEq, Eq)]
#[expect(
    clippy::exhaustive_enums,
    reason = "every host draws every kind of entry: a new one is a change each host makes"
)]
pub enum MenuEntry<C> {
    /// A command the user can choose.
    Command(MenuCommand<C>),
    /// A line between groups of entries.
    Separator,
    /// A menu that opens beside this one.
    Submenu {
        /// What it says.
        label: Arc<str>,
        /// Its entries, from the top.
        entries: Vec<MenuEntry<C>>,
    },
}

impl<C> MenuEntry<C> {
    /// A submenu called `label`.
    pub fn submenu(
        label: impl Into<Arc<str>>,
        entries: impl IntoIterator<Item = MenuEntry<C>>,
    ) -> Self {
        Self::Submenu {
            label: label.into(),
            entries: entries.into_iter().collect(),
        }
    }
}

impl<C> From<MenuCommand<C>> for MenuEntry<C> {
    fn from(command: MenuCommand<C>) -> Self {
        Self::Command(command)
    }
}

/// A command of a [`Menu`]: what it says, and the application's own value it
/// stands for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MenuCommand<C> {
    label: Arc<str>,
    command: C,
    is_enabled: bool,
    mark: Option<MenuMark>,
    is_default: bool,
    key: Option<MenuKey>,
}

/// The key a menu shows beside a command. The application listens for it. The system
/// writes it, and acts on it itself only where the application could not hear it, as
/// with a panel of the system in front (ADR-0557 §7).
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct MenuKey {
    /// The key.
    pub key: Key,
    /// What is held with it.
    pub modifiers: Modifiers,
}

impl MenuKey {
    /// `key` with `modifiers` held.
    #[must_use]
    pub const fn new(key: Key, modifiers: Modifiers) -> Self {
        Self { key, modifiers }
    }
}

impl<C> MenuCommand<C> {
    /// An enabled command that reads `label`: plain text, in which `&` and `_`
    /// are themselves.
    pub fn new(label: impl Into<Arc<str>>, command: C) -> Self {
        Self {
            label: label.into(),
            command,
            is_enabled: true,
            mark: None,
            is_default: false,
            key: None,
        }
    }

    /// Show `key` beside it, where the system's menu has a place for one.
    #[must_use]
    pub fn key(mut self, key: MenuKey) -> Self {
        self.key = Some(key);
        self
    }

    /// Whether it can be chosen; one that can not is drawn dimmed.
    #[must_use]
    pub fn enabled(mut self, is_enabled: bool) -> Self {
        self.is_enabled = is_enabled;
        self
    }

    /// Give it a check mark, set or not.
    #[must_use]
    pub fn checked(mut self, is_set: bool) -> Self {
        self.mark = Some(MenuMark::Check(is_set));
        self
    }

    /// Make it one of a choice, picked or not. The commands with this mark
    /// beside each other are the choice.
    #[must_use]
    pub fn radio(mut self, is_picked: bool) -> Self {
        self.mark = Some(MenuMark::Radio(is_picked));
        self
    }

    /// Make it what a press on the thing the menu belongs to performs, where
    /// the system tells of a press. A menu has at most one.
    #[must_use]
    pub fn default_command(mut self) -> Self {
        self.is_default = true;
        self
    }

    /// What it says.
    #[must_use]
    pub fn label(&self) -> &str {
        &self.label
    }

    /// What it stands for.
    #[must_use]
    pub fn command(&self) -> &C {
        &self.command
    }
}

/// The mark beside a command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[expect(
    clippy::exhaustive_enums,
    reason = "every host draws every mark: a new one is a change each host makes"
)]
pub enum MenuMark {
    /// A check mark, set or not.
    Check(bool),
    /// A radio dot, picked or not.
    Radio(bool),
}

/// The id a system knows an entry of a [`MenuPicture`] by.
///
/// Issued once in a process and never again, so a choice that arrives late for a
/// menu taken away names nothing of another. It fits an `i32` and is never 0,
/// which `com.canonical.dbusmenu` keeps for the menu itself and
/// `TrackPopupMenuEx` for no choice.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct MenuEntryId(NonZeroU32);

impl MenuEntryId {
    /// The number a system is given.
    #[must_use]
    pub const fn get(self) -> NonZeroU32 {
        self.0
    }

    /// The id a system answered with: a claim, which [`MenuTable::choice`]
    /// decides. `None` for a number no id has.
    #[must_use]
    pub fn from_system(raw: i64) -> Option<Self> {
        let raw = i32::try_from(raw).ok()?;
        u32::try_from(raw).ok().and_then(NonZeroU32::new).map(Self)
    }
}

/// What a system draws of a [`Menu`]. Cheap to clone, and free of the
/// application's own type, so it crosses to the thread or the process that shows
/// it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MenuPicture {
    entries: Arc<[PictureEntry]>,
}

impl MenuPicture {
    /// The entries, from the top.
    #[must_use]
    pub fn entries(&self) -> &[PictureEntry] {
        &self.entries
    }

    /// The [default command](MenuCommand::default_command), if it can be chosen.
    #[must_use]
    pub fn default_command(&self) -> Option<MenuEntryId> {
        fn find(entries: &[PictureEntry]) -> Option<MenuEntryId> {
            entries.iter().find_map(|entry| match &entry.kind {
                PictureKind::Command {
                    is_enabled: true,
                    is_default: true,
                    ..
                } => Some(entry.id),
                PictureKind::Submenu { entries, .. } => find(entries),
                PictureKind::Command { .. } | PictureKind::Separator => None,
            })
        }
        find(&self.entries)
    }
}

/// One entry of a [`MenuPicture`].
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct PictureEntry {
    /// What the system calls it.
    pub id: MenuEntryId,
    /// What it draws.
    pub kind: PictureKind,
}

/// What a [`PictureEntry`] draws.
#[derive(Clone, Debug, PartialEq, Eq)]
#[expect(
    clippy::exhaustive_enums,
    reason = "every host draws every kind of entry: a new one is a change each host makes"
)]
pub enum PictureKind {
    /// A command.
    Command {
        /// What it says: plain text, which a host escapes for its system.
        label: Arc<str>,
        /// Whether it can be chosen.
        is_enabled: bool,
        /// The mark beside it.
        mark: Option<MenuMark>,
        /// Whether a press on what the menu belongs to performs it.
        is_default: bool,
        /// The key written beside it.
        key: Option<MenuKey>,
    },
    /// A line between groups.
    Separator,
    /// A menu that opens beside this one.
    Submenu {
        /// What it says.
        label: Arc<str>,
        /// Its entries, from the top.
        entries: Arc<[PictureEntry]>,
    },
}
