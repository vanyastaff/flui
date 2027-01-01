//! GPU draw-state stack: transform, scissor, and SDF clip.
//!
//! Each saved entry contains the complete transform and clip state.
//!
//! # Balance assertion
//!
//! The frame boundary (`FramePainter::reset_frame_state`) calls
//! `self.state.debug_assert_balanced()` **before** calling `self.state.reset()`.
//! The assertion logic lives in `GpuStateStack::debug_assert_balanced` so it
//! can be exercised in unit tests without a GPU.
//! No `Drop` assertion is provided: a panic during unwind would abort the process.

use std::cell::Cell;

use flui_foundation::geometry::{self, Offset, Point, RRect, Rect};

use crate::pixel_space::RootRect;
use crate::record::clip_chain::{ClipForm, ClipLinks, ClipOp, held_pixels};
use crate::record::clip_geometry::{ValidatedAffine, ValidatedClip};
use crate::record::clip_slot::ClipSlot;
use crate::record::ctm::Ctm;

mod fit;

pub(crate) use fit::{GridRect, NotSnapped, device_edges};

/// GPU draw state and complete snapshots for nested save/restore scopes.
///
/// `FramePainter` holds one `GpuStateStack` and delegates all
/// transform/scissor/clip mutation through it, keeping every draw method free
/// to read the current values without a whole-struct borrow conflict (all
/// accessors return owned values, never a borrow of the mutable stack).
#[derive(Debug)]
pub(crate) struct GpuStateStack {
    saved: Vec<SavedState>,
    current_clip_chain: crate::record::clip_chain::ClipChain,
    clip_pool: crate::record::clip_chain::ClipLinkPool,
    clip_groups: Vec<SavedState>,

    /// Current accumulated transform and the device grid under it
    /// (ADR-0425 §3). Identity at frame start.
    ///
    /// Composed in `f64`, the precision the display list records offsets in,
    /// and narrowed to `f32` only when read: a large ancestor offset and its
    /// child's nearly cancelling one keep their residual.
    ctm: Ctm,

    /// Current active scissor rectangle in physical pixels `(x, y, w, h)`.
    /// `None` means no axis-aligned scissor clip is active.
    current_scissor: crate::record::command_ir::ScissorRect,

    /// The slot of the innermost clip no scissor holds around a draw recorded now,
    /// [`ClipSlot::NONE`] without one ([`Self::active_clip`]).
    sdf_clip: ClipSlot,

    /// Whether a clip in force moves by a motion track ([`Self::hold_clip_links`]).
    clip_moves: bool,

    /// Whether a scissor, an SDF clip, a clip link or a clip group was
    /// installed since [`Self::take_clip_opened`] last read it: a chunk that
    /// opened none recorded every draw under the clip it was entered with,
    /// which is what the recording cache replays it under. A `restore` opens
    /// nothing; it returns to a state already seen.
    clip_opened: bool,

    /// Whether [`Self::is_cut`] was asked since [`Self::take_cut_asked`] last read it: a chunk with
    /// a draw recorded by that answer stands under a clip that gives the same one.
    cut_asked: Cell<bool>,

    /// The depth a `restore` may not pop below: the depth an open chunk was
    /// entered at, so a list with more restores than saves cannot pop the
    /// walk's saves around it (ADR-0463 §1). `0` outside a chunk.
    floor: usize,
}

/// The state a chunk or an effect's entry began in, which
/// [`GpuStateStack::rewind`] reinstalls whatever the recording since did.
#[derive(Debug, Clone)]
pub(crate) struct StateMark {
    saved: usize,
    clip_groups: usize,
    state: SavedState,
    floor: usize,
}

impl StateMark {
    /// The save depth at the mark.
    pub(crate) fn depth(&self) -> usize {
        self.saved
    }
}

#[derive(Debug, Clone)]
struct SavedState {
    clip_chain: crate::record::clip_chain::ClipChain,
    transform: Ctm,
    scissor: crate::record::command_ir::ScissorRect,
    sdf_clip: ClipSlot,
    clip_moves: bool,
}

impl GpuStateStack {
    /// Separate inherited coverage and culling from the child-local suffix.
    /// This stack is independent of canvas Save/Restore and never changes CTM.
    pub(crate) fn begin_clip_group(&mut self) -> crate::record::clip_chain::ClipChain {
        self.clip_opened = true;
        let parent = std::mem::take(&mut self.current_clip_chain);
        self.clip_groups.push(SavedState {
            clip_chain: parent.clone(),
            transform: self.ctm,
            scissor: self.current_scissor,
            sdf_clip: self.sdf_clip,
            clip_moves: self.clip_moves,
        });
        self.current_scissor = None;
        self.sdf_clip = ClipSlot::NONE;
        parent
    }

    /// Gives the group just begun its parent's hardware scissor back, for a
    /// group whose children draw straight into the parent (a layer that
    /// changes nothing where it composites): the scissor, a partial frame's
    /// damage, cuts them as it would cut the group.
    pub(crate) fn keep_group_scissor(&mut self) {
        self.clip_opened = true;
        if let Some(parent) = self.clip_groups.last() {
            self.current_scissor = parent.scissor;
        }
    }

    pub(crate) fn end_clip_group(&mut self) {
        self.clip_opened = true;
        if let Some(parent) = self.clip_groups.pop() {
            self.current_clip_chain = parent.clip_chain;
            self.current_scissor = parent.scissor;
            self.sdf_clip = parent.sdf_clip;
            self.clip_moves = parent.clip_moves;
        }
    }

    pub(crate) fn clip_chain(&self) -> crate::record::clip_chain::ClipChain {
        self.current_clip_chain.clone()
    }

    pub(crate) fn clip_chain_ref(&self) -> &crate::record::clip_chain::ClipChain {
        &self.current_clip_chain
    }

    /// Whether a clip was installed since the last call, which clears it.
    pub(crate) fn take_clip_opened(&mut self) -> bool {
        std::mem::take(&mut self.clip_opened)
    }

    /// Whether the clip in force leaves parts of pixels. The answer is noted
    /// ([`Self::take_cut_asked`]), since the draw it decides is right under such a clip alone.
    pub(crate) fn is_cut(&self) -> bool {
        self.cut_asked.set(true);
        self.current_clip_chain.has_antialias()
    }

    /// Whether a draw was recorded by [`Self::is_cut`] since the last call, which clears it.
    pub(crate) fn take_cut_asked(&self) -> bool {
        self.cut_asked.take()
    }

    /// The transform in force as a link of the chain holds it: a slot made from
    /// it is the one [`ClipForm::slot_of`](crate::record::clip_chain::ClipForm::slot_of)
    /// answers for that link.
    fn clip_mapping(&self) -> glam::DMat4 {
        let in_force = *self.ctm.draw();
        ValidatedAffine::try_new(in_force).map_or(in_force, ValidatedAffine::matrix)
    }

    /// Links `shape` under the transform in force, which it answers.
    pub(crate) fn append_clip(
        &mut self,
        shape: ValidatedClip,
        op: ClipOp,
        hard: bool,
        budget: &mut crate::record::budget::RecordingBudget,
    ) -> Result<ValidatedAffine, crate::record::command_ir::RecordError> {
        self.clip_opened = true;
        let affine = ValidatedAffine::try_new(*self.ctm.draw())
            .map_err(crate::record::command_ir::RecordError::Geometry)?;
        self.current_clip_chain = self.current_clip_chain.append_pooled(
            shape,
            affine,
            op,
            hard,
            budget,
            ClipLinks {
                pool: &mut self.clip_pool,
                moves: self.clip_moves,
            },
        )?;
        Ok(affine)
    }

