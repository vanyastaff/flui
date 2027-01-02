//! The commands behind the ids a system was told (ADR-0534 §3).

use flui_foundation::ShortSort as _;
use std::collections::VecDeque;
use std::num::NonZeroU32;
use std::ops::RangeInclusive;
use std::sync::Arc;

use flui_foundation::AtomicIdMint;
use flui_foundation::IdExhausted;

use super::{Menu, MenuEntry, MenuEntryId, MenuPicture, PictureEntry, PictureKind};

/// Every menu of the process takes its ids here.
static IDS: AtomicIdMint<NonZeroU32> = AtomicIdMint::new();

/// What an id a system answered with stands for.
#[derive(Clone, Debug, PartialEq, Eq)]
#[expect(
    clippy::exhaustive_enums,
    reason = "whoever tells the application of a choice has an answer for each"
)]
pub enum MenuChoice<C> {
    /// This command, which is in the menu or was a short while ago.
    Command(C),
    /// A command that left the menu so long ago that it is forgotten. Where several
    /// menus are alive, an id of another one that lies between this menu's own is
    /// taken for one too.
    Forgotten,
    /// Nothing that can be chosen: a separator, a submenu, a command that was
    /// disabled as the menu had it last and that no open picture offers, or an id
    /// this menu never had.
    Nothing,
}

/// The ids of one menu over all its changes: it draws the [`MenuPicture`]s a
/// system shows, and turns the id the system answers with into the command.
///
/// An id belongs to a command. It stays while an equal command is in the menu,
/// wherever it moves to, and is never given to another. So a choice made in a
/// picture that was replaced meanwhile is still the choice the user made. Commands
/// may be equal and not the same (two files of one name): the open picture goes on
/// meaning those it was opened with.
#[derive(Debug)]
pub struct MenuTable<C> {
    /// Every entry of the menu drawn last, each submenu ahead of its entries.
    shown: Vec<DrawnEntry<C>>,
    /// The commands no longer in the menu, the last to leave at the back.
    retired_commands: VecDeque<RetiredCommand<C>>,
    /// The ids in the picture that is open, in order, each with whether the user
    /// can choose it there. Those stay known.
    open: Vec<(MenuEntryId, bool)>,
    /// Commands of the open picture whose id the menu gave to an equal one since:
    /// what was open goes on meaning those.
    replaced: Vec<(MenuEntryId, C)>,
    /// The first and the last id this menu was given. One before the first is of a
    /// menu before, as of an icon shown under the same name. Ids of other menus
    /// alive at the same time may lie between.
    given: Option<RangeInclusive<MenuEntryId>>,
}

/// Whether the user can choose `id` in the picture whose entries are `open`; `None`
/// where it is not in it.
fn offered(open: &[(MenuEntryId, bool)], id: MenuEntryId) -> Option<bool> {
    let place = open.binary_search_by_key(&id, |(shown, _)| *shown).ok()?;
    Some(open[place].1)
}

/// An entry of the menu drawn last.
#[derive(Debug)]
struct DrawnEntry<C> {
    id: MenuEntryId,
    what: What<C>,
}

/// A command no longer in the menu.
#[derive(Debug)]
struct RetiredCommand<C> {
    id: MenuEntryId,
    command: C,
    /// Whether it was enabled as it left.
    is_enabled: bool,
}

#[derive(Debug)]
enum What<C> {
    Command {
        command: C,
        is_enabled: bool,
    },
    Separator {
        parent: Option<MenuEntryId>,
    },
    Submenu {
        parent: Option<MenuEntryId>,
        label: Arc<str>,
    },
}

impl<C> Default for MenuTable<C> {
    fn default() -> Self {
        Self {
            shown: Vec::new(),
            retired_commands: VecDeque::new(),
            open: Vec::new(),
            replaced: Vec::new(),
            given: None,
        }
    }
}

impl<C: Clone + Eq> MenuTable<C> {
    /// How many commands that left the menu are remembered, besides those an open
    /// picture shows.
    pub const REMEMBERED: usize = Menu::<C>::MAX_ENTRIES;

