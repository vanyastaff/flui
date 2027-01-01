//! The bar of one window as data: the standard menus with the application's
//! entries in their places (ADR-0557 §7, §10).
//!
//! Names no AppKit type, as [`standard_menus`](super::standard_menus) does not:
//! `macos/menu_bar.rs` builds `NSMenu`s of it.

use std::sync::Arc;

use flui_platform::WindowId;
use flui_platform::input::keyboard::{Key, Modifiers, NamedKey};
use flui_platform::menu::{
    BarPlace, MenuBarPicture, MenuEntryId, MenuKey, MenuMark, PictureEntry, PictureKind,
};

use super::key_route::Chord;
use super::standard_menus::{Beside, Column, MenuRole, Row};

/// One row of a menu.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum JoinedRow {
    /// A line between groups.
    Separator,
    /// One of the system's entries, which keeps its key where no entry of the
    /// application has it.
    Standard { row: Row, has_key: bool },
    /// An entry of the application.
    Own {
        id: MenuEntryId,
        title: Title,
        /// Whether the key is the host's, which the application does not listen for.
        has_hosts_key: bool,
        mark: Option<MenuMark>,
        key: Option<Equivalent>,
    },
    /// A menu of the application's inside this one.
    Submenu {
        label: Arc<str>,
        rows: Vec<JoinedRow>,
    },
}

/// What an entry of the application says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Title {
    /// Its own words.
    Own(Arc<str>),
    /// Those of the standard entry it stands for, with `{}` for the
    /// application's name: macOS words the one that quits.
    Standard(&'static str),
}

/// Whose menus the bar shows (ADR-0557 §11): the window that became the key one
/// last, for as long as it is open. A panel of the system that takes the keyboard
/// leaves them there.
#[derive(Debug, Default)]
pub(crate) struct BarOwner {
    window: Option<WindowId>,
    menus: Option<MenuBarPicture>,
    /// The window whose menus were drawn last, which are on the screen still while
    /// another's wait for a menu to close.
    drawn: Option<WindowId>,
}

impl BarOwner {
    /// `window`, which has `menus`, became the key window; whether the bar changes.
    /// It does where the menus are equal, as two windows of one kind have them: a
    /// choice is of this window from now on.
    pub(crate) fn became_key(&mut self, window: WindowId, menus: Option<&MenuBarPicture>) -> bool {
        self.window = Some(window);
        self.show(menus) || self.drawn != self.window
    }

    /// `window` has `menus` from now on; whether the bar changes.
    pub(crate) fn changed(&mut self, window: WindowId, menus: Option<&MenuBarPicture>) -> bool {
        self.window == Some(window) && self.show(menus)
    }

    /// `window` closed; whether the bar changes.
    pub(crate) fn closed(&mut self, window: WindowId) -> bool {
        self.window == Some(window) && {
            self.window = None;
            self.show(None)
        }
    }

    /// The window an entry on the screen is of.
    pub(crate) const fn drawn(&self) -> Option<WindowId> {
        self.drawn
    }

    /// The menus to draw, which are on the screen from now on.
    pub(crate) fn draw(&mut self) -> Option<&MenuBarPicture> {
        self.drawn = self.window;
        self.menus.as_ref()
    }

    fn show(&mut self, menus: Option<&MenuBarPicture>) -> bool {
        let is_new = self.menus.as_ref() != menus;
        if is_new {
            self.menus = menus.cloned();
        }
        is_new
    }
}

/// One menu of the bar.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct JoinedColumn {
    pub(crate) title: Arc<str>,
    pub(crate) named: Option<MenuRole>,
    pub(crate) rows: Vec<JoinedRow>,
}

/// A key as `NSMenuItem.keyEquivalent` and its modifiers write it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Equivalent {
    pub(crate) letter: String,
    pub(crate) modifiers: Modifiers,
}

impl Equivalent {
    /// `key` as a menu writes it; `None` for one that AppKit has no sign for.
    fn of(key: &MenuKey) -> Option<Self> {
        let letter = match &key.key {
            // An upper-case letter would add Shift to the key AppKit draws.
            Key::Character(letter) => letter.as_str().to_lowercase(),
            Key::Named(named) => char::from_u32(function_character(*named)?)?.to_string(),
            _ => return None,
        };
        Some(Self {
            letter,
            modifiers: key.modifiers,
        })
    }
}

