//! Moves counted in the targets of a snap policy: a notch, an arrow key and
//! an assistive step go to the next one (ADR-0544 §4).
//!
//! Every such move counts from one base: the target of a notch's run while
//! that run is live, else what is shown. The policy rounds the base to its
//! own target first, so a step moves the *selected* item by one wherever
//! between two items the content stands.

use std::cell::Cell;

use flui_foundation::InputSequenceId;
use flui_platform::input::pointer::{ScrollEvent, ScrollPrecision, ScrollUnit};

use super::ScrollMetrics;
use super::nested::ScrollDevice;
use super::scroll_owner::{AT_TARGET, ScrollOwner, within_range};

/// Where a move counted in targets goes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum ItemStep {
    /// The scrollable has no unit to step by: the move is a distance.
    Distance,
    /// To this offset, within the extents.
    To(f64),
    /// Nowhere: the policy answered an offset that is not finite.
    Refused,
}

/// What one step of a key or of an assistive action moves by.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum StepUnit {
    /// An item: an arrow key, an increment.
    Item,
    /// A page of the viewport: PageDown, an assistive page.
    Page,
}

impl ScrollOwner {
    /// Where moves counted in targets start from.
    pub(super) fn step_base(&self) -> f64 {
        self.notch_heading()
            .unwrap_or_else(|| self.controller().pixels())
    }

    /// Whether this leaf rests on a target of a policy that counts in them.
    pub(super) fn stands_on_item(&self) -> bool {
        let pixels = self.controller().pixels();
        self.rests()
            && matches!(self.step_from(pixels, 0), ItemStep::To(item) if (item - pixels).abs() < AT_TARGET)
    }

    /// The target `steps` from the one `from` belongs to.
    pub(super) fn step_from(&self, from: f64, steps: i32) -> ItemStep {
        let Some(snap) = self.snap() else {
            return ItemStep::Distance;
        };
        let metrics = ScrollMetrics::from(&self.controller().position());
        match snap.step(&metrics, from, steps) {
            None => ItemStep::Distance,
            Some(target) if target.is_finite() => ItemStep::To(within_range(&metrics, target)),
            Some(target) => {
                tracing::warn!(
                    target,
                    "a snap policy stepped to an offset that is not finite"
                );
                ItemStep::Refused
            }
        }
    }

    /// Where one step of `unit` goes, the way the offset grows (`forward`)
    /// or back. A page lands on the target a release from rest one page on
    /// would, and passes at least one.
    pub(super) fn step_by(&self, unit: StepUnit, forward: bool, page: f64) -> ItemStep {
        let base = self.step_base();
        let next = self.step_from(base, if forward { 1 } else { -1 });
        let (StepUnit::Page, ItemStep::To(next)) = (unit, next) else {
            return next;
        };
        let there = base + if forward { page } else { -page };
        match self.step_from(there, 0) {
            ItemStep::To(there) if forward => ItemStep::To(there.max(next)),
            ItemStep::To(there) => ItemStep::To(there.min(next)),
            ItemStep::Distance | ItemStep::Refused => ItemStep::To(next),
        }
    }
}

/// How many steps a wheel packet that moves `along` the scroll axis, in its
/// own unit, asks of a scrollable that steps; `None` for one that scrolls by
/// pixels.
pub(super) fn wheel_steps(packet: &ScrollEvent, along: f64) -> Option<f64> {
    match (packet.delta.unit(), packet.precision) {
        (ScrollUnit::Detents, _) => Some(along),
        // The magnitude holds the host's acceleration.
        (ScrollUnit::Lines | ScrollUnit::Pixels, ScrollPrecision::Notched) => {
            Some(if along == 0.0 { 0.0 } else { along.signum() })
        }
        _ => None,
    }
}

/// How near a whole detent a sum of parts of one counts as it: half of
/// 1/120, the smallest part a wheel reports, whose sums in `f64` are not
/// whole.
const WHOLE_DETENT: f64 = 1.0 / 240.0;

/// The part of a detent a high-resolution wheel has turned since the last
/// step it made, and what it was turned on.
#[derive(Default)]
pub(super) struct CarriedDetents(Cell<Option<WheelRemainder>>);

#[derive(Clone, Copy)]
struct WheelRemainder {
    source: WheelSource,
    /// The target the parts were turned from.
    base: f64,
    detents: f64,
}

/// The device and the latch that detents are counted for.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct WheelSource {
    pub(super) device: ScrollDevice,
    pub(super) latch: Option<InputSequenceId>,
}

impl CarriedDetents {
    /// The whole steps `detents` more of `source` make, turned from the
    /// target `base`. What was carried counts unless the wheel reversed, or
    /// it was turned by another source or from another target.
    pub(super) fn add(&self, source: WheelSource, base: f64, detents: f64) -> i32 {
        let wheel_remainder = self.0.take().filter(|wheel_remainder| {
            wheel_remainder.source == source
                && wheel_remainder.base == base
                && wheel_remainder.detents * detents > 0.0
        });
        let sum = wheel_remainder.map_or(0.0, |wheel_remainder| wheel_remainder.detents) + detents;
        let whole = if (sum - sum.round()).abs() <= WHOLE_DETENT {
            sum.round()
        } else {
            sum.trunc()
        };
        self.0.set(Some(WheelRemainder {
            source,
            base,
            detents: sum - whole,
        }));
        #[expect(
            clippy::cast_possible_truncation,
            reason = "a whole number; `as` saturates, and the policy clamps to its range"
        )]
        let steps = whole as i32;
        steps
    }

    /// The steps `add` counted went to the target `base`.
    pub(super) fn moved_to(&self, base: f64) {
        self.0
            .set(self.0.get().map(|wheel_remainder| WheelRemainder {
                base,
                ..wheel_remainder
            }));
    }

    /// Carry nothing.
    pub(super) fn clear(&self) {
        self.0.set(None);
    }
}
