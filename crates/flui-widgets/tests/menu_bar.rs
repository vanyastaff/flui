//! The strip of a `MenuBar` (ADR-0557 §2 to §6, §13): where its titles and
//! entries stand, that an entry and its key act where the user works, and how
//! the strip is worked by the pointer and by the keyboard.

use std::cell::{Cell, RefCell};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::rc::Rc;
use std::time::Duration;

use flui_foundation::TextDirection;
use flui_interaction::focus::FocusNode;
use flui_platform::TargetPlatform;
use flui_platform::input::keyboard::NamedKey;
use flui_protocol::geometry::LogicalPoint;
use flui_protocol::locator::{Locator, StateFilter};
use flui_protocol::wire::{ActionName, Role};
use flui_testing::scenario::gesture::{Gesture, Keys, Pointer, Wheel, tap_at};
use flui_testing::scenario::{Find, HeldPointer, TestWindow, Tester, WindowSpec, find};
use flui_testing::widgets::SharedSignal;
use flui_view::BoxedView;
use flui_view::environment::PlatformConvention;
use flui_view::prelude::*;
use flui_widgets::{
    Actions, CallbackAction, Column, CopySelectionTextIntent, Directionality, EditableText,
    Expanded, Focus, GestureCommand, Intent, MenuAnchor, MenuBar, MenuEntry, PageHandle, PopScope,
    RawButton, SingleActivator, SizedBox, Text, TextEditingController, WidgetsApp,
};

#[derive(Clone, Copy, Debug)]
struct Save;
impl Intent for Save {}

#[derive(Clone, Copy, Debug)]
struct Undo;
impl Intent for Undo {}

#[derive(Clone, Copy, Debug)]
struct Quit;
impl Intent for Quit {}

type Log = Rc<RefCell<Vec<&'static str>>>;

struct Live {
    t: Tester,
    log: Log,
    right_shown: SharedSignal<bool>,
}

/// Two panes that save each their own, below a bar with File, Edit and Tools.
fn mount(direction: TextDirection) -> Live {
    mount_on(TargetPlatform::Linux, direction)
}

fn mount_on(platform: TargetPlatform, direction: TextDirection) -> Live {
    let log: Log = Rc::default();
    let right_shown = SharedSignal::new(true);
    let command = |key: &str| SingleActivator::character(key);
    let write = |word: &'static str| {
        let log = Rc::clone(&log);
        move || log.borrow_mut().push(word)
    };
    let pane = |name: &'static str, word| {
        let saved = write(word);
        Actions::new(
            SizedBox::new(120.0, 40.0).child(RawButton::new(Text::new(name)).on_pressed(|_ctx| {})),
        )
        .action(CallbackAction::new(move |_ctx, _: &Save| saved()))
        .boxed()
    };
    let panes = Panes {
        shown: right_shown.clone(),
        left: pane("Left", "left saved"),
        right: pane("Right", "right saved"),
    };
    let bar = move |pages: BoxedView| {
        MenuBar::new(pages)
            .file([GestureCommand::new("Save", Save)
                .command_key(command("s"))
                .into()])
            .quit(GestureCommand::new("Quit", Quit).command_key(command("q")))
            .edit([
                GestureCommand::new("Undo", Undo)
                    .command_key(command("z"))
                    .into(),
                MenuEntry::separator(),
                GestureCommand::new("Undo all", Undo).into(),
            ])
            .view([MenuEntry::separator()])
            // Save has the key first.
            .menu(
                "Tools",
                [GestureCommand::new("Quit now", Quit)
                    .command_key(command("s"))
                    .into()],
            )
            .help([GestureCommand::new("About", Undo)
                .key(SingleActivator::named(NamedKey::F1))
                .into()])
    };
    let (undone, quit) = (write("undone"), write("quit"));
    let app = WidgetsApp::new(panes).builder(move |_ctx, pages| {
        let (undone, quit) = (undone.clone(), quit.clone());
        Directionality::new(
            direction,
            Actions::new(bar(pages.expect("the application has pages")))
                .action(CallbackAction::new(move |_ctx, _: &Undo| undone()))
                .action(CallbackAction::new(move |_ctx, _: &Quit| quit())),
        )
        .boxed()
    });
    live(PlatformConvention::new(platform, app), log, right_shown)
}

fn live(app: impl IntoView, log: Log, right_shown: SharedSignal<bool>) -> Live {
    let mut live = Live {
        t: Tester::mount_in(app, TestWindow::new(WindowSpec::new(500, 300))),
        log,
        right_shown,
    };
    live.settle();
    live
}

type Build = Rc<dyn Fn(&dyn BuildContext, u32) -> BoxedView>;

/// The page of an application, which a test builds anew.
#[derive(Clone, StatefulView)]
struct Rebuilt {
    built: SharedSignal<u32>,
    build: Build,
}

