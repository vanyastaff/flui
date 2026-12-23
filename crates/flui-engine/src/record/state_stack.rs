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

use flui_foundation::geometry::{self, Offset, Point, RRect, Rect};

use crate::pixel_space::RootRect;
use crate::record::ctm::Ctm;

mod fit;

pub(crate) use fit::{Fitted, NotSnapped};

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

    /// The slot a draw recorded now carries: the rounded clip above it where a
    /// slot is that shape, [`ResolvedClip::NONE`] otherwise.
    sdf_clip: ResolvedClip,

    /// Whether a scissor, an SDF clip, a clip link or a clip group was
    /// installed since [`Self::take_clip_opened`] last read it: a chunk that
    /// opened none recorded every draw under the clip it was entered with,
    /// which is what the recording cache replays it under. A `restore` opens
    /// nothing; it returns to a state already seen.
    clip_opened: bool,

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
    sdf_clip: ResolvedClip,
}

/// Identity device-to-clip-local mapping: columns `(1, 0)`, `(0, 1)`, no
/// translation.
const CLIP_INV_IDENTITY: [f32; 6] = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];

/// The active SDF clip, in the form every consumer stores it.
///
/// One value rather than three loose arrays because the three travel together
/// everywhere — instance slots, the tessellated batch uniform, and the
/// offscreen remaps — and a caller that carried two of them would produce a
/// clip evaluated in the wrong space with nothing to catch it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ResolvedClip {
    /// `[x, y, w, h, rx_tl, rx_tr, rx_br, rx_bl]` in CLIP-LOCAL space.
    pub(crate) rrect: [f32; 8],
    /// Vertical corner radii `[ry_tl, ry_tr, ry_br, ry_bl]` in CLIP-LOCAL space.
    pub(crate) radii_y: [f32; 4],
    /// `[kind, _, hard, _]`: kind is 0 = none, 1 = circular rrect, 2 = rounded
    /// superellipse, 3 = elliptical rrect; `hard` is 1 for `Clip::HardEdge`
    /// and 0 for `Clip::AntiAlias`. The vertex stages pack the two into one
    /// varying (see `CLIP_HARD_BIT` in `shaders/include/clip.wgsl`).
    pub(crate) kind: [u32; 4],
    /// Device-to-clip-local inverse affine `[a, b, c, d, tx, ty]`.
    pub(crate) device_to_local: [f32; 6],
}

impl ResolvedClip {
    /// No clip active.
    pub(crate) const NONE: Self = Self {
        rrect: [0.0; 8],
        radii_y: [0.0; 4],
        kind: [0; 4],
        device_to_local: CLIP_INV_IDENTITY,
    };

