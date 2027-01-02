//! The tables under the chart of the window's work: the heaviest pieces of work of what is on the
//! chart, the tree of what held what, and every single one.

use std::cell::RefCell;
use std::fmt::Write as _;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use flui::painting::typography::{TextOverflow, TextSpan, TextStyle};
use flui::prelude::*;
use flui::semantics::Toggled;
use flui::view::SignalError;
use flui::view::ValueKey;
use flui::widgets::{
    ExcludeSemantics, FocusableSliver, MergeSemantics, ScrollController, SliverFixedExtentList,
    TreeRow, TreeRowExtent, TreeSliver, TreeSliverController,
};
use flui_driver::protocol::perf::{BudgetSource, short_type_name};
use flui_driver::protocol::timeline::WorkKind;
use flui_driver::time_line::{Breakdown, Lane};

use super::skin::{self, line};
use super::timeline_pane::Inks;
use super::tree_pane::Marker;
use super::work_pane::{Hands, split_of};
use crate::ledger::{
    About, Calls, Column as By, Did, Event, Extent, Heavy, Slow, Way, Ways, heaviest, slowest,
    sort_events,
};
use crate::outline::Chain;
use crate::work::{Mark, Sheet, told_time};

/// How high a row is.
const ROW: f64 = 22.0;

/// How wide a column of numbers is.
const NUMBER: f64 = 76.0;

/// How wide the bar of the longest row is.
const PART: f64 = 72.0;

/// How wide the kinds of work are that stand beside the heaviest.
const SPLIT: f64 = 290.0;

/// How wide the kind of work is.
const KIND: f64 = 62.0;

/// How wide the marker of a row that opens is.
const MARKER: f64 = 18.0;

/// What stands under the chart.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Table {
    /// What the bar under the pointer is and what its frame's time went to.
    Frame,
    /// The frames, the slowest first, and what kept each.
    Slowest,
    /// The kinds of work on each subject, added up.
    Heaviest,
    /// The same as a tree of what held what.
    Calls,
    /// Every piece of work.
    Events,
}

impl Table {
    pub(super) const ALL: [Self; 5] = [
        Self::Frame,
        Self::Slowest,
        Self::Heaviest,
        Self::Calls,
        Self::Events,
    ];

    pub(super) const fn name(self) -> &'static str {
        match self {
            Self::Frame => "Frame",
            Self::Slowest => "Slowest",
            Self::Heaviest => "Heaviest",
            Self::Calls => "Call tree",
            Self::Events => "Events",
        }
    }

    /// The columns of numbers.
    const fn columns(self) -> &'static [By] {
        match self {
            Self::Frame => &[],
            Self::Slowest => &[By::Longest, By::Work, By::Raster, By::Gpu],
            Self::Heaviest | Self::Calls => &[By::Times, By::Own, By::Total],
            Self::Events => &[By::Began, By::Own, By::Total],
        }
    }
}

/// What a person left the tables at, for as long as the pane of the time line is there.
#[derive(Clone)]
pub(super) struct TableViewState {
    /// The column that each table is sorted by.
    slowest_by: Signal<By>,
    heaviest_by: Signal<By>,
    events_by: Signal<By>,
    ways: Rc<RefCell<Ways>>,
    /// The tree of calls as it is listed, while it is.
    calls: Rc<RefCell<Option<Rc<Calls>>>>,
    /// Which of its nodes are open, which the listed tree alone knows.
    openings: TreeSliverController<Way>,
}

impl TableViewState {
    pub(super) fn new(ctx: &dyn LifecycleContext) -> Self {
        Self {
            slowest_by: ctx.signal(By::Longest),
            heaviest_by: ctx.signal(By::Own),
            events_by: ctx.signal(By::Began),
            ways: Rc::default(),
            calls: Rc::default(),
            openings: TreeSliverController::new(),
        }
    }

    /// The column `table` is sorted by, where a person can choose it.
    fn sorted(&self, table: Table) -> Option<Signal<By>> {
        match table {
            Table::Slowest => Some(self.slowest_by),
            Table::Heaviest => Some(self.heaviest_by),
            Table::Events => Some(self.events_by),
            Table::Frame | Table::Calls => None,
        }
    }

    /// Remembers which calls are open, before another table takes the place of their tree.
    pub(super) fn leave(&self) {
        if let Some(calls) = self.calls.take() {
            let is_open = |way| self.openings.is_expanded(&way).unwrap_or(false);
            self.ways.borrow_mut().leave(&calls, is_open);
        }
    }
}

