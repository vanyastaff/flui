//! `ReorderableList`: a row moved by its handle and by a touch long press,
//! reported once with its index counted after removal, the drags that move
//! nothing, the preview while a drag runs, the move commands on keys and
//! assistive technology with their announcement, a dragged row that scrolls
//! out of the built band, and the gesture alternatives across every path.
//!
//! One fixture, a shelf, holds them: an overlay for the drag's feedback over
//! a list of named rows the app moves in its model.
//!
//! The drags, their previews and the rows' motion are played through the scenario tester.
//! These stay on the frame loop of the old harness, each for what it asks that the tester's
//! protocol does not name:
//!
//! - `the_move_commands_move_a_row_and_announce_it` and
//!   `moving_a_row_to_the_end_of_a_long_list_keeps_its_focus` invoke a custom action of a row
//!   by its label and read the polite announcement of the move;
//! - `reorderable_list` runs `assert_gesture_alternatives`, which mounts its subject itself.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use flui_foundation::geometry::{Axis, Offset, Size};
use flui_objects::{
    FocusRingStyle, RenderConstrainedBox, RenderDecoratedBox, RenderParagraph, RenderPhysicalModel,
};
use flui_painting::styling::Color;
use flui_platform::EventTime;
use flui_platform::input::keyboard::{Code, KeyEvent, KeyPress, KeyState, NamedKey};
use flui_protocol::geometry::LogicalPoint;
use flui_rendering::layout::Mounted;
use flui_semantics::Urgency;
use flui_testing::a11y::{A11yTree, Action, ActionData, ActionRequest, NodeId, TreeId};
use flui_testing::gesture_alternatives::{
    AlternativesSubject, GestureAlternativesCheck, assert_gesture_alternatives,
};
use flui_testing::replay::{MouseScript, PointerScript};
use flui_testing::scenario::gesture::{Gesture, Pointer};
use flui_testing::scenario::{HeldPointer, TestWindow, Tester, WindowSpec};
use flui_testing::widgets::SharedSignal;
use flui_view::element::ElementKind;
use flui_view::prelude::*;
use flui_widgets::__test_access::{Navigator, NavigatorHandle};
use flui_widgets::{
    Alternative, DefaultFocusRingStyle, GestureAlternatives, GestureCommand, MenuSpec, PageRoute,
    ReorderCause, ReorderIntent, ReorderPreview, ReorderableList, SelectionArea, SingleActivator,
    SizedBox, Text,
};

use crate::common::{LaidOut, lay_out, tight};

/// A row's height; the list is 400 wide, and the default handle sits at
/// each row's leading end.
const ROW: f64 = 50.0;
/// Where the default handle of a row is pressed: inside the touch minimum
/// square at the row's start.
const HANDLE_X: f64 = 24.0;
/// Where a row's content is pressed.
const CONTENT_X: f64 = 200.0;

/// The middle of row `index`, at `x`.
fn row_at(index: usize, x: f64) -> (f64, f64) {
    #[expect(clippy::cast_precision_loss, reason = "a few hundred rows")]
    let top = index as f64 * ROW;
    (x, top + ROW / 2.0)
}

/// A lift the list handed its proxy decorator.
type Lift = Rc<dyn flui_animation::Animation<f64>>;

/// What the shelf's moves recorded.
#[derive(Default)]
struct Log {
    moves: RefCell<Vec<(usize, usize, ReorderCause)>>,
    previews: RefCell<Vec<ReorderPreview>>,
    /// The texts selected in rows, when the rows are selectable.
    selected: RefCell<Vec<Option<String>>>,
    /// Whether each row's text sits in a `SelectionArea`.
    selectable: std::cell::Cell<bool>,
    /// The rows the item builder built, by index.
    built: RefCell<Vec<usize>>,
    /// Whether the list has a feedback builder, and the rows it built.
    with_feedback: std::cell::Cell<bool>,
    fed: RefCell<Vec<usize>>,
    /// Whether the list dresses its proxy itself, and the lifts it was given
    /// with the dragged row's index.
    decorated: std::cell::Cell<bool>,
    lifts: RefCell<Vec<(usize, Lift)>>,
    /// Whether the rows have no label.
    unlabelled: std::cell::Cell<bool>,
    /// How many times the state of a row was made.
    made: std::cell::Cell<usize>,
}

/// The shelf: its model, what it recorded and whether the list is shown.
#[derive(Clone)]
struct Shelf {
    items: SharedSignal<Vec<String>>,
    shown: SharedSignal<bool>,
    /// Whether the list scrolls horizontally.
    horizontal: SharedSignal<bool>,
    /// Whether the focus ring above the overlay has its second color.
    ring: SharedSignal<bool>,
    log: Rc<Log>,
}

impl Shelf {
    fn new(items: &[&str]) -> Self {
        Self {
            items: SharedSignal::new(
                items
                    .iter()
                    .map(|item| (*item).to_owned())
                    .collect::<Vec<String>>(),
            ),
            shown: SharedSignal::new(true),
            horizontal: SharedSignal::new(false),
            ring: SharedSignal::new(false),
            log: Rc::default(),
        }
    }

    /// `count` rows named `0`, `1`, ….
    fn numbered(count: usize) -> Self {
        let names: Vec<String> = (0..count).map(|index| index.to_string()).collect();
        Self {
            items: SharedSignal::new(names),
            shown: SharedSignal::new(true),
            horizontal: SharedSignal::new(false),
            ring: SharedSignal::new(false),
            log: Rc::default(),
        }
    }

    fn items(&self) -> Vec<String> {
        self.items.value()
    }

    fn moves(&self) -> Vec<(usize, usize, ReorderCause)> {
        self.log.moves.borrow().clone()
    }

    /// The shelf as the root of a window the list fills, 400 by 200.
    fn show(&self) -> Tester {
        Tester::mount_in(
            Desk(self.clone()),
            TestWindow::new(WindowSpec::new(400, 200)),
        )
    }

    /// The shelf laid out by the old harness, for the tests the module names.
    fn laid_out(&self) -> LaidOut {
        let mut laid = lay_out(Desk(self.clone()), tight(400.0, 200.0));
        laid.pump();
        laid
    }
}

/// The navigator whose overlay shows the drag's feedback and the rows'
/// menus, over the shelf's list.
#[derive(Clone)]
struct Desk(Shelf);

impl View for Desk {
    fn create_element(self: std::rc::Rc<Self>) -> ElementKind {
        ElementKind::stateful(self)
    }
}

struct DeskState {
    navigator: NavigatorHandle,
    ring: Signal<bool>,
}