    /// Keeps every link of the clips recorded until the `restore` of the scope in force, those that
    /// repeat the one above them too, for a clip that a motion track moves. A tick damages what the
    /// clip shows otherwise (ADR-0530); were a link left out as the clip comes to stand where a clip
    /// above or below it does, a slot would cut what a mask did at the tick before, and at corners
    /// that no damage holds.
    pub(crate) const fn hold_clip_links(&mut self) {
        self.clip_moves = true;
    }

    pub(crate) fn recycle_frame_clips(&mut self) {
        self.current_clip_chain = crate::record::clip_chain::ClipChain::default();
        self.clip_groups.clear();
        self.saved.clear();
        self.clip_pool.recycle_frame();
    }

    pub(crate) fn clear_clip_pool(&mut self) {
        self.clip_pool.clear();
    }

    pub(crate) fn clip_pool_mut(&mut self) -> &mut crate::record::clip_chain::ClipLinkPool {
        &mut self.clip_pool
    }

    /// Construct a pristine stack with identity transform, no scissor, and no SDF clips.
    pub(crate) fn new() -> Self {
        Self {
            saved: Vec::new(),
            current_clip_chain: crate::record::clip_chain::ClipChain::default(),
            clip_pool: crate::record::clip_chain::ClipLinkPool::default(),
            clip_groups: Vec::new(),
            ctm: Ctm::IDENTITY,
            current_scissor: None,
            sdf_clip: ClipSlot::NONE,
            clip_moves: false,
            clip_opened: false,
            cut_asked: Cell::new(false),
            floor: 0,
        }
    }

    /// The state in force now, with the depths of both stacks: the entry of
    /// a chunk or an effect.
    pub(crate) fn mark(&self) -> StateMark {
        StateMark {
            saved: self.saved.len(),
            clip_groups: self.clip_groups.len(),
            state: SavedState {
                clip_chain: self.current_clip_chain.clone(),
                transform: self.ctm,
                scissor: self.current_scissor,
                sdf_clip: self.sdf_clip,
                clip_moves: self.clip_moves,
            },
            floor: self.floor,
        }
    }

    /// Refuses a `restore` below `mark`'s depth until [`Self::rewind`] with
    /// the same mark gives the floor back.
    pub(crate) fn hold_floor(&mut self, mark: &StateMark) {
        self.floor = mark.saved;
    }

    /// Reinstalls the state `mark` was taken in: both stacks back to their
    /// depths there, the transform, scissor, SDF clip and clip chain as they
    /// were, and the floor as it was. A stack below its depth at the mark
    /// cannot be, since [`Self::hold_floor`] refuses the restore that would
    /// get it there.
    pub(crate) fn rewind(&mut self, mark: &StateMark) {
        debug_assert!(
            self.saved.len() >= mark.saved && self.clip_groups.len() >= mark.clip_groups,
            "BUG: a recording popped below the state it was entered with"
        );
        self.saved.truncate(mark.saved);
        self.clip_groups.truncate(mark.clip_groups);
        self.current_clip_chain = mark.state.clip_chain.clone();
        self.ctm = mark.state.transform;
        self.current_scissor = mark.state.scissor;
        self.sdf_clip = mark.state.sdf_clip;
        self.clip_moves = mark.state.clip_moves;
        self.floor = mark.floor;
    }

    // =========================================================================
    // Frame boundary
    // =========================================================================

    /// Reset all stacks and cached values to the pristine frame-start state.
    ///
    /// The caller (`FramePainter::reset_frame_state`) is responsible for
    /// asserting `depth() == 0` **before** calling this method.
    pub(crate) fn reset(&mut self) {
        self.current_clip_chain = crate::record::clip_chain::ClipChain::default();
        self.clip_groups.clear();
        self.current_scissor = None;
        self.sdf_clip = ClipSlot::NONE;
        self.clip_moves = false;
        // Identity is the construction-time value. Reset to the same initial
        // value so no cross-frame CTM leak can occur.
        self.ctm = Ctm::IDENTITY;
        self.saved.clear();
        self.floor = 0;
    }

    // =========================================================================
    // Depth query
    // =========================================================================

    /// Current save-stack depth — equals `saved.len()`, the single
    /// source of truth. No parallel counter is maintained.
    #[inline]
    pub(crate) fn depth(&self) -> usize {
        self.saved.len()
    }

    /// Assert that the save/restore stack is balanced (depth == 0).
    ///
    /// Called by `FramePainter::reset_frame_state` at the frame boundary,
    /// **before** `reset()`, to catch mismatched save/restore pairs.
    ///
    /// The logic lives here (rather than inline in `reset_frame_state`) so
    /// that unit tests can exercise it without a GPU: construct a
    /// `GpuStateStack`, drive it into an unbalanced state, call this method,
    /// and observe the panic via `#[should_panic]`.
    ///
    /// Compiled out in release builds (`debug_assert!`).
    pub(crate) fn debug_assert_balanced(&self) {
        debug_assert!(
            self.clip_groups.is_empty(),
            "unbalanced clip groups at frame boundary"
        );
        debug_assert!(
            self.saved.is_empty(),
            "unbalanced save/restore at frame boundary: depth={}",
            self.depth()
        );
    }

    // =========================================================================
    // Save / restore
    // =========================================================================

    /// Save the complete transform and clip state for a nested drawing scope.
    pub(crate) fn save(&mut self) {
        #[cfg(debug_assertions)]
        tracing::trace!("GpuStateStack::save: depth={}", self.saved.len());

        self.saved.push(SavedState {
            clip_chain: self.current_clip_chain.clone(),
            transform: self.ctm,
            scissor: self.current_scissor,
            sdf_clip: self.sdf_clip,
            clip_moves: self.clip_moves,
        });
    }

    /// Restore the transform and clip state of the enclosing drawing scope.
    ///
    /// Logs a warning on underflow (no matching `save()`) and returns early
    /// without mutating state.
    pub(crate) fn restore(&mut self) {
        if self.saved.len() <= self.floor {
            // Unconditional: an unbalanced `restore` is a caller bug whose
            // symptom (wrong transforms for the rest of the frame) is far
            // from its cause, and a release build is where it is seen.
            tracing::warn!(
                floor = self.floor,
                "GpuStateStack::restore: no save above the floor"
            );
            return;
        }
        let saved = self
            .saved
            .pop()
            .expect("BUG: a stack above its floor holds a save");

        self.current_clip_chain = saved.clip_chain;
        self.ctm = saved.transform;
        self.current_scissor = saved.scissor;
        self.sdf_clip = saved.sdf_clip;
        self.clip_moves = saved.clip_moves;

        #[cfg(debug_assertions)]
        tracing::trace!("GpuStateStack::restore: depth={}", self.saved.len());
    }

    // =========================================================================
    // Transform mutators
    // =========================================================================

    /// Post-multiply the CTM by a translation at rest.
    pub(crate) fn translate(&mut self, offset: Offset<f64>) {
        #[cfg(debug_assertions)]
        tracing::trace!("GpuStateStack::translate: offset={:?}", offset);

        self.ctm.concat(
            &glam::DMat4::from_translation(glam::dvec3(offset.dx, offset.dy, 0.0)),
            flui_layer::TransformMotion::AtRest,
        );
    }

