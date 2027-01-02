//! `ReorderableGrid`: a tile moved by its handle any way and by a touch long
//! press, the moves along a row and across rows with their announcement, row
//! moves that follow the rows the grid lays out, in a right-to-left locale
//! too, and the gesture alternatives across every path.
//!
//! One fixture, a board, holds them: an overlay for the drag's feedback over
//! a grid of named tiles the app moves in its model, at most `TILE` wide.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use flui_foundation::TextDirection;
use flui_foundation::geometry::{Axis, Offset};
use flui_interaction::events::{
    PointerKind, make_down_event_for_id, make_move_event_for_id, make_up_event_for_id,
};
use flui_painting::Alignment;
use flui_platform::EventTime;
use flui_platform::input::keyboard::{Code, KeyEvent, KeyPress, KeyState, NamedKey};
use flui_protocol::geometry::LogicalPoint;
use flui_protocol::input::ActionSequence;
use flui_rendering::delegates::SliverGridDelegateWithMaxCrossAxisExtent;
use flui_semantics::Urgency;
use flui_testing::a11y::{A11yTree, Action, ActionData, ActionRequest, NodeId, TreeId};
use flui_testing::fixture::SharedSignal;
use flui_testing::gesture_alternatives::{
    AlternativesSubject, GestureAlternativesCheck, assert_gesture_alternatives,
};
use flui_testing::scenario::gesture::{Gesture, Pointer};
use flui_testing::scenario::{HeldPointer, Tester, WindowSpec};
use flui_view::element::ElementKind;
use flui_view::prelude::*;
use flui_widgets::__test_access::{Navigator, NavigatorHandle};
use flui_widgets::{
    Align, Alternative, Directionality, GestureAlternatives, GestureCommand, MenuSpec, PageRoute,
    ReorderCause, ReorderIntent, ReorderableGrid, SingleActivator, SizedBox, Text,
};

use crate::common::{in_window, texts_at};

/// A tile's side: the grid puts as many tiles in a row as fit at this width.
const TILE: f64 = 100.0;
/// Where a tile's default handle is pressed, down from the tile's top: inside
/// the touch minimum square centred in the band above its content.
const HANDLE_Y: f64 = 24.0;
/// Where a tile's content is pressed, down from the tile's top.
const CONTENT_Y: f64 = 74.0;

/// The point `dy` down from the top of tile `index` of a vertical grid
/// `stride` tiles wide, in the middle of its width.
fn tile_at(index: usize, stride: usize, dy: f64) -> (f64, f64) {
    #[expect(clippy::cast_precision_loss, reason = "a few dozen tiles")]
    let (column, row) = ((index % stride) as f64, (index / stride) as f64);
    (column * TILE + TILE / 2.0, row * TILE + dy)
}

/// The board: its model, the moves it recorded, and the grid's width, axis
/// and reading direction.
#[derive(Clone)]
struct Board {
    items: SharedSignal<Vec<String>>,
    width: SharedSignal<f64>,
    horizontal: SharedSignal<bool>,
    rtl: SharedSignal<bool>,
    moves: Rc<RefCell<Vec<(usize, usize, ReorderCause)>>>,
}

impl Board {
    /// `count` tiles named `0`, `1`, ….
    fn numbered(count: usize) -> Self {
        Self::new(
            &(0..count)
                .map(|index| index.to_string())
                .collect::<Vec<_>>(),
        )
    }

    fn new(names: &[impl AsRef<str>]) -> Self {
        Self {
            items: SharedSignal::new(
                names
                    .iter()
                    .map(|name| name.as_ref().to_owned())
                    .collect::<Vec<String>>(),
            ),
            width: SharedSignal::new(400.0),
            horizontal: SharedSignal::new(false),
            rtl: SharedSignal::new(false),
            moves: Rc::default(),
        }
    }

    fn items(&self) -> Vec<String> {
        self.items.value()
    }

    fn moves(&self) -> Vec<(usize, usize, ReorderCause)> {
        self.moves.borrow().clone()
    }

    fn mount(&self) -> Tester {
        let mut t = in_window(Desk(self.clone()), 400, 300);
        t.pump();
        t
    }
}

/// The navigator whose overlay shows the drag's feedback and the tiles'
/// menus, over the board's grid.
#[derive(Clone)]
struct Desk(Board);

impl View for Desk {
    fn create_element(self: std::rc::Rc<Self>) -> ElementKind {
        ElementKind::stateful(self)
    }
}

struct DeskState {
    navigator: NavigatorHandle,
    rtl: Signal<bool>,
}

