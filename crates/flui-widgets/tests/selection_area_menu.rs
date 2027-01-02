//! The selection menu of a `SelectionArea`: the toolbar a touch selection
//! shows over the selection, and the popup a secondary click, the menu key
//! or assistive technology opens, each offering copy and select all, then
//! the commands a `DefaultSelectionControls` and the area add. The app is a
//! `WidgetsApp`, whose `PlainSelectionMenu` draws both, so every button and
//! item below is found and pressed as assistive technology reads it.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use flui_foundation::ValueNotifier;
use flui_interaction::focus::FocusNode;
use flui_painting::typography::TextStyle;
use flui_protocol::audit::AuditRule;
use flui_protocol::geometry::LogicalPoint;
use flui_protocol::geometry::LogicalRect;
use flui_protocol::input::PointerButton as WireButton;
use flui_protocol::locator::Locator;
use flui_protocol::wire::Role as WireRole;
use flui_testing::a11y::{Action, ActionRequest, Role, TreeId};
use flui_testing::scenario::find::One;
use flui_testing::scenario::gesture::{Gesture, Pointer, tap_at};
use flui_testing::scenario::tree::nodes_below_window;
use flui_testing::scenario::{Find, TestWindow, Tester, WindowSpec, find};
use flui_view::prelude::{Signal, SignalWriteExt};
use flui_view::{BoxedView, ViewExt};
use flui_widgets::{
    Actions, CallbackAction, Column, ContextMenuArea, DefaultSelectionControls, EditableText,
    Expanded, Focus, GestureCommand, Intent, Row, SelectionArea, ShowContextMenuIntent, SizedBox,
    Text, TextEditingController, ValueListenableBuilder, WidgetsApp,
};

use crate::common::SignalProbe;
use crate::common::paragraphs::{ParagraphSnapshot, paragraphs};
use crate::editable_text_handles::{magnifiers, touch_and_rest};
use flui_testing::scenario::HeldPointer;

const WORDS: &str = "alpha beta gamma";
const READING: [&str; 2] = ["Copy", "Select all"];
/// The diameter of the default dot handles.
const HANDLE: f64 = 22.0;

/// Shout the selection, a command the app adds for every area.
#[derive(Clone, Copy, Debug)]
struct Shout;
impl Intent for Shout {}

/// Whisper the selection, a command one area adds.
#[derive(Clone, Copy, Debug)]
struct Whisper;
impl Intent for Whisper {}

fn style() -> TextStyle {
    TextStyle::default().with_font_size(16.0)
}

/// What the app's page reports to a test.
#[derive(Clone)]
struct Reports {
    /// A node outside the area, holding the focus somewhere else.
    elsewhere: Rc<FocusNode>,
    log: Rc<RefCell<Vec<&'static str>>>,
    /// What the area last reported selected.
    heard: Rc<RefCell<Option<String>>>,
}

impl Default for Reports {
    fn default() -> Self {
        Self {
            elsewhere: FocusNode::with_debug_label("elsewhere"),
            log: Rc::default(),
            heard: Rc::default(),
        }
    }
}