    /// Post-multiply the CTM by a Z-axis rotation at rest.
    #[cfg(test)]
    pub(crate) fn rotate(&mut self, angle_radians: f32) {
        #[cfg(debug_assertions)]
        tracing::trace!("GpuStateStack::rotate: angle={}", angle_radians);

        self.ctm.concat(
            &glam::DMat4::from_rotation_z(f64::from(angle_radians)),
            flui_layer::TransformMotion::AtRest,
        );
    }

    /// Post-multiply the CTM by an arbitrary matrix with the motion its
    /// driver states (ADR-0425 §3): the whole matrix, so a skew or a
    /// perspective row survives. `Matrix4` and `glam::DMat4` are both
    /// column-major `[f64; 16]`; the conversion is a reinterpretation of the
    /// sixteen values, the inverse of [`Self::current_transform_matrix`].
    pub(crate) fn concat(
        &mut self,
        matrix: &flui_foundation::geometry::Matrix4,
        motion: flui_layer::TransformMotion,
    ) {
        #[cfg(debug_assertions)]
        tracing::trace!(?motion, "GpuStateStack::concat: matrix={:?}", matrix);

        self.ctm
            .concat(&glam::DMat4::from_cols_array(&matrix.m), motion);
    }

    /// Enters the offscreen `to_texels` takes a picture to: on the grid of its texels, or on none
    /// for a picture that `is_resampled` on its way to the screen (ADR-0430 §1, ADR-0568 §3).
    pub(crate) fn enter_offscreen(
        &mut self,
        to_texels: &flui_foundation::geometry::Matrix4,
        is_resampled: bool,
    ) {
        let matrix = glam::DMat4::from_cols_array(&to_texels.m);
        if is_resampled {
            self.ctm.concat_resampled(&matrix);
        } else {
            self.ctm
                .concat(&matrix, flui_layer::TransformMotion::AtRest);
        }
    }

    /// The transform and grid in force, which [`Self::set_ctm`] reinstalls.
    #[inline]
    pub(crate) const fn ctm(&self) -> Ctm {
        self.ctm
    }

    /// Reinstall a transform and grid [`Self::ctm`] read, without undoing
    /// clip mutations made since: how a command's transform, installed
    /// outside the save stack, gives back the one it replaced.
    pub(crate) fn set_ctm(&mut self, ctm: Ctm) {
        self.ctm = ctm;
    }

    /// Post-multiply the CTM by a scale at rest.
    #[cfg(test)]
    pub(crate) fn scale(&mut self, sx: f32, sy: f32) {
        #[cfg(debug_assertions)]
        tracing::trace!("GpuStateStack::scale: sx={}, sy={}", sx, sy);

        self.ctm.concat(
            &glam::DMat4::from_scale(glam::dvec3(f64::from(sx), f64::from(sy), 1.0)),
            flui_layer::TransformMotion::AtRest,
        );
    }

    // =========================================================================
    // Transform reads (Copy — no borrow conflict with mutable draw state)
    // =========================================================================

    /// The matrix a draw is mapped by as a `glam::Mat4`.
    ///
    /// Returns by **copy** so callers can read the transform then mutate other
    /// painter fields (e.g. `current_segment`) without a borrow conflict.
    #[inline]
    pub(crate) fn current_transform(&self) -> glam::Mat4 {
        self.ctm.draw().as_mat4()
    }

    /// The matrix a draw is mapped by as a
    /// [`flui_foundation::geometry::Matrix4`] (column-major).
    ///
    /// Both `glam::DMat4` and `flui_foundation::geometry::Matrix4` are column-major
    /// `[f64; 16]`, so the conversion is a direct reinterpret of the 16 values, at full
    /// precision. Transform baking and HiDPI device sizing depend on that layout.
    pub(crate) fn current_transform_matrix(&self) -> flui_foundation::geometry::Matrix4 {
        flui_foundation::geometry::Matrix4 {
            m: self.ctm.draw().to_cols_array(),
        }
    }

    /// Apply the drawing matrix to a local-space point and return the
    /// screen-space result.
    pub(crate) fn apply_transform(&self, point: Point<f64>) -> Point<f64> {
        let p = *self.ctm.draw() * glam::dvec4(point.x, point.y, 0.0, 1.0);
        Point::new(p.x, p.y)
    }

    /// Maximum basis-vector length of the CTM's 2D linear part.
    ///
    /// Mirrors Impeller `Matrix::GetMaxBasisLengthXY`: the larger of the two
    /// column-vector lengths of the upper-left 2×2. The tessellator uses this
    /// to budget curve-flattening tolerance at the correct magnification.
    ///
    /// **Do not use this for device-area thresholds.** Under anisotropic scale
    /// (e.g. `scale(0.5, 10)`) `max_scale()` returns 10, squaring to 100,
    /// while the true area scale, the absolute determinant of that 2×2, is 5.
    pub(crate) fn max_scale(&self) -> f32 {
        let m = self.current_transform();
        // Preserve NaN propagation: hypot(infinity, NaN) alone is infinity.
        let col_x = if m.x_axis.x.is_nan() || m.x_axis.y.is_nan() {
            f32::NAN
        } else {
            m.x_axis.x.hypot(m.x_axis.y)
        };
        let col_y = if m.y_axis.x.is_nan() || m.y_axis.y.is_nan() {
            f32::NAN
        } else {
            m.y_axis.x.hypot(m.y_axis.y)
        };
        col_x.max(col_y)
    }

    /// What the current transform makes of a draw's Gaussian of `sigma` local units: a blur is
    /// measured in the space it is drawn in and carried by the map whole (ADR-0545 §1). `None`
    /// where it has no finite, positive deviation along both device axes.
    pub(crate) fn carried_blur(&self, sigma: f64) -> Option<flui_painting::paint::DeviceKernel> {
        let sigma = flui_painting::paint::FilterLength::try_new(sigma).ok()?;
        let blur = flui_painting::paint::ImageFilter::device_sigma(
            [sigma; 2],
            &self.current_transform_matrix(),
        );
        blur.lengths()
            .iter()
            .all(|length| length.is_finite() && *length > 0.0)
            .then_some(blur)
    }

    // =========================================================================
    // Scissor / SDF clip reads (Copy)
    // =========================================================================

    /// Current scissor rectangle in physical pixels `(x, y, w, h)`.
    ///
    /// Returns by **copy**.
    #[inline]
    pub(crate) fn current_scissor(&self) -> crate::record::command_ir::ScissorRect {
        self.current_scissor
    }

    /// The pixels the scissors in force under the first `groups` open clip
    /// groups admit together, the one in force now included when `groups`
    /// reaches every open group; `None` when none of them sets one. A group
    /// begins with no scissor of its own, so its parent's is in the group's
    /// saved state.
    pub(crate) fn scissor_through(&self, groups: usize) -> crate::record::command_ir::ScissorRect {
        let current = if groups >= self.clip_groups.len() {
            self.current_scissor
        } else {
            None
        };
        self.clip_groups
            .iter()
            .take(groups)
            .filter_map(|group| group.scissor)
            .chain(current)
            .reduce(crate::pixel_space::RootRect::intersection)
    }

    // =========================================================================
    // Clip mutators
    // =========================================================================

