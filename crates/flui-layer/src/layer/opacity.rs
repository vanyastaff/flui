//! `OpacityLayer` — composites its subtree at an alpha, optionally with a blend mode.

use std::sync::Arc;

use flui_foundation::geometry::Offset;
use flui_painting::paint::BlendMode;

use crate::track::{MotionTrack, TrackTime};

/// Layer that applies opacity (alpha blending) to its children.
///
/// The opacity layer renders children to an offscreen buffer and then
/// composites the result with the specified alpha value.
///
/// # Performance
///
/// Opacity layers require offscreen rendering, which has a performance cost.
/// For static opacity, consider using `Color.withOpacity()` directly on
/// paint operations when possible.
///
/// # Optimization
///
/// - If `alpha == 0.0`, children can be skipped entirely
/// - If `alpha == 1.0`, the layer is a no-op and can be skipped
///
/// # Architecture
///
/// ```text
/// OpacityLayer
///   │
///   │ Render children to offscreen buffer
///   │ Composite with alpha value
///   ▼
/// Children rendered with transparency
/// ```
///
/// # Example
///
/// ```rust
/// use flui_layer::OpacityLayer;
///
/// // Create 50% transparent layer
/// let layer = OpacityLayer::new(0.5);
///
/// assert_eq!(layer.alpha(), 0.5);
/// assert!(!layer.is_invisible());
/// assert!(!layer.is_opaque());
/// ```
#[derive(Debug, Clone, PartialEq)]
pub struct OpacityLayer {
    /// Opacity value (0.0 = fully transparent, 1.0 = fully opaque)
    alpha: f64,

    /// Optional offset (for optimization, avoids extra OffsetLayer)
    offset: Offset<f64>,

    /// Blend mode applied when compositing this layer onto its parent.
    ///
    /// `SrcOver` for plain opacity layers; an advanced mode (e.g. Multiply)
    /// when the layer was created by a `saveLayer` with an explicit blend mode.
    blend: BlendMode,

    /// The alpha's motion, for a layer whose `alpha` is where that motion rests (ADR-0439 §2).
    track: Option<Arc<MotionTrack>>,
}

const _: () = assert!(size_of::<OpacityLayer>() <= 40);

impl OpacityLayer {
    /// Composites the subtree at `alpha` (clamped to `0.0..=1.0`) with `BlendMode::SrcOver`.
    #[inline]
    #[must_use]
    pub fn new(alpha: f64) -> Self {
        Self {
            alpha: super::unit_alpha(alpha),
            offset: Offset::ZERO,
            blend: BlendMode::SrcOver,
            track: None,
        }
    }

    /// Like [`Self::new`], also translating the subtree by `offset`.
    #[inline]
    #[must_use]
    pub fn with_offset(alpha: f64, offset: Offset<f64>) -> Self {
        Self {
            alpha: super::unit_alpha(alpha),
            offset,
            blend: BlendMode::SrcOver,
            track: None,
        }
    }

    /// An opacity group with an explicit blend mode, for `saveLayer` paths that carry an
    /// advanced mode (Multiply, Screen, …); plain opacity is always `SrcOver`.
    #[inline]
    #[must_use]
    pub fn with_blend(alpha: f64, offset: Offset<f64>, blend: BlendMode) -> Self {
        Self {
            alpha: super::unit_alpha(alpha),
            offset,
            blend,
            track: None,
        }
    }

    /// Composites the subtree at the alpha `track` states over time, translated by `offset`,
    /// with `BlendMode::SrcOver` (ADR-0439 §2). The layer's [`alpha`](Self::alpha) is the one
    /// the track comes to rest at; [`alpha_at`](Self::alpha_at) answers it at a time.
    #[inline]
    #[must_use]
    pub fn tracked(track: impl Into<Arc<MotionTrack>>, offset: Offset<f64>) -> Self {
        let track = Into::<Arc<MotionTrack>>::into(track);
        Self {
            alpha: super::unit_alpha(track.rest()),
            offset,
            blend: BlendMode::SrcOver,
            track: Some(track),
        }
    }

    /// The track the alpha follows, `None` for a layer that states its alpha alone.
    #[inline]
    #[must_use]
    pub fn track(&self) -> Option<&MotionTrack> {
        self.track.as_deref()
    }

    /// The alpha the group composites at at `at`, in `0.0..=1.0`: the one read the raster
    /// side takes at each tick. A spring that overshoots is held to the range.
    #[inline]
    #[must_use]
    pub fn alpha_at(&self, at: TrackTime) -> f64 {
        match &self.track {
            Some(track) if !track.is_settled(at) => super::unit_alpha(track.evaluate(at).value),
            _ => self.alpha,
        }
    }

    /// Alpha 0: the subtree composites to nothing.
    #[inline]
    #[must_use]
    pub const fn transparent() -> Self {
        Self {
            alpha: 0.0,
            offset: Offset::ZERO,
            blend: BlendMode::SrcOver,
            track: None,
        }
    }

    /// Alpha 1: the group is the identity for `SrcOver`.
    #[inline]
    #[must_use]
    pub const fn opaque() -> Self {
        Self {
            alpha: 1.0,
            offset: Offset::ZERO,
            blend: BlendMode::SrcOver,
            track: None,
        }
    }

    /// The group's alpha in `0.0..=1.0`.
    #[inline]
    #[must_use]
    pub const fn alpha(&self) -> f64 {
        self.alpha
    }

    /// The translation applied to the subtree (see [`Self::with_offset`]).
    #[inline]
    #[must_use]
    pub const fn offset(&self) -> Offset<f64> {
        self.offset
    }

    /// Whether alpha is 0.
    #[inline]
    #[must_use]
    pub fn is_invisible(&self) -> bool {
        self.alpha <= 0.0
    }

    /// Whether alpha is 1 (an identity group under `SrcOver`; not under an advanced blend).
    #[inline]
    #[must_use]
    pub fn is_opaque(&self) -> bool {
        self.alpha >= 1.0
    }

    /// Whether the layer translates its subtree.
    #[inline]
    #[must_use]
    pub fn has_offset(&self) -> bool {
        !self.offset.is_zero()
    }

    /// The blend mode: `SrcOver` for plain opacity, the caller's mode for advanced-blend groups.
    #[inline]
    #[must_use]
    pub const fn blend(&self) -> BlendMode {
        self.blend
    }
}

impl Default for OpacityLayer {
    fn default() -> Self {
        Self::opaque()
    }
}