/// One of the tables of what is on the chart.
#[derive(Clone, StatefulView)]
pub(super) struct Ledger {
    pub(super) sheet: Sheet,
    pub(super) extent: Extent,
    /// Another table is listed anew, from its top.
    #[view(key)]
    pub(super) table: ValueKey<Table>,
    /// The bar that is chosen on the chart.
    pub(super) chosen: Option<Mark>,
    pub(super) hands: Hands,
    pub(super) table_view_state: TableViewState,
}

impl PartialEq for Ledger {
    fn eq(&self, other: &Self) -> bool {
        // The hands are the same for as long as the pane is there.
        self.extent == other.extent
            && self.table == other.table
            && self.chosen == other.chosen
            && self.sheet.has_same_subjects(&other.sheet)
            && self.sheet.read.budget_us() == other.sheet.read.budget_us()
    }
}

/// What the rows of a table are made of, for as long as the segments on the chart are the same.
#[derive(Clone)]
enum Rows {
    Slowest(Rc<[Slow]>),
    Heaviest(Rc<Breakdown>, Rc<[Heavy]>),
    Calls(Rc<Calls>),
    Events(Rc<[Event]>),
}

pub(super) struct LedgerState {
    rows: RefCell<Option<(Extent, By, Rows)>>,
    scroll: ScrollController,
}

impl StatefulView for Ledger {
    type State = LedgerState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> LedgerState {
        LedgerState {
            rows: RefCell::default(),
            scroll: ScrollController::new(),
        }
    }
}

impl LedgerState {
    /// The rows of the table of `view` in the order of `by`.
    fn rows(&self, view: &Ledger, by: By) -> Rows {
        let mut kept = self.rows.borrow_mut();
        if let Some((extent, sorted, rows)) = &*kept
            && *sorted == by
            && *extent == view.extent
        {
            return rows.clone();
        }
        let segments = view.extent.segments.iter().map(|segment| &**segment);
        let rows = match view.table.value() {
            Table::Slowest => Rows::Slowest(slowest(&view.extent, by).into()),
            Table::Frame | Table::Heaviest => {
                let spent = Breakdown::of(segments);
                let heaviest = heaviest(&spent, &view.extent, by);
                Rows::Heaviest(Rc::new(spent), heaviest.into())
            }
            Table::Calls => {
                let calls = Rc::new(Calls::of(
                    &view.extent,
                    &mut view.table_view_state.ways.borrow_mut(),
                ));
                view.table_view_state.calls.replace(Some(Rc::clone(&calls)));
                Rows::Calls(calls)
            }
            Table::Events => {
                let mut events = view.extent.events();
                sort_events(&mut events, &view.extent, by);
                Rows::Events(events.into())
            }
        };
        *kept = Some((view.extent.clone(), by, rows.clone()));
        rows
    }
}