/// An area over [`WORDS`] in a `WidgetsApp`, configured by `area`, under
/// `controls` (the app's own when `None`), with `Actions` above answering
/// [`Shout`], [`Whisper`] and the menu key into the log, the page put in
/// `frame`.
fn page(
    reports: &Reports,
    area: impl FnOnce(SelectionArea) -> SelectionArea,
    controls: Option<fn(DefaultSelectionControls) -> DefaultSelectionControls>,
    frame: impl FnOnce(BoxedView) -> BoxedView,
) -> WidgetsApp {
    let hears = Rc::clone(&reports.heard);
    let area = area(
        SelectionArea::new(Column::new((Text::new(WORDS).style(style()),))).on_selection_changed(
            move |_ctx, change| {
                *hears.borrow_mut() = change
                    .selected
                    .as_ref()
                    .map(|selected| selected.text.clone());
            },
        ),
    );
    let content = Column::new((SizedBox::new(400.0, 40.0).child(area),)).boxed();
    let content = match controls {
        Some(controls) => controls(DefaultSelectionControls::new(content)).boxed(),
        None => content,
    };
    let (shout, whisper, menu) = (
        Rc::clone(&reports.log),
        Rc::clone(&reports.log),
        Rc::clone(&reports.log),
    );
    let home = Actions::new(content)
        .action(CallbackAction::new(move |_ctx, _: &Shout| {
            shout.borrow_mut().push("shout");
        }))
        .action(CallbackAction::new(move |_ctx, _: &Whisper| {
            whisper.borrow_mut().push("whisper");
        }))
        .action(CallbackAction::new(
            move |_ctx, _: &ShowContextMenuIntent| {
                menu.borrow_mut().push("menu");
            },
        ));
    // The area sits a toolbar's room below the top, so the toolbar goes
    // over the line.
    let room = Focus::new(SizedBox::new(400.0, 80.0)).focus_node(Rc::clone(&reports.elsewhere));
    WidgetsApp::new(frame(Column::new((room, home)).boxed()))
}

struct Scene {
    t: Tester,
    reports: Reports,
}

impl Scene {
    fn build(
        area: impl FnOnce(SelectionArea) -> SelectionArea,
        controls: Option<fn(DefaultSelectionControls) -> DefaultSelectionControls>,
        frame: impl FnOnce(BoxedView) -> BoxedView,
    ) -> Self {
        let reports = Reports::default();
        let app = page(&reports, area, controls, frame);
        Self {
            t: Tester::mount_in(app, TestWindow::new(WindowSpec::new(400, 300))),
            reports,
        }
    }

    fn with(area: impl FnOnce(SelectionArea) -> SelectionArea) -> Self {
        Self::build(area, None, |page| page)
    }

    fn paragraph(&mut self) -> ParagraphSnapshot {
        paragraphs(&mut self.t).remove(0)
    }

    /// The point `width` along the text, at the line's middle.
    fn along(&mut self, width: f64) -> LogicalPoint {
        self.paragraph().along(width)
    }

    /// The middle of the handle under the selection's end `width` along
    /// the line: its top centre is at the bottom of the line there.
    fn end_handle(&mut self, width: f64) -> LogicalPoint {
        let paragraph = self.paragraph();
        LogicalPoint::new(
            paragraph.rect.left() + width,
            paragraph.rect.top() + paragraph.rect.height() + HANDLE / 2.0,
        )
    }

    fn settle(&mut self) {
        for _ in 0..4 {
            self.t.pump_for(Duration::from_millis(16));
        }
    }

    fn long_press(&mut self, at: LogicalPoint) {
        self.t.perform(
            &Gesture::new()
                .pointer(
                    Pointer::touch(at)
                        .down()
                        .hold(Duration::from_millis(800))
                        .up(),
                )
                .build(),
        );
        self.settle();
    }

    fn clicks(&mut self, at: LogicalPoint, count: usize, button: WireButton) {
        let mouse = HeldPointer::mouse();
        for _ in 0..count {
            mouse.press_button(&mut self.t, at, button);
            self.t.pump_for(Duration::from_millis(16));
            mouse.release_button(&mut self.t, button);
            self.t.pump_for(Duration::from_millis(40));
        }
        self.settle();
    }

    fn secondary_click(&mut self, at: LogicalPoint) {
        self.clicks(at, 1, WireButton::Secondary);
    }

    /// Selects the word at `at` with a double click.
    fn select_word(&mut self, at: LogicalPoint) {
        self.clicks(at, 2, WireButton::Primary);
    }

    fn key(&mut self, key: &str) {
        self.t.press_keys(&[key]);
        self.settle();
    }

    /// What the area holds selected, as it last reported.
    fn selected(&self) -> Option<String> {
        self.reports.heard.borrow().clone()
    }

