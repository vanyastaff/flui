//! The icons' thread over a scripted shell, and what the real one is given.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use flui_platform::menu::{Menu, MenuCommand, MenuEntry, MenuEntryId, MenuPicture, MenuTable};
use flui_platform::{IconImage, WindowIcon};
use windows::Win32::UI::WindowsAndMessaging::{
    GMDI_USEDISABLED, GetMenuDefaultItem, GetMenuItemCount, GetMenuItemInfoW, GetMenuStringW,
    IsWindow, MENUITEMINFOW, MF_BYPOSITION, MFS_CHECKED, MFS_DISABLED, MFT_RADIOCHECK,
    MFT_SEPARATOR, MIIM_FTYPE, MIIM_ID, MIIM_STATE, MIIM_SUBMENU, SendMessageW, WM_CLOSE,
    WM_DESTROY,
};

use super::shelf::{Look, Next, Point, Shelf, Shell};
use super::wanted::{IconNumber, WantedIcons};
use super::{Popup, StatusThread, WindowsStatusArea, menu_text, point_of, shown_text, size_u32};
use crate::status_icon::{
    ChoiceReport, Presence, StatusArea as _, StatusDrawing, StatusFeed, StatusIconId, StatusPicture,
};

const HERE: Point = Point { x: 10, y: 20 };
const DOUBLE: Duration = Duration::from_millis(500);

/// A shell that keeps what it is given.
#[derive(Default)]
struct Script {
    /// The text of each icon on the area.
    icons: BTreeMap<u16, String>,
    is_away: bool,
    side: u16,
    /// What is done while a menu is open, and what is chosen then.
    menus: Vec<OpenMenu>,
    said: Vec<String>,
}

type OpenMenu = Box<dyn FnOnce(&MenuPicture) -> Option<MenuEntryId>>;

#[derive(Clone, Default)]
struct Scripted(Rc<RefCell<Script>>);

impl Scripted {
    fn say(&self, what: impl Into<String>) {
        self.0.borrow_mut().said.push(what.into());
    }

    fn said(&self) -> Vec<String> {
        std::mem::take(&mut self.0.borrow_mut().said)
    }
}

impl Shell for Scripted {
    type Image = u16;

    fn look(&self) -> Look {
        Look {
            side: self.0.borrow().side,
            ink: [0; 3],
        }
    }

    fn image(&self, _picture: &StatusPicture, look: Look) -> Result<u16, i32> {
        Ok(look.side)
    }

    fn add(&self, icon: IconNumber, image: &u16, text: &str) -> bool {
        self.say(format!("add {text} {image}"));
        let mut script = self.0.borrow_mut();
        if !script.is_away {
            script.icons.insert(icon.get(), text.to_owned());
        }
        !script.is_away
    }

    fn change(&self, icon: IconNumber, image: &u16, text: &str) -> bool {
        self.say(format!("change {text} {image}"));
        let mut script = self.0.borrow_mut();
        let is_there = !script.is_away && script.icons.contains_key(&icon.get());
        if is_there {
            script.icons.insert(icon.get(), text.to_owned());
        }
        is_there
    }

    fn remove(&self, icon: IconNumber) {
        self.say("remove");
        self.0.borrow_mut().icons.remove(&icon.get());
    }

    fn choose(
        &self,
        _icon: IconNumber,
        _at: Point,
        menu: &MenuPicture,
    ) -> Result<Option<MenuEntryId>, i32> {
        self.say("open");
        let open = self.0.borrow_mut().menus.pop();
        Ok(open.and_then(|open| open(menu)))
    }

    fn close_menu(&self) {
        self.say("close");
    }

    fn come_forward(&self) {
        self.say("forward");
    }

    fn double_press(&self) -> Duration {
        DOUBLE
    }

    fn try_again_in(&self, wait: Duration) {
        self.say(format!("again in {}", wait.as_secs()));
    }
}