struct RebuiltState(Signal<u32>);

impl StatefulView for Rebuilt {
    type State = RebuiltState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        RebuiltState(self.built.bind(ctx))
    }
}

impl ViewState<Rebuilt> for RebuiltState {
    fn build(&self, view: &Rebuilt, ctx: &dyn BuildContext) -> impl IntoView {
        (view.build)(ctx, self.0.get(ctx))
    }
}

#[derive(Clone, StatefulView)]
struct Panes {
    shown: SharedSignal<bool>,
    left: BoxedView,
    right: BoxedView,
}

struct PanesState(Signal<bool>);

impl StatefulView for Panes {
    type State = PanesState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        PanesState(self.shown.bind(ctx))
    }
}

impl ViewState<Panes> for PanesState {
    fn build(&self, view: &Panes, ctx: &dyn BuildContext) -> impl IntoView {
        let mut panes = vec![view.left.clone()];
        if self.0.get(ctx) {
            panes.push(view.right.clone());
        }
        Column::new(panes)
    }
}

impl Live {
    fn settle(&mut self) {
        for _ in 0..4 {
            self.t.pump_for(Duration::from_millis(16));
        }
    }

    fn press(&mut self, keys: &[&str]) {
        self.t.press_keys(keys);
        self.settle();
    }

    fn tap(&mut self, at: &Find) {
        self.t.tap(at);
        self.settle();
    }

    fn log(&self) -> Vec<&'static str> {
        std::mem::take(&mut *self.log.borrow_mut())
    }

    /// The labels of the entries on the screen, from the top.
    fn entries(&mut self) -> Vec<&'static str> {
        ["Save", "Quit", "Undo", "Undo all", "Quit now", "About"]
            .into_iter()
            .filter(|label| !self.t.find_all(&item(label).all()).is_empty())
            .collect()
    }

    fn focused(&mut self, label: &str) -> bool {
        self.is_in(Locator::role(Role::MenuItem).name(label), |state| {
            state.focused = Some(true);
        })
    }

    fn works_in(&mut self, pane: &str) -> bool {
        self.is_in(Locator::role(Role::Button).name(pane), |state| {
            state.focused = Some(true);
        })
    }

    fn is_in(&mut self, at: Locator, state: impl FnOnce(&mut StateFilter)) -> bool {
        let mut filter = StateFilter::default();
        state(&mut filter);
        let found = Find::from_locator(at.state(filter)).all();
        !self.t.find_all(&found).is_empty()
    }

    fn point_at(&mut self, label: &str) {
        let at = self.t.rect(&item(label));
        let center = LogicalPoint::new(at.x + at.width / 2.0, at.y + at.height / 2.0);
        HeldPointer::mouse().move_to(&mut self.t, center);
        self.settle();
    }
}

fn item(label: &str) -> Find {
    Find::from_locator(Locator::role(Role::MenuItem).name(label))
}

/// The titles stand in the order of every desktop, a menu without a command
/// has none, and Quit is the last entry of File.
#[test]
fn the_bar_arranges_the_menus_itself() {
    let mut live = mount(TextDirection::Ltr);
    let titles = ["File", "Edit", "Tools", "Help"].map(|title| live.t.rect(&item(title)).x);
    assert!(titles.is_sorted(), "in this order: {titles:?}");
    assert_eq!(live.t.find_all(&item("View").all()).len(), 0);
    let (title, page) = (
        live.t.rect(&item("File")),
        live.t.rect(&find::button("Left")),
    );
    assert!(
        page.y >= title.y + title.height,
        "the page is below the strip"
    );

    live.tap(&item("File"));
    assert_eq!(live.entries(), ["Save", "Quit"]);
    let (save, quit) = (live.t.rect(&item("Save")), live.t.rect(&item("Quit")));
    assert!(quit.y > save.y);
    live.t.finish();
}

/// An entry chosen by the pointer and its key both act in the pane that had
/// the focus, and the focus is there again afterwards.
#[test]
fn an_entry_and_its_key_act_where_the_user_works() {
    let mut live = mount(TextDirection::Ltr);
    live.press(&["Control+s"]);
    assert_eq!(
        live.log(),
        [""; 0],
        "nothing saves before a pane has the focus"
    );
    live.press(&["Control+z"]);
    assert_eq!(live.log(), ["undone"], "the window hears the keys anyway");

    live.press(&["Tab"]);
    assert!(live.works_in("Left"), "Tab skips the strip");
    live.press(&["Control+s"]);
    live.tap(&item("File"));
    live.tap(&item("Save"));
    assert_eq!(live.log(), ["left saved", "left saved"]);
    assert!(live.works_in("Left"));

    live.press(&["Tab", "Control+s", "F10", "Enter", "Enter"]);
    assert_eq!(live.log(), ["right saved", "right saved"]);
    assert!(live.works_in("Right"));
    live.t.finish();
}