    /// The labels of the nodes with `role`, in tree order.
    fn labels(&mut self, role: WireRole) -> Vec<String> {
        let tree = self.t.snapshot();
        nodes_below_window(&tree)
            .into_iter()
            .filter(|node| node.role == role)
            .filter_map(|node| node.name.clone())
            .collect::<Vec<String>>()
    }

    /// The toolbar's buttons; empty while no toolbar shows.
    fn toolbar(&mut self) -> Vec<String> {
        if self
            .t
            .find_all(&find::role(WireRole::Toolbar).all())
            .is_empty()
        {
            return Vec::new();
        }
        self.labels(WireRole::Button)
    }

    /// The open popup's items; empty while none is open.
    fn popup(&mut self) -> Vec<String> {
        self.labels(WireRole::MenuItem)
    }

    /// The node with `role` and `label`.
    fn labelled(role: WireRole, label: &str) -> Find<One> {
        Find::from_locator(Locator::role(role).name(label))
    }

    /// The window rectangle of the one node with `role` and `label`.
    fn rect_of(&mut self, role: WireRole, label: &str) -> LogicalRect {
        self.t.rect(&Self::labelled(role, label))
    }

    /// The middle of the node with `role` and `label`.
    fn center_of(&mut self, role: WireRole, label: &str) -> LogicalPoint {
        self.rect_of(role, label).center()
    }

    fn tap(&mut self, at: LogicalPoint) {
        self.t.perform(&tap_at(at));
        self.settle();
    }
}

/// The width of `words` in the area's style.
fn width_of(words: &str) -> f64 {
    let mut measured = Tester::mount_in(
        WidgetsApp::new(Column::new((Text::new(words).style(style()),))),
        TestWindow::new(WindowSpec::new(400, 300)),
    );
    let width = paragraphs(&mut measured)[0].rect.width();
    measured.finish();
    width
}

fn strings(labels: &[&str]) -> Vec<String> {
    labels
        .iter()
        .map(|label| (*label).to_owned())
        .collect::<Vec<String>>()
}

/// A long press selects a word and shows the toolbar over it with copy and
/// select all, then the app's and the area's commands; Copy writes the
/// selection and takes the toolbar away, leaving the selection.
///
/// Red-check: show no toolbar when the long press lifts (no toolbar node).
/// ```diff
/// src/text/selection_area/menu.rs
/// -        if self.handles.menu.policy().after_long_press() {
/// +        if false {
/// ```
#[test]
pub(crate) fn an_area_s_long_press_shows_its_toolbar() {
    let mut scene = Scene::build(
        |area| area.menu_command(GestureCommand::new("Whisper", Whisper)),
        Some(|controls| controls.command(GestureCommand::new("Shout", Shout))),
        |page| page,
    );
    let at = scene.along(width_of("alpha be"));
    scene.long_press(at);
    assert_eq!(scene.selected().as_deref(), Some("beta"));
    assert_eq!(
        scene.toolbar(),
        strings(&["Copy", "Select all", "Shout", "Whisper"])
    );
    let bounds = scene.t.rect(&find::role(WireRole::Toolbar));
    let line_top = scene.paragraph().rect.top();
    assert!(
        bounds.y + bounds.height <= line_top,
        "the toolbar is over the line"
    );

    let at = scene.center_of(WireRole::Button, "Whisper");
    scene.tap(at);
    assert_eq!(*scene.reports.log.borrow(), ["whisper"]);
    assert!(
        scene.toolbar().is_empty(),
        "a chosen item takes the toolbar"
    );
    assert_eq!(scene.selected().as_deref(), Some("beta"));

    let at = scene.along(width_of("alpha be"));
    scene.long_press(at);
    let at = scene.center_of(WireRole::Button, "Copy");
    scene.tap(at);
    assert_eq!(
        scene.t.platform().clipboard().text().as_deref(),
        Some("beta")
    );
    assert_eq!(scene.toolbar(), Vec::<String>::new());
    scene.t.finish();
}

