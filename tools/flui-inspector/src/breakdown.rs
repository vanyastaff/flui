//! What a segment's time went to: each piece of work without the pieces it held.

use std::collections::BTreeMap;

use flui_driver::protocol::timeline::WorkKind;
use flui_driver::time_line::{Bar, Lane, Segment};

/// A piece of work that a segment did once or more: its kind and what it was about.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Share {
    pub(crate) kind: WorkKind,
    pub(crate) subject: u64,
    pub(crate) times: u32,
    /// Without the work it held.
    pub(crate) own_us: f64,
    /// With the work it held.
    pub(crate) spent_us: f64,
}

/// How long each of the bars of `segment` took without those it held, in their order.
///
/// The app writes a piece of work as it ends, so what a bar held comes before it, a step deeper.
pub(crate) fn own_us(segment: &Segment) -> Vec<f64> {
    // For each step of depth, the time of the bars that no bar has held yet.
    let mut held: Vec<f64> = Vec::new();
    let own = segment.bars.iter().map(|bar| {
        let step = step_of(bar);
        if held.len() < step + 2 {
            held.resize(step + 2, 0.0);
        }
        let inside = std::mem::take(&mut held[step + 1]);
        held[step] += bar.spent_us;
        (bar.spent_us - inside).max(0.0)
    });
    own.collect()
}

/// How deep `bar` is: the whole segment is over all the rest.
fn step_of(bar: &Bar) -> usize {
    match bar.kind {
        WorkKind::Phase => 0,
        _ => usize::from(bar.depth) + 1,
    }
}

/// How long `segment` built, laid out, painted and did the rest, none of it counted twice.
pub(crate) fn by_kind(segment: &Segment) -> [f64; 4] {
    let mut sums = [0.0; 4];
    for (bar, own) in segment.bars.iter().zip(own_us(segment)) {
        let place = match bar.kind {
            WorkKind::Build => 0,
            WorkKind::Layout => 1,
            WorkKind::Paint => 2,
            _ => 3,
        };
        sums[place] += own;
    }
    sums
}

/// How long the steps of `lane` took for the frame of `segment`, all its sets together.
pub(crate) fn in_lane(segment: &Segment, lane: Lane) -> f64 {
    let steps = segment.steps.iter().filter(|step| step.lane == lane);
    // The sum of no floats is the negative zero, which would be told with its sign.
    steps.fold(0.0, |sum, step| sum + step.spent_us as f64)
}

/// The `count` pieces of work of `segment` that took the longest by themselves, the longest first.
pub(crate) fn heaviest(segment: &Segment, count: usize) -> Vec<Share> {
    let mut shares: BTreeMap<(&str, u64), Share> = BTreeMap::new();
    let bars = segment.bars.iter().zip(own_us(segment));
    for (bar, own) in bars.filter(|(bar, _)| bar.kind != WorkKind::Phase) {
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
        share.own_us += own;
        share.spent_us += bar.spent_us;
    }
    let mut shares: Vec<Share> = shares.into_values().collect();
    shares.sort_by(|one, other| other.own_us.total_cmp(&one.own_us));
    shares.truncate(count);
    shares
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bar(kind: WorkKind, depth: u8, began_us: u64, spent_us: f64, subject: u64) -> Bar {
        Bar {
            began_us,
            spent_us,
            kind,
            depth,
            subject,
        }
    }

    /// A frame of 1000: two builds of one view of 100 each, and a layout of 500 that held a layout
    /// of 200, which held a build of 50.
    fn segment() -> Segment {
        Segment {
            bars: vec![
                bar(WorkKind::Build, 0, 10, 100.0, 1),
                bar(WorkKind::Build, 0, 120, 100.0, 1),
                bar(WorkKind::Build, 2, 350, 50.0, 2),
                bar(WorkKind::Layout, 1, 320, 200.0, 3),
                bar(WorkKind::Layout, 0, 300, 500.0, 4),
                bar(WorkKind::Phase, 0, 0, 1000.0, 5),
            ],
            ..Segment::default()
        }
    }

    #[test]
    fn what_a_bar_held_is_not_its_own() {
        let own = own_us(&segment());
        assert_eq!(own, [100.0, 100.0, 50.0, 150.0, 300.0, 300.0]);
    }

    #[test]
    fn the_kinds_add_up_to_the_whole_segment() {
        let sums = by_kind(&segment());
        assert_eq!(sums, [250.0, 450.0, 0.0, 300.0]);
        assert_eq!(sums.iter().sum::<f64>(), 1000.0);
    }

    #[test]
    fn the_heaviest_are_by_their_own_time_and_add_up_repeats() {
        let shares = heaviest(&segment(), 2);
        let told: Vec<_> = shares
            .iter()
            .map(|share| (share.subject, share.times, share.own_us, share.spent_us))
            .collect();
        assert_eq!(told, [(4, 1, 300.0, 500.0), (1, 2, 200.0, 200.0)]);
    }
}
