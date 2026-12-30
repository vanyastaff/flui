//! What a segment's time went to, with nothing in it counted twice.

use std::collections::BTreeMap;

use flui_protocol::timeline::WorkKind;

use super::{Bar, Lane, Segment, Step};

/// What the time of one [`Segment`] went to, in microseconds.
///
/// The first four add up to the time of the whole segment, once the app has told the last of its
/// events: a layout that held a build is told without it, and the build by itself.
#[derive(Debug, Clone, PartialEq, Default)]
#[non_exhaustive]
pub struct Breakdown {
    /// Spent in the builds of views.
    pub build_us: f64,
    /// Spent in the layouts of render objects.
    pub layout_us: f64,
    /// Spent in painting render objects.
    pub paint_us: f64,
    /// Spent in none of the three.
    pub rest_us: f64,
    /// The raster steps of the frame, the first time it was drawn.
    pub raster_us: f64,
    /// The GPU passes of the frame, the first time it was drawn.
    pub gpu_us: f64,
    /// The pieces of work, the one that took the most time of its own first.
    pub shares: Vec<Share>,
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
}

impl Segment {
    /// What the time of this segment went to.
    #[must_use]
    pub fn breakdown(&self) -> Breakdown {
        let mut told = Breakdown::default();
        let mut shares: BTreeMap<(&str, u64), Share> = BTreeMap::new();
        for (bar, place) in self.bars.iter().zip(places(&self.bars)) {
            *match bar.kind {
                WorkKind::Build => &mut told.build_us,
                WorkKind::Layout => &mut told.layout_us,
                WorkKind::Paint => &mut told.paint_us,
                _ => &mut told.rest_us,
            } += place.own_us;
            if bar.kind == WorkKind::Phase {
                continue;
            }
            let share = shares.entry(key(bar)).or_insert(Share {
                kind: bar.kind,
                subject: bar.subject,
                times: 0,
                own_us: 0.0,
                spent_us: 0.0,
            });
            share.times += 1;
            share.own_us += place.own_us;
            if place.is_outermost {
                share.spent_us += bar.spent_us;
            }
        }
        told.shares = shares.into_values().collect();
        let by_own = |one: &Share, other: &Share| other.own_us.total_cmp(&one.own_us);
        told.shares.sort_by(by_own);
        for step in self.first_steps() {
            *match step.lane {
                Lane::Raster => &mut told.raster_us,
                Lane::Gpu => &mut told.gpu_us,
            } += step.spent_us as f64;
        }
        told
    }

    /// The steps the engine took the first time it drew this segment's frame.
    ///
    /// A frame whose tracks redraw at every tick has a set of steps for each, seconds after its
    /// work: the first set ends where the name of its first raster step comes again.
    pub fn first_steps(&self) -> impl Iterator<Item = &Step> {
        let mut rasters = self.steps.iter().filter(|step| step.lane == Lane::Raster);
        let again = rasters.next().and_then(|first| {
            rasters
                .find(|step| step.name == first.name)
                .map(|step| step.began_us)
        });
        let is_first = move |step: &&Step| again.is_none_or(|again| step.began_us < again);
        self.steps.iter().filter(is_first)
    }
}

/// A bar as its segment holds it.
#[derive(Clone, Copy)]
struct Place {
    /// How long it took without the bars it held.
    own_us: f64,
    /// Whether it is in no other bar of the same kind and subject.
    is_outermost: bool,
}

/// Where each of `bars` stands among them, in their order.
///
/// They are in the order they ended, so from the last one back each comes after what held it.
fn places(bars: &[Bar]) -> Vec<Place> {
    let place = |bar: &Bar| Place {
        own_us: bar.spent_us,
        is_outermost: true,
    };
    let mut places: Vec<Place> = bars.iter().map(place).collect();
    // The bars that hold the one that is looked at, the outermost first, and how many of them are
    // of each kind and subject.
    let mut open: Vec<usize> = Vec::new();
    let mut around: BTreeMap<(&str, u64), u32> = BTreeMap::new();
    for (at, bar) in bars.iter().enumerate().rev() {
        while let Some(last) = open.pop_if(|&mut last| !holds(&bars[last], bar)) {
            if let Some(count) = around.get_mut(&key(&bars[last])) {
                *count -= 1;
            }
        }
        if let Some(&holder) = open.last() {
            places[holder].own_us -= bar.spent_us;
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

/// What tells the pieces of work of one [`Share`] from the others.
fn key(bar: &Bar) -> (&'static str, u64) {
    (bar.kind.name(), bar.subject)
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
