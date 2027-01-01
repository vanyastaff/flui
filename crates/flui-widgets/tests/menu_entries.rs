//! What a menu shows of its entries (ADR-0557 §1, §8): the lines between
//! groups, a command's key and mark, and a command that cannot run, which is
//! dimmed, does nothing and comes back as its action says so.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use flui_foundation::ChangeNotifier;
use flui_foundation::geometry::{Point, Rect};
use flui_painting::styling::Color;
use flui_painting::{Alignment, DrawOp};
use flui_platform::TargetPlatform;
use flui_platform::input::keyboard::{Key, NamedKey};
use flui_protocol::geometry::LogicalRect;
use flui_protocol::locator::{Locator, StateFilter};
use flui_protocol::wire::{CheckedState, Role};
use flui_testing::scenario::{Find, TestWindow, Tester, WindowSpec, find, matcher};
use flui_view::prelude::*;
use flui_widgets::{
    Action, ActionOutcome, Actions, Align, CallbackAction, GestureCommand, Intent, MenuAnchor,
    MenuEntry, MenuStyle, RawButton, SingleActivator, SizedBox, Text, WidgetsApp,
};

#[derive(Clone, Copy, Debug)]
struct Rename;
impl Intent for Rename {}

#[derive(Clone, Copy, Debug)]
struct Delete;
impl Intent for Delete {}

const LINE: Color = Color::rgb(1, 2, 3);
const DIMMED: Color = Color::rgb(4, 5, 6);

/// Deletes while `allowed`, and says as that changes.
#[derive(Clone, Default)]
struct Deleter {
    allowed: Rc<Cell<bool>>,
    changed: ChangeNotifier,
    deleted: Rc<Cell<u32>>,
    asked: Rc<Cell<u32>>,
    /// Says that it changed each time it is asked.
    tells_as_asked: Rc<Cell<bool>>,
    /// Allowed by the handler that opens the menu, once it has opened it.
    allows_as_opened: Rc<Cell<bool>>,
}

impl Deleter {
    fn allow(&self, allowed: bool) {
        self.allowed.set(allowed);
        self.changed.notify_listeners();
    }
}

impl Action<Delete> for Deleter {
    fn is_enabled(&self, _intent: &Delete) -> bool {
        self.asked.set(self.asked.get() + 1);
        if self.tells_as_asked.get() {
            self.changed.notify_listeners();
        }
        self.allowed.get()
    }

    fn enablement_changes(&self) -> Option<ChangeNotifier> {
        Some(self.changed.clone())
    }

    fn invoke(&self, _ctx: &mut EventContext<'_>, _intent: &Delete) -> ActionOutcome {
        self.deleted.set(self.deleted.get() + 1);
        ActionOutcome::Performed
    }
}

struct Live {
    t: Tester,
    renamed: Rc<RefCell<u32>>,
    deleter: Deleter,
}