impl StatefulView for Desk {
    type State = DeskState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> DeskState {
        let navigator = NavigatorHandle::new(flui_foundation::BuildPhase::default());
        let shelf = self.0.clone();
        navigator.seed_initial(PageRoute::<()>::new(move |_, _, _| {
            ShelfList(shelf.clone()).into_view().boxed()
        }));
        DeskState {
            navigator,
            ring: self.0.ring.bind(ctx),
        }
    }
}

impl ViewState<Desk> for DeskState {
    /// The focus ring's style sits above the overlay, so a change of it
    /// rebuilds what the overlay shows.
    fn build(&self, _view: &Desk, ctx: &dyn BuildContext) -> impl IntoView {
        let mut style = FocusRingStyle::BUILT_IN;
        if self.ring.get(ctx) {
            style.outer = Color::rgb(0x00, 0x60, 0xC0);
        }
        DefaultFocusRingStyle::new(style, Navigator::new(self.navigator.clone()))
    }
}

/// The list over the shelf's model, rebuilt when the model moves.
#[derive(Clone)]
struct ShelfList(Shelf);

impl View for ShelfList {
    fn create_element(self: std::rc::Rc<Self>) -> ElementKind {
        ElementKind::stateful(self)
    }
}

struct ShelfListState {
    items: Signal<Vec<String>>,
    shown: Signal<bool>,
    /// Whether the list scrolls horizontally.
    horizontal: Signal<bool>,
}

impl StatefulView for ShelfList {
    type State = ShelfListState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> ShelfListState {
        ShelfListState {
            items: self.0.items.bind(ctx),
            shown: self.0.shown.bind(ctx),
            horizontal: self.0.horizontal.bind(ctx),
        }
    }
}

impl ViewState<ShelfList> for ShelfListState {
    fn build(&self, view: &ShelfList, ctx: &dyn BuildContext) -> impl IntoView {
        if !self.shown.get(ctx) {
            return SizedBox::shrink().into_view().boxed();
        }
        let shelf = &view.0;
        let horizontal = self.horizontal.get(ctx);
        // A row is `ROW` along the list, the rest of the cross axis beside its handle.
        let (width, height) = if horizontal {
            (ROW, 152.0)
        } else {
            (352.0, ROW)
        };
        let items = Rc::new(self.items.get(ctx));
        let count = items.len();
        let (rows, labels) = (Rc::clone(&items), items);
        // The keys read the model as it is now, not as it was built: a command
        // delivered before the next rebuild finds the row where the model has it.
        let keys = shelf.items.clone();
        let model = self.items;
        let (fed, with_feedback) = (Rc::clone(&shelf.log), shelf.log.with_feedback.get());
        let (moved, previewed, selecting) = (
            Rc::clone(&shelf.log),
            Rc::clone(&shelf.log),
            Rc::clone(&shelf.log),
        );
        let list = ReorderableList::builder(
            count,
            move |index| keys.peek(|items| items[index].clone()),
            move |item| {
                selecting.built.borrow_mut().push(item.index());
                let name = rows[item.index()].clone();
                // One is twice as high as the others.
                let height = if name == "tall" { 2.0 * height } else { height };
                let text = Kept(name, Rc::clone(&selecting));
                if !selecting.selectable.get() {
                    return SizedBox::new(width, height).child(text).into_view().boxed();
                }
                let record = Rc::clone(&selecting);
                let area = SelectionArea::new(text).on_selection_changed(move |_ctx, change| {
                    record.selected.borrow_mut().push(
                        change
                            .selected
                            .as_ref()
                            .map(|selected| selected.text.clone()),
                    );
                });
                SizedBox::new(width, height).child(area).into_view().boxed()
            },
            move |ctx, change| {
                moved
                    .moves
                    .borrow_mut()
                    .push((change.from, change.to, change.cause));
                model
                    .update(ctx, |items| {
                        let item = items.remove(change.from);
                        items.insert(change.to, item);
                    })
                    .expect("the shelf's signal is alive while its list is mounted");
            },
        )
        .on_reorder_preview(move |_ctx, preview| previewed.previews.borrow_mut().push(preview))
        .item_extent_estimate(ROW)
        .scroll_direction(if horizontal {
            Axis::Horizontal
        } else {
            Axis::Vertical
        });
        let list = if with_feedback {
            list.feedback(move |item| {
                fed.fed.borrow_mut().push(item.index());
                SizedBox::new(120.0, ROW)
            })
        } else {
            list
        };
        let list = if shelf.log.decorated.get() {
            let log = Rc::clone(&shelf.log);
            list.proxy_decorator(move |proxy, index, lift| {
                log.lifts.borrow_mut().push((index, lift));
                proxy
            })
        } else {
            list
        };
        let list = if shelf.log.unlabelled.get() {
            list
        } else {
            list.item_label(move |index| labels[index].clone())
        };
        list.into_view().boxed()
    }
}

/// A row's text, which counts the times its state is made.
#[derive(Clone, StatefulView)]
struct Kept(String, Rc<Log>);

struct KeptState;

impl StatefulView for Kept {
    type State = KeptState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> KeptState {
        self.1.made.set(self.1.made.get() + 1);
        KeptState
    }
}

impl ViewState<Kept> for KeptState {
    fn build(&self, view: &Kept, _ctx: &dyn BuildContext) -> impl IntoView {
        Text::new(view.0.clone())
    }
}

/// The point `(x, y)` of the window.
fn point((x, y): (f64, f64)) -> LogicalPoint {
    LogicalPoint::new(x, y)
}

/// The mouse pressed at `from`, moved past the slop and then to `to`, and held there.
fn mouse_drag(t: &mut Tester, from: (f64, f64), to: (f64, f64)) -> HeldPointer {
    let mouse = HeldPointer::mouse();
    mouse.press(t, point(from));
    mouse.sweep(t, &[point((from.0, from.1 + 15.0)), point(to)]);
    mouse
}

/// Where the frame lays out each paragraph that shows `name`, in tree order.
fn texts_at(t: &mut Tester, name: &str) -> Vec<Offset> {
    t.frame()
        .read_all::<RenderParagraph, String>(|paragraph| {
            paragraph
                .painter()
                .text()
                .map_or_default(flui_painting::typography::InlineSpan::to_plain_text)
                .to_string()
        })
        .into_iter()
        .filter(|(_, shown)| shown == name)
        .filter_map(|(geometry, _)| geometry.rect())
        .map(|bounds| Offset::new(bounds.left(), bounds.top()))
        .collect::<Vec<Offset>>()
}

/// Pump the old harness past every motion a move starts: the rows' 250 ms slides.
fn settle(laid: &mut LaidOut) {
    for _ in 0..24 {
        laid.pump_for(Duration::from_millis(16));
    }
}

