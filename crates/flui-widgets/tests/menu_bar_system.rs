//! The menus of a `MenuBar` where the system has a bar of its own (ADR-0557
//! §3, §4, §6, §8 to §10, §12): what the system is given, and that an entry
//! chosen there acts where the user works.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use flui_interaction::focus::FocusNode;
use flui_platform::TargetPlatform;
use flui_platform::input::keyboard::{Key, Modifiers, NamedKey};
use flui_platform::menu::{BarPlace, MenuEntryId, MenuKey, MenuMark, PictureEntry, PictureKind};
use flui_protocol::locator::Locator;
use flui_protocol::wire::Role;
use flui_testing::fixture::SharedSignal;
use flui_testing::scenario::{Find, TestWindow, Tester, WindowSpec, find};
use flui_view::BoxedView;
use flui_view::environment::PlatformConvention;
use flui_view::prelude::*;
use flui_widgets::{
    Action, ActionOutcome, Actions, CallbackAction, Column, Focus, GestureCommand, Intent, MenuBar,
    MenuEntry, RawButton, SingleActivator, SizedBox, Text, WidgetsApp,
};

#[derive(Clone, Copy, Debug)]
struct Save;
impl Intent for Save {}

#[derive(Clone, Copy, Debug)]
struct Wrap;
impl Intent for Wrap {}

#[derive(Clone, Copy, Debug)]
struct Configure;
impl Intent for Configure {}

#[derive(Clone, Copy, Debug)]
struct Quit;
impl Intent for Quit {}

#[derive(Clone, Copy, Debug)]
struct Open(&'static str);
impl Intent for Open {}

/// Saves where there is something to save.
struct SaveIfAny<F> {
    can_save: Rc<Cell<bool>>,
    saved: F,
}

impl<F: Fn() + 'static> Action<Save> for SaveIfAny<F> {
    fn is_enabled(&self, _intent: &Save) -> bool {
        self.can_save.get()
    }

    fn invoke(&self, _ctx: &mut EventContext<'_>, _intent: &Save) -> ActionOutcome {
        (self.saved)();
        ActionOutcome::Performed
    }
}

/// What the window shows and which menus it has.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Shows {
    Both,
    LeftAlone,
    MoreMenus,
    NoBar,
    /// A menu with a file named "notes", which is this one.
    Recent(&'static str),
}

type Log = Rc<RefCell<Vec<&'static str>>>;

struct Live {
    t: Tester,
    log: Log,
    shows: SharedSignal<Shows>,
    /// Whether the left pane can save.
    can_save: Rc<Cell<bool>>,
}

/// The window: two panes that save each their own, under a bar.
#[derive(Clone, StatefulView)]
struct Window {
    log: Log,
    shows: SharedSignal<Shows>,
    can_save: Rc<Cell<bool>>,
    /// The node the right pane takes the focus by, where the application keeps it.
    right: Option<Rc<FocusNode>>,
}

struct WindowState(Signal<Shows>);

impl StatefulView for Window {
    type State = WindowState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        WindowState(self.shows.bind(ctx))
    }
}

impl ViewState<Window> for WindowState {
    fn build(&self, view: &Window, ctx: &dyn BuildContext) -> impl IntoView {
        let shows = self.0.get(ctx);
        let writes = |word: &'static str| {
            let log = Rc::clone(&view.log);
            move || log.borrow_mut().push(word)
        };
        let pane = |name: &'static str, word, can_save: Rc<Cell<bool>>, node| {
            let saved = writes(word);
            let content = match node {
                Some(node) => Focus::new(Text::new(name)).focus_node(node).boxed(),
                None => RawButton::new(Text::new(name))
                    .on_pressed(|_ctx| {})
                    .boxed(),
            };
            Actions::new(SizedBox::new(120.0, 40.0).child(content))
                .action(SaveIfAny { can_save, saved })
                .boxed()
        };
        let can_save = Rc::clone(&view.can_save);
        let mut panes = vec![pane("Left", "left saved", can_save, None)];
        if shows != Shows::LeftAlone {
            let can_save = Rc::new(Cell::new(true));
            panes.push(pane("Right", "right saved", can_save, view.right.clone()));
        }
        let content = Column::new(panes).boxed();
        if shows == Shows::NoBar {
            return content;
        }
        let log = Rc::clone(&view.log);
        let opens = CallbackAction::new(move |_ctx, open: &Open| log.borrow_mut().push(open.0));
        let bar = bar(content, shows, writes("quit"), writes("configured"));
        Actions::new(bar).action(opens).boxed()
    }
}