/// The toolbar of a selection that runs past the box which clips its text is centred over what the
/// box shows of it, and stays so when a neighbour gives the text a wider box.
#[test]
pub(crate) fn an_area_s_toolbar_stands_over_the_shown_part_of_a_clipped_selection() {
    use flui_painting::typography::{TextOverflow, TextWrap};

    let word = "alphabetagammadeltaepsilonzetaeta";
    assert!(
        width_of(word) > 220.0,
        "premise: the word runs far past the box"
    );
    let (taken, rebuild) = (
        Rc::new(Cell::new(150.0)),
        Rc::new(ValueNotifier::new(0_u32)),
    );
    let (width, changed) = (Rc::clone(&taken), Rc::clone(&rebuild));
    let mut scene = Scene::with(|_words| {
        let text = Text::new(word)
            .style(style())
            .wrap(TextWrap::NoWrap)
            .overflow(TextOverflow::Clip);
        let neighbour = ValueListenableBuilder::new(changed, move |_ctx, _count, _child| {
            SizedBox::new(width.get(), 20.0).boxed()
        });
        let row = (SizedBox::new(150.0, 20.0), Expanded::new(text), neighbour);
        SelectionArea::new(Row::new(row))
    });
    let at = scene.along(20.0);
    scene.long_press(at);
    let stands_at = |scene: &mut Scene, expected: f64| {
        let middle = scene.t.rect(&find::role(WireRole::Toolbar)).center().x;
        assert!((middle - expected).abs() < 1.0, "centred at {middle}");
    };
    stands_at(&mut scene, 200.0);
    taken.set(50.0);
    rebuild.notify();
    scene.settle();
    stands_at(&mut scene, 250.0);
    scene
        .t
        .expect_finding(AuditRule::TextCut, "the text is cut on purpose");
    scene.t.finish();
}

/// A secondary click on the selection opens the popup on it, and stays
/// open while the popup holds the focus; off the selection it clears the
/// selection on a host other than Apple's and offers select all.
///
/// Red-check: attach no secondary tap to the area (no popup).
/// ```diff
/// src/text/selection_area/input.rs
/// -        let listener = listener.recognizer_when(&self.secondary_tap, move |_| has_menu);
/// +        let listener = listener.recognizer_when(&self.secondary_tap, |_| false);
/// ```
#[test]
pub(crate) fn an_area_s_secondary_click_opens_its_popup() {
    let mut scene = Scene::with(|area| area);
    let word = scene.along(width_of("alpha be"));
    scene.select_word(word);
    assert_eq!(scene.selected().as_deref(), Some("beta"));

    scene.secondary_click(word);
    assert_eq!(scene.selected().as_deref(), Some("beta"));
    assert_eq!(scene.popup(), strings(&READING));
    let select_all = scene.center_of(WireRole::MenuItem, "Select all");
    scene.tap(select_all);
    assert_eq!(scene.selected().as_deref(), Some(WORDS));
    assert!(scene.popup().is_empty(), "a chosen item closes the popup");

    // Past the double-click window, so the next press counts from one.
    scene.t.pump_for(Duration::from_millis(500));
    scene.select_word(word);
    assert_eq!(scene.selected().as_deref(), Some("beta"));
    let off = scene.along(width_of("alpha beta ga"));
    scene.secondary_click(off);
    if cfg!(target_vendor = "apple") {
        assert_eq!(scene.selected().as_deref(), Some("gamma"));
        assert_eq!(scene.popup(), strings(&READING));
    } else {
        assert_eq!(
            scene.selected(),
            None,
            "a click off the selection clears it"
        );
        assert_eq!(scene.popup(), strings(&["Select all"]));
    }
    scene.key("Escape");
    assert!(scene.popup().is_empty(), "Escape closes the popup");
    scene.t.finish();
}