/// The icons of an application and the shell they are shown to.
struct Run {
    script: Scripted,
    wanted_icons: Arc<WantedIcons<()>>,
    shelf: Rc<Shelf<Scripted, ()>>,
}

impl Run {
    fn new() -> Self {
        let script = Scripted::default();
        script.0.borrow_mut().side = 16;
        let wanted_icons = Arc::new(WantedIcons::new());
        let shelf = Rc::new(Shelf::new(script.clone(), Arc::clone(&wanted_icons)));
        wanted_icons.listen(());
        Self {
            script,
            wanted_icons,
            shelf,
        }
    }

    fn follow(&self) {
        assert_eq!(self.shelf.follow(), Next::Listen);
    }

    fn show(&self, name: &str, drawing: StatusDrawing) -> (IconNumber, StatusFeed) {
        let feed = StatusFeed::for_test();
        let id = StatusIconId::try_new(name).expect("a name");
        let (number, _) = (self.wanted_icons.add(&id, drawing, feed.clone())).expect("wanted");
        self.follow();
        (number, feed)
    }
}

fn drawing(text: &str, menu: MenuPicture) -> StatusDrawing {
    let image = IconImage::try_new(1, [1, 2, 3, 4].as_slice()).expect("a pixel");
    let icon = WindowIcon::try_new([image]).expect("an icon");
    StatusDrawing {
        picture: StatusPicture::colored(icon),
        text: text.into(),
        menu,
    }
}

fn menu(entries: impl IntoIterator<Item = MenuEntry<u8>>) -> MenuPicture {
    let menu = Menu::try_new(entries).expect("a menu");
    MenuTable::new().draw(&menu).expect("ids")
}

fn plain() -> MenuPicture {
    menu([MenuCommand::new("Quit", 1).into()])
}

fn with_default() -> MenuPicture {
    menu([MenuCommand::new("Open", 1).default_command().into()])
}

fn chosen(feed: &StatusFeed) -> Vec<MenuEntryId> {
    (feed.take().0.into_iter())
        .filter_map(|choice_report| match choice_report {
            ChoiceReport::Chosen { id, .. } => Some(id),
            ChoiceReport::Missed(_) => None,
        })
        .collect()
}

#[test]
fn an_icon_changed_many_times_before_it_is_drawn_is_drawn_once() {
    let run = Run::new();
    let (number, feed) = run.show("app", drawing("one", plain()));
    assert_eq!(run.script.said(), ["add one 16"]);
    assert_eq!(feed.take_presence(), Some(Presence::Shown));
    assert_eq!(
        run.wanted_icons.redraw(number, drawing("two", plain())),
        Some(())
    );
    let again = run.wanted_icons.redraw(number, drawing("three", plain()));
    assert_eq!(again, None, "the thread knows already");
    run.follow();
    assert_eq!(run.script.said(), ["change three 16"]);
    assert_eq!(feed.take_presence(), None, "it is where it was");
    run.follow();
    assert_eq!(run.script.said(), [""; 0]);
}

/// The next icon of the same name takes the number over before the thread looked.
#[test]
fn an_icon_shown_again_at_once_stays_on_the_taskbar_and_tells_the_new_item() {
    let run = Run::new();
    let (number, first) = run.show("app", drawing("one", plain()));
    run.script.said();
    assert_eq!(first.take_presence(), Some(Presence::Shown));
    run.wanted_icons.remove(number);
    let (again, second) = run.show("app", drawing("two", with_default()));
    assert_eq!(
        again, number,
        "the user's place for it is kept by the number"
    );
    assert_eq!(run.script.said(), ["change two 16"]);
    assert_eq!(second.take_presence(), Some(Presence::Shown));
    run.shelf.pressed(number, HERE, Instant::now());
    assert_eq!((chosen(&first).len(), chosen(&second).len()), (0, 1));
}