fn bar(
    content: BoxedView,
    shows: Shows,
    quit: impl Fn() + 'static,
    configured: impl Fn() + 'static,
) -> BoxedView {
    let command = |key: &str| SingleActivator::character(key);
    let export = MenuEntry::submenu("Export", [GestureCommand::new("CSV", Wrap).into()]);
    let mut bar = MenuBar::new(content)
        .file([
            MenuEntry::separator(),
            GestureCommand::new("Save", Save)
                .command_key(command("s").shift())
                .into(),
            MenuEntry::separator(),
            MenuEntry::separator(),
            export,
            MenuEntry::submenu("Nothing", []),
            MenuEntry::separator(),
        ])
        .view([GestureCommand::new("Wrap lines", Wrap).checked(true).into()])
        .help([GestureCommand::new("About", Wrap)
            .key(SingleActivator::named(NamedKey::F1))
            .into()])
        .settings(GestureCommand::new("Settings…", Configure).command_key(command(",")))
        .quit(GestureCommand::new("Quit", Quit).command_key(command("q")));
    if shows == Shows::MoreMenus {
        bar = bar.menu("Tools", [GestureCommand::new("Tidy", Wrap).into()]);
    }
    if let Shows::Recent(file) = shows {
        bar = bar.menu("Recent", [GestureCommand::new("notes", Open(file)).into()]);
    }
    Actions::new(bar)
        .action(CallbackAction::new(move |_ctx, _: &Quit| quit()))
        .action(CallbackAction::new(move |_ctx, _: &Configure| configured()))
        .boxed()
}

fn mount() -> Live {
    mount_with(None)
}

fn mount_with(right: Option<Rc<FocusNode>>) -> Live {
    let log: Log = Rc::default();
    let shows = SharedSignal::new(Shows::Both);
    let can_save = Rc::new(Cell::new(true));
    let app = WidgetsApp::new(Window {
        log: Rc::clone(&log),
        shows: shows.clone(),
        can_save: Rc::clone(&can_save),
        right,
    });
    let app = PlatformConvention::new(TargetPlatform::MacOS, app);
    let window = TestWindow::new(WindowSpec::new(500, 300)).system_menu_bar();
    let mut live = Live {
        t: Tester::mount_in(app, window),
        log,
        shows,
        can_save,
    };
    live.settle();
    live
}

impl Live {
    fn settle(&mut self) {
        for _ in 0..4 {
            self.t.pump_for(Duration::from_millis(16));
        }
    }

    fn show(&mut self, shows: Shows) {
        self.shows.set(shows);
        self.settle();
    }

    fn press(&mut self, keys: &[&str]) {
        self.t.press_keys(keys);
        self.settle();
    }

    fn log(&self) -> Vec<&'static str> {
        std::mem::take(&mut *self.log.borrow_mut())
    }

    /// The id of the entry that says `label`, at the top of a menu.
    fn id(&mut self, label: &str) -> MenuEntryId {
        let bar = self.t.platform().menu_bar().expect("menus in the bar");
        let menus = bar.menus.iter().flat_map(|menu| menu.menu.entries());
        let mut entries = bar.settings.iter().chain(&bar.quit).chain(menus);
        let entry = entries.find(|entry| said(entry) == label);
        entry.expect("the entry is there").id
    }

    fn choose(&mut self, id: MenuEntryId) {
        self.t.platform().choose_menu_entry(id);
        self.settle();
    }

    /// Whether the menu shows `id` as one that can be chosen.
    fn offers(&mut self, id: MenuEntryId) -> bool {
        self.t.platform().is_menu_entry_enabled(id)
    }
}

/// What `entry` says, "-" for a line.
fn said(entry: &PictureEntry) -> String {
    match &entry.kind {
        PictureKind::Command { label, .. } | PictureKind::Submenu { label, .. } => {
            label.to_string()
        }
        PictureKind::Separator => "-".to_owned(),
    }
}

/// The system is given the menus with their places, marks and keys, the
/// settings and the quitting apart, and the window has no strip.
#[test]
fn the_system_is_given_the_menus() {
    let mut live = mount();
    let bar = live.t.platform().menu_bar().expect("menus in the bar");
    let menus: Vec<_> = bar
        .menus
        .iter()
        .map(|menu| {
            let entries: Vec<_> = menu.menu.entries().iter().map(said).collect();
            (menu.place, menu.title.to_string(), entries.join(" "))
        })
        .collect();
    let menu = |place, title: &str, entries: &str| (place, title.to_owned(), entries.to_owned());
    assert_eq!(
        menus,
        [
            menu(BarPlace::File, "File", "Save - Export"),
            menu(BarPlace::View, "View", "Wrap lines"),
            menu(BarPlace::Help, "Help", "About"),
        ]
    );
    let shown = |entry: &PictureEntry| match &entry.kind {
        PictureKind::Command { key, mark, .. } => (key.clone(), *mark),
        _ => (None, None),
    };
    let key = |key: Key, held| Some(MenuKey::new(key, held));
    let first = |menu: usize| shown(&bar.menus[menu].menu.entries()[0]);
    let save = key(Key::character("s"), Modifiers::META | Modifiers::SHIFT);
    assert_eq!(first(0), (save, None));
    assert_eq!(first(1), (None, Some(MenuMark::Check(true))));
    let about = key(Key::Named(NamedKey::F1), Modifiers::NONE);
    assert_eq!(first(2), (about, None), "a key goes with its own command");
    let single =
        |entry: &Option<PictureEntry>| entry.as_ref().map(|entry| (said(entry), shown(entry).0));
    let command = |letter: &str| key(Key::character(letter), Modifiers::META);
    assert_eq!(
        single(&bar.settings),
        Some(("Settings…".to_owned(), command(",")))
    );
    assert_eq!(single(&bar.quit), Some(("Quit".to_owned(), command("q"))));

    let strip = Find::from_locator(Locator::role(Role::MenuItem)).all();
    assert_eq!(live.t.find_all(&strip).len(), 0, "no title in the window");
    assert!(live.t.rect(&find::button("Left")).y < 1.0, "nor its room");
    live.t.finish();
}