    /// A rectangle clip of content (ADR-0425 §4): its link, and for an
    /// intersection what its draws are cut by, both made from one rectangle.
    /// On a `Direct` grid that is `rect` with its edges on the grid.
    ///
    /// Where the rectangle leaves whole pixels ([`held_pixels`]) the scissor is
    /// those pixels: a clip ending at column 10.75 keeps column 10 and one
    /// starting at 0.75 drops column 0. Every other, a turned rectangle or an
    /// antialiased one with an edge inside a pixel, is a slot of square corners,
    /// or the chain's mask, inside a scissor that covers it.
    ///
    /// Membership keeps signed coordinates outside the viewport. Replay
    /// intersects it with the actual attachment, including filter input halos.
    pub(crate) fn clip_content_rect(
        &mut self,
        rect: Rect<f64>,
        op: ClipOp,
        hard: bool,
        budget: &mut crate::record::budget::RecordingBudget,
    ) -> Result<(), crate::record::command_ir::RecordError> {
        let rect = self.fit_rect_bounds(rect);
        let shape =
            ValidatedClip::rect(rect).map_err(crate::record::command_ir::RecordError::Geometry)?;
        let affine = self.append_clip(shape, op, hard, budget)?;
        if op == ClipOp::Intersect {
            if let Some(pixels) = held_pixels(rect, affine, hard) {
                self.commit_scissor(Self::recorded_scissor(pixels));
            } else {
                self.sdf_clip = ClipForm::slot_of(&ValidatedClip::Rect(rect), affine, hard)
                    .unwrap_or(ClipSlot::NONE);
                self.clip_rect_enclosing(rect);
            }
        }
        Ok(())
    }

    /// `rect` on the device grid, the rectangle a rectangle clip's link
    /// holds (ADR-0425 §4); as it is off the grid or thinner than a device
    /// pixel.
    pub(crate) fn fit_rect_bounds(&self, rect: Rect<f64>) -> Rect<f64> {
        self.fit_edges(rect).map_or(rect, |fitted| fitted.local())
    }

    /// `rrect` with its bounds on the grid and its radii as recorded, the
    /// shape a rounded clip's link, slot and scissor are made from
    /// (ADR-0425 §4); as it is off the grid or thinner than a device pixel.
    pub(crate) fn fit_rrect_bounds(&self, rrect: RRect) -> RRect {
        match self.fit_edges(rrect.rect) {
            Ok(fitted) => RRect {
                rect: fitted.local(),
                ..rrect
            },
            Err(_) => rrect,
        }
    }

    /// `rse` with its bounds on the grid and its radii as recorded, as
    /// [`Self::fit_rrect_bounds`] does for a rounded rectangle.
    pub(crate) fn fit_rsuperellipse_bounds(
        &self,
        rse: flui_foundation::geometry::RSuperellipse,
    ) -> flui_foundation::geometry::RSuperellipse {
        match self.fit_edges(rse.outer_rect()) {
            Ok(fitted) => flui_foundation::geometry::RSuperellipse::from_rect_and_corners(
                fitted.local(),
                rse.tl_radius(),
                rse.tr_radius(),
                rse.br_radius(),
                rse.bl_radius(),
            ),
            Err(_) => rse,
        }
    }

    /// Set an axis-aligned scissor clip rounded OUTWARD to the pixel grid.
    ///
    /// For a clip whose shape a slot or a mask cuts by, and whose scissor only
    /// bounds the pixels that are asked. The box is therefore a superset of the
    /// shape: an edge rounded inward would take away a column or a row the shape
    /// covers in part.
    ///
    /// The growth happens HERE, after the transform, and cannot be done by the
    /// caller: the scissor is derived from the transformed corners
    /// ([`Self::fit_cover`]), so a clip rect the caller has already grown to
    /// whole pixels is re-fractioned by any translation with a fractional
    /// part.
    pub(crate) fn clip_rect_enclosing(&mut self, rect: Rect<f64>) {
        let scissor = Self::recorded_scissor(Self::raw(self.fit_cover(rect)));
        self.commit_scissor(scissor);
    }

    /// Preserve signed device coordinates; replay clips against its attachment.
    fn recorded_scissor(rect: Rect<f64>) -> RootRect {
        // All admitted filter frames lie within the exact f32 integer lattice
        // (2^24). Clamp BOTH edges to a wider conservative range before deriving
        // u32 extents; saturating an extent alone could erase an enclosing clip.
        const COORD_LIMIT: i64 = (1 << 30) - 1;
        let x = (rect.left() as i64).clamp(-COORD_LIMIT, COORD_LIMIT);
        let y = (rect.top() as i64).clamp(-COORD_LIMIT, COORD_LIMIT);
        let right = (rect.right() as i64).clamp(-COORD_LIMIT, COORD_LIMIT);
        let bottom = (rect.bottom() as i64).clamp(-COORD_LIMIT, COORD_LIMIT);
        RootRect::new(
            x,
            y,
            right.saturating_sub(x).clamp(0, i64::from(u32::MAX)) as u32,
            bottom.saturating_sub(y).clamp(0, i64::from(u32::MAX)) as u32,
        )
    }

    /// A covering bound as the raw device rectangle a scissor is recorded from.
    fn raw(rect: Rect<geometry::DeviceCoord>) -> Rect<f64> {
        Rect::from_ltrb(
            rect.left().get(),
            rect.top().get(),
            rect.right().get(),
            rect.bottom().get(),
        )
    }

    /// Intersect membership without clipping a foreground filter's input halo.
    fn commit_scissor(&mut self, scissor: RootRect) {
        let new_scissor = self
            .current_scissor
            .map_or(scissor, |current| scissor.intersection(current));
        self.current_scissor = Some(new_scissor);
        self.clip_opened = true;
        #[cfg(debug_assertions)]
        tracing::trace!(?new_scissor, "recorded device scissor");
    }

    /// Clip to a rounded rectangle: its scissor, and the slot of its shape. A
    /// draw carries one slot, so the slot of a clip above is replaced.
    pub(crate) fn clip_rrect(&mut self, rrect: RRect, hard: bool) {
        self.clip_opened = true;
        self.sdf_clip =
            ClipSlot::rrect(rrect, &self.clip_mapping(), hard).unwrap_or(ClipSlot::NONE);

        // The scissor is the clip's bounding box, covering every pixel the
        // clip touches (ADR-0098 §6): the slot, or the chain's mask where a
        // mask is nearer the shape, does the exact work, so the scissor must
        // not cut the feathered fringe on either side. Snapping the edges here
        // instead drops a half-covered edge column the clip would have
        // feathered.
        self.clip_rect_enclosing(rrect.rect);
    }

    /// Clip to a rounded superellipse (the iOS squircle): its scissor, and the
    /// slot of its shape, as [`Self::clip_rrect`] does.
    pub(crate) fn clip_rsuperellipse(
        &mut self,
        rse: flui_foundation::geometry::RSuperellipse,
        hard: bool,
    ) {
        self.clip_opened = true;
        self.sdf_clip =
            ClipSlot::rsuperellipse(rse, &self.clip_mapping(), hard).unwrap_or(ClipSlot::NONE);

        // Covering, for the reason spelled out in `clip_rrect`.
        self.clip_rect_enclosing(rse.outer_rect());
    }

    /// Whether a draw recorded now carries its clip in a slot.
    #[inline]
    pub(crate) fn has_sdf_clip(&self) -> bool {
        !self.active_clip().is_none()
    }