#[test]
fn two_names_have_two_numbers() {
    let run = Run::new();
    let (first, _) = run.show("a", drawing("a", plain()));
    let (second, _) = run.show("b", drawing("b", plain()));
    assert_ne!(first, second);
    assert_eq!(run.script.0.borrow().icons.len(), 2);
}

#[test]
fn icons_go_as_the_application_is_done_with_them() {
    let run = Run::new();
    run.show("app", drawing("one", plain()));
    run.script.said();
    run.wanted_icons.finish();
    assert_eq!(run.shelf.follow(), Next::End);
    assert_eq!(run.script.said(), ["remove"]);
}

#[test]
fn a_taskbar_that_starts_again_gets_the_icons_and_one_that_is_away_is_told() {
    let run = Run::new();
    let (_, feed) = run.show("app", drawing("one", plain()));
    feed.take_presence();
    run.script.said();
    {
        let mut script = run.script.0.borrow_mut();
        script.icons.clear();
        script.side = 32;
    }
    run.shelf.area_began();
    assert_eq!(run.script.said(), ["add one 32"], "at the new scale");
    assert_eq!(feed.take_presence(), None);
    run.script.0.borrow_mut().is_away = true;
    run.shelf.area_began();
    assert_eq!(feed.take_presence(), Some(Presence::Absent));
}

/// Windows says that a taskbar started, not that a busy one has time again.
#[test]
fn an_icon_the_shell_did_not_take_is_tried_again_ever_later_and_not_for_ever() {
    let run = Run::new();
    run.script.0.borrow_mut().is_away = true;
    let (_, feed) = run.show("app", drawing("one", plain()));
    assert_eq!(feed.take_presence(), Some(Presence::Absent));
    assert_eq!(run.script.said(), ["add one 16", "again in 1"]);
    for wait in [2, 4, 8, 16, 32] {
        run.shelf.try_again();
        let expected = ["add one 16".to_owned(), format!("again in {wait}")];
        assert_eq!(run.script.said(), expected);
    }
    run.shelf.try_again();
    assert_eq!(
        run.script.said(),
        ["add one 16"],
        "a taskbar that starts tells"
    );
    run.script.0.borrow_mut().is_away = false;
    run.shelf.area_began();
    assert_eq!(feed.take_presence(), Some(Presence::Shown));
    run.script.said();
    run.shelf.try_again();
    assert_eq!(run.script.said(), [""; 0], "it is there");
}

#[test]
fn an_icon_is_drawn_again_only_where_the_taskbar_looks_different() {
    let run = Run::new();
    run.show("app", drawing("one", plain()));
    run.script.said();
    run.shelf.look_changed();
    assert_eq!(run.script.said(), [""; 0]);
    run.script.0.borrow_mut().side = 24;
    run.shelf.look_changed();
    assert_eq!(run.script.said(), ["change one 24"]);
}

/// Windows tells the second press of a double click, and Enter twice.
#[test]
fn a_double_press_is_one_command() {
    let run = Run::new();
    let menu = with_default();
    let command = menu.default_command().expect("a default command");
    let (number, feed) = run.show("app", drawing("one", menu));
    run.script.said();
    let start = Instant::now();
    run.shelf.pressed(number, HERE, start);
    run.shelf.pressed(number, HERE, start + DOUBLE / 2);
    assert_eq!(chosen(&feed), [command]);
    assert_eq!(
        run.script.said(),
        ["forward"],
        "before the application hears"
    );
    run.shelf.pressed(number, HERE, start + DOUBLE);
    assert_eq!(chosen(&feed), [command]);
}

#[test]
fn a_press_opens_the_menu_where_no_command_is_the_default() {
    let run = Run::new();
    let (number, feed) = run.show("app", drawing("one", plain()));
    let heard = feed.clone();
    let pick: OpenMenu = Box::new(move |menu| {
        assert_eq!(heard.take().1.as_ref(), Some(menu));
        Some(menu.entries()[0].id)
    });
    run.script.0.borrow_mut().menus.push(pick);
    run.shelf.pressed(number, HERE, Instant::now());
    assert_eq!(chosen(&feed).len(), 1);
    assert_eq!(feed.take().1, None, "closed");
}

