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

use flui_foundation::geometry::{self, Offset, Point, RRect, Radius, Rect};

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

    /// Active analytic SDF clip (at most one of `RRect` or `RSuperellipse`),
    /// together with its hard-edge mode and device-to-local inverse affine.
    sdf_clip: ActiveSdfClip,

    /// Whether a scissor, an SDF clip, a clip link or a clip group was
    /// installed since [`Self::take_clip_opened`] last read it: a chunk that
    /// opened none recorded every draw under the clip it was entered with,
    /// which is what the recording cache replays it under. A `restore` opens
    /// nothing; it returns to a state already seen.
    clip_opened: bool,
}

#[derive(Debug, Clone, Copy)]
enum ActiveSdfClip {
    None,
    RRect {
        slots: [f32; 8],
        hard: bool,
        device_to_local: [f32; 6],
    },
    RSuperellipse {
        slots: [f32; 12],
        hard: bool,
        device_to_local: [f32; 6],
    },
}

#[derive(Debug, Clone)]
struct SavedState {
    clip_chain: crate::record::clip_chain::ClipChain,
    transform: Ctm,
    scissor: crate::record::command_ir::ScissorRect,
    sdf_clip: ActiveSdfClip,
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
    /// `[x, y, w, h, tl, tr, br, bl]` in CLIP-LOCAL space.
    pub(crate) rrect: [f32; 8],
    /// `[kind, _, hard, _]`: kind is 0 = none, 1 = rrect, 2 = rounded
    /// superellipse; `hard` is 1 for `Clip::HardEdge` and 0 for
    /// `Clip::AntiAlias`. The vertex stages pack the two into one varying —
    /// see `CLIP_HARD_BIT` in `shaders/include/clip.wgsl`.
    pub(crate) kind: [u32; 4],
    /// Device-to-clip-local inverse affine `[a, b, c, d, tx, ty]`.
    pub(crate) device_to_local: [f32; 6],
}

