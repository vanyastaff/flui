//! Rows of a reorderable list dragged by three fingers, held to where each row is.
//!
//! The fingers, one of them a mouse, take rows by their handles, carry them over the list, past
//! its last row and out of it, and let go, while the application puts rows in, takes rows out and
//! moves them itself. After each step the model says in which order the rows are shown, the gap
//! that the first drag leaves among them, and which moves the application was asked for. A drop
//! does what was shown: the row goes where its finger is.
//!
//! Not here: a list that scrolls, a grid, a long press that starts a drag, what the
//! preview is told, two fingers on one row.

use std::cell::RefCell;
use std::rc::Rc;

use flui_foundation::testing::goals::{Goal, Goals, cases};
use flui_protocol::geometry::LogicalPoint;
use flui_protocol::input::PointerDevice;
use flui_testing::scenario::{HeldPointer, TestWindow, Tester, WindowSpec, find};
use flui_testing::widgets::SharedSignal;
use flui_view::prelude::*;
use flui_widgets::prelude::*;
use flui_widgets::{
    InsertPosition, Overlay, OverlayEntry, OverlayHandle, ReorderCause, ReorderableList,
};
use proptest::collection::vec;
use proptest::prelude::*;

const FINGERS: usize = 3;
/// The finger that is a mouse.
const MOUSE: usize = 2;
/// The height of a row, and of a tall one.
const ROW: f64 = 50.0;
const TALL: f64 = 100.0;
const TOP: f64 = 40.0;
const WIDTH: f64 = 300.0;
/// More than the rows there can be, so nothing scrolls.
const HEIGHT: f64 = 640.0;
const MOST: usize = 6;
/// Where the handle of a row is pressed.
const HANDLE: f64 = 24.0;

/// A move the application was asked for.
type Move = (usize, usize, ReorderCause);

#[derive(Clone, StatefulView)]
struct Page {
    rows: SharedSignal<Vec<u32>>,
    /// Whether the application moves what it is asked to.
    obeys: bool,
    /// Whether every other row is tall.
    uneven: bool,
    asked: Rc<RefCell<Vec<Move>>>,
    made: Rc<RefCell<Vec<u32>>>,
}

struct PageState {
    overlay: OverlayHandle,
    _content: OverlayEntry,
}

impl StatefulView for Page {
    type State = PageState;
    fn create_state(&self, _: &dyn LifecycleContext) -> PageState {
        let overlay = OverlayHandle::new();
        let list = Rows(self.clone());
        let content = OverlayEntry::new(move |_| {
            let list = Positioned::new(list.clone()).left(0.0).top(TOP);
            let list = list.width(WIDTH).height(HEIGHT).into_view().boxed();
            Stack::new(vec![list]).into_view().boxed()
        });
        overlay.insert(&content, &InsertPosition::Top);
        PageState {
            overlay,
            _content: content,
        }
    }
}

impl ViewState<Page> for PageState {
    fn build(&self, _: &Page, _: &dyn BuildContext) -> impl IntoView {
        Overlay::new(self.overlay.clone())
    }
}

#[derive(Clone, StatefulView)]
struct Rows(Page);

struct RowsState {
    rows: Signal<Vec<u32>>,
}

impl StatefulView for Rows {
    type State = RowsState;
    fn create_state(&self, ctx: &dyn LifecycleContext) -> RowsState {
        RowsState {
            rows: self.0.rows.bind(ctx),
        }
    }
}

