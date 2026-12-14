//! `LayerDispatcher`, the one recorder between the layer walk and the
//! [`FramePainter`]: it forwards each `DrawCommand` (`commands`) and each
//! layer push and pop of the walk (`state_stack`, `layer_scope`) to the
//! painter, which records it. Nothing is drawn here; the GPU target and
//! effects are chosen later, at replay.

mod commands;
mod layer_scope;
mod state_stack;

use flui_foundation::geometry::Matrix4;
use smallvec::SmallVec;

use crate::{
    painter::FramePainter,
    record::command_ir::GroupClip,
    record::command_ir::{ImageFilterPass, MorphOp},
};

/// Records a scene's layers and draw commands into a [`FramePainter`].
///
/// Borrows the recorder only. GPU target and effects are selected during replay.
pub(crate) struct LayerDispatcher<'frame> {
    painter: &'frame mut FramePainter,
    /// Cached command matrix and the ambient CTM it temporarily replaces.
    /// Switching commands restores only the CTM: clips captured by commands
    /// remain active until an explicit scope restore. Layer boundaries flush
    /// the command transform before changing their ambient state.
    active_transform: Option<CommandTransform>,
    /// One entry per clip layer that is currently open, innermost last.
    ///
    /// [`LayerDispatcher::pop_clip`] serves all three `push_clip_*` variants
    /// and takes no argument, so nothing in the call itself can say whether the
    /// matching push opened an offscreen. This stack is the only thing that
    /// can, and [`LayerDispatcher::open_clip_frame`] is the only writer: it performs
    /// the open and records it in the same call, so a push cannot open a layer
    /// it did not record or record one it did not open.
    clip_frames: Vec<ClipFrame>,
    /// One entry per offset or transform push that is open, innermost last:
    /// what [`LayerDispatcher::pop_transform`], which takes no argument,
    /// closes. A transform layer with a perspective row opens an image-filter
    /// group beside its save (ADR-0437), so the pop cannot be a bare restore.
    transform_scopes: Vec<crate::painter::TransformScope>,
    /// How many times a command's transform was compared with the installed
    /// one by value, which a test reads to see the address test answer first.
    #[cfg(test)]
    value_comparisons: std::cell::Cell<usize>,
}

struct CommandTransform {
    matrix: Matrix4,
    /// The entry of the list the matrix was read from. Commands under one
    /// entry yield the same reference (ADR-0306 §5), so a command whose
    /// transform is this address skips the value comparison. The address is
    /// only compared, never read, and only while its list is borrowed: a
    /// list's dispatch opens and closes with `save_state` and
    /// `restore_state`, which flush the installed transform, and so does the
    /// scene walk at every node it enters and leaves.
    source: *const Matrix4,
    /// The transform and grid the command replaced, which a flush reinstalls
    /// whole: the grid is not derived from the matrix alone (ADR-0425 §3).
    parent: crate::record::ctm::Ctm,
}

/// What one `push_clip_*` did to the painter, and therefore what the matching
/// `pop_clip` must undo.
///
/// The variants name painter operations rather than clip modes on purpose:
/// `pop_clip` does not need to know which `Clip` was asked for, only what is
/// open.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ClipFrame {
    /// `painter.save()` — balanced by `painter.restore()`.
    Save,
    /// `painter.save()` then `painter.save_layer_clipped(..)` — balanced by
    /// `painter.restore_layer()` and then `painter.restore()`, in that order.
    SaveLayer,
}

impl<'frame> LayerDispatcher<'frame> {
    /// Create a new LayerDispatcher that borrows the given painter for the frame.
    ///
    pub(crate) fn new(painter: &'frame mut FramePainter) -> Self {
        Self {
            painter,
            active_transform: None,
            clip_frames: Vec::new(),
            transform_scopes: Vec::new(),
            #[cfg(test)]
            value_comparisons: std::cell::Cell::new(0),
        }
    }

    /// Get a reference to the underlying painter.
    pub(crate) fn painter(&self) -> &FramePainter {
        self.painter
    }

    /// Get a mutable reference to the underlying painter.
    pub(crate) fn painter_mut(&mut self) -> &mut FramePainter {
        &mut *self.painter
    }

