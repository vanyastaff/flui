//! A lazy list on the screen against the rows it was given.
//!
//! A lazy list builds the rows near its viewport, guesses the extents of the others where nothing tells
//! it, and corrects its offset as it learns them. The model knows every extent, so it does not need the
//! list's: after each frame at rest it holds what is shown to the rows themselves. They stand one
//! after another in their order, at their own extents; they cover the viewport where there are
//! enough of them; the first is at the top where the offset is at its start and the last at the
//! bottom where it is at its end; a scroll moves a row by what was asked; and a row that stays in
//! sight keeps its state, whatever was put in, taken out or moved around it.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use flui_foundation::geometry::Size;
use flui_foundation::testing::goals::{Goal, Goals, cases};
use flui_foundation::{ValueKey, ViewKey};
use flui_objects::RenderDecoratedBox;
use flui_painting::styling::Color;
use flui_rendering::delegates::SliverGridDelegateWithFixedCrossAxisCount;
use flui_rendering::layout::Mounted;
use flui_testing::fixture::{Constrain, SharedSignal};
use flui_testing::scenario::{Headless, TestWindow, Tester, UnobservedWindow, WindowSpec};
use flui_view::prelude::*;
use flui_view::{BoxedView, ViewExt};
use flui_widgets::prelude::*;
use flui_widgets::{
    ColoredBox, CustomScrollView, ItemExtentDelegate, ItemExtentDimensions, ScrollController,
    SliverFixedExtentList, SliverList, StickyRows,
};
use proptest::collection::vec;
use proptest::prelude::*;

/// The width of the list, and of each row.
const WIDTH: f64 = 100.0;
/// What the list guesses a row it has not laid out to be.
const GUESS: f64 = 40.0;
/// How far a place may be from the model's: the list adds up `f64` extents in another order.
const NEAR: f64 = 1e-6;

/// How far a scroll may miss: the content stands at whole device pixels (ADR-0425 §6) before it
/// and after.
const SNAP: f64 = 1.0;

/// How far above its viewport the list keeps rows, and so knows their extents: a longer scroll
/// lands on a row it has only guessed.
const KEPT: f64 = 250.0;

/// One row: a name nothing else has, and its extent.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Row {
    name: u16,
    extent: u8,
}

/// What the application gives the list.
#[derive(Clone, Debug, PartialEq)]
struct Given {
    rows: Vec<Row>,
    viewport: u8,
}

/// The color a row is told by: its name in the red and green channels, and which life of the row
/// it is in the blue one.
fn color_of(name: u16, life: u8) -> Color {
    let [high, low] = name.to_be_bytes();
    Color::rgb(high, low, life)
}

/// How many times the state of each row was made.
type Lives = Rc<RefCell<BTreeMap<u16, u8>>>;

/// A row that remembers which of its lives it is in.
#[derive(Clone, StatefulView)]
struct LivedRow {
    row: Row,
    #[view(key)]
    key: ValueKey<u16>,
    lives: Lives,
}

struct LivedRowState {
    life: u8,
}

impl StatefulView for LivedRow {
    type State = LivedRowState;
    fn create_state(&self, _ctx: &dyn LifecycleContext) -> LivedRowState {
        let mut lives = self.lives.borrow_mut();
        let life = lives.entry(self.row.name).or_default();
        *life = life.wrapping_add(1);
        LivedRowState { life: *life }
    }
}

impl ViewState<LivedRow> for LivedRowState {
    fn build(&self, view: &LivedRow, _ctx: &dyn BuildContext) -> impl IntoView {
        SizedBox::new(WIDTH, f64::from(view.row.extent))
            .child(ColoredBox::new(color_of(view.row.name, self.life)))
    }
}

/// What shows the rows.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Host {
    /// A list that learns the extent of a row by laying it out.
    Measured,
    /// A list told the extents.
    Authored,
    /// A list whose rows are all [`EVEN`] tall.
    Even,
    /// A grid of one column, its tiles [`EVEN`] tall.
    Grid,
    /// The first [`UPPER`] rows in one measured list and the others in another, one after the
    /// other in one scroll view.
    Two,
}

/// The extent of every row of [`Host::Even`] and [`Host::Grid`].
const EVEN: u8 = 37;