impl ViewState<Rows> for RowsState {
    fn build(&self, view: &Rows, ctx: &dyn BuildContext) -> impl IntoView {
        let rows = Rc::new(self.rows.get(ctx));
        let (keys, model) = (Rc::clone(&rows), self.rows);
        let (obeys, asked) = (view.0.obeys, Rc::clone(&view.0.asked));
        let uneven = view.0.uneven;
        let made = Rc::clone(&view.0.made);
        ReorderableList::builder(
            rows.len(),
            move |index| keys[index],
            move |item| {
                let name = format!("row {}", rows[item.index()]);
                let row = Content {
                    name,
                    row: rows[item.index()],
                    made: Rc::clone(&made),
                };
                SizedBox::new(200.0, height(rows[item.index()], uneven)).child(row)
            },
            move |ctx, change| {
                asked
                    .borrow_mut()
                    .push((change.from, change.to, change.cause));
                if obeys {
                    let moved = model.update(ctx, |rows| moved(rows, change.from, change.to));
                    moved.expect("the rows are there while their list is");
                }
            },
        )
        .item_extent_estimate(ROW)
    }
}

/// What a row shows; its state is made once, wherever the row goes.
#[derive(Clone, StatefulView)]
struct Content {
    name: String,
    row: u32,
    made: Rc<RefCell<Vec<u32>>>,
}

struct ContentState;

impl StatefulView for Content {
    type State = ContentState;
    fn create_state(&self, _: &dyn LifecycleContext) -> ContentState {
        self.made.borrow_mut().push(self.row);
        ContentState
    }
}

impl ViewState<Content> for ContentState {
    fn build(&self, view: &Content, _: &dyn BuildContext) -> impl IntoView {
        Text::new(view.name.clone())
    }
}

fn height(row: u32, uneven: bool) -> f64 {
    if uneven && row % 2 == 1 { TALL } else { ROW }
}

fn moved(rows: &mut Vec<u32>, from: usize, to: usize) {
    let row = rows.remove(from);
    rows.insert(to, row);
}

#[derive(Clone, Debug)]
enum Step {
    /// The finger takes the row shown at this place by its handle, and goes to a point.
    Take(usize, usize, (f64, f64)),
    Go(usize, (f64, f64)),
    Drop(usize),
    Cancel(usize),
    Escape,
    /// A row comes in at this place, if there is room.
    Insert(usize),
    Remove(usize),
    /// The application moves a row itself.
    Move(usize, usize),
    /// The command that moves the row shown at this place: to the start, up, down, to the end.
    Command(usize, usize),
}

fn step() -> impl Strategy<Value = Step> {
    let finger = || 0..FINGERS;
    let place = || 0..MOST;
    // Mostly over the rows.
    let point = || {
        prop_oneof![
            8 => (30_u16..280, 41_u16..440),
            1 => (30_u16..280, 441_u16..679),
            1 => (310_u16..399, 1_u16..399),
        ]
        .prop_map(|(x, y)| (f64::from(x), f64::from(y)))
    };
    prop_oneof![
        5 => (finger(), place(), point()).prop_map(|(it, at, to)| Step::Take(it, at, to)),
        6 => (finger(), point()).prop_map(|(it, to)| Step::Go(it, to)),
        4 => finger().prop_map(Step::Drop),
        1 => finger().prop_map(Step::Cancel),
        1 => Just(Step::Escape),
        1 => place().prop_map(Step::Insert),
        1 => place().prop_map(Step::Remove),
        1 => (place(), place()).prop_map(|(from, to)| Step::Move(from, to)),
        2 => (place(), 0_usize..4).prop_map(|(at, what)| Step::Command(at, what)),
    ]
}

/// A drag under way.
#[derive(Clone, Debug)]
struct Drag {
    finger: usize,
    row: u32,
    /// The row that last made room for it.
    shifted: Option<u32>,
    /// Where a drop puts the row; none where the drag is off the rows.
    over: Option<usize>,
}

struct Reached {
    dropped: Goal,
    outside: Goal,
    past_last: Goal,
    second: Goal,
    leads_next: Goal,
    taken_out: Goal,
    declined: Goal,
    came_back: Goal,
    stayed: Goal,
    command: Goal,
}

struct Run<'a> {
    tester: Tester,
    signal: SharedSignal<Vec<u32>>,
    asked: Rc<RefCell<Vec<Move>>>,
    made: Rc<RefCell<Vec<u32>>>,
    read: usize,
    obeys: bool,
    uneven: bool,
    rows: Vec<u32>,
    next: u32,
    fingers: [Option<(f64, f64)>; FINGERS],
    /// In the order they started; the rows make room for the first.
    drags: Vec<Drag>,
    reached: &'a Reached,
}

