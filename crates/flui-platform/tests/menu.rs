//! A native menu is a value, and a choice in it is the command the user read,
//! however the menu changed meanwhile (ADR-0534).

use flui_platform::input::keyboard::{Key, Modifiers};
use flui_platform::menu::{
    BarPlace, Menu, MenuBarMenus, MenuChoice, MenuCommand, MenuEntry, MenuEntryId, MenuError,
    MenuKey, MenuPicture, MenuTable, PictureEntry, PictureKind,
};

#[derive(Clone, Debug, PartialEq, Eq)]
enum Do {
    Open,
    Pause,
    File(u32),
}

fn command(label: &str, command: Do) -> MenuEntry<Do> {
    MenuCommand::new(label, command).into()
}

fn files(numbers: impl IntoIterator<Item = u32>) -> Menu<Do> {
    menu(
        numbers
            .into_iter()
            .map(|number| command(&format!("File {number}"), Do::File(number))),
    )
}

fn menu(entries: impl IntoIterator<Item = MenuEntry<Do>>) -> Menu<Do> {
    Menu::try_new(entries).expect("a menu well formed")
}

fn draw(table: &mut MenuTable<Do>, menu: &Menu<Do>) -> MenuPicture {
    table.draw(menu).expect("the process has ids left")
}

fn ids(entries: &[PictureEntry]) -> Vec<MenuEntryId> {
    entries.iter().map(|entry| entry.id).collect()
}

fn inside(entry: &PictureEntry) -> &[PictureEntry] {
    match &entry.kind {
        PictureKind::Submenu { entries, .. } => entries,
        kind => panic!("{kind:?} is no submenu"),
    }
}

#[test]
fn a_malformed_menu_is_refused() {
    let nested = |depth: usize| {
        (1..depth).fold(command("Open", Do::Open), |inner, _| {
            MenuEntry::submenu("More", [inner])
        })
    };
    let default = |label| MenuEntry::from(MenuCommand::new(label, Do::Open).default_command());
    let long = "a".repeat(Menu::<Do>::MAX_LABEL + 1);
    let refused = [
        (vec![command(" ", Do::Open)], MenuError::EmptyLabel),
        (vec![MenuEntry::submenu("", [])], MenuError::EmptyLabel),
        (vec![command(&long, Do::Open)], MenuError::LongLabel),
        (
            vec![command("Open\tCtrl+O", Do::Open)],
            MenuError::ControlInLabel("Open\tCtrl+O".to_owned()),
        ),
        (vec![nested(Menu::<Do>::MAX_DEPTH + 1)], MenuError::TooDeep),
        (
            vec![
                default("Open"),
                MenuEntry::submenu("More", [default("Again")]),
            ],
            MenuError::TwoDefaults("Again".to_owned()),
        ),
    ];
    for (entries, why) in refused {
        assert_eq!(Menu::try_new(entries), Err(why));
    }
    assert!(Menu::try_new([nested(Menu::<Do>::MAX_DEPTH)]).is_ok());
    let most = Menu::<Do>::MAX_ENTRIES;
    assert!(Menu::try_new((0..most).map(|_| MenuEntry::<Do>::Separator)).is_ok());
    assert_eq!(
        Menu::try_new(std::iter::repeat_with(|| MenuEntry::<Do>::Separator)),
        Err(MenuError::TooManyEntries),
        "one without an end is refused, not collected"
    );
}

/// The picture on the screen is an old one, and each of its entries still means
/// what it said.
#[test]
fn an_id_names_one_command_for_good() {
    let mut table = MenuTable::new();
    let first = draw(&mut table, &files([1, 2, 3]));
    let before = ids(first.entries());
    let second = draw(&mut table, &files([4, 3, 1]));
    let after = ids(second.entries());

    assert_eq!(
        (after[1], after[2]),
        (before[2], before[0]),
        "moved, not new"
    );
    assert!(!before.contains(&after[0]), "a new command has a new id");
    for (id, number) in before.iter().zip([1, 2, 3]) {
        assert_eq!(table.choice(*id), MenuChoice::Command(Do::File(number)));
    }
}

#[test]
fn a_command_shown_twice_has_two_ids() {
    let mut table = MenuTable::new();
    let twice = files([1, 1]);
    let before = ids(draw(&mut table, &twice).entries());
    assert_ne!(before[0], before[1]);
    assert_eq!(ids(draw(&mut table, &twice).entries()), before);
}