/// Whether entry `id` of `columns` acts on the key the bar is offered, which is the
/// application's as well where `is_the_applications`. The application binds the keys
/// of its entries: it performed the entry then, or left the key on purpose. Not so a
/// key the user gave the entry in System Settings (`has_users_key`), nor the host's
/// (ADR-0557 §7).
pub(crate) fn acts_on_offered_key<'a>(
    columns: impl IntoIterator<Item = &'a JoinedColumn>,
    id: MenuEntryId,
    is_the_applications: bool,
    has_users_key: bool,
) -> bool {
    let is_hosts = |row: &JoinedRow| matches!(row, JoinedRow::Own { id: own, has_hosts_key: true, .. } if *own == id);
    !is_the_applications
        || has_users_key
        || columns
            .into_iter()
            .any(|column| column.rows.iter().any(is_hosts))
}

/// The character AppKit names a key without a letter by (`NSEvent`'s function
/// key characters and those of ASCII).
fn function_character(key: NamedKey) -> Option<u32> {
    Some(match key {
        NamedKey::Enter => 0x0D,
        NamedKey::Tab => 0x09,
        NamedKey::Escape => 0x1B,
        NamedKey::Backspace => 0x08,
        NamedKey::Delete => 0x7F,
        NamedKey::ArrowUp => 0xF700,
        NamedKey::ArrowDown => 0xF701,
        NamedKey::ArrowLeft => 0xF702,
        NamedKey::ArrowRight => 0xF703,
        NamedKey::F1 => 0xF704,
        NamedKey::F2 => 0xF705,
        NamedKey::F3 => 0xF706,
        NamedKey::F4 => 0xF707,
        NamedKey::F5 => 0xF708,
        NamedKey::F6 => 0xF709,
        NamedKey::F7 => 0xF70A,
        NamedKey::F8 => 0xF70B,
        NamedKey::F9 => 0xF70C,
        NamedKey::F10 => 0xF70D,
        NamedKey::F11 => 0xF70E,
        NamedKey::F12 => 0xF70F,
        NamedKey::Home => 0xF729,
        NamedKey::End => 0xF72B,
        NamedKey::PageUp => 0xF72C,
        NamedKey::PageDown => 0xF72D,
        _ => return None,
    })
}

/// The standard menus `standard` with the entries of `picture` in their places:
/// the settings and the quitting in the application's menu, what a document is
/// done with above Close, the rest of Edit below the clipboard, the views above
/// the full screen, the windows between their size and their order. A menu of
/// the application's own stands between View and Window.
pub(crate) fn joined(
    standard: impl IntoIterator<Item = Column>,
    picture: Option<&MenuBarPicture>,
) -> Vec<JoinedColumn> {
    let taken = picture.map_or_default(keys_of);
    let mut columns = Vec::new();
    for column in standard {
        let mut rows: Vec<JoinedRow> = column
            .rows
            .into_iter()
            .map(|row| match row {
                Row::Separator => JoinedRow::Separator,
                row => JoinedRow::Standard {
                    row,
                    has_key: !chord_of(row).is_some_and(|key| taken.contains(&key)),
                },
            })
            .collect();
        if let Some(picture) = picture
            && let Some(place) = column.place
        {
            let at = match place {
                BarPlace::Edit => rows.len(),
                // Before the line above "Bring All to Front".
                BarPlace::Window => {
                    columns.extend(own_columns(picture));
                    let line = rows.iter().position(|row| *row == JoinedRow::Separator);
                    line.unwrap_or(rows.len())
                }
                BarPlace::File | BarPlace::View | BarPlace::Own | BarPlace::Help => 0,
            };
            insert_group(&mut rows, at, entries_at(picture, place));
        } else if let Some(picture) = picture {
            join_application(&mut rows, picture);
        }
        columns.push(JoinedColumn {
            title: column.title.into(),
            named: column.named,
            rows,
        });
    }
    columns
}

