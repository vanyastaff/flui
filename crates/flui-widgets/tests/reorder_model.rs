//! Rows of a reorderable list, and tiles of a grid, dragged by three fingers, held to where each
//! row is.
//!
//! The fingers, one of them a mouse, take rows by their handles, carry them over the list, past
//! its last row and out of it, and let go, some of it while the rows are still on their way, while
//! commands move rows too and the application puts rows in, takes rows out and moves them itself.
//! Where all has come to rest the model says in which order the rows are shown, with the gap that
//! the first drag leaves among them, and at each step which moves the application is asked for.
//!
//! The rule it holds them to: the gap opens at the place where its middle is nearest the finger,
//! which is one place for each point, whatever the drag passed before.
//!
//! Not here: a list that scrolls, a long press that starts a drag, what the preview is told, two
//! fingers on one row.

use std::cell::RefCell;
use std::rc::Rc;

use flui_foundation::geometry::Axis;
use flui_foundation::testing::goals::{Goal, Goals, cases};
use flui_foundation::{TextDirection, geometry::Offset};
use flui_protocol::geometry::LogicalPoint;
use flui_protocol::input::PointerDevice;
use flui_rendering::delegates::SliverGridDelegateWithFixedCrossAxisCount;
use flui_testing::fixture::SharedSignal;
use flui_testing::scenario::{HeldPointer, TestWindow, Tester, WindowSpec, find};
use flui_view::prelude::*;
use flui_widgets::prelude::*;
use flui_widgets::{
    Directionality, InsertPosition, Overlay, OverlayEntry, OverlayHandle, Reorder, ReorderCause,
    ReorderableGrid, ReorderableItem, ReorderableList,
};
use proptest::collection::vec;
use proptest::prelude::*;
use proptest::sample::select;

const FINGERS: usize = 3;
/// The finger that is a mouse.
const MOUSE: usize = 2;
/// The extent of a row along the list, and of a tall one.
const ROW: f64 = 50.0;
const TALL: f64 = 100.0;
/// The side of a tile, and how many stand beside each other.
const TILE: f64 = 100.0;
const COLUMNS: usize = 3;
/// Where the list starts along its axis, how long it is, and how wide across it. It is longer than
/// the rows there can be, so nothing scrolls.
const START: f64 = 40.0;
const LONG: f64 = 640.0;
const WIDE: f64 = 300.0;
const MOST: usize = 6;
/// How far into a row, across the list, its handle is pressed.
const HANDLE: f64 = 24.0;

/// A move the application is asked for.
type Move = (usize, usize, ReorderCause);

#[derive(Clone, Copy, Debug, PartialEq)]
enum Shape {
    Down,
    /// From left to right.
    Along,
    /// From right to left.
    Against,
    Grid,
}

impl Shape {
    /// The point `main` along the list and `cross` across it, from its corner.
    fn point(self, main: f64, cross: f64) -> Offset {
        match self {
            Self::Down | Self::Grid => Offset::new(cross, START + main),
            Self::Along => Offset::new(START + main, cross),
            Self::Against => Offset::new(START + LONG - main, cross),
        }
    }

    fn at(self, (main, cross): (f64, f64)) -> LogicalPoint {
        let at = self.point(main, cross);
        LogicalPoint::new(at.dx, at.dy)
    }

    /// The way back from `point`.
    fn axes(self, at: Offset) -> (f64, f64) {
        match self {
            Self::Down | Self::Grid => (at.dy - START, at.dx),
            Self::Along => (at.dx - START, at.dy),
            Self::Against => (START + LONG - at.dx, at.dy),
        }
    }

    /// The commands that move a row one place back and one on.
    fn steps(self) -> [&'static str; 2] {
        match self {
            Self::Down => ["Move up", "Move down"],
            Self::Along | Self::Grid => ["Move left", "Move right"],
            Self::Against => ["Move right", "Move left"],
        }
    }
}

