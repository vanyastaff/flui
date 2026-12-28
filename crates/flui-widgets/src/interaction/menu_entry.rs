//! [`MenuEntry`]: what a menu is written from (ADR-0557 §1), and the items a
//! presenter shows for it.

use std::fmt;
use std::rc::Rc;

use flui_platform::TargetPlatform;

use super::actions::ActionChain;
use super::gesture_alternatives::{GestureCommand, MenuItem};

/// One entry of a menu, in the order the menu shows them: a command, or a
/// line between two groups of them.
///
/// ```
/// use flui_widgets::{GestureCommand, Intent, MenuEntry};
///
/// #[derive(Clone, Debug, Intent)]
/// struct Rename;
/// #[derive(Clone, Debug, Intent)]
/// struct Delete;
///
/// let entries: [MenuEntry; 3] = [
///     GestureCommand::new("Rename", Rename).into(),
///     MenuEntry::separator(),
///     GestureCommand::new("Delete", Delete).into(),
/// ];
/// assert_eq!(entries[2].command().map(GestureCommand::label), Some("Delete"));
/// ```
#[derive(Clone)]
pub struct MenuEntry(Entry);

#[derive(Clone)]
enum Entry {
    Command(GestureCommand),
    Separator,
}

impl MenuEntry {
    /// A line between the entries before it and those after it. One with no
    /// command on either side of it is not shown, and two in a row are one,
    /// so a menu put together from groups that may be empty needs no care.
    #[must_use]
    pub const fn separator() -> Self {
        Self(Entry::Separator)
    }

    /// The command, unless this is a separator.
    #[must_use]
    pub const fn command(&self) -> Option<&GestureCommand> {
        match &self.0 {
            Entry::Command(command) => Some(command),
            Entry::Separator => None,
        }
    }
}

impl From<GestureCommand> for MenuEntry {
    fn from(command: GestureCommand) -> Self {
        Self(Entry::Command(command))
    }
}

impl fmt::Debug for MenuEntry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.0 {
            Entry::Command(command) => f.debug_tuple("MenuEntry").field(command).finish(),
            Entry::Separator => f.write_str("MenuEntry::separator()"),
        }
    }
}

/// The items `entries` show, performing their commands through `chain`, with
/// the keys that perform them on `platform`. A separator is no item: the one
/// after it starts a group. A key belongs to the first command that has it.
pub(crate) fn menu_items<'a>(
    entries: impl IntoIterator<Item = &'a MenuEntry>,
    chain: Option<&ActionChain>,
    platform: TargetPlatform,
) -> Rc<[MenuItem]> {
    let mut items: Vec<MenuItem> = Vec::new();
    let mut separated = false;
    for entry in entries {
        match &entry.0 {
            Entry::Separator => separated = !items.is_empty(),
            Entry::Command(command) => {
                let keys = command.keys(platform).filter(|key| {
                    let mut taken = items.iter().flat_map(MenuItem::keys);
                    !taken.any(|earlier| earlier.overlaps(key))
                });
                let keys = keys.collect();
                items.push(
                    MenuItem::new(command.clone(), chain.cloned())
                        .bound_to(keys)
                        .group_start(std::mem::take(&mut separated)),
                );
            }
        }
    }
    items.into()
}