/// The page under a menu is built again as the menu's route comes above it, and the menu stays:
/// over an area and over a field, each alone on its page and with no focus before the click.
///
/// Red-check: bind the route's keys anew at each build of the route.
/// ```diff
/// src/navigator/route_keys.rs
/// -        if let Some(held) = held {
/// +        if let Some(held) = held.filter(|_| false) {
/// ```
#[test]
pub(crate) fn a_menu_stays_as_the_page_under_it_is_built_again() {
    let area = SelectionArea::new(Text::new(WORDS).style(style()));
    let controller = TextEditingController::with_text(WORDS);
    let field =
        EditableText::new(controller, FocusNode::with_debug_label("field")).semantic_label("Words");
    for (name, page) in [("an area", area.boxed()), ("a field", field.boxed())] {
        let page = Column::new((SizedBox::new(400.0, 40.0).child(page),));
        let window = TestWindow::new(WindowSpec::new(400, 300));
        let mut scene = Scene {
            t: Tester::mount_in(WidgetsApp::new(page), window),
            reports: Reports::default(),
        };
        scene.secondary_click(LogicalPoint::new(20.0, 8.0));
        assert!(!scene.popup().is_empty(), "{name}");
        // A menu closes when its commands are built again, as `FLUI_TEST_RECOMPUTE` has them be.
        scene.key("Escape");
        scene.t.finish();
    }
}

/// The menu key in an area that holds the focus, and assistive
/// technology's `ShowContextMenu` on its document, open the popup; the
/// area then holds the focus, which the popup gives back on closing.
///
/// Red-check: leave `ShowContextMenuIntent` unbound in the area (the key
/// reaches the enclosing answer).
/// ```diff
/// src/text/selection_area/menu.rs
/// -            erased_action::<ShowContextMenuIntent>(ShowSelectionMenu::new(
/// -                &self.handles.menu,
/// -                enclosing.as_ref(),
/// -            )),
/// ```
/// Red-check: offer no `ShowContextMenu` action.
/// ```diff
/// src/text/selection_area/mod.rs
/// -        show_menu_action(semantics, &self.model.handles.menu, move |_ctx| {
/// -            let _outcome = focus.request_focus();
/// -        })
/// -        .child(actions)
/// +        semantics.child(actions)
/// ```
#[test]
pub(crate) fn the_menu_key_and_assistive_technology_open_an_area_s_popup() {
    let mut scene = Scene::with(|area| area);
    let word = scene.along(width_of("alpha be"));
    scene.select_word(word);
    scene.key("ContextMenu");
    assert_eq!(scene.popup(), strings(&READING));
    assert!(
        scene.reports.log.borrow().is_empty(),
        "the area answers the key"
    );
    scene.key("Escape");
    assert_eq!(scene.popup(), Vec::<String>::new());

    let _ = scene.reports.elsewhere.request_focus();
    scene.settle();
    let tree = scene.t.platform().accessibility_tree();
    let document = tree.find(Role::Document).expect("the area's document");
    assert!(
        document.supports_action(Action::ShowContextMenu),
        "the area offers ShowContextMenu"
    );
    scene
        .t
        .platform()
        .accessibility_action(ActionRequest {
            action: Action::ShowContextMenu,
            target_tree: TreeId::ROOT,
            target_node: document.id(),
            data: None,
        })
        .expect("the area takes ShowContextMenu");
    scene.settle();
    assert_eq!(scene.popup(), strings(&READING));
    scene.key("Escape");
    assert!(
        !scene.reports.elsewhere.has_focus(),
        "the menu focused the area"
    );
    scene.key("ContextMenu");
    assert_eq!(scene.popup(), strings(&READING), "the area holds the focus");
    scene.t.finish();
}

