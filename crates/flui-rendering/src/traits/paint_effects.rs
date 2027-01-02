//! A node's own paint effects as one value.
//!
//! [`PaintEffects`] replaces a family of separate hooks (alpha, blend,
//! transform, and the clip scopes a node opened for itself inside `paint`)
//! with one declarative value the walk reads once per node. The shape
//! mirrors Jetpack Compose's `Modifier.graphicsLayer` — a single layer
//! value (`alpha`, `clip`, `scale`/`rotation`/`translation`, ...) whose
//! properties update without re-recording the content that draws through
//! it; FLUI keeps its own retained layer tree underneath, but the
//! producer-facing contract is the same: describe the layer, don't
//! imperatively push and pop it.

use flui_foundation::geometry::{Matrix4, Offset, Point, RRect, RSuperellipse, Rect, Size};
use flui_layer::{
    GroupComposite, LayerClip, MotionTrack, RoundedShape, TrackTime, TransformMotion,
};
use flui_painting::paint::{BlendMode, Clip, Path};

use flui_interaction::pointer::{
    InteractionDispatchError, PathClipTarget, read_path_clip_target, resolve_path_clip_target,
};

use super::PaintFilter;

/// A node's own paint effects, in the order they wrap the node's content.
///
/// # Nesting is fixed on the type, outermost first: `opacity`, `clip`, `filter`,
/// then `transform`
///
/// Transform is innermost by necessity: [`Self::opacity`], [`Self::clip`]
/// and [`Self::filter`] are stated in the node's own coordinate space, and
/// the transform maps a child's space into that space — anything placed
/// inside the transform would be read in the child's (possibly scaled)
/// coordinates instead. The filter is inside the clip, so that a blur does
/// not spill past the node's clip and a tint of transparent pixels fills the
/// clip and no more. Opacity is outermost because it is a group alpha over
/// everything the node contributes: it fades the picture the filter finished
/// (ADR-0447 §2). It commutes with the clip only under a mode that keeps what is
/// behind a transparent group: one that does not reaches all the clips above the
/// node allow, which the node's own clip does not bound.
///
/// A node that needs opacity *inside* a filter, or a blur that spills past
/// its clip, says so with another node and never by reordering the fields
/// on this type. A node that genuinely needs a different nesting keeps that scope in `paint` instead of
/// reaching for this value, and forgoes the update-only path for it.
///
/// # `Clip::None` is still a layer
///
/// A [`PaintClip`] whose `behavior` is [`Clip::None`] is not the absence
/// of a clip — the field is still `Some`, and the shape still describes a
/// layer scope; the engine simply skips pushing the clip primitive when it
/// builds that layer. A node whose clip is gated by something other than
/// an explicit clip-behavior property (for example, an overflow check
/// derived from layout) returns `None` for [`Self::clip`] instead: the
/// two conventions exist because one is a property value and the other is
/// a layout-derived decision about whether the scope exists at all.
///
/// # Construction
///
/// This type is `#[non_exhaustive]` with public fields: build one from
/// [`Self::NONE`] and the by-value `with_*` builders below. Cross-crate
/// callers cannot use struct-literal syntax or `..Default::default()`
/// (hence no `Default` impl — one would invite exactly that, which
/// `#[non_exhaustive]` rejects), and adding a field later stays additive.
///
/// # Purity and read sites
///
/// A producer's `paint_effects` must be pure in `(self, size)`: it must
/// not run user code and must not depend on `paint` having already run.
/// The value is read from three places — the paint walk (building a real
/// layer), the composited-layer-update patch arm (rebuilding just the
/// layer's properties without re-recording the node's content), and the
/// defaults of `apply_paint_transform` and `drawn_transform` (`.transform` only, used by coordinate
/// queries such as `transform_to` outside any paint walk). Purity is what
/// makes reading the value safe from all three call sites.
///
/// # Size
///
/// Small enough to return by value (352 bytes at most): built once per node per
/// read and consumed by move, never stored.
///
/// # Examples
///
/// ```
/// use flui_rendering::traits::{PaintClip, PaintEffects, PaintOpacity};
/// use flui_foundation::geometry::Rect;
/// use flui_painting::paint::Clip;
///
/// let effects = PaintEffects::NONE
///     .with_opacity(PaintOpacity::new(0.5))
///     .with_clip(PaintClip::Rect { rect: Rect::ZERO, behavior: Clip::HardEdge });
/// assert_eq!(effects.opacity.map(|o| o.alpha()), Some(0.5));
/// assert!(matches!(effects.clip, Some(PaintClip::Rect { .. })));
/// assert!(effects.transform.is_none());
/// ```
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct PaintEffects {
    /// The group everything this node paints is composited as, its clip,
    /// filter and transform included: an alpha and a blend mode. `None` means
    /// the node contributes no group of its own.
    pub opacity: Option<PaintOpacity>,

    /// The track the alpha of the node's group follows, source-over, in place of
    /// [`Self::opacity`] (ADR-0439 §2). Shared as [`Self::track`] is.
    pub fade: Option<std::sync::Arc<MotionTrack>>,

    /// The clip scope this node opens around its content, in the node's
    /// own (pre-transform) coordinate space. `None` means the node opens
    /// no clip layer.
    pub clip: Option<PaintClip>,

    /// The filter over everything this node paints, in the node's own space, inside its clip.
    /// `None` means the node opens no filter layer. A filter that changes no pixel keeps its
    /// layer, so an animation through it changes no structure, and the engine opens no group for
    /// it.
    pub filter: Option<PaintFilter>,

    /// The transform this node applies to its content, mapping the
    /// node's children into the node's own space. `None` means the node
    /// applies no transform layer. Its motion is the one the node's driver
    /// states (ADR-0425 §2).
    pub transform: Option<PaintTransform>,

    /// The track the node's transform follows: a motion in the node's own space,
    /// applied over [`Self::transform`] or, without one, alone (ADR-0439 §2). The scene
    /// carries it on the node's transform layer, which the raster side samples at each tick;
    /// the node answers the same track from `hit_test_transform`. Shared by the version of the
    /// scene that carries it.
    pub track: Option<std::sync::Arc<flui_layer::TransformTrack>>,
}

