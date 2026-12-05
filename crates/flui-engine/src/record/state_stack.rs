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

    /// Current accumulated transform (CTM). Identity at frame start.
    ///
    /// Composed in `f64`, the precision the display list records offsets in,
    /// and narrowed to `f32` only when read: a large ancestor offset and its
    /// child's nearly cancelling one keep their residual.
    current_transform: glam::DMat4,

    /// Current active scissor rectangle in physical pixels `(x, y, w, h)`.
    /// `None` means no axis-aligned scissor clip is active.
    current_scissor: crate::record::command_ir::ScissorRect,

    /// Active SDF rounded-rectangle clip uniform. All-zeros means no clip.
    current_rrect_clip: [f32; 8],
    /// Whether the active SDF clip has a hard edge (`Clip::HardEdge`) rather
    /// than a feathered one (`Clip::AntiAlias`).
    ///
    /// Saved and restored with the clip itself, so a hard clip nested inside a
    /// smooth one does not leak its mode outward on `restore`.
    current_clip_hard: bool,

    /// Active SDF superellipse clip uniform. All-zeros means no clip.
    current_rsuperellipse_clip: [f32; 12],

    /// Maps a device-space point into the space the active clip's bounds and
    /// radii are expressed in: `[a, b, c, d, tx, ty]`, columns first, so
    /// `local = (a, b) * p.x + (c, d) * p.y + (tx, ty)`.
    ///
    /// The clip slots hold LOCAL bounds — the shape the caller asked for,
    /// untransformed — and this is the inverse of the CTM that was current
    /// when the clip was set. Storing device-space bounds instead cannot
    /// express a rotation (an axis-aligned box has no rotated form) and
    /// mangles a non-uniform scale (a scaled circular corner is an ellipse,
    /// and one radius per corner cannot hold one).
    ///
    /// The drawn rrect already worked this way — `with_affine_transform` sends
    /// local bounds plus the affine and lets the shader place them. This is
    /// the same information, inverted, because the fragment stage starts from
    /// a device-space position and has to get back.
    ///
    /// Identity is `[1, 0, 0, 1, 0, 0]`.
    current_clip_inv: [f32; 6],

    /// Active SDF clip kind (`0` = none, `1` = rrect, `2` = rsuperellipse),
    /// kept in sync with `current_rrect_clip` and `current_rsuperellipse_clip`
    /// so unclipped draws skip 20 float comparisons and 72-byte `ResolvedClip` copies.
    sdf_clip_kind: u8,

    /// Whether a scissor, an SDF clip, a clip link or a clip group was
    /// installed since [`Self::take_clip_opened`] last read it: a chunk that
    /// opened none recorded every draw under the clip it was entered with,
    /// which is what the recording cache replays it under. A `restore` opens
    /// nothing; it returns to a state already seen.
    clip_opened: bool,
}

