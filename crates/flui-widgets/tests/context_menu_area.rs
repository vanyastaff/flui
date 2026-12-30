//! `ContextMenuArea`: the theme-free menu every context-menu trigger opens.
//! Where it opens for each trigger (flipping at the window's edges and
//! mirrored right-to-left), the keys that move inside it, what closes it and
//! where the focus goes then, a command that panics, and what assistive
//! technology reads, and the menu's long press handing its contact to a drag.
//! Its rows of the input-path matrix sit with the other behavioural widgets'
//! in `gesture_alternatives`.
//!
//! The placement from a pointer, the keys inside the menu, the unmounting of
//! the area, the reading direction and colour of the labels and the hand-off to a drag run
//! on the scenario `Tester`. The rest keep the widget harness for a read or
//! verb the tester lacks, which the `Harness` entry of `docs/gaps.md` lists:
//! `assistive_technology_reads_a_menu_of_menu_items` and
//! `a_missing_navigator_is_reported` send a node an action; `escape_and_an_outside_tap_close_the_menu_and_restore_focus`
//! reads the focus through a node's custom actions;
//! `a_panicking_item_leaves_no_menu_open` takes a panic out of a step;
//! the matrix rows are built on the harness by `flui_testing::gesture_alternatives`.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use flui_foundation::TextDirection;
use flui_foundation::geometry::{EdgeInsets, Offset};
use flui_interaction::drag::{DragItem, DragTrigger};
use flui_painting::styling::Color;
use flui_platform::input::keyboard::{Code, Key, KeyEvent, KeyPress, KeyState, NamedKey};
use flui_platform::input::pointer::PointerButton;
use flui_platform::{EventTime, KeyboardPlacement, SoftKeyboard, TargetPlatform, WindowInsets};
use flui_protocol::geometry::{LogicalPoint, LogicalRect};
use flui_protocol::input::PointerButton as WireButton;
use flui_protocol::locator::Locator;
use flui_protocol::wire::{ActionName, Role as WireRole};
use flui_testing::a11y::{A11yRect, A11yTree, Action, ActionRequest, Role, TreeId};
use flui_testing::gesture_alternatives::{
    AlternativesSubject, GestureAlternativesCheck, assert_gesture_alternatives,
};
use flui_testing::replay::{MouseScript, PointerScript};
use flui_testing::scenario::tree::nodes_below_window;
use flui_testing::scenario::{Find, TestWindow, Tester, WindowSpec, find};
use flui_testing::widgets::SharedSignal;
use flui_view::BoxedView;
use flui_view::environment::PlatformConvention;
use flui_view::prelude::*;
use flui_widgets::__test_access::{Navigator, NavigatorHandle};
use flui_widgets::{
    Actions, Alternative, AlternativeKind, CallbackAction, ColoredBox, CommandAppearance,
    ContextMenuArea, Directionality, DragCommands, Draggable, GestureAlternatives,
    GestureAlternativesError, GestureCommand, Intent, MenuEntry, MenuSpec, Padding, PageRoute,
    Positioned, SingleActivator, SizedBox, Stack, WidgetsApp,
};

use crate::common::paragraphs::paragraph_with;
use crate::common::{LaidOut, lay_out, tight};
use flui_testing::scenario::HeldPointer;

/// Delete the message.
#[derive(Clone, Copy, Debug)]
struct Delete;
impl Intent for Delete {}

/// Archive the message.
#[derive(Clone, Copy, Debug)]
struct Archive;
impl Intent for Archive {}

/// Pin the message; its action panics in a scene that asks for it.
#[derive(Clone, Copy, Debug)]
struct Pin;
impl Intent for Pin {}

const DELETE: &str = "Delete Alice";
const ARCHIVE: &str = "Archive Alice";
const PIN: &str = "Pin Alice";
const ROW: (f64, f64) = (300.0, 50.0);

/// What the commands did, in order.
type Log = Rc<RefCell<Vec<&'static str>>>;

/// How a scene is laid out.
#[derive(Clone, Copy)]
struct Scene {
    direction: TextDirection,
    /// Where the row's top-left corner is in the page.
    row: Offset<f64>,
    /// How far the navigator is inset from the window on each side.
    inset: (f64, f64),
    /// Whether Pin's action panics.
    pin_panics: bool,
    /// Whether Pin is a choice, and on.
    pin_is_on: bool,
}

impl Scene {
    const fn new() -> Self {
        Self {
            direction: TextDirection::Ltr,
            row: Offset::new(0.0, 0.0),
            inset: (0.0, 0.0),
            pin_panics: false,
            pin_is_on: false,
        }
    }

    const fn pin_is_on(mut self) -> Self {
        self.pin_is_on = true;
        self
    }

    const fn rtl(mut self) -> Self {
        self.direction = TextDirection::Rtl;
        self
    }

    const fn row_at(mut self, x: f64, y: f64) -> Self {
        self.row = Offset::new(x, y);
        self
    }

    const fn inset(mut self, horizontal: f64, vertical: f64) -> Self {
        self.inset = (horizontal, vertical);
        self
    }

    const fn pin_panics(mut self) -> Self {
        self.pin_panics = true;
        self
    }

    /// Alice's area, with Delete, Archive and Pin.
    fn area() -> ContextMenuArea {
        Self::area_with(GestureCommand::new(PIN, Pin))
    }

    fn area_with(pin: GestureCommand) -> ContextMenuArea {
        ContextMenuArea::try_new(
            GestureCommand::new(DELETE, Delete),
            [GestureCommand::new(ARCHIVE, Archive).into(), pin.into()],
        )
        .expect("three labelled commands")
        .target("Alice")
        .child(SizedBox::new(ROW.0, ROW.1))
    }

    /// The alternatives the area mounts, as `assert_gesture_alternatives`
    /// reads them.
    fn alternatives() -> GestureAlternatives {
        GestureAlternatives::try_new(Alternative::ContextMenu(
            MenuSpec::new(GestureCommand::new(DELETE, Delete), |_ctx, _request| {})
                .item(GestureCommand::new(ARCHIVE, Archive))
                .item(GestureCommand::new(PIN, Pin)),
        ))
        .expect("three labelled commands")
        .target("Alice")
    }

