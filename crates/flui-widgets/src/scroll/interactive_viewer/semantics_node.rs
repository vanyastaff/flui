//! The viewer's semantics node.

use std::rc::Rc;

use flui_foundation::geometry::{Matrix4, Vec2};
use flui_semantics::{ActionOutcome, NumericRange, ScrollUnit as SemanticsScrollUnit};
use flui_view::prelude::*;

use super::boundary::uniform_scale;
use super::types::ZoomIntent;
use super::viewer_core::ViewerCore;
use super::{ViewerConfig, ZOOM_STEP};
use crate::{Messages, Semantics, WidgetsMessages};

/// How far apart, as a share of the scale, two scales are the same one: a zoom to a scale lands a rounding off it.
const SAME_SCALE: f64 = 1e-6;

/// The viewer's semantics node: its scale as a numeric range that
/// increment, decrement and set-value adjust while it may scale, and the scroll actions that pan.
pub(super) fn viewer_semantics(
    core: &Rc<ViewerCore>,
    config: &ViewerConfig,
    matrix: &Matrix4,
    messages: &Messages,
) -> Semantics {
    let scale = uniform_scale(matrix);
    let percent = if scale.is_finite() {
        (scale * 100.0).round()
    } else {
        0.0
    };
    let zoom = |intent: ZoomIntent| {
        let core = Rc::clone(core);
        move |_ctx: &mut EventContext<'_>| ActionOutcome::performed_if(core.zoom_step(intent))
    };
    let pan = |direction: Vec2| {
        let core = Rc::clone(core);
        move |_ctx: &mut EventContext<'_>, unit: SemanticsScrollUnit| {
            ActionOutcome::performed_if(core.assistive_pan(direction, unit))
        }
    };
    let mut semantics = Semantics::new()
        .value(messages.text(WidgetsMessages::percent(whole_percent(percent))))
        .on_scroll_left(pan(Vec2::new(-1.0, 0.0)))
        .on_scroll_right(pan(Vec2::new(1.0, 0.0)))
        .on_scroll_up(pan(Vec2::new(0.0, -1.0)))
        .on_scroll_down(pan(Vec2::new(0.0, 1.0)));
    if !config.scale_enabled {
        return semantics;
    }
    semantics = semantics
        // The zoom keys, which the focused row inside the viewer hears (`zoom_keys`).
        .keyboard_shortcut("Plus -")
        .on_increment(zoom(ZoomIntent::In))
        .on_decrement(zoom(ZoomIntent::Out));
    let (min, max) = (config.min_scale, config.max_scale);
    if min <= max
        && let Ok(range) = NumericRange::try_new(
            scale.clamp(min, max),
            min,
            max,
            (scale * (ZOOM_STEP - 1.0)).max(f64::MIN_POSITIVE),
        )
    {
        let set_core = Rc::clone(core);
        semantics =
            semantics
                .numeric_range(range)
                .on_set_numeric_value(move |_ctx, target: f64| {
                    if !target.is_finite() {
                        return ActionOutcome::NotPerformed;
                    }
                    let target = target.clamp(min, max);
                    let current = set_core.scale();
                    set_core.interrupt();
                    let zoomed = set_core.zoom_by(target / current, None);
                    let there = (target - current).abs() <= current * SAME_SCALE;
                    ActionOutcome::performed_if(zoomed || there)
                });
    }
    semantics
}

/// A rounded percentage as the integer the `percent` message takes; `as`
/// saturates outside `i64`.
#[expect(
    clippy::cast_possible_truncation,
    reason = "the value is rounded, and `as` saturates outside i64"
)]
fn whole_percent(percent: f64) -> i64 {
    percent as i64
}