/// A handle drag takes the toolbar away until it lets go, and a key takes
/// it.
///
/// Red-check: keep the toolbar through the drag.
/// ```diff
/// src/text/selection_area/input.rs
/// -        self.hide_toolbar(&mut failure);
///  // The magnifier shows over the end the drag holds.
/// ```
/// Red-check: show nothing when a handle lets go (no toolbar after the drag).
/// ```diff
/// src/text/selection_area/menu.rs
/// -        if self.handles.menu.policy().after_handle_drag() {
/// +        if false {
/// ```
#[test]
pub(crate) fn an_area_s_handle_drag_hides_its_toolbar_until_it_lets_go() {
    let mut scene = Scene::with(|area| area);
    let word = scene.along(width_of("alpha be"));
    scene.long_press(word);
    assert_eq!(scene.toolbar(), strings(&READING));

    let from = scene.end_handle(width_of("alpha beta"));
    let to = scene.end_handle(width_of("alpha beta ga"));
    let finger = HeldPointer::touch();
    finger.press(&mut scene.t, from);
    for step in 1..=12_u32 {
        let along = f64::from(step) / 12.0;
        finger.move_to(
            &mut scene.t,
            LogicalPoint::new(
                from.x + (to.x - from.x) * along,
                from.y + (to.y - from.y) * along,
            ),
        );
        scene.t.pump_for(Duration::from_millis(16));
    }
    // The frames after the last move have laid out the dragged handle.
    scene.settle();
    assert!(scene.toolbar().is_empty(), "a drag takes the toolbar");
    finger.release(&mut scene.t);
    scene.settle();
    assert_eq!(scene.selected().as_deref(), Some("beta ga"));
    assert_eq!(scene.toolbar(), strings(&READING), "letting go shows it");

    scene.key("ArrowLeft");
    assert!(scene.toolbar().is_empty(), "a key takes it");
    scene.t.finish();
}

/// An area's secondary click wins over an enclosing `ContextMenuArea`, and
/// an area with no menu leaves the click and the menu key to it.
///
/// Red-check: attach the area's secondary tap whether or not it shows a
/// menu (the enclosing menu never opens).
/// ```diff
/// src/text/selection_area/input.rs
/// -        let has_menu = view.model.handles.menu.look().is_some();
/// +        let has_menu = true;
/// ```
#[test]
pub(crate) fn an_enclosing_menu_answers_only_for_an_area_without_one() {
    let enclosing = |page: BoxedView| {
        ContextMenuArea::try_new(GestureCommand::new("Shout", Shout), [])
            .expect("one labelled command")
            .child(page)
            .boxed()
    };
    let mut scene = Scene::build(|area| area, None, enclosing);
    let word = scene.along(width_of("alpha be"));
    scene.select_word(word);
    scene.secondary_click(word);
    assert_eq!(scene.popup(), strings(&READING));
    scene.key("Escape");
    scene.t.finish();

    let mut scene = Scene::build(SelectionArea::no_menu, None, enclosing);
    let word = scene.along(width_of("alpha be"));
    scene.select_word(word);
    scene.secondary_click(word);
    assert_eq!(scene.popup(), strings(&["Shout"]));
    scene.key("Escape");
    scene.long_press(word);
    assert!(scene.toolbar().is_empty(), "no menu shows no toolbar");
    scene.t.finish();
}

/// An area rebuilt with no menu while its toolbar shows takes the toolbar
/// away, though its handles look the same. Only the area rebuilds.
///
/// Red-check: only show the toolbar again after a rebuild, without taking
/// it away first (the old toolbar stays).
/// ```diff
/// src/text/selection_area/menu.rs
/// -            self.hide_toolbar(&mut failure);
///  self.show_toolbar(&mut failure);
/// ```
#[test]
pub(crate) fn an_area_rebuilt_without_its_menu_takes_its_toolbar_away() {
    let off = Rc::new(Cell::new(false));
    let count: Rc<RefCell<Option<Signal<u32>>>> = Rc::default();
    let heard: Rc<RefCell<Option<String>>> = Rc::default();
    let probe = {
        let (off, count, hears) = (Rc::clone(&off), Rc::clone(&count), Rc::clone(&heard));
        SignalProbe::new(move |signals| {
            count.replace(Some(signals.count));
            let hears = Rc::clone(&hears);
            let area = SelectionArea::new(Column::new((Text::new(WORDS).style(style()),)))
                .on_selection_changed(move |_ctx, change| {
                    *hears.borrow_mut() = change
                        .selected
                        .as_ref()
                        .map(|selected| selected.text.clone());
                });
            let area = if off.get() { area.no_menu() } else { area };
            SizedBox::new(400.0, 40.0).child(area)
        })
    };
    let page = Column::new((SizedBox::new(400.0, 80.0), probe.view()));
    let mut scene = Scene {
        t: Tester::mount_in(
            WidgetsApp::new(page),
            TestWindow::new(WindowSpec::new(400, 300)),
        ),
        reports: Reports {
            heard,
            ..Reports::default()
        },
    };
    let at = scene.along(width_of("alpha be"));
    scene.long_press(at);
    assert_eq!(scene.toolbar(), strings(&READING));

    off.set(true);
    let signal = count.borrow().expect("the probe built");
    probe
        .write(|ctx| signal.set(ctx, 1))
        .expect("the probe's signal takes it");
    scene.settle();
    assert_eq!(scene.toolbar(), Vec::<String>::new());
    assert_eq!(
        scene.selected().as_deref(),
        Some("beta"),
        "the selection stays"
    );
    scene.t.finish();
}