    /// The scene's view, with the area shown while `shown` is true, and the
    /// log its commands write.
    fn view(self, shown: &SharedSignal<bool>) -> (BoxedView, Log) {
        let log: Log = Rc::default();
        let navigator = NavigatorHandle::new(flui_foundation::BuildPhase::default());
        let (page_log, shown) = (Rc::clone(&log), shown.clone());
        navigator.seed_initial(PageRoute::<()>::new(move |_, _, _| {
            let pin = GestureCommand::new(PIN, Pin);
            let pin = if self.pin_is_on {
                pin.checked(true)
            } else {
                pin
            };
            let row = Shown {
                shown: shown.clone(),
                child: Self::area_with(pin).boxed(),
            };
            let (delete, archive, pin) = (
                Rc::clone(&page_log),
                Rc::clone(&page_log),
                Rc::clone(&page_log),
            );
            let pin_panics = self.pin_panics;
            Directionality::new(
                self.direction,
                Actions::new(Stack::new(vec![
                    Positioned::new(row)
                        .left(self.row.dx)
                        .top(self.row.dy)
                        .boxed(),
                ]))
                .action(CallbackAction::new(move |_ctx, _: &Delete| {
                    delete.borrow_mut().push(DELETE);
                }))
                .action(CallbackAction::new(move |_ctx, _: &Archive| {
                    archive.borrow_mut().push(ARCHIVE);
                }))
                .action(CallbackAction::new(move |_ctx, _: &Pin| {
                    assert!(!pin_panics, "pinning failed");
                    pin.borrow_mut().push(PIN);
                })),
            )
            .boxed()
        }));
        let view = Padding::symmetric(self.inset.0, self.inset.1)
            .child(Navigator::new(navigator))
            .boxed();
        (view, log)
    }

    /// Alice's area as the home of a `WidgetsApp`, whose navigator shows the
    /// menu, mounted like [`Self::mount`].
    fn mount_as_app_home() -> Mounted {
        let log: Log = Rc::default();
        let delete = Rc::clone(&log);
        let home =
            Actions::new(Self::area()).action(CallbackAction::new(move |_ctx, _: &Delete| {
                delete.borrow_mut().push(DELETE);
            }));
        let mut laid = lay_out(flui_widgets::WidgetsApp::new(home), tight(400.0, 300.0));
        laid.enable_semantics();
        laid.pump();
        Mounted { laid, log }
    }

    /// The scene mounted in a 400 × 300 window, semantics on.
    fn mount(self) -> Mounted {
        let shown = SharedSignal::new(true);
        let (view, log) = self.view(&shown);
        let mut laid = lay_out(view, tight(400.0, 300.0));
        laid.enable_semantics();
        laid.pump();
        Mounted { laid, log }
    }
}

/// A mounted scene.
struct Mounted {
    laid: LaidOut,
    log: Log,
}

impl Mounted {
    fn tree(&self) -> A11yTree {
        self.laid.a11y_tree().expect("semantics enabled")
    }

    fn settle(&mut self) {
        for _ in 0..4 {
            self.laid.pump_for(Duration::from_millis(16));
        }
    }

    fn replay(&mut self, script: &PointerScript) {
        self.laid.replay(script);
        self.settle();
    }

    fn secondary_click(&mut self, at: Offset<f64>) {
        let click = MouseScript::new("secondary click")
            .press_button(at, PointerButton::SECONDARY)
            .wait(Duration::from_millis(16))
            .release()
            .build()
            .expect("the click releases its button");
        self.replay(&click);
    }

    fn click(&mut self, at: Offset<f64>) {
        let click = MouseScript::new("click")
            .press(at)
            .wait(Duration::from_millis(16))
            .release()
            .build()
            .expect("the click releases its button");
        self.replay(&click);
    }

    fn key(&mut self, key: NamedKey) {
        let manager = self.laid.focus_manager();
        for state in [KeyState::Down(KeyPress::First), KeyState::Up] {
            let event = KeyEvent::new(
                state,
                Key::Named(key),
                Code::Unidentified,
                EventTime::from_nanos(0),
            );
            let _ = manager.dispatch_key_event(&event);
        }
        self.settle();
    }

    /// Tab until the row has focus.
    fn focus_row(&mut self) {
        for _ in 0..8 {
            self.key(NamedKey::Tab);
            if self.focus_is_on_row() {
                return;
            }
        }
        panic!("Tab never reaches the row:\n{}", self.tree().describe());
    }

    /// Open the menu through the alternatives' `ShowContextMenu`.
    fn show_context_menu(&mut self) {
        let row = {
            let tree = self.tree();
            tree.nodes()
                .find(|node| node.supports_action(Action::ShowContextMenu))
                .expect("the row offers ShowContextMenu")
                .id()
        };
        self.laid
            .invoke_semantics_action(ActionRequest {
                action: Action::ShowContextMenu,
                target_tree: TreeId::ROOT,
                target_node: row,
                data: None,
            })
            .expect("the row takes ShowContextMenu");
        self.settle();
    }

    fn focus_is_on_row(&self) -> bool {
        self.tree().focus().is_some_and(|node| {
            node.raw()
                .custom_actions()
                .iter()
                .any(|action| action.description == DELETE)
        })
    }

    fn focused_label(&self) -> Option<String> {
        self.tree()
            .focus()
            .and_then(|node| node.label().map(str::to_owned))
    }

    /// The open menu's window bounds; `None` while no menu is open.
    fn menu(&self) -> Option<A11yRect> {
        let tree = self.tree();
        let menu = tree.find(Role::Menu).ok()?;
        tree.window_bounds(&menu)
    }

    fn item(&self, label: &str) -> A11yRect {
        let tree = self.tree();
        let item = tree
            .find_by_role_and_label(Role::MenuItem, label)
            .unwrap_or_else(|error| panic!("{label} is an item of the open menu: {error}"));
        tree.window_bounds(&item).expect("the item has bounds")
    }

    fn item_center(&self, label: &str) -> Offset<f64> {
        let bounds = self.item(label);
        Offset::new(
            f64::midpoint(bounds.x0, bounds.x1),
            f64::midpoint(bounds.y0, bounds.y1),
        )
    }

    /// Whether assistive technology reaches the row.
    fn row_is_reachable(&self) -> bool {
        self.tree().nodes().any(|node| {
            node.raw()
                .custom_actions()
                .iter()
                .any(|action| action.description == DELETE)
        })
    }
}

/// A scene mounted on the scenario tester, semantics on.
struct Live {
    t: Tester,
    log: Log,
    shown: SharedSignal<bool>,
}

impl Live {
    /// `view`, in a 400 × 300 window.
    fn over(view: impl IntoView, log: Log, shown: SharedSignal<bool>) -> Self {
        Self::over_in(view, log, shown, WindowSpec::new(400, 300))
    }