#[derive(Debug, Clone)]
struct SavedState {
    clip_chain: crate::record::clip_chain::ClipChain,
    transform: glam::DMat4,
    scissor: crate::record::command_ir::ScissorRect,
    rrect_clip: [f32; 8],
    rsuperellipse_clip: [f32; 12],
    clip_hard: bool,
    device_to_local: [f32; 6],
    sdf_clip_kind: u8,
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
    /// see `CLIP_HARD_BIT` in `shaders/common/clip.wgsl`.
    pub(crate) kind: [u32; 4],
    /// Device-to-clip-local mapping — see `GpuStateStack::current_clip_inv`.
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
            transform: self.current_transform,
            scissor: self.current_scissor,
            rrect_clip: self.current_rrect_clip,
            rsuperellipse_clip: self.current_rsuperellipse_clip,
            clip_hard: self.current_clip_hard,
            device_to_local: self.current_clip_inv,
            sdf_clip_kind: self.sdf_clip_kind,
        });
        self.current_scissor = None;
        self.current_rrect_clip = [0.0; 8];
        self.current_rsuperellipse_clip = [0.0; 12];
        self.current_clip_hard = false;
        self.current_clip_inv = CLIP_INV_IDENTITY;
        self.sdf_clip_kind = 0;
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
            self.current_rrect_clip = parent.rrect_clip;
            self.current_rsuperellipse_clip = parent.rsuperellipse_clip;
            self.current_clip_hard = parent.clip_hard;
            self.current_clip_inv = parent.device_to_local;
            self.sdf_clip_kind = parent.sdf_clip_kind;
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
        budget: &std::sync::Arc<crate::record::budget::RecordingBudget>,
    ) -> Result<(), crate::record::command_ir::RecordError> {
        self.clip_opened = true;
        let affine = crate::record::clip_geometry::ValidatedAffine::try_new(self.current_transform)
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

    /// Construct a pristine stack with identity transform, no scissor, and no SDF clips.
    pub(crate) fn new() -> Self {
        Self {
            saved: Vec::new(),
            current_clip_chain: crate::record::clip_chain::ClipChain::default(),
            clip_pool: crate::record::clip_chain::ClipLinkPool::default(),
            clip_groups: Vec::new(),
            current_transform: glam::DMat4::IDENTITY,
            current_scissor: None,
            current_rrect_clip: [0.0; 8],
            current_clip_hard: false,
            current_rsuperellipse_clip: [0.0; 12],
            current_clip_inv: CLIP_INV_IDENTITY,
            sdf_clip_kind: 0,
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
        self.current_rrect_clip = [0.0; 8];
        self.current_clip_hard = false;
        self.current_rsuperellipse_clip = [0.0; 12];
        self.current_clip_inv = CLIP_INV_IDENTITY;
        self.sdf_clip_kind = 0;
        // Identity is the construction-time value. Reset to the same initial
        // value so no cross-frame CTM leak can occur.
        self.current_transform = glam::DMat4::IDENTITY;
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
            transform: self.current_transform,
            scissor: self.current_scissor,
            rrect_clip: self.current_rrect_clip,
            rsuperellipse_clip: self.current_rsuperellipse_clip,
            clip_hard: self.current_clip_hard,
            device_to_local: self.current_clip_inv,
            sdf_clip_kind: self.sdf_clip_kind,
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
        self.current_transform = saved.transform;
        self.current_scissor = saved.scissor;
        self.current_rrect_clip = saved.rrect_clip;
        self.current_rsuperellipse_clip = saved.rsuperellipse_clip;
        self.current_clip_hard = saved.clip_hard;
        self.current_clip_inv = saved.device_to_local;
        self.sdf_clip_kind = saved.sdf_clip_kind;

        #[cfg(debug_assertions)]
        tracing::trace!("GpuStateStack::restore: depth={}", self.saved.len());
    }

    // =========================================================================
    // Transform mutators
    // =========================================================================

    /// Post-multiply the CTM by a translation.
    pub(crate) fn translate(&mut self, offset: Offset<f64>) {
        #[cfg(debug_assertions)]
        tracing::trace!("GpuStateStack::translate: offset={:?}", offset);

        self.current_transform *=
            glam::DMat4::from_translation(glam::dvec3(offset.dx, offset.dy, 0.0));
    }

    /// Post-multiply the CTM by a Z-axis rotation.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn rotate(&mut self, angle_radians: f32) {
        #[cfg(debug_assertions)]
        tracing::trace!("GpuStateStack::rotate: angle={}", angle_radians);

        self.current_transform *= glam::DMat4::from_rotation_z(f64::from(angle_radians));
    }

    /// Post-multiply the CTM by an arbitrary matrix — the whole matrix, so a
    /// skew or a perspective row survives. `Matrix4` and `glam::DMat4` are
    /// both column-major `[f64; 16]`; the conversion is a reinterpretation of
    /// the sixteen values, the inverse of [`Self::current_transform_matrix`].
    pub(crate) fn concat(&mut self, matrix: &flui_foundation::geometry::Matrix4) {
        #[cfg(debug_assertions)]
        tracing::trace!("GpuStateStack::concat: matrix={:?}", matrix);

        self.current_transform *= glam::DMat4::from_cols_array(&matrix.m);
    }

    /// Restore a command override without undoing clip mutations made under it.
    pub(crate) fn restore_transform(&mut self, matrix: &geometry::Matrix4) {
        self.current_transform = glam::DMat4::from_cols_array(&matrix.m);
    }

    /// Post-multiply the CTM by a uniform scale.
    #[cfg(test)]
    pub(crate) fn scale(&mut self, sx: f32, sy: f32) {
        #[cfg(debug_assertions)]
        tracing::trace!("GpuStateStack::scale: sx={}, sy={}", sx, sy);

        self.current_transform *=
            glam::DMat4::from_scale(glam::dvec3(f64::from(sx), f64::from(sy), 1.0));
    }

    // =========================================================================
    // Transform reads (Copy — no borrow conflict with mutable draw state)
    // =========================================================================

    /// The current accumulated transform as a `glam::Mat4`.
    ///
    /// Returns by **copy** so callers can read the transform then mutate other
    /// painter fields (e.g. `current_segment`) without a borrow conflict.
    #[inline]
    pub(crate) fn current_transform(&self) -> glam::Mat4 {
        self.current_transform.as_mat4()
    }

    /// The accumulated CTM as a [`flui_foundation::geometry::Matrix4`] (column-major).
    ///
    /// Both `glam::DMat4` and `flui_foundation::geometry::Matrix4` are column-major
    /// `[f64; 16]`, so the conversion is a direct reinterpret of the 16 values, at full
    /// precision. Transform baking and HiDPI device sizing depend on that layout.
    pub(crate) fn current_transform_matrix(&self) -> flui_foundation::geometry::Matrix4 {
        flui_foundation::geometry::Matrix4 {
            m: self.current_transform.to_cols_array(),
        }
    }

    /// Apply the CTM to a local-space point and return the screen-space result.
    pub(crate) fn apply_transform(&self, point: Point<f64>) -> Point<f64> {
        let p = self.current_transform * glam::dvec4(point.x, point.y, 0.0, 1.0);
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
    /// A hard edge (ADR-0098 §6): under a translation plus a positive
    /// axis-aligned scale each device edge snaps to the nearest pixel boundary,
    /// so a pixel is kept exactly when its centre is inside the clip — Skia's
    /// non-antialiased clip. A clip ending at column 10.75 keeps column 10
    /// (centre 10.5) and one starting at 0.75 drops column 0 (centre 0.5).
    /// Under rotation, skew or a reflection the device bounding box is covered
    /// instead, since no pixel grid lines up with the clip's edges. A clip with
    /// nothing behind it that must keep every partly covered pixel uses
    /// [`Self::clip_rect_enclosing`].
    pub(crate) fn clip_rect(&mut self, rect: Rect<f64>, surface_size: (u32, u32)) {
        let (x, y, width, height) = self.scissor_of(rect, surface_size);
        self.commit_scissor(rect, (x, y, width, height), surface_size);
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
    /// caller: the scissor is derived from the transformed corners, so a clip
    /// rect the caller has already grown to whole pixels is re-fractioned by
    /// any translation with a fractional part — which is every node at a
    /// non-integer offset, and every node at all under a fractional device
    /// pixel ratio. Growing before the transform is not merely insufficient,
    /// it is inert.
    pub(crate) fn clip_rect_enclosing(&mut self, rect: Rect<f64>, surface_size: (u32, u32)) {
        let scissor = Self::recorded_scissor(geometry::cover(self.device_bounds(rect)));
        self.commit_scissor(rect, scissor, surface_size);
    }

    /// `true` when the transform is a translation plus a positive axis-aligned
    /// scale: the only transforms under which device edges can be snapped
    /// (ADR-0098 §6). A rotation, skew, reflection or perspective term fails it.
    pub(crate) fn is_translate_scale(&self) -> bool {
        let m = self.current_transform();
        m.x_axis.y.abs() < 1e-6
            && m.y_axis.x.abs() < 1e-6
            && m.x_axis.x > 0.0
            && m.y_axis.y > 0.0
            && m.x_axis.w == 0.0
            && m.y_axis.w == 0.0
            && m.w_axis.w == 1.0
    }

    /// The clip rect's device bounding box as a [`Rect`].
    fn device_bounds(&self, rect: Rect<f64>) -> Rect<f64> {
        let (min_x, min_y, max_x, max_y) = self.device_aabb(rect);
        Rect::from_ltrb(
            f64::from(min_x),
            f64::from(min_y),
            f64::from(max_x),
            f64::from(max_y),
        )
    }

    /// Preserve signed device coordinates; replay clips against its attachment.
    fn recorded_scissor(rect: Rect<f64>) -> (i64, i64, u32, u32) {
        // All admitted filter frames lie within the exact f32 integer lattice
        // (2^24). Clamp BOTH edges to a wider conservative range before deriving
        // u32 extents; saturating an extent alone could erase an enclosing clip.
        const COORD_LIMIT: i64 = (1 << 30) - 1;
        let x = (rect.left() as i64).clamp(-COORD_LIMIT, COORD_LIMIT);
        let y = (rect.top() as i64).clamp(-COORD_LIMIT, COORD_LIMIT);
        let right = (rect.right() as i64).clamp(-COORD_LIMIT, COORD_LIMIT);
        let bottom = (rect.bottom() as i64).clamp(-COORD_LIMIT, COORD_LIMIT);
        (
            x,
            y,
            right.saturating_sub(x).clamp(0, i64::from(u32::MAX)) as u32,
            bottom.saturating_sub(y).clamp(0, i64::from(u32::MAX)) as u32,
        )
    }

    /// The clip rect's axis-aligned bounding box in device space, unrounded.
    ///
    /// The identity case is exact; otherwise the four corners are transformed
    /// and their AABB taken, which is conservative for a rotation — the box
    /// around a rotated box is larger than the box.
    fn device_aabb(&self, rect: Rect<f64>) -> (f32, f32, f32, f32) {
        let transform = self.current_transform();
        if transform == glam::Mat4::IDENTITY {
            return (
                (rect.left() as f32),
                (rect.top() as f32),
                (rect.right() as f32),
                (rect.bottom() as f32),
            );
        }
        let corners = [
            transform.transform_point3(glam::Vec3::new(rect.left() as f32, rect.top() as f32, 0.0)),
            transform.transform_point3(glam::Vec3::new(
                rect.right() as f32,
                rect.top() as f32,
                0.0,
            )),
            transform.transform_point3(glam::Vec3::new(
                rect.right() as f32,
                rect.bottom() as f32,
                0.0,
            )),
            transform.transform_point3(glam::Vec3::new(
                rect.left() as f32,
                rect.bottom() as f32,
                0.0,
            )),
        ];
        (
            corners.iter().map(|c| c.x).fold(f32::INFINITY, f32::min),
            corners.iter().map(|c| c.y).fold(f32::INFINITY, f32::min),
            corners
                .iter()
                .map(|c| c.x)
                .fold(f32::NEG_INFINITY, f32::max),
            corners
                .iter()
                .map(|c| c.y)
                .fold(f32::NEG_INFINITY, f32::max),
        )
    }

    /// Device-space axis-aligned bounding box typed in [`geometry::DeviceF64`].
    #[must_use]
    pub(crate) fn device_bounds_typed(&self, rect: Rect<f64>) -> Rect<geometry::DeviceF64> {
        let raw = self.device_bounds(rect);
        Rect::from_min_max(
            Point::new(
                geometry::DeviceF64::from_raw(raw.left()),
                geometry::DeviceF64::from_raw(raw.top()),
            ),
            Point::new(
                geometry::DeviceF64::from_raw(raw.right()),
                geometry::DeviceF64::from_raw(raw.bottom()),
            ),
        )
    }

    /// The hard-edge scissor of [`Self::clip_rect`]: edges snapped under a
    /// translation plus a positive scale, the bounding box covered otherwise.
    fn scissor_of(&self, rect: Rect<f64>, _surface_size: (u32, u32)) -> (i64, i64, u32, u32) {
        let device = self.device_bounds_typed(rect);
        let aligned = if self.is_translate_scale() {
            geometry::snap_device_edges(device)
        } else {
            geometry::cover_device(device)
        };
        Self::recorded_scissor(Rect::from_ltrb(
            aligned.left().get(),
            aligned.top().get(),
            aligned.right().get(),
            aligned.bottom().get(),
        ))
    }

    /// Intersect membership without clipping a foreground filter's input halo.
    fn commit_scissor(
        &mut self,
        rect: Rect<f64>,
        scissor: (i64, i64, u32, u32),
        _surface_size: (u32, u32),
    ) {
        let (x, y, width, height) = scissor;
        let new_scissor = if let Some((cx, cy, cw, ch)) = self.current_scissor {
            let intersection_left = x.max(cx);
            let intersection_top = y.max(cy);
            let right = x
                .saturating_add(i64::from(width))
                .min(cx.saturating_add(i64::from(cw)));
            let bottom = y
                .saturating_add(i64::from(height))
                .min(cy.saturating_add(i64::from(ch)));
            (
                intersection_left,
                intersection_top,
                right.saturating_sub(intersection_left).max(0) as u32,
                bottom.saturating_sub(intersection_top).max(0) as u32,
            )
        } else {
            scissor
        };
        self.current_scissor = Some(new_scissor);
        self.clip_opened = true;
        #[cfg(debug_assertions)]
        tracing::trace!(?rect, ?new_scissor, "Recorded device scissor");
        #[cfg(not(debug_assertions))]
        let _ = rect;
    }

    /// Set a SDF rounded-rectangle clip and clear any active rsuperellipse
    /// clip (the two kinds are mutually exclusive per-instance).
    ///
    /// Also applies a bounding-box `clip_rect` for early rasterizer rejection.
    pub(crate) fn clip_rrect(&mut self, rrect: RRect, surface_size: (u32, u32), hard: bool) {
        self.clip_opened = true;
        let resolved = self.resolve_rrect_clip(rrect, hard);
        self.current_clip_hard = hard;
        self.current_rrect_clip = resolved.rrect;
        self.current_clip_inv = resolved.device_to_local;
        // Clearing the superellipse clip prevents `apply_active_clip` from
        // continuing to apply the squircle SDF after the caller switches to a
        // plain rrect. The two clip kinds are mutually exclusive at the
        // per-instance `clip_kind` level.
        self.current_rsuperellipse_clip = [0.0; 12];
        self.sdf_clip_kind = u8::from(self.current_rrect_clip != [0.0; 8]);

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
        // radius past half the box is capped. The clip chain's mask carries
        // both axes and decides coverage for a clip layer
        // (`rrect_hit_testing_matches_the_mask_with_oversized_and_elliptical_radii`).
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

    /// Set an SDF superellipse (iOS-squircle) clip and clear any active rrect
    /// clip (the two kinds are mutually exclusive per-instance).
    ///
    /// Stores LOCAL bounds and radii plus the device-to-local mapping, exactly
    /// as [`Self::clip_rrect`] does. Unlike the rrect slot this one carries rx
    /// and ry per corner, so nothing collapses here at all.
    pub(crate) fn clip_rsuperellipse(
        &mut self,
        rse: flui_foundation::geometry::RSuperellipse,
        surface_size: (u32, u32),
        hard: bool,
    ) {
        // Assigned, not left alone: without this the squircle inherits
        // whatever mode an enclosing rounded clip set inside the same save,
        // which is a different clip's answer.
        self.current_clip_hard = hard;
        let rect = rse.outer_rect();

        self.clip_opened = true;
        self.current_rsuperellipse_clip = Self::rsuperellipse_slots(rse);
        self.current_clip_inv = Self::device_to_local(self.current_transform());
        // Clear the rrect clip to prevent `apply_active_clip` from falling
        // back to it. Mirror of the corresponding clear in `clip_rrect`.
        self.current_rrect_clip = [0.0; 8];
        self.sdf_clip_kind = if self.current_rsuperellipse_clip == [0.0; 12] {
            0
        } else {
            2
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

    /// Fast 1-byte check for whether an analytic SDF clip (`rrect` or `rsuperellipse`)
    /// is currently active.
    #[inline]
    pub(crate) const fn has_sdf_clip(&self) -> bool {
        self.sdf_clip_kind != 0
    }

    /// The currently-active SDF clip, resolved to the single form every
    /// consumer stores.
    ///
    /// Branch order: a non-trivial `current_rsuperellipse_clip` wins
    /// (`kind = 2`), otherwise the rrect slot is used (`kind = 1` when
    /// non-zero, `kind = 0` when both are zero).
    ///
    /// This is the ONE place that selection happens. Instanced primitives
    /// reach it through `apply_active_clip`; tessellated geometry, which has
    /// no instance to hang a slot on, reads it directly for its batch uniform.
    #[inline]
    pub(crate) fn active_clip(&self) -> ResolvedClip {
        match self.sdf_clip_kind {
            0 => ResolvedClip::NONE,
            2 => ResolvedClip {
                rrect: crate::record::instancing::reduce_superellipse_clip(
                    self.current_rsuperellipse_clip,
                ),
                kind: [2, 0, u32::from(self.current_clip_hard), 0],
                device_to_local: self.current_clip_inv,
            },
            _ => ResolvedClip {
                rrect: self.current_rrect_clip,
                kind: [1, 0, u32::from(self.current_clip_hard), 0],
                device_to_local: self.current_clip_inv,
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
    // P1: area_scale() correctness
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
        assert_eq!(identity.current_scissor(), Some((1, 1, 10, 10)));

        // Half-way edges: 0.5 and 10.5 both snap up, so the width stays 10.
        let mut half = identity_stack();
        half.clip_rect(Rect::from_ltrb(0.5, 0.5, 10.5, 10.5), surface);
        assert_eq!(half.current_scissor(), Some((1, 1, 10, 10)));

        // Under scale(2) + translate(0.1): [0.3, 5.3] → device [0.7, 10.7] → [1, 11).
        let mut scaled = identity_stack();
        scaled.translate(Offset::new(0.1, 0.1));
        scaled.scale(2.0, 2.0);
        scaled.clip_rect(Rect::from_ltrb(0.3, 0.3, 5.3, 5.3), surface);
        assert_eq!(scaled.current_scissor(), Some((1, 1, 10, 10)));
        let mut outside = identity_stack();
        outside.clip_rect(Rect::from_ltrb(-12.0, -8.0, 72.0, 80.0), surface);
        assert_eq!(outside.current_scissor(), Some((-12, -8, 84, 88)));
        outside.clip_rect(Rect::from_ltrb(-6.0, -20.0, 70.0, 75.0), surface);
        assert_eq!(outside.current_scissor(), Some((-6, -8, 76, 83)));
    }
}