    /// The slot a draw recorded now carries, [`ClipSlot::NONE`] where no
    /// clip installed one and where a mask is what cuts the draw: a
    /// draw the clip holds whole reads no mask, and a slot that is not the
    /// clip would cut it.
    ///
    /// Instanced primitives intern it into the segment `ClipTable`;
    /// tessellated geometry, which has no instance slot, reads it directly for
    /// its batch uniform.
    #[inline]
    pub(crate) fn active_clip(&self) -> ClipSlot {
        match self.current_clip_chain.form() {
            ClipForm::Mask => ClipSlot::NONE,
            ClipForm::Unclipped | ClipForm::Scissor | ClipForm::Slot => self.sdf_clip,
        }
    }
}

// =============================================================================
// Tests
// =============================================================================

#[cfg(test)]
mod tests {
    use super::*;

    fn identity_stack() -> GpuStateStack {
        GpuStateStack::new()
    }

    // =========================================================================
    // Scissor snapping correctness
    // =========================================================================

    /// A hard rectangle clip keeps a pixel exactly when its centre is inside,
    /// and its scissor is the clip, on the device grid and off it. On the grid
    /// edges snap to the nearest pixel boundary, ties toward +∞ (ADR-0098 §6);
    /// off it a centre on the first edge is inside and one on the last is not,
    /// as a mask samples it.
    ///
    /// Red-check: truncating every edge gives `(0, 0, 10, 10)` for the identity
    /// row, keeping column 0 whose centre is outside and dropping column 10
    /// whose centre is inside.
    /// ```diff
    /// src/record/clip_chain.rs
    /// -    let [first, last] = corners_of(bounds).map(|corner| (corner - 0.5).ceil());
    /// +    let [first, last] = corners_of(bounds).map(|corner| corner.trunc());
    /// ```
    /// A scissor that covers the rectangle keeps column 10 of the row that ends
    /// at 10.4.
    /// ```diff
    /// src/record/state_stack.rs
    /// -            if let Some(pixels) = held_pixels(rect, affine, hard) {
    /// +            if let Some(pixels) = held_pixels(rect, affine, hard).filter(|_| false) {
    /// ```
    /// Edges told in `f64` and not on a mask's grid begin the row from
    /// 27.500000000000004 at column 28.
    /// ```diff
    /// src/record/clip_chain.rs
    /// -        on_grid(dvec2(bounds.left(), bounds.top())),
    /// -        on_grid(dvec2(bounds.right(), bounds.bottom())),
    /// +        dvec2(bounds.left(), bounds.top()),
    /// +        dvec2(bounds.right(), bounds.bottom()),
    /// ```
    /// With the rounding of a cosine left in the matrix, the quarter turned row
    /// is no scissor.
    /// ```diff
    /// src/record/clip_geometry.rs
    /// -            (across.x, down.y) = (0.0, 0.0);
    /// ```
    #[test]
    fn a_hard_rect_clip_keeps_the_pixels_whose_centres_are_inside() {
        use flui_foundation::geometry::Matrix4;
        use flui_layer::TransformMotion::{AtRest, Moving};

        let rows = [
            (
                "at rest",
                Matrix4::IDENTITY,
                AtRest,
                Rect::from_ltrb(0.75, 0.75, 10.75, 10.75),
                RootRect::new(1, 1, 10, 10),
            ),
            (
                "between two pixels",
                Matrix4::IDENTITY,
                AtRest,
                Rect::from_ltrb(0.5, 0.5, 10.5, 10.5),
                RootRect::new(1, 1, 10, 10),
            ),
            (
                "scaled by two, from 0.7 to 10.7",
                Matrix4::translation(0.1, 0.1, 0.0) * Matrix4::scaling(2.0, 2.0, 1.0),
                AtRest,
                Rect::from_ltrb(0.3, 0.3, 5.3, 5.3),
                RootRect::new(1, 1, 10, 10),
            ),
            (
                "in motion, to 110.00000000000001",
                Matrix4::scaling(1.1, 1.1, 1.0),
                Moving,
                Rect::from_ltrb(10.0, 10.0, 100.0, 100.0),
                RootRect::new(11, 11, 99, 99),
            ),
            (
                "in motion, from 5.2 to 10.4",
                Matrix4::scaling(1.3, 1.3, 1.0),
                Moving,
                Rect::from_ltrb(4.0, 4.0, 8.0, 8.0),
                RootRect::new(5, 5, 5, 5),
            ),
            (
                "in motion, through centres",
                Matrix4::scaling(1.5, 1.5, 1.0),
                Moving,
                Rect::from_ltrb(3.0, 3.0, 5.0, 5.0),
                RootRect::new(4, 4, 3, 3),
            ),
            (
                "in motion, from 27.500000000000004 to 49.50000000000001",
                Matrix4::scaling(1.1, 1.1, 1.0),
                Moving,
                Rect::from_ltrb(25.0, 25.0, 45.0, 45.0),
                RootRect::new(27, 27, 22, 22),
            ),
            (
                "mirrored, from -10.75 to -0.75",
                Matrix4::scaling(-1.0, 1.0, 1.0),
                AtRest,
                Rect::from_ltrb(0.75, 0.75, 10.75, 10.75),
                RootRect::new(-11, 1, 10, 10),
            ),
            (
                "a quarter turned",
                Matrix4::rotation_z(std::f64::consts::FRAC_PI_2),
                AtRest,
                Rect::from_ltrb(2.0, 3.25, 6.0, 9.75),
                RootRect::new(-10, 2, 7, 4),
            ),
            (
                "half round",
                Matrix4::rotation_z(std::f64::consts::PI),
                AtRest,
                Rect::from_ltrb(2.0, 3.25, 6.0, 9.75),
                RootRect::new(-6, -10, 4, 7),
            ),
        ];
        for (what, transform, motion, rect, kept) in rows {
            let mut stack = identity_stack();
            let mut budget = crate::record::budget::RecordingBudget::new(1 << 20, 1 << 20);
            stack.concat(&transform, motion);
            stack
                .clip_content_rect(rect, ClipOp::Intersect, true, &mut budget)
                .expect("a finite rectangle records");
            assert_eq!(stack.current_scissor(), Some(kept), "{what}");
            let chain = stack.clip_chain_ref();
            assert_eq!(chain.form(), ClipForm::Scissor, "{what}");
            let pixels = chain.root_pixels().expect("the clip is finite");
            assert_eq!(pixels, Some(kept.bounds()), "{what}");
        }

        let mut outside = identity_stack();
        let mut budget = crate::record::budget::RecordingBudget::new(1 << 20, 1 << 20);
        for (rect, kept) in [
            (
                Rect::from_ltrb(-12.0, -8.0, 72.0, 80.0),
                RootRect::new(-12, -8, 84, 88),
            ),
            (
                Rect::from_ltrb(-6.0, -20.0, 70.0, 75.0),
                RootRect::new(-6, -8, 76, 83),
            ),
        ] {
            outside
                .clip_content_rect(rect, ClipOp::Intersect, true, &mut budget)
                .expect("a finite rectangle records");
            assert_eq!(outside.current_scissor(), Some(kept));
        }
    }