    /// Whether this push will render its subtree into an offscreen.
    ///
    /// Answered ONCE per push, before anything is installed, because two halves
    /// depend on it and must agree: which clip call installs the content's clip
    /// (per draw, or the bounding scissor alone with the rounded coverage saved
    /// for the composite), and what [`LayerDispatcher::pop_clip`] closes.
    /// Deciding it after installing would leave a refused layer's content
    /// clipped by its bounding box with the coverage dropped on the floor —
    /// worse than either answer.
    ///
    /// The mode must ask for it ([`clip_opens_a_layer`]).
    ///
    /// Every one of the four `push_clip_*` sites installs a clip, so there is no
    /// additional condition asking whether one landed: a mode that asks for NO clip
    /// is refused a layer earlier, by [`clip_is_disabled`] on the canvas route
    /// and by the layer's own `is_clipping()` gate on the layer route. See
    /// `ARCHITECTURE.md` for why that condition once existed and what removing
    /// it proved.
    fn opens_offscreen(behavior: flui_painting::paint::Clip) -> bool {
        clip_opens_a_layer(behavior)
    }

    /// Open the offscreen a clip asked for, if it asked for one, and record the
    /// frame [`LayerDispatcher::pop_clip`] will close.
    ///
    /// `Some(clip)` means the push wants the offscreen and `clip` is the
    /// coverage its group composite applies — see
    /// [`FramePainter::save_layer_clipped`]. The group's complete inherited
    /// expression applies at composite; child runs carry their local suffix.
    /// `None` means the push installed its clip per draw and wants no layer.
    ///
    /// The only writer of `clip_frames`. The open and the record happen here, on
    /// the two sides of one `if`, so they cannot be set apart: no caller can
    /// record a `SaveLayer` without opening one, or open one without recording
    /// it.
    fn open_clip_frame(&mut self, composite_clip: Option<GroupClip>) {
        let frame = if let Some(clip) = composite_clip {
            // The clip's own scissor, which the caller has just installed: the
            // clip's device-space bounds already intersected with every
            // ancestor's, and a bound on everything the offscreen can hold.
            let bounds = self.painter.clip_bounds();
            self.painter.save_layer_clipped(clip, bounds);
            ClipFrame::SaveLayer
        } else {
            ClipFrame::Save
        };
        self.clip_frames.push(frame);
    }

    /// Install a command's absolute matrix relative to the ambient layer CTM.
    /// Consecutive equal matrices reuse the installed CTM. This changes no
    /// clip or save-stack state: a clip is frozen at its command's transform,
    /// independently of transforms used by subsequent drawing commands.
    fn with_transform<F>(&mut self, transform: &Matrix4, draw_fn: F)
    where
        F: FnOnce(&mut FramePainter),
    {
        if transform.is_identity() {
            self.flush_active_transform();
            draw_fn(self.painter);
            return;
        }

        if let Some(active) = &self.active_transform
            && (std::ptr::eq(active.source, transform)
                || self.same_value(&active.matrix, transform))
        {
            draw_fn(self.painter);
            return;
        }

        self.flush_active_transform();
        let parent = self.painter.ctm();
        self.painter.transform(transform);
        self.active_transform = Some(CommandTransform {
            matrix: *transform,
            source: transform,
            parent,
        });
        draw_fn(self.painter);
    }

    /// How many times a command's transform was compared with the installed
    /// one by value.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn value_comparisons(&self) -> usize {
        self.value_comparisons.get()
    }

    /// Whether the installed matrix equals `transform` by value: the test for
    /// a command under another entry that holds the same matrix.
    #[cfg_attr(
        not(test),
        expect(
            clippy::unused_self,
            reason = "only a test build counts the comparisons on self"
        )
    )]
    fn same_value(&self, installed: &Matrix4, transform: &Matrix4) -> bool {
        #[cfg(test)]
        self.value_comparisons.set(self.value_comparisons.get() + 1);
        installed == transform
    }

    /// Return to the ambient layer CTM without restoring captured clips.
    pub(crate) fn flush_active_transform(&mut self) {
        if let Some(active) = self.active_transform.take() {
            self.painter.set_ctm(active.parent);
        }
    }
}

impl Drop for LayerDispatcher<'_> {
    /// Restore the ambient CTM before returning the borrowed painter.
    fn drop(&mut self) {
        self.flush_active_transform();
    }
}