/// About, the settings, Services; and the quitting in the place of AppKit's.
fn join_application(rows: &mut Vec<JoinedRow>, picture: &MenuBarPicture) {
    if let Some(settings) = &picture.settings {
        let line = rows.iter().position(|row| *row == JoinedRow::Separator);
        let at = line.unwrap_or(rows.len());
        insert_group(rows, at, own_rows(std::slice::from_ref(settings)));
    }
    let Some(quit) = &picture.quit else {
        return;
    };
    let own = match &quit.kind {
        PictureKind::Command { key, .. } => key.as_ref(),
        PictureKind::Separator | PictureKind::Submenu { .. } => None,
    };
    let standard = MenuKey::new(Key::character("q"), Modifiers::META);
    let is_free = !keys_of(picture).contains(&Chord::command("q", false));
    let key = own.or(is_free.then_some(&standard));
    for row in rows {
        if let JoinedRow::Standard { row: standard, .. } = row
            && let Row::Entry {
                selector: "terminate:",
                title,
                ..
            } = *standard
        {
            *row = JoinedRow::Own {
                id: quit.id,
                title: Title::Standard(title),
                mark: None,
                has_hosts_key: own.is_none(),
                key: key.and_then(Equivalent::of),
            };
        }
    }
}

fn own_columns(picture: &MenuBarPicture) -> impl Iterator<Item = JoinedColumn> + '_ {
    let own = picture.menus.iter();
    let own = own.filter(|menu| menu.place == BarPlace::Own);
    own.map(|menu| JoinedColumn {
        title: Arc::clone(&menu.title),
        named: None,
        rows: own_rows(menu.menu.entries()),
    })
}

fn entries_at(picture: &MenuBarPicture, place: BarPlace) -> Vec<JoinedRow> {
    let menus = picture.menus.iter().filter(|menu| menu.place == place);
    menus
        .flat_map(|menu| own_rows(menu.menu.entries()))
        .collect()
}

/// Puts `group` before the row at `at`, with a line between it and each
/// neighbour that is none.
fn insert_group(rows: &mut Vec<JoinedRow>, at: usize, mut group: Vec<JoinedRow>) {
    if group.is_empty() {
        return;
    }
    let is_line = |row: Option<&JoinedRow>| row.is_none_or(|row| *row == JoinedRow::Separator);
    if at > 0 && !is_line(rows.get(at - 1)) {
        group.insert(0, JoinedRow::Separator);
    }
    if !is_line(rows.get(at)) {
        group.push(JoinedRow::Separator);
    }
    rows.splice(at..at, group);
}

fn own_rows(entries: &[PictureEntry]) -> Vec<JoinedRow> {
    let row = |entry: &PictureEntry| match &entry.kind {
        PictureKind::Separator => JoinedRow::Separator,
        PictureKind::Command {
            label, mark, key, ..
        } => JoinedRow::Own {
            id: entry.id,
            title: Title::Own(Arc::clone(label)),
            has_hosts_key: false,
            mark: *mark,
            key: key.as_ref().and_then(Equivalent::of),
        },
        PictureKind::Submenu { label, entries } => JoinedRow::Submenu {
            label: Arc::clone(label),
            rows: own_rows(entries),
        },
    };
    entries.iter().map(row).collect()
}

/// The keys the application's entries show.
fn keys_of(picture: &MenuBarPicture) -> Vec<Chord> {
    fn add(entries: &[PictureEntry], into: &mut Vec<Chord>) {
        for entry in entries {
            match &entry.kind {
                PictureKind::Command { key: Some(key), .. } => into.push(Chord {
                    key: key.key.clone(),
                    modifiers: key.modifiers,
                }),
                PictureKind::Submenu { entries, .. } => add(entries, into),
                PictureKind::Command { .. } | PictureKind::Separator => {}
            }
        }
    }
    let mut keys = Vec::new();
    for entry in [&picture.settings, &picture.quit].into_iter().flatten() {
        add(std::slice::from_ref(entry), &mut keys);
    }
    for menu in &*picture.menus {
        add(menu.menu.entries(), &mut keys);
    }
    keys
}

/// The key of a standard entry.
fn chord_of(row: Row) -> Option<Chord> {
    let Row::Entry {
        key: Some((letter, beside)),
        ..
    } = row
    else {
        return None;
    };
    let beside = match beside {
        Beside::Nothing => Modifiers::NONE,
        Beside::Shift => Modifiers::SHIFT,
        Beside::Option => Modifiers::ALT,
        Beside::Control => Modifiers::CONTROL,
    };
    Some(Chord {
        key: Key::character(letter),
        modifiers: Modifiers::META | beside,
    })
}

#[cfg(test)]
mod tests {
    use flui_platform::menu::{MenuBarMenus, MenuCommand, MenuEntry, MenuTable};

    use super::super::standard_menus::columns;
    use super::*;