    /// The table of a menu nobody has drawn yet.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The picture of `menu`, which this table answers for from now on.
    ///
    /// # Errors
    ///
    /// [`IdExhausted`] once the process has used every id; the table then goes on
    /// answering for the menu before.
    pub fn draw(&mut self, menu: &Menu<C>) -> Result<MenuPicture, IdExhausted> {
        let mut drawing = Drawing {
            before: &self.shown,
            kept: vec![false; self.shown.len()],
            next: 0,
            shown: Vec::with_capacity(self.shown.len()),
            given: self.given.clone(),
        };
        let entries = drawing.entries(menu.entries(), None)?;
        let Drawing {
            kept, shown, given, ..
        } = drawing;
        // The application's comparisons and clones are behind; from here on nothing
        // of it runs until the table is whole.
        self.given = given;
        let mut dropped = Vec::new();
        for (drawn_entry, is_kept) in std::mem::replace(&mut self.shown, shown)
            .into_iter()
            .zip(kept)
        {
            match drawn_entry.what {
                What::Command { command, .. } if is_kept => {
                    let is_first = !self.replaced.iter().any(|(id, _)| *id == drawn_entry.id);
                    if is_first && offered(&self.open, drawn_entry.id).is_some() {
                        self.replaced.push((drawn_entry.id, command));
                    } else {
                        dropped.push(command);
                    }
                }
                What::Command {
                    command,
                    is_enabled,
                } => self.retired_commands.push_back(RetiredCommand {
                    id: drawn_entry.id,
                    command,
                    is_enabled,
                }),
                What::Separator { .. } | What::Submenu { .. } => {}
            }
        }
        dropped.extend(self.forget());
        drop(dropped);
        Ok(MenuPicture { entries })
    }

    /// The system opened `picture`: every command in it stays known until
    /// [`closed`](Self::closed), whatever the menu becomes.
    pub fn opened(&mut self, picture: &MenuPicture) {
        self.open_all([picture.entries()]);
    }

    /// The system opened a menu of `bar`, as [`opened`](Self::opened) says of
    /// one menu.
    pub fn opened_bar(&mut self, bar: &super::MenuBarPicture) {
        let single = [&bar.settings, &bar.quit].into_iter().flatten();
        let menus = bar.menus.iter().map(|menu| menu.menu.entries());
        self.open_all(single.map(std::slice::from_ref).chain(menus));
    }

    fn open_all<'a>(&mut self, menus: impl IntoIterator<Item = &'a [PictureEntry]>) {
        self.open.clear();
        for entries in menus {
            ids(entries, &mut self.open);
        }
        self.open.sort_short();
        let replaced = std::mem::take(&mut self.replaced);
        drop((replaced, self.forget()));
    }

    /// The system closed the menu, and its choice was told if it had one.
    pub fn closed(&mut self) {
        self.open.clear();
        let replaced = std::mem::take(&mut self.replaced);
        drop((replaced, self.forget()));
    }

    /// What `id` stands for.
    #[must_use]
    pub fn choice(&self, id: MenuEntryId) -> MenuChoice<C> {
        if self.is_offered(id)
            && let Some((_, command)) = self.replaced.iter().find(|(open, _)| *open == id)
        {
            return MenuChoice::Command(command.clone());
        }
        if let Some(drawn_entry) = self.shown.iter().find(|drawn_entry| drawn_entry.id == id) {
            return match &drawn_entry.what {
                What::Command {
                    command,
                    is_enabled,
                } if *is_enabled || self.is_offered(id) => MenuChoice::Command(command.clone()),
                What::Command { .. } | What::Separator { .. } | What::Submenu { .. } => {
                    MenuChoice::Nothing
                }
            };
        }
        if let Some(known) = self
            .retired_commands
            .iter()
            .find(|retired_command| retired_command.id == id)
        {
            return if known.is_enabled || self.is_offered(id) {
                MenuChoice::Command(known.command.clone())
            } else {
                MenuChoice::Nothing
            };
        }
        if self.given.as_ref().is_some_and(|given| given.contains(&id)) {
            MenuChoice::Forgotten
        } else {
            MenuChoice::Nothing
        }
    }

    /// Whether the picture that is open lets the user choose `id`, whatever became
    /// of it since.
    fn is_offered(&self, id: MenuEntryId) -> bool {
        offered(&self.open, id) == Some(true)
    }

    /// Take out the commands past those remembered, the first to leave first. The
    /// caller drops them once the table is whole.
    fn forget(&mut self) -> Vec<C> {
        let open = &self.open;
        let is_open = |id| offered(open, id).is_some();
        let mut spare = self
            .retired_commands
            .iter()
            .filter(|retired_command| !is_open(retired_command.id))
            .count()
            .saturating_sub(Self::REMEMBERED);
        if spare == 0 {
            return Vec::new();
        }
        let mut forgotten = Vec::with_capacity(spare);
        let mut kept = VecDeque::with_capacity(self.retired_commands.len() - spare);
        for retired_command in std::mem::take(&mut self.retired_commands) {
            if spare > 0 && !is_open(retired_command.id) {
                spare -= 1;
                forgotten.push(retired_command.command);
            } else {
                kept.push_back(retired_command);
            }
        }
        self.retired_commands = kept;
        forgotten
    }
}

