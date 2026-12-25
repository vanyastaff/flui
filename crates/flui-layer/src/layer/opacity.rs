//! `OpacityLayer`: composites its subtree as one picture, at an alpha and in a blend mode.

use std::sync::Arc;

use flui_foundation::geometry::Offset;
use flui_painting::paint::BlendMode;

use crate::track::{MotionTrack, TrackTime};

/// How a group is composited into the target under it: once, at an alpha and in a mode, whatever
/// its content overlaps (ADR-0447 §3).
///
/// The alpha and the mode are one value because neither is ordered before the other: a
/// half-transparent `Multiply` group is one offscreen target. Every reader of a group asks this
/// value what the composite does, and none compares the alpha or the mode itself.
///
/// ```rust
/// use flui_layer::GroupComposite;
/// use flui_painting::paint::BlendMode;
///
/// assert!(GroupComposite::new(1.0, BlendMode::SrcOver).is_identity());
/// assert!(!GroupComposite::new(1.0, BlendMode::Multiply).is_identity());
/// // An empty group in `DstIn` erases what is under it, so it is not hidden.
/// assert!(!GroupComposite::new(0.0, BlendMode::DstIn).is_hidden());
/// ```
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GroupComposite {
    /// Finite and in `0.0..=1.0`.
    alpha: f64,
    blend: BlendMode,
    isolated: bool,
}

// The private alpha is always finite.
impl Eq for GroupComposite {}

impl GroupComposite {
    /// The composite that draws the content as it is: alpha 1, source-over, not isolated.
    pub const IDENTITY: Self = Self::new(1.0, BlendMode::SrcOver);

    /// A composite at `alpha`, held to `0.0..=1.0`, in `blend`.
    ///
    /// NaN and a negative alpha are 0, positive infinity is 1, and both zero signs are positive
    /// zero.
    #[must_use]
    pub const fn new(alpha: f64, blend: BlendMode) -> Self {
        let alpha = if alpha > 0.0 {
            if alpha < 1.0 { alpha } else { 1.0 }
        } else {
            0.0
        };
        Self {
            alpha,
            blend,
            isolated: false,
        }
    }

    /// The same composite over a target of the group's own, also at alpha 1 and source-over: a
    /// blend mode inside the group reads what the group holds and nothing under it.
    #[must_use]
    pub const fn isolated(self) -> Self {
        Self {
            isolated: true,
            ..self
        }
    }

    /// The group's alpha in `0.0..=1.0`.
    #[must_use]
    pub const fn alpha(self) -> f64 {
        self.alpha
    }

    /// The mode the group is composited in.
    #[must_use]
    pub const fn blend(self) -> BlendMode {
        self.blend
    }

    /// Whether the group has a target of its own whatever its alpha and mode are
    /// ([`Self::isolated`]).
    #[must_use]
    pub const fn is_isolated(self) -> bool {
        self.isolated
    }

    /// Whether the content drawn straight into the target gives the same pixels: alpha 1,
    /// source-over, not isolated. Such a group needs no layer.
    #[must_use]
    pub const fn is_identity(self) -> bool {
        self.draws_as_recorded() && !self.isolated
    }

    /// Whether the group shows nothing and leaves the target as it is, whatever it holds: alpha 0
    /// under a mode that keeps the destination under a transparent source.
    #[must_use]
    pub const fn is_hidden(self) -> bool {
        self.alpha == 0.0 && !self.reaches_past_its_content()
    }

    /// Whether the content reaches the target with the pixels it was drawn with: alpha 1 and
    /// source-over, isolated or not.
    #[must_use]
    pub const fn draws_as_recorded(self) -> bool {
        self.alpha == 1.0 && matches!(self.blend, BlendMode::SrcOver)
    }

    /// Whether the composite can change a pixel the content did not ink: the mode does not keep
    /// the destination under a transparent source.
    #[must_use]
    pub const fn reaches_past_its_content(self) -> bool {
        !self.blend.keeps_destination_under_transparent_source()
    }

    /// The alpha the content is seen at: [`Self::alpha`], or 0 under a mode that shows no colour
    /// of its source.
    #[must_use]
    pub const fn shown_alpha(self) -> f64 {
        match self.blend {
            BlendMode::Clear | BlendMode::Dst | BlendMode::DstIn | BlendMode::DstOut => 0.0,
            _ => self.alpha,
        }
    }
}

