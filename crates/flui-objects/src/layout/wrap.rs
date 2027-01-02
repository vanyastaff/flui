//! [`RenderWrap`] lays its children out in runs, and begins another where the next child has no
//! room in the last.
//!
//! # A wrap that stops
//!
//! With a highest number of runs the children after the last are hidden: laid out, and neither
//! painted, hit nor told to assistive technology. With an indicator the last child is the overflow
//! indicator, which is in no run while everything fits, and is hidden then. Where children are left
//! over it ends the last run, which gives up as many as the indicator needs, by the rule of
//! [`leading_run`].
//!
//! The indicator is built with the number of hidden children, so its width may change that number
//! again. The room held for it therefore only grows while nothing else changes, which ends the
//! exchange: [`ReservedSpace`] is that room with what it was taken for, and what the node remembers
//! from frame to frame. An indicator told its count ([`RenderWrap::with_indicator_count`]) keeps a
//! width for each count, so that one that resizes at a count moves that width alone, and one that
//! was replaced gives up the room of the old.

use std::num::NonZeroUsize;

use flui_foundation::TextDirection;
use flui_foundation::geometry::{Axis, Offset, PRECISION_ERROR_TOLERANCE, Size};
use flui_foundation::inspect::{Fields, Inspect, Unit};
use flui_painting::paint::Clip;
use flui_rendering::RenderResult;
use flui_rendering::layout::{
    BoxLayout, End, Hooks, Kept, KidsOf, Laid, LayoutContext, Limit, Line, Many, Render,
    RenderConfig, Room, Runs,
};
use flui_rendering::parent_data::BoxParentData;
use flui_rendering::protocol::BoxProtocol;
use smallvec::SmallVec;

use super::gap::gap;
use super::leading_run::leading_run;
pub use super::wrap_alignment::{WrapAlignment, WrapCrossAlignment};
use super::wrap_split::WrapSplit;
use crate::VerticalDirection;
use crate::proxy::clip::behavior_change;
use crate::shown::clip_to_box;

/// How many children, and how many runs, are laid out without an allocation.
const INLINE: usize = 16;
const INLINE_RUNS: usize = 8;

/// Lays its children out one after another along an axis, and begins another run beside the last one
/// where the next child has no room in it.
///
/// Each child takes the size it wants, at the most the length of a run. [`WrapAlignment::Start`] is
/// where the text begins along the horizontal axis, and the edge the vertical direction starts from
/// along the vertical one.
///
/// ```
/// use flui_foundation::geometry::{Offset, Size};
/// use flui_objects::{RenderColoredBox, RenderWrap};
/// use flui_rendering::constraints::BoxConstraints;
/// use flui_rendering::layout::Mounted;
/// use flui_rendering::testing::{Probe, RenderTester, box_node};
///
/// let run = RenderTester::mount(
///     box_node(Mounted::new(RenderWrap::new().with_run_spacing(5.0)))
///         .child(box_node(RenderColoredBox::red(60.0, 20.0)))
///         .child(box_node(RenderColoredBox::blue(60.0, 20.0)).label("second")),
/// )
/// .with_constraints(BoxConstraints::loose(Size::new(100.0, 200.0)))
/// .run_frame();
/// assert_eq!(run.offset(run.id("second")), Offset::new(0.0, 25.0));
/// ```
#[derive(Debug, Clone, RenderConfig)]
#[remembers(IndicatorRoom)]
pub struct RenderWrap {
    #[affects(layout)]
    direction: Axis,
    #[affects(layout)]
    alignment: WrapAlignment,
    #[affects(layout)]
    spacing: f64,
    #[affects(layout)]
    run_alignment: WrapAlignment,
    #[affects(layout)]
    run_spacing: f64,
    #[affects(layout)]
    cross_axis_alignment: WrapCrossAlignment,
    #[affects(layout)]
    text_direction: TextDirection,
    #[affects(layout)]
    vertical_direction: VerticalDirection,
    #[affects(layout)]
    max_runs: Option<NonZeroUsize>,
    /// Whether the last child is the indicator.
    #[affects(layout)]
    indicator: bool,
    /// The number of hidden children the indicator was built with.
    #[affects(layout)]
    indicator_count: Option<usize>,
    /// Who is told how many children are shown and hidden.
    #[affects(layout)]
    split: Option<WrapSplit>,
    #[affects(by = behavior_change)]
    clip_behavior: Clip,
}

