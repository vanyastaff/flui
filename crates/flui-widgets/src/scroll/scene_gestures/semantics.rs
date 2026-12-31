//! The semantics node of a scene.

use std::rc::Rc;

use flui_foundation::geometry::Vec2;
use flui_semantics::{ActionOutcome, NumericRange, ScrollUnit as SemanticsScrollUnit};
use flui_view::prelude::*;

use super::input::ZoomIntent;
use super::mounted::MountedScene;
use super::rules::{SceneReading, SceneRules, SceneStep};
use crate::{Messages, Semantics};

/// How far apart, as a share of a step, two readings are the same one: a zoom to a reading lands
/// a rounding off it.
const SAME_READING: f64 = 1e-6;

/// The node of a scene shown at `reading`: a numeric range that
/// increment, decrement and set-value adjust while the scene may scale, and the scroll actions
/// that pan.
pub(super) fn scene_semantics<R: SceneRules>(
    core: &Rc<MountedScene<R>>,
    reading: SceneReading,
    messages: &Messages,
) -> Semantics {
    let zoom = |way: ZoomIntent| {
        let core = Rc::clone(core);
        move |_ctx: &mut EventContext<'_>| ActionOutcome::performed_if(core.zoom_step(way))
    };
    let pan = |direction: Vec2| {
        let core = Rc::clone(core);
        move |_ctx: &mut EventContext<'_>, unit: SemanticsScrollUnit| {
            ActionOutcome::performed_if(core.assistive_pan(direction, unit))
        }
    };
    let mut semantics = Semantics::new()
        .value(core.rules().words(reading.value, messages))
        .on_scroll_left(pan(Vec2::new(-1.0, 0.0)))
        .on_scroll_right(pan(Vec2::new(1.0, 0.0)))
        .on_scroll_up(pan(Vec2::new(0.0, -1.0)))
        .on_scroll_down(pan(Vec2::new(0.0, 1.0)));
    if !core.input.get().scale_enabled {
        return semantics;
    }
    semantics = semantics
        // The zoom keys, which the focused row inside the scene hears (`zoom_keys`).
        .keyboard_shortcut("Plus -")
        .on_increment(zoom(ZoomIntent::In))
        .on_decrement(zoom(ZoomIntent::Out));
    let (min, max) = reading.bounds;
    if min <= max
        && let Ok(range) = NumericRange::try_new(
            reading.value.clamp(min, max),
            min,
            max,
            reading.step.max(f64::MIN_POSITIVE),
        )
    {
        let core = Rc::clone(core);
        semantics =
            semantics
                .numeric_range(range)
                .on_set_numeric_value(move |_ctx, target: f64| {
                    if !target.is_finite() {
                        return ActionOutcome::NotPerformed;
                    }
                    let value = target.clamp(min, max);
                    let current = core.reading();
                    core.interrupt();
                    let zoomed = core
                        .middle()
                        .is_some_and(|focal| core.zoom(SceneStep::Reading { focal, value }));
                    let there = (value - current.value).abs() <= current.step * SAME_READING;
                    ActionOutcome::performed_if(zoomed || there)
                });
    }
    semantics
}
