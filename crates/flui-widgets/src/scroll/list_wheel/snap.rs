//! [`WheelSnap`]: a wheel comes to rest on an item (ADR-0544 §4).

use std::cell::Cell;
use std::rc::Rc;

use super::run::WheelRun;
use crate::scroll::{ScrollMetrics, SnapPolicy, SnapTravel};

/// The share of its speed a fling keeps after a second, the friction whose natural end picks
/// the item.
const COAST_DRAG: f64 = 0.135;

/// Rests on the items of the wheel whose run it reads.
#[derive(Debug)]
pub(super) struct WheelSnap(pub(super) Rc<Cell<WheelRun>>);

/// How far a fling at `velocity` goes before friction ends it.
fn natural_way(velocity: f64) -> f64 {
    velocity / -COAST_DRAG.ln()
}

impl WheelSnap {
    fn rest_at(&self, metrics: &ScrollMetrics, offset: f64) -> f64 {
        let run = self.0.get();
        run.slot_at(offset)
            .map_or(metrics.pixels, |slot| run.offset_of(slot))
    }
}

impl SnapPolicy for WheelSnap {
    fn target(&self, metrics: &ScrollMetrics, velocity: f64) -> f64 {
        self.rest_at(metrics, metrics.pixels + natural_way(velocity))
    }

    fn step(&self, metrics: &ScrollMetrics, from: f64, steps: i32) -> Option<f64> {
        let extent = self.0.get().item_extent().get();
        // The item `from` belongs to first, so that a step goes to the one beside it from
        // wherever between two the wheel stands.
        let here = self.rest_at(metrics, from);
        Some(self.rest_at(metrics, here + f64::from(steps) * extent))
    }

    fn travel(&self, metrics: &ScrollMetrics, velocity: f64, target: f64) -> SnapTravel {
        let extent = self.0.get().item_extent().get();
        let ahead = (target - metrics.pixels) * velocity > 0.0;
        if ahead && natural_way(velocity).abs() >= extent {
            SnapTravel::Coast
        } else {
            SnapTravel::Spring
        }
    }
}