/// A menu runs the thread's messages, so all the rest goes on under it.
#[test]
fn an_icon_changes_and_goes_under_its_open_menu() {
    let run = Run::new();
    let (number, feed) = run.show("app", drawing("one", plain()));
    run.script.said();
    let (shelf, wanted_icons) = (Rc::clone(&run.shelf), Arc::clone(&run.wanted_icons));
    let script = run.script.clone();
    let pick: OpenMenu = Box::new(move |menu| {
        wanted_icons.redraw(number, drawing("two", plain()));
        assert_eq!(shelf.follow(), Next::Listen);
        assert_eq!(script.said(), ["open", "change two 16"]);
        wanted_icons.remove(number);
        assert_eq!(shelf.follow(), Next::Listen);
        assert_eq!(script.said(), ["remove", "close"]);
        Some(menu.entries()[0].id)
    });
    run.script.0.borrow_mut().menus.push(pick);
    run.shelf.menu_asked(number, HERE);
    assert_eq!(feed.take().1, None);
}

/// The next icon of the name comes before the thread saw the first one go: the menu
/// of the first closes all the same.
#[test]
fn an_icon_shown_again_under_an_open_menu_closes_it() {
    let run = Run::new();
    let (number, _first) = run.show("app", drawing("one", plain()));
    run.script.said();
    let (shelf, wanted_icons) = (Rc::clone(&run.shelf), Arc::clone(&run.wanted_icons));
    let script = run.script.clone();
    let pick: OpenMenu = Box::new(move |_| {
        wanted_icons.remove(number);
        let id = StatusIconId::from_static("app");
        let shown = wanted_icons.add(&id, drawing("two", plain()), StatusFeed::for_test());
        assert_eq!(shown.expect("the thread runs").0, number);
        assert_eq!(shelf.follow(), Next::Listen);
        assert_eq!(script.said(), ["open", "close", "change two 16"]);
        None
    });
    run.script.0.borrow_mut().menus.push(pick);
    run.shelf.menu_asked(number, HERE);
}

#[test]
fn a_menu_asked_for_under_an_open_one_follows_it() {
    let run = Run::new();
    let (first, _) = run.show("a", drawing("a", plain()));
    let (second, feed) = run.show("b", drawing("b", plain()));
    run.script.said();
    let shelf = Rc::clone(&run.shelf);
    let under: OpenMenu = Box::new(move |_| {
        shelf.menu_asked(second, HERE);
        None
    });
    let pick: OpenMenu = Box::new(|menu| Some(menu.entries()[0].id));
    run.script.0.borrow_mut().menus.extend([pick, under]);
    run.shelf.menu_asked(first, HERE);
    assert_eq!(run.script.said(), ["open", "close", "open"]);
    assert_eq!(chosen(&feed).len(), 1);
}

#[test]
fn a_label_is_plain_text_and_a_long_text_is_cut_between_characters() {
    let text = |units: &[u16]| String::from_utf16(units).expect("whole characters");
    assert_eq!(text(&menu_text("Cut & paste\tCtrl")), "Cut && paste Ctrl\0");
    let long = shown_text(&format!("{}\u{1F600}", "a".repeat(126)));
    assert_eq!(text(&long[..126]), "a".repeat(126));
    assert_eq!(long[126..], [0, 0], "the emoji needs two units and has one");
    assert_eq!(shown_text(&"b".repeat(127))[126..], [u16::from(b'b'), 0]);
}

#[test]
fn a_press_left_of_the_first_screen_has_a_negative_place() {
    let packed = windows::Win32::Foundation::WPARAM(0x0010_FFF0);
    assert_eq!(point_of(packed), Point { x: -16, y: 16 });
}

