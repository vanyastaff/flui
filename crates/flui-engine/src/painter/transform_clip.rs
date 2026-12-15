//! Transform and clip state of `FramePainter`: `save` / `restore`, the
//! transform operations (`translate`, `rotate`, `scale`, `transform`) and the
//! rect, rrect, superellipse and path clips. Each operation validates its
//! geometry before it reaches the state stack and records a typed error for a
//! frame that cannot be drawn.

use flui_foundation::geometry::{Offset, RRect, Rect};
use flui_painting::paint::Path;

use super::FramePainter;

#[cfg_attr(
    not(feature = "testing"),
    expect(
        unreachable_pub,
        reason = "`flui_engine::testing` re-exports `FramePainter` only under `testing`, for the benches"
    )
)]
impl FramePainter {
    pub(super) fn validate_current_transform(&mut self) {
        if let Err(error) = crate::record::clip_geometry::ValidatedAffine::try_new(
            glam::DMat4::from_cols_array(&self.state.current_transform_matrix().m),
        ) {
            self.current_segment
                .budget
                .record_error(crate::record::command_ir::RecordError::Geometry(error));
        }
    }

    fn append_validated_clip(
        &mut self,
        shape: Result<crate::record::clip_geometry::ValidatedClip, crate::error::GeometryError>,
        op: crate::record::clip_chain::ClipOp,
        hard: bool,
    ) -> bool {
        let result = shape
            .map_err(crate::record::command_ir::RecordError::Geometry)
            .and_then(|shape| {
                self.state
                    .append_clip(shape, op, hard, &mut self.current_segment.budget)
            });
        match result {
            Ok(()) => true,
            Err(error) => {
                self.current_segment.budget.record_error(error);
                false
            }
        }
    }

    /// The transform and grid in force, which [`Self::set_ctm`] reinstalls.
    pub(crate) fn ctm(&self) -> crate::record::ctm::Ctm {
        self.state.ctm()
    }

    /// Reinstall a transform and grid [`Self::ctm`] read, without undoing
    /// clip mutations made under the one it replaces.
    pub(crate) fn set_ctm(&mut self, ctm: crate::record::ctm::Ctm) {
        self.state.set_ctm(ctm);
        self.validate_current_transform();
    }

    pub(crate) fn captured_group_clip(&self) -> crate::record::command_ir::GroupClip {
        crate::record::command_ir::GroupClip {
            chain: self.state.clip_chain(),
        }
    }

    // ===== Transform Stack =====

    /// Save the current transform, scissor, and SDF-clip state onto the stack.
    ///
    /// Must be balanced by a matching [`Self::restore`] call.  Nesting is
    /// unbounded; `GpuStateStack` grows the stack dynamically.  At the end of
    /// each frame `GpuStateStack::debug_assert_balanced` fires in debug builds
    /// if the counts do not match.
    pub fn save(&mut self) {
        self.state.save();
    }

    /// Restore the transform, scissor, and SDF-clip state saved by the
    /// matching [`Self::save`] call.
    ///
    /// Popping from an empty stack is a caller bug: it logs a
    /// `tracing::warn!` (in every build) and leaves the current state
    /// unchanged.
    pub fn restore(&mut self) {
        self.state.restore();
    }

    /// Concatenate a translation onto the current transform.
    ///
    /// `offset` is in device pixels.  Equivalent to premultiplying the CTM by
    /// `T(offset.dx, offset.dy)`.
    pub(crate) fn translate(&mut self, offset: Offset<f64>) {
        self.state.translate(offset);
        // Translating a valid affine matrix by a finite offset preserves its
        // 2×2 linear part and projective row; only re-run full validation if
        // the offset or resulting translation is non-finite.
        let m = &self.state.current_transform_matrix().m;
        if !(offset.dx.is_finite()
            && offset.dy.is_finite()
            && m[12].is_finite()
            && m[13].is_finite())
        {
            self.validate_current_transform();
        }
    }

    /// Concatenate a clockwise rotation onto the current transform.
    ///
    /// `angle` is in radians.  Equivalent to premultiplying the CTM by
    /// `R(angle)` (rotation about the origin in the current coordinate space).
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn rotate(&mut self, angle: f32) {
        self.state.rotate(angle);
        self.validate_current_transform();
    }

