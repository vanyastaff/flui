//! Submenus (ADR-0557 §14): how the keyboard and the pointer open and close
//! them, and where they stand as a menu longer than its window scrolls. The popups they stand on
//! are in `popup_surfaces`.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use accesskit::{Action, ActionRequest, TreeId};
use flui_foundation::TextDirection;
use flui_painting::Alignment;
use flui_protocol::geometry::LogicalPoint;
use flui_protocol::locator::{Locator, StateFilter};
use flui_protocol::wire::{ActionName, Role};
use flui_testing::scenario::gesture::{Gesture, Wheel};
use flui_testing::scenario::{Find, HeldPointer, TestWindow, Tester, WindowSpec};
use flui_view::prelude::*;
use flui_widgets::{
    Actions, Align, CallbackAction, Directionality, GestureCommand, Intent, MenuAnchor, MenuBar,
    MenuEntry, RawButton, SingleActivator, SizedBox, Text, WidgetsApp,
};

use crate::common::{LaidOut, lay_out, tight};

#[derive(Clone, Copy, Debug)]
struct Run(&'static str);
impl Intent for Run {}

const MOMENT: Duration = Duration::from_millis(16);
/// Longer than the pointer rests before a submenu opens, or before one it goes
/// to closes.
const REST: Duration = Duration::from_millis(350);

struct Menu {
    t: Tester,
    ran: Rc<RefCell<Vec<&'static str>>>,
    mouse: HeldPointer,
}

fn command(label: &'static str) -> GestureCommand {
    GestureCommand::new(label, Run(label))
}

/// Open, Share (Mail, Link, More (Print)), Export (PDF), Close.
fn entries() -> [MenuEntry; 4] {
    let link = command("Link").command_key(SingleActivator::character("l"));
    [
        command("Open").into(),
        MenuEntry::submenu(
            "Share",
            [
                command("Mail").into(),
                link.into(),
                MenuEntry::submenu("More", [command("Print").into()]),
            ],
        ),
        MenuEntry::submenu("Export", [command("PDF").into()]),
        command("Close").into(),
    ]
}

fn open(direction: TextDirection) -> Menu {
    let anchor = entries().into_iter().fold(
        MenuAnchor::new(|menu, _ctx| {
            SizedBox::new(100.0, 40.0)
                .child(RawButton::new(Text::new("Menu")).on_pressed(move |ctx| menu.toggle(ctx)))
        }),
        MenuAnchor::item,
    );
    let mut menu = mount(Align::new(Alignment::TOP_CENTER).child(anchor), direction);
    menu.press(&["Tab", "Enter"]);
    menu
}

fn mount(content: impl IntoView, direction: TextDirection) -> Menu {
    let ran = Rc::new(RefCell::new(Vec::new()));
    let log = Rc::clone(&ran);
    let app = Actions::new(WidgetsApp::new(Directionality::new(direction, content))).action(
        CallbackAction::new(move |_ctx, run: &Run| {
            log.borrow_mut().push(run.0);
        }),
    );
    let window = TestWindow::new(WindowSpec::new(800, 600));
    let mut menu = Menu {
        t: Tester::mount_in(app, window),
        ran,
        mouse: HeldPointer::mouse(),
    };
    menu.settle();
    menu
}

fn item(label: &str) -> Locator {
    Locator::role(Role::MenuItem).name(label)
}

impl Menu {
    fn settle(&mut self) {
        for _ in 0..4 {
            self.t.pump_for(MOMENT);
        }
    }

    fn press(&mut self, keys: &[&str]) {
        self.t.press_keys(keys);
        self.settle();
    }

    fn rest(&mut self) {
        self.t.pump_for(REST);
        self.settle();
    }

    /// The lines on the screen, in the order they are written in.
    fn lines(&mut self) -> Vec<&'static str> {
        [
            "Open", "Share", "Mail", "Link", "More", "Print", "Export", "PDF", "Close",
        ]
        .into_iter()
        .filter(|label| self.finds(item(label)))
        .collect()
    }

    fn finds(&mut self, at: Locator) -> bool {
        !self.t.find_all(&Find::from_locator(at).all()).is_empty()
    }

    fn is_on(&mut self, label: &str) -> bool {
        let mut focused = StateFilter::default();
        focused.focused = Some(true);
        self.finds(item(label).state(focused))
    }

    fn center(&mut self, label: &str) -> LogicalPoint {
        let at = self.t.rect(&Find::from_locator(item(label)));
        LogicalPoint::new(at.x + at.width / 2.0, at.y + at.height / 2.0)
    }

    fn point_at(&mut self, label: &str) {
        let at = self.center(label);
        self.move_to(at);
    }

    fn move_to(&mut self, at: LogicalPoint) {
        self.mouse.move_to(&mut self.t, at);
        self.t.pump_for(MOMENT);
    }

    fn ran(&self) -> Vec<&'static str> {
        std::mem::take(&mut *self.ran.borrow_mut())
    }
}

