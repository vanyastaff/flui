//! The pointer-driven zoom paths: the double tap and the wheel tick.

use flui_foundation::geometry::Offset;
use flui_interaction::gesture::{GestureEndReason, Velocity};
use flui_interaction::pointer::EventPropagation;
use flui_platform::input::pointer::{ScrollEvent, ScrollUnit};
use flui_view::prelude::*;

use super::mounted::MountedScene;
use super::rules::{DoubleTap, SceneRules, SceneStep};
use super::{KEY_STEP, SceneEvent};

/// A double tap, about the tapped point: what the rules say.
pub(super) fn double_tap<R: SceneRules>(core: &MountedScene<R>, ctx: &mut EventContext<'_>) {
    match core.rules().double_tap(core.controller().place()) {
        DoubleTap::Reading(value) => {
            let focal = core.focal_hint.take().or_else(|| core.middle());
            core.interrupt();
            if let Some(focal) = focal {
                let _ = core.zoom(SceneStep::Reading { focal, value });
            }
        }
        DoubleTap::FirstCommand => {
            let command = core.command.borrow().clone();
            if let Some(command) = command {
                let _ = command.perform(ctx);
            }
            core.focal_hint.set(None);
        }
    }
}

/// A wheel tick that zooms about the pointer.
pub(super) fn wheel_zoom<R: SceneRules>(
    core: &MountedScene<R>,
    ctx: &mut EventContext<'_>,
    data: &ScrollEvent,
) -> EventPropagation {
    let input = core.input.get();
    let points_per_unit = match data.delta.unit() {
        ScrollUnit::Pixels => 1.0,
        // Raw rotation and already normalized lines both retain the authored
        // zoom step. Scroll preferences govern translation, independently of
        // the zoom divisor.
        ScrollUnit::Detents | ScrollUnit::Lines => KEY_STEP,
        ScrollUnit::Pages => {
            let Some(view) = core.view() else {
                return EventPropagation::Continue;
            };
            if !view.height.is_finite() || view.height <= 0.0 {
                return EventPropagation::Continue;
            }
            view.height
        }
        _ => return EventPropagation::Continue,
    };
    let delta = data.delta.y() * points_per_unit;
    if delta == 0.0 || !delta.is_finite() {
        // Ignore horizontal-only wheel scroll.
        return EventPropagation::Continue;
    }
    let log_scale = -delta / input.scale_factor;
    let factor = log_scale.exp();
    if !factor.is_finite() || factor <= 0.0 {
        return EventPropagation::Continue;
    }
    let position = data.position.get();
    let focal = Offset::new(position.x, position.y);

    core.interrupt();
    let on_event = core.on_event();
    if let Some(on_event) = &on_event {
        on_event(
            ctx,
            SceneEvent::Started {
                focal_point: focal,
                local_focal_point: focal,
            },
        );
    }
    let from = core.controller().place();
    let _ = core.zoom(SceneStep::Wheel { focal, log_scale });
    let to = core.controller().place();
    if let Some(on_event) = &on_event {
        on_event(
            ctx,
            SceneEvent::Wheeled {
                focal_point: focal,
                factor,
            },
        );
        on_event(
            ctx,
            SceneEvent::Ended {
                reason: GestureEndReason::Completed,
                velocity: Velocity::ZERO,
                scale_velocity: 0.0,
            },
        );
    }
    // Claim only when the scene actually zoomed, the same shape as the
    // scrollable's can-move predicate. Scaling disabled, or a zoom the
    // bounds collapsed to a no-op (e.g. zoom-out at identity
    // with a zero boundary margin), leaves the tick to an enclosing
    // scrollable; the callbacks above still observed it even then.
    if from == to {
        EventPropagation::Continue
    } else {
        EventPropagation::Stop
    }
}