#[derive(Clone, StatefulView)]
struct Page {
    rows: SharedSignal<Vec<u32>>,
    shape: Shape,
    /// Whether the application moves what it is asked to.
    obeys: bool,
    /// Whether every other row of a list is tall.
    uneven: bool,
    asked: Rc<RefCell<Vec<Move>>>,
    /// The rows whose state was made.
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
        let (list, shape) = (Rows(self.clone()), self.shape);
        let content = OverlayEntry::new(move |_| {
            let list = Positioned::new(list.clone());
            let list = match shape {
                Shape::Down | Shape::Grid => list.left(0.0).top(START).width(WIDE).height(LONG),
                Shape::Along | Shape::Against => list.left(START).top(0.0).width(LONG).height(WIDE),
            };
            Stack::new(vec![list.into_view().boxed()])
                .into_view()
                .boxed()
        });
        overlay.insert(&content, &InsertPosition::Top);
        PageState {
            overlay,
            _content: content,
        }
    }
}

impl ViewState<Page> for PageState {
    fn build(&self, view: &Page, _: &dyn BuildContext) -> impl IntoView {
        let direction = if view.shape == Shape::Against {
            TextDirection::Rtl
        } else {
            TextDirection::Ltr
        };
        Directionality::new(direction, Overlay::new(self.overlay.clone()))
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
        let page = &view.0;
        let rows = Rc::new(self.rows.get(ctx));
        let count = rows.len();
        let (keys, model) = (Rc::clone(&rows), self.rows);
        let (uneven, shape, made) = (page.uneven, page.shape, Rc::clone(&page.made));
        let key = move |index: usize| keys[index];
        let content = move |row: u32| Content {
            row,
            made: Rc::clone(&made),
        };
        let (obeys, asked) = (page.obeys, Rc::clone(&page.asked));
        let on_reorder = move |ctx: &mut EventContext<'_>, change: Reorder| {
            let asked_for = (change.from, change.to, change.cause);
            asked.borrow_mut().push(asked_for);
            if obeys {
                let moved = model.update(ctx, |rows| moved(rows, change.from, change.to));
                moved.expect("the rows are there while their list is");
            }
        };
        if shape == Shape::Grid {
            let tiles = SliverGridDelegateWithFixedCrossAxisCount::new(COLUMNS);
            let tile = move |item: &ReorderableItem<'_>| content(rows[item.index()]);
            return ReorderableGrid::builder(tiles, count, key, tile, on_reorder).boxed();
        }
        let row = move |item: &ReorderableItem<'_>| {
            let row = rows[item.index()];
            let long = extent(row, uneven);
            let room = if shape == Shape::Down {
                SizedBox::new(200.0, long)
            } else {
                SizedBox::new(long, 200.0)
            };
            room.child(content(row))
        };
        ReorderableList::builder(count, key, row, on_reorder)
            .item_extent_estimate(ROW)
            .scroll_direction(if shape == Shape::Down {
                Axis::Vertical
            } else {
                Axis::Horizontal
            })
            .boxed()
    }
}

/// What a row shows; its state is made once, wherever the row goes.
#[derive(Clone, StatefulView)]
struct Content {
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
        Text::new(view.row.to_string())
    }
}

/// The extent of a row along its list.
fn extent(row: u32, uneven: bool) -> f64 {
    if uneven && row % 2 == 1 { TALL } else { ROW }
}

fn moved(rows: &mut Vec<u32>, from: usize, to: usize) {
    let row = rows.remove(from);
    rows.insert(to, row);
}

#[derive(Clone, Debug)]
enum Step {
    /// The finger takes the row shown at this place by its handle, and goes to a point, along the
    /// list and across it.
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
    /// The command that moves the row shown at this place: to the start, back, on, to the end.
    Command(usize, usize),
}

fn step() -> impl Strategy<Value = Step> {
    let finger = || 0..FINGERS;
    let place = || 0..MOST;
    // Mostly over the rows, then past them, then beside the list; never where two rows meet.
    let point = || {
        prop_oneof![
            8 => (1_u16..400, 1_u16..299),
            1 => (400_u16..639, 1_u16..299),
            1 => (1_u16..639, 301_u16..399),
        ]
        .prop_map(|(main, cross)| (f64::from(main) + 0.5, f64::from(cross) + 0.5))
    };
    prop_oneof![
        7 => (finger(), place(), point()).prop_map(|(it, at, to)| Step::Take(it, at, to)),
        5 => (finger(), point()).prop_map(|(it, to)| Step::Go(it, to)),
        4 => finger().prop_map(Step::Drop),
        1 => finger().prop_map(Step::Cancel),
        1 => Just(Step::Escape),
        1 => place().prop_map(Step::Insert),
        1 => place().prop_map(Step::Remove),
        1 => (place(), place()).prop_map(|(from, to)| Step::Move(from, to)),
        4 => (place(), 0_usize..4).prop_map(|(at, what)| Step::Command(at, what)),
    ]
}