/// A chord that edits text is the focused field's before it is a menu's: undo
/// takes back what was typed there, and the menu's own Undo works elsewhere.
#[test]
fn a_field_undoes_its_own_text_before_the_menu_does() {
    let log: Log = Rc::default();
    let undone = Rc::clone(&log);
    let text = TextEditingController::new();
    let page = Column::new(vec![
        SizedBox::new(200.0, 30.0)
            .child(
                EditableText::new(text.clone(), FocusNode::with_debug_label("field"))
                    .semantic_label("Text"),
            )
            .boxed(),
        SizedBox::new(120.0, 40.0)
            .child(RawButton::new(Text::new("Left")).on_pressed(|_ctx| {}))
            .boxed(),
    ]);
    let app = WidgetsApp::new(page).builder(move |_ctx, pages| {
        let undone = Rc::clone(&undone);
        let bar =
            MenuBar::new(pages.expect("the application has pages")).edit([GestureCommand::new(
                "Undo", Undo,
            )
            .command_key(SingleActivator::character("z"))
            .into()]);
        Actions::new(bar)
            .action(CallbackAction::new(move |_ctx, _: &Undo| {
                undone.borrow_mut().push("undone");
            }))
            .boxed()
    });
    let mut live = live(app, log, SharedSignal::new(true));
    live.press(&["Tab"]);
    live.t.type_text(&find::role(Role::TextInput), "ab");
    live.settle();
    assert_eq!(text.text(), "ab");
    live.press(&["Control+z"]);
    assert_eq!(text.text(), "", "the field's undo");
    live.press(&["Control+z"]);
    assert_eq!(
        live.log(),
        [""; 0],
        "a field with nothing left to undo keeps the chord"
    );
    live.press(&["Tab", "Control+z"]);
    assert_eq!(live.log(), ["undone"], "and the menu's, out of the field");
    live.t.finish();
}

/// The pane goes away while the menu is open: its Save does nothing, and what
/// is bound above the bar still works.
#[test]
fn an_entry_for_a_pane_that_went_away_does_nothing() {
    let mut live = mount(TextDirection::Ltr);
    live.press(&["Tab", "Tab"]);
    live.tap(&item("File"));
    live.right_shown.set(false);
    live.settle();
    live.tap(&item("Save"));
    assert_eq!(live.log(), [""; 0], "and not the other pane's");
    live.press(&["Escape"]);
    live.tap(&item("File"));
    live.tap(&item("Quit"));
    assert_eq!(live.log(), ["quit"]);
    live.t.finish();
}

/// With a menu open the pointer opens the menu of the title it comes to; a
/// press on the title of the open menu closes it.
#[test]
fn the_pointer_goes_from_menu_to_menu() {
    let mut live = mount(TextDirection::Ltr);
    let edit = live.t.rect(&item("Edit"));
    live.point_at("Edit");
    live.settle();
    assert!(
        live.entries().is_empty(),
        "no menu opens under a pointer alone"
    );
    live.point_at("File");
    live.tap(&item("File"));
    live.point_at("Edit");
    live.settle();
    assert_eq!(live.entries(), ["Undo", "Undo all"]);
    let undo = live.t.rect(&item("Undo"));
    assert!(
        (undo.x - edit.x).abs() < 1.0,
        "below its title: {undo:?} {edit:?}"
    );
    assert!(
        live.is_in(Locator::role(Role::MenuItem).name("Edit"), |state| state
            .expanded =
            Some(true))
    );
    live.tap(&item("Edit"));
    assert_eq!(live.entries(), [""; 0]);
    live.t.finish();
}

/// A reader opens the menu of a title and closes it by the two actions the title offers.
///
/// Red-check: leave a menu a reader asks to close.
/// ```diff
/// src/menu_bar/strip.rs
/// -                true if !opens => bar.leave(),
/// ```
#[test]
fn a_reader_opens_a_menu_of_the_bar_and_closes_it() {
    let mut live = mount(TextDirection::Ltr);
    for _ in 0..2 {
        live.t.semantics_action(&item("File"), ActionName::Expand);
        live.settle();
        assert_eq!(live.entries(), ["Save", "Quit"]);
        live.t.semantics_action(&item("File"), ActionName::Collapse);
        live.settle();
        assert_eq!(live.entries(), [""; 0]);
    }
    live.t.finish();
}