/// How many rows a section of a list with sticky headers has, its header among them.
const SECTION: usize = 4;

/// How many rows the upper list of [`Host::Two`] holds.
const UPPER: usize = 6;

/// What shows the rows, and whether it is told where the row of a key went.
#[derive(Clone, Copy, Debug)]
struct Shape {
    host: Host,
    finds: bool,
    /// Every [`SECTION`]th row heads a section and sticks at the top, in the hosts that have sticky rows.
    sticky: bool,
    /// The rows go up from the bottom.
    reversed: bool,
}

impl Shape {
    /// Whether one list holds the rows at both places, so that a row that goes from one to the
    /// other is the same row to it.
    fn holds_both(self, one: usize, other: usize) -> bool {
        self.host != Host::Two || (one < UPPER) == (other < UPPER)
    }

    /// Whether the host is told where the row of a key went: a list of even rows cannot be.
    fn finds_a_key(self) -> bool {
        self.finds && self.host != Host::Even
    }

    /// The extent of a row a step asks to be `extent` tall.
    fn extent(self, extent: u8) -> u8 {
        match self.host {
            Host::Even | Host::Grid => EVEN,
            Host::Measured | Host::Authored | Host::Two => extent,
        }
    }
}

fn shape() -> impl Strategy<Value = Shape> {
    let host = prop_oneof![
        2 => Just(Host::Measured),
        2 => Just(Host::Authored),
        1 => Just(Host::Even),
        1 => Just(Host::Grid),
        2 => Just(Host::Two),
    ];
    let sticky = prop_oneof![3 => Just(false), 1 => Just(true)];
    let reversed = prop_oneof![4 => Just(false), 1 => Just(true)];
    (host, any::<bool>(), sticky, reversed).prop_map(|(host, finds, sticky, reversed)| Shape {
        host,
        finds,
        sticky: sticky && matches!(host, Host::Measured | Host::Authored),
        reversed,
    })
}

/// The extents an authored list is told.
#[derive(Debug, PartialEq)]
struct Extents(Rc<[u8]>);

impl ItemExtentDelegate for Extents {
    fn extent(&self, index: usize, _dimensions: &ItemExtentDimensions) -> f64 {
        f64::from(self.0[index])
    }

    fn depends_on_dimensions(&self) -> bool {
        false
    }

    fn should_relayout(&self, old: &dyn ItemExtentDelegate) -> bool {
        (old as &dyn std::any::Any).downcast_ref::<Self>() != Some(self)
    }
}

/// The list over what it is given now.
#[derive(Clone, StatefulView)]
struct ModelList {
    given: SharedSignal<Given>,
    controller: ScrollController,
    lives: Lives,
    shape: Shape,
}

struct ModelListState {
    given: Signal<Given>,
}

impl StatefulView for ModelList {
    type State = ModelListState;
    fn create_state(&self, ctx: &dyn LifecycleContext) -> ModelListState {
        ModelListState {
            given: self.given.bind(ctx),
        }
    }
}