    /// `kind[0]` of a circular rounded rectangle's slot.
    pub(crate) const RRECT: u32 = 1;
    /// `kind[0]` of a rounded superellipse's slot.
    pub(crate) const RSUPERELLIPSE: u32 = 2;
    /// `kind[0]` of an elliptical rounded rectangle's slot.
    pub(crate) const RRECT_ELLIPTICAL: u32 = 3;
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
        });
        self.current_scissor = None;
        self.sdf_clip = ResolvedClip::NONE;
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

    pub(crate) fn append_clip(
        &mut self,
        shape: crate::record::clip_geometry::ValidatedClip,
        op: crate::record::clip_chain::ClipOp,
        hard: bool,
        budget: &mut crate::record::budget::RecordingBudget,
    ) -> Result<(), crate::record::command_ir::RecordError> {
        self.clip_opened = true;
        let affine = crate::record::clip_geometry::ValidatedAffine::try_new(*self.ctm.draw())
            .map_err(crate::record::command_ir::RecordError::Geometry)?;
        self.current_clip_chain = self.current_clip_chain.append_pooled(
            shape,
            affine,
            op,
            hard,
            budget,
            &mut self.clip_pool,
        )?;
        Ok(())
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
            sdf_clip: ResolvedClip::NONE,
            clip_opened: false,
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
        self.sdf_clip = ResolvedClip::NONE;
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
            flui_layer::Motion::AtRest,
        );
    }

    /// Post-multiply the CTM by a Z-axis rotation at rest.
    #[cfg(test)]
    pub(crate) fn rotate(&mut self, angle_radians: f32) {
        #[cfg(debug_assertions)]
        tracing::trace!("GpuStateStack::rotate: angle={}", angle_radians);

        self.ctm.concat(
            &glam::DMat4::from_rotation_z(f64::from(angle_radians)),
            flui_layer::Motion::AtRest,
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
        motion: flui_layer::Motion,
    ) {
        #[cfg(debug_assertions)]
        tracing::trace!(?motion, "GpuStateStack::concat: matrix={:?}", matrix);

        self.ctm
            .concat(&glam::DMat4::from_cols_array(&matrix.m), motion);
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
            flui_layer::Motion::AtRest,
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

    /// `true` when the current transform has no rotation or skew component.
    ///
    /// When `false`, rects must be tessellated rather than instanced.
    pub(crate) fn is_axis_aligned(&self) -> bool {
        let m = self.current_transform();
        m.x_axis.y.abs() < 1e-6 && m.y_axis.x.abs() < 1e-6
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

    /// The device standard deviations, along x and along y, of a local
    /// Gaussian of standard deviation 1: the norms of the rows of the CTM's
    /// 2D linear part `M`.
    ///
    /// A local Gaussian of covariance `I` lands in device space with
    /// covariance `M Mᵀ`, whose diagonal these are. A blur separable along the
    /// device axes that uses them is exact under a uniform scale with any
    /// rotation and under any scale along the axes; under a rotation with a
    /// non-uniform scale it keeps each device axis's variance and drops the
    /// covariance. Not finite when the CTM is not.
    pub(crate) fn device_blur_scales(&self) -> [f64; 2] {
        let m = &self.current_transform_matrix().m;
        // Column-major: device x = m[0]·x + m[4]·y, device y = m[1]·x + m[5]·y.
        let row = |a: f64, b: f64| {
            if a.is_nan() || b.is_nan() {
                f64::NAN
            } else {
                a.hypot(b)
            }
        };
        [row(m[0], m[4]), row(m[1], m[5])]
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

    /// Set an axis-aligned scissor clip, intersecting with any existing one.
    ///
    /// Membership keeps signed coordinates outside the viewport. Replay
    /// intersects it with the actual attachment, including filter input halos.
    ///
    /// The clip rectangle goes through [`Self::fit_edges`]: on a
    /// `Direct` grid the scissor is its fitted device rectangle, so a pixel
    /// is kept exactly when its centre is inside the clip, and the clip link
    /// beside it holds [`Fitted::local`], one rectangle for both (ADR-0425
    /// §4). A clip ending at column 10.75 keeps column 10 and one starting at
    /// 0.75 drops column 0. Off the grid, or for a clip thinner than a
    /// device pixel, the device bounding box is covered instead
    /// ([`Self::fit_cover`]), and the link's coverage decides the rest. A
    /// clip with nothing behind it that must keep every partly covered pixel
    /// uses [`Self::clip_rect_enclosing`].
    pub(crate) fn clip_rect(&mut self, rect: Rect<f64>, surface_size: (u32, u32)) {
        let device = match self.fit_edges(rect) {
            Ok(fitted) => fitted.device(),
            Err(_) => Self::raw(self.fit_cover(rect)),
        };
        let scissor = Self::recorded_scissor(device);
        self.commit_scissor(rect, scissor, surface_size);
    }

    /// A rectangle clip of content (ADR-0425 §4): its link, and for an
    /// intersection its scissor, cut at one rectangle. On a `Direct` grid the
    /// link holds [`Fitted::local`] and the scissor its device rectangle, an
    /// anti-aliased clip's included, since its coverage there is 0 or 1. Off
    /// the grid, or thinner than a device pixel, the link holds `rect` and the
    /// scissor covers its device bounding box ([`Self::clip_rect`]).
    pub(crate) fn clip_content_rect(
        &mut self,
        rect: Rect<f64>,
        op: crate::record::clip_chain::ClipOp,
        hard: bool,
        budget: &mut crate::record::budget::RecordingBudget,
        surface_size: (u32, u32),
    ) -> Result<(), crate::record::command_ir::RecordError> {
        let link = self.fit_rect_bounds(rect);
        let shape = crate::record::clip_geometry::ValidatedClip::rect(link)
            .map_err(crate::record::command_ir::RecordError::Geometry)?;
        self.append_clip(shape, op, hard, budget)?;
        if op == crate::record::clip_chain::ClipOp::Intersect {
            self.clip_rect(rect, surface_size);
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
    /// The sibling of [`Self::clip_rect`] for a clip that is the whole of its
    /// own enforcement. `FramePainter::clip_path` approximates an arbitrary path
    /// by its bounding box, and the property that makes that safe is that the
    /// box is a SUPERSET of the shape — truncating its right and bottom edges
    /// takes the superset away and with it up to a column and a row of content
    /// the path genuinely keeps.
    ///
    /// The growth happens HERE, after the transform, and cannot be done by the
    /// caller: the scissor is derived from the transformed corners
    /// ([`Self::fit_cover`]), so a clip rect the caller has already grown to
    /// whole pixels is re-fractioned by any translation with a fractional
    /// part.
    pub(crate) fn clip_rect_enclosing(&mut self, rect: Rect<f64>, surface_size: (u32, u32)) {
        let scissor = Self::recorded_scissor(Self::raw(self.fit_cover(rect)));
        self.commit_scissor(rect, scissor, surface_size);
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
    fn commit_scissor(&mut self, rect: Rect<f64>, scissor: RootRect, _surface_size: (u32, u32)) {
        let new_scissor = self
            .current_scissor
            .map_or(scissor, |current| scissor.intersection(current));
        self.current_scissor = Some(new_scissor);
        self.clip_opened = true;
        #[cfg(debug_assertions)]
        tracing::trace!(?rect, ?new_scissor, "Recorded device scissor");
        #[cfg(not(debug_assertions))]
        let _ = rect;
    }

    /// Clip to a rounded rectangle: its scissor, and its per-draw slot where
    /// the slot is the shape (`clip_geometry::rrect_slot`). A draw carries one
    /// slot, so the slot of a clip above is replaced either way.
    pub(crate) fn clip_rrect(&mut self, rrect: RRect, surface_size: (u32, u32), hard: bool) {
        self.clip_opened = true;
        self.sdf_clip = self.slot(
            crate::record::clip_geometry::rrect_slot(rrect),
            ResolvedClip::RRECT,
            hard,
        );

        // The scissor is the clip's bounding box, covering every pixel the
        // clip touches (ADR-0098 §6): the slot, or the chain's mask for a
        // shape without one, does the exact work, so the scissor must not cut
        // the feathered fringe on either side. Snapping the edges here
        // instead drops a half-covered edge column the clip would have
        // feathered.
        self.clip_rect_enclosing(rrect.rect, surface_size);
    }

    /// The slot a draw carries for a rounded shape of this `layout` under the
    /// current transform, and [`ResolvedClip::NONE`] for a shape without one
    /// or a transform a slot cannot be mapped by
    /// (`ClipSlotLayout::mapped`).
    ///
    /// The layout is in the shape's own space and the mapping places it: a
    /// corner a non-uniform CTM makes elliptical stays circular in this space
    /// and the mapping produces the ellipse, which is exact.
    fn slot(
        &self,
        layout: Option<crate::record::clip_geometry::ClipSlotLayout>,
        kind: u32,
        hard: bool,
    ) -> ResolvedClip {
        let Some((layout, device_to_local)) =
            layout.and_then(|layout| Some((layout, layout.mapped(self.ctm.draw())?)))
        else {
            return ResolvedClip::NONE;
        };
        ResolvedClip {
            rrect: layout.rrect,
            radii_y: layout.radii_y,
            kind: [
                if layout.elliptical {
                    ResolvedClip::RRECT_ELLIPTICAL
                } else {
                    kind
                },
                0,
                u32::from(hard),
                0,
            ],
            device_to_local,
        }
    }

    /// Clip to a rounded superellipse (the iOS squircle): its scissor, and its
    /// per-draw slot where the slot is the shape
    /// (`clip_geometry::rsuperellipse_slot`), laid out and mapped as
    /// [`Self::clip_rrect`] does. A draw carries one slot, so the slot of a
    /// clip above is replaced either way.
    pub(crate) fn clip_rsuperellipse(
        &mut self,
        rse: flui_foundation::geometry::RSuperellipse,
        surface_size: (u32, u32),
        hard: bool,
    ) {
        self.clip_opened = true;
        self.sdf_clip = self.slot(
            crate::record::clip_geometry::rsuperellipse_slot(rse),
            ResolvedClip::RSUPERELLIPSE,
            hard,
        );

        // Covering, for the reason spelled out in `clip_rrect`.
        self.clip_rect_enclosing(rse.outer_rect(), surface_size);
    }

    /// Whether a draw recorded now carries a rounded clip in its slot.
    #[inline]
    pub(crate) const fn has_sdf_clip(&self) -> bool {
        self.sdf_clip.kind[0] != 0
    }

    /// The slot a draw recorded now carries, [`ResolvedClip::NONE`] where no
    /// rounded clip installed one.
    ///
    /// Instanced primitives intern it into the segment `ClipTable`;
    /// tessellated geometry, which has no instance slot, reads it directly for
    /// its batch uniform.
    #[inline]
    pub(crate) const fn active_clip(&self) -> ResolvedClip {
        self.sdf_clip
    }
}

// =============================================================================
// Tests
// =============================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use flui_foundation::geometry::Offset;

    fn identity_stack() -> GpuStateStack {
        GpuStateStack::new()
    }

    // =========================================================================
    // Scissor snapping correctness
    // =========================================================================

    /// A hard rect clip keeps a pixel exactly when its centre is inside, under
    /// the identity and under a translation plus a positive scale alike: edges
    /// snap to the nearest pixel boundary, ties toward +∞ (ADR-0098 §6).
    ///
    /// Red-check: truncating every edge (the rule this replaced) gives
    /// `(0, 0, 10, 10)` for the identity case, keeping column 0 whose centre
    /// is outside and dropping column 10 whose centre is inside.
    #[test]
    fn a_hard_rect_clip_keeps_the_pixels_whose_centres_are_inside() {
        let surface = (64, 64);

        let mut identity = identity_stack();
        identity.clip_rect(Rect::from_ltrb(0.75, 0.75, 10.75, 10.75), surface);
        assert_eq!(
            identity.current_scissor(),
            Some(RootRect::new(1, 1, 10, 10))
        );

        // Half-way edges: 0.5 and 10.5 both snap up, so the width stays 10.
        let mut half = identity_stack();
        half.clip_rect(Rect::from_ltrb(0.5, 0.5, 10.5, 10.5), surface);
        assert_eq!(half.current_scissor(), Some(RootRect::new(1, 1, 10, 10)));

        // Under scale(2) + translate(0.1): [0.3, 5.3] → device [0.7, 10.7] → [1, 11).
        let mut scaled = identity_stack();
        scaled.translate(Offset::new(0.1, 0.1));
        scaled.scale(2.0, 2.0);
        scaled.clip_rect(Rect::from_ltrb(0.3, 0.3, 5.3, 5.3), surface);
        assert_eq!(scaled.current_scissor(), Some(RootRect::new(1, 1, 10, 10)));
        // Off the grid, a scale of 1.1 puts the edge at 100 on 110.00000000000001:
        // the scissor ends at column 110 all the same.
        let mut moving = identity_stack();
        moving.concat(
            &flui_foundation::geometry::Matrix4::scaling(1.1, 1.1, 1.0),
            flui_layer::Motion::Moving,
        );
        moving.clip_rect(Rect::from_ltrb(10.0, 10.0, 100.0, 100.0), surface);
        assert_eq!(
            moving.current_scissor(),
            Some(RootRect::new(11, 11, 99, 99))
        );
        let mut outside = identity_stack();
        outside.clip_rect(Rect::from_ltrb(-12.0, -8.0, 72.0, 80.0), surface);
        assert_eq!(
            outside.current_scissor(),
            Some(RootRect::new(-12, -8, 84, 88))
        );
        outside.clip_rect(Rect::from_ltrb(-6.0, -20.0, 70.0, 75.0), surface);
        assert_eq!(
            outside.current_scissor(),
            Some(RootRect::new(-6, -8, 76, 83))
        );
    }

    /// A rounded clip installs a per-draw slot where the slot is its shape:
    /// any rounded rectangle with area, and a superellipse of one circular
    /// radius a corner, no wider than half the shorter side once the radii are
    /// fitted. A chain of one such intersecting link, hard rectangles on whole
    /// pixels aside, is the chain whose draws need no mask (ADR-0489).
    #[test]
    fn a_rounded_clip_installs_the_slot_that_is_its_shape() {
        use crate::record::clip_chain::{ClipForm, ClipOp};
        use crate::record::clip_geometry::ValidatedClip;
        use flui_foundation::geometry::{RSuperellipse, Radius};

        const SURFACE: (u32, u32) = (96, 96);
        // 60 by 44 and 44 by 60: half the shorter side of each is 22. The
        // two after them have no area.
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
        let first = |corner: Radius<f64>| at(0, corner);
        // The box, its corners clockwise from the top left, and the radii of
        // its slot where it has one.
        type Row = (&'static str, Rect<f64>, [Radius<f64>; 4], Option<[f32; 4]>);
        let rows: [Row; 20] = [
            ("square corners", WIDE, all(Radius::ZERO), Some([0.0; 4])),
            (
                "circular corners",
                WIDE,
                all(Radius::circular(9.5)),
                Some([9.5; 4]),
            ),
            (
                "corners of half the height of a wide box",
                WIDE,
                all(Radius::circular(22.0)),
                Some([22.0; 4]),
            ),
            (
                "corners of half the width of a tall box",
                TALL,
                all(Radius::circular(22.0)),
                Some([22.0; 4]),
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
                Some([4.0, 20.0, 0.0, 14.0]),
            ),
            (
                "radii past the sides, fitted to half the shorter side",
                WIDE,
                all(Radius::circular(80.0)),
                Some([22.0; 4]),
            ),
            (
                "elliptical corners",
                WIDE,
                all(Radius::elliptical(18.0, 7.0)),
                None,
            ),
            (
                "one elliptical corner",
                WIDE,
                first(Radius::elliptical(18.0, 7.0)),
                None,
            ),
            (
                "one corner a quarter pixel past half the height of a wide box",
                WIDE,
                first(Radius::circular(22.25)),
                None,
            ),
            (
                "one corner a quarter pixel past half the width of a tall box",
                TALL,
                first(Radius::circular(22.25)),
                None,
            ),
            (
                "one corner with no height",
                WIDE,
                first(Radius::elliptical(8.0, 0.0)),
                None,
            ),
            (
                "an oval's corners, half its width by half its height",
                WIDE,
                all(Radius::elliptical(30.0, 22.0)),
                None,
            ),
            (
                "corners equal at the precision of a slot",
                WIDE,
                all(Radius::elliptical(9.5, 9.5 + 1.0e-12)),
                Some([9.5; 4]),
            ),
            (
                "the second corner elliptical",
                WIDE,
                at(1, Radius::elliptical(18.0, 7.0)),
                None,
            ),
            (
                "the third corner elliptical",
                WIDE,
                at(2, Radius::elliptical(18.0, 7.0)),
                None,
            ),
            (
                "the fourth corner elliptical",
                WIDE,
                at(3, Radius::elliptical(18.0, 7.0)),
                None,
            ),
            (
                "a box half a pixel wide",
                Rect::from_ltrb(12.0, 10.0, 12.5, 54.0),
                all(Radius::ZERO),
                Some([0.0; 4]),
            ),
            (
                "a box half a pixel high",
                Rect::from_ltrb(12.0, 10.0, 72.0, 10.5),
                all(Radius::ZERO),
                Some([0.0; 4]),
            ),
            ("a box without height", FLAT, all(Radius::ZERO), None),
            ("a box without width", THIN, all(Radius::ZERO), None),
        ];
        for (name, bounds, [tl, tr, br, bl], circular_radii) in rows {
            for hard in [false, true] {
                let make_slot = |kind: u32, rx: [f32; 4], ry: [f32; 4]| ResolvedClip {
                    rrect: [
                        -0.5 * bounds.width() as f32,
                        -0.5 * bounds.height() as f32,
                        bounds.width() as f32,
                        bounds.height() as f32,
                        rx[0],
                        rx[1],
                        rx[2],
                        rx[3],
                    ],
                    radii_y: ry,
                    kind: [kind, 0, u32::from(hard), 0],
                    // About the shape's centre.
                    device_to_local: [
                        1.0,
                        0.0,
                        0.0,
                        1.0,
                        -bounds.center().x as f32,
                        -bounds.center().y as f32,
                    ],
                };
                let rrect = RRect::from_rect_and_corners(bounds, tl, tr, br, bl);
                let expected_rrect_slot = if bounds.width() > 0.0 && bounds.height() > 0.0 {
                    let norm = rrect.normalized();
                    let norm_corners = [
                        norm.top_left,
                        norm.top_right,
                        norm.bottom_right,
                        norm.bottom_left,
                    ]
                    .map(|c| {
                        if c.x > 0.0 && c.y > 0.0 {
                            c
                        } else {
                            Radius::ZERO
                        }
                    });
                    let rx = norm_corners.map(|c| c.x as f32);
                    let ry = norm_corners.map(|c| c.y as f32);
                    let half = 0.5 * (bounds.width() as f32).min(bounds.height() as f32);
                    let is_circular = rx.into_iter().zip(ry).all(|(x, y)| x == y && x <= half);
                    make_slot(
                        if is_circular {
                            ResolvedClip::RRECT
                        } else {
                            ResolvedClip::RRECT_ELLIPTICAL
                        },
                        rx,
                        ry,
                    )
                } else {
                    ResolvedClip::NONE
                };
                let expected_rrect_has_slot = expected_rrect_slot != ResolvedClip::NONE;
                let expected_squircle_slot = circular_radii.map_or(ResolvedClip::NONE, |r| {
                    make_slot(ResolvedClip::RSUPERELLIPSE, r, r)
                });
                // Every pixel the box touches.
                let scissor = Some(RootRect::new(
                    bounds.left().floor() as i64,
                    bounds.top().floor() as i64,
                    (bounds.right().ceil() - bounds.left().floor()) as u32,
                    (bounds.bottom().ceil() - bounds.top().floor()) as u32,
                ));
                let what = format!("{name}, hard {hard}");

                let clipped = |op: ClipOp, under: Option<Rect<f64>>| {
                    let mut stack = identity_stack();
                    let mut budget = crate::record::budget::RecordingBudget::new(1 << 20, 1 << 20);
                    if let Some(outer) = under {
                        stack
                            .clip_content_rect(outer, ClipOp::Intersect, true, &mut budget, SURFACE)
                            .expect("a finite rectangle records");
                    }
                    stack
                        .append_clip(
                            ValidatedClip::rrect(rrect).expect("a finite rounded rectangle"),
                            op,
                            hard,
                            &mut budget,
                        )
                        .expect("the link records");
                    stack.clip_rrect(rrect, SURFACE, hard);
                    stack
                };
                let alone = clipped(ClipOp::Intersect, None);
                assert_eq!(alone.active_clip(), expected_rrect_slot, "{what}");
                assert_eq!(alone.has_sdf_clip(), expected_rrect_has_slot, "{what}");
                assert_eq!(alone.current_scissor(), scissor, "{what}");
                let form = |has_slot: bool| {
                    if has_slot {
                        ClipForm::Slot
                    } else {
                        ClipForm::Mask
                    }
                };
                assert_eq!(
                    alone.clip_chain_ref().form(),
                    form(expected_rrect_has_slot),
                    "{what}: its chain alone"
                );
                assert_eq!(
                    clipped(ClipOp::Difference, None).clip_chain_ref().form(),
                    ClipForm::Mask,
                    "{what}: cut out, which a slot cannot say"
                );
                let under = clipped(
                    ClipOp::Intersect,
                    Some(Rect::from_ltrb(0.0, 0.0, 80.0, 80.0)),
                );
                assert_eq!(
                    under.clip_chain_ref().form(),
                    form(expected_rrect_has_slot),
                    "{what}: under a rectangle its scissor holds"
                );
                let mut squircle = identity_stack();
                let mut budget = crate::record::budget::RecordingBudget::new(1 << 20, 1 << 20);
                let rse = RSuperellipse::from_rect_and_corners(bounds, tl, tr, br, bl);
                squircle
                    .append_clip(
                        ValidatedClip::rsuperellipse(rse).expect("a finite superellipse"),
                        ClipOp::Intersect,
                        hard,
                        &mut budget,
                    )
                    .expect("the link records");
                squircle.clip_rsuperellipse(rse, SURFACE, hard);
                assert_eq!(
                    squircle.clip_chain_ref().form(),
                    form(expected_squircle_slot != ResolvedClip::NONE),
                    "{what}: the superellipse's chain"
                );
                assert_eq!(
                    squircle.active_clip(),
                    expected_squircle_slot,
                    "{what}: the superellipse"
                );
                assert_eq!(
                    squircle.current_scissor(),
                    scissor,
                    "{what}: the superellipse"
                );
            }
        }
    }

    /// A chain is cut by what its draws carry, whichever order its links come
    /// in: a scissor holds hard upright rectangles on whole pixels, one slot
    /// holds one rounded shape among them, and every other chain needs a mask.
    ///
    /// A clip over itself is one clip.
    ///
    /// Red-check: with a second rounded link left to the slot, which holds the
    /// last alone, "two rounded shapes" is `Slot`; with a rectangle's edges
    /// not asked for, "a rectangle in motion between two pixels" is `Scissor`;
    /// with the mapping of the slot not asked for, "a rounded one scaled to
    /// nothing" is `Slot`; with the slot taken wherever there is one, the rows
    /// past an eighth of a pixel, squeezed to one and skewed by two are; with a
    /// mask not asked what it holds, the one squeezed past it is `Mask`.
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
            /// A horizontal skew by this many pixels a pixel.
            Skew(f64),
        }
        use Link::{Moving, Rounded, Scale, Skew, SoftRect, Squircle, Turn, Upright};
        const SURFACE: (u32, u32) = (96, 96);
        let rows: [(&str, &[Link], ClipForm); 29] = [
            ("nothing", &[], Unclipped),
            ("a rectangle", &[Upright(4.0)], Scissor),
            ("two rectangles", &[Upright(4.0), Upright(8.0)], Scissor),
            ("a turned rectangle", &[Turn(0.3), Upright(4.0)], Mask),
            (
                "a rectangle in motion between two pixels",
                &[Moving(1.1), Upright(4.0)],
                Mask,
            ),
            (
                "a rectangle in motion on whole pixels",
                &[Moving(2.0), Upright(4.0)],
                Scissor,
            ),
            ("an antialiased rectangle", &[SoftRect], Mask),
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
            ("a rectangle repeated", &[SoftRect, SoftRect], Mask),
            ("two rounded shapes", &[Rounded, Squircle], Mask),
            (
                "two rounded shapes around a rectangle",
                &[Rounded, Upright(4.0), Rounded],
                Mask,
            ),
            (
                "a rounded one in an antialiased rectangle",
                &[SoftRect, Rounded],
                Mask,
            ),
            ("a turned rounded one", &[Turn(0.3), Rounded], Slot),
            (
                "a rounded one within a pixel",
                &[Scale(0.001, 0.001), Rounded],
                Slot,
            ),
            (
                "a rounded one of a million and a half pixels",
                &[Scale(3.0e4, 3.0e4), Rounded],
                Slot,
            ),
            (
                "a rounded one an `f32` holds to an eighth of a pixel",
                &[Scale(5.0e4, 5.0e4), Rounded],
                Mask,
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
                "a rounded one squeezed past what a mask holds",
                &[Scale(1.0e-7, 1.0), Rounded],
                Slot,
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
                                SURFACE,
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
                                SURFACE,
                            )
                            .expect("a finite rectangle records");
                        continue;
                    }
                    Moving(by) => {
                        stack.concat(
                            &flui_foundation::geometry::Matrix4::scaling(*by, *by, 1.0),
                            flui_layer::Motion::Moving,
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
                            flui_layer::Motion::AtRest,
                        );
                        continue;
                    }
                    Turn(angle) => {
                        stack.rotate(*angle);
                        continue;
                    }
                    Rounded => {
                        let rrect = RRect::from_rect_and_radius(bounds, Radius::circular(8.0));
                        stack.clip_rrect(rrect, SURFACE, false);
                        ValidatedClip::rrect(rrect)
                    }
                    Squircle => {
                        let corner = Radius::circular(8.0);
                        let rse = RSuperellipse::from_rect_and_corners(
                            bounds, corner, corner, corner, corner,
                        );
                        stack.clip_rsuperellipse(rse, SURFACE, false);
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
            let form = stack.clip_chain_ref().form();
            assert_eq!(form, expected, "{name}");
            assert!(
                form != Slot || stack.has_sdf_clip(),
                "{name}: its draws carry the slot"
            );
        }
    }

    /// A slot belongs to the scope that installed it: a restore returns the
    /// saved one, a clip group starts without one and gives its parent's
    /// back, and a reset leaves none.
    #[test]
    fn a_slot_follows_its_scope() {
        use flui_foundation::geometry::Radius;

        const SURFACE: (u32, u32) = (96, 96);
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
        stack.clip_rrect(rounded(8.0), SURFACE, false);
        let outer = stack.active_clip();
        assert!(stack.has_sdf_clip());

        stack.save();
        stack.clip_rrect(rounded(4.0), SURFACE, true);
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
            ResolvedClip::NONE,
            "a clip group starts without a slot"
        );
        assert!(!stack.has_sdf_clip());
        stack.end_clip_group();
        assert_eq!(stack.active_clip(), outer, "and gives its parent's back");

        stack.reset();
        assert_eq!(
            stack.active_clip(),
            ResolvedClip::NONE,
            "a reset leaves none"
        );
    }
}