/// F10, the arrows, a letter and Escape.
#[test]
fn the_strip_is_worked_by_the_keyboard() {
    let mut live = mount(TextDirection::Ltr);
    live.press(&["Tab", "F10"]);
    assert!(live.focused("File"));
    live.press(&["ArrowLeft"]);
    assert!(live.focused("Help"), "round to the last");
    live.press(&["ArrowRight", "ArrowDown"]);
    assert_eq!(live.entries(), ["Save", "Quit"]);
    assert!(
        live.focused("Save"),
        "a key opens the menu at its first entry"
    );
    live.press(&["ArrowRight"]);
    assert_eq!(live.entries(), ["Undo", "Undo all"]);
    assert!(live.focused("Undo"));
    live.press(&["u"]);
    assert!(live.focused("Undo all"), "to the next that begins with it");
    live.press(&["Escape"]);
    assert_eq!(live.entries(), [""; 0]);
    assert!(live.focused("Edit"), "Escape goes back to the title");
    live.press(&["Escape"]);
    assert!(live.works_in("Left"), "and to the page");
    live.press(&["F10", "t"]);
    assert_eq!(
        live.entries(),
        ["Quit now"],
        "a letter opens the title's menu"
    );
    live.press(&["F10"]);
    assert!(live.works_in("Left"), "F10 leaves too");
    assert_eq!(live.log(), [""; 0]);
    live.t.finish();
}

/// On Windows Alt pressed for its own sake goes into the strip and out of it.
/// Held for a chord, for the wheel or for a press it does not, nor elsewhere.
#[test]
fn alt_tapped_goes_to_the_strip_on_windows() {
    let mut live = mount_on(TargetPlatform::Windows, TextDirection::Ltr);
    live.press(&["Tab", "Alt"]);
    assert!(live.focused("File"));
    live.press(&["Alt"]);
    assert!(live.works_in("Left"), "and back");
    live.press(&["Alt", "ArrowDown"]);
    assert_eq!(live.entries(), ["Save", "Quit"]);
    live.press(&["Alt"]);
    assert_eq!(
        live.entries(),
        [""; 0],
        "with a menu open it leaves as well"
    );
    assert!(live.works_in("Left"));

    live.press(&["Alt+x", "Alt+Shift", "Control+Alt"]);
    assert!(live.works_in("Left"), "held for something else");
    let pause = Duration::from_millis(10);
    let held = || Keys::new().down("Alt").hold(pause).up("Alt");
    let at = LogicalPoint::new(60.0, 200.0);
    let turned = Wheel::at(at).hold(pause).scroll(0.0, 10.0);
    let gesture = Gesture::new().keys(held()).wheel(turned).build();
    live.t.perform(&gesture);
    live.settle();
    assert!(live.works_in("Left"), "the wheel turned with it");
    let mouse = || Pointer::mouse(at);
    let first = || Keys::new().hold(pause).down("Alt");
    for (name, pointer, keys) in [
        (
            "tapped while the button is held",
            mouse().down().hold(pause).hold(pause).hold(pause).up(),
            first().up("Alt"),
        ),
        (
            "the button let go meanwhile",
            mouse().down().hold(pause).up(),
            first().hold(pause).up("Alt"),
        ),
        (
            "the button pressed meanwhile",
            mouse().hold(pause).hold(pause).down().up(),
            first().hold(pause).hold(pause).up("Alt"),
        ),
    ] {
        live.t
            .perform(&Gesture::new().pointer(pointer).keys(keys).build());
        live.settle();
        assert!(!live.focused("File"), "{name}");
    }
    live.press(&["Alt"]);
    assert!(live.focused("File"), "the next tap is one again");
    live.press(&["Alt"]);
    live.t.finish();

    let mut live = mount(TextDirection::Ltr);
    live.press(&["Tab", "Alt"]);
    assert!(live.works_in("Left"));
    live.t.finish();
}

/// A menu closes, and the strip lets go, as the user goes to another window.
#[test]
fn the_strip_lets_go_as_the_user_leaves_the_window() {
    let mut live = mount(TextDirection::Ltr);
    for keys in [&["Tab", "F10"][..], &["F10", "ArrowDown"]] {
        live.press(keys);
        assert!(!live.works_in("Left"));
        live.t.platform().set_window_focused(false);
        live.settle();
        assert_eq!(live.entries(), [""; 0]);
        live.t.platform().set_window_focused(true);
        live.settle();
        assert!(live.works_in("Left"), "after {keys:?}");
    }
    live.t.finish();
}

/// Alt with a letter opens the title that begins with it, and leaves a menu
/// the pointer opened as it is, with the focus on its first entry.
#[test]
fn alt_with_a_letter_opens_the_title() {
    for platform in [TargetPlatform::Windows, TargetPlatform::Linux] {
        let mut live = mount_on(platform, TextDirection::Ltr);
        live.press(&["Tab", "Alt+e"]);
        assert_eq!(live.entries(), ["Undo", "Undo all"]);
        assert!(live.focused("Undo"));
        live.press(&["Alt+t"]);
        assert_eq!(live.entries(), ["Quit now"], "from one menu to another");
        live.press(&["Escape", "Escape"]);
        assert!(live.works_in("Left"), "back to where the user was");
        live.press(&["Alt+x"]);
        assert_eq!(live.entries(), [""; 0], "no title begins with it");
        assert!(live.works_in("Left"));
        live.t.finish();
    }
    let mut live = mount(TextDirection::Ltr);
    live.tap(&item("File"));
    assert!(live.focused("Save"));
    live.press(&["Alt+f"]);
    assert!(live.focused("Save"));
    live.point_at("Edit");
    assert!(live.focused("Undo"), "the pointer opened it");
    live.press(&["Alt+e"]);
    assert!(live.focused("Undo"));
    live.t.finish();
    let mut live = mount_on(TargetPlatform::MacOS, TextDirection::Ltr);
    live.press(&["Tab", "Alt+e"]);
    assert_eq!(live.entries(), [""; 0], "Option types there");
    live.t.finish();
}