const _: () = assert!(size_of::<PaintEffects>() <= 352);

impl PaintEffects {
    /// No effects: the node contributes no opacity, clip, filter, or transform
    /// layer of its own.
    pub const NONE: Self = Self {
        opacity: None,
        fade: None,
        clip: None,
        filter: None,
        transform: None,
        track: None,
    };

    /// Returns `self` with [`Self::opacity`] set.
    ///
    /// Not `const fn`: kept symmetric with [`Self::with_clip`] and
    /// [`Self::with_transform`] rather than special-cased, even though
    /// this particular builder has no drop glue of its own.
    #[must_use]
    pub fn with_opacity(mut self, opacity: PaintOpacity) -> Self {
        self.opacity = Some(opacity);
        self
    }

    /// Returns `self` with [`Self::clip`] set.
    ///
    /// Not `const fn`: [`PaintClip::Path`] carries a [`Path`], whose shared curves
    /// need drop glue a `const fn` builder cannot have.
    #[must_use]
    pub fn with_clip(mut self, clip: PaintClip) -> Self {
        self.clip = Some(clip);
        self
    }

    /// Returns `self` with [`Self::filter`] set.
    #[must_use]
    pub fn with_filter(mut self, filter: PaintFilter) -> Self {
        self.filter = Some(filter);
        self
    }

    /// Returns `self` with [`Self::transform`] set.
    ///
    /// Not `const fn`: kept symmetric with [`Self::with_clip`] rather
    /// than special-cased.
    #[must_use]
    pub fn with_transform(mut self, transform: PaintTransform) -> Self {
        self.transform = Some(transform);
        self
    }

    /// The matrix the node's content is drawn under: [`Self::transform`], moved to where
    /// [`Self::track`] comes to rest, since a coordinate query names no time (ADR-0439 §4). `None`
    /// without either.
    pub(crate) fn matrix_at_rest(&self) -> Option<Matrix4> {
        self.tracked_matrix(TrackTime::REST)
            .or_else(|| self.transform.map(|transform| *transform.matrix()))
    }

    /// The matrix the node's content is drawn under at `at` while [`Self::track`] moves it;
    /// `None` without a track.
    pub(crate) fn tracked_matrix(&self, at: TrackTime) -> Option<Matrix4> {
        let moved = self.track.as_ref()?.matrix_at(at);
        Some(self.transform.map_or(moved, |base| moved * *base.matrix()))
    }