fn press(laid: &LaidOut, activator: &SingleActivator) {
    for state in [KeyState::Down(KeyPress::First), KeyState::Up] {
        laid.dispatch_key(
            KeyEvent::new(
                state,
                activator.trigger().clone(),
                Code::Unidentified,
                EventTime::from_nanos(0),
            )
            .with_modifiers(activator.modifiers()),
        );
    }
}

/// Whether `node` or a node beneath it is labelled `row`.
fn names_row(tree: &A11yTree, node: NodeId, row: &str) -> bool {
    let Some(found) = tree.nodes().find(|candidate| candidate.id() == node) else {
        return false;
    };
    found.label() == Some(row)
        || found
            .child_ids()
            .iter()
            .any(|child| names_row(tree, *child, row))
}

/// The node of the row named `row` offering `label`, and the action's id.
fn row_action(laid: &LaidOut, row: &str, label: &str) -> Option<(NodeId, i32)> {
    let tree = laid.a11y_tree()?;
    tree.nodes().find_map(|node| {
        let action = node
            .raw()
            .custom_actions()
            .iter()
            .find(|action| action.description == label)?;
        names_row(&tree, node.id(), row).then_some((node.id(), action.id))
    })
}

/// Invoke `label` on the row named `row`, as assistive technology does.
fn custom_action(laid: &mut LaidOut, row: &str, label: &str) {
    let (target, id) =
        row_action(laid, row, label).unwrap_or_else(|| panic!("row {row:?} offers no {label:?}"));
    laid.invoke_semantics_action(ActionRequest {
        action: Action::CustomAction,
        target_tree: TreeId::ROOT,
        target_node: target,
        data: Some(ActionData::CustomAction(id)),
    })
    .expect("the custom action is delivered");
}

/// Tab into the list, whose one Tab stop is its remembered row, then walk
/// its rows with the arrow keys until the row named `row` offering `label`
/// has focus.
fn focus_row(laid: &mut LaidOut, row: &str, label: &str) {
    press(laid, &SingleActivator::named(NamedKey::Tab));
    laid.pump();
    for _ in 0..32 {
        let focused = row_action(laid, row, label).is_some_and(|(node, _)| {
            laid.a11y_tree()
                .and_then(|tree| tree.focus().map(|focus| focus.id() == node))
                .unwrap_or(false)
        });
        if focused {
            return;
        }
        press(laid, &SingleActivator::named(NamedKey::ArrowDown));
        laid.pump();
    }
    panic!("row {row:?} offering {label:?} never took focus");
}

fn polite(laid: &LaidOut) -> Option<String> {
    laid.a11y_tree()
        .expect("semantics enabled")
        .announcement(Urgency::Polite)
        .map(str::to_owned)
}

fn strings(names: &[&str]) -> Vec<String> {
    names
        .iter()
        .map(|name| (*name).to_owned())
        .collect::<Vec<String>>()
}

// --- Rows ---------------------------------------------------------------------------------------

/// A drag by a row's handle reports the move once, with `to` counted after
/// the item left `from`: "a" dropped on "d" goes last, where "d" was. A drag
/// back onto its own row moves nothing.
pub(crate) fn a_handle_drag_reports_one_move_counted_after_removal() {
    let shelf = Shelf::new(&["a", "b", "c", "d"]);
    let mut t = shelf.show();
    mouse_drag(&mut t, row_at(0, HANDLE_X), row_at(3, HANDLE_X)).release(&mut t);
    t.settle();
    assert_eq!(shelf.moves(), [(0, 3, ReorderCause::Drag)]);
    assert_eq!(shelf.items(), strings(&["b", "c", "d", "a"]));

    mouse_drag(&mut t, row_at(1, HANDLE_X), row_at(1, HANDLE_X)).release(&mut t);
    t.settle();
    assert_eq!(
        shelf.moves().len(),
        1,
        "a row dropped on itself does not move"
    );
    t.finish();
}

/// The mouse drags a row only by its handle; a touch drags it by a long
/// press anywhere on the row, and a quick touch move does not.
pub(crate) fn a_touch_long_press_drags_a_row_and_a_mouse_needs_the_handle() {
    let shelf = Shelf::new(&["a", "b", "c", "d"]);
    let mut t = shelf.show();
    mouse_drag(&mut t, row_at(0, CONTENT_X), row_at(2, CONTENT_X)).release(&mut t);
    t.settle();
    assert_eq!(shelf.moves(), [], "the mouse drags only the handle");

    let finger = HeldPointer::touch();
    finger.press(&mut t, point(row_at(0, CONTENT_X)));
    finger.move_to(&mut t, point(row_at(2, CONTENT_X)));
    finger.release(&mut t);
    t.settle();
    assert_eq!(shelf.moves(), [], "a quick touch move drags nothing");

    finger.press(&mut t, point(row_at(0, CONTENT_X)));
    t.pump_for(Duration::from_secs(1));
    finger.sweep(
        &mut t,
        &[point((CONTENT_X, 40.0)), point(row_at(2, CONTENT_X))],
    );
    finger.release(&mut t);
    t.settle();
    assert_eq!(shelf.moves(), [(0, 2, ReorderCause::Drag)]);
    assert_eq!(shelf.items(), strings(&["b", "c", "a", "d"]));
    t.finish();
}

/// A drag that does not drop moves nothing: Escape, the contact cancelled,
/// and the list unmounted under it.
pub(crate) fn a_drag_that_does_not_drop_moves_nothing() {
    let shelf = Shelf::new(&["a", "b", "c", "d"]);
    let mut t = shelf.show();
    let mouse = mouse_drag(&mut t, row_at(0, HANDLE_X), row_at(2, HANDLE_X));
    t.press_keys(&["Escape"]);
    mouse.release(&mut t);
    t.settle();
    assert_eq!(shelf.moves(), [], "Escape cancels the drag");

    mouse.press(&mut t, point(row_at(0, HANDLE_X)));
    mouse.sweep(
        &mut t,
        &[point(row_at(1, HANDLE_X)), point(row_at(2, HANDLE_X))],
    );
    mouse.cancel(&mut t);
    t.settle();
    assert_eq!(shelf.moves(), [], "a cancelled contact drops nothing");

    let mouse = mouse_drag(&mut t, row_at(0, HANDLE_X), row_at(2, HANDLE_X));
    assert_eq!(texts_at(&mut t, "a").len(), 2, "the row and its proxy");
    shelf.shown.update(|shown| *shown = false);
    t.pump();
    assert!(
        texts_at(&mut t, "a").is_empty(),
        "the proxy leaves with the list, in the same frame"
    );
    mouse.release(&mut t);
    t.settle();
    assert_eq!(shelf.moves(), [], "an unmounted list drops nothing");
    assert_eq!(shelf.items(), strings(&["a", "b", "c", "d"]));
    t.finish();
}