/// A command that has the key of a title is performed, and no menu opens.
#[test]
fn a_command_is_before_the_title_of_its_letter() {
    let log: Log = Rc::default();
    let saved = Rc::clone(&log);
    let key = SingleActivator::character("e").alt();
    let bar = MenuBar::new(Text::new("Page"))
        .file([GestureCommand::new("Save", Save).key(key).into()])
        .edit([GestureCommand::new("Undo", Undo).into()]);
    let app = Actions::new(bar).action(CallbackAction::new(move |_ctx, _: &Save| {
        saved.borrow_mut().push("saved");
    }));
    let app = PlatformConvention::new(TargetPlatform::Linux, WidgetsApp::new(app));
    let mut live = live(app, log, SharedSignal::new(true));
    live.press(&["Alt+e"]);
    assert_eq!(live.log(), ["saved"]);
    assert_eq!(live.entries(), [""; 0]);
    live.t.finish();
}

/// Read from the right, the first title is the rightmost and the left arrow
/// goes forward.
#[test]
fn the_strip_follows_the_reading_direction() {
    let mut live = mount(TextDirection::Rtl);
    let (file, edit) = (live.t.rect(&item("File")), live.t.rect(&item("Edit")));
    assert!(file.x > edit.x);
    assert_eq!(file.x + file.width, 500.0, "from the right edge");
    live.press(&["F10", "ArrowLeft"]);
    assert!(live.focused("Edit"));
    live.t.finish();
}

/// An entry shows and does what it could before the bar took the focus: a
/// field asked while the focus is in a menu answers for a field without it.
#[test]
fn an_entry_of_a_later_menu_still_edits_the_field() {
    let text = TextEditingController::new();
    let page = SizedBox::new(200.0, 30.0).child(
        EditableText::new(text.clone(), FocusNode::with_debug_label("field"))
            .semantic_label("Text"),
    );
    let app = WidgetsApp::new(page).builder(|_ctx, pages| {
        MenuBar::new(pages.expect("the application has pages"))
            .file([GestureCommand::new("Quit", Quit).into()])
            .edit([GestureCommand::new("Cut", CopySelectionTextIntent::Cut).into()])
            .boxed()
    });
    let mut live = live(app, Rc::default(), SharedSignal::new(true));
    live.press(&["Tab"]);
    live.t.type_text(&find::role(Role::TextInput), "ab");
    live.press(&["Control+a", "F10", "ArrowDown", "ArrowRight", "Enter"]);
    assert_eq!(text.text(), "", "cut from the menu opened second");
    live.t.finish();
}

/// With the focus nowhere, a menu that closes leaves it nowhere.
#[test]
fn a_menu_that_closes_gives_no_widget_the_focus() {
    let mut live = mount(TextDirection::Ltr);
    let on_page = LogicalPoint::new(480.0, 280.0);
    live.tap(&item("Tools"));
    live.t.perform(&tap_at(on_page));
    live.settle();
    assert_eq!(live.entries(), [""; 0]);
    assert!(!live.works_in("Left"), "after a press on the page");
    live.press(&["F10", "ArrowDown", "Escape", "Escape"]);
    assert!(!live.works_in("Left"), "after the keyboard");
    live.tap(&item("File"));
    live.tap(&item("Quit"));
    assert_eq!(live.log(), ["quit"]);
    assert!(!live.works_in("Left"), "after a choice");
    live.t.finish();
}

/// The strip beside its titles is the window's as the page is: a press there
/// closes the menu, and the focus goes back.
#[test]
fn a_press_beside_the_titles_closes_the_menu() {
    let mut live = mount(TextDirection::Ltr);
    live.press(&["Tab"]);
    live.tap(&item("File"));
    let title = live.t.rect(&item("File"));
    live.t.perform(&tap_at(LogicalPoint::new(
        480.0,
        title.y + title.height / 2.0,
    )));
    live.settle();
    assert_eq!(live.entries(), [""; 0]);
    assert!(live.works_in("Left"));
    live.t.finish();
}

