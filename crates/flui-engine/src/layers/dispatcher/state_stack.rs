//! The layer half of [`LayerDispatcher`]: the clip, transform and effect
//! pushes and pops the layer walk makes to mirror a layer tree's nesting onto
//! the [`FramePainter`](crate::painter::FramePainter)'s state stack. Each
//! push records what it opened as a [`WalkScope`] on the painter's one stack
//! of them (ADR-0463 §5), so the pop that takes no argument closes exactly
//! that.

use flui_foundation::geometry::{Offset, RRect, Rect};
use flui_layer::{GroupComposite, TransformLayer};
use flui_painting::{
    paint::{Paint, Path},
    styling::Color,
};
use smallvec::SmallVec;

use super::{LayerDispatcher, clip_is_disabled};
use crate::painter::{ClipFrame, TransformScope, WalkScope};
use crate::record::command_ir::{GammaDirection, ImageFilterPass, ImageFilterSpec, LayerFilter};
use crate::record::filter_chain::{self, DrawnKernels};

// Layer scopes operate on the ambient CTM. Each push and pop flushes the
// command override before changing a scope, leaving captured command clips
// untouched.
impl LayerDispatcher<'_> {
    /// Push a rectangular clip onto the clip stack.
    pub(super) fn push_clip_rect(
        &mut self,
        rect: &Rect<f64>,
        clip_behavior: flui_painting::paint::Clip,
    ) {
        if clip_is_disabled(clip_behavior) {
            return;
        }
        self.flush_active_transform();
        self.painter.save();
        self.painter.clip_rect(*rect, clip_behavior);
        // Move inherited coverage to the finished group.
        let composite_clip =
            Self::opens_offscreen(clip_behavior).then(|| self.painter.captured_group_clip());
        self.open_clip_frame(composite_clip);
    }

    /// Push a rounded rectangular clip onto the clip stack, one that a motion track `moves` or one
    /// that stands still.
    pub(super) fn push_clip_rrect(
        &mut self,
        rrect: &RRect,
        clip_behavior: flui_painting::paint::Clip,
        moves: bool,
    ) {
        if clip_is_disabled(clip_behavior) {
            return;
        }
        self.flush_active_transform();
        self.painter.save();
        if moves {
            self.painter.hold_clip_links();
        }
        // Decided BEFORE installing anything: the two calls below clip the
        // content differently, and picking the wrong one because the layer was
        // refused afterwards would drop the rounded coverage entirely.
        let composite_clip = if Self::opens_offscreen(clip_behavior) {
            // Child runs start with an empty inherited prefix.
            Some(self.painter.clip_rrect_at_composite(*rrect))
        } else {
            self.painter.clip_rrect(*rrect, clip_behavior);
            None
        };
        self.open_clip_frame(composite_clip);
    }

    /// Push a rounded-superellipse (iOS squircle) clip onto the clip stack, one that a motion track
    /// `moves` or one that stands still.
    ///
    /// The clip is the squircle's own SDF. The rounded rectangle that shares
    /// this shape's outer rect and radii is inscribed in it, so clipping to
    /// that rrect would discard corner content the squircle keeps.
    pub(super) fn push_clip_rsuperellipse(
        &mut self,
        rse: &flui_foundation::geometry::RSuperellipse,
        clip_behavior: flui_painting::paint::Clip,
        moves: bool,
    ) {
        if clip_is_disabled(clip_behavior) {
            return;
        }
        self.flush_active_transform();
        self.painter.save();
        if moves {
            self.painter.hold_clip_links();
        }
        // The rrect shape exactly: decided BEFORE installing anything, because
        // the two calls below clip the content differently and picking the
        // wrong one because the layer was refused afterwards would drop the
        // squircle coverage entirely.
        //
        // The SDF is the shape itself, not an approximation of it: the
        // rounded rectangle sharing this squircle's outer rect and radii is
        // INSCRIBED in it, so substituting one would clip corner content the
        // squircle keeps.
        let composite_clip = if Self::opens_offscreen(clip_behavior) {
            Some(self.painter.clip_rsuperellipse_at_composite(*rse))
        } else {
            self.painter.clip_rsuperellipse(*rse, clip_behavior);
            None
        };
        self.open_clip_frame(composite_clip);
    }

    /// Push an arbitrary path clip onto the clip stack.
    pub(super) fn push_clip_path(
        &mut self,
        path: &Path,
        clip_behavior: flui_painting::paint::Clip,
    ) {
        if clip_is_disabled(clip_behavior) {
            return;
        }
        self.flush_active_transform();
        self.painter.save();
        self.painter.clip_path_operation(
            path,
            clip_behavior,
            crate::record::clip_chain::ClipOp::Intersect,
        );
        let composite_clip =
            Self::opens_offscreen(clip_behavior).then(|| self.painter.captured_group_clip());
        self.open_clip_frame(composite_clip);
    }

    /// Pop the most recent clip from the clip stack.
    pub(super) fn pop_clip(&mut self) {
        self.flush_active_transform();
        // An unmatched pop must not reach the painter: restoring there would
        // pop the save of an enclosing offset or transform, dropping a
        // transform every later draw depends on.
        match self
            .painter
            .close_walk_scope(|scope| matches!(scope, WalkScope::Clip(_)))
        {
            Some(WalkScope::Clip(ClipFrame::SaveLayer)) => {
                // Inside out: the layer was opened after the save, so it closes
                // before it. Reversing these leaves the composite reading the
                // parent's clip state instead of the clip's own.
                self.painter.restore_layer();
                self.painter.restore();
            }
            Some(_) => self.painter.restore(),
            None => {}
        }
    }

    /// Push a translation offset onto the transform stack.
    pub(super) fn push_offset(&mut self, offset: Offset<f64>) {
        self.flush_active_transform();
        self.painter.save();
        self.painter.translate(offset);
        self.painter
            .open_walk_scope(WalkScope::Transform(TransformScope::Saved));
    }

    /// Push a transform scope onto the transform stack. The painter reads its
    /// matrix; its motion (ADR-0425 §2) is carried for the grid the painter
    /// fits edges to.
    pub(crate) fn push_transform(&mut self, transform: &TransformLayer) {
        self.flush_active_transform();
        let scope = self.painter.open_transform_layer(transform);
        self.painter.open_walk_scope(WalkScope::Transform(scope));
    }

    /// Push the transform a follower at `at` resolves to: its leader's,
    /// closed by [`Self::pop_follower`] with the same `at`.
    pub(crate) fn push_follower(
        &mut self,
        at: flui_layer::EntryAddress,
        transform: &TransformLayer,
    ) {
        self.flush_active_transform();
        let transform = self.painter.open_transform_layer(transform);
        self.painter
            .open_walk_scope(WalkScope::Follower { at, transform });
    }

    /// Pop the transform [`Self::push_follower`] pushed for `at`.
    pub(crate) fn pop_follower(&mut self, at: flui_layer::EntryAddress) {
        self.flush_active_transform();
        if let Some(WalkScope::Follower { transform, .. }) = self.painter.close_walk_scope(
            |scope| matches!(scope, WalkScope::Follower { at: open, .. } if *open == at),
        ) {
            self.painter.close_transform_layer(transform);
        }
    }

    /// The tick this frame samples the scene's tracks at (ADR-0439 §4): a
    /// layer whose value follows a track is lowered at its value then.
    pub(super) fn track_time(&self) -> flui_layer::TrackTime {
        self.painter.track_time()
    }

    /// Pop the most recent transform from the transform stack.
    pub(crate) fn pop_transform(&mut self) {
        self.flush_active_transform();
        if let Some(WalkScope::Transform(scope)) = self
            .painter
            .close_walk_scope(|scope| matches!(scope, WalkScope::Transform(_)))
        {
            self.painter.close_transform_layer(scope);
        }
    }

    /// Shows `mesh` in place of the ones drawn until [`Self::pop_mesh`].
    pub(super) fn push_mesh(&mut self, mesh: flui_painting::styling::MeshGradient) {
        self.painter.open_walk_scope(WalkScope::Mesh(mesh));
    }

    /// Ends what [`Self::push_mesh`] began.
    pub(super) fn pop_mesh(&mut self) {
        let _ = (self.painter).close_walk_scope(|scope| matches!(scope, WalkScope::Mesh(_)));
    }

    /// Open the group of an opacity layer, with no bounds of its own: its region is
    /// cut to what it holds where it closes.
    pub(super) fn push_group(&mut self, composite: GroupComposite) {
        self.flush_active_transform();
        self.painter.save_group(None, composite);
    }

    /// Pop the most recent opacity from the effect stack.
    pub(super) fn pop_opacity(&mut self) {
        self.flush_active_transform();
        self.painter.restore_layer();
    }

    /// Push a color filter onto the effect stack. Every
    /// [`flui_painting::paint::ColorFilter`] variant (`Matrix`, `Mode`, `ModeThenMatrix`,
    /// `LinearToSrgbGamma`, `SrgbToLinearGamma`) lowers here.
    pub(super) fn push_color_filter(&mut self, filter: &flui_painting::paint::ColorFilter) {
        use flui_painting::paint::ColorFilter;

        self.flush_active_transform();

        match filter {
            ColorFilter::Matrix(m) => {
                // Identity fast-path: no-op layer keeps push/pop balanced.
                // Exact f32 comparison is correct: `ColorMatrix::identity()` is
                // built from bit-exact 0.0/1.0 literals, so a transitive equality
                // check correctly skips the GPU pass without ULP slop.
                let identity = flui_painting::paint::ColorMatrix::identity();
                if *m == identity {
                    self.painter.save_layer(None, &Paint::fill(Color::WHITE));
                    tracing::trace!("push_color_filter: identity matrix — no-op layer");
                    return;
                }
                // Real color-matrix: open a filter layer.  The GPU shader applies the
                // full 5×4 matrix per-pixel (unpremul → matrix → clamp → repremul).
                self.painter
                    .save_layer_with_filter(None, LayerFilter::ColorMatrix(*m));
                tracing::trace!(
                    matrix = ?m,
                    "push_color_filter: GPU color-matrix filter layer"
                );
            }
            ColorFilter::Mode { color, blend_mode } => {
                // Blend a solid filter color over each layer pixel via the
                // Porter-Duff / W3C blend equation.  Unpremul → blend → clamp →
                // repremul is applied by the GPU shader.
                self.painter.save_layer_with_filter(
                    None,
                    LayerFilter::Mode {
                        color: color.to_rgba_f32_array(),
                        blend_mode: *blend_mode,
                    },
                );
                tracing::trace!(
                    ?color,
                    ?blend_mode,
                    "push_color_filter: GPU mode filter layer"
                );
            }
            ColorFilter::ModeThenMatrix {
                color,
                blend_mode,
                matrix,
            } => {
                // The blend, then the matrix over its result: two stages the
                // compositor fuses into one layer-filter pass.
                self.painter.save_layer_with_filter_stages(
                    None,
                    smallvec::smallvec![
                        LayerFilter::Mode {
                            color: color.to_rgba_f32_array(),
                            blend_mode: *blend_mode,
                        },
                        LayerFilter::ColorMatrix(*matrix),
                    ],
                );
                tracing::trace!(
                    ?color,
                    ?blend_mode,
                    ?matrix,
                    "push_color_filter: GPU mode-then-matrix filter layer"
                );
            }
            ColorFilter::LinearToSrgbGamma => {
                // Linear-light → sRGB-encoded transfer per RGB channel; alpha
                // passes through unchanged.
                self.painter
                    .save_layer_with_filter(None, LayerFilter::Gamma(GammaDirection::LinearToSrgb));
                tracing::trace!("push_color_filter: GPU LinearToSrgb gamma filter layer");
            }
            ColorFilter::SrgbToLinearGamma => {
                // sRGB-encoded → linear-light transfer per RGB channel; alpha
                // passes through unchanged.
                self.painter
                    .save_layer_with_filter(None, LayerFilter::Gamma(GammaDirection::SrgbToLinear));
                tracing::trace!("push_color_filter: GPU SrgbToLinear gamma filter layer");
            }
        }
    }

    /// Pop the most recent color filter from the effect stack.
    pub(super) fn pop_color_filter(&mut self) {
        self.flush_active_transform();
        self.painter.restore_layer();
    }

    /// Push an image filter onto the effect stack, lowered through
    /// `filter_chain::lower` (the single `ImageFilter` conversion shared with
    /// backdrop filters). Answers how its kernels are drawn, `None` for a
    /// filter refused.
    pub(super) fn push_image_filter(
        &mut self,
        filter: &flui_painting::paint::ImageFilter,
    ) -> Option<DrawnKernels> {
        self.flush_active_transform();
        let matrix = self.painter.current_transform_matrix().m;
        let mut passes: SmallVec<[ImageFilterPass; 4]> = SmallVec::new();
        let kernels = match filter_chain::lower(filter, &matrix, &mut passes) {
            Ok(kernels) => kernels,
            Err(refusal) => {
                // Refused: the entry's scope takes the layer out, and the plain
                // group is what it rewinds.
                self.painter
                    .reject_image_filter(refusal.into_record_error());
                self.painter.save_layer(None, &Paint::fill(Color::WHITE));
                return None;
            }
        };
        match passes.as_slice() {
            // An empty Compose: open a plain group, so that save and restore stay
            // balanced with no filter pass.
            [] => {
                self.painter.save_layer(None, &Paint::fill(Color::WHITE));
            }
            // One or more color matrices fuse into the compositor's layer-filter
            // pass without an extra filter transient.
            _ if passes
                .iter()
                .all(|pass| matches!(pass, ImageFilterPass::ColorMatrix(_))) =>
            {
                let chain: crate::record::command_ir::LayerFilterChain = passes
                    .into_iter()
                    .map(|pass| match pass {
                        ImageFilterPass::ColorMatrix(values) => LayerFilter::ColorMatrix(values),
                        _ => unreachable!("checked all passes are ColorMatrix"),
                    })
                    .collect();
                self.painter.save_layer_with_filter_chain(None, chain);
            }
            _ => {
                self.painter
                    .save_layer_with_image_filter(ImageFilterSpec::Chain(passes));
            }
        }
        Some(kernels)
    }

    /// Pop the most recent image filter from the effect stack.
    pub(super) fn pop_image_filter(&mut self) {
        self.flush_active_transform();
        self.painter.restore_layer();
    }
}