impl StatefulView for Desk {
    type State = DeskState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> DeskState {
        let navigator = NavigatorHandle::new(flui_foundation::BuildPhase::default());
        let board = self.0.clone();
        navigator.seed_initial(PageRoute::<()>::new(move |_, _, _| {
            BoardGrid(board.clone()).into_view().boxed()
        }));
        DeskState {
            navigator,
            rtl: self.0.rtl.bind(ctx),
        }
    }
}

impl ViewState<Desk> for DeskState {
    fn build(&self, _view: &Desk, ctx: &dyn BuildContext) -> impl IntoView {
        let direction = if self.rtl.get(ctx) {
            TextDirection::Rtl
        } else {
            TextDirection::Ltr
        };
        Directionality::new(direction, Navigator::new(self.navigator.clone()))
    }
}

/// The grid over the board's model, rebuilt when the model moves.
#[derive(Clone)]
struct BoardGrid(Board);

impl View for BoardGrid {
    fn create_element(self: std::rc::Rc<Self>) -> ElementKind {
        ElementKind::stateful(self)
    }
}

struct BoardGridState {
    items: Signal<Vec<String>>,
    width: Signal<f64>,
    horizontal: Signal<bool>,
}

impl StatefulView for BoardGrid {
    type State = BoardGridState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> BoardGridState {
        BoardGridState {
            items: self.0.items.bind(ctx),
            width: self.0.width.bind(ctx),
            horizontal: self.0.horizontal.bind(ctx),
        }
    }
}

impl ViewState<BoardGrid> for BoardGridState {
    fn build(&self, view: &BoardGrid, ctx: &dyn BuildContext) -> impl IntoView {
        let items = Rc::new(self.items.get(ctx));
        let count = items.len();
        let (keys, tiles, labels) = (Rc::clone(&items), Rc::clone(&items), items);
        let model = self.items;
        let moved = Rc::clone(&view.0.moves);
        let grid = ReorderableGrid::builder(
            SliverGridDelegateWithMaxCrossAxisExtent::new(TILE),
            count,
            move |index| keys[index].clone(),
            move |tile| Text::new(tiles[tile.index()].clone()),
            move |ctx, change| {
                moved
                    .borrow_mut()
                    .push((change.from, change.to, change.cause));
                model
                    .update(ctx, |items| {
                        let item = items.remove(change.from);
                        items.insert(change.to, item);
                    })
                    .expect("the board's signal is alive while its grid is mounted");
            },
        )
        .item_label(move |index| labels[index].clone())
        .scroll_direction(if self.horizontal.get(ctx) {
            Axis::Horizontal
        } else {
            Axis::Vertical
        });
        let width = self.width.get(ctx);
        Align::new(Alignment::TOP_LEFT).child(SizedBox::new(width, 300.0).child(grid))
    }
}

/// Pump past every motion a move starts: the rows' 250 ms slides.
fn settle(t: &mut Tester) {
    for _ in 0..24 {
        t.pump_for(Duration::from_millis(16));
    }
}

/// The point `(x, y)` of the window.
fn point((x, y): (f64, f64)) -> LogicalPoint {
    LogicalPoint::new(x, y)
}

/// Press with the mouse at `from`, move past the slop toward `to`, then to
/// `to`, and release there.
fn mouse_drag(t: &mut Tester, from: (f64, f64), to: (f64, f64)) {
    let mouse = HeldPointer::mouse();
    mouse.press(t, point(from));
    let (dx, dy) = (to.0 - from.0, to.1 - from.1);
    let length = dx.hypot(dy).max(1.0);
    let past_slop = (from.0 + 20.0 * dx / length, from.1 + 20.0 * dy / length);
    mouse.sweep(t, &[point(past_slop), point(to)]);
    mouse.release(t);
    settle(t);
}

fn touch(t: &mut Tester, id: u64, (x, y): (f64, f64), phase: u8) {
    let pointer = flui_interaction::ids::PointerId::try_from(id).expect("nonzero contact");
    let position = Offset::new(x, y);
    let event = match phase {
        0 => make_down_event_for_id(pointer, position, PointerKind::Touch),
        1 => make_move_event_for_id(pointer, position, PointerKind::Touch),
        _ => make_up_event_for_id(pointer, position, PointerKind::Touch),
    }
    .expect("finite contact");
    t.platform().pointer(event);
}

fn press(t: &mut Tester, activator: &SingleActivator) {
    for state in [KeyState::Down(KeyPress::First), KeyState::Up] {
        t.platform().key(
            KeyEvent::new(
                state,
                activator.trigger().clone(),
                Code::Unidentified,
                EventTime::from_nanos(0),
            )
            .with_modifiers(activator.modifiers()),
        );
    }
    settle(t);
}