impl RenderWrap {
    /// A wrap of horizontal runs from the start, without spacing.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            direction: Axis::Horizontal,
            alignment: WrapAlignment::Start,
            spacing: 0.0,
            run_alignment: WrapAlignment::Start,
            run_spacing: 0.0,
            cross_axis_alignment: WrapCrossAlignment::Start,
            text_direction: TextDirection::Ltr,
            vertical_direction: VerticalDirection::Down,
            max_runs: None,
            indicator: false,
            indicator_count: None,
            split: None,
            clip_behavior: Clip::None,
        }
    }

    /// The same wrap, with runs along `direction`.
    #[must_use]
    pub const fn with_direction(mut self, direction: Axis) -> Self {
        self.direction = direction;
        self
    }

    /// The same wrap, with the room a run leaves shared by `alignment`.
    #[must_use]
    pub const fn with_alignment(mut self, alignment: WrapAlignment) -> Self {
        self.alignment = alignment;
        self
    }

    /// The same wrap, with `spacing` between a child and the next of its run. One that is negative or
    /// not finite is none.
    #[must_use]
    pub fn with_spacing(mut self, spacing: f64) -> Self {
        self.spacing = gap(spacing);
        self
    }

    /// The same wrap, with the room the runs leave shared by `alignment`.
    #[must_use]
    pub const fn with_run_alignment(mut self, alignment: WrapAlignment) -> Self {
        self.run_alignment = alignment;
        self
    }

    /// The same wrap, with `spacing` between a run and the next. One that is negative or not finite
    /// is none.
    #[must_use]
    pub fn with_run_spacing(mut self, spacing: f64) -> Self {
        self.run_spacing = gap(spacing);
        self
    }

    /// The same wrap, with each child put across its run by `alignment`.
    #[must_use]
    pub const fn with_cross_axis_alignment(mut self, alignment: WrapCrossAlignment) -> Self {
        self.cross_axis_alignment = alignment;
        self
    }

    /// The same wrap in text of `direction`: the horizontal axis begins at the right in text that is
    /// read from there.
    #[must_use]
    pub const fn with_text_direction(mut self, direction: TextDirection) -> Self {
        self.text_direction = direction;
        self
    }

    /// The same wrap, with the vertical axis begun at the edge `direction` starts from.
    #[must_use]
    pub const fn with_vertical_direction(mut self, direction: VerticalDirection) -> Self {
        self.vertical_direction = direction;
        self
    }

    /// The same wrap, with at most `max_runs` runs. The children after them are hidden.
    #[must_use]
    pub const fn with_max_runs(mut self, max_runs: Option<NonZeroUsize>) -> Self {
        self.max_runs = max_runs;
        self
    }

    /// The same wrap, whose last child is the overflow indicator or one like the others. An indicator
    /// ends the last run while children are left over, and is hidden otherwise.
    #[must_use]
    pub const fn with_indicator(mut self, indicator: bool) -> Self {
        self.indicator = indicator;
        self
    }

    /// The same wrap, told that its indicator was built with `count` hidden children. Zero is the count
    /// before the first layout, whose width is not kept.
    #[must_use]
    pub const fn with_indicator_count(mut self, count: usize) -> Self {
        self.indicator_count = Some(count);
        self
    }

    /// The same wrap, which tells `split` how many children it shows and hides.
    #[must_use]
    pub fn with_split(mut self, split: WrapSplit) -> Self {
        self.split = Some(split);
        self
    }

    /// The same wrap, cut to its box by `behavior` while a child leaves it.
    #[must_use]
    pub const fn with_clip_behavior(mut self, behavior: Clip) -> Self {
        self.clip_behavior = behavior;
        self
    }

    /// The most runs there may be.
    #[must_use]
    pub const fn max_runs(&self) -> Option<NonZeroUsize> {
        self.max_runs
    }

    /// How a child that leaves the box is cut.
    #[must_use]
    pub const fn clip_behavior(&self) -> Clip {
        self.clip_behavior
    }

    /// Whether `axis` begins at its far edge, the right or the bottom one.
    fn begins_at_far_edge(&self, axis: Axis) -> bool {
        match axis {
            Axis::Horizontal => self.text_direction.is_rtl(),
            Axis::Vertical => self.vertical_direction == VerticalDirection::Up,
        }
    }

    /// The length of a run of `length` with a child of `next` after it, or `None` where that passes
    /// `most`.
    fn grown(&self, length: f64, next: f64, most: f64) -> Option<f64> {
        let grown = length + next + self.spacing;
        (grown - most <= PRECISION_ERROR_TOLERANCE).then_some(grown)
    }

    /// The run of the children in `seats` from slot `first` on.
    fn run_of(&self, seats: &[Option<Laid<'_>>], first: usize) -> Run {
        let mut run = Run {
            first,
            count: 0,
            length: 0.0,
            depth: 0.0,
        };
        for child in seats[first..].iter().flatten() {
            let along = self.direction.select_size(child.size());
            run.length = if run.count == 0 {
                along
            } else {
                run.length + along + self.spacing
            };
            run.take(self.direction.opposite().select_size(child.size()));
        }
        run
    }

    /// Ends the last run with `indicator`, by the room `held` before for it. Answers the room it holds now.
    fn end_with<'p>(
        &self,
        indicator: Laid<'p>,
        past: &Laid<'p>,
        most: f64,
        children: usize,
        held: Option<&ReservedSpace>,
        (seats, last): (&mut Seats<'p>, &mut Run),
    ) -> ReservedSpace {
        let along = |child: &Laid<'_>| self.direction.select_size(child.size());
        let own = along(&indicator);
        let mut now = ReservedSpace {
            most,
            direction: self.direction,
            spacing: self.spacing,
            max_runs: self.max_runs,
            children,
            read: seats
                .iter()
                .flatten()
                .chain(std::iter::once(past))
                .map(along)
                .collect(),
            by_count: Vec::new(),
            room: own,
        };
        if let Some(held) = held.filter(|held| held.is_for_the_same(&now)) {
            now.by_count.clone_from(&held.by_count);
            if self.indicator_count.is_none() {
                now.room = now.room.max(held.room);
            }
        }
        if let Some(count) = self.indicator_count {
            now.by_count.retain(|&(built_with, _)| built_with != count);
            now.room = now
                .by_count
                .iter()
                .fold(own, |room, &(_, width)| room.max(width));
            if (1..=children).contains(&count) {
                now.by_count.push((count, own));
            }
        }
        let kept = leading_run(&now.read[last.first..], self.spacing, most, now.room);
        seats.truncate(last.first + kept);
        seats.push(Some(indicator));
        *last = self.run_of(seats, last.first);
        now
    }

    /// Puts the children of `runs` into a box of `size`.
    fn place(&self, seats: &mut Seats<'_>, runs: &[Run], size: Size) {
        let (main, cross) = (self.direction, self.direction.opposite());
        let from_far = (
            self.begins_at_far_edge(main),
            self.begins_at_far_edge(cross),
        );
        let free = cross.select_size(size) - self.depth_of(runs);
        let (mut across, between_runs) =
            self.run_alignment
                .share(free.max(0.0), self.run_spacing, runs.len(), from_far.1);
        for position in 0..runs.len() {
            // Runs and children are put from the near edge on, the last one first where an axis begins at
            // the far one.
            let run = &runs[if from_far.1 {
                runs.len() - 1 - position
            } else {
                position
            }];
            let free = main.select_size(size) - run.length;
            let (mut along, between) =
                self.alignment
                    .share(free.max(0.0), self.spacing, run.count, from_far.0);
            for position in 0..run.count {
                let slot = run.first
                    + if from_far.0 {
                        run.count - 1 - position
                    } else {
                        position
                    };
                let Some(child) = seats[slot].take() else {
                    continue;
                };
                let own = child.size();
                let left = run.depth - cross.select_size(own);
                let at = across
                    + match self.cross_axis_alignment {
                        WrapCrossAlignment::Center => left / 2.0,
                        WrapCrossAlignment::Start if from_far.1 => left,
                        WrapCrossAlignment::End if !from_far.1 => left,
                        WrapCrossAlignment::Start | WrapCrossAlignment::End => 0.0,
                    };
                child.place(match main {
                    Axis::Horizontal => Offset::new(along, at),
                    Axis::Vertical => Offset::new(at, along),
                });
                along += main.select_size(own) + between;
            }
            across += run.depth + between_runs;
        }
    }

    /// How deep `runs` are together, with the spacing between them.
    fn depth_of(&self, runs: &[Run]) -> f64 {
        runs.iter().map(|run| run.depth).sum::<f64>()
            + self.run_spacing * runs.len().saturating_sub(1) as f64
    }
}