/// An area's handle drag shows the scope's magnifier over the dragged end
/// as it moves, its bottom centre a gap above the end's line, and takes it
/// away with the drag; a scope that turns it off shows none, and the
/// area's own choice wins over the scope's.
///
/// Red-check: leave the magnifier out of the area's handles (none during the
/// drag).
/// ```diff
/// src/text/selection_area/handles.rs
/// -                .chain(drag_magnifier(&model, ctx))
/// ```
/// Red-check: keep it after the release (one after).
/// ```diff
/// src/text/selection_area/handles.rs
/// -                            model.handles.grip.set(None);
/// ```
/// Red-check: ignore the area's own choice (the scope's look).
/// ```diff
/// src/text/selection_area/mod.rs
/// -            view.magnifier.as_ref(),
/// +            None,
/// ```
#[test]
pub(crate) fn an_area_s_handle_drag_shows_the_magnifier_over_the_dragged_end() {
    use flui_widgets::{MagnifierInfo, PlainMagnifier};

    let drag_end = |scene: &mut Scene| {
        let word = scene.along(width_of("alpha be"));
        scene.long_press(word);
        let from = scene.end_handle(width_of("alpha beta"));
        let way = width_of("alpha beta ga") - width_of("alpha beta");
        let stops = [1.0, 2.0, 3.0, 4.0, 5.0, 6.0]
            .map(|step| LogicalPoint::new(from.x + way * step / 6.0, from.y));
        touch_and_rest(&mut scene.t, from, &stops);
        let during = magnifiers(&mut scene.t);
        HeldPointer::touch().release(&mut scene.t);
        scene.settle();
        (during, magnifiers(&mut scene.t))
    };

    let mut scene = Scene::build(
        // As on macOS, letting go shows no toolbar, so only the drag
        // itself takes the magnifier away.
        |area| {
            area.menu_policy(flui_widgets::SelectionMenuPolicy::NEVER.with_after_long_press(true))
        },
        Some(|controls| controls.magnifier(PlainMagnifier::capsule())),
        |page| page,
    );
    let (shown, after) = drag_end(&mut scene);
    assert_eq!(scene.selected().as_deref(), Some("beta ga"));
    assert_eq!(shown.len(), 1, "one magnifier during the drag: {shown:?}");
    let loupe = shown[0];
    assert_eq!((loupe.width(), loupe.height()), (80.0, 48.0));
    let line = scene.paragraph().rect;
    let end_x = line.left() + width_of("alpha beta ga");
    assert!(
        (loupe.center().x - end_x).abs() < 0.5,
        "centred on the end at {end_x}: {loupe:?}"
    );
    assert!(
        (loupe.bottom() - (line.top() - MagnifierInfo::GAP)).abs() < 0.5,
        "a gap above the line at {}: {loupe:?}",
        line.top()
    );
    assert!(after.is_empty(), "the release takes it: {after:?}");

    scene.t.finish();
    let mut scene = Scene::build(
        |area| area,
        Some(|controls| controls.magnifier(PlainMagnifier::capsule()).no_magnifier()),
        |page| page,
    );
    let (shown, _) = drag_end(&mut scene);
    assert!(shown.is_empty(), "turned off shows none: {shown:?}");

    // The area's own choice wins over the scope's.
    scene.t.finish();
    let mut scene = Scene::build(
        |area| area.magnifier(PlainMagnifier::rounded()),
        Some(|controls| controls.magnifier(PlainMagnifier::capsule())),
        |page| page,
    );
    let (shown, _) = drag_end(&mut scene);
    let sizes = shown
        .iter()
        .map(|loupe| (loupe.width(), loupe.height()))
        .collect::<Vec<_>>();
    assert_eq!(sizes, [(78.0, 38.0)], "the area's own look");
    scene.t.finish();
    let mut scene = Scene::build(
        flui_widgets::SelectionArea::no_magnifier,
        Some(|controls| controls.magnifier(PlainMagnifier::capsule())),
        |page| page,
    );
    let (shown, _) = drag_end(&mut scene);
    assert!(shown.is_empty(), "the area turned it off: {shown:?}");
    scene.t.finish();
}

