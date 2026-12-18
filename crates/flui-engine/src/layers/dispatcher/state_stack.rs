//! The layer half of [`LayerDispatcher`]: the clip, transform and effect
//! pushes and pops the layer walk makes to mirror a layer tree's nesting onto
//! the [`FramePainter`](crate::painter::FramePainter)'s state stack. Each
//! push records what it opened (`clip_frames`, `transform_scopes`), so the
//! pop that takes no argument closes exactly that.

use flui_foundation::geometry::{Offset, RRect, Rect};
use flui_layer::TransformLayer;
use flui_painting::{
    paint::{Paint, Path},
    styling::Color,
};
use smallvec::SmallVec;

use super::{ClipFrame, LayerDispatcher, clip_is_disabled, validate_image_filter_parameters};
use crate::record::command_ir::{
    GammaDirection, ImageFilterPass, ImageFilterSpec, LayerFilter, MorphOp,
};
use crate::record::filter_chain::lower_filter_chain;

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

    /// Push a rounded rectangular clip onto the clip stack.
    pub(super) fn push_clip_rrect(
        &mut self,
        rrect: &RRect,
        clip_behavior: flui_painting::paint::Clip,
    ) {
        if clip_is_disabled(clip_behavior) {
            return;
        }
        self.flush_active_transform();
        self.painter.save();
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

    /// Push a rounded-superellipse (iOS squircle) clip onto the clip stack.
    ///
    /// The clip is the squircle's own SDF. The rounded rectangle that shares
    /// this shape's outer rect and radii is inscribed in it, so clipping to
    /// that rrect would discard corner content the squircle keeps.
    pub(super) fn push_clip_rsuperellipse(
        &mut self,
        rse: &flui_foundation::geometry::RSuperellipse,
        clip_behavior: flui_painting::paint::Clip,
    ) {
        if clip_is_disabled(clip_behavior) {
            return;
        }
        self.flush_active_transform();
        self.painter.save();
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
        match self.clip_frames.pop() {
            Some(ClipFrame::SaveLayer) => {
                // Inside out: the layer was opened after the save, so it closes
                // before it. Reversing these leaves the composite reading the
                // parent's clip state instead of the clip's own.
                self.painter.restore_layer();
                self.painter.restore();
            }
            Some(ClipFrame::Save) => self.painter.restore(),
            None => {
                // An unmatched pop, and it must NOT reach the painter.
                //
                // `FramePainter::restore` leaves state unchanged only when its
                // own stack is EMPTY. Here the clip stack ran out while the
                // painter's may not have: an enclosing `push_offset` or
                // `push_transform` has a save on it, and restoring would pop
                // THAT, silently dropping a transform every later draw depends
                // on. The clip stack is the one that underflowed, so the clip
                // stack is the only one that reports it.
                tracing::warn!(
                    "LayerDispatcher::pop_clip: no clip frame is open; the layer walk emitted a \
                     pop_clip without a matching push_clip_* -- painter state left untouched"
                );
            }
        }
    }

    /// Push a translation offset onto the transform stack.
    pub(super) fn push_offset(&mut self, offset: Offset<f64>) {
        self.flush_active_transform();
        self.painter.save();
        self.painter.translate(offset);
        self.transform_scopes
            .push(crate::painter::TransformScope::Saved);
    }

    /// Push a transform scope onto the transform stack. The painter reads its
    /// matrix; its motion (ADR-0425 §2) is carried for the grid the painter
    /// fits edges to.
    pub(crate) fn push_transform(&mut self, transform: &TransformLayer) {
        self.flush_active_transform();
        let scope = self.painter.open_transform_layer(transform);
        self.transform_scopes.push(scope);
    }

    /// The tick this frame samples the scene's tracks at (ADR-0439 §4): a
    /// layer whose value follows a track is lowered at its value then.
    pub(super) fn track_time(&self) -> flui_layer::TrackTime {
        self.painter.track_time()
    }

    /// Pop the most recent transform from the transform stack.
    pub(crate) fn pop_transform(&mut self) {
        self.flush_active_transform();
        match self.transform_scopes.pop() {
            Some(scope) => self.painter.close_transform_layer(scope),
            None => {
                // Without a matching push the painter's own restore reports
                // the underflow and leaves its state as it is.
                self.painter.restore();
            }
        }
    }

    /// Push an opacity layer with an explicit blend mode onto the effect stack.
    pub(super) fn push_opacity_blend(
        &mut self,
        alpha: f32,
        blend: flui_painting::paint::BlendMode,
    ) {
        self.flush_active_transform();
        // Propagate the explicit blend mode into the saveLayer paint so the
        // compositor reads it from `paint.blend_mode`: an advanced mode takes
        // the dst-read path, and any other mode composites the layer's whole
        // region (the clip, as the layer is unbounded) with its own factors.
        let paint = Paint::fill(Color::WHITE.with_opacity(f64::from(alpha))).with_blend_mode(blend);
        self.painter.save_layer(None, &paint);
    }

    /// Pop the most recent opacity from the effect stack.
    pub(super) fn pop_opacity(&mut self) {
        self.flush_active_transform();
        self.painter.restore_layer();
    }

    /// Push a color filter onto the effect stack. Every
    /// [`flui_painting::paint::ColorFilter`] variant (`Matrix`, `Mode`,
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
                if m.values == identity.values {
                    self.painter.save_layer(None, &Paint::fill(Color::WHITE));
                    tracing::trace!("push_color_filter: identity matrix — no-op layer");
                    return;
                }
                // Real color-matrix: open a filter layer.  The GPU shader applies the
                // full 5×4 matrix per-pixel (unpremul → matrix → clamp → repremul).
                self.painter
                    .save_layer_with_filter(None, LayerFilter::ColorMatrix(m.values));
                tracing::trace!(
                    matrix = ?m.values,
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
            // `ColorFilter` is `#[non_exhaustive]`; a wildcard arm is required by
            // the compiler.  Open a balanced no-op layer so `pop_color_filter` has a
            // matching restore, and warn once so unknown variants surface in logs.
            _ => {
                tracing::warn!(
                    "push_color_filter: unknown ColorFilter variant (future extension?) \
                     — falling back to no-op layer to keep push/pop balanced"
                );
                self.painter.save_layer(None, &Paint::fill(Color::WHITE));
            }
        }
    }

    /// Pop the most recent color filter from the effect stack.
    pub(super) fn pop_color_filter(&mut self) {
        self.flush_active_transform();
        self.painter.restore_layer();
    }

    /// Push an image filter onto the effect stack.
    pub(super) fn push_image_filter(&mut self, filter: &flui_painting::paint::ImageFilter) {
        use flui_painting::paint::ImageFilter;

        self.flush_active_transform();
        if let Err(error) = validate_image_filter_parameters(filter) {
            self.painter.reject_image_filter_parameter(error);
        }
        let matrix = self.painter.current_transform_matrix().m;

        match filter {
            ImageFilter::Blur {
                sigma_x,
                sigma_y,
                tile_mode,
            } => {
                self.painter
                    .save_layer_with_image_filter(ImageFilterSpec::Blur {
                        sigma_x: (*sigma_x as f32),
                        sigma_y: (*sigma_y as f32),
                        tile_mode: *tile_mode,
                    });
                tracing::trace!(
                    sigma_x,
                    sigma_y,
                    ?tile_mode,
                    "push_image_filter(Blur): GPU blur layer opened"
                );
            }
            ImageFilter::Dilate { radius } => {
                self.painter
                    .save_layer_with_image_filter(ImageFilterSpec::Morph {
                        radius: (*radius as f32),
                        op: MorphOp::Dilate,
                    });
                tracing::trace!(
                    radius,
                    "push_image_filter(Dilate): GPU morphology dilate layer opened"
                );
            }
            ImageFilter::Erode { radius } => {
                self.painter
                    .save_layer_with_image_filter(ImageFilterSpec::Morph {
                        radius: (*radius as f32),
                        op: MorphOp::Erode,
                    });
                tracing::trace!(
                    radius,
                    "push_image_filter(Erode): GPU morphology erode layer opened"
                );
            }
            ImageFilter::Matrix(matrix) => {
                // Full GPU color-matrix pass, no approximation.
                self.painter
                    .save_layer_with_filter(None, LayerFilter::ColorMatrix(matrix.values));
                tracing::trace!(
                    matrix = ?matrix.values,
                    "push_image_filter(Matrix): GPU color-matrix filter layer"
                );
            }
            ImageFilter::ColorAdjust(adjustment) => {
                let matrix = adjustment.to_color_matrix();
                self.painter
                    .save_layer_with_filter(None, LayerFilter::ColorMatrix(matrix.values));
                tracing::trace!(
                    ?adjustment,
                    "push_image_filter(ColorAdjust): GPU color-matrix filter layer"
                );
            }
            ImageFilter::ColorLut(lut) => {
                self.painter
                    .save_layer_with_image_filter(ImageFilterSpec::Lut(lut.clone()));
            }
            ImageFilter::Compose(filters) => {
                // Lowered at record time, depth first: the flat chain rides
                // `ImageFilterSpec::Chain` to `restore_layer`, which emits one
                // `DrawItem::Filter`. A layer's lengths are device pixels, so
                // its base lengths map is the identity.
                let mut passes: SmallVec<[ImageFilterPass; 4]> = SmallVec::new();
                if let Err(refusal) =
                    lower_filter_chain(filter, glam::DMat2::IDENTITY, &matrix, &mut passes)
                {
                    self.painter
                        .reject_image_filter(refusal.into_record_error());
                    passes.clear();
                }

                if passes.is_empty() {
                    // Degenerate empty Compose: no filter math to apply.  Open a
                    // plain group layer so that save/restore remains balanced without
                    // emitting a `DrawItem::Filter` for a zero-length chain.
                    let paint = Paint::fill(Color::WHITE);
                    self.painter.save_layer(None, &paint);
                    tracing::trace!(
                        "push_image_filter(Compose): empty Compose — opened plain group"
                    );
                } else {
                    self.painter
                        .save_layer_with_image_filter(ImageFilterSpec::Chain(passes));
                    tracing::trace!(
                        "push_image_filter(Compose): {} flattened passes",
                        filters.len(),
                    );
                }
            }
            ImageFilter::Transform { .. } => {
                let mut passes: SmallVec<[ImageFilterPass; 4]> = SmallVec::new();
                match lower_filter_chain(filter, glam::DMat2::IDENTITY, &matrix, &mut passes) {
                    Ok(()) => self
                        .painter
                        .save_layer_with_image_filter(ImageFilterSpec::Chain(passes)),
                    Err(refusal) => {
                        // The frame fails; a plain group keeps save/restore balanced.
                        self.painter
                            .reject_image_filter(refusal.into_record_error());
                        self.painter.save_layer(None, &Paint::fill(Color::WHITE));
                    }
                }
            }
            #[cfg(debug_assertions)]
            ImageFilter::OverflowIndicator {
                overflow_h,
                overflow_v,
                ..
            } => {
                let paint = Paint::fill(Color::WHITE);
                self.painter.save_layer(None, &paint);
                tracing::debug!(
                    "push_image_filter(OverflowIndicator): h={:.1}, v={:.1}",
                    overflow_h,
                    overflow_v,
                );
            }
        }
    }

    /// Pop the most recent image filter from the effect stack.
    pub(super) fn pop_image_filter(&mut self) {
        self.flush_active_transform();
        self.painter.restore_layer();
    }
}
