//! The rules of a scene that is looked at through a matrix: its bounds, and what a step does to
//! the matrix.

use flui_foundation::geometry::{EdgeInsets, Matrix4, Offset, Point, Rect, Size};
use flui_painting::Alignment;

use super::boundary::{contain_transform, gesture_transform, uniform_scale, wheel_transform};
use crate::scroll::scene_gestures::{
    AppliedStep, DoubleTap, SceneReading, SceneRules, SceneStep, SceneStretch,
};
use crate::{Messages, WidgetsMessages, ZoomIntent};

/// One zoom step of a key, a double tap, a control or an assistive action:
/// a factor of two.
const ZOOM_STEP: f64 = 2.0;

/// The bounds of a viewer.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct MatrixRules {
    pub(super) boundary_margin: EdgeInsets,
    pub(super) min_scale: f64,
    pub(super) max_scale: f64,
    /// The pivot the matrix is applied about. No step reads it, but another one shows another
    /// part of the scene at the same matrix.
    pub(super) alignment: Option<Alignment>,
}

impl MatrixRules {
    /// The viewport rect and the boundary rect, in scene coordinates. The child is laid out under
    /// the viewer's own constraints, so the viewport and the child's own rect are one.
    fn rects(&self, view: Size<f64>) -> (Rect<f64>, Rect<f64>) {
        let viewport = Rect::from_origin_size(Point::new(0.0, 0.0), view);
        (viewport, self.boundary_margin.inflate_rect(viewport))
    }

    /// `from` scaled by `factor` and turned about `focal`, where the scene has moved by `pan`.
    fn transformed(
        &self,
        from: Matrix4,
        focal: Offset<f64>,
        pan: Offset<f64>,
        factor: f64,
        turn: f64,
        view: Size<f64>,
    ) -> Option<AppliedStep<Matrix4>> {
        let (viewport, boundary) = self.rects(view);
        gesture_transform(
            from,
            focal,
            pan,
            factor,
            turn,
            self.min_scale,
            self.max_scale,
            viewport,
            boundary,
        )
        .map(|place| scaled(from, place))
    }
}

/// What a step that is no pan took.
fn scaled(from: Matrix4, place: Matrix4) -> AppliedStep<Matrix4> {
    AppliedStep {
        place,
        pan: Offset::ZERO,
        log_scale: (uniform_scale(&place) / uniform_scale(&from)).ln(),
    }
}

impl SceneRules for MatrixRules {
    type Place = Matrix4;

    fn after(
        &self,
        from: Matrix4,
        step: SceneStep,
        view: Size<f64>,
    ) -> Option<AppliedStep<Matrix4>> {
        let (viewport, boundary) = self.rects(view);
        match step {
            SceneStep::Pan(wanted) => {
                let place = contain_transform(
                    Matrix4::translation(wanted.dx, wanted.dy, 0.0) * from,
                    viewport,
                    boundary,
                )?;
                let (fx, fy, _) = from.translation_component();
                let (x, y, _) = place.translation_component();
                Some(AppliedStep {
                    place,
                    pan: Offset::new(toward(x - fx, wanted.dx), toward(y - fy, wanted.dy)),
                    log_scale: 0.0,
                })
            }
            SceneStep::Pinch {
                focal,
                pan,
                log_scale,
                turn,
            } => self.transformed(from, focal, pan, log_scale.exp(), turn, view),
            SceneStep::Wheel { focal, log_scale } => Some(scaled(
                from,
                wheel_transform(
                    from,
                    focal,
                    log_scale.exp(),
                    self.min_scale,
                    self.max_scale,
                    viewport,
                    boundary,
                ),
            )),
            SceneStep::Notch { focal, way } => {
                let factor = match way {
                    ZoomIntent::In => ZOOM_STEP,
                    ZoomIntent::Out => ZOOM_STEP.recip(),
                };
                self.transformed(from, focal, Offset::ZERO, factor, 0.0, view)
            }
            SceneStep::Reading { focal, value } => {
                let factor = value / uniform_scale(&from);
                if !factor.is_finite() || factor <= 0.0 {
                    return None;
                }
                self.transformed(from, focal, Offset::ZERO, factor, 0.0, view)
            }
        }
    }

    fn stretched(&self, place: Matrix4, stretch: SceneStretch) -> Option<Matrix4> {
        let factor = stretch.log_scale.exp();
        let shift = stretch.pan + stretch.focal;
        if !factor.is_finite() || factor <= 0.0 || !shift.is_finite() || !stretch.focal.is_finite()
        {
            return None;
        }
        let over = Matrix4::translation(shift.dx, shift.dy, 0.0)
            * Matrix4::scaling(factor, factor, 1.0)
            * Matrix4::translation(-stretch.focal.dx, -stretch.focal.dy, 0.0);
        let shown = over * place;
        let finite = |matrix: &Matrix4| {
            matrix
                .to_col_major_array()
                .iter()
                .all(|value| value.is_finite())
        };
        (finite(&over) && shown.try_inverse().is_some()).then_some(shown)
    }

    /// At the greatest scale a double tap goes back out to the least.
    fn double_tap(&self, place: Matrix4) -> DoubleTap {
        if uniform_scale(&place) >= self.max_scale * (1.0 - 1e-9) {
            DoubleTap::Reading(self.min_scale)
        } else {
            DoubleTap::FirstCommand
        }
    }

    fn reading(&self, place: Matrix4) -> SceneReading {
        let scale = uniform_scale(&place);
        SceneReading {
            value: scale,
            bounds: (self.min_scale, self.max_scale),
            step: scale * (ZOOM_STEP - 1.0),
        }
    }

    fn words(&self, value: f64, messages: &Messages) -> String {
        let percent = if value.is_finite() {
            (value * 100.0).round()
        } else {
            0.0
        };
        messages
            .text(WidgetsMessages::percent(whole_percent(percent)))
            .to_string()
    }
}

/// `moved` limited to `[0, wanted]` (or `[wanted, 0]`): what a boundary
/// correction adds beyond or against a step is not the step's.
fn toward(moved: f64, wanted: f64) -> f64 {
    if !moved.is_finite() || wanted == 0.0 {
        0.0
    } else if wanted > 0.0 {
        moved.clamp(0.0, wanted)
    } else {
        moved.clamp(wanted, 0.0)
    }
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
