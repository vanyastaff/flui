//! What a segment's time went to, with nothing in it counted twice.

use std::sync::Arc;

use rustc_hash::FxHashMap;

use flui_protocol::timeline::WorkKind;

use super::{Bar, Lane, Segment, Step};

/// What the time of one [`Segment`] went to, in microseconds.
///
/// The first six add up to the time of the whole segment, once the app has told the last of its
/// events: a layout that held a build is told without it, and the build by itself.
#[derive(Debug, Clone, PartialEq, Default)]
#[non_exhaustive]
pub struct Breakdown {
    /// Spent in the builds of views.
    pub build_us: f64,
    /// Spent in the layouts of render objects and in the walk between them.
    pub layout_us: f64,
    /// Spent in painting render objects and in the walk between them.
    pub paint_us: f64,
    /// Spent in telling accessibility readers what the tree says.
    pub semantics_us: f64,
    /// Spent in making what was painted the scene that is shown.
    pub scene_us: f64,
    /// Spent in none of these.
    pub rest_us: f64,
    /// The raster steps of the frame, the first time it was drawn.
    pub raster_us: f64,
    /// The GPU passes of the frame, the first time it was drawn.
    pub gpu_us: f64,
    /// The pieces of work, the one that took the most time of its own first.
    pub shares: Vec<Share>,
    /// What the engine did, by the names of its steps and passes, the one that took the most time
    /// first.
    pub steps: Vec<StepShare>,
}

/// One kind of work on one subject, which a segment did once or more: a render object type that was
/// laid out and painted has a share of each.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct Share {
    /// What was timed.
    pub kind: WorkKind,
    /// What it was about: the number [`TimeLine::subject`](super::TimeLine::subject) takes.
    pub subject: u64,
    /// How often it was done.
    pub times: u32,
    /// How long it took in all, without the work it held.
    pub own_us: f64,
    /// How long it took in all, with the work it held: one that held another of the same kind and
    /// subject is counted once, and never more than the whole segment took.
    pub spent_us: f64,
    /// The one that took the longest.
    pub longest: Longest,
}

/// The one piece of work of several that took the longest, with the work it held.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct Longest {
    /// The number of the segment it is of.
    pub segment: u64,
    /// Its place among the [`bars`](Segment::bars) of that segment.
    pub bar: usize,
    /// How long it took.
    pub spent_us: f64,
}

impl Longest {
    /// The bar at `index` of `segment`.
    pub(super) fn at(segment: &Segment, index: usize) -> Self {
        Self {
            segment: segment.number,
            bar: index,
            spent_us: segment.bars[index].spent_us,
        }
    }

    /// The longer of the two, the earlier met where they took the same.
    pub(super) fn or(self, other: Self) -> Self {
        if other.spent_us > self.spent_us {
            other
        } else {
            self
        }
    }
}

/// One step of the raster or one pass of the GPU by its name, which the frames had once or more.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct StepShare {
    /// Which of the two it is.
    pub lane: Lane,
    /// The step's name, or the pass's label.
    pub name: Arc<str>,
    /// How often it was done.
    pub times: u32,
    /// How long it took in all.
    pub spent_us: f64,
    /// The one that took the longest.
    pub longest: LongestStep,
}

/// The one step of several that took the longest.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct LongestStep {
    /// The number of the segment it is of.
    pub segment: u64,
    /// Its place among the [`steps`](Segment::steps) of that segment.
    pub step: usize,
    /// How long it took.
    pub spent_us: u64,
}

/// One of the [`bars`](Segment::bars) of a segment, as [`Segment::in_order`] lists it.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct PlacedBar {
    /// Its place among the bars.
    pub bar: usize,
    /// How long it took without the bars it held.
    pub own_us: f64,
}

impl Breakdown {
    /// What the time of `segments` went to together.
    #[must_use]
    pub fn of<'a>(segments: impl IntoIterator<Item = &'a Segment>) -> Self {
        let mut told = Self::default();
        let mut shares: FxHashMap<Key, Share> = FxHashMap::default();
        let mut steps: FxHashMap<(Lane, &str), StepShare> = FxHashMap::default();
        for segment in segments {
            for (at, (bar, place)) in segment.bars.iter().zip(places(&segment.bars)).enumerate() {
                *match bar.kind {
                    WorkKind::Build => &mut told.build_us,
                    WorkKind::Layout => &mut told.layout_us,
                    WorkKind::Paint => &mut told.paint_us,
                    WorkKind::Semantics => &mut told.semantics_us,
                    WorkKind::Scene => &mut told.scene_us,
                    _ => &mut told.rest_us,
                } += place.own_us;
                if bar.kind == WorkKind::Phase {
                    continue;
                }
                let longest = Longest::at(segment, at);
                let share = shares.entry(key(bar)).or_insert(Share {
                    kind: bar.kind,
                    subject: bar.subject,
                    times: 0,
                    own_us: 0.0,
                    spent_us: 0.0,
                    longest,
                });
                share.times += 1;
                share.own_us += place.own_us;
                share.longest = share.longest.or(longest);
                if place.is_outermost {
                    share.spent_us += bar.spent_us;
                }
            }
            for (at, step) in segment.steps.iter().enumerate() {
                if step.set != 0 {
                    continue;
                }
                *match step.lane {
                    Lane::Raster => &mut told.raster_us,
                    Lane::Gpu => &mut told.gpu_us,
                } += step.spent_us as f64;
                let longest = LongestStep {
                    segment: segment.number,
                    step: at,
                    spent_us: step.spent_us,
                };
                let share = (steps.entry((step.lane, &*step.name))).or_insert_with(|| StepShare {
                    lane: step.lane,
                    name: Arc::clone(&step.name),
                    times: 0,
                    spent_us: 0.0,
                    longest,
                });
                share.times += 1;
                share.spent_us += step.spent_us as f64;
                if longest.spent_us > share.longest.spent_us {
                    share.longest = longest;
                }
            }
        }
        told.shares = shares.into_values().collect();
        // Two that took the same stand in one order whichever way the map gave them.
        told.shares.sort_unstable_by(|one, other| {
            (other.own_us.total_cmp(&one.own_us)).then_with(|| {
                (one.kind.name(), one.subject).cmp(&(other.kind.name(), other.subject))
            })
        });
        told.steps = steps.into_values().collect();
        told.steps.sort_unstable_by(|one, other| {
            (other.spent_us.total_cmp(&one.spent_us))
                .then_with(|| (one.lane, &one.name).cmp(&(other.lane, &other.name)))
        });
        told
    }
}