#[test]
fn an_open_submenu_keeps_its_id_as_its_entries_change() {
    let recent = |numbers: &[u32]| {
        menu([
            MenuEntry::submenu("Recent", files(numbers.iter().copied()).entries().to_vec()),
            MenuEntry::submenu("Shared", [MenuEntry::Separator]),
        ])
    };
    let mut table = MenuTable::new();
    let before = draw(&mut table, &recent(&[1, 2]));
    let after = draw(&mut table, &recent(&[3, 1, 2]));
    assert_eq!(ids(after.entries()), ids(before.entries()));
    assert_eq!(
        ids(&inside(&after.entries()[0])[1..]),
        ids(inside(&before.entries()[0]))
    );
    assert_eq!(
        ids(inside(&after.entries()[1])),
        ids(inside(&before.entries()[1])),
        "a separator stays in its submenu"
    );
}

/// Any program on the session bus can answer with any number.
#[test]
fn what_cannot_be_chosen_is_nothing() {
    let mut table = MenuTable::new();
    let picture = draw(
        &mut table,
        &menu([
            MenuCommand::new("Open", Do::Open)
                .enabled(false)
                .default_command()
                .into(),
            MenuEntry::Separator,
            MenuEntry::submenu("More", [command("Pause", Do::Pause)]),
        ]),
    );
    for id in ids(picture.entries()) {
        assert_eq!(table.choice(id), MenuChoice::Nothing);
    }
    assert_eq!(picture.default_command(), None, "it is disabled");
    let after = draw(&mut MenuTable::new(), &menu([command("Pause", Do::Pause)]));
    let mut later = MenuTable::new();
    draw(&mut later, &menu([command("Pause", Do::Pause)]));
    let other = after.entries()[0].id;
    assert_eq!(later.choice(other), MenuChoice::Nothing, "a menu before");
    let disabled = picture.entries()[0].id;
    draw(&mut table, &menu([command("File", Do::File(9))]));
    assert_eq!(
        table.choice(disabled),
        MenuChoice::Nothing,
        "it left disabled"
    );
    let never = MenuEntryId::from_system(i32::MAX.into()).expect("an id's number");
    assert_eq!(table.choice(never), MenuChoice::Nothing);
    for raw in [0, -1, i64::from(i32::MAX) + 1, i64::MIN] {
        assert_eq!(MenuEntryId::from_system(raw), None, "{raw}");
    }
}

#[test]
fn a_default_command_is_found_in_a_submenu() {
    let mut table = MenuTable::new();
    let open = MenuCommand::new("Open", Do::Open).default_command();
    let picture = draw(
        &mut table,
        &menu([
            command("Pause", Do::Pause),
            MenuEntry::submenu("More", [open.into()]),
        ]),
    );
    let id = picture.default_command().expect("the menu has one");
    assert_eq!(table.choice(id), MenuChoice::Command(Do::Open));
}

#[test]
fn the_oldest_command_is_forgotten_first() {
    let most = u32::try_from(MenuTable::<Do>::REMEMBERED).expect("a small number");
    let mut table = MenuTable::new();
    let first = ids(draw(&mut table, &files([0, 1])).entries());
    draw(&mut table, &files(10..10 + most));
    assert_eq!(table.choice(first[0]), MenuChoice::Command(Do::File(0)));
    // Two left before, and all but one of these: one more than is remembered.
    draw(&mut table, &files([10]));
    assert_eq!(table.choice(first[0]), MenuChoice::Forgotten);
    assert_eq!(table.choice(first[1]), MenuChoice::Command(Do::File(1)));
}

/// A menu may stay open for minutes while a list in it is replaced again and
/// again.
#[test]
fn an_open_menu_keeps_what_it_shows() {
    let most = u32::try_from(MenuTable::<Do>::REMEMBERED).expect("a small number");
    let mut table = MenuTable::new();
    let open = draw(&mut table, &files([1, 2]));
    let shown = ids(open.entries());
    table.opened(&open);
    for round in 1..4 {
        draw(&mut table, &files(round * 1000..round * 1000 + most));
    }
    assert_eq!(table.choice(shown[1]), MenuChoice::Command(Do::File(2)));
    table.closed();
    assert_eq!(table.choice(shown[1]), MenuChoice::Forgotten);
}

/// What an open menu offers can be chosen until it closes, also after the
/// application disabled the command.
#[test]
fn an_open_menu_offers_what_it_showed_enabled() {
    let pause = |is_enabled| {
        let pause = MenuCommand::new("Pause", Do::Pause).enabled(is_enabled);
        menu([pause.into()])
    };
    let mut table = MenuTable::new();
    let open = draw(&mut table, &pause(true));
    let id = open.entries()[0].id;
    table.opened(&open);
    draw(&mut table, &pause(false));
    assert_eq!(table.choice(id), MenuChoice::Command(Do::Pause), "disabled");
    draw(&mut table, &menu([]));
    assert_eq!(table.choice(id), MenuChoice::Command(Do::Pause), "gone");
    table.closed();
    assert_eq!(table.choice(id), MenuChoice::Nothing);
}