/// While a drag runs, the preview reports where a drop would put the row,
/// once per change, from the dragged item's index: the position of the row
/// it moves over, none between two rows, the same position over the list's
/// space after its last row, "over none" once the drag leaves the list, and
/// once more when a drag ends over a row.
pub(crate) fn the_preview_follows_the_drag_over_the_rows() {
    let shelf = Shelf::new(&["a", "b", "c", "d"]);
    let seen = || -> Vec<(usize, Option<usize>)> {
        shelf
            .log
            .previews
            .borrow()
            .iter()
            .map(|preview| (preview.from, preview.over))
            .collect::<Vec<_>>()
    };
    let mut t = shelf.show();
    let mouse = mouse_drag(&mut t, row_at(0, HANDLE_X), row_at(1, HANDLE_X));
    mouse.sweep(
        &mut t,
        &[
            point((HANDLE_X, row_at(1, HANDLE_X).1 + 2.0)),
            point(row_at(3, HANDLE_X)),
        ],
    );
    assert_eq!(seen(), [(0, Some(0)), (0, Some(1)), (0, Some(3))]);
    mouse.move_to(&mut t, point((450.0, row_at(1, HANDLE_X).1)));
    assert_eq!(
        seen(),
        [(0, Some(0)), (0, Some(1)), (0, Some(3)), (0, None)],
        "a drag that left the list is over no row"
    );
    mouse.move_to(&mut t, point(row_at(2, HANDLE_X)));
    t.press_keys(&["Escape"]);
    mouse.release(&mut t);
    t.settle();
    assert_eq!(
        seen(),
        [
            (0, Some(0)),
            (0, Some(1)),
            (0, Some(3)),
            (0, None),
            (0, Some(2)),
            (0, None)
        ],
        "a cancelled drag ends over no row"
    );
    assert_eq!(shelf.moves(), []);
    t.finish();

    // Two rows fill half the list: the space after them is nearest the last
    // place, and a drop there lands in it.
    let short = Shelf::new(&["a", "b"]);
    let mut t = short.show();
    let mouse = mouse_drag(&mut t, row_at(0, HANDLE_X), row_at(1, HANDLE_X));
    mouse.move_to(&mut t, point((HANDLE_X, 3.0 * ROW)));
    let previews = short
        .log
        .previews
        .borrow()
        .iter()
        .map(|preview| preview.over)
        .collect::<Vec<_>>();
    assert_eq!(
        previews,
        [Some(0), Some(1)],
        "the list below its last row keeps the gap"
    );
    mouse.release(&mut t);
    t.settle();
    assert_eq!(short.moves(), [(0, 1, ReorderCause::Drag)]);
    t.finish();
}

/// A drag shows the list's feedback under the pointer, the row's label by
/// default, and never a second copy of the row's content: what a row owns
/// alone (a field's focus node, a controller) is never mounted twice.
pub(crate) fn a_drag_shows_the_feedback_and_never_a_second_copy_of_the_row() {
    /// How many boxes the frame lays out at the size of a row's content, beside its 44-wide handle.
    fn contents(t: &mut Tester) -> usize {
        t.frame()
            .render_all::<Mounted<RenderConstrainedBox>>()
            .iter()
            .filter(|content| content.size == Some(Size::new(356.0, ROW)))
            .count()
    }
    let shelf = Shelf::new(&["a", "b", "c", "d"]);
    let mut t = shelf.show();
    assert_eq!(contents(&mut t), 4, "the rows' content is laid out");
    let mouse = mouse_drag(&mut t, row_at(0, HANDLE_X), row_at(2, HANDLE_X));
    assert_eq!(contents(&mut t), 4, "the drag mounts no copy of the row");
    assert_eq!(
        texts_at(&mut t, "a").len(),
        2,
        "the feedback shows the row's label"
    );
    mouse.release(&mut t);
    t.settle();
    t.finish();

    let shelf = Shelf::new(&["a", "b", "c", "d"]);
    shelf.log.with_feedback.set(true);
    let mut t = shelf.show();
    let mouse = mouse_drag(&mut t, row_at(1, HANDLE_X), row_at(3, HANDLE_X));
    assert!(
        shelf.log.fed.borrow().contains(&1),
        "the dragged row's feedback comes from the list's builder"
    );
    mouse.release(&mut t);
    t.settle();
    assert_eq!(shelf.moves(), [(1, 3, ReorderCause::Drag)]);
    t.finish();
}

/// A drag of a row without a label shows a plate the row's size, so the drag
/// is seen, and keeps that size when the row is rebuilt during the drag; the
/// plate is gone when the drag ends.
pub(crate) fn a_drag_of_an_unlabelled_row_shows_a_plate_of_its_size() {
    /// The decorated boxes of the frame, and how many of them are the size of a row.
    fn plates(t: &mut Tester) -> (usize, usize) {
        let plates = t.frame().render_all::<Mounted<RenderDecoratedBox>>();
        let sized = plates
            .iter()
            .filter(|plate| plate.size == Some(Size::new(400.0, ROW)))
            .count();
        (plates.len(), sized)
    }
    let shelf = Shelf::new(&["a", "b", "c", "d"]);
    shelf.log.unlabelled.set(true);
    let mut t = shelf.show();
    let (resting, sized) = plates(&mut t);
    let mouse = mouse_drag(&mut t, row_at(0, HANDLE_X), row_at(2, HANDLE_X));
    let dragging = plates(&mut t);
    assert_eq!(
        dragging,
        (resting + 1, sized + 1),
        "the drag shows one plate, the size of the row"
    );
    // The app rebuilds the list during the drag: the plate keeps its size.
    shelf.items.update(|items| "z".clone_into(&mut items[3]));
    t.pump();
    shelf.ring.update(|ring| *ring = true);
    mouse.move_to(&mut t, point(row_at(1, HANDLE_X)));
    t.settle();
    assert_eq!(plates(&mut t), dragging, "a rebuild keeps the plate");
    t.press_keys(&["Escape"]);
    mouse.release(&mut t);
    t.settle();
    assert_eq!(plates(&mut t).0, resting, "the plate leaves with the drag");
    t.finish();
}