impl ViewState<ModelList> for ModelListState {
    fn build(&self, view: &ModelList, ctx: &dyn BuildContext) -> impl IntoView {
        let given = self.given.get(ctx);
        let rows = given.rows;
        let lives = Rc::clone(&view.lives);
        let rows_of = |rows: &[Row]| {
            let rows: Rc<[Row]> = rows.into();
            let lives = Rc::clone(&lives);
            let builder = Rc::clone(&rows);
            let builder = move |index: usize| {
                builder.get(index).map(|&row| -> BoxedView {
                    LivedRow {
                        row,
                        key: ValueKey::new(row.name),
                        lives: Rc::clone(&lives),
                    }
                    .boxed()
                })
            };
            let finder = move |key: &dyn ViewKey| {
                let key = (key as &dyn std::any::Any).downcast_ref::<ValueKey<u16>>()?;
                rows.iter().position(|row| row.name == *key.value())
            };
            (builder, finder)
        };
        let controller = view.controller.clone();
        let finds = view.shape.finds;
        let list = match view.shape.host {
            Host::Measured | Host::Authored => {
                let (builder, finder) = rows_of(&rows);
                let mut list = if view.shape.host == Host::Measured {
                    ListView::builder(rows.len(), GUESS, builder)
                } else {
                    let extents = rows.iter().map(|row| row.extent).collect();
                    ListView::varied_extent(rows.len(), Extents(extents), builder)
                };
                if finds {
                    list = list.find_index_by_key(finder);
                }
                if view.shape.sticky {
                    let headers = StickyRows::try_new((0..rows.len()).step_by(SECTION));
                    list = list.sticky_rows(headers.expect("the headers ascend"));
                }
                list.controller(controller)
                    .reverse(view.shape.reversed)
                    .boxed()
            }
            Host::Even => {
                let (builder, _) = rows_of(&rows);
                let list = SliverFixedExtentList::builder(f64::from(EVEN), rows.len(), builder);
                CustomScrollView::new((list,))
                    .controller(controller)
                    .reverse(view.shape.reversed)
                    .boxed()
            }
            Host::Grid => {
                let (builder, finder) = rows_of(&rows);
                let column = SliverGridDelegateWithFixedCrossAxisCount::new(1)
                    .with_main_axis_extent(f64::from(EVEN));
                let mut grid = GridView::builder(column, rows.len(), builder);
                if finds {
                    grid = grid.find_index_by_key(finder);
                }
                grid.controller(controller)
                    .reverse(view.shape.reversed)
                    .boxed()
            }
            Host::Two => {
                let (upper, lower) = rows.split_at(rows.len().min(UPPER));
                let sliver = |rows: &[Row]| {
                    let (builder, finder) = rows_of(rows);
                    let list = SliverList::new(rows.len(), GUESS, Rc::new(builder));
                    if finds {
                        list.find_index_by_key(finder).boxed()
                    } else {
                        list.boxed()
                    }
                };
                CustomScrollView::new((sliver(upper), sliver(lower)))
                    .controller(controller)
                    .reverse(view.shape.reversed)
                    .boxed()
            }
        };
        Constrain::tight(Size::new(WIDTH, f64::from(given.viewport))).child(list)
    }
}

/// What a step does. Places are taken modulo what there is.
#[derive(Clone, Debug)]
enum Step {
    /// The offset moves by this many pixels.
    By(i16),
    /// The offset goes to this part of its range, of 255.
    To(u8),
    Insert(u8, Vec<u8>),
    Remove(u8, u8),
    Move(u8, u8),
    Extent(u8, u8),
    Viewport(u8),
}

fn extent() -> impl Strategy<Value = u8> {
    prop_oneof![4 => 10_u8..=90, 1 => 1_u8..=9, 1 => 150_u8..=255]
}

fn step() -> impl Strategy<Value = Step> {
    prop_oneof![
        5 => (-300_i16..300).prop_map(Step::By),
        2 => prop_oneof![Just(0_u8), Just(255), any::<u8>()].prop_map(Step::To),
        2 => (any::<u8>(), vec(extent(), 1..6)).prop_map(|(at, rows)| Step::Insert(at, rows)),
        2 => (any::<u8>(), 1_u8..8).prop_map(|(at, count)| Step::Remove(at, count)),
        1 => (any::<u8>(), any::<u8>()).prop_map(|(from, to)| Step::Move(from, to)),
        2 => (any::<u8>(), extent()).prop_map(|(at, extent)| Step::Extent(at, extent)),
        1 => (60_u8..=250).prop_map(Step::Viewport),
    ]
}

/// The states the cases have to come to.
struct Reached {
    end: Goal,
    middle: Goal,
    short: Goal,
    emptied: Goal,
    moved: Goal,
    kept: Goal,
    relocated: Goal,
    stuck: Goal,
    both: Goal,
    reversed: Goal,
    even: Goal,
    grid: Goal,
}

impl Reached {
    fn at_least(times: u64, goals: &Goals) -> Self {
        let goal = |what: &'static str| goals.must_times(times, what);
        Self {
            end: goal("a list rested at its end"),
            middle: goal("a list rested between its ends"),
            short: goal("a list was shorter than its viewport"),
            emptied: goal("a list was emptied"),
            moved: goal("a scroll toward the start moved a row that stays"),
            kept: goal("a row in sight took another index"),
            relocated: goal("a row in sight went far in the list"),
            stuck: goal("a header stood away from its own place"),
            both: goal("rows of two lists stood in one viewport"),
            reversed: goal("a reversed list rested between its ends"),
            even: goal("a list of even rows rested between its ends"),
            grid: goal("a grid rested between its ends"),
        }
    }
}