    /// The alpha the window shows the node's group at, at `at`: that of [`Self::fade`] then, or of
    /// [`Self::opacity`].
    pub(crate) fn shown_alpha(&self, at: TrackTime) -> f64 {
        let group = match (&self.fade, self.opacity) {
            (Some(fade), _) => PaintOpacity::new(fade.evaluate(at).value),
            (None, Some(group)) => group,
            (None, None) => return 1.0,
        };
        group.composite().shown_alpha()
    }
}

/// `matrix`, that of a node's effects, over `own_move`, the plain move inside them
/// ([`RenderObject::own_move`](super::RenderObject::own_move)), which is none unless finite; `None`
/// without either.
pub(crate) fn with_move(matrix: Option<Matrix4>, own_move: Option<Offset>) -> Option<Matrix4> {
    let Some(by) = own_move.filter(|by| by.is_finite()) else {
        return matrix;
    };
    let by = Matrix4::translation(by.dx, by.dy, 0.0);
    Some(matrix.map_or(by, |matrix| matrix * by))
}

/// The transform a node applies to its content, with the [`TransformMotion`] its driver states
/// (ADR-0425 §2).
///
/// It reaches the scene as a [`TransformLayer`](flui_layer::TransformLayer) of the same matrix
/// and motion. No constructor takes a bare matrix: each states the motion.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PaintTransform {
    matrix: Matrix4,
    motion: TransformMotion,
}

impl PaintTransform {
    /// `matrix` changing as `motion` states.
    #[must_use]
    pub const fn new(matrix: Matrix4, motion: TransformMotion) -> Self {
        Self { matrix, motion }
    }

    /// A transform that holds its value: content snaps to the device grid through it.
    #[must_use]
    pub const fn at_rest(matrix: Matrix4) -> Self {
        Self {
            matrix,
            motion: TransformMotion::AtRest,
        }
    }

    /// A transform that a run or a gesture is changing.
    #[must_use]
    pub const fn moving(matrix: Matrix4) -> Self {
        Self {
            matrix,
            motion: TransformMotion::Moving,
        }
    }

    /// The matrix mapping the node's children into the node's own space.
    #[must_use]
    pub const fn matrix(&self) -> &Matrix4 {
        &self.matrix
    }

    /// Whether a run or a gesture is changing the matrix.
    #[must_use]
    pub const fn motion(&self) -> TransformMotion {
        self.motion
    }

    /// Whether what is painted through the matrix cannot occupy a pixel: the map it makes of the
    /// plane ([`Matrix4::flattened`]) has a zero determinant, which presses it to a line or a
    /// point, or a non-finite one, which leaves no geometry. A scale of depth alone, a zero one
    /// included, hides nothing, since a layer is drawn on the plane (ADR-0437).
    ///
    /// The answer is the same for a matrix taken about any origin, `T(o) · M · T(-o)`, since a
    /// translation has a determinant of one, so what skips a paint needs no size. A hit test asks
    /// more: that the inverse it computes is finite (ADR-0113).
    #[must_use]
    pub fn is_collapsed(&self) -> bool {
        let determinant = self.matrix.flattened().determinant();
        determinant == 0.0 || !determinant.is_finite()
    }

    /// Whether the matrix is carried by a layer: while moving, every matrix but the identity, a
    /// pure translation included, so that a frame of the motion patches the layer; at rest, every
    /// matrix that is not a pure translation (ADR-0425 §2). One that is collapsed
    /// ([`Self::is_collapsed`]) paints nothing and has none.
    ///
    /// A change of the matrix or the motion between two that have a layer is a change of that
    /// layer; one that brings the layer or takes it is a change of paint.
    ///
    /// The answer is the same for a matrix taken about any origin, `T(o) · M · T(-o)`: a
    /// translation is itself there, and nothing else becomes one.
    #[must_use]
    pub fn needs_layer(&self) -> bool {
        if self.is_collapsed() {
            return false;
        }
        match self.motion {
            TransformMotion::AtRest => self.matrix.as_translation().is_none(),
            TransformMotion::Moving => self.matrix.as_translation() != Some((0.0, 0.0)),
        }
    }

    /// How far a matrix that has no layer ([`Self::needs_layer`]) moves what is painted through
    /// it: [`RenderObject::own_move`](super::RenderObject::own_move). `None` for one that has a
    /// layer, and for a collapsed one.
    #[must_use]
    pub fn move_without_layer(&self) -> Option<Offset> {
        if self.is_collapsed() || self.needs_layer() {
            return None;
        }
        (self.matrix.as_translation()).map(|(dx, dy)| Offset::new(dx, dy))
    }
}