/// A list turned horizontal after it mounted drags its rows by a handle
/// moved along the new axis: the handles' recognizers follow the list's axis.
pub(crate) fn a_list_that_turns_horizontal_drags_along_its_new_axis() {
    let shelf = Shelf::new(&["a", "b", "c", "d"]);
    let mut t = shelf.show();
    shelf.horizontal.update(|horizontal| *horizontal = true);
    t.pump();
    t.settle();
    // A horizontal row is a column `ROW` wide, its handle band on top.
    let handle = |index: f64| (index * ROW + ROW / 2.0, HANDLE_X);
    let mouse = HeldPointer::mouse();
    mouse.press(&mut t, point(handle(0.0)));
    mouse.sweep(
        &mut t,
        &[point((handle(0.0).0 + 15.0, HANDLE_X)), point(handle(3.0))],
    );
    mouse.release(&mut t);
    t.settle();
    assert_eq!(shelf.moves(), [(0, 3, ReorderCause::Drag)]);
    t.finish();
}

/// The move commands: Alt+Down with focus in a row and assistive
/// technology's "Move to the end" move it as a command, and the move is
/// announced with the row's name and new position. A row offers only the
/// moves that apply to it, and each move starts from where the model has the
/// row now.
pub(crate) fn the_move_commands_move_a_row_and_announce_it() {
    let shelf = Shelf::new(&["a", "b", "c", "d"]);
    let mut laid = shelf.laid_out();
    laid.enable_semantics();
    laid.pump();
    assert!(
        row_action(&laid, "a", "Move up").is_none(),
        "the first row has no Move up"
    );
    assert!(
        row_action(&laid, "d", "Move down").is_none(),
        "the last row has no Move down"
    );

    focus_row(&mut laid, "b", "Move down");
    press(&laid, &SingleActivator::named(NamedKey::ArrowDown).alt());
    settle(&mut laid);
    assert_eq!(shelf.moves(), [(1, 2, ReorderCause::Command)]);
    assert_eq!(shelf.items(), strings(&["a", "c", "b", "d"]));
    assert_eq!(polite(&laid).as_deref(), Some("Moved b to position 3 of 4"));

    custom_action(&mut laid, "a", "Move to the end");
    settle(&mut laid);
    assert_eq!(shelf.moves()[1], (0, 3, ReorderCause::Command));
    assert_eq!(shelf.items(), strings(&["c", "b", "d", "a"]));
    assert_eq!(polite(&laid).as_deref(), Some("Moved a to position 4 of 4"));

    // Two commands before the next rebuild: each moves the row from where
    // the model has it now, so Alt+Up undoes Alt+Down.
    focus_row(&mut laid, "b", "Move down");
    press(&laid, &SingleActivator::named(NamedKey::ArrowDown).alt());
    press(&laid, &SingleActivator::named(NamedKey::ArrowUp).alt());
    settle(&mut laid);
    assert_eq!(
        shelf.moves()[2..],
        [(1, 2, ReorderCause::Command), (2, 1, ReorderCause::Command)]
    );
    assert_eq!(shelf.items(), strings(&["c", "b", "d", "a"]));

    // The first row binds Alt+Up too: after Alt+Down it is no longer first.
    let shelf = Shelf::new(&["a", "b", "c"]);
    let mut laid = shelf.laid_out();
    laid.enable_semantics();
    laid.pump();
    focus_row(&mut laid, "a", "Move down");
    press(&laid, &SingleActivator::named(NamedKey::ArrowDown).alt());
    press(&laid, &SingleActivator::named(NamedKey::ArrowUp).alt());
    settle(&mut laid);
    assert_eq!(
        shelf.moves(),
        [(0, 1, ReorderCause::Command), (1, 0, ReorderCause::Command)]
    );
    assert_eq!(shelf.items(), strings(&["a", "b", "c"]));
}

/// A dragged row scrolled out of the built band keeps its drag: resting at
/// the list's bottom edge scrolls it, and the drop far down moves the row
/// there.
pub(crate) fn a_dragged_row_scrolled_out_of_the_band_still_drops() {
    let shelf = Shelf::numbered(200);
    let mut t = shelf.show();
    let mouse = mouse_drag(&mut t, row_at(0, HANDLE_X), (HANDLE_X, 196.0));
    t.pump_for(Duration::from_secs(4));
    mouse.move_to(&mut t, point((HANDLE_X, 100.0)));
    mouse.release(&mut t);
    t.settle();
    let moves = shelf.moves();
    assert_eq!(moves.len(), 1, "the drag outlived its row: {moves:?}");
    let (from, to, cause) = moves[0];
    assert_eq!((from, cause), (0, ReorderCause::Drag));
    assert!(to > 20, "the row dropped far down the list, at {to}");
    t.finish();
}

/// A row and the selectable text inside it both want a touch long press: the
/// deeper one wins, so the long press selects a word and moves nothing, and
/// the row's handle still drags it.
pub(crate) fn a_long_press_on_selectable_text_selects_and_the_handle_still_drags() {
    let shelf = Shelf::new(&["alpha beta", "b", "c"]);
    shelf.log.selectable.set(true);
    let mut t = shelf.show();
    let (_, y) = row_at(0, 0.0);
    t.perform(
        &Gesture::new()
            .pointer(
                Pointer::touch(LogicalPoint::new(HANDLE_X + 30.0, y))
                    .down()
                    .hold(Duration::from_millis(800))
                    .up(),
            )
            .build(),
    );
    t.settle();
    assert_eq!(shelf.moves(), [], "the long press moved the row");
    assert!(
        shelf
            .log
            .selected
            .borrow()
            .iter()
            .flatten()
            .any(|text| text == "alpha"),
        "the long press selected the word under it: {:?}",
        shelf.log.selected.borrow()
    );

    mouse_drag(&mut t, row_at(0, HANDLE_X), row_at(2, HANDLE_X)).release(&mut t);
    t.settle();
    assert_eq!(shelf.moves(), [(0, 2, ReorderCause::Drag)]);
    t.finish();
}

/// "Move to the end" in a long lazy list keeps focus on the moved row: the
/// list brings it into view at its new place and focus follows its key.
pub(crate) fn moving_a_row_to_the_end_of_a_long_list_keeps_its_focus() {
    let shelf = Shelf::numbered(10_000);
    let mut laid = shelf.laid_out();
    laid.enable_semantics();
    laid.pump();
    focus_row(&mut laid, "0", "Move to the end");
    press(&laid, &SingleActivator::named(NamedKey::End).alt());
    settle(&mut laid);
    assert_eq!(shelf.moves(), [(0, 9_999, ReorderCause::Command)]);
    let focused = laid
        .a11y_tree()
        .and_then(|tree| tree.focus().map(|node| names_row(&tree, node.id(), "0")));
    assert_eq!(focused, Some(true), "focus stayed on the moved row");
}

