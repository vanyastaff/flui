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

/// What a segment did to one subject, once or more.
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
    /// How long it took in all, with the work it held.
    pub spent_us: f64,
}

impl Segment {
    /// What the time of this segment went to.
    #[must_use]
    pub fn breakdown(&self) -> Breakdown {
        let mut told = Breakdown::default();
        let mut shares: BTreeMap<(&str, u64), Share> = BTreeMap::new();
        for (bar, own_us) in self.bars.iter().zip(own_us(&self.bars)) {
            *match bar.kind {
                WorkKind::Build => &mut told.build_us,
                WorkKind::Layout => &mut told.layout_us,
                WorkKind::Paint => &mut told.paint_us,
                _ => &mut told.rest_us,
            } += own_us;
            if bar.kind == WorkKind::Phase {
                continue;
            }
            let share = shares
                .entry((bar.kind.name(), bar.subject))
                .or_insert(Share {
                    kind: bar.kind,
                    subject: bar.subject,
                    times: 0,
                    own_us: 0.0,
                    spent_us: 0.0,
                });
            share.times += 1;
            share.own_us += own_us;
            share.spent_us += bar.spent_us;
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

/// How long each of `bars` took without those it held, in their order: as they ended, so what a
/// bar held comes before it, a step deeper.
fn own_us(bars: &[Bar]) -> impl Iterator<Item = f64> {
    // The bars that no bar has held yet: how deep each is, when it began and how long it took.
    let mut free: Vec<(usize, u64, f64)> = Vec::new();
    bars.iter().map(move |bar| {
        // The whole segment is over all the rest.
        let step = match bar.kind {
            WorkKind::Phase => 0,
            _ => usize::from(bar.depth) + 1,
        };
        let mut inside = 0.0;
        while let Some((_, _, spent)) = free.pop_if(|&mut (deeper, began, _)| {
            // The deepest step stands for all below it too: there, what began within the bar is
            // what it held.
            deeper > step || (deeper == step && bar.depth == u8::MAX && began >= bar.began_us)
        }) {
            inside += spent;
        }
        free.push((step, bar.began_us, bar.spent_us));
        (bar.spent_us - inside).max(0.0)
    })
}