const ROOT: [&str; 4] = ["Open", "Share", "Export", "Close"];
const SHARE: [&str; 7] = ["Open", "Share", "Mail", "Link", "More", "Export", "Close"];

/// The arrow of the reading direction opens a submenu and enters it, the other
/// one leaves it, and so does Escape, one menu at a time.
#[test]
fn the_arrows_go_into_a_submenu_and_out_of_it() {
    for (direction, into, out) in [
        (TextDirection::Ltr, "ArrowRight", "ArrowLeft"),
        (TextDirection::Rtl, "ArrowLeft", "ArrowRight"),
    ] {
        for back in [out, "Escape"] {
            let mut menu = open(direction);
            assert_eq!(menu.lines(), ROOT);
            menu.press(&[into]);
            assert_eq!(menu.lines(), ROOT, "Open has no submenu");
            menu.press(&["ArrowDown", into]);
            assert_eq!(menu.lines(), SHARE);
            assert!(menu.is_on("Mail"));
            let (share, mail) = (menu.center("Share"), menu.center("Mail"));
            assert_eq!(mail.x > share.x, direction == TextDirection::Ltr);
            assert!((mail.y - share.y).abs() < 1.0, "beside its line");
            menu.press(&["ArrowUp", into]);
            assert!(menu.is_on("Print"), "from the last line round");
            menu.press(&[back]);
            assert_eq!(menu.lines(), SHARE);
            assert!(menu.is_on("More"));
            menu.press(&[back]);
            assert_eq!(menu.lines(), ROOT);
            assert!(menu.is_on("Share"));
            menu.press(&["Escape"]);
            assert_eq!(menu.lines(), [""; 0]);
            assert_eq!(menu.ran(), [""; 0]);
            menu.t.finish();
        }
    }
}

/// Choosing an entry of a submenu closes every menu and performs it, and its
/// key performs it from the menu around it.
#[test]
fn an_entry_of_a_submenu_closes_the_whole_menu() {
    let mut menu = open(TextDirection::Ltr);
    menu.press(&["S", "Enter", "Enter"]);
    assert_eq!(menu.lines(), [""; 0]);
    assert_eq!(menu.ran(), ["Mail"]);
    menu.press(&["Enter", "Control+l"]);
    assert_eq!(menu.lines(), [""; 0]);
    assert_eq!(menu.ran(), ["Link"]);
    menu.t.finish();
}

/// A submenu says that it is one and whether it is open, and a tap opens it.
#[test]
fn a_tap_opens_a_submenu_that_says_so() {
    let mut menu = open(TextDirection::Ltr);
    let expanded = |is| {
        let mut state = StateFilter::default();
        state.expanded = Some(is);
        item("Share").state(state)
    };
    assert!(menu.finds(expanded(false)));
    menu.t.tap(&Find::from_locator(item("Share")));
    menu.settle();
    assert_eq!(menu.lines(), SHARE);
    assert!(menu.finds(expanded(true)));
    assert!(menu.is_on("Share"), "the keyboard goes on from its line");
    menu.t.tap(&Find::from_locator(item("Link")));
    menu.settle();
    assert_eq!(menu.ran(), ["Link"]);
    menu.t.finish();
}

/// A reader opens a submenu and closes it by the two actions its line offers, one after the other,
/// and the focus stays on the line.
///
/// Red-check: leave a submenu a reader asks to close.
/// ```diff
/// src/popup_menu.rs
/// -                    move |_ctx| closes.close(),
/// +                    move |_ctx| closes.open(false),
/// ```
#[test]
fn a_reader_opens_a_submenu_and_closes_it() {
    let mut menu = open(TextDirection::Ltr);
    let share = Find::from_locator(item("Share"));
    for _ in 0..2 {
        menu.t.semantics_action(&share, ActionName::Expand);
        menu.settle();
        assert_eq!(menu.lines(), SHARE);
        menu.t.semantics_action(&share, ActionName::Collapse);
        menu.settle();
        assert_eq!(menu.lines(), ROOT);
        assert!(menu.is_on("Share"));
    }
    menu.t.finish();
}