/// A "File" button whose menu shows `entries`.
fn mount(entries: impl IntoIterator<Item = MenuEntry>) -> Live {
    let deleter = Deleter::default();
    let pressed = deleter.clone();
    let anchor = entries.into_iter().fold(
        MenuAnchor::new(move |menu, _ctx| {
            let deleter = pressed.clone();
            let button = RawButton::new(Text::new("File")).on_pressed(move |ctx| {
                menu.toggle(ctx);
                if deleter.allows_as_opened.get() {
                    deleter.allow(true);
                }
            });
            SizedBox::new(80.0, 40.0).child(button)
        })
        .style(MenuStyle::new().separator(LINE).disabled(DIMMED)),
        MenuAnchor::item,
    );
    let renamed = Rc::new(RefCell::new(0));
    let count = Rc::clone(&renamed);
    let page = Actions::new(Align::new(Alignment::TOP_LEFT).child(anchor))
        .action(CallbackAction::new(move |_ctx, _: &Rename| {
            *count.borrow_mut() += 1;
        }))
        .action(deleter.clone());
    let t = Tester::mount_in(
        WidgetsApp::new(page),
        TestWindow::new(WindowSpec::new(400, 300)),
    );
    let mut live = Live {
        t,
        renamed,
        deleter,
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

    fn open(&mut self) {
        self.t.tap(&find::button("File"));
        self.settle();
        assert!(self.is_open(), "the menu is open");
    }

    fn is_open(&mut self) -> bool {
        !self.t.find_all(&find::role(Role::Menu).all()).is_empty()
    }

    fn item(&mut self, label: &str) -> LogicalRect {
        self.t.rect(&item(label))
    }

    /// Where the menu draws a rectangle of `color`.
    fn drawn(&mut self, color: Color) -> Vec<Rect<f64>> {
        self.t
            .frame()
            .draw_commands(&find::root())
            .expect("the window is drawn")
            .rects_of(color)
    }

    /// Where the window draws `text`: the corner of each paragraph of it.
    fn written(&mut self, text: &str) -> Vec<Point<f64>> {
        self.t
            .frame()
            .draw_commands(&find::root())
            .expect("the window is drawn")
            .iter()
            .filter_map(|command| match &command.op {
                DrawOp::Paragraph {
                    paragraph, offset, ..
                } if paragraph.text() == text => {
                    let (x, y) = command.transform.transform_point(offset.dx, offset.dy);
                    Some(Point::new(x, y))
                }
                _ => None,
            })
            .collect()
    }

    /// Whether the window draws anything in `color`.
    fn has_color(&mut self, color: Color) -> bool {
        self.t
            .frame()
            .draw_commands(&find::root())
            .expect("the window is drawn")
            .colors()
            .contains(&color)
    }
}

fn item(label: &str) -> Find {
    Find::from_locator(Locator::role(Role::MenuItem).name(label))
}

/// A line stands between two groups and nowhere else: not before the first,
/// not after the last, and once where two separators meet.
#[test]
fn a_line_stands_between_groups_alone() {
    let mut live = mount([
        MenuEntry::separator(),
        GestureCommand::new("Rename", Rename).into(),
        MenuEntry::separator(),
        MenuEntry::separator(),
        GestureCommand::new("Delete", Delete).into(),
        MenuEntry::separator(),
    ]);
    live.open();
    let (above, below) = (live.item("Rename"), live.item("Delete"));
    let lines = live.drawn(LINE);
    let [line] = lines.as_slice() else {
        panic!("one line: {lines:?}");
    };
    assert!(
        line.top() >= above.y + above.height && line.bottom() <= below.y,
        "between the two: {above:?} {line:?} {below:?}"
    );
    assert!(
        (line.width() - above.width).abs() < 0.5,
        "as wide as the items: {line:?} {above:?}"
    );
    live.t.finish();
}

/// A command's key performs it from the anchor's button with no menu open,
/// and the menu shows that key.
#[test]
fn a_menu_shows_the_key_that_performs_its_command() {
    let mut live = mount([
        GestureCommand::new("Rename", Rename)
            .key(SingleActivator::named(NamedKey::F2))
            .into(),
        GestureCommand::new("Delete", Delete).into(),
    ]);
    live.t.press_keys(&["Tab"]);
    live.t.press_keys(&["F2"]);
    live.settle();
    assert_eq!(*live.renamed.borrow(), 1, "the key alone performs it");
    assert!(!live.is_open());

    live.open();
    let rename = live.item("Rename");
    let keys = live.written("F2");
    let [key] = keys.as_slice() else {
        panic!("one item has a key: {keys:?}");
    };
    assert!(
        key.x > rename.x + rename.width / 2.0
            && key.y >= rename.y
            && key.y < rename.y + rename.height,
        "at the trailing edge of its item: {key:?} {rename:?}"
    );

    live.t.press_keys(&["F2"]);
    live.settle();
    assert_eq!(*live.renamed.borrow(), 2, "and from the open menu");
    assert!(!live.is_open());
    live.t.finish();
}

/// A key two commands have performs the earlier one, and the later one does
/// not show it.
#[test]
fn a_key_is_shown_by_the_command_it_performs_alone() {
    let f2 = || SingleActivator::named(NamedKey::F2);
    let mut live = mount([
        GestureCommand::new("Rename", Rename).key(f2()).into(),
        GestureCommand::new("Delete", Delete).key(f2()).into(),
    ]);
    live.deleter.allow(true);
    live.open();
    assert_eq!(live.written("F2").len(), 1, "one of the two shows it");
    live.t.press_keys(&["F2"]);
    live.settle();
    assert_eq!(
        (*live.renamed.borrow(), live.deleter.deleted.get()),
        (1, 0),
        "the earlier one"
    );
    live.t.finish();
}

/// A command whose action is off is dimmed and disabled, and choosing it
/// leaves the menu open; it comes back the moment the action does.
#[test]
fn an_item_that_cannot_run_does_nothing_until_it_can() {
    let mut live = mount([
        GestureCommand::new("Rename", Rename).into(),
        GestureCommand::new("Delete", Delete).into(),
    ]);
    live.open();
    live.t.expect(&item("Delete"), matcher::disabled());
    live.t.expect(&item("Rename"), matcher::enabled());
    assert!(live.has_color(DIMMED), "it looks so");
    live.t.press_keys(&["End", "Enter"]);
    live.settle();
    assert_eq!(live.deleter.deleted.get(), 0);
    assert!(live.is_open(), "a choice that does nothing closes nothing");

    live.deleter.allow(true);
    live.settle();
    live.t.expect(&item("Delete"), matcher::enabled());
    assert!(!live.has_color(DIMMED), "and looks so no longer");
    live.t.press_keys(&["Enter"]);
    live.settle();
    assert_eq!(live.deleter.deleted.get(), 1);
    assert!(!live.is_open());
    live.t.finish();
}

/// An action that says nothing of a change is asked again as its item is
/// chosen, and one that says so from within its own answer is not asked
/// without end.
#[test]
fn an_action_is_asked_again_and_not_without_end() {
    let mut live = mount([GestureCommand::new("Delete", Delete).into()]);
    live.open();
    live.t.expect(&item("Delete"), matcher::disabled());
    live.deleter.allowed.set(true);
    live.t.press_keys(&["Enter"]);
    live.settle();
    assert_eq!(live.deleter.deleted.get(), 1, "asked as it is chosen");

    live.deleter.tells_as_asked.set(true);
    live.open();
    live.deleter.asked.set(0);
    live.deleter.allow(false);
    live.settle();
    live.t.expect(&item("Delete"), matcher::disabled());
    assert_eq!(live.deleter.asked.get(), 2, "once more, and no third time");
    live.t.finish();
}

/// A change between the handler that opens the menu and the menu's first
/// frame is not lost.
#[test]
fn a_change_before_the_first_frame_of_the_menu_counts() {
    let mut live = mount([GestureCommand::new("Delete", Delete).into()]);
    live.deleter.allows_as_opened.set(true);
    live.open();
    live.t.expect(&item("Delete"), matcher::enabled());
    live.t.finish();
}

/// A mark is told to assistive technology, and every label of the menu
/// starts at the same place, marked or not.
#[test]
fn a_marked_item_says_whether_it_is_on() {
    let mut live = mount([
        GestureCommand::new("Word wrap", Rename)
            .checked(true)
            .into(),
        GestureCommand::new("Minimap", Rename).checked(false).into(),
        GestureCommand::new("Rename", Rename).into(),
    ]);
    live.open();
    let marked = |label: &str| Find::from_locator(Locator::role(Role::CheckBox).name(label));
    live.t.expect(&marked("Word wrap"), matcher::checked());
    let mut unchecked = StateFilter::default();
    unchecked.checked = Some(CheckedState::False);
    live.t.expect(&marked("Minimap"), matcher::state(unchecked));
    let starts = ["Word wrap", "Minimap", "Rename"].map(|label| live.written(label)[0].x);
    assert_eq!(starts, [starts[0]; 3], "the labels are in one line");
    let marks = live.written("\u{2713}");
    assert_eq!(marks.len(), 1, "one item is on: {marks:?}");
    assert!(marks[0].x < starts[0], "before its label: {marks:?}");
    live.t.finish();
}

#[test]
fn a_key_is_written_as_its_system_writes_it() {
    use TargetPlatform::{Linux, MacOS, Windows};
    let rows = [
        (
            SingleActivator::character("s").control().shift(),
            Windows,
            "Ctrl+Shift+S",
        ),
        (SingleActivator::character("s").meta().shift(), MacOS, "⇧⌘S"),
        (
            SingleActivator::character("é").alt().control(),
            MacOS,
            "⌃⌥É",
        ),
        (SingleActivator::character("e").meta(), Windows, "Win+E"),
        (
            SingleActivator::character("e").meta().alt(),
            Linux,
            "Super+Alt+E",
        ),
        (
            SingleActivator::character(" ").control(),
            Linux,
            "Ctrl+Space",
        ),
        (
            SingleActivator::named(NamedKey::Backspace).meta(),
            MacOS,
            "⌘⌫",
        ),
        (SingleActivator::named(NamedKey::PageUp), Windows, "Page Up"),
        (SingleActivator::named(NamedKey::F11), MacOS, "F11"),
        (
            SingleActivator::new(Key::Dead(Some('^'))).control(),
            Linux,
            "Ctrl+^",
        ),
        (
            SingleActivator::character_ignoring_shift("+").control(),
            Windows,
            "Ctrl++",
        ),
        (SingleActivator::new(Key::Dead(None)).control(), Linux, ""),
    ];
    for (key, platform, written) in rows {
        assert_eq!(key.label(platform), written, "{key:?} on {platform:?}");
    }
}