/// The focus is back before the command runs, so an entry that moves it has
/// the last word.
#[test]
fn an_entry_that_moves_the_focus_has_the_last_word() {
    let elsewhere = FocusNode::with_debug_label("elsewhere");
    let node = Rc::clone(&elsewhere);
    let page = Column::new(vec![
        SizedBox::new(120.0, 40.0)
            .child(RawButton::new(Text::new("Left")).on_pressed(|_ctx| {}))
            .boxed(),
        Focus::new(SizedBox::new(120.0, 40.0))
            .focus_node(Rc::clone(&elsewhere))
            .boxed(),
    ]);
    let app = WidgetsApp::new(page).builder(move |_ctx, pages| {
        let node = Rc::clone(&node);
        let bar = MenuBar::new(pages.expect("the application has pages"))
            .file([GestureCommand::new("Go", Quit).into()]);
        Actions::new(bar)
            .action(CallbackAction::new(move |_ctx, _: &Quit| {
                let _ = node.request_focus();
            }))
            .boxed()
    });
    let mut live = live(app, Rc::default(), SharedSignal::new(true));
    live.press(&["Tab"]);
    assert!(live.works_in("Left"));
    live.press(&["F10", "ArrowDown", "Enter"]);
    assert!(elsewhere.has_primary_focus());

    // Once it let the focus go, a menu does not bring it back there.
    elsewhere.unfocus();
    live.tap(&item("File"));
    live.t.perform(&tap_at(LogicalPoint::new(480.0, 280.0)));
    live.settle();
    assert_eq!(live.t.find_all(&item("Go").all()).len(), 0);
    assert!(!elsewhere.has_primary_focus() && !live.works_in("Left"));
    live.t.finish();
}

/// The menus change while one is open: it closes, the focus goes back, and a
/// listener of the focus may write to the application's state then. A place that
/// goes with the menus is not focused on its way out.
#[test]
fn a_bar_with_other_menus_lets_go() {
    for place_stays in [true, false] {
        lets_go(place_stays);
    }
}

fn lets_go(place_stays: bool) {
    let built = SharedSignal::new(0_u32);
    let count = Rc::new(Cell::new(0_u32));
    let (told, counts) = (built.clone(), Rc::clone(&count));
    let app = WidgetsApp::new(Rebuilt {
        built: built.clone(),
        build: Rc::new(move |_ctx, built| {
            let (told, counts) = (told.clone(), Rc::clone(&counts));
            let page = Focus::new(
                SizedBox::new(120.0, 40.0)
                    .child(RawButton::new(Text::new("Left")).on_pressed(|_ctx| {})),
            )
            .can_request_focus(false)
            .on_focus_change(move |_ctx, _has| {
                counts.set(counts.get() + 1);
                told.update(|_built| ());
            });
            let page = if built == 0 || place_stays {
                page.boxed()
            } else {
                SizedBox::new(120.0, 40.0).boxed()
            };
            let bar = MenuBar::new(page).file([GestureCommand::new("Quit", Quit).into()]);
            if built == 0 {
                bar.boxed()
            } else {
                bar.menu("Tools", [GestureCommand::new("Quit now", Quit).into()])
                    .boxed()
            }
        }),
    });
    let mut live = live(app, Rc::default(), SharedSignal::new(true));
    live.press(&["Tab"]);
    assert!(live.works_in("Left"));
    live.press(&["F10", "ArrowDown"]);
    assert_eq!(live.entries(), ["Quit"]);
    let before = count.get();
    built.set(1);
    live.settle();
    assert_eq!(live.entries(), [""; 0]);
    if place_stays {
        assert!(live.works_in("Left"));
    }
    assert_eq!(count.get(), before + u32::from(place_stays));
    live.t.finish();
}

/// The content of a bar is on the page the bar is on, not on one of the bar.
#[test]
fn the_content_is_on_the_page_of_the_bar() {
    let seen: Rc<RefCell<Vec<Option<PageHandle>>>> = Rc::default();
    let reads = |seen: &Rc<RefCell<Vec<Option<PageHandle>>>>, inner: Option<BoxedView>| {
        let seen = Rc::clone(seen);
        Rebuilt {
            built: SharedSignal::new(0),
            build: Rc::new(move |ctx, _built| {
                seen.borrow_mut().push(PageHandle::of(ctx));
                let empty = || SizedBox::new(120.0, 40.0).boxed();
                inner.clone().unwrap_or_else(empty)
            }),
        }
        .boxed()
    };
    let bar = MenuBar::new(reads(&seen, None)).file([GestureCommand::new("Quit", Quit).into()]);
    let app = WidgetsApp::new(reads(&seen, Some(bar.boxed())));
    let live = live(app, Rc::default(), SharedSignal::new(true));
    let pages = seen.borrow().clone();
    assert!(pages.len() >= 2);
    assert!(pages[0].is_some());
    assert!(pages.iter().all(|page| *page == pages[0]));
    live.t.finish();

    seen.borrow_mut().clear();
    let content = reads(&seen, None);
    let bar = MenuBar::new(content).file([GestureCommand::new("Quit", Quit).into()]);
    let app = WidgetsApp::new(SizedBox::new(1.0, 1.0))
        .builder(move |_ctx, _pages| Column::new(vec![Expanded::new(bar.clone()).boxed()]).boxed());
    let live = self::live(app, Rc::default(), SharedSignal::new(true));
    assert!(!seen.borrow().is_empty());
    assert!(
        seen.borrow().iter().all(Option::is_none),
        "above every page there is none"
    );
    live.t.finish();
}