    /// `view`, in the window `window` describes.
    fn over_in(
        view: impl IntoView,
        log: Log,
        shown: SharedSignal<bool>,
        window: WindowSpec,
    ) -> Self {
        Self {
            t: Tester::mount_in(view, TestWindow::new(window)),
            log,
            shown,
        }
    }

    fn settle(&mut self) {
        for _ in 0..4 {
            self.t.pump_for(Duration::from_millis(16));
        }
    }

    fn secondary_click(&mut self, at: LogicalPoint) {
        let mouse = HeldPointer::mouse();
        mouse.press_button(&mut self.t, at, WireButton::Secondary);
        self.t.pump_for(Duration::from_millis(16));
        mouse.release_button(&mut self.t, WireButton::Secondary);
        self.settle();
    }

    /// Open the menu as assistive technology does.
    fn show_context_menu(&mut self) {
        let row = Find::from_locator(Locator::role(WireRole::Group).name("Alice"));
        self.t.semantics_action(&row, ActionName::ShowContextMenu);
        self.settle();
    }

    fn click(&mut self, at: LogicalPoint) {
        let mouse = HeldPointer::mouse();
        mouse.press(&mut self.t, at);
        self.t.pump_for(Duration::from_millis(16));
        mouse.release(&mut self.t);
        self.settle();
    }

    fn key(&mut self, key: &str) {
        self.t.press_keys(&[key]);
        self.settle();
    }

    /// The label of the element holding the focus.
    fn focused_label(&mut self) -> Option<String> {
        let tree = self.t.snapshot();
        nodes_below_window(&tree)
            .into_iter()
            .find(|node| node.focused)
            .and_then(|node| node.name.clone())
    }

    /// The open menu's window rectangle; `None` while no menu is open.
    fn menu(&mut self) -> Option<LogicalRect> {
        let menu = find::role(WireRole::Menu);
        if self.t.find_all(&menu.clone().all()).is_empty() {
            return None;
        }
        Some(self.t.rect(&menu))
    }

    fn item(&mut self, label: &str) -> LogicalRect {
        self.t.rect(&Find::from_locator(
            Locator::role(WireRole::MenuItem).name(label),
        ))
    }
}

impl Scene {
    /// The scene on the scenario tester.
    fn live(self) -> Live {
        let shown = SharedSignal::new(true);
        let (view, log) = self.view(&shown);
        Live::over(view, log, shown)
    }

    /// The scene on the scenario tester, in the window `window` describes.
    fn live_in(self, window: WindowSpec) -> Live {
        let shown = SharedSignal::new(true);
        let (view, log) = self.view(&shown);
        Live::over_in(view, log, shown, window)
    }
}

// ============================================================================
// Placement
// ============================================================================

/// How a placement row opens the menu.
#[derive(Clone, Copy, Debug)]
enum Trigger {
    SecondaryClick(f64, f64),
    LongPress(f64, f64),
}

/// Which edges of the menu a placement row pins, in window coordinates.
#[derive(Clone, Copy, Debug)]
struct Edges {
    left: Option<f64>,
    right: Option<f64>,
    top: Option<f64>,
    bottom: Option<f64>,
}

const fn edges(
    left: Option<f64>,
    right: Option<f64>,
    top: Option<f64>,
    bottom: Option<f64>,
) -> Edges {
    Edges {
        left,
        right,
        top,
        bottom,
    }
}

/// Whether the menu with edges `menu` (left, right, top, bottom) stands where
/// `expected` pins it, inside the window.
fn assert_placed(name: &str, menu: (f64, f64, f64, f64), expected: Edges) {
    let close = |actual: f64, expected: Option<f64>| {
        expected.is_none_or(|expected| (actual - expected).abs() < 0.5)
    };
    let (x0, x1, y0, y1) = menu;
    assert!(
        close(x0, expected.left)
            && close(x1, expected.right)
            && close(y0, expected.top)
            && close(y1, expected.bottom),
        "{name}: the menu is at {menu:?}, expected {expected:?}"
    );
    assert!(
        x0 >= -0.5 && x1 <= 400.5 && y0 >= -0.5 && y1 <= 300.5,
        "{name}: the menu stays inside the window: {menu:?}"
    );
}

/// A pointer opens the menu where it points: at the pointer, growing towards
/// the trailing side and down; flipped across that point at a window edge
/// without room; mirrored right-to-left; and placed in the overlay's own
/// space when the navigator does not start at the window's corner.
///
/// Red-check: grow the menu the same way whatever the reading direction
/// (the right-to-left row grows rightwards from the click).
/// ```diff
/// src/popup_menu.rs
/// -        let mut anchor = PageAnchor::new(anchor, menu_placement(), self.direction);
/// +        let mut anchor = PageAnchor::new(anchor, menu_placement(), TextDirection::Ltr);
/// ```
pub(crate) fn the_menu_opens_where_the_pointer_points() {
    let rows: [(&str, Scene, Trigger, Edges); 7] = [
        (
            "a secondary click",
            Scene::new(),
            Trigger::SecondaryClick(150.0, 25.0),
            edges(Some(150.0), None, Some(25.0), None),
        ),
        (
            "a long press",
            Scene::new(),
            Trigger::LongPress(150.0, 25.0),
            edges(Some(150.0), None, Some(25.0), None),
        ),
        (
            "a click by the right edge flips left",
            Scene::new().row_at(100.0, 0.0),
            Trigger::SecondaryClick(390.0, 25.0),
            edges(None, Some(390.0), Some(25.0), None),
        ),
        (
            "a click by the bottom edge flips up",
            Scene::new().row_at(0.0, 250.0),
            Trigger::SecondaryClick(150.0, 290.0),
            edges(Some(150.0), None, None, Some(290.0)),
        ),
        (
            "right-to-left grows leftwards",
            Scene::new().rtl(),
            Trigger::SecondaryClick(250.0, 25.0),
            edges(None, Some(250.0), Some(25.0), None),
        ),
        (
            "right-to-left by the left edge flips right",
            Scene::new().rtl(),
            Trigger::SecondaryClick(10.0, 25.0),
            edges(Some(10.0), None, Some(25.0), None),
        ),
        (
            "an inset navigator",
            Scene::new().inset(40.0, 30.0).row_at(10.0, 10.0),
            Trigger::SecondaryClick(150.0, 60.0),
            edges(Some(150.0), None, Some(60.0), None),
        ),
    ];
    for (name, scene, trigger, expected) in rows {
        let mut live = scene.live();
        match trigger {
            Trigger::SecondaryClick(x, y) => live.secondary_click(LogicalPoint::new(x, y)),
            Trigger::LongPress(x, y) => {
                let finger = HeldPointer::touch();
                finger.press(&mut live.t, LogicalPoint::new(x, y));
                live.t.pump_for(Duration::from_secs(1));
                finger.release(&mut live.t);
                live.settle();
            }
        }
        let menu = live
            .menu()
            .unwrap_or_else(|| panic!("{name}: the menu opens"));
        assert_placed(
            name,
            (menu.x, menu.x + menu.width, menu.y, menu.y + menu.height),
            expected,
        );
        live.t.finish();
    }
}