// --- Input-path matrix --------------------------------------------------------------------------

/// The middle row's alternatives as `assert_gesture_alternatives` reads
/// them: its four moves, in a menu.
fn middle_row_alternatives() -> GestureAlternatives {
    let menu = MenuSpec::new(
        GestureCommand::new("Move to the start", ReorderIntent::Start),
        |_ctx, _request| {},
    )
    .item(GestureCommand::new("Move up", ReorderIntent::Up))
    .item(GestureCommand::new("Move down", ReorderIntent::Down))
    .item(GestureCommand::new("Move to the end", ReorderIntent::End));
    GestureAlternatives::try_new(Alternative::ContextMenu(menu)).expect("distinct moves")
}

/// The gesture of "Move to the start": the middle row's handle dragged onto
/// the first row.
fn drag_the_middle_row_to_the_start() -> PointerScript {
    let (x, y) = row_at(1, HANDLE_X);
    let (_, top) = row_at(0, HANDLE_X);
    MouseScript::new("the middle row's handle onto the first row")
        .press(Offset::new(x, y))
        .wait(Duration::from_millis(16))
        .move_to(Offset::new(x, y - 15.0))
        .wait(Duration::from_millis(16))
        .move_to(Offset::new(x, top))
        .wait(Duration::from_millis(16))
        .release()
        .build()
        .expect("the drag releases its button")
}

/// Matrix row: `ReorderableList`. Each move of a row is reached by the
/// handle drag, assistive technology's action, its Alt key, and the row's
/// menu opened by every path a menu has, each leaving the same model and
/// announcement.
pub(crate) fn reorderable_list() {
    assert_gesture_alternatives(&GestureAlternativesCheck::new(
        "ReorderableList",
        tight(400.0, 200.0),
        drag_the_middle_row_to_the_start(),
        || {
            let shelf = Shelf::new(&["a", "b", "c"]);
            let items = shelf.items.clone();
            AlternativesSubject::new(Desk(shelf), &middle_row_alternatives(), move || {
                items.value()
            })
        },
    ));
}

/// Where row `name`'s text is laid out; with a feedback builder only the rows
/// show text.
fn text_at(t: &mut Tester, name: &str) -> Offset {
    let shown = texts_at(t, name);
    let [at] = shown[..] else {
        panic!("one paragraph shows {name:?}, found {}", shown.len());
    };
    at
}

/// Where the proxy the shelf's feedback builder makes rests while a drag shows it: the corner
/// its box has around its centre, which the scale of the lift keeps in place.
fn proxy_at(t: &mut Tester) -> Option<Offset> {
    t.frame()
        .render_all::<Mounted<RenderConstrainedBox>>()
        .into_iter()
        .find(|proxy| proxy.size == Some(Size::new(120.0, ROW)))
        .and_then(|proxy| proxy.rect())
        .map(|bounds| {
            let centre = bounds.center();
            Offset::new(centre.x - 60.0, centre.y - ROW / 2.0)
        })
}

/// The elevation of the default proxy decorator's physical model.
fn lift_elevation(t: &mut Tester) -> f64 {
    let lifted = t
        .frame()
        .read_all::<Mounted<RenderPhysicalModel>, f64>(|surface| {
            surface.configuration().elevation()
        });
    let [(_, elevation)] = lifted[..] else {
        panic!("one lifted proxy, found {}", lifted.len());
    };
    elevation
}

/// The motions the transforms of a lifted row state halfway through the 150 ms lift and once
/// it has settled (ADR-0425 §2), for `transform_motion`'s table.
pub(crate) fn lift_motions() -> (
    Vec<flui_rendering::traits::Motion>,
    Vec<flui_rendering::traits::Motion>,
) {
    let shelf = Shelf::new(&["a", "b", "c", "d"]);
    shelf.log.with_feedback.set(true);
    let mut t = shelf.show();
    let mouse = mouse_drag(&mut t, row_at(0, HANDLE_X), row_at(2, HANDLE_X));
    t.pump_for(Duration::from_millis(75));
    let lifting = crate::transform_motion::stated_motions(&mut t);
    t.settle();
    let lifted = crate::transform_motion::stated_motions(&mut t);
    mouse.release(&mut t);
    t.settle();
    t.finish();
    (lifting, lifted)
}

/// Whether `value` lies strictly between `a` and `b`.
fn strictly_between(value: f64, a: f64, b: f64) -> bool {
    value > a.min(b) && value < a.max(b)
}

/// Whether two points match to a tenth of a pixel.
fn near(a: Offset, b: Offset) -> bool {
    (a.dx - b.dx).abs() < 0.1 && (a.dy - b.dy).abs() < 0.1
}

/// The text of a row rests beside its 44-wide default handle.
const TEXT_X: f64 = 44.0;

/// A drag lifts a proxy from the row's place: it keeps the content's offset
/// from the pointer, rises to elevation 6 over 150 ms, and the dragged row
/// becomes the gap the rows between make room for, each sliding one row
/// over 250 ms as the drag's target changes.
pub(crate) fn a_dragged_row_lifts_and_the_rows_make_room() {
    let shelf = Shelf::new(&["a", "b", "c", "d"]);
    shelf.log.with_feedback.set(true);
    let mut t = shelf.show();
    let pointer = row_at(2, HANDLE_X);
    let mouse = mouse_drag(&mut t, row_at(0, HANDLE_X), pointer);
    // The row was at (0, 0) when its handle was pressed at (24, 25): the
    // proxy keeps that offset from the pointer.
    let proxy = proxy_at(&mut t).expect("the drag shows its proxy");
    assert!(
        near(
            proxy,
            Offset::new(pointer.0 - HANDLE_X, pointer.1 - ROW / 2.0)
        ),
        "the proxy lifts from the row's place: {proxy:?}"
    );
    t.pump_for(Duration::from_millis(75));
    let mid = lift_elevation(&mut t);
    assert!(strictly_between(mid, 0.0, 6.0), "halfway lifted: {mid}");
    t.pump_for(Duration::from_millis(50));
    let (b, c) = (text_at(&mut t, "b").dy, text_at(&mut t, "c").dy);
    assert!(strictly_between(b, ROW, 0.0), "b makes room: {b}");
    assert!(strictly_between(c, 2.0 * ROW, ROW), "c makes room: {c}");
    t.settle();
    assert_eq!(lift_elevation(&mut t), 6.0, "lifted");
    assert_eq!(text_at(&mut t, "b"), Offset::new(TEXT_X, 0.0));
    assert_eq!(text_at(&mut t, "c"), Offset::new(TEXT_X, ROW));
    assert_eq!(
        text_at(&mut t, "a"),
        Offset::new(TEXT_X, 2.0 * ROW),
        "the gap"
    );
    assert_eq!(text_at(&mut t, "d"), Offset::new(TEXT_X, 3.0 * ROW));
    assert_eq!(shelf.moves(), [], "nothing moves before the drop");
    mouse.release(&mut t);
    t.settle();
    t.finish();
}