    /// The box of a `RotatedBox`, turned about the middle of its place, lies on
    /// the pixels its place does, though the sine of a half turn and the way
    /// there and back leave its edges at a value like -8.9e-16. So an
    /// antialiased clip to it is a scissor with no edge to blend, and a rounded
    /// one leaves nothing outside those pixels.
    ///
    /// Red-check: with the edges told in `f64` and not on a mask's grid, the
    /// boxes whose edge comes back beside 0 take a slot.
    /// ```diff
    /// src/record/clip_chain.rs
    /// -        on_grid(dvec2(bounds.left(), bounds.top())),
    /// -        on_grid(dvec2(bounds.right(), bounds.bottom())),
    /// +        dvec2(bounds.left(), bounds.top()),
    /// +        dvec2(bounds.right(), bounds.bottom()),
    /// ```
    /// A rounded clip to one, told so, holds a column or a row more.
    /// ```diff
    /// src/record/clip_chain.rs
    /// -        let low = on_grid(dvec2(bounds.left(), bounds.top()))
    /// +        let low = dvec2(bounds.left(), bounds.top())
    /// ```
    #[test]
    fn a_box_turned_onto_whole_pixels_is_a_scissor() {
        use std::f64::consts::FRAC_PI_2;

        use crate::record::clip_geometry::ValidatedClip;
        use flui_foundation::geometry::Matrix4;

        for turns in 0..4_u32 {
            for (width, height) in (10_u32..400)
                .step_by(7)
                .zip((10_u32..400).rev().step_by(11))
            {
                let place = if turns.is_multiple_of(2) {
                    (width, height)
                } else {
                    (height, width)
                };
                let middle =
                    |(across, down): (u32, u32)| (f64::from(across) / 2.0, f64::from(down) / 2.0);
                let (to, from) = (middle(place), middle((width, height)));
                let mut stack = identity_stack();
                let mut budget = crate::record::budget::RecordingBudget::new(1 << 20, 1 << 20);
                stack.concat(
                    &(Matrix4::translation(to.0, to.1, 0.0)
                        * Matrix4::rotation_z(FRAC_PI_2 * f64::from(turns))
                        * Matrix4::translation(-from.0, -from.1, 0.0)),
                    flui_layer::TransformMotion::AtRest,
                );
                let child = Rect::from_ltrb(0.0, 0.0, f64::from(width), f64::from(height));
                stack.save();
                stack
                    .clip_content_rect(child, ClipOp::Intersect, false, &mut budget)
                    .expect("a finite rectangle records");
                let what = format!("{width} by {height}, {turns} turns");
                assert_eq!(
                    stack.current_scissor(),
                    Some(RootRect::new(0, 0, place.0, place.1)),
                    "{what}"
                );
                let chain = stack.clip_chain_ref();
                assert_eq!(chain.form(), ClipForm::Scissor, "{what}");
                assert!(!chain.has_antialias(), "{what}");

                stack.restore();
                stack
                    .append_clip(
                        ValidatedClip::rrect(RRect::from_rect_circular(child, 4.0))
                            .expect("a finite shape"),
                        ClipOp::Intersect,
                        false,
                        &mut budget,
                    )
                    .expect("the link records");
                assert_eq!(
                    stack
                        .clip_chain_ref()
                        .root_pixels()
                        .expect("the clip is finite"),
                    Some(RootRect::new(0, 0, place.0, place.1).bounds()),
                    "{what}, rounded"
                );
            }
        }
    }

    /// A rounded clip installs the slot of its shape where a slot is near it. A
    /// chain of one such link, rectangles a scissor holds aside, is the
    /// chain whose draws need no mask (ADR-0489).
    #[test]
    fn a_rounded_clip_installs_the_slot_of_its_shape() {
        use crate::record::clip_chain::{
            ClipForm::{self, Mask, Slot},
            ClipOp,
        };
        use crate::record::clip_geometry::ValidatedClip;
        use flui_foundation::geometry::{RSuperellipse, Radius};

        // 60 by 44 and 44 by 60. The two after them have no area.
        const WIDE: Rect<f64> = Rect::from_ltrb(12.0, 10.0, 72.0, 54.0);
        const TALL: Rect<f64> = Rect::from_ltrb(12.0, 10.0, 56.0, 70.0);
        const FLAT: Rect<f64> = Rect::from_ltrb(12.0, 10.0, 72.0, 10.0);
        const THIN: Rect<f64> = Rect::from_ltrb(12.0, 10.0, 12.0, 54.0);
        let all = |corner: Radius<f64>| [corner; 4];
        let at = |index: usize, corner: Radius<f64>| {
            let mut corners = [Radius::ZERO; 4];
            corners[index] = corner;
            corners
        };
        // The box, its corners clockwise from the top left, and the forms of
        // the rounded rectangle and of the superellipse.
        type Row = (
            &'static str,
            Rect<f64>,
            [Radius<f64>; 4],
            ClipForm,
            ClipForm,
        );
        let rows: [Row; 18] = [
            ("square corners", WIDE, all(Radius::ZERO), Slot, Slot),
            (
                "circular corners",
                WIDE,
                all(Radius::circular(9.5)),
                Slot,
                Slot,
            ),
            (
                "corners of half the height of a wide box",
                WIDE,
                all(Radius::circular(22.0)),
                Slot,
                Slot,
            ),
            (
                "corners of half the width of a tall box",
                TALL,
                all(Radius::circular(22.0)),
                Slot,
                Slot,
            ),
            (
                "four circular corners",
                WIDE,
                [
                    Radius::circular(4.0),
                    Radius::circular(20.0),
                    Radius::ZERO,
                    Radius::circular(14.0),
                ],
                Slot,
                Slot,
            ),
            (
                "radii past the sides, fitted to them",
                WIDE,
                all(Radius::circular(80.0)),
                Slot,
                Slot,
            ),
            (
                "one corner past half the height of a wide box",
                WIDE,
                at(0, Radius::circular(40.0)),
                Slot,
                Slot,
            ),
            (
                "one corner past half the width of a tall box",
                TALL,
                at(0, Radius::circular(40.0)),
                Slot,
                Slot,
            ),
            (
                "opposite corners past each other",
                WIDE,
                [
                    Radius::circular(40.0),
                    Radius::ZERO,
                    Radius::circular(40.0),
                    Radius::ZERO,
                ],
                Mask,
                Mask,
            ),
            (
                "elliptical corners",
                WIDE,
                all(Radius::elliptical(18.0, 7.0)),
                Slot,
                Slot,
            ),
            (
                "an oval's corners, half its width by half its height",
                WIDE,
                all(Radius::elliptical(30.0, 22.0)),
                Slot,
                Slot,
            ),
            (
                "a corner that bends to three quarters of a pixel",
                WIDE,
                at(1, Radius::elliptical(9.0, 2.6)),
                Slot,
                Mask,
            ),
            (
                "a corner that bends to three eighths of a pixel",
                WIDE,
                at(2, Radius::elliptical(3.0, 24.0)),
                Mask,
                Mask,
            ),
            (
                "one corner with no height",
                WIDE,
                at(3, Radius::elliptical(8.0, 0.0)),
                Slot,
                Slot,
            ),
            (
                "a box half a pixel wide",
                Rect::from_ltrb(12.0, 10.0, 12.5, 54.0),
                all(Radius::ZERO),
                Slot,
                Slot,
            ),
            (
                "a box half a pixel high",
                Rect::from_ltrb(12.0, 10.0, 72.0, 10.5),
                all(Radius::ZERO),
                Slot,
                Slot,
            ),
            ("a box without height", FLAT, all(Radius::ZERO), Mask, Mask),
            ("a box without width", THIN, all(Radius::ZERO), Mask, Mask),
        ];
        for (name, bounds, [tl, tr, br, bl], rounded, squircle) in rows {
            for hard in [false, true] {
                let what = format!("{name}, hard {hard}");
                // Every pixel the box touches.
                let scissor = Some(RootRect::new(
                    bounds.left().floor() as i64,
                    bounds.top().floor() as i64,
                    (bounds.right().ceil() - bounds.left().floor()) as u32,
                    (bounds.bottom().ceil() - bounds.top().floor()) as u32,
                ));
                let rrect = RRect::from_rect_and_corners(bounds, tl, tr, br, bl);
                let rse = RSuperellipse::from_rect_and_corners(bounds, tl, tr, br, bl);
                let shapes = [
                    (
                        "rounded rectangle",
                        ValidatedClip::rrect(rrect),
                        ClipSlot::rrect(rrect, &glam::DMat4::IDENTITY, hard),
                        rounded,
                    ),
                    (
                        "superellipse",
                        ValidatedClip::rsuperellipse(rse),
                        ClipSlot::rsuperellipse(rse, &glam::DMat4::IDENTITY, hard),
                        squircle,
                    ),
                ];
                for (kind, link, slot, form) in shapes {
                    let link = link.expect("a finite shape");
                    let clipped = |op: ClipOp, under: Option<Rect<f64>>| {
                        let mut stack = identity_stack();
                        let mut budget =
                            crate::record::budget::RecordingBudget::new(1 << 20, 1 << 20);
                        if let Some(outer) = under {
                            stack
                                .clip_content_rect(outer, ClipOp::Intersect, true, &mut budget)
                                .expect("a finite rectangle records");
                        }
                        stack
                            .append_clip(link.clone(), op, hard, &mut budget)
                            .expect("the link records");
                        if kind == "superellipse" {
                            stack.clip_rsuperellipse(rse, hard);
                        } else {
                            stack.clip_rrect(rrect, hard);
                        }
                        stack
                    };
                    let alone = clipped(ClipOp::Intersect, None);
                    assert_eq!(
                        alone.active_clip(),
                        slot.unwrap_or(ClipSlot::NONE),
                        "{what}: {kind}"
                    );
                    assert_eq!(alone.has_sdf_clip(), slot.is_some(), "{what}: {kind}");
                    assert_eq!(alone.current_scissor(), scissor, "{what}: {kind}");
                    assert_eq!(
                        alone.clip_chain_ref().form(),
                        form,
                        "{what}: {kind}, its chain alone"
                    );
                    assert_eq!(
                        clipped(ClipOp::Difference, None).clip_chain_ref().form(),
                        Mask,
                        "{what}: {kind} cut out, which a slot cannot say"
                    );
                    let under = clipped(
                        ClipOp::Intersect,
                        Some(Rect::from_ltrb(0.0, 0.0, 80.0, 80.0)),
                    );
                    assert_eq!(
                        under.clip_chain_ref().form(),
                        form,
                        "{what}: {kind} under a rectangle its scissor holds"
                    );
                }
            }
        }
    }