/// One menu being drawn beside the one before it.
struct Drawing<'a, C> {
    before: &'a [DrawnEntry<C>],
    /// Which entries of `before` are in the new menu.
    kept: Vec<bool>,
    /// Where the next entry of the new menu is looked for first: behind the last
    /// one found. A menu that changed in one place is matched in one walk.
    next: usize,
    shown: Vec<DrawnEntry<C>>,
    given: Option<RangeInclusive<MenuEntryId>>,
}

impl<C: Clone + Eq> Drawing<'_, C> {
    fn entries(
        &mut self,
        entries: &[MenuEntry<C>],
        parent: Option<MenuEntryId>,
    ) -> Result<Arc<[PictureEntry]>, IdExhausted> {
        entries
            .iter()
            .map(|entry| self.entry(entry, parent))
            .collect()
    }

    fn entry(
        &mut self,
        entry: &MenuEntry<C>,
        parent: Option<MenuEntryId>,
    ) -> Result<PictureEntry, IdExhausted> {
        match entry {
            MenuEntry::Command(shown) => {
                let id = self.id(|what| {
                    matches!(what, What::Command { command, .. } if *command == shown.command)
                })?;
                self.shown.push(DrawnEntry {
                    id,
                    what: What::Command {
                        command: shown.command.clone(),
                        is_enabled: shown.is_enabled,
                    },
                });
                Ok(PictureEntry {
                    id,
                    kind: PictureKind::Command {
                        label: Arc::clone(&shown.label),
                        is_enabled: shown.is_enabled,
                        mark: shown.mark,
                        is_default: shown.is_default,
                        key: shown.key.clone(),
                    },
                })
            }
            MenuEntry::Separator => {
                let id = self.id(
                    |what| matches!(what, What::Separator { parent: before } if *before == parent),
                )?;
                self.shown.push(DrawnEntry {
                    id,
                    what: What::Separator { parent },
                });
                Ok(PictureEntry {
                    id,
                    kind: PictureKind::Separator,
                })
            }
            MenuEntry::Submenu { label, entries } => {
                let id = self.id(|what| {
                    matches!(
                        what,
                        What::Submenu { parent: before, label: said }
                            if *before == parent && said == label
                    )
                })?;
                self.shown.push(DrawnEntry {
                    id,
                    what: What::Submenu {
                        parent,
                        label: Arc::clone(label),
                    },
                });
                Ok(PictureEntry {
                    id,
                    kind: PictureKind::Submenu {
                        label: Arc::clone(label),
                        entries: self.entries(entries, Some(id))?,
                    },
                })
            }
        }
    }

    /// The id of the entry before that `is_same`, or a new one.
    fn id(&mut self, is_same: impl Fn(&What<C>) -> bool) -> Result<MenuEntryId, IdExhausted> {
        let found = (self.next..self.before.len())
            .chain(0..self.next)
            .find(|&at| !self.kept[at] && is_same(&self.before[at].what));
        if let Some(at) = found {
            self.kept[at] = true;
            self.next = at + 1;
            return Ok(self.before[at].id);
        }
        let raw = IDS.next()?;
        // A bus and a Windows menu carry an id as an `i32`.
        if i32::try_from(raw.get()).is_err() {
            return Err(IdExhausted);
        }
        let id = MenuEntryId(raw);
        let first = self.given.as_ref().map_or(id, |given| *given.start());
        self.given = Some(first..=id);
        Ok(id)
    }
}

/// Adds the ids of `entries` to `into`, each with whether it can be chosen.
fn ids(entries: &[PictureEntry], into: &mut Vec<(MenuEntryId, bool)>) {
    for entry in entries {
        let is_offered = matches!(
            entry.kind,
            PictureKind::Command {
                is_enabled: true,
                ..
            }
        );
        into.push((entry.id, is_offered));
        if let PictureKind::Submenu { entries, .. } = &entry.kind {
            ids(entries, into);
        }
    }
}