/// A page in a bar asks before it is left, as it does without the bar.
#[test]
fn a_page_in_a_bar_is_asked_before_it_is_left() {
    let asked = Rc::new(Cell::new(0));
    let counts = Rc::clone(&asked);
    let page = Rebuilt {
        built: SharedSignal::new(0),
        build: Rc::new(|ctx, _built| {
            let page = PageHandle::of(ctx);
            let leave = RawButton::new(Text::new("Leave")).on_pressed(move |_ctx| {
                let _ = page.as_ref().map(PageHandle::maybe_pop);
            });
            SizedBox::new(120.0, 40.0).child(leave).boxed()
        }),
    };
    let page = PopScope::new(page)
        .can_pop(false)
        .on_pop_invoked(move |_ctx, _pop| counts.set(counts.get() + 1));
    let bar = MenuBar::new(page).file([GestureCommand::new("Quit", Quit).into()]);
    let mut live = live(WidgetsApp::new(bar), Rc::default(), SharedSignal::new(true));
    live.tap(&find::button("Leave"));
    assert_eq!(asked.get(), 1);
    live.t.finish();
}

/// A screen reader gives the focus to a title: the entries act where the user
/// worked just before, not where they worked when a menu was last open.
#[test]
fn a_title_focused_by_a_screen_reader_knows_where_the_user_works() {
    let mut live = mount(TextDirection::Ltr);
    live.press(&["Tab"]);
    live.tap(&item("File"));
    live.t.perform(&tap_at(LogicalPoint::new(480.0, 280.0)));
    live.settle();
    live.press(&["Tab"]);
    assert!(live.works_in("Right"));
    live.t.semantics_action(&item("File"), ActionName::Focus);
    live.settle();
    assert!(live.focused("File"));
    live.press(&["ArrowDown", "Enter"]);
    assert_eq!(live.log(), ["right saved"]);
    assert!(live.works_in("Right"));

    // From a menu that is open, the user's place stays what it was.
    live.press(&["F10", "ArrowLeft", "ArrowDown"]);
    assert_eq!(live.entries(), ["About"]);
    live.t.semantics_action(&item("File"), ActionName::Focus);
    live.settle();
    live.press(&["F10"]);
    assert!(live.works_in("Right"));
    live.t.finish();
}

/// The widget the user worked at takes no focus any more as the menu closes:
/// the page places it, as after any popup.
#[test]
fn a_place_that_refuses_the_focus_is_not_waited_for() {
    let elsewhere = FocusNode::with_debug_label("elsewhere");
    let page = Column::new(vec![
        Focus::new(SizedBox::new(120.0, 40.0))
            .focus_node(Rc::clone(&elsewhere))
            .boxed(),
        SizedBox::new(120.0, 40.0)
            .child(RawButton::new(Text::new("Left")).on_pressed(|_ctx| {}))
            .boxed(),
    ]);
    let bar = MenuBar::new(page).file([GestureCommand::new("Quit", Quit).into()]);
    let mut live = live(WidgetsApp::new(bar), Rc::default(), SharedSignal::new(true));
    live.press(&["Tab"]);
    assert!(elsewhere.has_primary_focus());
    live.tap(&item("File"));
    elsewhere.set_can_request_focus(false);
    live.press(&["Escape"]);
    assert_eq!(live.entries(), [""; 0]);
    assert!(live.works_in("Left"));
    live.t.finish();
}

/// A menu of the content opens over the bar's navigator too, and gives the
/// focus back as it does without a bar.
#[test]
fn a_menu_of_the_content_gives_the_focus_back_itself() {
    let menu = MenuAnchor::new(|menu, _ctx| {
        SizedBox::new(120.0, 40.0)
            .child(RawButton::new(Text::new("Left")).on_pressed(move |ctx| menu.toggle(ctx)))
    })
    .item(GestureCommand::new("Quit now", Quit));
    let bar = MenuBar::new(menu).file([GestureCommand::new("Quit", Quit).into()]);
    let mut live = live(WidgetsApp::new(bar), Rc::default(), SharedSignal::new(true));
    live.press(&["Tab", "Enter"]);
    assert_eq!(live.entries(), ["Quit now"]);
    live.press(&["Escape"]);
    assert_eq!(live.entries(), [""; 0]);
    assert!(live.works_in("Left"));

    // The strip stands beside that menu: Escape goes to the title from a menu
    // of the bar over it.
    live.press(&["Enter", "F10", "ArrowDown"]);
    assert_eq!(live.entries(), ["Quit"], "the one below is covered");
    live.press(&["Escape"]);
    assert_eq!(live.entries(), ["Quit now"]);
    assert!(live.focused("File"));
    live.t.finish();
}