/// A drag that goes straight back to the row that made room for it puts its row back, whether
/// that row has come to rest or is on its way: the finger is where the row was taken.
pub(crate) fn a_drag_goes_back_to_the_row_that_made_room() {
    for on_the_way in [Duration::from_millis(100), Duration::from_secs(1)] {
        let shelf = Shelf::new(&["a", "b", "c"]);
        let mut t = shelf.show();
        let mouse = mouse_drag(&mut t, row_at(0, HANDLE_X), row_at(1, HANDLE_X));
        t.pump_for(on_the_way);
        assert!(text_at(&mut t, "b").dy < ROW, "b makes room");
        mouse.move_to(&mut t, LogicalPoint::new(HANDLE_X, 5.0));
        t.settle();
        assert_eq!(text_at(&mut t, "b").dy, ROW, "b is back, {on_the_way:?}");
        mouse.release(&mut t);
        t.settle();
        assert_eq!(shelf.moves(), [], "let go where it was taken");
        t.finish();
    }
}

/// Over a row longer than its own a drag makes its gap where the middle of the gap is nearest, and
/// stays there: a pointer that trembles while the rows slide past it sends nothing to and fro.
pub(crate) fn a_drag_over_a_longer_row_keeps_one_place() {
    let shelf = Shelf::new(&["a", "tall", "c"]);
    let mut t = shelf.show();
    let mouse = mouse_drag(&mut t, row_at(0, HANDLE_X), (HANDLE_X, ROW + 5.0));
    let tremble = |t: &mut Tester, y: f64| {
        for step in 0..12_u8 {
            let y = y + f64::from(step % 2);
            mouse.move_to(t, LogicalPoint::new(HANDLE_X, y));
            t.pump_for(Duration::from_millis(30));
        }
        t.settle();
        shelf.log.previews.borrow_mut().drain(..).count()
    };
    assert_eq!(tremble(&mut t, ROW + 5.0), 1, "over its own place");
    assert_eq!(
        text_at(&mut t, "tall").dy,
        ROW,
        "the near half makes no room"
    );
    assert_eq!(tremble(&mut t, 2.0 * ROW + 5.0), 1, "over one place more");
    assert_eq!(text_at(&mut t, "tall").dy, 0.0, "the far half does");
    mouse.release(&mut t);
    t.settle();
    assert_eq!(shelf.moves(), [(0, 1, ReorderCause::Drag)]);
    t.finish();

    // The place is the pointer's, however it came there.
    for passes_b in [false, true] {
        let shelf = Shelf::new(&["a", "b", "tall"]);
        let mut t = shelf.show();
        let mouse = mouse_drag(&mut t, row_at(0, HANDLE_X), row_at(0, HANDLE_X));
        if passes_b {
            mouse.move_to(&mut t, point(row_at(1, HANDLE_X)));
            t.pump();
        }
        mouse.move_to(&mut t, point((HANDLE_X, 2.0 * ROW + 5.0)));
        mouse.release(&mut t);
        t.settle();
        assert_eq!(shelf.moves(), [(0, 1, ReorderCause::Drag)]);
        t.finish();
    }
}

/// The one row of a list has no moves to offer, and what was around it for them goes; its state
/// and the drag it is under stay, both ways.
pub(crate) fn a_row_left_alone_keeps_its_state_and_its_drag() {
    let shelf = Shelf::new(&["a", "b"]);
    let mut t = shelf.show();
    let mouse = mouse_drag(&mut t, row_at(0, HANDLE_X), row_at(0, HANDLE_X));
    shelf.items.set(strings(&["a"]));
    t.settle();
    shelf.items.set(strings(&["a", "c", "d"]));
    t.settle();
    assert_eq!(shelf.log.made.get(), 4, "a, b, c and d, each made once");
    mouse.move_to(&mut t, point(row_at(2, HANDLE_X)));
    mouse.release(&mut t);
    t.settle();
    assert_eq!(shelf.moves(), [(0, 2, ReorderCause::Drag)]);
    t.finish();
}

/// Rows that leave under a drag leave its row where it is shown: last where it was last, and first
/// once the drag has moved over it there.
pub(crate) fn a_dragged_row_keeps_its_place_as_rows_leave() {
    let shelf = Shelf::new(&["a", "b", "c"]);
    shelf.log.with_feedback.set(true);
    let mut t = shelf.show();
    let mouse = mouse_drag(&mut t, row_at(0, HANDLE_X), row_at(2, HANDLE_X));
    shelf.items.set(strings(&["a", "c"]));
    t.settle();
    assert_eq!(text_at(&mut t, "a").dy, ROW, "still last");
    mouse.release(&mut t);
    t.settle();
    assert_eq!(shelf.moves(), [(0, 1, ReorderCause::Drag)]);

    let mouse = mouse_drag(&mut t, row_at(1, HANDLE_X), row_at(1, HANDLE_X));
    shelf.items.set(strings(&["a"]));
    t.settle();
    mouse.move_to(&mut t, point(row_at(0, HANDLE_X)));
    shelf.items.set(strings(&["b", "a"]));
    t.settle();
    assert_eq!(text_at(&mut t, "a").dy, 0.0, "still first");
    mouse.release(&mut t);
    t.settle();
    assert_eq!(shelf.items(), strings(&["a", "b"]));
    t.finish();
}