/// An entry and its key both act in the pane that has the focus, once.
#[test]
fn a_chosen_entry_acts_where_the_user_works() {
    let mut live = mount();
    let save = live.id("Save");
    live.t.platform().open_menu_bar();
    assert!(!live.offers(save), "nothing has the focus");
    live.choose(save);
    assert_eq!(live.log(), [""; 0]);

    live.press(&["Tab"]);
    live.t.platform().open_menu_bar();
    assert!(live.offers(save));
    live.choose(save);
    assert_eq!(live.log(), ["left saved"]);
    live.press(&["Meta+Shift+s"]);
    assert_eq!(live.log(), ["left saved"]);

    live.press(&["Tab"]);
    live.t.platform().open_menu_bar();
    live.choose(save);
    let quit = live.id("Quit");
    live.choose(quit);
    let settings = live.id("Settings…");
    live.choose(settings);
    assert_eq!(live.log(), ["right saved", "quit", "configured"]);
    live.t.finish();
}

/// Whether an entry can be chosen is what its action says as the menu opens,
/// with no build between, and an entry that is off performs nothing.
#[test]
fn an_entry_is_asked_as_its_menu_opens() {
    let mut live = mount();
    live.press(&["Tab"]);
    let save = live.id("Save");
    live.t.platform().open_menu_bar();
    assert!(live.offers(save));
    live.can_save.set(false);
    assert!(!live.offers(save));
    live.choose(save);
    assert_eq!(live.log(), [""; 0]);
    live.can_save.set(true);
    assert!(live.offers(save));
    live.t.finish();
}

/// The pane the user worked in went away while the menu was open: its entry
/// performs nothing, though another pane could save, and though the application
/// keeps the pane's focus node.
#[test]
fn an_entry_whose_widget_is_gone_performs_nothing() {
    for right in [None, Some(FocusNode::with_debug_label("right"))] {
        let mut live = mount_with(right);
        live.press(&["Tab", "Tab"]);
        let save = live.id("Save");
        live.t.platform().open_menu_bar();
        assert!(live.offers(save));
        live.show(Shows::LeftAlone);
        live.press(&["Tab"]);
        assert!(!live.offers(save));
        live.choose(save);
        assert_eq!(live.log(), [""; 0]);

        live.t.platform().open_menu_bar();
        live.choose(save);
        assert_eq!(
            live.log(),
            ["left saved"],
            "the next menu is for the next pane"
        );
        live.t.finish();
    }
}

/// Another file of the same name took the place of the one in the open menu: the
/// one the user saw is opened, and the other once the choice was made.
#[test]
fn a_choice_means_what_the_open_menu_showed() {
    let mut live = mount();
    live.show(Shows::Recent("a/notes"));
    let notes = live.id("notes");
    live.t.platform().open_menu_bar();
    live.show(Shows::Recent("b/notes"));
    assert_eq!(live.id("notes"), notes);
    live.choose(notes);
    assert_eq!(live.log(), ["a/notes"]);
    live.choose(notes);
    assert_eq!(live.log(), ["b/notes"], "that menu is gone");
    live.t.platform().open_menu_bar();
    live.choose(notes);
    assert_eq!(live.log(), ["b/notes"]);
    live.t.finish();
}

/// The menus change in the bar as they do in the application, an entry that
/// stays keeps its id, and they leave the bar with the widget. An entry chosen
/// in a menu that is gone performs nothing.
#[test]
fn the_bar_follows_the_application() {
    let mut live = mount();
    live.press(&["Tab"]);
    let save = live.id("Save");
    live.show(Shows::MoreMenus);
    let bar = live.t.platform().menu_bar().expect("menus in the bar");
    let places: Vec<_> = bar.menus.iter().map(|menu| menu.place).collect();
    assert_eq!(
        places,
        [
            BarPlace::File,
            BarPlace::View,
            BarPlace::Own,
            BarPlace::Help
        ]
    );
    assert_eq!(live.id("Save"), save);

    live.show(Shows::NoBar);
    assert_eq!(live.t.platform().menu_bar(), None);
    assert!(!live.offers(save));
    live.choose(save);
    assert_eq!(live.log(), [""; 0]);
    live.t.finish();
}

/// The keys that work a strip in the window are the application's here.
#[test]
fn no_key_goes_to_a_strip_that_is_not_there() {
    let mut live = mount();
    live.press(&["Tab"]);
    live.press(&["F10", "Alt+f"]);
    live.press(&["Meta+Shift+s"]);
    assert_eq!(live.log(), ["left saved"], "the focus stayed");
    live.t.finish();
}