fn finger(at: usize) -> HeldPointer {
    let device = if at == MOUSE {
        PointerDevice::Mouse
    } else {
        PointerDevice::Touch
    };
    HeldPointer::named(format!("finger-{at}"), device)
}

fn at((x, y): (f64, f64)) -> LogicalPoint {
    LogicalPoint::new(x, y)
}

impl<'a> Run<'a> {
    fn open(count: u32, obeys: bool, uneven: bool, reached: &'a Reached) -> Self {
        let rows: Vec<u32> = (0..count).collect();
        let signal = SharedSignal::new(rows.clone());
        let asked = Rc::<RefCell<Vec<Move>>>::default();
        let made = Rc::<RefCell<Vec<u32>>>::default();
        let page = Page {
            rows: signal.clone(),
            obeys,
            uneven,
            asked: Rc::clone(&asked),
            made: Rc::clone(&made),
        };
        let mut tester = Tester::mount_in(page, TestWindow::new(WindowSpec::new(400, 700)));
        tester.settle();
        Self {
            tester,
            signal,
            asked,
            made,
            read: 0,
            obeys,
            uneven,
            rows,
            next: count,
            fingers: [None; FINGERS],
            drags: Vec::new(),
            reached,
        }
    }

    fn index(&self, row: u32) -> usize {
        let found = self.rows.iter().position(|&it| it == row);
        found.expect("the row is in the list")
    }

    /// The rows in the order they are shown.
    fn shown(&self) -> Vec<u32> {
        let mut rows = self.rows.clone();
        if let Some(lead) = self.drags.first()
            && let Some(over) = lead.over
        {
            let from = self.index(lead.row);
            moved(&mut rows, from, over.min(self.rows.len() - 1));
        }
        rows
    }

    /// The place among `rows` that a height of the window is in, and how far into the row.
    fn place_of(&self, rows: &[u32], y: f64) -> Option<(usize, f64)> {
        let mut top = TOP;
        for (place, &row) in rows.iter().enumerate() {
            let next = top + height(row, self.uneven);
            if (top..next).contains(&y) {
                return Some((place, y - top));
            }
            top = next;
        }
        None
    }

    /// The drag is over a point.
    fn over(&mut self, drag: usize, (x, y): (f64, f64)) {
        let shown = self.shown();
        let inside = (0.0..WIDTH).contains(&x) && (TOP..TOP + HEIGHT).contains(&y);
        let lead = drag == 0;
        let Drag {
            row, over, shifted, ..
        } = self.drags[drag];
        let (over, shifted) = match self.place_of(&shown, y).filter(|_| inside) {
            // The first goes where the finger is; another, to the row the finger is over.
            Some((place, _)) if lead && shown[place] == row => (Some(place), None),
            Some((place, into)) if lead => {
                let under = shown[place];
                // Over the row that made room for it, only where its gap would come under
                // the finger.
                let gap = height(row, self.uneven);
                let left = height(under, self.uneven) - into;
                let there = if over.is_some_and(|over| place < over) {
                    into < gap
                } else {
                    left <= gap
                };
                let known = shifted == Some(under);
                self.reached.came_back.reach_if(known && there);
                self.reached.stayed.reach_if(known && !there);
                if known && !there {
                    (over, shifted)
                } else {
                    (Some(place), Some(under))
                }
            }
            Some((place, _)) => (Some(self.index(shown[place])), None),
            // Past the last row the first keeps its place.
            None if lead && inside => {
                self.reached.past_last.reach_if(over.is_some());
                (over, shifted)
            }
            None => (None, None),
        };
        self.drags[drag].over = over;
        self.drags[drag].shifted = shifted;
    }