fn alt(named: NamedKey) -> SingleActivator {
    SingleActivator::named(named).alt()
}

/// Whether `node` or a node beneath it is labelled `tile`.
fn names_tile(tree: &A11yTree, node: NodeId, tile: &str) -> bool {
    let Some(found) = tree.nodes().find(|candidate| candidate.id() == node) else {
        return false;
    };
    found.label() == Some(tile)
        || found
            .child_ids()
            .iter()
            .any(|child| names_tile(tree, *child, tile))
}

/// The node of the tile named `tile` that carries its moves, with the id of
/// its action `label` when it offers that move.
fn tile_node(t: &mut Tester, tile: &str) -> Option<(NodeId, Vec<(String, i32)>)> {
    let tree = t.platform().accessibility_tree();
    tree.nodes().find_map(|node| {
        let actions = node.raw().custom_actions();
        let moves = actions
            .iter()
            .filter(|action| action.description.starts_with("Move"))
            .map(|action| (action.description.clone(), action.id))
            .collect::<Vec<_>>();
        (!moves.is_empty() && names_tile(&tree, node.id(), tile)).then(|| (node.id(), moves))
    })
}

/// The moves the tile named `tile` offers assistive technology, in order.
fn offered(t: &mut Tester, tile: &str) -> Vec<String> {
    tile_node(t, tile)
        .map_or_default(|(_, moves)| moves.into_iter().map(|(label, _)| label).collect())
}

/// Invoke `label` on the tile named `tile`, as assistive technology does.
fn custom_action(t: &mut Tester, tile: &str, label: &str) {
    let (target, id) = tile_node(t, tile)
        .and_then(|(node, moves)| {
            moves
                .into_iter()
                .find(|(offered, _)| offered == label)
                .map(|(_, id)| (node, id))
        })
        .unwrap_or_else(|| panic!("tile {tile:?} offers no {label:?}"));
    t.platform()
        .accessibility_action(ActionRequest {
            action: Action::CustomAction,
            target_tree: TreeId::ROOT,
            target_node: target,
            data: Some(ActionData::CustomAction(id)),
        })
        .expect("the custom action is delivered");
    settle(t);
}

fn focused(t: &mut Tester) -> Option<NodeId> {
    t.platform()
        .accessibility_tree()
        .focus()
        .map(|node| node.id())
}

/// Tab into the grid, whose one Tab stop is its remembered tile, then walk
/// its rows with the arrow keys until the tile named `tile` has focus.
fn focus_tile(t: &mut Tester, tile: &str) {
    press(t, &SingleActivator::named(NamedKey::Tab));
    let mut along = NamedKey::ArrowRight;
    for _ in 0..16 {
        for _ in 0..16 {
            if tile_node(t, tile).map(|(node, _)| node) == focused(t) {
                return;
            }
            let before = focused(t);
            press(t, &SingleActivator::named(along));
            if focused(t) == before {
                break;
            }
        }
        let before = focused(t);
        press(t, &SingleActivator::named(NamedKey::ArrowDown));
        assert_ne!(focused(t), before, "tile {tile:?} never took focus");
        along = match along {
            NamedKey::ArrowRight => NamedKey::ArrowLeft,
            _ => NamedKey::ArrowRight,
        };
    }
    panic!("tile {tile:?} never took focus");
}

fn polite(t: &mut Tester) -> Option<String> {
    t.platform()
        .accessibility_tree()
        .announcement(Urgency::Polite)
        .map(str::to_owned)
}

fn names(items: &[&str]) -> Vec<String> {
    items
        .iter()
        .map(|item| (*item).to_owned())
        .collect::<Vec<String>>()
}

// --- Tiles --------------------------------------------------------------------------------------

