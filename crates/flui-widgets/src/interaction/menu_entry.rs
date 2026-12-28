//! [`MenuEntry`]: what a menu is written from (ADR-0557 §1), and the items a
//! presenter shows for it.

use std::cell::RefCell;
use std::fmt;
use std::rc::Rc;

use flui_platform::TargetPlatform;

use super::actions::ActionChain;
use super::gesture_alternatives::{GestureCommand, MenuItem};
use super::shortcuts::SingleActivator;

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

pub(crate) fn menu_items<'a>(
    entries: impl IntoIterator<Item = &'a MenuEntry>,
    chain: Option<&ActionChain>,
    keys: impl Fn(&GestureCommand) -> Vec<SingleActivator>,
) -> Rc<[MenuItem]> {
    let mut items: Vec<MenuItem> = Vec::new();
    let mut separated = false;
    for entry in entries {
        match &entry.0 {
            Entry::Separator => separated = !items.is_empty(),
            Entry::Command(command) => {
                let keys = keys(command).into_iter().filter(|key| {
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

/// The place of the next of `labels` after `at` that begins with `typed`,
/// without case, going round to the first; `at` itself where it is the only
/// one.
pub(crate) fn begins_with<'a>(
    labels: impl Iterator<Item = &'a str>,
    at: Option<usize>,
    typed: &str,
) -> Option<usize> {
    let typed = typed.to_lowercase();
    if typed.trim().is_empty() {
        return None;
    }
    let mut first = None;
    for (place, label) in labels.enumerate() {
        if !label.to_lowercase().starts_with(&typed) {
            continue;
        }
        if at.is_none_or(|at| place > at) {
            return Some(place);
        }
        first = first.or(Some(place));
    }
    first
}

/// The keys of a menu's commands that perform nothing: the platform has the
/// key, or an earlier command does. Each is reported once, not at every build.
#[derive(Default)]
pub(crate) struct UnboundKeys(RefCell<Vec<SingleActivator>>);

impl UnboundKeys {
    /// Report the keys on `platform` that are new since the last call, given
    /// each command with the keys bound to it.
    pub(crate) fn report<'a>(
        &self,
        commands: impl Iterator<Item = (&'a GestureCommand, Vec<SingleActivator>)>,
        platform: TargetPlatform,
    ) {
        let already = self.0.take();
        let mut unbound = Vec::new();
        for (command, bound) in commands {
            for key in command.resolved_keys(platform) {
                if bound.contains(&key) {
                    continue;
                }
                if !already.contains(&key) {
                    tracing::warn!(
                        target: "flui.a11y",
                        command = command.label(),
                        ?key,
                        "a menu command's key does not perform it: the platform reserves it, or an earlier command has it"
                    );
                }
                unbound.push(key);
            }
        }
        self.0.replace(unbound);
    }
}