/// The pointer opens a submenu as it rests on its line, not on its way over
/// it, and another line closes it.
#[test]
fn the_pointer_opens_a_submenu_as_it_rests() {
    let mut menu = open(TextDirection::Ltr);
    for label in ["Open", "Share", "Export", "Close"] {
        menu.point_at(label);
    }
    menu.rest();
    assert_eq!(menu.lines(), ROOT, "on its way to Close");
    menu.point_at("Share");
    menu.move_to(LogicalPoint::new(5.0, 595.0));
    menu.rest();
    assert_eq!(menu.lines(), ROOT, "it left the menu");
    menu.point_at("Share");
    assert_eq!(menu.lines(), ROOT, "not at once");
    menu.rest();
    assert_eq!(menu.lines(), SHARE);
    menu.point_at("Open");
    menu.settle();
    assert_eq!(menu.lines(), ROOT, "at once");
    menu.t.finish();
}

/// The keyboard still works the menu around a submenu the pointer opened: Escape
/// closes the submenu alone, and so does a step to another line.
#[test]
fn the_keyboard_closes_a_submenu_the_pointer_opened() {
    for key in ["Escape", "ArrowDown"] {
        let mut menu = open(TextDirection::Ltr);
        menu.point_at("Share");
        menu.rest();
        assert_eq!(menu.lines(), SHARE, "{key}");
        menu.press(&[key]);
        assert_eq!(menu.lines(), ROOT, "{key}");
        menu.t.finish();
    }
}

/// On its way to an open submenu the pointer crosses other lines, and the
/// submenu stays; it closes when the pointer turns or stops there.
#[test]
fn the_pointer_goes_to_a_submenu_across_other_lines() {
    let mut menu = open(TextDirection::Ltr);
    menu.point_at("Share");
    menu.rest();
    let (from, to) = (menu.center("Share"), menu.center("More"));
    let way = |part: f64| {
        LogicalPoint::new(
            from.x + (to.x - from.x) * part,
            from.y + (to.y - from.y) * part,
        )
    };
    for step in 1..=10 {
        menu.move_to(way(f64::from(step) / 10.0));
        assert_eq!(menu.lines(), SHARE, "step {step}");
    }
    menu.rest();
    assert!(menu.lines().contains(&"Print"), "More opens in its turn");

    // Back, and across Export again, where the pointer turns down.
    menu.point_at("Share");
    menu.settle();
    let near = menu.center("Export");
    menu.move_to(LogicalPoint::new(near.x, near.y));
    menu.settle();
    menu.rest();
    let mut on_export = ROOT.to_vec();
    on_export.insert(3, "PDF");
    assert_eq!(menu.lines(), on_export);
    menu.t.finish();

    // It stops on Export on its way, which Share outlives by a moment.
    let mut menu = open(TextDirection::Ltr);
    // Two rows down and one menu aside: on Export, and short of the edge.
    let part = 0.4;
    let on_its_way = |menu: &mut Menu| {
        menu.point_at("Share");
        menu.rest();
        for step in [0.1, 0.2, 0.3, part] {
            menu.move_to(way(step));
        }
        menu.settle();
        assert_eq!(menu.lines(), SHARE, "it may go on");
    };
    on_its_way(&mut menu);
    menu.rest();
    menu.rest();
    assert_eq!(menu.lines(), on_export, "it stopped");

    // It turns down inside Export, and Share does not wait.
    on_its_way(&mut menu);
    let turned = way(part);
    for down in [3.0, 6.0] {
        menu.move_to(LogicalPoint::new(turned.x, turned.y + down));
    }
    menu.settle();
    assert_eq!(menu.lines(), ROOT, "it turned");
    menu.t.finish();
}

/// The menu of a bar has submenus: the arrows go into one, and from a line
/// without one on to the next title.
#[test]
fn the_arrows_of_a_bar_go_through_submenus() {
    let bar = MenuBar::new(SizedBox::new(10.0, 10.0))
        .file(entries())
        .edit([command("Undo").into()]);
    let mut menu = mount(bar, TextDirection::Ltr);
    menu.press(&["F10", "ArrowDown", "ArrowDown", "ArrowRight"]);
    assert_eq!(menu.lines(), SHARE);
    assert!(menu.is_on("Mail"));
    menu.press(&["ArrowRight"]);
    assert_eq!(menu.lines(), [""; 0]);
    assert!(menu.is_on("Undo"));
    menu.press(&["ArrowLeft"]);
    assert_eq!(menu.lines(), ROOT);
    menu.press(&["Escape", "Escape", "Control+l"]);
    assert_eq!(menu.ran(), ["Link"], "with no menu open");
    menu.t.finish();
}