/// A tile's handle drags it any way: across a row, diagonally and straight
/// down, the drag beats the grid's own scroll; the drop reports one move with
/// `to` counted after the item left `from`. A touch long press on the tile's
/// content drags it too, and a mouse there does not.
#[test]
pub(crate) fn a_tile_dragged_by_its_handle_moves_onto_another_tile() {
    // Four rows of four tiles: the 300-high grid scrolls.
    let board = Board::numbered(16);
    let mut t = board.mount();
    mouse_drag(&mut t, tile_at(0, 4, HANDLE_Y), tile_at(6, 4, HANDLE_Y));
    assert_eq!(board.moves(), [(0, 6, ReorderCause::Drag)], "diagonally");
    mouse_drag(&mut t, tile_at(1, 4, HANDLE_Y), tile_at(5, 4, HANDLE_Y));
    assert_eq!(
        board.moves()[1..],
        [(1, 5, ReorderCause::Drag)],
        "straight down, against the grid's scroll"
    );
    mouse_drag(&mut t, tile_at(3, 4, HANDLE_Y), tile_at(2, 4, HANDLE_Y));
    assert_eq!(
        board.moves()[2..],
        [(3, 2, ReorderCause::Drag)],
        "along a row"
    );

    mouse_drag(&mut t, tile_at(8, 4, CONTENT_Y), tile_at(9, 4, CONTENT_Y));
    assert_eq!(board.moves().len(), 3, "the mouse drags only the handle");
    touch(&mut t, 51, tile_at(8, 4, CONTENT_Y), 0);
    t.pump_for(Duration::from_secs(1));
    touch(&mut t, 51, tile_at(9, 4, CONTENT_Y - 10.0), 1);
    touch(&mut t, 51, tile_at(9, 4, CONTENT_Y), 1);
    t.pump();
    touch(&mut t, 51, tile_at(9, 4, CONTENT_Y), 2);
    settle(&mut t);
    assert_eq!(board.moves()[3..], [(8, 9, ReorderCause::Drag)]);
    t.finish();
}

/// The moves of a tile go along its row and by a whole row: the arrows on its
/// row move it to the next tile in reading order, from a row's end to the
/// next row's start, Up and Down to the tile above or below, and a row down
/// onto a short last row lands on the last tile. A tile offers
/// only the moves that apply to it, each move starts from where the model has
/// the tile now, and each is announced with the tile's new position.
#[test]
pub(crate) fn the_grid_moves_go_along_a_row_and_by_a_row() {
    // Four tiles a row: 0 1 2 3 / 4 5 6.
    let board = Board::numbered(7);
    let mut t = board.mount();
    assert_eq!(
        offered(&mut t, "0"),
        ["Move down", "Move right", "Move to the end"]
    );
    assert_eq!(
        offered(&mut t, "5"),
        [
            "Move to the start",
            "Move up",
            "Move left",
            "Move right",
            "Move to the end"
        ]
    );
    assert_eq!(
        offered(&mut t, "3"),
        [
            "Move to the start",
            "Move down",
            "Move left",
            "Move right",
            "Move to the end"
        ],
        "a tile past the end of the short row below still moves down, and \
         Right at a row's end moves it to the next row"
    );

    focus_tile(&mut t, "1");
    press(&mut t, &alt(NamedKey::ArrowRight));
    assert_eq!(board.moves(), [(1, 2, ReorderCause::Command)]);
    assert_eq!(
        polite(&mut t).as_deref(),
        Some("Moved 1 to position 3 of 7")
    );
    press(&mut t, &alt(NamedKey::ArrowDown));
    press(&mut t, &alt(NamedKey::ArrowUp));
    press(&mut t, &alt(NamedKey::ArrowLeft));
    assert_eq!(
        board.moves()[1..],
        [
            (2, 6, ReorderCause::Command),
            (6, 2, ReorderCause::Command),
            (2, 1, ReorderCause::Command)
        ],
        "each move starts from where the tile is now"
    );
    assert_eq!(board.items(), names(&["0", "1", "2", "3", "4", "5", "6"]));

    custom_action(&mut t, "3", "Move down");
    assert_eq!(board.moves()[4..], [(3, 6, ReorderCause::Command)]);
    assert_eq!(board.items(), names(&["0", "1", "2", "4", "5", "6", "3"]));
    assert_eq!(
        polite(&mut t).as_deref(),
        Some("Moved 3 to position 7 of 7")
    );
    t.finish();
}

/// The row moves go by the rows the grid lays out now: a grid narrowed from
/// four tiles a row to two moves a tile down by two. A horizontal grid's rows
/// run down the screen, so Left and Right move a tile by a row and Up and Down
/// along it; in a right-to-left locale its rows run from the right, and Left
/// moves a tile forward.
#[test]
pub(crate) fn the_row_moves_follow_the_rows_the_grid_lays_out() {
    let board = Board::numbered(8);
    let mut t = board.mount();
    focus_tile(&mut t, "0");
    press(&mut t, &alt(NamedKey::ArrowDown));
    assert_eq!(board.moves(), [(0, 4, ReorderCause::Command)]);
    board.width.update(|width| *width = 2.0 * TILE);
    settle(&mut t);
    custom_action(&mut t, "0", "Move down");
    assert_eq!(
        board.moves()[1..],
        [(4, 6, ReorderCause::Command)],
        "two tiles a row now"
    );

    // Three tiles a column, down the 300-high grid.
    for (rtl, forward_row) in [(false, NamedKey::ArrowRight), (true, NamedKey::ArrowLeft)] {
        let board = Board::numbered(8);
        board.horizontal.update(|horizontal| *horizontal = true);
        board.rtl.update(|value| *value = rtl);
        let mut t = board.mount();
        custom_action(&mut t, "0", if rtl { "Move left" } else { "Move right" });
        assert_eq!(
            board.moves(),
            [(0, 3, ReorderCause::Command)],
            "rtl {rtl}: {forward_row:?} moves a tile a row forward"
        );
        custom_action(&mut t, "0", "Move down");
        assert_eq!(
            board.moves()[1..],
            [(3, 4, ReorderCause::Command)],
            "rtl {rtl}: Down moves a tile along its row"
        );
        assert!(
            !offered(&mut t, "1").contains(&"Move up".to_owned()),
            "rtl {rtl}: the first tile of a row has no Move up"
        );
        t.finish();
    }
    t.finish();
}