/// A row as the frame shows it.
#[derive(Clone, Copy, Debug)]
struct RowSnapshot {
    index: usize,
    name: u16,
    life: u8,
    top: f64,
    /// It is the header of the section at the top, away from its own place.
    stuck: bool,
}

/// A scroll, by the offset it left and the one it asked for.
#[derive(Clone, Copy, Debug)]
struct Scroll {
    from: f64,
    to: f64,
    /// The end the list knew then. An offset near it is cut there or later, as the list learns
    /// the rows of its end.
    end: f64,
}

impl Scroll {
    /// Whether the offset asked for keeps a row that was at `top` built, in sight or near it.
    fn keeps(self, top: f64, extent: f64, viewport: f64) -> bool {
        let top = top - (self.to - self.from);
        top + extent > -KEPT && top < viewport + KEPT
    }
}

struct Run<'a> {
    tester: Tester<Headless<UnobservedWindow>>,
    given: SharedSignal<Given>,
    model: Given,
    controller: ScrollController,
    next: u16,
    shape: Shape,
    row_snapshots: Vec<RowSnapshot>,
    reached: &'a Reached,
}

impl<'a> Run<'a> {
    fn open(extents: &[u8], viewport: u8, shape: Shape, reached: &'a Reached) -> Self {
        let rows: Vec<Row> = (0..)
            .zip(extents)
            .map(|(name, &extent)| Row {
                name,
                extent: shape.extent(extent),
            })
            .collect();
        let model = Given { rows, viewport };
        let given = SharedSignal::new(model.clone());
        let controller = ScrollController::new();
        let view = ModelList {
            given: given.clone(),
            controller: controller.clone(),
            lives: Lives::default(),
            shape,
        };
        let window = TestWindow::new(WindowSpec::new(200, 300));
        Self {
            tester: Tester::mount_unobserved(view, window),
            given,
            next: u16::try_from(extents.len()).expect("a case has few rows"),
            model,
            controller,
            shape,
            row_snapshots: Vec::new(),
            reached,
        }
    }

    fn extent(&self) -> f64 {
        self.model
            .rows
            .iter()
            .map(|row| f64::from(row.extent))
            .sum()
    }

    fn follow(&mut self, step: &Step) {
        let rows = self.model.rows.len();
        let place = |at: u8| usize::from(at) % rows.max(1);
        let mut scroll = None;
        let known = self.controller.max_scroll_extent();
        match step {
            Step::By(delta) => {
                let from = self.controller.pixels();
                let to = from + f64::from(*delta);
                self.controller.jump_to(to).expect("nothing builds");
                scroll = Some(Scroll {
                    from,
                    to,
                    end: known,
                });
            }
            Step::To(part) => {
                let from = self.controller.pixels();
                let to = self.controller.max_scroll_extent() * f64::from(*part) / 255.0;
                self.controller.jump_to(to).expect("nothing builds");
                scroll = Some(Scroll {
                    from,
                    to,
                    end: known,
                });
            }
            Step::Insert(at, extents) => {
                let shape = self.shape;
                let at = usize::from(*at) % (rows + 1);
                let new: Vec<Row> = (self.next..)
                    .zip(extents)
                    .map(|(name, &extent)| Row {
                        name,
                        extent: shape.extent(extent),
                    })
                    .collect();
                self.next += u16::try_from(new.len()).expect("a step puts in few rows");
                self.model.rows.splice(at..at, new);
            }
            Step::Remove(at, count) => {
                let at = place(*at);
                let past = (at + usize::from(*count)).min(rows);
                self.model.rows.drain(at..past);
            }
            Step::Move(from, to) if rows > 0 => {
                let row = self.model.rows.remove(place(*from));
                self.model.rows.insert(place(*to), row);
            }
            Step::Extent(at, extent) if rows > 0 => {
                self.model.rows[place(*at)].extent = self.shape.extent(*extent);
            }
            Step::Move(..) | Step::Extent(..) => {}
            Step::Viewport(extent) => self.model.viewport = *extent,
        }
        self.given.set_if_changed(self.model.clone());
        self.at_rest(step, scroll);
    }