/// A mouse left lying where a menu opens does not work it: the keyboard has
/// the focus until the mouse moves.
#[test]
fn a_still_mouse_opens_nothing() {
    for under in ["Share", "More"] {
        let mut menu = open(TextDirection::Ltr);
        menu.press(&["ArrowDown", "ArrowRight"]);
        let at = menu.center(under);
        menu.press(&["Escape", "Escape"]);
        menu.move_to(at);
        menu.press(&["Enter", "ArrowDown"]);
        menu.rest();
        assert_eq!(menu.lines(), ROOT, "over {under}");
        menu.press(&["ArrowRight"]);
        menu.rest();
        assert_eq!(menu.lines(), SHARE, "over {under}");
        assert!(menu.is_on("Mail"), "over {under}");
        menu.t.finish();
    }
}

/// A pointer that comes back from a submenu to another line is not on its way
/// there, on either side.
#[test]
fn the_pointer_comes_back_from_a_submenu() {
    for direction in [TextDirection::Ltr, TextDirection::Rtl] {
        let mut menu = open(direction);
        menu.point_at("Share");
        menu.rest();
        let (share, mail, close) = (
            menu.center("Share"),
            menu.center("Mail"),
            menu.center("Close"),
        );
        let near = |part: f64| LogicalPoint::new(share.x + (mail.x - share.x) * part, mail.y);
        menu.move_to(near(0.8));
        menu.move_to(near(1.0));
        menu.move_to(near(0.8));
        assert_eq!(menu.lines(), SHARE);
        menu.move_to(close);
        menu.settle();
        assert_eq!(menu.lines(), ROOT, "{direction:?}: at once");
        menu.t.finish();
    }
}

/// A submenu with nothing in it is not shown, and neither is the line beside
/// it that would part it from nothing.
#[test]
fn a_submenu_of_nothing_is_not_shown() {
    let anchor = MenuAnchor::new(|menu, _ctx| {
        SizedBox::new(100.0, 40.0)
            .child(RawButton::new(Text::new("Menu")).on_pressed(move |ctx| menu.toggle(ctx)))
    })
    .item(MenuEntry::submenu("Share", [MenuEntry::separator()]))
    .item(MenuEntry::separator())
    .item(command("Open"));
    let mut menu = mount(
        Align::new(Alignment::TOP_CENTER).child(anchor),
        TextDirection::Ltr,
    );
    menu.press(&["Tab", "Enter"]);
    assert_eq!(menu.lines(), ["Open"]);
    menu.t.finish();
}

/// A menu of 20 lines, "Line 0" to "Line 19", of which the 6th and the last have a submenu, open
/// in the middle of a window that has room for 12 of them. `Menu::lines` does not list them.
fn open_long() -> Menu {
    let labels = (0..20).map(|at| &*Box::leak(format!("Line {at}").into_boxed_str()));
    let anchor = labels.enumerate().fold(
        MenuAnchor::new(|menu, _ctx| {
            SizedBox::new(100.0, 40.0)
                .child(RawButton::new(Text::new("Menu")).on_pressed(move |ctx| menu.toggle(ctx)))
        }),
        |anchor, (at, label)| match at {
            5 => anchor.item(MenuEntry::submenu(label, [command("Fifth").into()])),
            19 => anchor.item(MenuEntry::submenu(label, [command("Last").into()])),
            _ => anchor.item(command(label)),
        },
    );
    let mut menu = mount(
        Align::new(Alignment::TOP_CENTER).child(anchor),
        TextDirection::Ltr,
    );
    menu.press(&["Tab", "Enter"]);
    menu
}

impl Menu {
    /// The top and the bottom of a line, or of the menu named by its role.
    fn span(&mut self, at: Locator) -> (f64, f64) {
        let at = self.t.rect(&Find::from_locator(at));
        (at.y, at.y + at.height)
    }

    fn wheel(&mut self, by: f64) {
        let at = LogicalPoint::new(400.0, 300.0);
        let turned = Wheel::at(at).scroll(0.0, by);
        self.t.perform(&Gesture::new().wheel(turned).build());
        self.settle();
    }
}