// --- Input-path matrix --------------------------------------------------------------------------

/// The moves as `assert_gesture_alternatives` reads them: every move a tile
/// of a two-row grid has, in a menu.
fn tile_alternatives() -> GestureAlternatives {
    let menu = MenuSpec::new(
        GestureCommand::new("Move to the start", ReorderIntent::Start),
        |_ctx, _request| {},
    )
    .item(GestureCommand::new("Move up", ReorderIntent::Up))
    .item(GestureCommand::new("Move down", ReorderIntent::Down))
    .item(GestureCommand::new("Move left", ReorderIntent::Left))
    .item(GestureCommand::new("Move right", ReorderIntent::Right))
    .item(GestureCommand::new("Move to the end", ReorderIntent::End));
    GestureAlternatives::try_new(Alternative::ContextMenu(menu)).expect("distinct moves")
}

/// The gesture of "Move to the start": the second tile's handle dragged onto
/// the first tile.
fn drag_the_second_tile_to_the_start() -> ActionSequence {
    let (x, y) = tile_at(1, 4, HANDLE_Y);
    let (first, _) = tile_at(0, 4, HANDLE_Y);
    let mouse = Pointer::mouse(point((x, y)))
        .down()
        .through(&[point((x - 20.0, y)), point((first, y))]);
    Gesture::new().pointer(mouse.up()).build()
}

/// Matrix row: `ReorderableGrid`. Each move of a tile is reached by the
/// handle drag, assistive technology's action, its Alt key, and the tile's
/// menu opened by every path a menu has, each leaving the same model and
/// announcement.
#[test]
pub(crate) fn reorderable_grid() {
    assert_gesture_alternatives(&GestureAlternativesCheck::new(
        "ReorderableGrid",
        WindowSpec::new(400, 300),
        drag_the_second_tile_to_the_start(),
        || {
            // 0 1 2 3 / 4 5: every move is offered by some tile.
            let board = Board::new(&["a", "b", "c", "d", "e", "f"]);
            let items = board.items.clone();
            AlternativesSubject::new(Desk(board), &tile_alternatives(), move || items.value())
        },
    ));
}

/// A dragged tile's gap moves in reading order: the tiles between make room,
/// the tile at a row's start sliding up to the end of the row above over
/// 250 ms, and a drop puts the tile where its gap was.
#[test]
pub(crate) fn a_dragged_tile_makes_room_across_the_rows() {
    let board = Board::numbered(8);
    let mut t = board.mount();
    let four = |t: &mut Tester| texts_at(t, "4")[0];
    let from = four(&mut t);
    let (start, target) = (tile_at(0, 4, HANDLE_Y), tile_at(5, 4, CONTENT_Y));
    let mouse = HeldPointer::mouse();
    mouse.press(&mut t, point(start));
    mouse.move_to(&mut t, point((start.0 + 14.0, start.1 + 14.0)));
    mouse.move_to(&mut t, point(target));
    t.pump();
    t.pump_for(Duration::from_millis(16));
    t.pump_for(Duration::from_millis(125));
    let mid = four(&mut t);
    settle(&mut t);
    let to = four(&mut t);
    assert_eq!(
        to,
        from + Offset::new(3.0 * TILE, -TILE),
        "to the end of the row above"
    );
    assert!(
        mid.dx > from.dx && mid.dx < to.dx && mid.dy < from.dy && mid.dy > to.dy,
        "on its way: {mid:?} from {from:?} to {to:?}"
    );
    mouse.release(&mut t);
    settle(&mut t);
    assert_eq!(board.moves(), [(0, 5, ReorderCause::Drag)]);
    t.finish();
}
