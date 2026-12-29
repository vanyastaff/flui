//! [`MenuEntry`]: what a menu is written from (ADR-0557 §1), and the items a
//! presenter shows for it.

use std::cell::RefCell;
use std::fmt;
use std::rc::Rc;

use flui_platform::{TargetPlatform, menu};

use super::actions::ActionChain;
use super::gesture_alternatives::{GestureCommand, MenuItem};
use super::shortcuts::SingleActivator;

/// One entry of a menu, in the order the menu shows them: a command, a menu of
/// its own, or a line between two groups of them.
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
    Submenu(Rc<str>, Rc<[MenuEntry]>),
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

    /// A menu of `entries` that opens beside its `label`: as the pointer rests
    /// on it, on a press, or by the arrow of the reading direction. One with no
    /// command is not shown. The keys of its commands perform them as those of
    /// the menu around it do, with neither menu open. Assistive technology
    /// that lists the commands of a context menu names one with its submenu:
    /// "Export, CSV".
    ///
    /// ```
    /// use flui_widgets::{GestureCommand, Intent, MenuEntry};
    ///
    /// #[derive(Clone, Debug, Intent)]
    /// enum Export { Csv, Pdf }
    ///
    /// let export = MenuEntry::submenu("Export", [
    ///     GestureCommand::new("CSV", Export::Csv).into(),
    ///     GestureCommand::new("PDF", Export::Pdf).into(),
    /// ]);
    /// assert!(export.command().is_none());
    /// ```
    #[must_use]
    pub fn submenu(
        label: impl Into<Rc<str>>,
        entries: impl IntoIterator<Item = MenuEntry>,
    ) -> Self {
        Self(Entry::Submenu(label.into(), entries.into_iter().collect()))
    }

    /// The command, unless this is a separator or a submenu.
    #[must_use]
    pub const fn command(&self) -> Option<&GestureCommand> {
        match &self.0 {
            Entry::Command(command) => Some(command),
            Entry::Submenu(..) | Entry::Separator => None,
        }
    }

    /// The commands of `entries` and of the submenus among them, in the order
    /// of [`Menu::items`].
    pub(crate) fn commands(entries: &[Self]) -> Vec<&GestureCommand> {
        let mut commands = Vec::new();
        for entry in entries {
            match &entry.0 {
                Entry::Command(command) => commands.push(command),
                Entry::Submenu(_, entries) => commands.extend(Self::commands(entries)),
                Entry::Separator => {}
            }
        }
        commands
    }

    /// `entries` for a menu the system draws, each command as `draw` makes it
    /// of those of [`commands`](Self::commands), one after another.
    pub(crate) fn for_system<C>(
        entries: &[Self],
        draw: &mut dyn FnMut(&GestureCommand) -> menu::MenuCommand<C>,
    ) -> Vec<menu::MenuEntry<C>> {
        let mut drawn = Vec::with_capacity(entries.len());
        let mut starts_group = false;
        for entry in entries {
            let next = match &entry.0 {
                Entry::Separator => {
                    starts_group = !drawn.is_empty();
                    continue;
                }
                Entry::Command(command) => draw(command).into(),
                Entry::Submenu(label, entries) => {
                    let entries = Self::for_system(entries, draw);
                    if entries.is_empty() {
                        continue;
                    }
                    menu::MenuEntry::submenu(&**label, entries)
                }
            };
            if std::mem::take(&mut starts_group) {
                drawn.push(menu::MenuEntry::Separator);
            }
            drawn.push(next);
        }
        drawn
    }
}