/// Composites its subtree as one group ([`GroupComposite`]).
///
/// The engine draws the subtree into a target of its own and composites that once, so what
/// overlaps inside it shows through nowhere. A group whose composite is the identity, and one the
/// engine can prove equal without a target, is drawn straight into the target under it.
///
/// ```rust
/// use flui_foundation::geometry::Offset;
/// use flui_layer::{GroupComposite, OpacityLayer};
/// use flui_painting::paint::BlendMode;
///
/// let half = OpacityLayer::new(0.5);
/// assert_eq!(half.alpha(), 0.5);
///
/// let multiply = GroupComposite::new(0.5, BlendMode::Multiply);
/// assert_eq!(OpacityLayer::group(multiply, Offset::ZERO).composite(), multiply);
/// ```
#[derive(Debug, Clone, PartialEq)]
pub struct OpacityLayer {
    /// The composite of a layer with no track, and the one a tracked layer rests at.
    composite: GroupComposite,

    /// A translation of the subtree, which saves an `OffsetLayer`.
    offset: Offset<f64>,

    /// The alpha's motion, for a layer whose alpha is where that motion rests (ADR-0439 §2).
    track: Option<Arc<MotionTrack>>,
}

const _: () = assert!(size_of::<OpacityLayer>() <= 40);

impl OpacityLayer {
    /// Composites the subtree at `alpha`, source-over.
    #[inline]
    #[must_use]
    pub const fn new(alpha: f64) -> Self {
        Self::with_offset(alpha, Offset::ZERO)
    }

    /// Like [`Self::new`], also translating the subtree by `offset`.
    #[inline]
    #[must_use]
    pub const fn with_offset(alpha: f64, offset: Offset<f64>) -> Self {
        Self::group(GroupComposite::new(alpha, BlendMode::SrcOver), offset)
    }

    /// Composites the subtree, translated by `offset`, as `composite` states.
    #[inline]
    #[must_use]
    pub const fn group(composite: GroupComposite, offset: Offset<f64>) -> Self {
        Self {
            composite,
            offset,
            track: None,
        }
    }

    /// Composites the subtree at the alpha `track` states over time, translated by `offset`,
    /// source-over (ADR-0439 §2). The layer's [`composite`](Self::composite) is the one the track
    /// comes to rest at; [`composite_at`](Self::composite_at) answers it at a time.
    #[inline]
    #[must_use]
    pub fn tracked(track: impl Into<Arc<MotionTrack>>, offset: Offset<f64>) -> Self {
        let track = Into::<Arc<MotionTrack>>::into(track);
        Self {
            composite: GroupComposite::new(track.rest(), BlendMode::SrcOver),
            offset,
            track: Some(track),
        }
    }

    /// The track the alpha follows, `None` for a layer that states its alpha alone.
    #[inline]
    #[must_use]
    pub fn track(&self) -> Option<&MotionTrack> {
        self.track.as_deref()
    }

    /// How the group is composited, for a tracked layer once its track has settled.
    #[inline]
    #[must_use]
    pub const fn composite(&self) -> GroupComposite {
        self.composite
    }

    /// How the group is composited at `at`: the one read the raster side takes at each tick. A
    /// spring that overshoots is held to the range of an alpha.
    #[inline]
    #[must_use]
    pub fn composite_at(&self, at: TrackTime) -> GroupComposite {
        match &self.track {
            Some(track) if !track.is_settled(at) => GroupComposite {
                alpha: GroupComposite::new(track.evaluate(at).value, BlendMode::SrcOver).alpha,
                ..self.composite
            },
            _ => self.composite,
        }
    }

    /// The alpha of [`Self::composite`].
    #[inline]
    #[must_use]
    pub const fn alpha(&self) -> f64 {
        self.composite.alpha
    }

    /// The translation applied to the subtree (see [`Self::with_offset`]).
    #[inline]
    #[must_use]
    pub const fn offset(&self) -> Offset<f64> {
        self.offset
    }

    /// Whether the layer translates its subtree.
    #[inline]
    #[must_use]
    pub fn has_offset(&self) -> bool {
        !self.offset.is_zero()
    }
}

/// The identity: alpha 1, source-over, no offset.
impl Default for OpacityLayer {
    fn default() -> Self {
        Self::group(GroupComposite::IDENTITY, Offset::ZERO)
    }
}