    /// Concatenate a non-uniform scale onto the current transform.
    ///
    /// `sx` and `sy` are scale factors along the X and Y axes respectively.
    /// Equivalent to premultiplying the CTM by `S(sx, sy)`.  Negative values
    /// produce a reflection; zero produces a degenerate transform that collapses
    /// all geometry to a line or point.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn scale(&mut self, sx: f32, sy: f32) {
        self.state.scale(sx, sy);
        self.validate_current_transform();
    }

    // ===== Clipping =====

    /// Intersect with a captured rectangle; AA coverage is resolved with the full chain.
    pub fn clip_rect(&mut self, rect: Rect<f64>, clip: flui_painting::paint::Clip) {
        self.clip_rect_operation(rect, clip, crate::record::clip_chain::ClipOp::Intersect);
    }

    pub(crate) fn clip_rect_operation(
        &mut self,
        rect: Rect<f64>,
        clip: flui_painting::paint::Clip,
        op: crate::record::clip_chain::ClipOp,
    ) {
        if self.current_segment.recording_result().is_err() {
            return;
        }
        if matches!(clip, flui_painting::paint::Clip::None) {
            return;
        }
        let hard = matches!(clip, flui_painting::paint::Clip::HardEdge);
        if let Err(error) = self.state.clip_content_rect(
            rect,
            op,
            hard,
            &mut self.current_segment.budget,
            self.size,
        ) {
            self.current_segment.budget.record_error(error);
        }
    }

    /// Intersect the current scissor with the pixels `rect` touches at all:
    /// floor of the minimum, ceiling of the maximum (ADR-0098 §6). For bounds
    /// that must never lose a partly covered pixel, such as a damage region.
    pub(crate) fn clip_rect_enclosing(&mut self, rect: Rect<f64>) {
        self.state.clip_rect_enclosing(rect, self.size);
    }

    /// Intersect with a captured rounded rectangle, retaining both corner radii.
    pub fn clip_rrect(&mut self, rrect: RRect, clip: flui_painting::paint::Clip) {
        self.clip_rrect_operation(rrect, clip, crate::record::clip_chain::ClipOp::Intersect);
    }

    pub(crate) fn clip_rrect_operation(
        &mut self,
        rrect: RRect,
        clip: flui_painting::paint::Clip,
        op: crate::record::clip_chain::ClipOp,
    ) {
        let rrect = self.state.fit_rrect_bounds(rrect);
        self.clip_rrect_where_it_stands(rrect, clip, op);
    }

    /// Clip to `rrect` with the bounds it has: a rounded rectangle's after
    /// its fit to the device grid, and as recorded for a shape whose fill is
    /// not fitted either (`PathShape::Oval`, `PathShape::UnfittedRRect`).
    fn clip_rrect_where_it_stands(
        &mut self,
        rrect: RRect,
        clip: flui_painting::paint::Clip,
        op: crate::record::clip_chain::ClipOp,
    ) {
        if self.current_segment.recording_result().is_err() {
            return;
        }
        if matches!(clip, flui_painting::paint::Clip::None) {
            return;
        }
        let hard = matches!(clip, flui_painting::paint::Clip::HardEdge);
        if !self.append_validated_clip(
            crate::record::clip_geometry::ValidatedClip::rrect(rrect),
            op,
            hard,
        ) {
            return;
        }
        if op == crate::record::clip_chain::ClipOp::Intersect {
            self.state.clip_rrect(rrect, self.size, hard);
        }
    }

    /// The active scissor as a device-space rect, or the whole surface when no
    /// scissor is set.
    ///
    /// This is the compositing bounds for a `Clip::AntiAliasWithSaveLayer`
    /// layer: the scissor is the clip's device-space bounding box already
    /// intersected with every ancestor clip, and every draw inside the layer is
    /// subject to it, so nothing the offscreen holds can fall outside.
    pub(crate) fn clip_bounds(&mut self) -> Rect<f64> {
        self.state.current_scissor().map_or_else(
            || match self.filter_desired_output() {
                Ok(bounds) => bounds,
                Err(error) => {
                    self.current_segment.budget.record_error(error);
                    Rect::ZERO
                }
            },
            |crate::pixel_space::RootRect {
                 x,
                 y,
                 width,
                 height,
             }| {
                Rect::from_xywh(
                    f64::from(x as f32),
                    f64::from(y as f32),
                    f64::from(width as f32),
                    f64::from(height as f32),
                )
            },
        )
    }

    /// Capture soft superellipse coverage for the group composite.
    pub(crate) fn clip_rsuperellipse_at_composite(
        &mut self,
        rse: flui_foundation::geometry::RSuperellipse,
    ) -> crate::record::command_ir::GroupClip {
        self.clip_rsuperellipse(rse, flui_painting::paint::Clip::AntiAlias);
        self.captured_group_clip()
    }

    pub(crate) fn clip_rrect_at_composite(
        &mut self,
        rrect: RRect,
    ) -> crate::record::command_ir::GroupClip {
        self.clip_rrect(rrect, flui_painting::paint::Clip::AntiAlias);
        self.captured_group_clip()
    }

    /// Intersect with a captured rounded superellipse.
    pub(crate) fn clip_rsuperellipse(
        &mut self,
        rse: flui_foundation::geometry::RSuperellipse,
        clip: flui_painting::paint::Clip,
    ) {
        self.clip_rsuperellipse_operation(rse, clip, crate::record::clip_chain::ClipOp::Intersect);
    }

    pub(crate) fn clip_rsuperellipse_operation(
        &mut self,
        rse: flui_foundation::geometry::RSuperellipse,
        clip: flui_painting::paint::Clip,
        op: crate::record::clip_chain::ClipOp,
    ) {
        let rse = self.state.fit_rsuperellipse_bounds(rse);
        self.clip_rsuperellipse_where_it_stands(rse, clip, op);
    }

    /// Clip to `rse` with the bounds it has, after their fit to the device
    /// grid.
    fn clip_rsuperellipse_where_it_stands(
        &mut self,
        rse: flui_foundation::geometry::RSuperellipse,
        clip: flui_painting::paint::Clip,
        op: crate::record::clip_chain::ClipOp,
    ) {
        if self.current_segment.recording_result().is_err() {
            return;
        }
        if matches!(clip, flui_painting::paint::Clip::None) {
            return;
        }
        let hard = matches!(clip, flui_painting::paint::Clip::HardEdge);
        if !self.append_validated_clip(
            crate::record::clip_geometry::ValidatedClip::rsuperellipse(rse),
            op,
            hard,
        ) {
            return;
        }
        if op == crate::record::clip_chain::ClipOp::Intersect {
            self.state.clip_rsuperellipse(rse, self.size, hard);
        }
    }

    /// Intersect with a captured path using its fill rule and hard-edge coverage.
    #[cfg(feature = "testing")]
    pub fn clip_path(&mut self, path: &Path) {
        self.clip_path_operation(
            path,
            flui_painting::paint::Clip::HardEdge,
            crate::record::clip_chain::ClipOp::Intersect,
        );
    }

    pub(crate) fn clip_path_operation(
        &mut self,
        path: &Path,
        clip: flui_painting::paint::Clip,
        op: crate::record::clip_chain::ClipOp,
    ) {
        if self.current_segment.recording_result().is_err() {
            return;
        }
        if matches!(clip, flui_painting::paint::Clip::None) {
            return;
        }
        // A path made as one shape clips as that shape, whichever widget or
        // command brought it: a `Material` clips to its shape's path.
        if let Some(shape) = crate::record::path_shape::PathShape::of(path)
            && self.clip_path_shape(shape, clip, op)
        {
            return;
        }
        let hard = matches!(clip, flui_painting::paint::Clip::HardEdge);
        if !self.append_validated_clip(
            crate::record::clip_geometry::ValidatedClip::path(
                path,
                crate::record::clip_chain::MAX_PATH_COMMANDS,
            ),
            op,
            hard,
        ) {
            return;
        }
        if op == crate::record::clip_chain::ClipOp::Intersect {
            self.state
                .clip_rect_enclosing(path.compute_bounds(), self.size);
        }
    }

    /// Clip to the shape a path was made as, with the bounds a plain fill of
    /// that path has: on the device grid where the shape's own draw fits
    /// them, as recorded otherwise (`PathShape`).
    ///
    /// `false`, with nothing clipped, where a mask node cannot hold the
    /// shape at those bounds (`clip_chain::node_holds`): the path keeps its
    /// own node, which takes every contour it took before a shape was read.
    fn clip_path_shape(
        &mut self,
        shape: crate::record::path_shape::PathShape,
        clip: flui_painting::paint::Clip,
        op: crate::record::clip_chain::ClipOp,
    ) -> bool {
        use crate::record::{
            clip_chain::node_holds, clip_geometry::ValidatedClip, path_shape::PathShape,
        };
        let rounded = match shape {
            PathShape::Rect(rect) => {
                let held = ValidatedClip::rect(self.state.fit_rect_bounds(rect))
                    .is_ok_and(|link| node_holds(&link));
                if held {
                    self.clip_rect_operation(rect, clip, op);
                }
                return held;
            }
            PathShape::RSuperellipse(rse) => {
                let rse = self.state.fit_rsuperellipse_bounds(rse);
                let held = ValidatedClip::rsuperellipse(rse).is_ok_and(|link| node_holds(&link));
                if held {
                    self.clip_rsuperellipse_where_it_stands(rse, clip, op);
                }
                return held;
            }
            PathShape::RRect(rrect) => self.state.fit_rrect_bounds(rrect),
            PathShape::Oval(bounds) => PathShape::oval_link(bounds),
            PathShape::UnfittedRRect(rrect) => rrect,
        };
        let held = ValidatedClip::rrect(rounded).is_ok_and(|link| node_holds(&link));
        if held {
            self.clip_rrect_where_it_stands(rounded, clip, op);
        }
        held
    }
}