/// A drag under way.
#[derive(Clone, Debug)]
struct Drag {
    finger: usize,
    row: u32,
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
    beside: Goal,
    under_way: Goal,
    command: Goal,
}

/// A row's rest: where it starts along the list and across it, and how large it is.
#[derive(Clone, Copy)]
struct Rest {
    main: f64,
    cross: f64,
    long: f64,
    wide: f64,
}

struct Run<'a> {
    tester: Tester,
    page: Page,
    /// How many of the moves asked for were read.
    read: usize,
    rows: Vec<u32>,
    next: u32,
    fingers: [Option<(f64, f64)>; FINGERS],
    /// In the order they started; the rows make room for the first.
    drags: Vec<Drag>,
    /// Whether the rows may still be on their way.
    sliding: bool,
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

impl<'a> Run<'a> {
    fn open(count: u32, shape: Shape, (obeys, uneven): (bool, bool), reached: &'a Reached) -> Self {
        let rows: Vec<u32> = (0..count).collect();
        let page = Page {
            rows: SharedSignal::new(rows.clone()),
            shape,
            obeys,
            uneven,
            asked: Rc::default(),
            made: Rc::default(),
        };
        let window = TestWindow::new(WindowSpec::new(700, 700));
        let mut tester = Tester::mount_in(page.clone(), window);
        tester.settle();
        Self {
            tester,
            page,
            read: 0,
            rows,
            next: count,
            fingers: [None; FINGERS],
            drags: Vec::new(),
            sliding: false,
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

    /// Where each row of `rows` rests.
    fn rests(&self, rows: &[u32]) -> Vec<Rest> {
        let mut main = 0.0;
        let mut rests = Vec::new();
        for (place, &row) in rows.iter().enumerate() {
            if self.page.shape == Shape::Grid {
                let across = [0.0, TILE, 2.0 * TILE][place % COLUMNS];
                rests.push(Rest {
                    main,
                    cross: across,
                    long: TILE,
                    wide: TILE,
                });
                if place % COLUMNS == COLUMNS - 1 {
                    main += TILE;
                }
            } else {
                let long = extent(row, self.page.uneven);
                rests.push(Rest {
                    main,
                    cross: 0.0,
                    long,
                    wide: WIDE,
                });
                main += long;
            }
        }
        rests
    }

    /// The place among `rows` of the one that rests under a point.
    fn place_of(&self, rows: &[u32], (main, cross): (f64, f64)) -> Option<usize> {
        self.rests(rows).iter().position(|rest| {
            (rest.main..rest.main + rest.long).contains(&main)
                && (rest.cross..rest.cross + rest.wide).contains(&cross)
        })
    }

    /// The place where the gap of `row`, open there, has its middle nearest a point.
    fn nearest(&self, shown: &[u32], row: u32, (main, cross): (f64, f64)) -> usize {
        let own = shown.iter().position(|&it| it == row);
        let own = own.expect("the row is shown");
        let far = |&place: &usize| {
            let mut then = shown.to_vec();
            moved(&mut then, own, place);
            let gap = self.rests(&then)[place];
            let along = main - gap.main - gap.long / 2.0;
            // Beside its rows a list is one place all the way across.
            let across = match self.page.shape {
                Shape::Grid => cross - gap.cross - gap.wide / 2.0,
                Shape::Down | Shape::Along | Shape::Against => 0.0,
            };
            along * along + across * across
        };
        let nearest = (0..shown.len()).min_by(|one, other| far(one).total_cmp(&far(other)));
        nearest.expect("the list has rows")
    }

    /// The drag is over a point.
    fn over(&mut self, drag: usize, point: (f64, f64)) {
        let shown = self.shown();
        let inside = (0.0..LONG).contains(&point.0) && (0.0..WIDE).contains(&point.1);
        let under = self.place_of(&shown, point);
        self.drags[drag].over = if drag == 0 {
            let place = self.nearest(&shown, self.drags[drag].row, point);
            self.reached.past_last.reach_if(inside && under.is_none());
            let beside = under.is_some_and(|under| under != place);
            self.reached.beside.reach_if(beside);
            inside.then_some(place)
        } else {
            // Another drag is over the row there.
            under.map(|place| self.index(shown[place]))
        };
        let moved = self.shown() != shown;
        self.reached.under_way.reach_if(self.sliding && moved);
    }

    /// The drag is over.
    fn end(&mut self, drag: usize) {
        let ended = self.drags.remove(drag);
        self.fingers[ended.finger] = None;
        self.reached
            .leads_next
            .reach_if(drag == 0 && self.shown() != self.rows);
    }

    fn of(&self, finger: usize) -> Option<usize> {
        self.drags.iter().position(|drag| drag.finger == finger)
    }

    fn give(&mut self) {
        self.page.rows.set(self.rows.clone());
    }

    /// The application is asked to move a row.
    fn ask(&mut self, from: usize, to: usize, cause: ReorderCause) -> Vec<Move> {
        if self.page.obeys {
            moved(&mut self.rows, from, to);
        }
        self.reached.declined.reach_if(!self.page.obeys);
        vec![(from, to, cause)]
    }

    fn take_row(&mut self, it: usize, place: usize, to: (f64, f64)) {
        let shown = self.shown();
        let Some(&row) = shown.get(place) else {
            return;
        };
        if self.fingers[it].is_some() || self.drags.iter().any(|drag| drag.row == row) {
            return;
        }
        let rest = self.rests(&shown)[place];
        let (handle, past_slop) = if self.page.shape == Shape::Grid {
            let across = rest.cross + rest.wide / 2.0;
            let handle = rest.main + HANDLE;
            ((handle, across), (handle + 20.0, across))
        } else {
            let middle = rest.main + rest.long / 2.0;
            ((middle, HANDLE), (middle + 20.0, HANDLE))
        };
        finger(it).press(&mut self.tester, self.page.shape.at(handle));
        finger(it).move_to(&mut self.tester, self.page.shape.at(past_slop));
        let drag = self.drags.len();
        self.drags.push(Drag {
            finger: it,
            row,
            over: None,
        });
        self.over(drag, past_slop);
        self.fingers[it] = Some(past_slop);
        self.go(it, to);
    }

    fn go(&mut self, it: usize, to: (f64, f64)) {
        if self.fingers[it].is_none() {
            return;
        }
        self.fingers[it] = Some(to);
        finger(it).move_to(&mut self.tester, self.page.shape.at(to));
        if let Some(drag) = self.of(it) {
            self.over(drag, to);
        }
    }

    fn command(&mut self, place: usize, what: usize) -> Vec<Move> {
        let shown = self.shown();
        let Some(&row) = shown.get(place) else {
            return Vec::new();
        };
        // Nothing shows the gap, so nothing asks it.
        if self.drags.first().is_some_and(|lead| lead.row == row) {
            return Vec::new();
        }
        let (from, last) = (self.index(row), self.rows.len() - 1);
        let [back, on] = self.page.shape.steps();
        let (label, to) = [
            ("Move to the start", Some(0)),
            (back, from.checked_sub(1)),
            (on, Some(from + 1).filter(|&to| to <= last)),
            ("Move to the end", Some(last)),
        ][what];
        let to = to.filter(|&to| to != from);
        let on_row = find::text(row.to_string());
        let done = self.tester.try_command(&on_row, label);
        assert_eq!(
            done.is_ok(),
            to.is_some(),
            "whether a row is offered {label}"
        );
        let Some(to) = to else {
            return Vec::new();
        };
        let beside_drag = !self.drags.is_empty() && self.page.obeys;
        self.reached.command.reach_if(beside_drag);
        self.ask(from, to, ReorderCause::Command)
    }

    fn drop_row(&mut self, it: usize) -> Vec<Move> {
        let Some(to) = self.fingers[it] else {
            return Vec::new();
        };
        finger(it).release(&mut self.tester);
        let Some(drag) = self.of(it) else {
            self.fingers[it] = None;
            return Vec::new();
        };
        self.over(drag, to);
        let Drag { row, over, .. } = self.drags[drag];
        self.reached.outside.reach_if(over.is_none());
        let from = self.index(row);
        let to = over.map(|over| over.min(self.rows.len() - 1));
        let asked = to.filter(|&to| to != from).map_or_default(|to| {
            self.reached.dropped.reach();
            self.reached.second.reach_if(drag > 0);
            self.ask(from, to, ReorderCause::Drag)
        });
        self.end(drag);
        asked
    }

    /// The first finger from `it` on that is down, or up; `it` where there is none.
    fn next(&self, it: usize, down: bool) -> usize {
        let mut fingers = (it..FINGERS).chain(0..it);
        let found = fingers.find(|&it| self.fingers[it].is_some() == down);
        found.unwrap_or(it)
    }

    /// What the step does; the moves the application is asked for.
    fn follow(&mut self, step: &Step) -> Vec<Move> {
        match *step {
            Step::Take(it, place, to) => self.take_row(self.next(it, false), place, to),
            Step::Go(it, to) => self.go(self.next(it, true), to),
            Step::Drop(it) => return self.drop_row(self.next(it, true)),
            Step::Cancel(it) => {
                let it = self.next(it, true);
                if self.fingers[it].take().is_some() {
                    finger(it).cancel(&mut self.tester);
                    if let Some(drag) = self.of(it) {
                        self.end(drag);
                    }
                }
            }
            Step::Escape => {
                self.tester.press_keys(&["Escape"]);
                self.drags.clear();
            }
            Step::Insert(place) => {
                if self.rows.len() < MOST {
                    self.rows.insert(place.min(self.rows.len()), self.next);
                    self.next += 1;
                    self.give();
                }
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
            }
            Step::Move(from, to) => {
                if from.max(to) < self.rows.len() {
                    moved(&mut self.rows, from, to);
                    self.give();
                }
            }
            Step::Command(place, what) => return self.command(place, what),
        }
        Vec::new()
    }

    /// The step, and then one frame, or all of them until the rows rest.
    fn step(&mut self, step: &Step, rests: bool) {
        // A row that is on its way is not where it is taken or asked.
        if self.sliding && matches!(step, Step::Take(..) | Step::Command(..)) {
            self.tester.settle();
            self.sliding = false;
        }
        let expected = self.follow(step);
        if rests {
            self.tester.settle();
        } else {
            self.tester.pump();
        }
        self.sliding = !rests;
        let asked = self.page.asked.borrow()[self.read..].to_vec();
        self.read += asked.len();
        assert_eq!(asked, expected, "the moves asked for at {step:?}");
        let made: Vec<u32> = (0..self.next).collect();
        let states = self.page.made.borrow().clone();
        assert_eq!(states, made, "a row's state is made once, at {step:?}");
        if rests {
            self.check(step);
        }
    }

    /// The rows are shown where they rest.
    fn check(&mut self, step: &Step) {
        let order = self.shown();
        // The first dragged row is a gap, which nothing shows.
        let gap = self.drags.first().map(|lead| lead.row);
        let shows = |&row: &u32| (Some(row) != gap).then_some(row);
        let expected: Vec<_> = order.iter().map(shows).collect();
        let mut shown = vec![None; expected.len()];
        for &row in &order {
            for found in self.tester.find_all(&find::text(row.to_string()).all()) {
                let rect = found.node.surface_rect.expect("it is laid out");
                let middle = Offset::new(
                    f64::from(rect.x) + f64::from(rect.width) / 2.0,
                    f64::from(rect.y) + f64::from(rect.height) / 2.0,
                );
                let place = self.place_of(&order, self.page.shape.axes(middle));
                let place = place.expect("it is in the list");
                let other = shown[place].replace(row);
                assert_eq!(other, None, "one row to a place at {step:?}");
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
        past_last: goals.must("a drag was past the last row"),
        second: goals.must("a second drag dropped beside the first"),
        leads_next: goals.must("the rows made room for a second drag once the first ended"),
        taken_out: goals.must("a row was taken out while it was dragged"),
        declined: goals.must("the application moved nothing"),
        beside: goals.must("a drag over one row had its gap at another place"),
        under_way: goals.must("a drag moved the gap while the rows were on their way"),
        command: goals.must("a command moved a row beside a drag"),
    };
    let shapes = vec![Shape::Down, Shape::Along, Shape::Against, Shape::Grid];
    proptest!(ProptestConfig::with_cases(cases(256)), |(
        count in 2_u32..6,
        shape in select(shapes),
        page in (prop::bool::weighted(0.8), any::<bool>()),
        steps in vec((step(), any::<bool>()), 1..40),
    )| {
        let mut run = Run::open(count, shape, page, &reached);
        for (step, rests) in &steps {
            run.step(step, *rests);
        }
        for it in 0..FINGERS {
            run.step(&Step::Cancel(it), true);
        }
        assert!(run.drags.is_empty(), "nothing is under way");
        run.tester.finish();
    });
}