impl Default for RenderWrap {
    fn default() -> Self {
        Self::new()
    }
}

/// The children laid out so far, by slot: those of the runs in their order. One that is placed leaves
/// its seat.
type Seats<'p> = SmallVec<[Option<Laid<'p>>; INLINE]>;

/// Children one after another, from slot `first` on.
#[derive(Debug)]
struct Run {
    first: usize,
    count: usize,
    /// Along the run, with the spacing between the children.
    length: f64,
    /// Across it: that of its deepest child.
    depth: f64,
}

impl Run {
    fn take(&mut self, depth: f64) {
        self.count += 1;
        self.depth = self.depth.max(depth);
    }
}

/// What a wrap remembers from frame to frame: the room of its indicator, while it shows one.
#[derive(Debug, Default, PartialEq)]
pub struct IndicatorRoom(Option<ReservedSpace>);

/// The room held for the indicator, and what it was taken for.
#[derive(Debug, PartialEq)]
struct ReservedSpace {
    /// The most a run may take.
    most: f64,
    direction: Axis,
    spacing: f64,
    max_runs: Option<NonZeroUsize>,
    /// How many children there are beside the indicator.
    children: usize,
    /// The lengths of the children the runs read: up to the first one past them.
    read: Vec<f64>,
    /// The width of the indicator last built with each count of hidden children.
    by_count: Vec<(usize, f64)>,
    room: f64,
}