/// Whether a clip layer's mode wants a hard boundary.
///
/// `HardEdge` is the scissor for a rect, and a thresholded SDF for a rounded
/// one. `AntiAlias` feathers.
///
/// `None` is **not** handled here: it means "do not clip at all", and mapping
/// it to any rounding would clip. It is filtered by [`clip_is_disabled`] before
/// this is consulted. A render object choosing `Clip::None` pushes no clip
/// LAYER, which is what made this look unreachable — but `Canvas::clip_rect_with`
/// and its siblings emit a `DrawCommand` unconditionally, so the canvas path
/// reaches it with any mode the caller passes.
///
/// `AntiAliasWithSaveLayer` answers `false`, and that is right as far as this
/// question goes — the mode is anti-aliased. What distinguishes it from
/// `AntiAlias` is decided by [`clip_opens_a_layer`] instead: its coverage is
/// applied once, to a group composite, rather than per draw. `push_clip_rrect`
/// therefore never consults this function for that mode.
///
/// The CANVAS clip commands (`clip_rect` / `clip_rrect` / `clip_rsuperellipse`
/// in `commands`, the `DrawCommand` path) still do, and for them
/// the mode really is approximated by `AntiAlias`. The natural shape for it
/// on a canvas — clip anti-aliased, then `saveLayer` — would here be a
/// `save_layer_alpha(.., 255)`, but that layer composites at opacity 1.0 with a
/// white tint and `SrcOver`, which `LayerCompositor::pop_layer` reintegrates
/// rather than compositing, and a group composited that way is arithmetically
/// identical to drawing straight through. Tying the two commands together needs
/// a `DrawCommand` carrying the clip and the layer as one, which is a change to
/// the canvas vocabulary rather than to this backend, so the approximation
/// stands. No in-repo caller reaches it: `RenderClip` and `RenderPhysicalModel` both
/// paint through `PaintContext::with_clip_*`, which pushes a clip LAYER.
/// Whether a clip layer's mode asks for an offscreen around the clipped
/// subtree.
///
/// `AntiAliasWithSaveLayer` and nothing else. That mode renders the clipped
/// subtree into an offscreen so the group composites against the clip edge
/// ONCE; applying the coverage per draw instead makes the edge darker or more
/// opaque wherever the content overlaps itself, because each draw is attenuated
/// by the clip and then blended over an already-attenuated one. The offscreen
/// is also what isolates a destructive or advanced blend inside the clip from
/// the backdrop behind it — a semantic change, not a side effect.
///
/// Image filters preserve ordered nested layers, so this mode also opens an
/// offscreen inside a filter.
const fn clip_opens_a_layer(behavior: flui_painting::paint::Clip) -> bool {
    matches!(behavior, flui_painting::paint::Clip::AntiAliasWithSaveLayer)
}

/// Whether a clip command asks for no clipping at all.
///
/// `Clip::None` reaching a clip call is not a contradiction: the layer path
/// never emits one, but `Canvas::clip_rect_with` / `clip_rrect_with` /
/// `clip_rsuperellipse_with` push their command whatever mode they are given.
/// Honouring it means applying NO clip — the alternative, treating it as the
/// cheapest clip, clips content the caller asked to leave alone.
const fn clip_is_disabled(behavior: flui_painting::paint::Clip) -> bool {
    matches!(behavior, flui_painting::paint::Clip::None)
}

fn recorded_clip_op(op: flui_painting::paint::ClipOp) -> crate::record::clip_chain::ClipOp {
    match op {
        flui_painting::paint::ClipOp::Intersect => crate::record::clip_chain::ClipOp::Intersect,
        flui_painting::paint::ClipOp::Difference => crate::record::clip_chain::ClipOp::Difference,
    }
}

// ─── Compose flatten ──────────────────────────────────────────────────────────