/// The height of the menu a secondary click opens, in a 400 × 300 window.
fn menu_height() -> f64 {
    let mut live = Scene::new().live();
    live.secondary_click(LogicalPoint::new(150.0, 25.0));
    let height = live.menu().expect("the menu opens").height;
    live.t.finish();
    height
}

/// The menu keeps clear of the safe area: a click whose menu would reach
/// into the safe area under it opens the menu over the click. With room on
/// neither side of the click, the menu keeps its size and goes on the side
/// with more room, moved down to the window's top.
///
/// Red-check: place the menu in the whole overlay (the first row opens
/// under the click); shrink it to the roomier side (the second row's menu
/// is shorter).
/// ```diff
/// src/overlay/placement.rs
/// -        self.area
/// -            .within(Rect::from_ltwh(0.0, 0.0, size.width, size.height))
/// +        Rect::from_ltwh(0.0, 0.0, size.width, size.height)
/// ```
/// ```diff
/// src/popup_menu.rs
/// -        .no_fit(NoFit::Overlap)
/// +        .no_fit(NoFit::Shrink)
/// ```
pub(crate) fn the_menu_keeps_clear_of_the_safe_area_and_overlaps_on_the_roomier_side() {
    let height = menu_height();

    let safe_area = 40.0;
    let tall = (2.0 * height + 100.0).ceil();
    let click = tall - safe_area - height + 10.0;
    let mut live = Scene::new().row_at(0.0, click - 25.0).live_in(
        WindowSpec::new(400, tall as u32).safe_area(EdgeInsets::new(0.0, 0.0, safe_area, 0.0)),
    );
    live.secondary_click(LogicalPoint::new(150.0, click));
    let menu = live.menu().expect("the menu opens");
    assert!(
        (menu.y + menu.height - click).abs() < 0.5,
        "the menu stands over the click, clear of the safe area: {menu:?}"
    );
    live.t.finish();

    // Over the click is 90% of the menu's height, under it 60%.
    let short = (1.5 * height).round();
    let click = (0.6 * short).round();
    let mut live = Scene::new()
        .row_at(0.0, click - 25.0)
        .live_in(WindowSpec::new(400, short as u32));
    live.secondary_click(LogicalPoint::new(150.0, click));
    let menu = live.menu().expect("the menu opens");
    assert!(
        menu.y.abs() < 0.5 && (menu.height - height).abs() < 0.5,
        "the menu keeps its height over the click, at the window's top: {menu:?}"
    );
    live.t.finish();
}

/// An inset navigator that does not reach a window safe area does not deduct
/// that safe area from its overlay, so a menu opens at the pointer; a safe area
/// that partially overlaps the overlay deducts only the overlapping strip.
#[test]
fn an_inset_navigator_does_not_deduct_a_safe_area_it_does_not_reach() {
    let height = menu_height();

    // 1. Navigator inset 80 px top and bottom under a 60 px top/bottom safe area:
    //    neither safe area reaches the overlay, so the menu opens at the pointer.
    let inset_v = 80.0;
    let safe_area = 60.0;
    let tall = (2.0 * inset_v + height + 40.0).ceil();
    let click = inset_v + 10.0;
    let mut live = Scene::new().inset(20.0, inset_v).row_at(10.0, 0.0).live_in(
        WindowSpec::new(400, tall as u32)
            .safe_area(EdgeInsets::new(safe_area, 0.0, safe_area, 0.0)),
    );
    live.secondary_click(LogicalPoint::new(150.0, click));
    let menu = live.menu().expect("the menu opens");
    assert!(
        (menu.y - click).abs() < 0.5,
        "the menu opens at the pointer when the safe area does not reach the overlay: click={click}, menu={menu:?}"
    );
    live.t.finish();

    // 2. Navigator inset 60 px under a 100 px bottom safe area: 40 px of the
    //    safe area still overlaps the overlay, so a click within `height - 10`
    //    of the safe area flips the menu above the pointer.
    let inset_v = 60.0;
    let safe_area = 100.0;
    let tall = (2.0 * inset_v + 2.0 * height + 100.0).ceil();
    let click = tall - safe_area - height + 10.0;
    let mut live = Scene::new()
        .inset(20.0, inset_v)
        .row_at(10.0, click - inset_v - 25.0)
        .live_in(
            WindowSpec::new(400, tall as u32).safe_area(EdgeInsets::new(0.0, 0.0, safe_area, 0.0)),
        );
    live.secondary_click(LogicalPoint::new(150.0, click));
    let menu = live.menu().expect("the menu opens");
    assert!(
        (menu.y + menu.height - click).abs() < 0.5,
        "the menu flips above the click to clear the overlapping safe-area strip: click={click}, menu={menu:?}"
    );
    live.t.finish();
}

/// A menu pushed over the click by the window's bottom stays there while
/// the window grows to leave room under the click only just, and goes back
/// under the click once the room under it has some to spare.
///
/// Red-check: place the menu afresh on each layout (it goes under the click
/// at the first growth).
/// ```diff
/// src/overlay/placement.rs
/// -            self.memory.0.get(),
/// +            None,
/// ```
pub(crate) fn the_menu_keeps_its_side_until_its_preferred_side_has_room_to_spare() {
    let height = menu_height();
    let click = (height + 50.0).round();
    // Under the click there is 10 less than the menu's height.
    let window = (click + height - 10.0).ceil() as u32;
    let mut live = Scene::new()
        .row_at(0.0, click - 25.0)
        .live_in(WindowSpec::new(400, window));
    live.secondary_click(LogicalPoint::new(150.0, click));
    let one_frame = std::num::NonZeroU32::MIN;
    for (grown, over, what) in [
        (0, true, "no room under the click: over it"),
        (20, true, "10 to spare under the click: still over it"),
        (40, false, "30 to spare under the click: back under it"),
    ] {
        if grown > 0 {
            live.t.resize(400, window + grown, one_frame);
            live.settle();
        }
        let menu = live
            .menu()
            .unwrap_or_else(|| panic!("{what}: the menu stays open"));
        let edge = if over { menu.y + menu.height } else { menu.y };
        assert!((edge - click).abs() < 0.5, "{what}: {menu:?}");
    }
    live.t.finish();
}

