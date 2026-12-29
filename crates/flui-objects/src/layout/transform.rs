//! RenderTransform - applies a transformation matrix to a single child.

use std::sync::Arc;

use flui_foundation::Single;
use flui_foundation::geometry::{Matrix4, Offset, Size};
use flui_layer::{TrackTime, TransformTrack};
use flui_painting::Alignment;

use flui_rendering::{
    context::{BoxHitTestContext, BoxLayoutContext},
    parent_data::BoxParentData,
    traits::{Motion, PaintEffects, PaintTransform, RenderBox},
};

/// A render object that applies a transformation matrix to its child.
///
/// The transformation is applied around an origin point, which by default
/// is the center of the render object. The origin can be specified using
/// alignment or an explicit offset.
///
/// # Performance
///
/// A translation at rest moves its child without a layer; any other matrix, and a translation
/// in motion, is a layer, so a new matrix replays the child instead of painting it again.
///
/// # Example
///
/// ```
/// use flui_foundation::geometry::Matrix4;
/// use flui_objects::RenderTransform;
///
/// // Scale to 50%
/// let scaled = RenderTransform::scale(0.5, 0.5);
///
/// // Rotate 45 degrees around center
/// let rotated = RenderTransform::rotation(std::f64::consts::PI / 4.0);
///
/// // Custom matrix
/// let custom = RenderTransform::new(Matrix4::IDENTITY);
/// assert_eq!(*custom.transform(), Matrix4::IDENTITY);
/// assert_ne!(*scaled.transform(), *rotated.transform());
/// ```
#[derive(Debug, Clone)]
pub struct RenderTransform {
    /// The transformation matrix.
    transform: Matrix4,
    /// Origin for the transformation as alignment, or `None` for no
    /// alignment contribution at all.
    ///
    /// `None` is not the same as `Alignment::TOP_LEFT`: it means the
    /// alignment term is absent from the pivot, so an `origin` set alone acts
    /// alone. The bare constructor leaves it `None` while the
    /// `rotate`/`scale`/`flip` factories pass `Alignment::CENTER` explicitly.
    alignment: Option<Alignment>,
    /// Explicit origin offset, added to (not overriding) `alignment`'s own
    /// contribution — see `compute_origin`'s doc comment for the additive
    /// pivot formula.
    origin: Option<Offset>,
    /// Whether we have a child.
    has_child: bool,
    /// Whether hit-testing goes through the transform.
    ///
    /// `true` by default. With `false` the child is hit where it was LAID
    /// OUT rather than where it paints — what a decorative transform wants,
    /// so the moved pixels do not move the touch target. Paint and
    /// `hit_test_transform`-derived global coordinates are unaffected either
    /// way.
    transform_hit_tests: bool,
    /// Whether a run or a gesture is changing the matrix; `AtRest` until
    /// [`set_motion`](Self::set_motion) says otherwise (ADR-0425 §2).
    motion: Motion,
    /// The track that moves the child over the matrix, `None` for a matrix stated alone
    /// (ADR-0439 §2). Shared with the layer each paint states.
    track: Option<Arc<TransformTrack>>,
}

impl RenderTransform {
    /// Creates a new transform render object with the given matrix.
    pub fn new(transform: Matrix4) -> Self {
        Self {
            transform,
            // The bare constructor leaves `alignment` unset; the named
            // factories below opt into CENTER.
            alignment: None,
            origin: None,
            has_child: false,
            transform_hit_tests: true,
            motion: Motion::AtRest,
            track: None,
        }
    }

    /// Whether hit-testing goes through the transform. `true` by default.
    #[must_use]
    pub const fn transform_hit_tests(&self) -> bool {
        self.transform_hit_tests
    }

