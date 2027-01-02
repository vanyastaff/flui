//! What the segments on the chart did, as tables: the heaviest pieces of work, the tree of what held
//! what, and every single one.

use std::rc::Rc;
use std::sync::Arc;

use flui::widgets::TreeNodeSource;
use flui_driver::protocol::timeline::WorkKind;
use flui_driver::time_line::{Bar, Breakdown, CallNode, CallTree, Lane, Longest, Segment, Stages};
use rustc_hash::FxHashMap;

use crate::outline::Chain;
use crate::work::{Mark, MarkTarget, Sheet, Take, VisiblePart, did_work, told_time};

/// What a column of a table tells, which is what its rows can be sorted by.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Column {
    Began,
    Times,
    Own,
    Total,
    /// The stage of a frame that took the longest.
    Longest,
    Work,
    Raster,
    Gpu,
}

impl Column {
    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::Began => "Began",
            Self::Times => "Times",
            Self::Own => "Own",
            Self::Total => "Total",
            Self::Longest => "Longest",
            Self::Work => "Work",
            Self::Raster => "Raster",
            Self::Gpu => "GPU",
        }
    }
}

/// The segments a chart shows, which its tables are of.
#[derive(Debug, Clone)]
pub(crate) struct Extent {
    pub(crate) take: Take,
    /// Oldest first.
    pub(crate) segments: Rc<[Arc<Segment>]>,
}

/// Two are equal when nothing more was learned of the same segments.
impl PartialEq for Extent {
    fn eq(&self, other: &Self) -> bool {
        self.take == other.take
            && self.segments.len() == other.segments.len()
            && (self.segments.iter())
                .zip(other.segments.iter())
                .all(|(one, other)| Arc::ptr_eq(one, other))
    }
}

impl Extent {
    /// The segments of `sheet` that did something and are most of them on a chart `width` wide that
    /// shows `visible_part`, or fill most of it: a frame that shows no more than its edge beside
    /// another is not told with it. Where there are only edges, the one with the most of it on the
    /// chart.
    pub(crate) fn of(sheet: &Sheet, visible_part: &VisiblePart, width: f64) -> Self {
        let (from, to) = (visible_part.from_us, visible_part.us_at(width));
        let mut segments = Vec::new();
        let mut edge: Option<(f64, &Arc<Segment>)> = None;
        for segment in sheet.between(from, to) {
            let (began, ended) = worked_from_to(segment);
            let seen = ended.min(to) - began.max(from);
            if seen <= 0.0 || !did_work(segment) {
                continue;
            }
            if seen * 2.0 >= (ended - began).min(to - from) {
                segments.push(Arc::clone(segment));
            } else if edge.is_none_or(|(most, _)| seen > most) {
                edge = Some((seen, segment));
            }
        }
        if segments.is_empty() {
            segments.extend(edge.map(|(_, segment)| Arc::clone(segment)));
        }
        Self {
            take: sheet.take,
            segments: segments.into(),
        }
    }

    /// Which frames these are and how long they worked.
    pub(crate) fn told(&self) -> String {
        let frames = |segment: &Arc<Segment>| segment.frame;
        let first = self.segments.iter().find_map(frames);
        let last = self.segments.iter().rev().find_map(frames);
        let which = match (self.segments.len(), first, last) {
            (0, ..) => return "No work on the chart".to_owned(),
            (1, Some(frame), _) => format!("Frame {frame}"),
            (1, ..) => "One segment".to_owned(),
            (count, Some(first), Some(last)) if first != last => {
                format!("{count} segments, frames {first} to {last}")
            }
            (count, ..) => format!("{count} segments"),
        };
        format!("{which}: {} of work", told_time(self.spent_us()))
    }

    /// How long these worked.
    pub(crate) fn spent_us(&self) -> f64 {
        self.segments.iter().map(|segment| spent_by(segment)).sum()
    }

    /// The bar `longest` names.
    pub(crate) fn mark_of(&self, longest: Longest) -> Mark {
        Mark {
            take: self.take,
            what: MarkTarget::Bar {
                segment: longest.segment,
                bar: longest.bar,
            },
        }
    }