/// `taskkill` and an installer ask each window of a process to close. The icons stay:
/// the application says when they go. A window destroyed all the same ends each icon,
/// so the application knows.
#[test]
fn the_icons_window_is_not_closed_by_others_and_its_end_is_told() {
    let thread = Rc::new(StatusThread::default());
    let area = WindowsStatusArea::new(Rc::clone(&thread));
    let feed = StatusFeed::for_test();
    let id = StatusIconId::try_new("app").expect("a name");
    let hold = area.show(&id, drawing("one", plain()), feed.clone());
    let _hold = hold.expect("the thread starts");
    let within = |what: &str, is_so: &dyn Fn() -> bool| {
        let end = Instant::now() + Duration::from_secs(20);
        while !is_so() {
            assert!(Instant::now() < end, "timed out: {what}");
            #[expect(
                clippy::disallowed_methods,
                reason = "ADR-0634: the icons' own thread makes its window and tells nobody"
            )]
            std::thread::sleep(Duration::from_millis(5));
        }
    };
    within("a window", &|| thread.wanted_icons.window().is_some());
    let window = thread.wanted_icons.window().expect("listening").window();
    let send = |message| {
        // SAFETY: a message without a pointer, to a window of this process.
        unsafe { SendMessageW(window, message, None, None) };
    };
    send(WM_CLOSE);
    // SAFETY: a plain question about a window.
    assert!(unsafe { IsWindow(Some(window)) }.as_bool(), "it stays");
    assert_eq!(feed.ended(), None);
    send(WM_DESTROY);
    within("the end is told", &|| feed.ended().is_some());
}

/// The menu Windows shows, asked of Windows.
#[test]
fn the_real_menu_has_the_entries_marks_and_default_of_the_picture() {
    let picture = menu([
        MenuCommand::new("Open", 1).default_command().into(),
        MenuCommand::new("Sync & go", 2).checked(true).into(),
        MenuCommand::new("Never", 3).enabled(false).into(),
        MenuEntry::Separator,
        MenuEntry::submenu("Speed", [MenuCommand::new("Fast", 4).radio(true).into()]),
    ]);
    let popup = Popup::of(picture.entries()).expect("a menu");
    // SAFETY: this thread's menu, alive to the end of the test.
    assert_eq!(unsafe { GetMenuItemCount(Some(popup.0)) }, 5);
    let item = |menu, place| {
        let mut item = MENUITEMINFOW {
            cbSize: size_u32::<MENUITEMINFOW>(),
            fMask: MIIM_FTYPE | MIIM_ID | MIIM_STATE | MIIM_SUBMENU,
            ..Default::default()
        };
        // SAFETY: as above; `item` states its size and what is asked.
        unsafe { GetMenuItemInfoW(menu, place, true, &raw mut item) }.expect("an entry");
        item
    };
    let id = |place: usize| picture.entries()[place].id.get().get();
    assert_eq!(item(popup.0, 0).wID, id(0));
    // SAFETY: as above.
    let default = unsafe { GetMenuDefaultItem(popup.0, 0, GMDI_USEDISABLED) };
    assert_eq!(default, id(0));
    assert_eq!(item(popup.0, 1).fState & MFS_CHECKED, MFS_CHECKED);
    let mut label = [0; 32];
    // SAFETY: as above; the text goes to a live local.
    let length = unsafe { GetMenuStringW(popup.0, 1, Some(&mut label), MF_BYPOSITION) };
    let length = usize::try_from(length).expect("a length");
    assert_eq!(String::from_utf16_lossy(&label[..length]), "Sync && go");
    assert_eq!(item(popup.0, 2).fState & MFS_DISABLED, MFS_DISABLED);
    assert_eq!(item(popup.0, 3).fType & MFT_SEPARATOR, MFT_SEPARATOR);
    let inner = item(item(popup.0, 4).hSubMenu, 0);
    assert_eq!(inner.fType & MFT_RADIOCHECK, MFT_RADIOCHECK);
}