    type Entry = MenuEntry<&'static str>;

    fn command(label: &'static str, letter: Option<&str>) -> MenuCommand<&'static str> {
        let command = MenuCommand::new(label, label);
        match letter {
            Some(letter) => command.key(MenuKey::new(Key::character(letter), Modifiers::META)),
            None => command,
        }
    }

    fn bar(
        settings: Option<MenuCommand<&'static str>>,
        quit: Option<MenuCommand<&'static str>>,
        menus: Vec<(BarPlace, &str, Vec<Entry>)>,
    ) -> Vec<JoinedColumn> {
        let menus = menus
            .into_iter()
            .map(|(place, title, entries)| (place, title.into(), entries));
        let menus = MenuBarMenus::try_new(settings, quit, menus).expect("well formed");
        let picture = MenuTable::new().draw_bar(&menus).expect("ids left");
        joined(columns("en"), Some(&picture))
    }

    /// What a menu reads, a line as "-", a key in brackets.
    fn read(column: &JoinedColumn) -> Vec<String> {
        let mut said = Vec::new();
        for row in &column.rows {
            said.push(match row {
                JoinedRow::Separator => "-".to_owned(),
                JoinedRow::Standard { row, has_key } => match row {
                    Row::Entry { title, key, .. } => match key.filter(|_| *has_key) {
                        Some((letter, _)) => format!("{title} [{letter}]"),
                        None => (*title).to_owned(),
                    },
                    Row::Services(title) => (*title).to_owned(),
                    Row::Separator => "a standard line".to_owned(),
                },
                JoinedRow::Own { title, key, .. } => {
                    let label = match title {
                        Title::Own(label) => &**label,
                        Title::Standard(title) => *title,
                    };
                    match key {
                        Some(key) => format!("{label} [{}]", key.letter),
                        None => label.to_owned(),
                    }
                }
                JoinedRow::Submenu { label, .. } => format!("{label} >"),
            });
        }
        said
    }

    #[test]
    fn an_empty_picture_is_the_standard_bar() {
        let standard = joined(columns("en"), None);
        assert_eq!(bar(None, None, Vec::new()), standard);
        assert_eq!(read(&standard[1]), ["Close [w]"]);
        assert_eq!(standard.len(), 6);
    }

    #[test]
    fn the_applications_entries_stand_in_their_places() {
        let export = MenuEntry::submenu("Export", [command("PDF", None).into()]);
        let bar = bar(
            Some(command("Settings…", Some(","))),
            Some(command("Leave", None)),
            vec![
                (
                    BarPlace::File,
                    "File",
                    vec![command("Open", Some("o")).into(), export],
                ),
                (
                    BarPlace::Edit,
                    "Edit",
                    vec![command("Find", Some("f")).into()],
                ),
                (BarPlace::View, "View", vec![command("Grid", None).into()]),
                (BarPlace::Own, "Layer", vec![command("New", None).into()]),
                (
                    BarPlace::Window,
                    "Window",
                    vec![command("Float", None).into()],
                ),
                (BarPlace::Help, "Help", vec![command("Tour", None).into()]),
            ],
        );
        let titles: Vec<_> = bar.iter().map(|column| &*column.title).collect();
        assert_eq!(
            titles,
            ["", "File", "Edit", "View", "Layer", "Window", "Help"]
        );
        assert_eq!(
            read(&bar[0]),
            [
                "About {}",
                "-",
                "Settings… [,]",
                "-",
                "Services",
                "-",
                "Hide {} [h]",
                "Hide Others [h]",
                "Show All",
                "-",
                "Quit {} [q]"
            ]
        );
        assert_eq!(read(&bar[1]), ["Open [o]", "Export >", "-", "Close [w]"]);
        assert_eq!(read(&bar[2])[6..], ["Select All [a]", "-", "Find [f]"]);
        assert_eq!(read(&bar[3]), ["Grid", "-", "Enter Full Screen [f]"]);
        assert_eq!(read(&bar[4]), ["New"]);
        assert_eq!(
            read(&bar[5]),
            [
                "Minimize [m]",
                "Zoom",
                "-",
                "Float",
                "-",
                "Bring All to Front"
            ]
        );
        assert_eq!(read(&bar[6]), ["Tour"]);
    }

    /// The bar is the last key window's until that closes, whatever another one
    /// asks for, and is drawn again only where that changes it.
    #[test]
    fn the_bar_is_the_last_key_windows() {
        let ids = flui_platform::WindowIdMint::new();
        let [first, second] = [(); 2].map(|()| ids.next().expect("ids left"));
        let picture = |label| {
            let menus = [(
                BarPlace::File,
                "File".into(),
                vec![command(label, None).into()],
            )];
            let menus = MenuBarMenus::try_new(None, None, menus).expect("well formed");
            MenuTable::new().draw_bar(&menus).expect("ids left")
        };
        let (open, save) = (picture("Open"), picture("Save"));
        let mut owner = BarOwner::default();
        assert!(!owner.changed(first, Some(&open)), "not in front yet");
        assert!(owner.became_key(first, Some(&open)));
        assert!(!owner.changed(second, Some(&save)));
        assert_eq!(owner.drawn(), None);
        assert_eq!(owner.draw(), Some(&open));
        assert!(!owner.became_key(first, Some(&open)), "back from a panel");
        assert!(
            owner.became_key(second, Some(&open)),
            "equal menus, its own"
        );
        assert_eq!(owner.draw(), Some(&open));
        assert_eq!(owner.drawn(), Some(second));
        assert!(owner.became_key(first, Some(&open)));
        assert_eq!(owner.draw(), Some(&open));
        assert!(owner.became_key(second, Some(&save)));
        assert_eq!(owner.drawn(), Some(first), "its menus are on the screen");
        assert_eq!(owner.draw(), Some(&save));
        assert_eq!(owner.drawn(), Some(second));
        assert!(!owner.closed(first));
        assert!(owner.changed(second, None));
        assert!(owner.changed(second, Some(&open)));
        assert!(owner.closed(second));
        assert_eq!(owner.draw(), None);
        assert_eq!(owner.drawn(), None);
    }

    /// A key two entries show is the application's.
    #[test]
    fn a_standard_entry_gives_its_key_to_the_applications() {
        let close_tab = command("Close Tab", Some("W")).into();
        let bar = bar(None, None, vec![(BarPlace::File, "File", vec![close_tab])]);
        assert_eq!(read(&bar[1]), ["Close Tab [w]", "-", "Close"]);
    }

    /// An entry leaves its own key to the application, which heard it. Quit without a
    /// key has macOS's, which nobody else listens for, unless another entry has it.
    #[test]
    fn an_entry_acts_on_a_key_the_application_does_not_have() {
        let id = |bar: &[JoinedColumn], column: usize, row: usize| match &bar[column].rows[row] {
            JoinedRow::Own { id, .. } => *id,
            other => panic!("an entry of the application: {other:?}"),
        };
        let file = |key| {
            vec![(
                BarPlace::File,
                "File",
                vec![command("Save", Some(key)).into()],
            )]
        };
        let with = bar(None, Some(command("Quit", Some("q"))), file("s"));
        let without = bar(None, Some(command("Quit", None)), file("s"));
        let quit = without[0].rows.len() - 1;
        for (bar, column, row, by_its_own) in [
            (&with, 1, 0, false),
            (&with, 0, quit, false),
            (&without, 0, quit, true),
        ] {
            let id = id(bar, column, row);
            assert_eq!(acts_on_offered_key(bar, id, true, false), by_its_own);
            assert!(acts_on_offered_key(bar, id, true, true), "the user's key");
            assert!(
                acts_on_offered_key(bar, id, false, false),
                "nobody heard it"
            );
        }
        assert_eq!(read(&without[0])[quit], "Quit {} [q]");
        let taken = bar(None, Some(command("Quit", None)), file("q"));
        assert_eq!(read(&taken[0])[quit], "Quit {}");
    }

    #[test]
    fn a_key_without_a_letter_has_appkits_character() {
        let of = |key| Equivalent::of(&MenuKey::new(Key::Named(key), Modifiers::NONE));
        let letter = |key| of(key).map(|key| key.letter);
        assert_eq!(letter(NamedKey::F5).as_deref(), Some("\u{f708}"));
        assert_eq!(letter(NamedKey::ArrowDown).as_deref(), Some("\u{f701}"));
        assert_eq!(letter(NamedKey::Delete).as_deref(), Some("\u{7f}"));
        assert_eq!(letter(NamedKey::Backspace).as_deref(), Some("\u{8}"));
        assert_eq!(letter(NamedKey::MediaPlay), None);
    }
}