    /// `event` as a bar of the chart.
    pub(crate) fn mark_of_event(&self, event: Event) -> Option<Mark> {
        Some(Mark {
            take: self.take,
            what: MarkTarget::Bar {
                segment: self.segments.get(event.segment as usize)?.number,
                bar: event.bar as usize,
            },
        })
    }

    /// Every piece of work of these, in the order they began.
    pub(crate) fn events(&self) -> Vec<Event> {
        let segments = self.segments.iter().enumerate();
        segments
            .flat_map(|(at, segment)| {
                segment.in_order().into_iter().map(move |placed_bar| Event {
                    segment: at as u32,
                    bar: placed_bar.bar as u32,
                    own_us: placed_bar.own_us as f32,
                })
            })
            .collect()
    }

    /// The segment and the bar of `event`.
    pub(crate) fn bar_of(&self, event: Event) -> Option<(&Arc<Segment>, &Bar)> {
        let segment = self.segments.get(event.segment as usize)?;
        Some((segment, segment.bars.get(event.bar as usize)?))
    }
}

/// How long `segment` took, or what is known of it until its end is told.
fn spent_by(segment: &Segment) -> f64 {
    let whole = |bar: &&Bar| bar.kind == WorkKind::Phase;
    if let Some(whole) = segment.bars.iter().rev().find(whole) {
        return whole.spent_us;
    }
    let outer = segment.bars.iter().filter(|bar| bar.depth == 0);
    outer.map(|bar| bar.spent_us).sum()
}

/// One piece of work of an [`Extent`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Event {
    /// Its segment's place in the extent.
    segment: u32,
    /// Its place among the bars of the segment.
    bar: u32,
    pub(crate) own_us: f32,
}

/// What a row of the heaviest is about: a kind of the owners' work, or a step of the engine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Did {
    Work(WorkKind),
    Step(Lane),
}

impl Did {
    /// What of the engine did it; `None` for the owners.
    pub(crate) const fn lane(self) -> Option<Lane> {
        match self {
            Self::Work(_) => None,
            Self::Step(lane) => Some(lane),
        }
    }

    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::Work(kind) => kind.name(),
            Self::Step(Lane::Gpu) => "GPU",
            Self::Step(_) => "raster",
        }
    }
}

/// One row of the heaviest.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Heavy {
    pub(crate) did: Did,
    pub(crate) about: About,
    pub(crate) times: u32,
    pub(crate) own_us: f64,
    pub(crate) spent_us: f64,
    /// The one that took the longest.
    pub(crate) longest: Mark,
}

/// What a row of the heaviest names.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum About {
    /// A view or a render object, by the number the recording knows it by.
    Subject(u64),
    /// A step of the raster or a pass of the GPU, by its label.
    Step(Arc<str>),
}

/// The owners' work and the engine's that `spent` adds up over `extent`, in the order of `column`,
/// the most first.
pub(crate) fn heaviest(spent: &Breakdown, extent: &Extent, column: Column) -> Vec<Heavy> {
    let work = spent.shares.iter().map(|share| Heavy {
        did: Did::Work(share.kind),
        about: About::Subject(share.subject),
        times: share.times,
        own_us: share.own_us,
        spent_us: share.spent_us,
        longest: extent.mark_of(share.longest),
    });
    let steps = spent.steps.iter().map(|step| Heavy {
        did: Did::Step(step.lane),
        about: About::Step(Arc::clone(&step.name)),
        times: step.times,
        own_us: step.spent_us,
        spent_us: step.spent_us,
        longest: Mark {
            take: extent.take,
            what: MarkTarget::Step {
                segment: step.longest.segment,
                lane: step.lane,
                step: step.longest.step,
            },
        },
    });
    let of = |heavy: &Heavy| match column {
        Column::Own => heavy.own_us,
        Column::Total => heavy.spent_us,
        _ => f64::from(heavy.times),
    };
    let mut heaviest: Vec<Heavy> = work.chain(steps).collect();
    heaviest.sort_by(|one, other| of(other).total_cmp(&of(one)));
    heaviest
}