impl ResolvedClip {
    /// No clip active.
    pub(crate) const NONE: Self = Self {
        rrect: [0.0; 8],
        kind: [0; 4],
        device_to_local: CLIP_INV_IDENTITY,
    };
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
        self.sdf_clip = ActiveSdfClip::None;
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
            sdf_clip: ActiveSdfClip::None,
            clip_opened: false,
        }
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
        self.sdf_clip = ActiveSdfClip::None;
        // Identity is the construction-time value. Reset to the same initial
        // value so no cross-frame CTM leak can occur.
        self.ctm = Ctm::IDENTITY;
        self.saved.clear();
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
        let Some(saved) = self.saved.pop() else {
            // Unconditional: an unbalanced `restore` is a caller bug whose
            // symptom (wrong transforms for the rest of the frame) is far
            // from its cause, and a release build is where it is seen.
            tracing::warn!("GpuStateStack::restore: stack underflow");
            return;
        };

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
    /// while the true area scale is 5. Use [`Self::area_scale`] for area thresholds.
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

    /// Absolute determinant of the CTM's 2D linear part — the device-pixel² area
    /// scale factor (`area_device = area_local × area_scale`).
    ///
    /// Mirrors Impeller `Matrix::GetDeterminant` (upper-left 2×2 only):
    ///   `|det(M)| = |m.x_axis.x * m.y_axis.y − m.x_axis.y * m.y_axis.x|`
    ///
    /// This is rotation- and shear-invariant: a pure rotation has `|det|=1`;
    /// `diag(sx, sy)` gives `|sx*sy|`. For device-area thresholds this is
    /// more accurate than `max_scale²`, which overestimates under anisotropic
    /// scale (e.g. `scale(0.5, 10)` → `area_scale=5`, `max_scale²=100`).
    pub(crate) fn area_scale(&self) -> f32 {
        let m = self.current_transform();
        (m.x_axis.x * m.y_axis.y - m.x_axis.y * m.y_axis.x).abs()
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
        let link = self.fit_edges(rect).map_or(rect, |fitted| fitted.local());
        let shape = crate::record::clip_geometry::ValidatedClip::rect(link)
            .map_err(crate::record::command_ir::RecordError::Geometry)?;
        self.append_clip(shape, op, hard, budget)?;
        if op == crate::record::clip_chain::ClipOp::Intersect {
            self.clip_rect(rect, surface_size);
        }
        Ok(())
    }

    /// `rrect` with its bounds on the grid and its radii as recorded, the
    /// shape a rounded clip's link, SDF and scissor hold (ADR-0425 §4); as it
    /// is off the grid or thinner than a device pixel.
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
    /// the slot holds the shape ([`Self::slot_holds`]); a rounded superellipse's
    /// slot is replaced either way (a draw carries one slot).
    ///
    /// Also applies a bounding-box `clip_rect` for early rasterizer rejection.
    pub(crate) fn clip_rrect(&mut self, rrect: RRect, surface_size: (u32, u32), hard: bool) {
        self.clip_opened = true;
        let resolved = self.resolve_rrect_clip(rrect, hard);
        self.sdf_clip = if resolved.rrect == [0.0; 8] || !Self::slot_holds_rrect(rrect) {
            ActiveSdfClip::None
        } else {
            ActiveSdfClip::RRect {
                slots: resolved.rrect,
                hard,
                device_to_local: resolved.device_to_local,
            }
        };

        // Bounding-box scissor in front of the SDF, covering every pixel the
        // clip touches (ADR-0098 §6): the SDF does the exact work, so the
        // scissor must not cut the feathered fringe on either side. Snapping
        // the edges here instead drops a half-covered edge column the SDF
        // would have feathered. Text does not read the SDF yet, so a glyph can
        // show in a partly covered edge pixel until it does.
        let _ = hard;
        self.clip_rect_enclosing(rrect.rect, surface_size);
    }

    /// Resolve a rounded clip against the current transform WITHOUT installing
    /// it anywhere.
    ///
    /// The one place the local-bounds/radii layout and the device-to-local
    /// mapping are derived. [`Self::clip_rrect`] stores the result in the
    /// per-draw slot. A second copy of this arithmetic would let the
    /// two disagree about where the same clip is, with nothing failing.
    ///
    /// The `kind` lane layout is shared with [`Self::active_clip`], which builds
    /// the same value from the stored slots; a lane added to one belongs in the
    /// other.
    pub(crate) fn resolve_rrect_clip(&self, rrect: RRect, hard: bool) -> ResolvedClip {
        // Fitted by the same normalization `RRect::contains` and the clip
        // chain's mask apply, so the slot starts from the shape hit testing
        // answers for.
        let rrect = rrect.normalized();
        let rect = rrect.rect;

        // LOCAL bounds and radii — exactly what the caller asked for. The
        // mapping below is what places them; see `current_clip_inv`.
        //
        // This slot carries ONE radius per corner, and its distance function
        // picks a corner by quadrant, so an elliptical corner collapses and a
        // radius past half the box is capped: `Self::clip_rrect` installs it
        // only for a shape it holds (`Self::slot_holds`). The clip chain's
        // mask carries both axes and decides coverage for a clip layer
        // (`rrect_hit_testing_matches_the_mask_with_oversized_and_elliptical_radii`)
        // and for every draw under a shape the slot does not hold.
        // A corner made elliptical by a non-uniform CTM stays circular in
        // this space and the mapping produces the ellipse, which is exact.
        let max_radius = (rect.width() * 0.5).min(rect.height() * 0.5).max(0.0);
        let collapse = |rx: f32, ry: f32| rx.max(ry).min(max_radius as f32);

        ResolvedClip {
            rrect: [
                (rect.left() as f32),
                (rect.top() as f32),
                (rect.width() as f32),
                (rect.height() as f32),
                collapse(rrect.top_left.x as f32, rrect.top_left.y as f32),
                collapse(rrect.top_right.x as f32, rrect.top_right.y as f32),
                collapse(rrect.bottom_right.x as f32, rrect.bottom_right.y as f32),
                collapse(rrect.bottom_left.x as f32, rrect.bottom_left.y as f32),
            ],
            kind: [1, 0, u32::from(hard), 0],
            device_to_local: Self::device_to_local(self.current_transform()),
        }
    }

    /// Whether a per-draw slot is the shape itself, for a rounded rectangle
    /// or a rounded superellipse of these `bounds` and `corners`, fitted as
    /// its slot fits them: every corner is circular and no wider than half
    /// the shorter side, at the slot's precision. A slot carries one radius a
    /// corner and its distance function picks the corner by quadrant, so it
    /// collapses or caps any other corner. Such a shape installs no slot:
    /// a draw under it reads the chain's mask, or nothing where the clip
    /// contains it (`replay::clip::contains_its_draws`).
    fn slot_holds(bounds: Rect<f64>, corners: [Radius<f64>; 4]) -> bool {
        let half = (bounds.width() * 0.5).min(bounds.height() * 0.5).max(0.0) as f32;
        corners
            .into_iter()
            .all(|corner| corner.x as f32 == corner.y as f32 && corner.x as f32 <= half)
    }

    /// [`Self::slot_holds`] for the slot [`Self::resolve_rrect_clip`] builds.
    pub(crate) fn slot_holds_rrect(rrect: RRect) -> bool {
        let rrect = rrect.normalized();
        Self::slot_holds(
            rrect.rect,
            [
                rrect.top_left,
                rrect.top_right,
                rrect.bottom_right,
                rrect.bottom_left,
            ],
        )
    }

    /// Invert the CTM's 2D affine part into the `[a, b, c, d, tx, ty]` column
    /// form `current_clip_inv` holds.
    ///
    /// The fallback is keyed on the arithmetic actually breaking down, not on
    /// the determinant clearing a threshold. An absolute epsilon rejects
    /// matrices that ARE invertible: `f32::EPSILON` is ~1.19e-7, so
    /// `scale(1e-4, 1e-4)` has determinant 1e-8 and would be declared
    /// singular — and a scale animation starting near zero passes through
    /// exactly those frames. With the clip silently identity-mapped there, its
    /// local bounds get compared against device coordinates and the draw can
    /// vanish for a frame or two at the start of every such animation.
    ///
    /// A genuinely singular matrix — `scale(0, …)` collapses geometry to a
    /// line — yields infinities, which the finiteness check catches along with
    /// NaN and any overflow the reciprocal produces. The identity is returned
    /// there, which leaves the clip evaluated in device space; nothing is drawn
    /// through a singular CTM anyway, so the choice is unobservable. It exists
    /// so the shader never compares against a non-finite mapping.
    fn device_to_local(transform: glam::Mat4) -> [f32; 6] {
        let a = transform.x_axis.x;
        let b = transform.x_axis.y;
        let c = transform.y_axis.x;
        let d = transform.y_axis.y;
        let tx = transform.w_axis.x;
        let ty = transform.w_axis.y;

        let inv_det = 1.0 / (a * d - b * c);
        let (ia, ib, ic, id) = (d * inv_det, -b * inv_det, -c * inv_det, a * inv_det);
        // local = M⁻¹ · (p − t)
        let inv = [ia, ib, ic, id, -(ia * tx + ic * ty), -(ib * tx + id * ty)];

        if inv.iter().all(|v| v.is_finite()) {
            inv
        } else {
            CLIP_INV_IDENTITY
        }
    }

    /// Clip to a rounded superellipse (the iOS squircle): its scissor, and its
    /// per-draw slot where the slot holds the shape ([`Self::slot_holds`]); a
    /// rounded rectangle's slot is replaced either way (a draw carries one
    /// slot).
    ///
    /// Stores LOCAL bounds and radii plus the device-to-local mapping, exactly
    /// as [`Self::clip_rrect`] does. A draw reads the slot with each corner's
    /// two radii averaged (`reduce_superellipse_clip`), which is the corner
    /// itself only where it is circular.
    pub(crate) fn clip_rsuperellipse(
        &mut self,
        rse: flui_foundation::geometry::RSuperellipse,
        surface_size: (u32, u32),
        hard: bool,
    ) {
        let rect = rse.outer_rect();

        self.clip_opened = true;
        let slots = Self::rsuperellipse_slots(rse);
        let fitted = rse.normalized();
        let held = Self::slot_holds(
            fitted.outer_rect(),
            [
                fitted.tl_radius(),
                fitted.tr_radius(),
                fitted.br_radius(),
                fitted.bl_radius(),
            ],
        );
        self.sdf_clip = if slots == [0.0; 12] || !held {
            ActiveSdfClip::None
        } else {
            ActiveSdfClip::RSuperellipse {
                slots,
                hard,
                device_to_local: Self::device_to_local(self.current_transform()),
            }
        };

        // Covering, for the reason spelled out in `clip_rrect`.
        let _ = hard;
        self.clip_rect_enclosing(rect, surface_size);
    }

    // =========================================================================
    // SDF clip application
    // =========================================================================

    /// Lay a rounded superellipse out into the twelve-float slot form:
    /// `[x, y, w, h]` then `rx, ry` per corner, clockwise from top-left.
    ///
    /// Shared by [`Self::clip_rsuperellipse`] and
    /// the group composite path for the reason
    /// [`Self::resolve_rrect_clip`]'s doc gives about its own pair: a second
    /// copy of this arithmetic would let the per-draw and at-composite routes
    /// disagree about where the same clip is, with nothing failing.
    fn rsuperellipse_slots(rse: flui_foundation::geometry::RSuperellipse) -> [f32; 12] {
        let rse = rse.normalized();
        let rect = rse.outer_rect();
        let tl_r = rse.tl_radius();
        let tr_r = rse.tr_radius();
        let br_r = rse.br_radius();
        let bl_r = rse.bl_radius();
        [
            (rect.left() as f32),
            (rect.top() as f32),
            (rect.width() as f32),
            (rect.height() as f32),
            (tl_r.x as f32),
            (tl_r.y as f32),
            ((tr_r.x) as f32),
            ((tr_r.y) as f32),
            ((br_r.x) as f32),
            ((br_r.y) as f32),
            ((bl_r.x) as f32),
            ((bl_r.y) as f32),
        ]
    }

    /// Fast discriminant check for whether an analytic SDF clip (`rrect` or
    /// `rsuperellipse`) is currently active.
    #[inline]
    pub(crate) const fn has_sdf_clip(&self) -> bool {
        !matches!(self.sdf_clip, ActiveSdfClip::None)
    }

    /// The currently-active SDF clip, resolved to the single form every
    /// consumer stores.
    ///
    /// Instanced primitives intern its output into the segment `ClipTable`;
    /// tessellated geometry, which has no instance slot, reads it directly for
    /// its batch uniform.
    #[inline]
    pub(crate) fn active_clip(&self) -> ResolvedClip {
        match self.sdf_clip {
            ActiveSdfClip::None => ResolvedClip::NONE,
            ActiveSdfClip::RRect {
                slots,
                hard,
                device_to_local,
            } => ResolvedClip {
                rrect: slots,
                kind: [1, 0, u32::from(hard), 0],
                device_to_local,
            },
            ActiveSdfClip::RSuperellipse {
                slots,
                hard,
                device_to_local,
            } => ResolvedClip {
                rrect: crate::record::instancing::reduce_superellipse_clip(slots),
                kind: [2, 0, u32::from(hard), 0],
                device_to_local,
            },
        }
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
    // area_scale() and scissor snapping correctness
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

    /// A rounded clip installs its per-draw slot for the shapes the slot
    /// holds, one circular radius a corner within half the shorter side, and
    /// for no other; a chain of that one link is the chain whose draws need
    /// no mask (ADR-0427 §3), and no other chain of a rounded rectangle is.
    #[test]
    fn a_rounded_clip_installs_the_slot_that_holds_its_shape() {
        use crate::record::clip_chain::ClipOp;
        use crate::record::clip_geometry::ValidatedClip;
        use flui_foundation::geometry::RSuperellipse;

        const SURFACE: (u32, u32) = (96, 96);
        // 60 by 44: half the shorter side is 22.
        const BOUNDS: Rect<f64> = Rect::from_ltrb(12.0, 10.0, 72.0, 54.0);
        let all = |corner: Radius<f64>| [corner; 4];
        let first = |corner: Radius<f64>| [corner, Radius::ZERO, Radius::ZERO, Radius::ZERO];
        let rows: [(&str, [Radius<f64>; 4], bool); 10] = [
            ("square corners", all(Radius::ZERO), true),
            ("circular corners", all(Radius::circular(9.5)), true),
            (
                "corners of half the shorter side",
                all(Radius::circular(22.0)),
                true,
            ),
            (
                "four circular corners",
                [
                    Radius::circular(4.0),
                    Radius::circular(20.0),
                    Radius::ZERO,
                    Radius::circular(14.0),
                ],
                true,
            ),
            (
                "radii past the sides, fitted to half the shorter side",
                all(Radius::circular(80.0)),
                true,
            ),
            (
                "elliptical corners",
                all(Radius::elliptical(18.0, 7.0)),
                false,
            ),
            (
                "one elliptical corner",
                first(Radius::elliptical(18.0, 7.0)),
                false,
            ),
            (
                "one corner wider than half the shorter side",
                first(Radius::circular(40.0)),
                false,
            ),
            (
                "one corner with no height",
                first(Radius::elliptical(8.0, 0.0)),
                false,
            ),
            (
                "an oval's corners, half its width by half its height",
                all(Radius::elliptical(30.0, 22.0)),
                false,
            ),
        ];
        for (name, [tl, tr, br, bl], held) in rows {
            let rrect = RRect::from_rect_and_corners(BOUNDS, tl, tr, br, bl);
            let chain_of = |op: ClipOp, under: Option<Rect<f64>>| {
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
                        false,
                        &mut budget,
                    )
                    .expect("the link records");
                stack.clip_rrect(rrect, SURFACE, false);
                (
                    stack.has_sdf_clip(),
                    stack.clip_chain_ref().is_one_rounded_link(),
                )
            };
            assert_eq!(
                chain_of(ClipOp::Intersect, None),
                (held, held),
                "{name}: its slot, and its chain alone"
            );
            assert_eq!(
                chain_of(ClipOp::Difference, None).1,
                false,
                "{name}: cut out, a slot cannot say it"
            );
            assert_eq!(
                chain_of(
                    ClipOp::Intersect,
                    Some(Rect::from_ltrb(0.0, 0.0, 80.0, 80.0))
                )
                .1,
                false,
                "{name}: under another clip"
            );

            let mut squircle = identity_stack();
            squircle.clip_rsuperellipse(
                RSuperellipse::from_rect_and_corners(BOUNDS, tl, tr, br, bl),
                SURFACE,
                false,
            );
            assert_eq!(
                squircle.has_sdf_clip(),
                held,
                "{name}: the superellipse's slot"
            );
        }
    }
}