/// A menu with more lines than its window has room for stays inside the window, and the wheel
/// and the keyboard bring the lines past its end into view.
///
/// Red-check: without a scroll view the lines past the window's end are out of reach.
/// ```diff
/// src/popup_menu.rs
/// -        let mut lines = SingleChildScrollView::new()
/// -            .part_of_menu()
/// -            .child(column)
/// -            .boxed();
/// +        let mut lines = column.boxed();
/// ```
#[test]
fn a_menu_longer_than_the_window_scrolls() {
    let mut menu = open_long();
    let (top, bottom) = menu.span(Locator::role(Role::Menu));
    assert!(top >= 0.0 && bottom <= 600.0, "{top} to {bottom}");
    menu.wheel(200.0);
    menu.wheel(1000.0);
    let (first, last) = menu.span(item("Line 18"));
    assert!(first >= top && last <= bottom, "{first} to {last}");
    let at = menu.center("Line 18");
    menu.mouse.press(&mut menu.t, at);
    menu.mouse.release(&mut menu.t);
    menu.settle();
    assert_eq!(menu.ran(), ["Line 18"]);

    menu.press(&["Enter", "End"]);
    let (first, last) = menu.span(item("Line 19"));
    assert!(first >= top && last <= bottom, "{first} to {last}");
    menu.press(&["ArrowUp", "Enter"]);
    assert_eq!(menu.ran(), ["Line 18"], "the arrows go from line to line");
    menu.t.finish();
}

/// The submenu of a line that scrolls into view as it opens stands beside the line, and a scroll
/// of the menu around it closes the submenu.
///
/// Red-check: left open, it hangs beside another line.
/// ```diff
/// src/popup_menu/submenus.rs
/// -        if change == ScrollChange::Started {
/// +        if false && change == ScrollChange::Started {
/// ```
#[test]
fn a_submenu_of_a_menu_that_scrolls_stands_beside_its_line() {
    let mut menu = open_long();
    let (top, _) = menu.span(Locator::role(Role::Menu));
    let (_, bottom) = menu.span(item("Line 5"));
    // 20 px of the line are left at the top of the menu, which a key opened: the pointer that
    // rests on them gives the line a focus that is shown.
    menu.wheel(bottom - top - 20.0);
    let (_, cut) = menu.span(item("Line 5"));
    menu.move_to(LogicalPoint::new(400.0, cut - 10.0));
    menu.rest();
    let (line, shown) = menu.span(item("Line 5"));
    assert!(shown > cut, "the line came into view: {cut}, then {shown}");
    let (submenu, _) = menu.span(item("Fifth"));
    assert!((line - submenu).abs() < 1.0, "{line} and {submenu}");

    menu.wheel(-60.0);
    assert!(!menu.finds(item("Fifth")), "the scroll closed it");
    menu.t.finish();
}

/// A finger that scrolls the menu leaves the focus on its line, and Space chooses that line
/// instead of scrolling a page.
///
/// Red-check: the scroll view would take the focus as it is dragged, above the keys of the menu.
/// ```diff
/// src/scroll/scrollable.rs
/// -        !self.part_of_control && !self.leaves_keys
/// +        !self.part_of_control
/// ```
/// It would take Space for a page down.
/// ```diff
/// src/scroll/scrollable.rs
/// -            if leaves_keys {
/// +            if false && leaves_keys {
/// ```
#[test]
fn a_dragged_menu_keeps_its_keys() {
    let mut menu = open_long();
    menu.press(&["Home"]);
    let (before, _) = menu.span(item("Line 8"));
    let finger = HeldPointer::touch();
    finger.press(&mut menu.t, LogicalPoint::new(400.0, 400.0));
    for y in [370.0, 340.0, 310.0, 300.0] {
        finger.move_to(&mut menu.t, LogicalPoint::new(400.0, y));
    }
    finger.release(&mut menu.t);
    menu.rest();
    let (after, _) = menu.span(item("Line 8"));
    assert!(after < before - 50.0, "scrolled: {before}, then {after}");

    menu.press(&["ArrowDown"]);
    assert!(
        menu.is_on("Line 1"),
        "the line after the one that had the focus"
    );
    menu.press(&[" "]);
    assert_eq!(menu.ran(), ["Line 1"]);
    menu.t.finish();
}