/// A node's own group, expressed as a paint effect: the alpha and the blend mode everything the
/// node paints is composited with, once.
///
/// [`Self::new`] states an alpha, source-over. [`Self::with_blend`] and [`Self::isolated`] state
/// the rest of the [`GroupComposite`] the group's layer holds, which answers every question about
/// it (ADR-0447 §3).
///
/// ```
/// use flui_painting::paint::BlendMode;
/// use flui_rendering::traits::PaintOpacity;
///
/// let shade = PaintOpacity::new(0.4).with_blend(BlendMode::Multiply);
/// assert_eq!(shade.alpha(), 0.4);
/// assert_eq!(shade.composite().blend(), BlendMode::Multiply);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct PaintOpacity {
    composite: GroupComposite,
}

impl PaintOpacity {
    /// Creates a group opacity, source-over, clamping to `0.0..=1.0`.
    ///
    /// NaN and negative values become zero; positive infinity becomes one.
    /// Both zero signs are canonicalized to positive zero.
    #[must_use]
    pub const fn new(alpha: f64) -> Self {
        Self {
            composite: GroupComposite::new(alpha, BlendMode::SrcOver),
        }
    }

    /// The same group composited in `mode` with what is behind it: the nearest group above it
    /// that has a target of its own, or the page. An isolated group stays isolated.
    #[must_use]
    pub const fn with_blend(self, mode: BlendMode) -> Self {
        let composite = GroupComposite::new(self.composite.alpha(), mode);
        Self {
            composite: if self.composite.is_isolated() {
                composite.isolated()
            } else {
                composite
            },
        }
    }

    /// The same group over a target of its own, also at alpha 1: what blends inside it reads the
    /// group and not the page. A parent that fades a blending child states it, so that the end
    /// of the fade changes nothing but the alpha.
    #[must_use]
    pub const fn isolated(self) -> Self {
        Self {
            composite: self.composite.isolated(),
        }
    }

    /// The normalized alpha applied to everything the node paints.
    ///
    /// One is valid when a producer keeps a stable group layer even at full
    /// opacity instead of omitting its opacity effect.
    #[must_use]
    pub const fn alpha(self) -> f64 {
        self.composite.alpha()
    }

    /// How the group is composited.
    #[must_use]
    pub const fn composite(self) -> GroupComposite {
        self.composite
    }
}

/// A node's own clip scope, expressed as a paint effect.
///
/// No `PartialEq`: nothing in production compares two `PaintClip` values,
/// and comparing a path clip would compare its curves. Test oracles compare
/// the layers this value produces (kind, plus rect/rrect fields, or the
/// path's own equality).
///
/// # Construction
///
/// Unlike [`PaintEffects`], each existing variant stays directly
/// constructible with ordinary struct-literal syntax from any crate —
/// `#[non_exhaustive]` on an enum only forces a wildcard arm on a
/// downstream `match`, so a producer writes `PaintClip::Rect { rect,
/// behavior }` and needs no builder.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub enum PaintClip {
    /// Axis-aligned rectangular clip.
    Rect {
        /// The clip rectangle, in the node's own coordinate space.
        rect: Rect<f64>,
        /// How to handle content outside the clip boundary.
        behavior: Clip,
    },
    /// Rounded-rectangle clip.
    RRect {
        /// The rounded clip rectangle, in the node's own coordinate
        /// space: one that stands still, or one whose sides and corners follow motion tracks.
        rrect: LayerClip<RRect>,
        /// How to handle content outside the clip boundary.
        behavior: Clip,
    },
    /// Rounded-superellipse clip: corners blend continuously into the
    /// edges.
    RSuperellipse {
        /// The clip shape, in the node's own coordinate space, as [`Self::RRect`]'s.
        rsuperellipse: LayerClip<RSuperellipse>,
        /// How to handle content outside the clip boundary.
        behavior: Clip,
    },
    /// Arbitrary path clip with a statically known shape.
    Path {
        /// A clone shares the path's built curves, so every reader (including a
        /// coordinate query building this value just to read
        /// [`PaintEffects::transform`]) bumps a refcount instead of copying them.
        path: Path,
        /// How to handle content outside the clip boundary.
        behavior: Clip,
    },

    /// A path clip whose shape is a function of the node's size, resolved
    /// through the owner lane by the paint walk rather than by the
    /// producer. The descriptor carries a weak owner-lane token plus the size
    /// the clipper is evaluated at, so building this value on a coordinate
    /// query (`transform_to` through a `ClipPath` with a custom clipper)
    /// runs no user code and allocates nothing; the walk resolves it once,
    /// inside the paint frame, with [`resolve_path_clip`].
    ///
    /// [`Clip::None`] still yields a layer for this variant, exactly as it
    /// does for [`Self::Rect`], [`Self::RRect`], and [`Self::Path`].
    PathTarget {
        /// The owner-lane token registered for the clipper.
        target: PathClipTarget,
        /// The size the clipper is evaluated at — the `size` the
        /// producer's `paint_effects(size)` was asked for. Carried here
        /// because the walk builds layers from the descriptor alone
        /// (own-effect arm, patch arm, and fragment-scope replay) and
        /// must not need the node back to evaluate it.
        size: Size,
        /// How to handle content outside the clip boundary.
        behavior: Clip,
    },
}