/// A menu a keyboard pushed over its row stays there, through the rebuilds
/// each move of the keyboard causes, while under the row has room only just,
/// and goes back under the row once the room there has some to spare.
///
/// Red-check: give each build of the menu a new memory (it goes back under
/// the row at the first lowering of the keyboard).
/// ```diff
/// src/navigator/anchored_page.rs
/// -            self.memory.clone(),
/// +            PlacementMemory::new(),
/// ```
pub(crate) fn the_menu_keeps_its_side_across_the_rebuilds_a_keyboard_causes() {
    let docked = |bottom: f64| {
        WindowInsets::ZERO.with_keyboard(
            SoftKeyboard::try_at_rest(KeyboardPlacement::Docked {
                inset: EdgeInsets::new(0.0, 0.0, bottom, 0.0),
            })
            .expect("a docked keyboard"),
        )
    };
    let height = menu_height();
    let row_top = (height + 20.0).round();
    let row_bottom = row_top + ROW.1;
    let window = (2.0 * height + 200.0).ceil() as u32;
    let mut live = Scene::new()
        .row_at(0.0, row_top)
        .live_in(WindowSpec::new(400, window));
    live.show_context_menu();
    // Under the row the room is the menu's height and 130, then less 10,
    // plus 10 and plus 30.
    for (keyboard, over, what) in [
        (None, false, "no keyboard: under the row"),
        (Some(140.0), true, "no room under the row: over it"),
        (
            Some(120.0),
            true,
            "10 to spare under the row: still over it",
        ),
        (
            Some(100.0),
            false,
            "30 to spare under the row: back under it",
        ),
    ] {
        if let Some(keyboard) = keyboard {
            live.t.platform().set_window_insets(docked(keyboard));
            live.settle();
        }
        let Some(menu) = live.menu() else {
            panic!("{what}: the menu closed");
        };
        let (edge, expected) = if over {
            (menu.y + menu.height, row_top)
        } else {
            (menu.y, row_bottom)
        };
        assert!((edge - expected).abs() < 0.5, "{what}: {menu:?}");
    }
    live.t.finish();
}

/// Assistive technology's `ShowContextMenu`, which carries no position,
/// opens the menu below the row from its leading edge, mirrored
/// right-to-left.
pub(crate) fn the_menu_opens_below_the_row_for_assistive_technology() {
    let rows: [(&str, Scene, Edges); 2] = [
        (
            "assistive technology opens it below the row",
            Scene::new().row_at(40.0, 20.0),
            edges(Some(40.0), None, Some(70.0), None),
        ),
        (
            "right-to-left, below the row from its right edge",
            Scene::new().rtl().row_at(40.0, 20.0),
            edges(None, Some(340.0), Some(70.0), None),
        ),
    ];
    for (name, scene, expected) in rows {
        let mut live = scene.live();
        live.show_context_menu();
        let menu = live
            .menu()
            .unwrap_or_else(|| panic!("{name}: the menu opens"));
        let placed = (menu.x, menu.x + menu.width, menu.y, menu.y + menu.height);
        assert_placed(name, placed, expected);
        live.t.finish();
    }
}

// ============================================================================
// Keys inside the menu
// ============================================================================

/// The menu takes the focus on its first item; Down and Up move between the
/// items and wrap at either end, Home and End go to the first and the last,
/// Tab stays inside, and Enter chooses the focused item.
///
/// Red-check: bind no End key in the menu (the focus stays on Delete after
/// it). Down and Up are also moved by the default focus traversal, so only Home
/// and End pin the menu's own keys.
/// ```diff
/// src/popup_menu.rs
/// -            (NamedKey::End, MenuStep::Last),
/// ```
pub(crate) fn arrow_keys_home_and_end_move_between_items() {
    let mut live = Scene::new().live();
    live.secondary_click(LogicalPoint::new(150.0, 25.0));
    let steps = [
        (None, DELETE),
        (Some("ArrowDown"), ARCHIVE),
        (Some("ArrowDown"), PIN),
        (Some("ArrowDown"), DELETE),
        (Some("ArrowUp"), PIN),
        (Some("Home"), DELETE),
        (Some("End"), PIN),
        (Some("Tab"), DELETE),
        (Some("ArrowDown"), ARCHIVE),
    ];
    for (key, expected) in steps {
        if let Some(key) = key {
            live.key(key);
        }
        assert_eq!(
            live.focused_label().as_deref(),
            Some(expected),
            "after {key:?}"
        );
    }
    live.key("Enter");
    assert_eq!(*live.log.borrow(), [ARCHIVE], "Enter chooses Archive");
    assert!(live.menu().is_none(), "choosing an item closes the menu");
    live.t.finish();
}

// ============================================================================
// Closing
// ============================================================================

/// Escape and a tap outside the menu each close it, choose nothing, and give
/// the focus back to the row it was on: whether the menu opened from a click
/// or the menu key, and whether the row is on a page of its own navigator or
/// on a `WidgetsApp`'s home, where the focus used to be lost.
pub(crate) fn escape_and_an_outside_tap_close_the_menu_and_restore_focus() {
    for (name, in_app, by_key, close) in [
        ("Escape", false, false, None),
        (
            "a tap outside",
            false,
            false,
            Some(Offset::new(380.0, 280.0)),
        ),
        ("the menu key, then Escape", false, true, None),
        ("app home: Escape", true, false, None),
        ("app home: the menu key, then Escape", true, true, None),
    ] {
        let mut mounted = if in_app {
            Scene::mount_as_app_home()
        } else {
            Scene::new().mount()
        };
        mounted.focus_row();
        if by_key {
            mounted.key(NamedKey::ContextMenu);
        } else {
            mounted.secondary_click(Offset::new(150.0, 25.0));
        }
        assert!(mounted.menu().is_some(), "{name}: the menu opens");
        assert_eq!(
            mounted.focused_label().as_deref(),
            Some(DELETE),
            "{name}: the menu takes the focus"
        );
        match close {
            None => mounted.key(NamedKey::Escape),
            Some(at) => mounted.click(at),
        }
        assert!(mounted.menu().is_none(), "{name}: the menu closes");
        assert!(
            mounted.focus_is_on_row(),
            "{name}: the focus is back on the row:\n{}",
            mounted.tree().describe()
        );
        assert!(mounted.log.borrow().is_empty(), "{name}: chose nothing");
    }
}