/// A drop reports the move once, with `to` counted after removal, and the
/// row lands in its new place from where the proxy was let go, over 250 ms;
/// the app's model, moved in `on_reorder`, keeps the same row.
pub(crate) fn a_dropped_row_lands_from_where_it_was_let_go() {
    let shelf = Shelf::new(&["a", "b", "c", "d"]);
    shelf.log.with_feedback.set(true);
    let mut t = shelf.show();
    let mouse = mouse_drag(&mut t, row_at(0, HANDLE_X), row_at(2, HANDLE_X));
    mouse.move_to(
        &mut t,
        LogicalPoint::new(HANDLE_X + 30.0, row_at(2, HANDLE_X).1 + 10.0),
    );
    t.settle();
    // The proxy shows the row, whose text sits beside the handle.
    let proxy = proxy_at(&mut t).expect("the drag shows its proxy") + Offset::new(TEXT_X, 0.0);
    mouse.release(&mut t);
    assert_eq!(
        shelf.moves(),
        [(0, 2, ReorderCause::Drag)],
        "reported by the release"
    );
    assert!(proxy_at(&mut t).is_none(), "the proxy is gone");
    let start = text_at(&mut t, "a");
    assert!(near(start, proxy), "{start:?} lands from {proxy:?}");
    halfway(&mut t);
    let mid = text_at(&mut t, "a");
    assert!(
        strictly_between(mid.dx, proxy.dx, TEXT_X) && strictly_between(mid.dy, proxy.dy, 2.0 * ROW),
        "on its way: {mid:?}"
    );
    t.settle();
    assert_eq!(text_at(&mut t, "a"), Offset::new(TEXT_X, 2.0 * ROW));
    assert_eq!(shelf.items(), strings(&["b", "c", "a", "d"]));
    assert_eq!(shelf.moves().len(), 1, "once");

    // Down the other way: `to` is where the row lands.
    mouse_drag(&mut t, row_at(3, HANDLE_X), row_at(1, HANDLE_X)).release(&mut t);
    t.settle();
    assert_eq!(shelf.moves()[1], (3, 1, ReorderCause::Drag));
    assert_eq!(shelf.items(), strings(&["b", "d", "c", "a"]));
    assert_eq!(text_at(&mut t, "d"), Offset::new(TEXT_X, ROW));
    t.finish();
}

/// Escape cancels a drag: nothing is reported, the row returns to its place
/// from where the proxy was with the same motion, and the rows that made
/// room slide back.
pub(crate) fn a_cancelled_drag_returns_the_row_to_its_place() {
    let shelf = Shelf::new(&["a", "b", "c", "d"]);
    shelf.log.with_feedback.set(true);
    let mut t = shelf.show();
    let mouse = mouse_drag(&mut t, row_at(0, HANDLE_X), row_at(2, HANDLE_X));
    t.settle();
    // The proxy shows the row, whose text sits beside the handle.
    let proxy = proxy_at(&mut t).expect("the drag shows its proxy") + Offset::new(TEXT_X, 0.0);
    t.press_keys(&["Escape"]);
    assert!(
        near(text_at(&mut t, "a"), proxy),
        "it returns from the proxy"
    );
    halfway(&mut t);
    let (a, b) = (text_at(&mut t, "a").dy, text_at(&mut t, "b").dy);
    assert!(strictly_between(a, proxy.dy, 0.0), "a on its way back: {a}");
    assert!(strictly_between(b, 0.0, ROW), "b on its way back: {b}");
    mouse.release(&mut t);
    t.settle();
    assert_eq!(shelf.moves(), []);
    for (index, name) in ["a", "b", "c", "d"].into_iter().enumerate() {
        #[expect(clippy::cast_precision_loss, reason = "four rows")]
        let top = index as f64 * ROW;
        assert_eq!(text_at(&mut t, name), Offset::new(TEXT_X, top), "{name}");
    }
    t.finish();
}

/// A move command slides the row and its neighbour to their new places with
/// the motion a drag's rows use.
pub(crate) fn a_move_command_slides_the_rows() {
    let shelf = Shelf::new(&["a", "b", "c", "d"]);
    let mut t = shelf.show();
    // Tab stops at the list's first row, and the arrow walks to the second.
    t.press_keys(&["Tab", "ArrowDown"]);
    t.settle();
    t.press_keys(&["Alt+ArrowDown"]);
    assert_eq!(
        shelf.moves(),
        [(1, 2, ReorderCause::Command)],
        "the row with focus moves"
    );
    let b_text = |t: &mut Tester| {
        texts_at(t, "b")
            .into_iter()
            .map(|at| at.dy)
            .find(|y| *y < 4.0 * ROW)
            .expect("row b is laid out")
    };
    // The chord's releases are frames of their own, so the slide has taken its first step.
    let b = b_text(&mut t);
    assert!(
        (ROW..ROW + 1.0).contains(&b),
        "b sets off from where it was: {b}"
    );
    halfway(&mut t);
    let b = b_text(&mut t);
    assert!(strictly_between(b, ROW, 2.0 * ROW), "b on its way: {b}");
    t.settle();
    assert_eq!(b_text(&mut t), 2.0 * ROW);
    t.finish();
}

/// Under reduced motion the proxy shows lifted and the rows make room, land
/// and slide on their next frame; the app's decorator gets the dragged row's
/// index and the lift.
pub(crate) fn reduced_motion_moves_the_rows_at_once() {
    let shelf = Shelf::new(&["a", "b", "c", "d"]);
    shelf.log.with_feedback.set(true);
    let mut t = shelf.show();
    t.platform()
        .set_motion(flui_animation::MotionOverride::Reduce);
    t.pump();
    let mouse = mouse_drag(&mut t, row_at(0, HANDLE_X), row_at(2, HANDLE_X));
    t.pump();
    assert_eq!(lift_elevation(&mut t), 6.0, "lifted at once");
    assert_eq!(
        text_at(&mut t, "b"),
        Offset::new(TEXT_X, 0.0),
        "room at once"
    );
    mouse.move_to(
        &mut t,
        LogicalPoint::new(HANDLE_X + 30.0, row_at(2, HANDLE_X).1),
    );
    mouse.release(&mut t);
    t.pump();
    assert_eq!(
        text_at(&mut t, "a"),
        Offset::new(TEXT_X, 2.0 * ROW),
        "landed at once"
    );
    t.finish();

    let shelf = Shelf::new(&["a", "b", "c", "d"]);
    shelf.log.with_feedback.set(true);
    shelf.log.decorated.set(true);
    let mut t = shelf.show();
    let mouse = mouse_drag(&mut t, row_at(1, HANDLE_X), row_at(3, HANDLE_X));
    let (index, lift) = shelf.log.lifts.borrow().last().cloned().expect("decorated");
    assert_eq!(index, 1);
    assert!(lift.value() < 1.0, "the lift starts");
    t.pump_for(Duration::from_millis(75));
    assert!(strictly_between(lift.value(), 0.0, 1.0), "halfway");
    t.settle();
    assert_eq!(lift.value(), 1.0);
    assert!(
        t.frame()
            .render_all::<Mounted<RenderPhysicalModel>>()
            .is_empty(),
        "the app's decorator replaces the default"
    );
    mouse.release(&mut t);
    t.settle();
    t.finish();
}

/// Run a slide that started on the last frame to its middle: its clock takes
/// its first tick on the next frame, then 125 ms of its 250.
fn halfway(t: &mut Tester) {
    t.pump_for(Duration::from_millis(16));
    t.pump_for(Duration::from_millis(125));
}