    /// The rows the frame shows, from the top.
    fn read(&mut self) -> Vec<RowSnapshot> {
        let viewport = f64::from(self.model.viewport);
        let boxes = self
            .tester
            .frame()
            .read_all::<Mounted<RenderDecoratedBox>, _>(|row| {
                row.configuration()
                    .decoration()
                    .color
                    .expect("a row is colored")
                    .to_rgba8()
            });
        let mut row_snapshots: Vec<RowSnapshot> = boxes
            .into_iter()
            .filter_map(|(at, color)| {
                let origin = at
                    .to_window
                    .expect("a shown row is laid out")
                    .transform_point(0.0, 0.0);
                let height = at.size.expect("a shown row is laid out").height;
                let [high, low, life] = [color[0], color[1], color[2]];
                let name = u16::from_be_bytes([high, low]);
                let index = self.model.rows.iter().position(|row| row.name == name);
                let index =
                    index.unwrap_or_else(|| panic!("row {name} is shown and is not in the list"));
                assert!(
                    (height - f64::from(self.model.rows[index].extent)).abs() < NEAR,
                    "row {name} is {height} tall"
                );
                let top = if self.shape.reversed {
                    viewport - origin.1 - height
                } else {
                    origin.1
                };
                (top + height > NEAR && top < viewport - NEAR).then_some(RowSnapshot {
                    index,
                    name,
                    life,
                    top,
                    stuck: false,
                })
            })
            .collect();
        if self.shape.sticky {
            // A stuck header lies over the rows of its section.
            row_snapshots.sort_by_key(|row| row.index);
        } else {
            row_snapshots.sort_by(|a, b| a.top.total_cmp(&b.top));
        }
        row_snapshots
    }

    /// Takes the header that stands away from its own place out of `row_snapshots`, after holding
    /// it to where a header sticks: at the top, or as far above it as the next section pushes it.
    fn unstick(&self, row_snapshots: &mut Vec<RowSnapshot>) -> Option<RowSnapshot> {
        let extent = |row: &RowSnapshot| f64::from(self.model.rows[row.index].extent);
        if let [header] = row_snapshots.as_mut_slice() {
            assert!(
                header.index.is_multiple_of(SECTION),
                "{header:?} fills the viewport with no header over it"
            );
            // Nothing beside a header that fills the viewport says where its own place is.
            header.stuck = extent(header) > f64::from(self.model.viewport) - NEAR
                && self.controller.pixels() > NEAR;
            return header.stuck.then_some(*header);
        }
        let (header, next) = (*row_snapshots.first()?, *row_snapshots.get(1)?);
        assert!(
            header.index.is_multiple_of(SECTION),
            "the section at the top has no header in {row_snapshots:?}"
        );
        let own = (next.index == header.index + 1).then(|| next.top - extent(&header));
        if let Some(own) = own
            && own > -NEAR
        {
            assert!(
                (own - header.top).abs() < NEAR,
                "{header:?} is away from its own place in sight in {row_snapshots:?}"
            );
            return None;
        }

        row_snapshots.remove(0);
        assert_eq!(
            next.index / SECTION * SECTION,
            header.index,
            "the header of another section stands over {row_snapshots:?}"
        );
        // The end of the section pushes the header off. Out of sight it is where the list guesses.
        let section = header.index + SECTION;
        let last = section.min(self.model.rows.len()) - 1;
        let highest = own.unwrap_or(f64::NEG_INFINITY);
        let room = row_snapshots
            .iter()
            .find(|row| row.index == last)
            .map(|last| last.top + extent(last) - extent(&header));
        let holds = match room {
            Some(room) => (header.top - room.min(0.0).max(highest)).abs() < NEAR,
            None if extent(&header) <= f64::from(self.model.viewport) => header.top.abs() < NEAR,
            None => (highest..=NEAR).contains(&header.top),
        };
        assert!(
            holds,
            "{header:?} with {room:?} to its section's end over {row_snapshots:?}"
        );
        if let Some(own) = own
            && own + extent(&header) > NEAR
        {
            row_snapshots.insert(0, RowSnapshot { top: own, ..header });
        }
        Some(RowSnapshot {
            stuck: true,
            ..header
        })
    }