/// Unmounting the area closes its menu, and the navigator goes on taking
/// routes afterwards.
///
/// Red-check: leave the menu open when its area unmounts (it stays).
/// ```diff
/// src/context_menu.rs
/// -        self.session.close_current();
/// ```
pub(crate) fn the_menu_closes_when_its_area_unmounts() {
    let mut live = Scene::new().live();
    live.secondary_click(LogicalPoint::new(150.0, 25.0));
    assert!(live.menu().is_some(), "the menu opens");
    live.shown.update(|shown| *shown = false);
    live.settle();
    assert!(live.menu().is_none(), "the menu goes with its area");
    live.shown.update(|shown| *shown = true);
    live.settle();
    live.secondary_click(LogicalPoint::new(150.0, 25.0));
    let archive = live.item(ARCHIVE).center();
    live.click(archive);
    assert_eq!(
        *live.log.borrow(),
        [ARCHIVE],
        "a remounted area's menu works"
    );
    live.t.finish();
}

/// Without a navigator to show the menu in, a request is a `flui.a11y`
/// warning, not a silent no-op.
pub(crate) fn a_missing_navigator_is_reported() {
    let ((), log) = flui_testing::log_capture::capture(|| {
        let mut laid = lay_out(Scene::area(), tight(400.0, 300.0));
        laid.enable_semantics();
        laid.pump();
        let row = {
            let tree = laid.a11y_tree().expect("semantics enabled");
            tree.nodes()
                .find(|node| node.supports_action(Action::ShowContextMenu))
                .expect("the row offers ShowContextMenu")
                .id()
        };
        laid.invoke_semantics_action(ActionRequest {
            action: Action::ShowContextMenu,
            target_tree: TreeId::ROOT,
            target_node: row,
            data: None,
        })
        .expect("the row takes ShowContextMenu");
        laid.pump();
    });
    assert!(
        log.records()
            .iter()
            .any(|record| record.target == "flui.a11y" && record.message.contains("no Navigator")),
        "the request is reported:\n{log}"
    );
}

/// The menu reads in the area's direction, which the overlay it is shown in
/// does not inherit: each label is laid out in it and starts at its item's
/// leading edge.
///
/// Red-check: lay the labels out left to right whatever the area's direction
/// (the right-to-left label is laid out Ltr).
/// ```diff
/// src/popup_menu.rs
/// -            words(self.shows.label(), self.direction, text.label.clone()),
/// +            words(self.shows.label(), TextDirection::Ltr, text.label.clone()),
/// ```
pub(crate) fn items_read_in_the_area_direction() {
    for (direction, scene) in [
        (TextDirection::Ltr, Scene::new()),
        (TextDirection::Rtl, Scene::new().rtl()),
    ] {
        let mut live = scene.live();
        live.secondary_click(LogicalPoint::new(150.0, 25.0));
        let item = live.item(DELETE);
        let label = paragraph_with(&mut live.t, DELETE);
        let (left, right, laid_out_in) =
            (label.rect.left(), label.rect.right(), label.text_direction);
        assert_eq!(
            laid_out_in,
            Some(direction),
            "the label is laid out {direction:?}"
        );
        let (item_left, item_right) = (item.x, item.x + item.width);
        let (start_gap, end_gap) = match direction {
            TextDirection::Ltr => (left - item_left, item_right - right),
            TextDirection::Rtl => (item_right - right, left - item_left),
        };
        assert!(
            start_gap < end_gap,
            "{direction:?}: the label starts at the item's {direction:?} start: \
             text {left}..{right} in item {item:?}"
        );
        live.t.finish();
    }
}

/// The menu's labels stay readable on its surface whatever text colour the
/// app sets around it: under white text, the items are not painted white on
/// the menu's white.
pub(crate) fn the_menu_labels_contrast_with_its_surface_under_any_text_colour() {
    use flui_painting::DrawOp;
    use flui_painting::typography::TextStyle;
    use flui_widgets::DefaultTextStyle;

    let shown = SharedSignal::new(true);
    let (view, log) = Scene::new().view(&shown);
    let mut live = Live::over(
        DefaultTextStyle::new(TextStyle::default().with_color(Color::WHITE), view),
        log,
        shown,
    );
    live.settle();
    live.secondary_click(LogicalPoint::new(150.0, 25.0));
    let label_colours: Vec<Color> = live
        .t
        .frame()
        .draw_list()
        .commands()
        .iter()
        .filter_map(|command| match &command.op {
            DrawOp::Paragraph { fill, .. } => fill.color(),
            _ => None,
        })
        .collect();
    live.t.finish();
    assert_eq!(label_colours.len(), 3, "the three items are painted");
    assert!(
        label_colours.iter().all(|colour| *colour != Color::WHITE),
        "no label is painted white on the white menu: {label_colours:?}"
    );
}

/// A command that panics leaves no menu behind: the menu closed before the
/// command ran, the panic reaches the caller, and the next menu works.
pub(crate) fn a_panicking_item_leaves_no_menu_open() {
    let mut mounted = Scene::new().pin_panics().mount();
    mounted.secondary_click(Offset::new(150.0, 25.0));
    let pin = mounted.item_center(PIN);
    let raised = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| mounted.click(pin)));
    let payload = raised.expect_err("the command's panic reaches the caller");
    let text = flui_foundation::panic::payload_text(&*payload).map(str::to_owned);
    flui_foundation::panic::discard_payload(payload);
    assert_eq!(text.as_deref(), Some("pinning failed"));
    mounted.settle();
    assert!(mounted.menu().is_none(), "no menu is left open");
    mounted.secondary_click(Offset::new(150.0, 25.0));
    let delete = mounted.item_center(DELETE);
    mounted.click(delete);
    assert_eq!(*mounted.log.borrow(), [DELETE], "the next menu works");
}

// ============================================================================
// Hand-off to a drag
// ============================================================================

/// What a menu-to-drag scene recorded, in order: the menu opening and
/// closing, and the drag starting.
type Events = Rc<RefCell<Vec<&'static str>>>;