/// While a drag of an area's end handle steps the end over characters,
/// each step plays one selection click, and the magnifier follows the
/// finger between characters: a finger resting a third of a letter past
/// the end has the magnifier centred under it, not on the end.
///
/// Red-check: play no click on a step (none heard).
/// ```diff
/// src/text/selection_area/input.rs
/// -            failure.contain(|| play_step(haptics.as_ref()));
/// ```
/// Red-check: keep the magnifier on the end (centred a third of a letter
/// short).
/// ```diff
/// src/text/selection_area/input.rs
/// -        let along = held.dx - end.dx;
/// +        let along = 0.0;
/// ```
#[test]
pub(crate) fn an_area_s_handle_drag_s_magnifier_follows_the_finger_and_each_step_clicks() {
    use flui_platform::HapticFeedback;
    use flui_widgets::PlainMagnifier;

    let mut scene = Scene::build(
        |area| area,
        Some(|controls| controls.magnifier(PlainMagnifier::capsule())),
        |page| page,
    );
    let at = scene.along(width_of("alpha be"));
    scene.long_press(at);
    let end = width_of("alpha beta");
    let from = scene.end_handle(end);
    // The prefixes of the line the steps stop after.
    let line = "alpha beta gamma";
    let at = |bytes: usize| width_of(&line[..bytes]);
    let letter = at(15) - at(14);
    // Three steps, then a third of the next letter.
    let stops = [at(12), at(13), at(14), at(14) + letter / 3.0];
    // The finger first goes down past the drag slop, which the line's
    // letters keep: a step of one letter alone would not start the drag.
    let below = LogicalPoint::new(from.x, from.y + 30.0);
    let mut way = vec![below];
    way.extend(stops.map(|stop| LogicalPoint::new(below.x + stop - end, below.y)));
    touch_and_rest(&mut scene.t, from, &way);
    let shown = magnifiers(&mut scene.t);
    HeldPointer::touch().release(&mut scene.t);
    scene.settle();
    assert_eq!(scene.selected().as_deref(), Some(&line[6..14]));
    let clicks = scene
        .t
        .platform()
        .haptics()
        .feedback()
        .iter()
        .filter(|kind| **kind == HapticFeedback::SelectionClick)
        .count();
    assert_eq!(clicks, 3, "one click a step");
    assert_eq!(shown.len(), 1, "one magnifier during the drag: {shown:?}");
    let line = scene.paragraph().rect;
    let finger_x = line.left() + stops[3];
    assert!(
        (shown[0].center().x - finger_x).abs() < 0.5,
        "centred under the finger at {finger_x}, the end at {}: {:?}",
        line.left() + stops[2],
        shown[0]
    );
    scene.t.finish();
}