    /// The drag is over.
    fn end(&mut self, drag: usize) {
        let ended = self.drags.remove(drag);
        self.fingers[ended.finger] = None;
        self.reached
            .leads_next
            .reach_if(drag == 0 && self.drags.first().is_some_and(|it| it.over.is_some()));
    }

    fn of(&self, finger: usize) -> Option<usize> {
        self.drags.iter().position(|drag| drag.finger == finger)
    }

    fn give(&mut self) {
        self.signal.set(self.rows.clone());
    }

    /// What the step does; the moves the application is asked for.
    fn follow(&mut self, step: &Step) -> Vec<Move> {
        match *step {
            Step::Take(it, place, to) => {
                let shown = self.shown();
                let Some(&row) = shown.get(place) else {
                    return Vec::new();
                };
                if self.fingers[it].is_some() || self.drags.iter().any(|drag| drag.row == row) {
                    return Vec::new();
                }
                let above = shown[..place].iter().map(|&row| height(row, self.uneven));
                let middle = (
                    HANDLE,
                    TOP + above.sum::<f64>() + height(row, self.uneven) / 2.0,
                );
                let past_slop = (middle.0, middle.1 + 20.0);
                finger(it).press(&mut self.tester, at(middle));
                finger(it).move_to(&mut self.tester, at(past_slop));
                self.fingers[it] = Some(to);
                let drag = self.drags.len();
                self.drags.push(Drag {
                    finger: it,
                    row,
                    over: None,
                    shifted: None,
                });
                self.over(drag, past_slop);
                finger(it).move_to(&mut self.tester, at(to));
                self.over(drag, to);
                Vec::new()
            }
            Step::Go(it, to) => {
                if self.fingers[it].is_none() {
                    return Vec::new();
                }
                self.fingers[it] = Some(to);
                finger(it).move_to(&mut self.tester, at(to));
                if let Some(drag) = self.of(it) {
                    self.over(drag, to);
                }
                Vec::new()
            }
            Step::Drop(it) => {
                let Some(to) = self.fingers[it] else {
                    return Vec::new();
                };
                finger(it).release(&mut self.tester);
                let Some(drag) = self.of(it) else {
                    self.fingers[it] = None;
                    return Vec::new();
                };
                self.over(drag, to);
                self.reached
                    .outside
                    .reach_if(self.drags[drag].over.is_none());
                self.reached
                    .second
                    .reach_if(drag > 0 && self.drags[drag].over.is_some());
                let Drag { row, over, .. } = self.drags[drag];
                let from = self.index(row);
                let to = over.map(|over| over.min(self.rows.len() - 1));
                let asked = to
                    .filter(|&to| to != from)
                    .map(|to| (from, to, ReorderCause::Drag));
                if let Some((from, to, _)) = asked {
                    self.reached.dropped.reach();
                    self.reached.declined.reach_if(!self.obeys);
                    if self.obeys {
                        moved(&mut self.rows, from, to);
                    }
                }
                self.end(drag);
                Vec::from_iter(asked)
            }
            Step::Cancel(it) => {
                if self.fingers[it].take().is_none() {
                    return Vec::new();
                }
                finger(it).cancel(&mut self.tester);
                if let Some(drag) = self.of(it) {
                    self.end(drag);
                }
                Vec::new()
            }
            Step::Escape => {
                self.tester.press_keys(&["Escape"]);
                self.drags.clear();
                Vec::new()
            }
            Step::Insert(place) => {
                if self.rows.len() < MOST {
                    self.rows.insert(place.min(self.rows.len()), self.next);
                    self.next += 1;
                    self.give();
                }
                Vec::new()
            }
            Step::Remove(place) => {
                // One stays, so there is a list.
                if self.rows.len() > 1 && place < self.rows.len() {
                    let row = self.rows.remove(place);
                    let dragged = self.drags.iter().position(|drag| drag.row == row);
                    self.reached.taken_out.reach_if(dragged.is_some());
                    // The finger stays down and holds nothing.
                    dragged.map(|drag| self.drags.remove(drag));
                    self.give();
                }
                Vec::new()
            }
            Step::Move(from, to) => {
                if from.max(to) < self.rows.len() {
                    moved(&mut self.rows, from, to);
                    self.give();
                }
                Vec::new()
            }
            Step::Command(place, what) => {
                let shown = self.shown();
                let Some(&row) = shown.get(place) else {
                    return Vec::new();
                };
                // Nothing shows the gap, so nothing asks it.
                if self.drags.first().is_some_and(|lead| lead.row == row) {
                    return Vec::new();
                }
                let (from, last) = (self.index(row), self.rows.len() - 1);
                let (label, to) = [
                    ("Move to the start", Some(0)),
                    ("Move up", from.checked_sub(1)),
                    ("Move down", Some(from + 1).filter(|&to| to <= last)),
                    ("Move to the end", Some(last)),
                ][what];
                let to = to.filter(|&to| to != from);
                let done = self
                    .tester
                    .try_command(&find::text(format!("row {row}")), label);
                assert_eq!(
                    done.is_ok(),
                    to.is_some(),
                    "whether a row is offered {label}"
                );
                let Some(to) = to else {
                    return Vec::new();
                };
                self.reached.command.reach_if(!self.drags.is_empty());
                if self.obeys {
                    moved(&mut self.rows, from, to);
                }
                vec![(from, to, ReorderCause::Command)]
            }
        }
    }