impl ViewState<Ledger> for LedgerState {
    fn build(&self, view: &Ledger, ctx: &dyn BuildContext) -> impl IntoView {
        let colors = Theme::of(ctx).color_scheme;
        let table = *view.table.value();
        let sorted = view.table_view_state.sorted(table);
        let by = sorted.map_or(By::Total, |sorted| sorted.get(ctx));
        let mut split = None;
        let mut told = view.extent.told();
        let list = match self.rows(view, by) {
            Rows::Heaviest(spent, heaviest) => {
                split = Some(split_of(&spent, &colors));
                // The owners, the raster and the GPU work beside one another: each has a longest of
                // its own, or a slow GPU would leave no bar of a widget to be seen.
                let most = |lane: Option<Lane>| {
                    let of_lane = heaviest.iter().filter(|heavy| heavy.did.lane() == lane);
                    of_lane.map(|heavy| heavy.own_us).fold(0.0, f64::max)
                };
                let lanes = [None, Some(Lane::Raster), Some(Lane::Gpu)];
                let most = lanes.map(|lane| (lane, most(lane)));
                let view = view.clone();
                let count = heaviest.len();
                let row = move |at: usize| {
                    let heavy = heaviest.get(at)?;
                    let (_, longest) = *most.iter().find(|(lane, _)| *lane == heavy.did.lane())?;
                    let (name, note) = view.named(heavy);
                    let line = Line {
                        did: heavy.did,
                        name,
                        note,
                        numbers: vec![
                            heavy.times.to_string(),
                            told_time(heavy.own_us),
                            told_time(heavy.spent_us),
                        ],
                        part: heavy.own_us / longest,
                        is_late: false,
                    };
                    Some(view.pressed(at, line, heavy.longest))
                };
                FocusableSliver::new(SliverFixedExtentList::builder(ROW, count, row)).boxed()
            }
            Rows::Events(events) => {
                let own = events.iter().map(|event| f64::from(event.own_us));
                let most_us = own.fold(0.0, f64::max);
                let view = view.clone();
                let count = events.len();
                let row = move |at: usize| {
                    let event = *events.get(at)?;
                    let (segment, bar) = view.extent.bar_of(event)?;
                    let mark = view.extent.mark_of_event(event)?;
                    let line = Line {
                        did: Did::Work(bar.kind),
                        name: match (bar.kind, segment.frame) {
                            (WorkKind::Phase, Some(frame)) => format!("frame {frame}"),
                            _ => short_type_name(view.sheet.name_of(bar.subject)),
                        },
                        note: segment
                            .frame
                            .filter(|_| bar.kind != WorkKind::Phase)
                            .map(|frame| format!("frame {frame}")),
                        numbers: vec![
                            format!("{:.2} ms", bar.began_us as f64 / 1000.0),
                            told_time(f64::from(event.own_us)),
                            told_time(bar.spent_us),
                        ],
                        part: f64::from(event.own_us) / most_us,
                        is_late: false,
                    };
                    Some(view.pressed(at, line, mark))
                };
                FocusableSliver::new(SliverFixedExtentList::builder(ROW, count, row)).boxed()
            }
            Rows::Slowest(frames) => {
                told = view.told_of(&frames, by);
                view.slowest(frames)
            }
            Rows::Calls(calls) => view.calls(calls),
        };
        let quiet = colors.on_surface_variant;
        let mut heads: Vec<BoxedView> = vec![
            Expanded::new(line(told, quiet)).boxed(),
            SizedBox::width(PART).boxed(),
        ];
        for &column in table.columns() {
            let ink = if column == by {
                colors.on_surface
            } else {
                quiet
            };
            let name = Align::new(Alignment::CENTER_RIGHT).child(line(column.name(), ink));
            let head = match sorted {
                Some(sorted) => {
                    let button = RawButton::new(name)
                        .identifier(format!("by-{}", column.name()))
                        .on_pressed(move |ctx| sorted.set_if_changed(ctx, column).map(|_| ()));
                    let is_by = Toggled::from_bool(column == by);
                    let head = Semantics::new().toggled(is_by).child(button);
                    MergeSemantics::new().child(head).boxed()
                }
                None => name.boxed(),
            };
            heads.push(SizedBox::new(NUMBER, ROW).child(head).boxed());
        }
        let heads = Padding::symmetric(12.0, 0.0).child(
            SizedBox::height(ROW)
                .child(Row::new(heads).cross_axis_alignment(CrossAxisAlignment::Center)),
        );
        let rows = Scrollbar::new(CustomScrollView::new((list,)).controller(self.scroll.clone()));
        let list = Column::new((heads, Divider::new().height(1.0), Expanded::new(rows)))
            .cross_axis_alignment(CrossAxisAlignment::Stretch);
        let body: BoxedView = match split {
            // What the time of all of them went to stands beside what took it.
            Some(split) => Row::new((
                SizedBox::width(SPLIT).child(Padding::symmetric(16.0, 12.0).child(split)),
                VerticalDivider::new().width(1.0),
                Expanded::new(list),
            ))
            .cross_axis_alignment(CrossAxisAlignment::Stretch)
            .boxed(),
            None => list.boxed(),
        };
        ColoredBox::new(colors.surface_container).child(body)
    }
}

impl Ledger {
    /// How many of `frames`, which are in the order of `by`, took longer than the display gives one.
    fn told_of(&self, frames: &[Slow], by: By) -> String {
        let (budget_us, from) = self.sheet.read.budget_us();
        let late = frames.iter().filter(|frame| frame.took_us > budget_us);
        let budget = told_time(budget_us);
        let whose = match from {
            BudgetSource::Display => format!("the {budget} of the display"),
            _ => format!("{budget}, 60 frames a second"),
        };
        let at = match by {
            By::Work => " in the work",
            By::Raster => " in the raster",
            By::Gpu => " on the GPU",
            _ => "",
        };
        let (late, frames) = (late.count(), frames.len());
        format!("{late} of {frames} frames took longer{at} than {whose}")
    }