    fn at_rest(&mut self, step: &Step, scroll: Option<Scroll>) {
        self.tester.settle();
        let mut row_snapshots = self.read();
        let stuck = self
            .shape
            .sticky
            .then(|| self.unstick(&mut row_snapshots))
            .flatten();
        // A lone header may stand in its own place.
        self.reached.stuck.reach_if(
            stuck.is_some_and(|header| row_snapshots.iter().any(|row| row.name != header.name)),
        );
        let mut all = row_snapshots.clone();
        if let Some(header) = stuck {
            all.retain(|row| row.name != header.name);
            all.push(header);
        }
        let before = std::mem::replace(&mut self.row_snapshots, all.clone());
        let (pixels, end) = (
            self.controller.pixels(),
            self.controller.max_scroll_extent(),
        );
        let viewport = f64::from(self.model.viewport);
        let whole = self.extent();
        let told = || {
            format!(
                "after {step:?} at {pixels} of {end} in {viewport}: {row_snapshots:?} of {:?}",
                self.model.rows
            )
        };

        assert!(
            (-NEAR..=end + NEAR).contains(&pixels),
            "the offset is out of its range {}",
            told()
        );
        let Some((first, last)) = row_snapshots.first().zip(row_snapshots.last()) else {
            assert!(self.model.rows.is_empty(), "nothing is shown {}", told());
            self.reached.emptied.reach_if(!before.is_empty());
            return;
        };
        let bottom = |row: &RowSnapshot| row.top + f64::from(self.model.rows[row.index].extent);
        for pair in row_snapshots.windows(2) {
            assert_eq!(
                pair[0].index + 1,
                pair[1].index,
                "a row is left out or out of order {}",
                told()
            );
            assert!(
                (bottom(&pair[0]) - pair[1].top).abs() < NEAR,
                "a gap or an overlap {}",
                told()
            );
        }
        if whole <= viewport {
            self.reached.short.reach();
            assert_eq!(
                row_snapshots.len(),
                self.model.rows.len(),
                "a row of a short list is not shown {}",
                told()
            );
            assert!(
                first.top.abs() < NEAR,
                "a short list does not start at the top {}",
                told()
            );
        } else {
            assert!(first.top < NEAR, "a gap at the top {}", told());
            assert!(
                bottom(last) > viewport - NEAR,
                "a gap at the bottom {}",
                told()
            );
            if pixels < NEAR {
                assert!(
                    first.index == 0 && first.top.abs() < NEAR,
                    "the start is not the first row {}",
                    told()
                );
            } else if end - pixels < NEAR {
                self.reached.end.reach();
                assert!(
                    last.index + 1 == self.model.rows.len()
                        && (last.stuck || (bottom(last) - viewport).abs() <= SNAP),
                    "the end is not the last row {}",
                    told()
                );
            } else {
                self.reached.middle.reach();
                self.reached.reversed.reach_if(self.shape.reversed);
                self.reached.even.reach_if(self.shape.host == Host::Even);
                self.reached.grid.reach_if(self.shape.host == Host::Grid);
                self.reached
                    .both
                    .reach_if(!self.shape.holds_both(first.index, last.index));
            }
        }
        for row in &all {
            let Some(was) = before.iter().find(|was| was.name == row.name) else {
                continue;
            };
            self.reached.kept.reach_if(was.index != row.index);
            self.reached
                .relocated
                .reach_if(was.index.abs_diff(row.index) > 3);
            let extent = f64::from(self.model.rows[row.index].extent);
            // Without `find_index_by_key` a row is matched among the indices built before. A scroll
            // is asked by the extents the list guessed: one that would leave the row behind builds
            // it again, though the extents the list learns there bring it back in sight.
            let sought = self.shape.holds_both(was.index, row.index)
                && (self.shape.finds_a_key() || before.iter().any(|was| was.index == row.index))
                && scroll.is_none_or(|scroll| {
                    if was.stuck || row.stuck {
                        // Farther off the ends of the sections are guesses, and a jump may pass one.
                        (!was.stuck || row.stuck) && (scroll.to - scroll.from).abs() < KEPT
                    } else {
                        scroll.keeps(was.top, extent, viewport)
                    }
                });
            assert!(
                !sought || was.life == row.life,
                "row {} lost its state {}",
                row.name,
                told()
            );
            if let Some(Scroll {
                from,
                to,
                end: known,
            }) = scroll
                && !was.stuck
                && !row.stuck
                && to + viewport <= known
                && to - from > -KEPT
                && pixels > NEAR
                && last.index + 1 < self.model.rows.len()
                && to > NEAR
            {
                let delta = to - from;
                self.reached.moved.reach_if(delta < 0.0);
                assert!(
                    (was.top - delta - row.top).abs() <= SNAP,
                    "row {} was at {} {}",
                    row.name,
                    was.top,
                    told()
                );
            }
        }
    }
}