/// Puts `events` of `extent` in the order of `column`: the first first, or the longest first.
pub(crate) fn sort_events(events: &mut [Event], extent: &Extent, column: Column) {
    match column {
        Column::Own => events.sort_by(|one, other| other.own_us.total_cmp(&one.own_us)),
        Column::Total => {
            let spent = |event: &Event| extent.bar_of(*event).map_or(0.0, |(_, bar)| bar.spent_us);
            events.sort_by(|one, other| spent(other).total_cmp(&spent(one)));
        }
        _ => {}
    }
}

/// A frame of an [`Extent`], and how long the stage of it that is looked at took.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Slow {
    /// Its segment's place in the extent.
    segment: u32,
    pub(crate) stages: Stages,
    /// A lane of the engine; `None` for the work of the owners.
    lane: Option<Lane>,
    pub(crate) took_us: f64,
}

/// The frames of `extent` that are known to their end, the one whose stage of `column` took the
/// longest first; one nothing was told of that stage of is left out. What presented nothing is no
/// frame.
pub(crate) fn slowest(extent: &Extent, column: Column) -> Vec<Slow> {
    let segments = extent.segments.iter().enumerate();
    let frames = segments.filter(|(_, segment)| segment.is_whole && segment.epoch.is_some());
    let mut frames: Vec<Slow> = frames
        .filter_map(|(at, segment)| {
            let stages = segment.stages();
            let (lane, took_us) = match column {
                Column::Work => (None, stages.work_us),
                Column::Raster => (Some(Lane::Raster), stages.raster_us?),
                Column::Gpu => (Some(Lane::Gpu), stages.gpu_us?),
                _ => stages.longest(),
            };
            Some(Slow {
                segment: at as u32,
                stages,
                lane,
                took_us,
            })
        })
        .collect();
    // Of frames alike the earliest stays first.
    frames.sort_by(|one, other| other.took_us.total_cmp(&one.took_us));
    frames
}

impl Extent {
    /// The segment of `frame`, and what the stage that is looked at spent the most time on.
    pub(crate) fn why(&self, frame: Slow) -> Option<(&Arc<Segment>, Heavy)> {
        let segment = self.segments.get(frame.segment as usize)?;
        let mut spent = heaviest(&segment.breakdown(), self, Column::Own).into_iter();
        Some((segment, spent.find(|heavy| heavy.did.lane() == frame.lane)?))
    }
}

/// What tells a node of one tree of calls from the others and names the same one in the next: the
/// way to it from its root, by a number for each way that was met.
pub(crate) type Way = u32;

/// How many ways are remembered: a recording that meets more forgets which were open.
const WAYS: usize = 65_536;

/// The ways that were met in one recording, and which of them were open.
#[derive(Debug, Default)]
pub(crate) struct Ways {
    take: Option<Take>,
    met: FxHashMap<(Option<Way>, WorkKind, u64), Way>,
    /// What a person left open or closed when another table took the place of the tree.
    left: FxHashMap<Way, bool>,
    /// The number of the next way: none is used again, so that a tree never takes a way of one
    /// recording for one of the next.
    next: Way,
}

impl Ways {
    /// The ways of `take`, whose own are kept.
    fn begin(&mut self, take: Take) {
        if self.take != Some(take) || self.met.len() > WAYS {
            self.take = Some(take);
            self.met.clear();
            self.left.clear();
        }
    }

    /// Remembers which rows of `calls` are open, as `is_open` tells of one that is listed.
    pub(crate) fn leave(&mut self, calls: &Calls, is_open: impl Fn(Way) -> bool) {
        let mut listed = calls.roots();
        while let Some(way) = listed.pop() {
            if calls.has_children(&way) {
                let is_open = is_open(way);
                self.left.insert(way, is_open);
                if is_open {
                    listed.extend(calls.children(&way));
                }
            }
        }
    }
}

/// When the work of `segment` began and ended.
fn worked_from_to(segment: &Segment) -> (f64, f64) {
    // The bar of the whole is told last, and is over all the others.
    let whole = (segment.bars.last()).filter(|bar| bar.kind == WorkKind::Phase);
    let bars = whole.map_or(segment.bars.as_slice(), std::slice::from_ref);
    bars.iter()
        .fold((f64::INFINITY, f64::NEG_INFINITY), |span, bar| {
            (span.0.min(bar.began_us as f64), span.1.max(bar.ended_us()))
        })
}