/// Flatten a `Compose(Vec<ImageFilter>)` AST into an ordered `ImageFilterPass` vec.
///
/// Traverses `filters` depth-first, left-to-right (index 0 = innermost = applied
/// first).
/// Nested `Compose` nodes are recursed into at record time — the resulting `out`
/// vec is flat with no GPU-side recursion and no nested IR.
///
/// ## Variant mapping
///
/// - `Blur{σx,σy}` → [`ImageFilterPass::Blur`]
/// - `Dilate{r}` → [`ImageFilterPass::Morph`] (op: Dilate)
/// - `Erode{r}` → [`ImageFilterPass::Morph`] (op: Erode)
/// - `Matrix(m)` → [`ImageFilterPass::ColorMatrix`] (`m.values`)
/// - `ColorAdjust(a)` → [`ImageFilterPass::ColorMatrix`] (`a.to_color_matrix().values`)
/// - nested `Compose(inner)` → recurse (depth-first, index order preserved)
/// - `OverflowIndicator` (debug only) → [`ImageFilterPass::Identity`] + `tracing::debug!`
///   (index-faithful: never elide, never shift sibling positions)
///
/// ## No `_` catch-all
///
/// The inner `match` is exhaustive: adding a new `ImageFilter` variant forces
/// a compile error here, ensuring the flatten stays up-to-date.
pub(crate) fn flatten_compose(
    filters: &[flui_painting::paint::ImageFilter],
    matrix: &[f64; 16],
    out: &mut SmallVec<[ImageFilterPass; 4]>,
) -> Result<(), crate::record::command_ir::RecordError> {
    use flui_painting::paint::ImageFilter;
    for filter in filters {
        match filter {
            ImageFilter::Blur {
                sigma_x,
                sigma_y,
                tile_mode,
            } => {
                out.push(ImageFilterPass::Blur {
                    sigma_x: (*sigma_x as f32),
                    sigma_y: (*sigma_y as f32),
                    tile_mode: *tile_mode,
                });
            }
            ImageFilter::Dilate { radius } => {
                out.push(ImageFilterPass::Morph {
                    radius: (*radius as f32),
                    op: MorphOp::Dilate,
                });
            }
            ImageFilter::Erode { radius } => {
                out.push(ImageFilterPass::Morph {
                    radius: (*radius as f32),
                    op: MorphOp::Erode,
                });
            }
            ImageFilter::Matrix(matrix) => {
                out.push(ImageFilterPass::ColorMatrix(matrix.values));
            }
            ImageFilter::ColorAdjust(adjustment) => {
                out.push(ImageFilterPass::ColorMatrix(
                    adjustment.to_color_matrix().values,
                ));
            }
            ImageFilter::ColorLut(lut) => {
                out.push(ImageFilterPass::Lut(lut.clone()));
            }
            ImageFilter::Compose(inner_filters) => {
                // Depth-first recursion: inner_filters[0] is innermost at this level.
                flatten_compose(inner_filters, matrix, out)?;
            }
            ImageFilter::Transform {
                transform,
                sampling,
            } => out.push(transform_pass(transform, *sampling, matrix)?),
            #[cfg(debug_assertions)]
            ImageFilter::OverflowIndicator {
                overflow_h,
                overflow_v,
                ..
            } => {
                // Push Identity to preserve index positions — eliding would shift
                // sibling filter positions, changing the fold order.
                out.push(ImageFilterPass::Identity);
                tracing::debug!(
                    overflow_h,
                    overflow_v,
                    "flatten_compose(OverflowIndicator): no GPU pass for overflow \
                     indicator inside Compose; pushing Identity to preserve chain indices"
                );
            }
        }
    }
    Ok(())
}

/// The pass a transform filter lowers to under the 4x4 column-major
/// `matrix` that maps its layer to root device pixels.
fn transform_pass(
    transform: &flui_painting::paint::ImageTransform,
    sampling: flui_painting::paint::ImageSampling,
    matrix: &[f64; 16],
) -> Result<ImageFilterPass, crate::record::command_ir::RecordError> {
    use crate::record::command_ir::RecordError;
    let filter = crate::filters::resample::ResampleFilter::from_sampling(sampling).ok_or(
        RecordError::ImageFilter("a transform image filter has no lowering for this sampling"),
    )?;
    let map =
        crate::filters::resample::device_map(transform, matrix).map_err(RecordError::Geometry)?;
    Ok(ImageFilterPass::Resample { map, filter })
}
/// Reject nonfinite and lossy-to-zero parameters before narrowing to GPU values.
fn validate_image_filter_parameters(
    filter: &flui_painting::paint::ImageFilter,
) -> Result<(), crate::error::GeometryError> {
    use crate::error::GeometryError;
    use flui_painting::paint::ImageFilter;
    let validate = |value: f64| {
        if !value.is_finite() {
            return Err(GeometryError::NonFinite {
                context: "image filter parameter",
            });
        }
        if value < 0.0 {
            return Err(GeometryError::InvalidRadius);
        }
        if !(value as f32).is_finite() || (value > 0.0 && value as f32 == 0.0) {
            return Err(GeometryError::Unrepresentable {
                context: "image filter parameter",
            });
        }
        Ok(())
    };
    match filter {
        ImageFilter::Blur {
            sigma_x, sigma_y, ..
        } => {
            validate(*sigma_x)?;
            validate(*sigma_y)?;
        }
        ImageFilter::Dilate { radius } | ImageFilter::Erode { radius } => validate(*radius)?,
        ImageFilter::Compose(filters) => {
            for filter in filters {
                validate_image_filter_parameters(filter)?;
            }
        }
        _ => {}
    }
    Ok(())
}