    /// The rows of `frames`: each with what the stage it is listed by spent the most time on.
    fn slowest(&self, frames: Rc<[Slow]>) -> BoxedView {
        let most_us = frames.first().map_or(0.0, |frame| frame.took_us);
        let (budget_us, _) = self.sheet.read.budget_us();
        let view = self.clone();
        let count = frames.len();
        let row = move |at: usize| {
            let frame = *frames.get(at)?;
            let (segment, why) = view.extent.why(frame)?;
            let (_, longest_us) = frame.stages.longest();
            let (name, created_at) = view.named(&why);
            let mut note = format!("{name}, {}", told_time(why.own_us));
            if let Some(created_at) = created_at {
                let _ = write!(note, ", {created_at}");
            }
            let is_late = longest_us > budget_us;
            if is_late {
                let _ = write!(note, "; {} late", told_time(longest_us - budget_us));
            }
            // A stage that nothing was told of has no time, not none of it.
            let known = |us: Option<f64>| us.map_or_else(|| "-".to_owned(), told_time);
            let line = Line {
                did: why.did,
                name: match segment.frame {
                    Some(frame) => format!("frame {frame}"),
                    None => format!("segment {}", segment.number),
                },
                note: Some(note),
                numbers: vec![
                    told_time(longest_us),
                    told_time(frame.stages.work_us),
                    known(frame.stages.raster_us),
                    known(frame.stages.gpu_us),
                ],
                part: frame.took_us / most_us,
                is_late,
            };
            Some(view.pressed(at, line, why.longest))
        };
        FocusableSliver::new(SliverFixedExtentList::builder(ROW, count, row)).boxed()
    }

    /// What `heavy` is about, and where a view of it is created.
    fn named(&self, heavy: &Heavy) -> (String, Option<String>) {
        match &heavy.about {
            About::Subject(subject) => (
                short_type_name(self.sheet.name_of(*subject)),
                self.sheet.created_at(*subject).map(str::to_owned),
            ),
            About::Step(name) => (name.to_string(), None),
        }
    }

    /// The rows of `calls`.
    fn calls(&self, calls: Rc<Calls>) -> BoxedView {
        let most_us = calls.longest_us();
        let (of_row, of_name) = (Rc::clone(&calls), Rc::clone(&calls));
        let (of_mark, extent, chosen) = (Rc::clone(&calls), self.extent.clone(), self.chosen);
        let openings = self.table_view_state.openings.clone();
        let (view, named) = (self.clone(), self.sheet.clone());
        let row = move |row: &TreeRow<Way>| {
            let Some(node) = of_row.node(row.node) else {
                return SizedBox::shrink().boxed();
            };
            let line = Line {
                did: Did::Work(node.kind),
                name: short_type_name(view.sheet.name_of(node.subject)),
                note: view.sheet.created_at(node.subject).map(str::to_owned),
                numbers: vec![
                    node.times.to_string(),
                    told_time(node.own_us),
                    told_time(node.spent_us),
                ],
                part: node.spent_us / most_us,
                is_late: false,
            };
            let opens = row
                .has_children
                .then(|| (row.is_expanded, row.controller.clone(), row.node));
            Row::new((
                Opener {
                    opens,
                    chain: of_row.chain(row.node),
                },
                Expanded::new(view.pressed(row.node, line, view.extent.mark_of(node.longest))),
            ))
            .cross_axis_alignment(CrossAxisAlignment::Stretch)
            .boxed()
        };
        let tree = TreeSliver::new(calls, TreeRowExtent::fixed(ROW), row)
            .controller(openings)
            .duration(Duration::ZERO)
            .selected(move |way| {
                let longest = of_mark.node(*way).map(|node| extent.mark_of(node.longest));
                longest.is_some() && longest == chosen
            })
            .row_label(move |way| {
                of_name.node(*way).map_or_default(|node| {
                    let name = short_type_name(named.name_of(node.subject));
                    format!("{} {name}, {}", node.kind.name(), told_time(node.spent_us))
                })
            });
        FocusableSliver::new(tree).boxed()
    }
}

impl Ledger {
    /// `line` as a row that chooses `mark` on the chart.
    fn pressed(&self, row: impl std::fmt::Display, line: Line, mark: Mark) -> BoxedView {
        let hands = self.hands.clone();
        LedgerRow {
            line,
            identifier: format!("row-{row}").into(),
            is_chosen: self.chosen == Some(mark),
            choose: Rc::new(move |ctx| hands.choose(ctx, mark)),
        }
        .boxed()
    }
}