    /// A chain is cut by what its draws carry, whichever order its links come
    /// in: a scissor holds the upright rectangles that leave each pixel whole,
    /// hard ones wherever they stand and antialiased ones on whole pixels, one
    /// slot holds one other shape among them, a rounded one or a rectangle that
    /// is turned or ends inside a pixel, and every other chain needs a mask.
    ///
    /// A clip over itself is one clip.
    ///
    /// Red-check: with a second rounded link left to the slot, which holds the
    /// last alone, "two rounded shapes" is `Slot`.
    /// ```diff
    /// src/record/clip_chain.rs
    /// -            (Self::Mask, _) | (_, Self::Mask) | (Self::Slot, Self::Slot) => Self::Mask,
    /// +            (Self::Mask, _) | (_, Self::Mask) => Self::Mask,
    /// ```
    /// With a hard rectangle left to a scissor on whole pixels alone, "a
    /// rectangle in motion between two pixels" is `Slot`.
    /// ```diff
    /// src/record/clip_chain.rs
    /// -    if !hard && !corners_of(bounds).iter().all(whole) {
    /// +    if !corners_of(bounds).iter().all(whole) {
    /// ```
    /// With an antialiased one's edges not asked for, the rows of `SoftRect`
    /// between two pixels are `Scissor`.
    /// ```diff
    /// src/record/clip_chain.rs
    /// -    if !hard && !corners_of(bounds).iter().all(whole) {
    /// +    if false {
    /// ```
    /// With a chain's slot taken from the first link that has a box, "a hard
    /// rectangle in an antialiased one" names the hard one.
    /// ```diff
    /// src/record/clip_chain.rs
    /// -            ValidatedClip::Rect(rect) if held_pixels(*rect, affine, hard).is_none() => {
    /// +            ValidatedClip::Rect(rect) if true => {
    /// ```
    /// With a link taken for a slot whether it has one or not, the rows
    /// squeezed to a pixel and skewed by two are `Slot`.
    /// ```diff
    /// src/record/clip_chain.rs
    /// -            _ if Self::slot_of(shape, affine, hard).is_some() => Self::Slot,
    /// +            _ if true => Self::Slot,
    /// ```
    /// With a draw's slot made from the transform as it came, "a rounded one a
    /// quarter turned" has two slots.
    /// ```diff
    /// src/record/state_stack.rs
    /// -            ClipSlot::rrect(rrect, &self.clip_mapping(), hard).unwrap_or(ClipSlot::NONE);
    /// +            ClipSlot::rrect(rrect, self.ctm.draw(), hard).unwrap_or(ClipSlot::NONE);
    /// ```
    /// With an antialiased rectangle on whole pixels recorded as it came, its
    /// row has an edge to blend.
    /// ```diff
    /// src/record/clip_chain.rs
    /// -        let hard = hard
    /// -            || matches!(shape, ValidatedClip::Rect(rect) if held_pixels(rect, affine, hard).is_some());
    /// ```
    #[test]
    fn a_chain_is_cut_by_what_its_draws_carry() {
        use crate::record::{
            clip_chain::{
                ClipForm::{self, Mask, Scissor, Slot, Unclipped},
                ClipOp,
            },
            clip_geometry::ValidatedClip,
        };
        use flui_foundation::geometry::{RSuperellipse, Radius};

        enum Link {
            Upright(f64),
            /// A scale in motion, which leaves the device grid and stays upright.
            Moving(f64),
            SoftRect,
            Rounded,
            Squircle,
            Scale(f32, f32),
            Turn(f32),
            /// A quarter turn, whose cosine rounds to 6.1e-17.
            Quarter,
            /// A horizontal skew by this many pixels a pixel.
            Skew(f64),
        }
        use Link::{Moving, Quarter, Rounded, Scale, Skew, SoftRect, Squircle, Turn, Upright};
        let rows: [(&str, &[Link], ClipForm); 35] = [
            ("nothing", &[], Unclipped),
            ("a rectangle", &[Upright(4.0)], Scissor),
            ("two rectangles", &[Upright(4.0), Upright(8.0)], Scissor),
            ("a turned rectangle", &[Turn(0.3), Upright(4.0)], Slot),
            (
                "two turned rectangles",
                &[Turn(0.3), Upright(4.0), Upright(8.0)],
                Mask,
            ),
            ("a skewed rectangle", &[Skew(1.0), Upright(4.0)], Mask),
            (
                "a rectangle in motion between two pixels",
                &[Moving(1.1), Upright(4.0)],
                Scissor,
            ),
            (
                "an antialiased rectangle in motion between two pixels",
                &[Moving(1.1), SoftRect],
                Slot,
            ),
            (
                "an antialiased rectangle between two pixels in a hard one",
                &[Upright(4.0), Moving(1.1), SoftRect],
                Slot,
            ),
            (
                "a hard rectangle in an antialiased one between two pixels",
                &[Moving(1.1), SoftRect, Upright(8.0)],
                Slot,
            ),
            (
                "a rectangle in motion on whole pixels",
                &[Moving(2.0), Upright(4.0)],
                Scissor,
            ),
            (
                "an antialiased rectangle on whole pixels",
                &[SoftRect],
                Scissor,
            ),
            ("a rounded rectangle", &[Rounded], Slot),
            ("a squircle", &[Squircle], Slot),
            (
                "a rounded one in a rectangle",
                &[Upright(4.0), Rounded],
                Slot,
            ),
            (
                "a rectangle in a rounded one",
                &[Rounded, Upright(4.0)],
                Slot,
            ),
            (
                "a rounded one between rectangles",
                &[Upright(4.0), Rounded, Upright(8.0)],
                Slot,
            ),
            ("a rounded one repeated", &[Rounded, Rounded], Slot),
            ("a rectangle repeated", &[SoftRect, SoftRect], Scissor),
            ("two rounded shapes", &[Rounded, Squircle], Mask),
            (
                "two rounded shapes around a rectangle",
                &[Rounded, Upright(4.0), Rounded],
                Mask,
            ),
            (
                "a rounded one in an antialiased rectangle",
                &[SoftRect, Rounded],
                Slot,
            ),
            (
                "a rounded one in an antialiased rectangle between two pixels",
                &[Moving(1.1), SoftRect, Rounded],
                Mask,
            ),
            ("a turned rounded one", &[Turn(0.3), Rounded], Slot),
            ("a rounded one a quarter turned", &[Quarter, Rounded], Slot),
            (
                "a rounded one within a pixel",
                &[Scale(0.001, 0.001), Rounded],
                Slot,
            ),
            (
                "a rounded one of two and a half million pixels",
                &[Scale(5.0e4, 5.0e4), Rounded],
                Slot,
            ),
            (
                "a rounded one squeezed to half",
                &[Scale(0.5, 1.0), Rounded],
                Slot,
            ),
            (
                "a rounded one squeezed to a pixel",
                &[Scale(0.02, 1.0), Rounded],
                Mask,
            ),
            (
                "a rounded one squeezed to a pixel and turned",
                &[Turn(1.2), Scale(1.0, 0.02), Rounded],
                Mask,
            ),
            ("a rounded one skewed", &[Skew(1.0), Rounded], Slot),
            ("a rounded one skewed by two", &[Skew(2.0), Rounded], Mask),
            (
                "a rounded one skewed and squeezed to a pixel",
                &[Scale(1.0, 0.02), Skew(1.0), Rounded],
                Mask,
            ),
            (
                "a rounded one squeezed past what a slot is near to",
                &[Scale(1.0e-7, 1.0), Rounded],
                Mask,
            ),
            (
                "a rounded one scaled to nothing",
                &[Scale(0.0, 1.0), Rounded],
                Mask,
            ),
        ];
        for (name, links, expected) in rows {
            let mut stack = identity_stack();
            let mut budget = crate::record::budget::RecordingBudget::new(1 << 20, 1 << 20);
            let bounds = Rect::from_ltrb(10.0, 10.0, 60.0, 50.0);
            for link in links {
                let rounded = match link {
                    Upright(left) => {
                        stack
                            .clip_content_rect(
                                Rect::from_ltrb(*left, 4.0, 80.0, 80.0),
                                ClipOp::Intersect,
                                true,
                                &mut budget,
                            )
                            .expect("a finite rectangle records");
                        continue;
                    }
                    SoftRect => {
                        stack
                            .clip_content_rect(
                                Rect::from_ltrb(4.0, 4.0, 80.0, 80.0),
                                ClipOp::Intersect,
                                false,
                                &mut budget,
                            )
                            .expect("a finite rectangle records");
                        continue;
                    }
                    Moving(by) => {
                        stack.concat(
                            &flui_foundation::geometry::Matrix4::scaling(*by, *by, 1.0),
                            flui_layer::TransformMotion::Moving,
                        );
                        continue;
                    }
                    Scale(x, y) => {
                        stack.scale(*x, *y);
                        continue;
                    }
                    Skew(by) => {
                        stack.concat(
                            &flui_foundation::geometry::Matrix4::skew_2d(by.atan(), 0.0),
                            flui_layer::TransformMotion::AtRest,
                        );
                        continue;
                    }
                    Quarter => {
                        stack.concat(
                            &flui_foundation::geometry::Matrix4::rotation_z(
                                std::f64::consts::FRAC_PI_2,
                            ),
                            flui_layer::TransformMotion::AtRest,
                        );
                        continue;
                    }
                    Turn(angle) => {
                        stack.rotate(*angle);
                        continue;
                    }
                    Rounded => {
                        let rrect = RRect::from_rect_and_radius(bounds, Radius::circular(8.0));
                        stack.clip_rrect(rrect, false);
                        ValidatedClip::rrect(rrect)
                    }
                    Squircle => {
                        let corner = Radius::circular(8.0);
                        let rse = RSuperellipse::from_rect_and_corners(
                            bounds, corner, corner, corner, corner,
                        );
                        stack.clip_rsuperellipse(rse, false);
                        ValidatedClip::rsuperellipse(rse)
                    }
                };
                stack
                    .append_clip(
                        rounded.expect("a finite shape"),
                        ClipOp::Intersect,
                        false,
                        &mut budget,
                    )
                    .expect("the link records");
            }
            let chain = stack.clip_chain_ref();
            assert_eq!(chain.form(), expected, "{name}");
            assert_eq!(
                stack.has_sdf_clip(),
                expected == Slot,
                "{name}: its draws carry a slot that is the clip, and no other"
            );
            assert_eq!(
                chain.slot(),
                (expected == Slot).then_some(stack.sdf_clip),
                "{name}: a group's composite is cut by the slot its draws carry"
            );
            assert!(
                expected != Scissor || !chain.has_antialias(),
                "{name}: a clip that leaves each pixel whole has no edge to blend"
            );
        }
    }