/// A card dragged by a long press, logging its start to `events`; its own
/// commands open a menu that logs to `events` when `own_menu`.
fn long_press_card(events: &Events, own_menu: bool) -> Draggable {
    let mut commands = DragCommands::new(CommandAppearance::new(
        "Cut card",
        SizedBox::new(10.0, 10.0),
    ));
    if own_menu {
        let opened = Rc::clone(events);
        commands = commands.alternative(AlternativeKind::context_menu(move |_ctx, _request| {
            opened.borrow_mut().push("open");
        }));
    }
    let started = Rc::clone(events);
    Draggable::try_new(
        commands,
        || vec![DragItem::new().with_value("card")],
        SizedBox::new(ROW.0, ROW.1).child(ColoredBox::new(Color::RED)),
    )
    .expect("one labelled command")
    .trigger(DragTrigger::LongPress)
    .on_drag_started(move |_| started.borrow_mut().push("drag"))
}

/// A menu's long press around a long-press drag is the drag's hold, not a
/// second one: the press opens the menu, and once the finger moves past the
/// slop the menu closes and the drag takes the contact, with the page's
/// elements, and so the drag's gesture, kept through the menu's opening. A
/// long press that does not move keeps the menu and starts no drag. A card
/// whose own commands open a menu hands over the same way.
///
/// Red-check: leave the menu open when the drag takes the contact (the
/// moved row still shows the menu).
/// ```diff
/// src/context_menu.rs
/// -                move |_ctx| session.close_current(),
/// +                move |_ctx| {
/// +                    let _ = &session;
/// +                },
/// ```
pub(crate) fn a_held_press_moved_past_the_slop_closes_the_menu_and_drags() {
    let at = LogicalPoint::new(150.0, 25.0);
    let area = |events: &Events| {
        ContextMenuArea::try_new(GestureCommand::new(DELETE, Delete), [])
            .expect("one labelled command")
            .child(long_press_card(events, false))
    };
    // Whether the finger moves after the hold, and whether the area's menu is
    // open at the end; a card with its own menu (`None`) logs its opening
    // instead.
    let rows: [(&str, bool, &[&str], Option<bool>); 3] = [
        ("around: moved", true, &["drag"], Some(false)),
        ("around: still", false, &[], Some(true)),
        ("own menu: moved", true, &["open", "drag"], None),
    ];
    for (name, moves, expected, menu_open) in rows {
        let events = Events::default();
        let content = if menu_open.is_none() {
            long_press_card(&events, true).boxed()
        } else {
            area(&events).boxed()
        };
        let mut t = Tester::mount_in(
            flui_widgets::WidgetsApp::new(content),
            TestWindow::new(WindowSpec::new(400, 300)),
        );
        let finger = HeldPointer::touch();
        finger.press(&mut t, at);
        t.pump_for(Duration::from_secs(1));
        if moves {
            // Past the slop, in steps.
            for dx in [1.0, 2.0, 60.0, 80.0] {
                finger.move_to(&mut t, LogicalPoint::new(at.x + dx, at.y));
                t.pump_for(Duration::from_millis(16));
            }
        }
        finger.release(&mut t);
        for _ in 0..4 {
            t.pump_for(Duration::from_millis(16));
        }
        assert_eq!(*events.borrow(), expected, "{name}");
        if let Some(open) = menu_open {
            let menus = t.find_all(&find::role(WireRole::Menu).all());
            assert_eq!(!menus.is_empty(), open, "{name}: menu open");
        }
        t.finish();
    }
}

// ============================================================================
// Assistive technology
// ============================================================================

/// Assistive technology reads the open menu as a menu of menu items, in
/// order, each offering a click and as wide as the menu and at least the
/// minimum target high, with the page below hidden from it while
/// the menu is open; a click on an item performs its command.
pub(crate) fn assistive_technology_reads_a_menu_of_menu_items() {
    let mut mounted = Scene::new().mount();
    assert!(mounted.row_is_reachable(), "closed, the row is reachable");
    mounted.show_context_menu();
    let (items, archive) = {
        let tree = mounted.tree();
        let menu = tree.find(Role::Menu).expect("the menu is published");
        let min_target = flui_interaction::gesture::GestureSettings::default().min_target();
        let (mut items, mut widths) = (Vec::new(), Vec::new());
        let mut pending: Vec<_> = menu.child_ids().iter().rev().copied().collect();
        while let Some(id) = pending.pop() {
            let node = tree
                .nodes()
                .find(|node| node.id() == id)
                .expect("a child is in the tree");
            if node.role() == Role::MenuItem {
                assert!(
                    node.supports_action(Action::Click),
                    "{:?} offers a click",
                    node.label()
                );
                let bounds = tree.window_bounds(&node).expect("an item has bounds");
                assert!(
                    bounds.y1 - bounds.y0 >= min_target - 0.5,
                    "{:?} is at least the {min_target} minimum target high: {bounds:?}",
                    node.label()
                );
                widths.push((bounds.x0, bounds.x1));
                items.push((node.id(), node.label().map(str::to_owned)));
            } else {
                pending.extend(node.child_ids().iter().rev());
            }
        }
        assert!(
            widths.windows(2).all(|pair| pair[0] == pair[1]),
            "the items span the menu's width alike: {widths:?}"
        );
        let archive = items
            .iter()
            .find(|(_, label)| label.as_deref() == Some(ARCHIVE))
            .map(|(id, _)| *id)
            .expect("Archive is an item");
        (
            items
                .into_iter()
                .map(|(_, label)| label)
                .collect::<Vec<_>>(),
            archive,
        )
    };
    assert_eq!(
        items,
        [
            Some(DELETE.to_owned()),
            Some(ARCHIVE.to_owned()),
            Some(PIN.to_owned())
        ],
        "the items in order"
    );
    assert!(
        !mounted.row_is_reachable(),
        "open, the menu is all assistive technology reaches"
    );
    mounted
        .laid
        .invoke_semantics_action(ActionRequest {
            action: Action::Click,
            target_tree: TreeId::ROOT,
            target_node: archive,
            data: None,
        })
        .expect("the item takes a click");
    mounted.settle();
    assert_eq!(*mounted.log.borrow(), [ARCHIVE]);
    assert!(mounted.menu().is_none(), "choosing closes the menu");
    assert!(mounted.row_is_reachable(), "and the row is reachable again");
}

// ============================================================================
// Input-path matrix
// ============================================================================