/// The line that has the focus comes back into view as a key opens its submenu, which stands
/// beside it.
///
/// Red-check: without that the submenu hangs beside a line nobody sees.
/// ```diff
/// src/popup_menu/submenus.rs
/// -        if enters && self.brings_into_view(opener) {
/// +        if false && enters && self.brings_into_view(opener) {
/// ```
#[test]
fn a_key_opens_the_submenu_of_a_line_scrolled_out_of_view() {
    let mut menu = open_long();
    menu.press(&["Home", "ArrowDown", "ArrowDown", "ArrowDown", "ArrowDown"]);
    menu.press(&["ArrowDown"]);
    let (top, bottom) = menu.span(item("Line 5"));
    menu.wheel(1000.0);
    menu.press(&["ArrowRight"]);
    let (line, end) = menu.span(item("Line 5"));
    assert_eq!(end - line, bottom - top, "the whole line is in view");
    let (submenu, _) = menu.span(item("Fifth"));
    assert!((line - submenu).abs() < 1.0, "{line} and {submenu}");
    assert!(menu.is_on("Fifth"));
    menu.t.finish();
}

/// A submenu that scrolls stays open: only what hangs from its own lines closes.
///
/// Red-check: a scroll counted as the first menu's would close the submenu under the pointer.
/// ```diff
/// src/popup_menu.rs
/// -                .on_scroll(move |_ctx, scrolled| submenus.scrolled(depth, scrolled.change))
/// +                .on_scroll(move |_ctx, scrolled| submenus.scrolled(depth * 0, scrolled.change))
/// ```
#[test]
fn a_submenu_that_scrolls_stays_open() {
    let labels = (0..20).map(|at| &*Box::leak(format!("Line {at}").into_boxed_str()));
    let nested = MenuEntry::submenu("Nested", [command("Deep").into()]);
    let lines = [nested]
        .into_iter()
        .chain(labels.map(|label| command(label).into()));
    let anchor = MenuAnchor::new(|menu, _ctx| {
        SizedBox::new(100.0, 40.0)
            .child(RawButton::new(Text::new("Menu")).on_pressed(move |ctx| menu.toggle(ctx)))
    })
    .item(MenuEntry::submenu("Long", lines));
    let mut menu = mount(
        Align::new(Alignment::TOP_CENTER).child(anchor),
        TextDirection::Ltr,
    );
    menu.press(&["Tab", "Enter", "ArrowRight", "ArrowRight"]);
    assert!(menu.is_on("Deep"));
    let at = menu.center("Line 5");
    let turned = Wheel::at(at).scroll(0.0, 60.0);
    menu.t.perform(&Gesture::new().wheel(turned).build());
    menu.settle();
    assert!(
        !menu.finds(item("Deep")),
        "the scroll closed what hung there"
    );
    assert!(menu.finds(item("Line 5")));
    menu.t.finish();
}

/// Most platforms' readers have the one request to activate a line: it opens a submenu and closes
/// it. Requests that come before the next frame each find the line as the one before left it.
///
/// Red-check: open a submenu that is open already.
/// ```diff
/// src/popup_menu.rs
/// -                .on_click(move |_ctx| turns.toggle());
/// +                .on_click(move |_ctx| turns.open(false));
/// ```
#[test]
fn a_reader_that_activates_a_line_turns_its_submenu() {
    let anchor = entries().into_iter().fold(
        MenuAnchor::new(|menu, _ctx| {
            SizedBox::new(100.0, 40.0)
                .child(RawButton::new(Text::new("Menu")).on_pressed(move |ctx| menu.toggle(ctx)))
        }),
        MenuAnchor::item,
    );
    let mut laid = lay_out(
        WidgetsApp::new(Align::new(Alignment::TOP_CENTER).child(anchor)),
        tight(800.0, 600.0),
    );
    laid.enable_semantics();
    laid.tick();
    let ask = |laid: &LaidOut, label: &str, action| {
        let tree = laid.a11y_tree().expect("published semantics");
        let node = tree.find_by_label(label).expect("one line");
        laid.invoke_semantics_action(ActionRequest {
            action,
            target_tree: TreeId::ROOT,
            target_node: node.id(),
            data: None,
        })
        .expect("the line offers it");
    };
    let expanded = |laid: &LaidOut| {
        let tree = laid.a11y_tree().expect("published semantics");
        let share = tree.find_by_label("Share").expect("one line");
        share.raw().is_expanded()
    };
    ask(&laid, "Menu", Action::Click);
    laid.tick();
    for is_open in [true, false, true] {
        ask(&laid, "Share", Action::Click);
        laid.tick();
        assert_eq!(expanded(&laid), Some(is_open));
    }
    for _ in 0..2 {
        ask(&laid, "Share", Action::Collapse);
    }
    laid.tick();
    assert_eq!(expanded(&laid), Some(false), "asked twice");
}