impl PaintClip {
    /// How content outside the clip is handled.
    #[must_use]
    pub const fn behavior(&self) -> Clip {
        match self {
            Self::Rect { behavior, .. }
            | Self::RRect { behavior, .. }
            | Self::RSuperellipse { behavior, .. }
            | Self::Path { behavior, .. }
            | Self::PathTarget { behavior, .. } => *behavior,
        }
    }

    /// Whether `position` is inside the shape, whatever the behaviour; inside the one at rest,
    /// where it moves. A [`Self::PathTarget`] is
    /// read as the paint last drew it ([`read_path_clip`]).
    #[must_use]
    pub fn contains(&self, position: Point) -> bool {
        match self {
            Self::Rect { rect, .. } => rect.contains(position),
            Self::RRect { rrect, .. } => rrect.contains(position),
            Self::RSuperellipse { rsuperellipse, .. } => rsuperellipse.contains(position),
            Self::Path { path, .. } => path.contains(position),
            Self::PathTarget { target, size, .. } => {
                read_path_clip(target.clone(), *size).contains(position)
            }
        }
    }

    /// Whether the shape holds nothing at any time. A path is not looked into: one that a function
    /// gives, or whose curves enclose no area, is not called empty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        match self {
            Self::Rect { rect, .. } => rect.is_empty(),
            Self::RRect { rrect, .. } => rrect.bounds().is_empty(),
            Self::RSuperellipse { rsuperellipse, .. } => rsuperellipse.bounds().is_empty(),
            Self::Path { .. } | Self::PathTarget { .. } => false,
        }
    }

    /// A rectangle that holds the part of the shape inside a box of `size`, for a reader that
    /// asks what is certainly cut. It may be larger than the shape: the bounds of a path that a
    /// function gives are the box, since its own would take a run of that function. Of a shape that
    /// moves it is the one at rest.
    #[must_use]
    pub fn approximate_bounds(&self, size: Size) -> Rect {
        match self {
            Self::Rect { rect, .. } => *rect,
            Self::RRect { rrect, .. } => rrect.at_rest().outer(),
            Self::RSuperellipse { rsuperellipse, .. } => rsuperellipse.at_rest().outer(),
            Self::Path { path, .. } => path.compute_bounds(),
            Self::PathTarget { .. } => Rect::from_origin_size(Point::ZERO, size),
        }
    }
}

/// The path of a [`PaintClip::PathTarget`] for a paint: the application's function is asked anew,
/// through the active owner lane.
///
/// On any resolution failure (no lane active, an unregistered target) the clip degrades to the
/// whole box, a rectangle path of `size` at the origin, as in [`read_path_clip`].
#[must_use]
pub fn resolve_path_clip(target: PathClipTarget, size: Size) -> Path {
    given_or_whole_box(resolve_path_clip_target(target, size), size)
}

/// The path of a [`PaintClip::PathTarget`] for a reader beside the paint, a hit test or the bounds a
/// `RenderPhysicalShape` answers for assistive technology: what the function gave
/// the last paint for `size`, so that a pointer moving over the clip does not run it at each
/// event ([`read_path_clip_target`]).
#[must_use]
pub fn read_path_clip(target: PathClipTarget, size: Size) -> Path {
    given_or_whole_box(read_path_clip_target(target, size), size)
}

fn given_or_whole_box(given: Result<Path, InteractionDispatchError>, size: Size) -> Path {
    given.unwrap_or_else(|error| {
        tracing::debug!(?error, "path clip target resolution failed");
        Path::rectangle(Rect::from_origin_size(Point::ZERO, size))
    })
}