/// A fresh scene's area as an `assert_gesture_alternatives` subject.
fn subject(scene: Scene) -> AlternativesSubject<Vec<&'static str>> {
    let shown = SharedSignal::new(true);
    let (view, log) = scene.view(&shown);
    AlternativesSubject::new(view, &Scene::alternatives(), move || log.borrow().clone())
}

/// The area's own gesture: a secondary click on the row, then a click on the
/// menu's first item, which the click put at `item`.
fn click_the_first_item(row: Offset<f64>, item: Offset<f64>) -> PointerScript {
    MouseScript::new("secondary click, then the first item")
        .press_button(row, PointerButton::SECONDARY)
        .wait(Duration::from_millis(16))
        .release()
        .wait(Duration::from_millis(100))
        .move_to(item)
        .press(item)
        .wait(Duration::from_millis(16))
        .release()
        .build()
        .expect("both clicks release their buttons")
}

/// Matrix row: `ContextMenuArea`. Delete, Archive and Pin are each reached
/// by a secondary click, a long press, the menu keys, assistive technology's
/// `ShowContextMenu` and the control focus reveals, then chosen by assistive
/// technology and by a click, and each is the row's own custom action.
pub(crate) fn context_menu_area() {
    assert_gesture_alternatives(&GestureAlternativesCheck::new(
        "ContextMenuArea",
        tight(400.0, 300.0),
        click_the_first_item(Offset::new(150.0, 25.0), Offset::new(170.0, 40.0)),
        || subject(Scene::new()),
    ));
}

/// Matrix row: `ContextMenuArea` in a right-to-left locale, whose menu grows
/// leftwards from the pointer, with a choice that is on among its items.
pub(crate) fn context_menu_area_right_to_left() {
    assert_gesture_alternatives(&GestureAlternativesCheck::new(
        "ContextMenuArea / right-to-left",
        tight(400.0, 300.0),
        click_the_first_item(Offset::new(150.0, 25.0), Offset::new(130.0, 40.0)),
        || subject(Scene::new().rtl().pin_is_on()),
    ));
}

/// Shows `child` while `shown` is true.
#[derive(Clone, StatefulView)]
struct Shown {
    shown: SharedSignal<bool>,
    child: BoxedView,
}

struct ShownState {
    shown: Signal<bool>,
}

impl StatefulView for Shown {
    type State = ShownState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        ShownState {
            shown: self.shown.bind(ctx),
        }
    }
}

impl ViewState<Shown> for ShownState {
    fn build(&self, view: &Shown, ctx: &dyn BuildContext) -> impl IntoView {
        if self.shown.get(ctx) {
            view.child.clone()
        } else {
            SizedBox::shrink().boxed()
        }
    }
}

impl std::fmt::Debug for Shown {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Shown")
    }
}

impl std::fmt::Debug for ShownState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ShownState")
    }
}

/// Two submenus may have an entry of one name, which assistive technology hears
/// with the name of its submenu; one menu may not.
#[test]
fn entries_of_two_submenus_may_share_a_name() {
    let command = |label: &str| GestureCommand::new(label, Archive);
    let csv = || [MenuEntry::from(command("CSV"))];
    let area = ContextMenuArea::try_new(
        command("Open"),
        [
            MenuEntry::submenu("Import", csv()),
            MenuEntry::submenu("Export", csv()),
        ],
    )
    .expect("each is in a menu of its own");
    let row = area.child(SizedBox::new(100.0, 40.0));
    let mut laid = lay_out(flui_widgets::WidgetsApp::new(row), tight(400.0, 300.0));
    laid.enable_semantics();
    laid.pump();
    let tree = laid.a11y_tree().expect("semantics enabled");
    let offered = tree.nodes().find_map(|node| {
        let actions = node.raw().custom_actions();
        let names = actions.iter().map(|action| action.description.clone());
        (!actions.is_empty()).then(|| names.collect::<Vec<_>>())
    });
    let names = ["Open", "Import, CSV", "Export, CSV"].map(str::to_owned);
    assert_eq!(offered, Some(names.to_vec()));

    let twice = [command("CSV").into(), command("CSV").into()];
    for (entry, error) in [
        (
            MenuEntry::submenu("Export", twice),
            GestureAlternativesError::DuplicateLabel {
                label: "Export, CSV".to_owned(),
            },
        ),
        (
            MenuEntry::submenu("", csv()),
            GestureAlternativesError::EmptyLabel,
        ),
    ] {
        let refused = ContextMenuArea::try_new(command("Open"), [entry]);
        assert_eq!(refused.map(drop), Err(error));
    }
}

/// A row tells assistive technology every key of its command in the grammar of
/// `aria-keyshortcuts`, one on every platform, though it draws the first as its platform writes it.
#[test]
fn a_row_names_its_keys_as_aria_writes_them() {
    let shown = |platform| {
        let save = SingleActivator::character("s").shift();
        let area = ContextMenuArea::try_new(
            GestureCommand::new("Archive", Archive)
                .command_key(save)
                .key(SingleActivator::named(NamedKey::F2)),
            [GestureCommand::new("Pin", Pin).into()],
        )
        .expect("two commands");
        let row = area.child(SizedBox::new(100.0, 40.0));
        let page = PlatformConvention::new(platform, WidgetsApp::new(row));
        let mut laid = lay_out(page, tight(400.0, 300.0));
        laid.enable_semantics();
        laid.pump();
        let tree = laid.a11y_tree().expect("semantics enabled");
        let opener = tree
            .nodes()
            .find(|node| node.supports_action(Action::ShowContextMenu))
            .expect("the row offers its menu");
        laid.invoke_semantics_action(ActionRequest {
            action: Action::ShowContextMenu,
            target_tree: TreeId::ROOT,
            target_node: opener.id(),
            data: None,
        })
        .expect("the row takes ShowContextMenu");
        laid.pump();
        laid.pump();
        let tree = laid.a11y_tree().expect("semantics enabled");
        ["Archive", "Pin"].map(|label| {
            let item = tree
                .nodes()
                .find(|node| node.raw().label() == Some(label))
                .expect("the menu has the item");
            item.raw().keyboard_shortcut().map(str::to_owned)
        })
    };
    let named = |keys: &str| [Some(keys.to_owned()), None];
    assert_eq!(shown(TargetPlatform::MacOS), named("Shift+Meta+S F2"));
    assert_eq!(shown(TargetPlatform::Linux), named("Control+Shift+S F2"));
}