    fn take(&mut self, step: &Step) {
        let expected = self.follow(step);
        self.tester.settle();
        let asked = self.asked.borrow()[self.read..].to_vec();
        self.read += asked.len();
        assert_eq!(asked, expected, "the moves asked for at {step:?}");
        let made: Vec<u32> = (0..self.next).collect();
        assert_eq!(
            *self.made.borrow(),
            made,
            "a row's state is made once, at {step:?}"
        );
        // The first dragged row is a gap, which nothing shows.
        let gap = self.drags.first().map(|lead| lead.row);
        let expected: Vec<_> = (self.shown().into_iter())
            .map(|row| (Some(row) != gap).then_some(row))
            .collect();
        let order = self.shown();
        let mut shown = vec![None; expected.len()];
        for &row in &self.rows {
            let found = find::text(format!("row {row}")).all();
            for found in self.tester.find_all(&found) {
                let rect = found.node.surface_rect.expect("it is laid out");
                let middle = f64::from(rect.y) + f64::from(rect.height) / 2.0;
                let (place, _) = self.place_of(&order, middle).expect("it is in the list");
                assert_eq!(
                    shown[place].replace(row),
                    None,
                    "one row to a place at {step:?}"
                );
            }
        }
        assert_eq!(shown, expected, "the rows as shown at {step:?}");
    }
}

#[test]
fn rows_go_where_the_model_of_them_says() {
    let goals = Goals::new();
    let reached = Reached {
        dropped: goals.must("a drop moved a row"),
        outside: goals.must("a drop outside the list moved nothing"),
        past_last: goals.must("a drag past the last row kept its place"),
        second: goals.must("a second drag dropped beside the first"),
        leads_next: goals.must("the rows made room for a second drag once the first ended"),
        taken_out: goals.must("a row was taken out while it was dragged"),
        declined: goals.must("the application moved nothing"),
        came_back: goals.must("a drag went back to the row that made room for it"),
        stayed: goals.must("a drag stayed beside the tall row that made room for it"),
        command: goals.must("a command moved a row beside a drag"),
    };
    proptest!(ProptestConfig::with_cases(cases(256)), |(
        count in 2_u32..6,
        obeys in prop::bool::weighted(0.8),
        uneven in any::<bool>(),
        steps in vec(step(), 1..20),
    )| {
        let mut run = Run::open(count, obeys, uneven, &reached);
        for step in &steps {
            run.take(step);
        }
        for it in 0..FINGERS {
            run.take(&Step::Cancel(it));
        }
        assert!(run.drags.is_empty(), "nothing is under way");
        run.tester.finish();
    });
}