/// Of equal commands an open menu means the one it was opened with, until the next
/// is opened or it closes.
#[test]
fn an_open_menu_means_the_command_it_showed() {
    #[derive(Clone, Debug)]
    struct File(u32);
    impl PartialEq for File {
        fn eq(&self, _: &Self) -> bool {
            true
        }
    }
    impl Eq for File {}

    let mut table = MenuTable::new();
    let show = |table: &mut MenuTable<File>, number| {
        let menu = Menu::try_new([MenuCommand::new("notes", File(number)).into()]);
        table
            .draw(&menu.expect("a menu well formed"))
            .expect("ids left")
    };
    let means = |table: &MenuTable<File>, picture: &MenuPicture| match table
        .choice(picture.entries()[0].id)
    {
        MenuChoice::Command(File(number)) => number,
        other => panic!("a command: {other:?}"),
    };
    let open = show(&mut table, 1);
    table.opened(&open);
    assert_eq!(show(&mut table, 2), open, "nothing to draw again");
    show(&mut table, 3);
    assert_eq!(means(&table, &open), 1);
    table.opened(&open);
    assert_eq!(means(&table, &open), 3);
    show(&mut table, 4);
    table.closed();
    assert_eq!(means(&table, &open), 4);
}

/// The application's `Eq` fails in the middle of a change: the table answers for
/// the menu before.
#[test]
fn a_comparison_that_panics_changes_nothing() {
    use std::cell::Cell;
    use std::rc::Rc;

    #[derive(Clone)]
    struct Touchy(u32, Rc<Cell<bool>>);
    impl PartialEq for Touchy {
        fn eq(&self, other: &Self) -> bool {
            assert!(!self.1.get() || self.0 != 2, "asked to fail");
            self.0 == other.0
        }
    }
    impl Eq for Touchy {}

    let fails = Rc::new(Cell::new(false));
    let of = |numbers: &[u32]| {
        Menu::try_new(numbers.iter().map(|&number| {
            MenuCommand::new(format!("{number}"), Touchy(number, Rc::clone(&fails))).into()
        }))
        .expect("a menu well formed")
    };
    let mut table = MenuTable::new();
    let before = ids(table.draw(&of(&[1, 2])).expect("ids left").entries());
    let changed = of(&[1, 3, 2]);
    fails.set(true);
    let failed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        table.draw(&changed).expect("ids left")
    }));
    fails.set(false);
    assert!(failed.is_err(), "the comparison failed");
    let again = ids(table.draw(&of(&[1, 2])).expect("ids left").entries());
    assert_eq!(again, before);
}

/// The bar of a window: its menus with their places, the settings and the
/// quitting apart, and one table that answers for all of it.
#[test]
fn a_bar_is_drawn_by_the_table_of_one_menu() {
    let save = MenuKey::new(Key::character("s"), Modifiers::META);
    let bar = |entries: Vec<MenuEntry<Do>>| {
        let settings = Some(MenuCommand::new("Settings", Do::Pause));
        let file = (BarPlace::File, "File".into(), entries);
        let own = (
            BarPlace::Own,
            "Layer".into(),
            vec![command("New", Do::File(9))],
        );
        MenuBarMenus::try_new(settings, None, [file, own]).expect("well formed")
    };
    let open = MenuCommand::new("Open", Do::Open).key(save.clone());
    let mut table = MenuTable::new();
    let shown = table
        .draw_bar(&bar(vec![open.into(), command("1", Do::File(1))]))
        .expect("ids left");
    assert!(shown.quit.is_none());
    let places: Vec<_> = shown.menus.iter().map(|menu| menu.place).collect();
    assert_eq!(places, [BarPlace::File, BarPlace::Own]);
    assert_eq!(&*shown.menus[1].title, "Layer");
    let file = ids(shown.menus[0].menu.entries());
    let PictureKind::Command { key, .. } = &shown.menus[0].menu.entries()[0].kind else {
        panic!("a command");
    };
    assert_eq!(key.as_ref(), Some(&save));
    let settings = shown.settings.as_ref().expect("given").id;
    assert_eq!(table.choice(settings), MenuChoice::Command(Do::Pause));

    // Open, its entries stay known however often the bar changes.
    table.opened_bar(&shown);
    for number in 10..10 + 2 * u32::try_from(MenuTable::<Do>::REMEMBERED).expect("small") {
        let next = bar(vec![command("Another", Do::File(number))]);
        table.draw_bar(&next).expect("ids left");
    }
    assert_eq!(table.choice(file[0]), MenuChoice::Command(Do::Open));
    assert_eq!(table.choice(file[1]), MenuChoice::Command(Do::File(1)));

    let untitled = (BarPlace::Own, "".into(), vec![command("New", Do::Open)]);
    let refused = MenuBarMenus::try_new(None, None, [untitled]);
    assert_eq!(refused, Err(MenuError::EmptyLabel));
}