impl Segment {
    /// What the time of this segment went to.
    #[must_use]
    pub fn breakdown(&self) -> Breakdown {
        Breakdown::of([self])
    }

    /// The [`bars`](Self::bars) in the order they began, each before the ones it held.
    #[must_use]
    pub fn in_order(&self) -> Vec<PlacedBar> {
        let places = places(&self.bars);
        // They stand in the order they ended, which for those one bar held is the order they began:
        // from the last one back each is put before the ones already found beside it.
        let mut first_held: Vec<Option<usize>> = vec![None; places.len()];
        let mut beside: Vec<Option<usize>> = vec![None; places.len()];
        let mut first = None;
        for (at, place) in places.iter().enumerate().rev() {
            let first = match place.holder {
                Some(holder) => &mut first_held[holder],
                None => &mut first,
            };
            beside[at] = first.replace(at);
        }
        let mut told = Vec::with_capacity(places.len());
        let mut left: Vec<usize> = first.into_iter().collect();
        while let Some(at) = left.pop() {
            told.push(PlacedBar {
                bar: at,
                own_us: places[at].own_us,
            });
            left.extend(beside[at]);
            left.extend(first_held[at]);
        }
        told
    }

    /// The steps the engine took the first time it drew this segment's frame. A frame whose tracks
    /// redraw at every tick has others, seconds after its work.
    pub fn first_steps(&self) -> impl Iterator<Item = &Step> {
        self.steps.iter().filter(|step| step.set == 0)
    }
}

/// A bar as its segment holds it.
#[derive(Clone, Copy)]
pub(super) struct Place {
    /// How long it took without the bars it held.
    pub(super) own_us: f64,
    /// Whether it is in no other bar of the same kind and subject.
    is_outermost: bool,
    /// The bar that holds it, among the bars of its segment.
    pub(super) holder: Option<usize>,
}

/// Where each of `bars` stands among them, in their order.
///
/// They are in the order they ended, so from the last one back each comes after what held it.
pub(super) fn places(bars: &[Bar]) -> Vec<Place> {
    let place = |bar: &Bar| Place {
        own_us: bar.spent_us,
        is_outermost: true,
        holder: None,
    };
    let mut places: Vec<Place> = bars.iter().map(place).collect();
    // The bars that hold the one that is looked at, the outermost first, and how many of them are
    // of each kind and subject.
    let mut open: Vec<usize> = Vec::new();
    let mut around: FxHashMap<Key, u32> = FxHashMap::default();
    for (at, bar) in bars.iter().enumerate().rev() {
        while let Some(last) = open.pop_if(|&mut last| !holds(&bars[last], bar)) {
            if let Some(count) = around.get_mut(&key(&bars[last])) {
                *count -= 1;
            }
        }
        if let Some(&holder) = open.last() {
            places[holder].own_us -= bar.spent_us;
            places[at].holder = Some(holder);
        }
        let count = around.entry(key(bar)).or_insert(0);
        places[at].is_outermost = *count == 0;
        *count += 1;
        open.push(at);
    }
    // Rounded to a tenth of a microsecond, what a bar held may seem to take longer than it.
    for place in &mut places {
        place.own_us = place.own_us.max(0.0);
    }
    places
}

/// What was timed and what it was about.
pub(super) type Key = (WorkKind, u64);

/// What tells the pieces of work of one [`Share`] from the others.
pub(super) fn key(bar: &Bar) -> Key {
    (bar.kind, bar.subject)
}

/// Whether `outer`, which ended after `bar`, held it.
fn holds(outer: &Bar, bar: &Bar) -> bool {
    // The whole segment is over all the rest.
    let step = |bar: &Bar| match bar.kind {
        WorkKind::Phase => 0,
        _ => usize::from(bar.depth) + 1,
    };
    // The deepest step stands for all below it too: there, what began within a bar is what it
    // held.
    step(outer) < step(bar)
        || (step(outer) == step(bar) && bar.depth == u8::MAX && outer.began_us <= bar.began_us)
}