impl ReservedSpace {
    /// Whether the two differ in the indicator alone.
    fn is_for_the_same(&self, other: &Self) -> bool {
        self.most == other.most
            && self.direction == other.direction
            && self.spacing == other.spacing
            && self.max_runs == other.max_runs
            && self.children == other.children
            && self.read == other.read
    }
}

impl Inspect for IndicatorRoom {
    fn kind(&self) -> &'static str {
        "IndicatorRoom"
    }

    fn inspect(&self, out: &mut Fields<'_>) {
        if let Some(held) = &self.0 {
            out.field("indicator_room", &held.room)
                .unit(Unit::LogicalPx);
        }
    }
}

impl Inspect for RenderWrap {
    fn kind(&self) -> &'static str {
        "RenderWrap"
    }

    fn inspect(&self, out: &mut Fields<'_>) {
        out.field("direction", &self.direction);
        out.field("alignment", &self.alignment);
        out.field("spacing", &self.spacing)
            .unit(Unit::LogicalPx)
            .default(&0.0_f64);
        out.field("run_alignment", &self.run_alignment);
        out.field("run_spacing", &self.run_spacing)
            .unit(Unit::LogicalPx)
            .default(&0.0_f64);
        out.field("cross_axis_alignment", &self.cross_axis_alignment);
        out.field("text_direction", &self.text_direction);
        out.field("vertical_direction", &self.vertical_direction)
            .default(&VerticalDirection::Down);
        out.field("max_runs", &self.max_runs.map(NonZeroUsize::get))
            .default(&None::<usize>);
        out.field("indicator", &self.indicator).default(&false);
        out.field("clip_behavior", &self.clip_behavior);
    }
}