/// The commands of [`MenuEntry::commands`] with the name each has outside its
/// menu, where nothing says which submenu it is in: "Export, CSV". `None` for
/// an entry with no label.
pub(crate) fn full_names(entries: &[MenuEntry]) -> Option<Vec<String>> {
    fn add(entries: &[MenuEntry], of: &str, names: &mut Vec<String>) -> Option<()> {
        for entry in entries {
            let named = |label: &str| (!label.is_empty()).then(|| format!("{of}{label}"));
            match &entry.0 {
                Entry::Command(command) => names.push(named(command.label())?),
                Entry::Submenu(label, entries) => {
                    add(entries, &format!("{}, ", named(label)?), names)?;
                }
                Entry::Separator => {}
            }
        }
        Some(())
    }
    let mut names = Vec::new();
    add(entries, "", &mut names)?;
    Some(names)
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
            Entry::Submenu(label, entries) => f
                .debug_struct("MenuEntry::submenu")
                .field("label", label)
                .field("entries", entries)
                .finish(),
            Entry::Separator => f.write_str("MenuEntry::separator()"),
        }
    }
}

/// What a presenter shows for the entries of a menu.
#[derive(Clone)]
pub(crate) struct Menu {
    /// Every command, those of submenus among them where the submenu stands.
    pub(crate) items: Rc<[MenuItem]>,
    /// The lines of the menu itself.
    pub(crate) lines: Rc<[MenuLine]>,
}

/// One line of a menu, which an item or a submenu stands in.
#[derive(Clone)]
pub(crate) struct MenuLine {
    /// Whether a separator stands before it.
    pub(crate) starts_group: bool,
    pub(crate) shows: LineShows,
}

#[derive(Clone)]
pub(crate) enum LineShows {
    /// The item at this place of [`Menu::items`].
    Item(usize),
    Submenu(Rc<str>, Rc<[MenuLine]>),
}

impl Menu {
    /// A menu with no submenus.
    pub(crate) fn flat(items: Rc<[MenuItem]>) -> Self {
        let lines = items.iter().enumerate().map(|(at, item)| MenuLine {
            starts_group: item.starts_group(),
            shows: LineShows::Item(at),
        });
        Self {
            lines: lines.collect(),
            items,
        }
    }
}

/// The menu of `entries`, whose items perform their commands through `chain`
/// and by those of `keys` no earlier item has.
pub(crate) fn menu_items<'a>(
    entries: impl IntoIterator<Item = &'a MenuEntry>,
    chain: Option<&ActionChain>,
    keys: impl Fn(&GestureCommand) -> Vec<SingleActivator>,
) -> Menu {
    let mut items = Vec::new();
    let lines = menu_lines(entries, chain, &keys, false, &mut items);
    Menu {
        items: items.into(),
        lines,
    }
}

/// The lines of one menu, whose items go after those `items` has. `separated`
/// says that a separator stands before the menu's own line, which its first
/// item tells a presenter without submenus.
fn menu_lines<'a>(
    entries: impl IntoIterator<Item = &'a MenuEntry>,
    chain: Option<&ActionChain>,
    keys: &dyn Fn(&GestureCommand) -> Vec<SingleActivator>,
    separated: bool,
    items: &mut Vec<MenuItem>,
) -> Rc<[MenuLine]> {
    let mut lines: Vec<MenuLine> = Vec::new();
    let mut starts_group = false;
    for entry in entries {
        let tells_group = starts_group || (separated && lines.is_empty());
        let shows = match &entry.0 {
            Entry::Separator => {
                starts_group = !lines.is_empty();
                continue;
            }
            Entry::Command(command) => {
                let keys = keys(command).into_iter().filter(|key| {
                    let mut taken = items.iter().flat_map(MenuItem::keys);
                    !taken.any(|earlier| earlier.overlaps(key))
                });
                let keys = keys.collect();
                items.push(
                    MenuItem::new(command.clone(), chain.cloned())
                        .bound_to(keys)
                        .group_start(tells_group),
                );
                LineShows::Item(items.len() - 1)
            }
            Entry::Submenu(label, entries) => {
                let lines = menu_lines(entries.iter(), chain, keys, tells_group, items);
                if lines.is_empty() {
                    continue;
                }
                LineShows::Submenu(Rc::clone(label), lines)
            }
        };
        lines.push(MenuLine {
            starts_group: std::mem::take(&mut starts_group),
            shows,
        });
    }
    lines.into()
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