/// What a row says.
#[derive(Debug, Clone, PartialEq)]
struct Line {
    did: Did,
    name: String,
    /// What is written after the name: where the view was created, or the frame.
    note: Option<String>,
    numbers: Vec<String>,
    /// How long it took beside the longest row, from 0 to 1.
    part: f64,
    /// Whether its first number is past what a frame may take.
    is_late: bool,
}

/// What a row that is pressed does.
type Choose = Rc<dyn Fn(&mut EventContext<'_>) -> Result<(), SignalError>>;

/// One row of a table.
#[derive(Clone, StatelessView)]
#[view(always_rebuild)]
struct LedgerRow {
    line: Line,
    identifier: Arc<str>,
    is_chosen: bool,
    choose: Choose,
}

impl StatelessView for LedgerRow {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        let colors = Theme::of(ctx).color_scheme;
        let ink = Inks::of(&colors).of_did(self.line.did);
        let (ground, text) = if self.is_chosen {
            (colors.secondary_container, colors.on_secondary_container)
        } else {
            (Color::TRANSPARENT, colors.on_surface)
        };
        let style = |color| {
            TextStyle::new()
                .with_font_size(skin::NOTE)
                .with_color(color)
        };
        let mut name = TextSpan::styled(self.line.name.as_str(), style(text));
        if let Some(note) = &self.line.note {
            name = name.with_child(TextSpan::styled(
                format!("  {note}"),
                style(colors.on_surface_variant),
            ));
        }
        let name = Text::rich(name)
            .max_lines(1)
            .overflow(TextOverflow::Ellipsis);
        let part = FractionallySizedBox::new()
            .width_factor(if self.line.part.is_finite() {
                self.line.part.clamp(0.0, 1.0)
            } else {
                0.0
            })
            .alignment(Alignment::CENTER_LEFT)
            .child(SizedBox::height(6.0).child(ColoredBox::new(ink)));
        let mut cells: Vec<BoxedView> = vec![
            ColoredBox::new(ink).child(SizedBox::square(8.0)).boxed(),
            SizedBox::width(8.0).boxed(),
            SizedBox::width(KIND)
                .child(line(self.line.did.name(), colors.on_surface_variant))
                .boxed(),
            Expanded::new(name).boxed(),
            SizedBox::width(PART).child(part).boxed(),
        ];
        for (at, number) in self.line.numbers.iter().enumerate() {
            let ink = if at == 0 && self.line.is_late {
                colors.error
            } else {
                text
            };
            let number = Align::new(Alignment::CENTER_RIGHT).child(line(number.as_str(), ink));
            cells.push(SizedBox::width(NUMBER).child(number).boxed());
        }
        let choose = Rc::clone(&self.choose);
        let button = RawButton::new(
            Padding::symmetric(12.0, 0.0)
                .child(Row::new(cells).cross_axis_alignment(CrossAxisAlignment::Center)),
        )
        .identifier(Arc::clone(&self.identifier))
        .on_pressed(move |ctx| choose(ctx));
        // The colour of the chosen row is said too.
        MergeSemantics::new().child(
            Semantics::new()
                .toggled(Toggled::from_bool(self.is_chosen))
                .child(ColoredBox::new(ground).child(button)),
        )
    }
}

/// What stands before a row of the tree of calls and opens it.
#[derive(Clone, PartialEq, StatelessView)]
struct Opener {
    /// Whether the row is open, and what opens and closes it; `None` where nothing is under it.
    opens: Option<(bool, TreeSliverController<Way>, Way)>,
    chain: Chain,
}

impl StatelessView for Opener {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        let colors = Theme::of(ctx).color_scheme;
        let drawn = CustomPaint::new().painter(Marker {
            is_open: self.opens.as_ref().map(|(is_open, ..)| *is_open),
            chain: self.chain,
            color: colors.on_surface_variant,
            line: colors.outline_variant,
        });
        SizedBox::new(MARKER, ROW).child(match self.opens.clone() {
            None => drawn.boxed(),
            // For a pointer alone: the row says itself whether it is open, and the arrow keys open it.
            Some((_, openings, way)) => {
                let toggle = GestureDetector::new().on_tap(move |_ctx| {
                    // Refused once the tree is gone, and its rows with it.
                    let _ = openings.toggle(&way);
                });
                ExcludeSemantics::new().child(toggle.child(drawn)).boxed()
            }
        })
    }
}