/// The tree of what held what, as its rows are listed.
///
/// A render object holds one other dozens of levels deep before the tree branches, so a node that
/// is the only one its holder holds stands beside it, as in the trees of the window.
#[derive(Debug)]
pub(crate) struct Calls {
    tree: CallTree,
    way_of: Vec<Way>,
    at: FxHashMap<Way, usize>,
    /// For each node, whether it is open as it is first listed: as a person left it, or else on the
    /// heaviest way.
    starts_open: Vec<bool>,
}

impl Calls {
    /// What held what in `extent`; `ways` are those of the trees before it.
    pub(crate) fn of(extent: &Extent, ways: &mut Ways) -> Self {
        ways.begin(extent.take);
        let tree = CallTree::of(extent.segments.iter().map(|segment| &**segment));
        let mut way_of: Vec<Way> = Vec::with_capacity(tree.nodes().len());
        let mut is_heaviest = Vec::with_capacity(tree.nodes().len());
        for (index, node) in tree.nodes().iter().enumerate() {
            let above = node.holder.map(|holder| way_of[holder]);
            let next = &mut ways.next;
            let way = *(ways.met.entry((above, node.kind, node.subject))).or_insert_with(|| {
                *next += 1;
                *next
            });
            way_of.push(way);
            let (beside, is_above) = match node.holder {
                Some(holder) => (tree.nodes()[holder].held.as_slice(), is_heaviest[holder]),
                None => (tree.roots(), true),
            };
            is_heaviest.push(is_above && beside.first() == Some(&index));
        }
        let starts_open = (way_of.iter().zip(&is_heaviest))
            .map(|(way, &is_heaviest)| ways.left.get(way).copied().unwrap_or(is_heaviest));
        let starts_open = starts_open.collect();
        let at = way_of.iter().enumerate().map(|(at, &way)| (way, at));
        Self {
            at: at.collect(),
            tree,
            way_of,
            starts_open,
        }
    }

    /// The node at the end of `way`.
    pub(crate) fn node(&self, way: Way) -> Option<&CallNode> {
        self.tree.nodes().get(*self.at.get(&way)?)
    }

    /// How long the longest node took, with what it held: none took longer than the first root.
    pub(crate) fn longest_us(&self) -> f64 {
        let first = self.tree.roots().first();
        first.map_or(0.0, |&at| self.tree.nodes()[at].spent_us)
    }

    /// Which of its neighbours the node at the end of `way` holds alone or is held alone by.
    pub(crate) fn chain(&self, way: Way) -> Chain {
        let Some(node) = self.node(way) else {
            return Chain::default();
        };
        let holder = node.holder.map(|holder| &self.tree.nodes()[holder]);
        Chain {
            above: holder.is_some_and(|holder| holder.held.len() == 1),
            below: node.held.len() == 1,
        }
    }

    /// The nodes `held` and beside each the ones it leads to with nothing else on the way.
    fn listed(&self, held: &[usize]) -> Vec<Way> {
        let mut listed = Vec::with_capacity(held.len());
        for &first in held {
            let mut next = Some(first);
            while let Some(at) = next {
                listed.push(self.way_of[at]);
                next = match *self.tree.nodes()[at].held {
                    [only] => Some(only),
                    _ => None,
                };
            }
        }
        listed
    }
}

impl TreeNodeSource for Calls {
    type Node = Way;

    fn roots(&self) -> Vec<Way> {
        self.listed(self.tree.roots())
    }

    fn children(&self, way: &Way) -> Vec<Way> {
        match self.node(*way) {
            Some(node) if node.held.len() > 1 => self.listed(&node.held),
            _ => Vec::new(),
        }
    }

    fn has_children(&self, way: &Way) -> bool {
        self.node(*way).is_some_and(|node| node.held.len() > 1)
    }