    /// Sets whether hit-testing goes through the transform.
    pub fn set_transform_hit_tests(&mut self, value: bool) -> flui_rendering::RenderUpdateImpact {
        if self.transform_hit_tests == value {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        self.transform_hit_tests = value;
        // Hit-testing reads this live from the render object; nothing painted
        // or laid out changes.
        flui_rendering::RenderUpdateImpact::NONE
    }

    /// Sets whether hit-testing goes through the transform.
    #[must_use]
    pub const fn with_transform_hit_tests(mut self, value: bool) -> Self {
        self.transform_hit_tests = value;
        self
    }

    /// Creates an identity transform (no transformation).
    pub fn identity() -> Self {
        Self::new(Matrix4::IDENTITY)
    }

    /// Creates a translation transform.
    ///
    /// No alignment, matching `Transform.translate`, which takes none: a
    /// translation is pivot-invariant, so an alignment term would cancel out
    /// anyway.
    pub fn translate(x: f64, y: f64) -> Self {
        Self::new(Matrix4::translation(x, y, 0.0))
    }

    /// Creates a scale transform about the box's centre.
    ///
    /// Centre, not the bare constructor's absent alignment — `Transform.scale`
    /// passes `Alignment.center` explicitly, and a scale about the top-left
    /// corner is almost never what a caller means.
    pub fn scale(sx: f64, sy: f64) -> Self {
        Self::new(Matrix4::scaling(sx, sy, 1.0)).with_alignment(Alignment::CENTER)
    }

    /// Creates a uniform scale transform.
    pub fn uniform_scale(scale: f64) -> Self {
        Self::scale(scale, scale)
    }

    /// Creates a rotation transform around the Z axis.
    ///
    /// # Arguments
    ///
    /// * `radians` - Rotation angle in radians.
    pub fn rotation(radians: f64) -> Self {
        // `Transform.rotate` passes `Alignment.center` explicitly, for the
        // same reason `scale` does.
        Self::new(Matrix4::rotation_z(radians)).with_alignment(Alignment::CENTER)
    }

    /// Creates a rotation transform from degrees.
    pub fn rotation_degrees(degrees: f64) -> Self {
        Self::rotation(degrees.to_radians())
    }

    /// Returns the transformation matrix.
    pub fn transform(&self) -> &Matrix4 {
        &self.transform
    }

    /// Whether the matrix is carried by an effect layer, which a new value of it patches.
    ///
    /// Read off the matrix as stated, since a setter knows no size: the answer is the same about
    /// any origin ([`PaintTransform::needs_layer`]), so a new alignment or origin does not change
    /// it.
    fn owns_effect_layer(&self) -> bool {
        let shown = PaintTransform::new(self.transform, self.motion);
        self.has_child
            && if self.track.is_some() {
                !shown.is_collapsed()
            } else {
                shown.needs_layer()
            }
    }

    /// Sets the transformation matrix.
    pub fn set_transform(&mut self, transform: Matrix4) -> flui_rendering::RenderUpdateImpact {
        if self.transform == transform {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        let owned_before = self.owns_effect_layer();
        self.transform = transform;
        let owned_after = self.owns_effect_layer();
        // A matrix that stays within the layered range (owns a TransformLayer
        // both before and after) lands only on that layer, so the frame can
        // rebuild it and replay the enclosing repaint boundary's retained
        // output instead of repainting the subtree — the same
        // `markNeedsCompositedLayerUpdate` shape a change of `RenderOpacity`
        // already uses. Crossing INTO or OUT OF the range (a translation at
        // rest ↔ anything else, or singular ↔ non-singular) is structural: the
        // layer itself appears or disappears, which a patch cannot express,
        // so only a repaint can serve it.
        let paint_or_layer = if owned_before && owned_after {
            flui_rendering::RenderUpdateImpact::COMPOSITED_LAYER_UPDATE
        } else {
            flui_rendering::RenderUpdateImpact::PAINT
        };
        paint_or_layer | flui_rendering::RenderUpdateImpact::SEMANTICS
    }

    /// States whether a run or a gesture is changing the matrix; `AtRest` when never called
    /// (ADR-0425 §2).
    ///
    /// A moving translation is carried by a layer and one at rest is a plain move
    /// ([`PaintTransform::needs_layer`]), so a statement that keeps a layer on both sides patches
    /// it and
    /// one that crosses repaints.
    pub fn set_motion(&mut self, motion: Motion) -> flui_rendering::RenderUpdateImpact {
        if self.motion == motion {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        let owned_before = self.owns_effect_layer();
        self.motion = motion;
        let owned_after = self.owns_effect_layer();
        match (owned_before, owned_after) {
            (true, true) => flui_rendering::RenderUpdateImpact::COMPOSITED_LAYER_UPDATE,
            (false, false) => flui_rendering::RenderUpdateImpact::NONE,
            _ => flui_rendering::RenderUpdateImpact::PAINT,
        }
    }

    /// Updates the alignment-relative pivot without replacing layout state.
    pub fn set_alignment(
        &mut self,
        alignment: Option<Alignment>,
    ) -> flui_rendering::RenderUpdateImpact {
        if self.alignment == alignment {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        self.alignment = alignment;
        // Pivot-only: `owns_effect_layer`'s predicate cannot flip on an
        // alignment change (see its doc), so reading it once after the
        // mutation — rather than before-and-after like `set_transform` — is
        // sufficient.
        let paint_or_layer = if self.owns_effect_layer() {
            flui_rendering::RenderUpdateImpact::COMPOSITED_LAYER_UPDATE
        } else {
            flui_rendering::RenderUpdateImpact::PAINT
        };
        paint_or_layer | flui_rendering::RenderUpdateImpact::SEMANTICS
    }

    /// Updates the explicit pivot without replacing layout state.
    pub fn set_origin(&mut self, origin: Option<Offset>) -> flui_rendering::RenderUpdateImpact {
        if self.origin == origin {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        self.origin = origin;
        // Pivot-only, same reasoning as `set_alignment` above.
        let paint_or_layer = if self.owns_effect_layer() {
            flui_rendering::RenderUpdateImpact::COMPOSITED_LAYER_UPDATE
        } else {
            flui_rendering::RenderUpdateImpact::PAINT
        };
        paint_or_layer | flui_rendering::RenderUpdateImpact::SEMANTICS
    }

    /// Sets the alignment for the transform origin.
    ///
    /// Also resets `origin` to `None` — callers that want both an alignment
    /// AND an explicit origin must call [`with_origin`](Self::with_origin)
    /// AFTER this, not before (see `compute_origin`'s additive formula:
    /// `origin` still combines with whatever `alignment` is set here, it's
    /// only a prior `with_origin` call that this clears).
    pub fn with_alignment(mut self, alignment: Alignment) -> Self {
        self.alignment = Some(alignment);
        self.origin = None;
        self
    }

    /// Removes the alignment contribution, leaving `origin` (if any) as the
    /// whole pivot.
    #[must_use]
    pub const fn without_alignment(mut self) -> Self {
        self.alignment = None;
        self
    }

    /// Sets an explicit origin for the transformation.
    pub fn with_origin(mut self, origin: Offset) -> Self {
        self.origin = Some(origin);
        self
    }

    /// Returns the alignment, or `None` when the pivot has no alignment term.
    pub fn alignment(&self) -> Option<Alignment> {
        self.alignment
    }

    /// Returns the explicit origin if set.
    pub fn origin(&self) -> Option<Offset> {
        self.origin
    }

    /// The track that moves the child over the matrix, `None` for a matrix stated alone.
    #[must_use]
    pub fn track(&self) -> Option<&TransformTrack> {
        self.track.as_deref()
    }

    /// States a whole motion over the matrix, in the node's own space, or takes it back with
    /// `None` (ADR-0439 §2).
    ///
    /// The node paints one transform layer that carries the track: the raster side samples
    /// it at each of its ticks with no frame from this tree, and a hit test reads the same
    /// track at the time it asks about, so the child is hit where it is drawn. Coordinate
    /// queries read the track at rest. A track that replaces a moving one keeps its value
    /// and velocity when its parts are made by [`MotionTrack::try_retarget`](flui_layer::MotionTrack::try_retarget).
    pub fn set_track(
        &mut self,
        track: Option<TransformTrack>,
    ) -> flui_rendering::RenderUpdateImpact {
        if self.track.as_deref() == track.as_ref() {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        let owned_before = self.owns_effect_layer();
        self.track = track.map(Arc::new);
        let owned_after = self.owns_effect_layer();
        let paint_or_layer = if owned_before && owned_after {
            flui_rendering::RenderUpdateImpact::COMPOSITED_LAYER_UPDATE
        } else {
            flui_rendering::RenderUpdateImpact::PAINT
        };
        paint_or_layer | flui_rendering::RenderUpdateImpact::SEMANTICS
    }

    /// The matrix the track puts over the node's own at `at`, the identity without a track.
    fn tracked_at(&self, at: TrackTime) -> Matrix4 {
        self.track
            .as_deref()
            .map_or(Matrix4::IDENTITY, |track| track.matrix_at(at))
    }

    /// Computes the effective pivot offset for the transform from the laid-out
    /// `size` (supplied by the driver from `RenderState`).
    ///
    /// The origin AND the alignment apply **additively** —
    /// `T(origin)·T(alignment.along_size)·transform·…` — so the pivot is
    /// `alignment.along_size(size) + origin`, not one or the other. When
    /// `alignment` is present it always contributes; `origin` is optional.
    fn compute_origin(&self, size: Size) -> Offset {
        let origin = self.origin.unwrap_or(Offset::ZERO);
        let Some(alignment) = self.alignment else {
            // No alignment term: an `origin` set alone acts alone.
            return origin;
        };
        let align_x = size.width * f64::midpoint(alignment.x, 1.0);
        let align_y = size.height * f64::midpoint(alignment.y, 1.0);
        Offset::new(align_x + origin.dx, align_y + origin.dy)
    }

    /// Computes the effective transform matrix with origin applied, using
    /// the laid-out `size` for an alignment-relative origin.
    fn effective_transform(&self, size: Size) -> Matrix4 {
        let origin = self.compute_origin(size);

        // Translate to origin, apply transform, translate back
        let to_origin = Matrix4::translation(-origin.dx, -origin.dy, 0.0);
        let from_origin = Matrix4::translation(origin.dx, origin.dy, 0.0);

        from_origin * self.transform * to_origin
    }
}

impl Default for RenderTransform {
    fn default() -> Self {
        Self::identity()
    }
}

impl flui_foundation::inspect::Inspect for RenderTransform {
    fn kind(&self) -> &'static str {
        "RenderTransform"
    }

    fn inspect(&self, out: &mut flui_foundation::inspect::Fields<'_>) {
        out.field("transform", &self.transform);
        if let Some(track) = &self.track {
            out.field("track_rest", &track.matrix_at(TrackTime::REST));
        }
        if let Some(alignment) = &self.alignment {
            out.field("alignment", alignment)
                .unit(flui_foundation::inspect::Unit::Fraction);
        }
        out.field("origin", &self.origin)
            .unit(flui_foundation::inspect::Unit::LogicalPx);
    }
}
impl RenderBox for RenderTransform {
    type Arity = Single;
    type ParentData = BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Single, BoxParentData>,
    ) -> flui_rendering::RenderResult<Size> {
        let constraints = *ctx.constraints();

        // A transform takes its child's size (or the smallest size when
        // childless). The committed size lands on `RenderState`; the
        // transform-origin hooks read it back via their `size` argument.
        if ctx.child_count() > 0 {
            self.has_child = true;
            // Layout child with same constraints
            ctx.layout_child(0, constraints)
        } else {
            self.has_child = false;
            Ok(constraints.smallest())
        }
    }

    flui_rendering::forward_single_child_box_queries!();

    fn hit_test(&self, ctx: &mut BoxHitTestContext<'_, Single, BoxParentData>) -> bool {
        // A transform does NOT test its own (untransformed) size — how the
        // untransformed size and the child's transformed position interact
        // is ill-defined, so only the child decides. A scale(2) child visually
        // covering 80×80 must be hittable across that whole area even
        // though this node's laid-out size is 40×40.
        //
        // The position is already where the child sits: with
        // `transform_hit_tests` the walk inverted `hit_test_transform` once,
        // mapped the position through it and pushed it onto the result (a
        // degenerate matrix refused the subtree before this call — zero
        // visual area, nothing hit). Without it the child is hit where it
        // was LAID OUT, and the position is the untransformed one.
        self.has_child && ctx.hit_test_child(0, *ctx.position())
    }

    fn skip_paint(&self, _: Size) -> bool {
        // The matrix as stated: an origin about it does not change the answer.
        PaintTransform::at_rest(self.transform).is_collapsed()
    }

    /// The effective matrix in a layer with the stated motion, unless it is a plain move that
    /// needs none ([`own_move`](Self::own_move)).
    ///
    /// The layer lies in the retained capture of the enclosing repaint boundary, where a change
    /// of the matrix or the motion replaces it with nothing painted again.
    fn paint_effects(&self, size: Size) -> PaintEffects {
        if !self.has_child {
            return PaintEffects::NONE;
        }
        let shown = self.effective_transform(size);
        if let Some(track) = &self.track {
            // The layer carries the track whatever the matrix, a translation included: its
            // place changes with time alone, which no plain move can state.
            let mut effects = PaintEffects::NONE.with_transform(PaintTransform::moving(shown));
            effects.track = Some(Arc::clone(track));
            return effects;
        }
        let shown = PaintTransform::new(shown, self.motion);
        match shown.move_without_layer() {
            Some(_) => PaintEffects::NONE,
            None => PaintEffects::NONE.with_transform(shown),
        }
    }

    fn own_move(&self, size: Size) -> Option<Offset> {
        if !self.has_child || self.track.is_some() {
            return None;
        }
        PaintTransform::new(self.effective_transform(size), self.motion).move_without_layer()
    }

    fn hit_test_transform(&self, size: Size, at: TrackTime) -> Option<Matrix4> {
        // `None` when hit-testing is untransformed, and the two halves have to
        // agree or the flag is worse than useless.
        //
        // This hook feeds the hit ENTRY's transform stack — the global-to-local
        // mapping a delivered event is localized through
        // (`PipelineOwner::hit_test_subtree` pushes its inverse), and is unset
        // by `transform_hit_tests: false` — NOT like `apply_paint_transform`,
        // which stays unconditional because it answers a different question
        // (where the child paints, for local-to-global).
        //
        // Reporting the matrix here while hit-testing untransformed would hand
        // the child a `local_position` mapped through a transform its hit did
        // not use, and a singular matrix would make delivery drop the entry
        // outright — so the target the flag promises would be hit and then
        // receive nothing.
        if !self.transform_hit_tests {
            return None;
        }
        // The track is read at the time the hit test asks about: the matrix the raster side
        // draws at that tick (ADR-0439 §4).
        Some(self.tracked_at(at) * self.effective_transform(size))
    }
}