impl Render for RenderWrap {
    type Children = Many<BoxProtocol, BoxParentData, Kept>;
    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE
        .clip(|shown| clip_to_box(shown.size, shown.node.clip_behavior, shown.overflows()))
        .inspect(|shown, out| {
            out.field("has_visual_overflow", &shown.overflows());
        })
        .line(|_, _| Line::Highest)
        .in_runs(|shown| {
            let wrap = shown.node;
            Some(Runs {
                along: wrap.direction,
                children_from_far: wrap.begins_at_far_edge(wrap.direction),
                runs_from_far: wrap.begins_at_far_edge(wrap.direction.opposite()),
            })
        })
        .holds_children();
}

impl BoxLayout for RenderWrap {
    fn layout(
        &self,
        room: Room,
        mut children: KidsOf<'_, Self>,
        cx: &mut LayoutContext<'_, Self>,
    ) -> RenderResult<Size> {
        let (main, cross) = (self.direction, self.direction.opposite());
        // The most a run may take. The content is narrowest with one child to a run and longest with
        // them all in one, and stops nowhere.
        let (most, max_runs) = match room.limit(main) {
            Limit::At(most) => (most, self.max_runs),
            Limit::Open => (f64::INFINITY, self.max_runs),
            Limit::Content(End::Most) => (f64::INFINITY, None),
            Limit::Content(End::Least) => (f64::NEG_INFINITY, None),
        };
        // How deep the runs are is a matter of the size each child takes, so no child is asked about its
        // content across them.
        let own_room = room.loosen().give(cross, 0.0..=f64::INFINITY);

        let indicator = if self.indicator {
            children.next_back()
        } else {
            None
        };
        let count = children.len();
        let mut seats: Seats<'_> = SmallVec::with_capacity(count + usize::from(self.indicator));
        let mut runs: SmallVec<[Run; INLINE_RUNS]> = SmallVec::new();
        let mut past = None;
        let mut is_sound = true;
        for child in children.by_ref() {
            let child = child.layout(own_room)?;
            is_sound &= child.is_sound();
            let along = main.select_size(child.size());
            let depth = cross.select_size(child.size());
            let grown = runs
                .last()
                .and_then(|run| self.grown(run.length, along, most));
            if let (Some(run), Some(grown)) = (runs.last_mut(), grown) {
                run.length = grown;
                run.take(depth);
            } else if max_runs.is_some_and(|max_runs| runs.len() == max_runs.get()) {
                past = Some(child);
                break;
            } else {
                runs.push(Run {
                    first: seats.len(),
                    count: 1,
                    length: along,
                    depth,
                });
            }
            seats.push(Some(child));
        }

        let mut held = None;
        let mut shown = seats.len();
        match (past, indicator) {
            (Some(past), Some(indicator)) => {
                let indicator = indicator.layout(own_room)?;
                is_sound &= indicator.is_sound();
                if let Some(last) = runs.last_mut() {
                    let before = cx.memory().0.as_ref();
                    let ended = (&mut seats, last);
                    held = Some(self.end_with(indicator, &past, most, count, before, ended));
                    shown = seats.len() - 1;
                }
            }
            (None, Some(indicator)) => indicator.prepare(own_room)?,
            (_, None) => {}
        }
        for child in children {
            child.prepare(own_room)?;
        }
        // A size that stands in for that of a failed child says nothing of the children: the room and
        // the split stay as they were.
        if is_sound {
            cx.remember_settled(IndicatorRoom(held));
            if let Some(split) = &self.split {
                cx.propose(split.record(), (shown, count - shown))?;
            }
        }

        let length = runs.iter().map(|run| run.length).fold(0.0, f64::max);
        let size = room.clamp(main.make_size_with_cross(length, self.depth_of(&runs)));
        self.place(&mut seats, &runs, size);
        Ok(size)
    }
}