    /// A slot belongs to the scope that installed it: a restore returns the
    /// saved one, a clip group starts without one and gives its parent's
    /// back, and a reset leaves none.
    #[test]
    fn a_slot_follows_its_scope() {
        use flui_foundation::geometry::Radius;

        let rounded = |radius: f64| {
            let corner = Radius::circular(radius);
            RRect::from_rect_and_corners(
                Rect::from_ltrb(12.0, 10.0, 72.0, 54.0),
                corner,
                corner,
                corner,
                corner,
            )
        };
        let mut stack = identity_stack();
        stack.clip_rrect(rounded(8.0), false);
        let outer = stack.active_clip();
        assert!(stack.has_sdf_clip());

        stack.save();
        stack.clip_rrect(rounded(4.0), true);
        assert_ne!(stack.active_clip(), outer);
        stack.restore();
        assert_eq!(
            stack.active_clip(),
            outer,
            "a restore returns the saved slot"
        );

        let _parent = stack.begin_clip_group();
        assert_eq!(
            stack.active_clip(),
            ClipSlot::NONE,
            "a clip group starts without a slot"
        );
        assert!(!stack.has_sdf_clip());
        stack.end_clip_group();
        assert_eq!(stack.active_clip(), outer, "and gives its parent's back");

        stack.reset();
        assert_eq!(stack.active_clip(), ClipSlot::NONE, "a reset leaves none");
    }
}