    fn is_initially_expanded(&self, way: &Way) -> bool {
        self.at.get(way).is_some_and(|&at| self.starts_open[at])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::work::tests::take;
    use flui_driver::time_line::Step;

    fn bar(kind: WorkKind, depth: u8, began_us: u64, spent_us: f64, subject: u64) -> Bar {
        Bar {
            began_us,
            spent_us,
            kind,
            depth,
            subject,
        }
    }

    /// A segment of 1000 from `began_us` on: a layout that held one layout, which held two.
    fn segment(number: u64, began_us: u64) -> Arc<Segment> {
        let layout = |depth, after, spent, subject| {
            bar(WorkKind::Layout, depth, began_us + after, spent, subject)
        };
        Arc::new(Segment {
            number,
            frame: Some(number + 10),
            bars: vec![
                layout(2, 30, 100.0, 3),
                layout(2, 200, 300.0, 4),
                layout(1, 20, 600.0, 2),
                layout(0, 10, 800.0, 1),
                bar(WorkKind::Phase, 0, began_us, 1000.0, 9),
            ],
            ..Segment::default()
        })
    }

    fn extent(segments: Vec<Arc<Segment>>) -> Extent {
        Extent {
            take: take(),
            segments: segments.into(),
        }
    }

    /// The frames before and after the one that fills the chart show their edges and are not told
    /// with it; a chart within one frame is of that frame.
    #[test]
    fn a_table_is_of_the_segments_that_are_most_of_them_on_the_chart() {
        let segments = vec![segment(1, 0), segment(2, 1000), segment(3, 2100)];
        let sheet = Sheet::of_segments(take(), segments);
        let told = |from_us: f64, us_per_px: f64| {
            let visible_part = VisiblePart {
                from_us,
                us_per_px,
                top: 0.0,
            };
            let extent = Extent::of(&sheet, &visible_part, 100.0);
            extent
                .segments
                .iter()
                .map(|it| it.number)
                .collect::<Vec<_>>()
        };
        assert_eq!(told(950.0, 11.0), [2]);
        assert_eq!(told(1400.0, 1.0), [2]);
        assert_eq!(told(400.0, 26.0), [1, 2, 3]);
        assert_eq!(told(1840.0, 4.0), [2], "two edges, and more of the first");
        assert_eq!(told(4000.0, 1.0), [0_u64; 0]);
    }

    /// The one that is held alone stands beside its holder, those of a branch under it, and only the
    /// heaviest way is open.
    #[test]
    fn a_chain_of_calls_stands_on_one_level() {
        let calls = Calls::of(&extent(vec![segment(1, 0)]), &mut Ways::default());
        let subjects = |ways: &[Way]| {
            let subject = |way: &Way| calls.node(*way).expect("a node").subject;
            ways.iter().map(subject).collect::<Vec<_>>()
        };
        let roots = calls.roots();
        assert_eq!(subjects(&roots), [1, 2]);
        assert!(!calls.has_children(&roots[0]) && calls.has_children(&roots[1]));
        let held = calls.children(&roots[1]);
        assert_eq!(subjects(&held), [4, 3], "the longest first");
        let is_open = |way: &Way| calls.is_initially_expanded(way);
        assert_eq!(
            [is_open(&roots[1]), is_open(&held[0]), is_open(&held[1])],
            [true, true, false]
        );
        let chain = |above, below| Chain { above, below };
        assert_eq!(calls.chain(roots[0]), chain(false, true));
        assert_eq!(calls.chain(roots[1]), chain(true, false));
    }

    /// A row that was opened stays open as the chart moves: the same call has the same name in the
    /// tree of other segments, whatever came before it there.
    ///
    /// Red-check: number the ways of each tree anew.
    /// ```diff
    /// src/ledger.rs
    /// -        if self.take != Some(take) || self.met.len() > WAYS {
    /// +        if true {
    /// ```
    #[test]
    fn a_call_keeps_its_name_from_one_extent_to_the_next() {
        let mut ways = Ways::default();
        let one = Calls::of(&extent(vec![segment(1, 0)]), &mut ways);
        let other = Segment {
            number: 2,
            bars: vec![
                bar(WorkKind::Paint, 0, 2000, 5000.0, 7),
                bar(WorkKind::Phase, 0, 2000, 5000.0, 9),
            ],
            ..Segment::default()
        };
        let next = Calls::of(&extent(vec![Arc::new(other), segment(3, 8000)]), &mut ways);
        let named = |calls: &Calls, subject: u64| {
            let mut listed = calls.roots();
            listed.extend(listed.clone().iter().flat_map(|way| calls.children(way)));
            let is_it = |way: &Way| calls.node(*way).is_some_and(|node| node.subject == subject);
            listed.into_iter().find(is_it)
        };
        for subject in 1..=4 {
            assert!(named(&one, subject).is_some());
            assert_eq!(named(&one, subject), named(&next, subject), "{subject}");
        }
    }

    /// What a person closed is closed when they come back to the tree; and a tree of the next
    /// recording has no way of this one, which would open or close it for another call.
    #[test]
    fn a_call_is_as_it_was_left_and_not_in_another_recording() {
        let mut ways = Ways::default();
        let one = Calls::of(&extent(vec![segment(1, 0)]), &mut ways);
        let branch = one.roots()[1];
        assert!(one.is_initially_expanded(&branch));
        ways.leave(&one, |way| way != branch);
        let back = Calls::of(&extent(vec![segment(1, 0)]), &mut ways);
        assert!(!back.is_initially_expanded(&branch));

        let again = Extent {
            take: Take::next(take().stage),
            ..extent(vec![segment(1, 0)])
        };
        let next = Calls::of(&again, &mut ways);
        assert!(next.is_initially_expanded(&next.roots()[1]));
        assert!(back.way_of.iter().all(|&way| next.node(way).is_none()));
    }

    /// Events are told in the order they began, a holder before what it held.
    #[test]
    fn events_stand_in_the_order_they_began() {
        let extent = extent(vec![segment(1, 0), segment(2, 1000)]);
        let mut events = extent.events();
        let subjects = |events: &[Event]| {
            let subject = |event: &Event| extent.bar_of(*event).expect("a bar").1.subject;
            events.iter().map(subject).collect::<Vec<_>>()
        };
        assert_eq!(subjects(&events), [9, 1, 2, 3, 4, 9, 1, 2, 3, 4]);
        sort_events(&mut events, &extent, Column::Own);
        assert_eq!(subjects(&events[..2]), [4, 4]);
        assert_eq!(events[0].own_us, 300.0);
    }

    /// The steps of the raster and the passes of the GPU stand among the owners' work by how long
    /// they took, and each names the longest one there was.
    ///
    /// Red-check:
    /// ```diff
    /// src/ledger.rs
    /// -    let mut heaviest: Vec<Heavy> = work.chain(steps).collect();
    /// +    let mut heaviest: Vec<Heavy> = work.chain(steps.take(0)).collect();
    /// ```
    #[test]
    fn the_engines_steps_stand_among_the_heaviest() {
        let step = |lane, name: &str, spent_us| Step {
            lane,
            set: 0,
            name: name.into(),
            began_us: 0,
            spent_us,
        };
        let with_steps = |number, spent: [u64; 2]| {
            let mut segment = Segment::clone(&segment(number, 1000 * number));
            segment.steps = vec![
                step(Lane::Raster, "draw", spent[0]),
                step(Lane::Gpu, "Shadows", spent[1]),
            ];
            Arc::new(segment)
        };
        let extent = extent(vec![with_steps(1, [40, 500]), with_steps(2, [60, 700])]);
        let segments = extent.segments.iter().map(|segment| &**segment);
        let spent = Breakdown::of(segments);
        let listed = heaviest(&spent, &extent, Column::Own);
        let of_the_engine = |heavy: &&Heavy| heavy.did.lane().is_some();
        let steps: Vec<_> = (listed.iter().filter(of_the_engine))
            .map(|heavy| {
                (
                    heavy.about.clone(),
                    heavy.times,
                    heavy.own_us,
                    heavy.longest.what,
                )
            })
            .collect();
        let longest = |lane, step| MarkTarget::Step {
            segment: 2,
            lane,
            step,
        };
        assert_eq!(
            steps,
            [
                (
                    About::Step("Shadows".into()),
                    2,
                    1200.0,
                    longest(Lane::Gpu, 1)
                ),
                (
                    About::Step("draw".into()),
                    2,
                    100.0,
                    longest(Lane::Raster, 0)
                ),
            ]
        );
        assert_eq!(listed[0].about, steps[0].0, "more than any work");
        let own: Vec<_> = listed.iter().map(|heavy| heavy.own_us).collect();
        assert!(own.is_sorted_by(|one, next| one >= next), "{own:?}");
    }
}