/// The application panics as it hears that a menu took the focus: the menu
/// that is on the screen is still the bar's, which closes it.
#[test]
fn a_panic_as_a_menu_opens_leaves_a_menu_that_closes() {
    let armed = Rc::new(Cell::new(false));
    let fails = Rc::clone(&armed);
    let page = Focus::new(
        SizedBox::new(120.0, 40.0).child(RawButton::new(Text::new("Left")).on_pressed(|_ctx| {})),
    )
    .can_request_focus(false)
    .on_focus_change(move |_ctx, _has| assert!(!fails.take(), "the application's"));
    let bar = MenuBar::new(page).file([GestureCommand::new("Quit", Quit).into()]);
    let mut live = live(WidgetsApp::new(bar), Rc::default(), SharedSignal::new(true));
    live.press(&["Tab"]);
    armed.set(true);
    let opened = catch_unwind(AssertUnwindSafe(|| live.tap(&item("File"))));
    assert!(!armed.get(), "the listener ran: {opened:?}");
    live.settle();
    assert_eq!(live.entries(), ["Quit"]);
    live.tap(&item("File"));
    assert_eq!(live.entries(), [""; 0]);
    live.t
        .finish_unchecked("the application's own panic is in the log");
}

/// A held key performs what its first press did, or nothing: not a later
/// command that asked for the same key.
#[test]
fn a_held_key_is_not_a_later_commands() {
    let log: Log = Rc::default();
    let save = SingleActivator::character("s").control();
    let write = |word: &'static str| {
        let log = Rc::clone(&log);
        move || log.borrow_mut().push(word)
    };
    let bar = MenuBar::new(Text::new("Page"))
        .file([GestureCommand::new("Save", Save)
            .key(save.clone().allow_repeats(false))
            .into()])
        .menu(
            "Tools",
            [GestureCommand::new("Undo", Undo).key(save).into()],
        );
    let (saved, undone) = (write("saved"), write("undone"));
    let app = Actions::new(bar)
        .action(CallbackAction::new(move |_ctx, _: &Save| saved()))
        .action(CallbackAction::new(move |_ctx, _: &Undo| undone()));
    let mut live = live(
        WidgetsApp::new(app),
        Rc::clone(&log),
        SharedSignal::new(true),
    );
    let held = Gesture::new()
        .keys(
            Keys::new()
                .down("Control")
                .down("s")
                .down("s")
                .up("s")
                .up("Control"),
        )
        .build();
    live.t.perform(&held);
    live.settle();
    assert_eq!(live.log(), ["saved"]);
    live.t.finish();
}

/// A key performs the entry that shows it, also where a key of its own or a
/// refused one of an earlier entry covers it.
#[test]
fn a_key_is_kept_from_a_later_entry_only_by_one_that_is_bound() {
    let log: Log = Rc::default();
    let save = SingleActivator::character("s").control();
    let either = || SingleActivator::character_ignoring_shift("s").control();
    let write = |word: &'static str| {
        let log = Rc::clone(&log);
        move || log.borrow_mut().push(word)
    };
    let (saved, undone, quit) = (write("saved"), write("undone"), write("quit"));
    let both = GestureCommand::new("Save", Save)
        .key(save.clone())
        .key(either());
    let refused = GestureCommand::new("Undo", Undo).key(either());
    let shifted = GestureCommand::new("Quit now", Quit).key(save.clone().shift());
    for (entries, heard) in [
        (vec![both.into()], "saved"),
        (
            vec![
                GestureCommand::new("Save", Save).key(save).into(),
                refused.into(),
                shifted.into(),
            ],
            "quit",
        ),
    ] {
        let app = Actions::new(MenuBar::new(Text::new("Page")).file(entries))
            .action(CallbackAction::new({
                let saved = saved.clone();
                move |_ctx, _: &Save| saved()
            }))
            .action(CallbackAction::new({
                let undone = undone.clone();
                move |_ctx, _: &Undo| undone()
            }))
            .action(CallbackAction::new({
                let quit = quit.clone();
                move |_ctx, _: &Quit| quit()
            }));
        let mut live = live(
            WidgetsApp::new(app),
            Rc::clone(&log),
            SharedSignal::new(true),
        );
        live.press(&["Control+Shift+s"]);
        assert_eq!(live.log(), [heard]);
        live.t.finish();
    }
}