#[test]
fn a_lazy_list_shows_what_the_model_of_its_rows_says() {
    let goals = Goals::new();
    let reached = Reached::at_least(1, &goals);
    proptest!(ProptestConfig::with_cases(cases(512)), |(
        extents in vec(extent(), 0..40),
        viewport in 60_u8..=250,
        shape in shape(),
        steps in vec(step(), 1..20),
    )| {
        let mut run = Run::open(&extents, viewport, shape, &reached);
        run.at_rest(&Step::By(0), None);
        for step in &steps {
            run.follow(step);
        }
    });
}

/// A sequence the model once refused.
struct Refused {
    what: &'static str,
    extents: &'static [u8],
    viewport: u8,
    shape: Shape,
    steps: Vec<Step>,
}

/// The shortest sequence of each kind the model once refused: a list that rested past its end over
/// blank space, one whose two estimates brought each other's rows in sight until the frame gave up, and
/// rows in sight that were built anew when shorter ones came in above them, and rows left out of
/// place under a header that grew by what a row before them shrank.
#[test]
fn a_lazy_list_does_what_the_model_once_refused() {
    use Step::{By, Extent, Insert, Move, Remove, To, Viewport};
    let refused = [
        Refused {
            what: "past the end",
            extents: &[10, 10, 10, 10, 10, 68, 13, 10, 10],
            viewport: 60,
            shape: Shape {
                host: Host::Measured,
                finds: false,
                sticky: false,
                reversed: false,
            },
            steps: vec![
                Insert(35, vec![48, 10, 10, 10]),
                By(50),
                Remove(149, 4),
                Move(108, 23),
            ],
        },
        Refused {
            what: "two estimates",
            extents: &[
                89, 88, 89, 225, 10, 10, 10, 10, 10, 10, 10, 10, 10, 10, 5, 9, 29, 196, 45, 75, 34,
                197, 10,
            ],
            viewport: 220,
            shape: Shape {
                host: Host::Measured,
                finds: false,
                sticky: false,
                reversed: false,
            },
            steps: vec![Move(207, 102), To(255)],
        },
        Refused {
            what: "a row under two put in",
            extents: &[10, 10, 10],
            viewport: 60,
            shape: Shape {
                host: Host::Measured,
                finds: true,
                sticky: false,
                reversed: false,
            },
            steps: vec![
                Extent(0, 21),
                Insert(143, vec![52, 26, 175, 196]),
                Viewport(149),
                Insert(9, vec![10, 10]),
            ],
        },
        Refused {
            what: "a row under four put in",
            extents: &[1, 10, 10, 150, 52, 16, 208, 10],
            viewport: 60,
            shape: Shape {
                host: Host::Measured,
                finds: true,
                sticky: false,
                reversed: false,
            },
            steps: vec![Viewport(155), Insert(121, vec![1, 1, 10, 10])],
        },
        Refused {
            what: "rows under a header that grew",
            extents: &[
                26, 38, 233, 40, 10, 24, 10, 66, 10, 43, 10, 10, 10, 10, 10, 10,
            ],
            viewport: 60,
            shape: Shape {
                host: Host::Measured,
                finds: false,
                sticky: true,
                reversed: false,
            },
            steps: vec![
                Move(5, 16),
                Insert(21, vec![10, 10, 10]),
                Insert(44, vec![10, 16, 14, 11]),
                By(294),
                Move(161, 116),
            ],
        },
    ];
    for case in refused {
        println!("{}", case.what);
        let goals = Goals::new();
        let reached = Reached::at_least(0, &goals);
        let mut run = Run::open(case.extents, case.viewport, case.shape, &reached);
        run.at_rest(&By(0), None);
        for step in &case.steps {
            run.follow(step);
        }
    }
}
