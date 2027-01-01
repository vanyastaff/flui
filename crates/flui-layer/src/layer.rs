//! The closed [`Layer`] vocabulary: every compositor primitive the paint walk
//! can emit and the GPU backend must lower.
//!
//! A `Picture` draws; every other variant is a container that applies a
//! clip, a transform, an effect, or a link to the subtree beneath it, and is
//! what an [`EffectLayer`] holds. The per-variant types live in the sibling modules
//! and are re-exported from the crate root.
//!
//! An external texture (`DrawOp::Texture`, ADR-0233) and a view of the system
//! (`DrawOp::NativeView`, ADR-0577) are draws in a picture, not layers.

mod annotated_region;
mod backdrop_filter;
mod clip_path;
mod clip_rect;
mod clip_rrect;
mod clip_shape;
mod clip_superellipse;
mod color_filter;
mod crossing;
mod effect;
mod filter;
mod follower;
mod image_filter;
mod leader;
mod mesh_motion;
mod mesh_surface;
mod offset;
mod opacity;
mod over_popups;
mod picture;
mod picture_motion;
mod popup;
mod shader_mask;
mod transform;

use std::sync::Arc;

pub use annotated_region::{AnnotatedRegionLayer, AnnotationValue, SemanticLabel};
pub use backdrop_filter::{BackdropFilterLayer, BackdropGroupKey};
pub use clip_path::ClipPathLayer;
pub use clip_rect::ClipRectLayer;
pub use clip_rrect::ClipRRectLayer;
pub use clip_shape::{LayerClip, RoundedShape};
pub use clip_superellipse::ClipSuperellipseLayer;
pub use color_filter::ColorFilterLayer;
pub use crossing::{CrossingLayer, PlanePart};
pub use effect::{EffectLayer, EffectReach};
pub use filter::LayerFilter;
use flui_foundation::geometry::{Offset, Point, Rect};
use flui_painting::paint::Clip;
pub use follower::{FollowerLayer, LeaderClip};
pub use image_filter::ImageFilterLayer;
pub use leader::{LeaderLayer, LeaderPart, LeaderParts};
pub use mesh_motion::MeshMotionLayer;
pub use mesh_surface::MeshSurfaceLayer;
pub use offset::OffsetLayer;
pub use opacity::{GroupComposite, OpacityLayer};
pub use over_popups::OverPopupsLayer;
pub use picture::PictureLayer;
pub use picture_motion::{MovingDecoration, MovingPicture, PictureMotionLayer};
pub use popup::PopupLayer;
pub use shader_mask::ShaderMaskLayer;
pub use transform::{TransformLayer, TransformMotion};

use crate::track::{BlurTrack, ClipTrack, ColorTrack, MotionTrack, TrackTime, TransformTrack};

/// One compositor primitive.
///
/// The enum is deliberately **not** `#[non_exhaustive]`: compile-time
/// exhaustiveness is the contract of this closed set. `flui-engine`'s wgpu
/// backend matches every variant, so a new primitive must break that match
/// and land its GPU lowering in the same change (this crate's
/// `ARCHITECTURE.md`, mapping decision 1).
///
/// Hot-path payloads (`Picture`, `ClipRect`, `Offset`, `Transform`, `Opacity`,
/// `Leader`) sit inline with `TransformLayer`'s 2D affine fast-path, and so do
/// `ColorFilter` and `ImageFilter`, which share their filter with whoever
/// states it, and the rounded clips, whose corners share one radius or sit behind `Arc`
/// ([`LayerClip`]), so steady animation ticks and `SceneWriter::with_effects`
/// updates allocate nothing; the seven larger path clip, mask, backdrop, follower,
/// annotation, surface and popup payloads sit behind `Arc` so a [`Layer`] and an
/// [`EffectLayer`] fit in one 64-byte cache line and clone without heap allocation.
///
/// ```rust
/// use flui_layer::{ClipRectLayer, Layer, OpacityLayer};
/// use flui_foundation::geometry::Rect;
/// use flui_painting::paint::Clip;
///
/// let clip = Layer::from(ClipRectLayer::new(
///     Rect::from_xywh(0.0, 0.0, 100.0, 100.0),
///     Clip::HardEdge,
/// ));
/// let opacity = Layer::from(OpacityLayer::new(0.5));
/// assert_eq!(clip.kind_name(), "ClipRect");
/// assert!(opacity.bounds().is_none());
/// ```
#[derive(Debug, Clone)]
#[expect(
    clippy::exhaustive_enums,
    reason = "every backend draws every layer kind: a `_` arm would draw nothing for a new one"
)]
pub enum Layer {
    /// Sealed drawing commands (the leaf the paint walk emits).
    Picture(PictureLayer),
    /// Clips the subtree to a rectangle.
    ClipRect(ClipRectLayer),
    /// Clips the subtree to a rounded rectangle.
    ClipRRect(ClipRRectLayer),
    /// Clips the subtree to a path.
    ClipPath(Arc<ClipPathLayer>),
    /// Clips the subtree to a superellipse (iOS-style squircle).
    ClipSuperellipse(ClipSuperellipseLayer),
    /// Translates the subtree.
    Offset(OffsetLayer),
    /// Transforms the subtree by a matrix.
    Transform(TransformLayer),
    /// Blends the subtree at an alpha.
    Opacity(OpacityLayer),
    /// Recolours the subtree.
    ColorFilter(ColorFilterLayer),
    /// Draws planes that go through each other in parts (ADR-0591).
    Crossing(CrossingLayer),
    /// Moves the points and colours of the subtree's mesh gradients.
    MeshMotion(MeshMotionLayer),
    /// Draws a picture that moves in place of its subtree (ADR-0606).
    PictureMotion(PictureMotionLayer),
    /// Filters the subtree's pixels (blur, dilate, erode).
    ImageFilter(ImageFilterLayer),
    /// Masks the subtree with a shader.
    ShaderMask(Arc<ShaderMaskLayer>),
    /// Filters what is already behind the subtree.
    BackdropFilter(Arc<BackdropFilterLayer>),
    /// Publishes an anchor followers position against.
    Leader(LeaderLayer),
    /// Positions its subtree relative to a leader.
    Follower(Arc<FollowerLayer>),
    /// Attaches a value to a region for a reader above the tree.
    AnnotatedRegion(Arc<AnnotatedRegionLayer>),
    /// Diverts the subtree into a mesh material's surface (ADR-0438).
    MeshSurface(Arc<MeshSurfaceLayer>),
    /// Diverts the subtree onto a popup's own surface (ADR-0536).
    Popup(Arc<PopupLayer>),
    /// Draws the subtree in the window and over the popups it crosses (ADR-0536).
    OverPopups(OverPopupsLayer),
}

const _: () = assert!(std::mem::size_of::<Layer>() <= 64);

impl Layer {
    /// The rectangle this layer defines, for the variants that define one.
    ///
    /// Transform-like and effect-only containers (`Offset`, `Transform`,
    /// `Opacity`, `ColorFilter`, `Crossing`, `MeshMotion`, `PictureMotion`, `ImageFilter`) have no bounds of their own,
    /// and a `Follower`'s depend on composite-time resolution.
    #[must_use]
    pub fn bounds(&self) -> Option<Rect<f64>> {
        match self {
            Layer::Picture(layer) => layer.bounds(),
            Layer::ClipRect(layer) => Some(layer.bounds()),
            Layer::ClipRRect(layer) => Some(layer.bounds()),
            Layer::ClipPath(layer) => Some(layer.bounds()),
            Layer::ClipSuperellipse(layer) => Some(layer.bounds()),
            Layer::ShaderMask(layer) => Some(layer.bounds()),
            Layer::BackdropFilter(layer) => Some(layer.bounds()),
            Layer::Leader(layer) => Some(layer.bounds()),
            Layer::AnnotatedRegion(layer) => Some(layer.bounds()),
            Layer::MeshSurface(layer) => Some(layer.viewport()),
            Layer::Popup(layer) => Some(layer.page()),
            Layer::Offset(_)
            | Layer::Transform(_)
            | Layer::Opacity(_)
            | Layer::ColorFilter(_)
            | Layer::Crossing(_)
            | Layer::MeshMotion(_)
            | Layer::PictureMotion(_)
            | Layer::ImageFilter(_)
            | Layer::Follower(_)
            | Layer::OverPopups(_) => None,
        }
    }

    /// The first time from which the track this layer states rests, or `None` for a layer that
    /// states none and for a clip that does not cut. The one list of the layers that move on a
    /// track: what asks when a scene rests and what tells a render object that its motion did both
    /// read it.
    #[must_use]
    pub fn track_settles_at(&self) -> Option<TrackTime> {
        match self {
            Layer::Transform(layer) => layer.track().map(TransformTrack::settles_at),
            Layer::Opacity(layer) => layer.track().map(MotionTrack::settles_at),
            Layer::ColorFilter(layer) => layer.track().map(ColorTrack::settles_at),
            Layer::MeshMotion(layer) => Some(layer.track().settles_at()),
            Layer::PictureMotion(layer) => Some(layer.settles_at()),
            Layer::ImageFilter(layer) => layer.track().map(BlurTrack::settles_at),
            Layer::BackdropFilter(layer) => layer.settles_at(),
            Layer::ClipRRect(layer) if layer.is_clipping() => {
                layer.track().map(ClipTrack::settles_at)
            }
            Layer::ClipSuperellipse(layer) if layer.is_clipping() => {
                layer.track().map(ClipTrack::settles_at)
            }
            Layer::ClipRRect(_)
            | Layer::ClipSuperellipse(_)
            | Layer::Crossing(_)
            | Layer::Picture(_)
            | Layer::Offset(_)
            | Layer::ClipRect(_)
            | Layer::ClipPath(_)
            | Layer::ShaderMask(_)
            | Layer::Leader(_)
            | Layer::Follower(_)
            | Layer::AnnotatedRegion(_)
            | Layer::MeshSurface(_)
            | Layer::Popup(_)
            | Layer::OverPopups(_) => None,
        }
    }

    /// Whether dropping this layer may run caller-provided `Drop` code.
    pub(crate) fn holds_callers_value(&self) -> bool {
        match self {
            Layer::AnnotatedRegion(_) | Layer::Picture(_) => true,
            Layer::Offset(_)
            | Layer::Transform(_)
            | Layer::Opacity(_)
            | Layer::ClipRect(_)
            | Layer::ClipRRect(_)
            | Layer::ClipPath(_)
            | Layer::ClipSuperellipse(_)
            | Layer::ColorFilter(_)
            | Layer::Crossing(_)
            | Layer::MeshMotion(_)
            | Layer::PictureMotion(_)
            | Layer::ImageFilter(_)
            | Layer::ShaderMask(_)
            | Layer::BackdropFilter(_)
            | Layer::Leader(_)
            | Layer::Follower(_)
            | Layer::MeshSurface(_)
            | Layer::Popup(_)
            | Layer::OverPopups(_) => false,
        }
    }

    /// The translation this layer applies to its children's coordinate
    /// system.
    ///
    /// This is the one place the set of translating variants is written down:
    /// each variant that carries an offset answers here, and both consumers —
    /// the GPU walk's pushes and the follower resolver's chains — read the
    /// same answer. A `Transform` answers its translation component only, so
    /// every consumer that places a subtree matches `Transform` first and
    /// applies the whole matrix; a `Follower` answers zero because its
    /// transform is resolved against its leader rather than stored on the
    /// layer.
    #[must_use]
    pub fn local_translation(&self) -> Offset<f64> {
        match self {
            Layer::Offset(layer) => layer.offset(),
            Layer::Transform(layer) => {
                let (dx, dy, _dz) = layer.transform().translation_component();
                Offset::new(dx, dy)
            }
            Layer::Opacity(layer) => layer.offset(),
            Layer::ImageFilter(layer) => layer.offset(),
            Layer::Leader(layer) => layer.offset(),
            Layer::Picture(_)
            | Layer::ClipRect(_)
            | Layer::ClipRRect(_)
            | Layer::ClipPath(_)
            | Layer::ClipSuperellipse(_)
            | Layer::ColorFilter(_)
            | Layer::Crossing(_)
            | Layer::MeshMotion(_)
            | Layer::PictureMotion(_)
            | Layer::ShaderMask(_)
            | Layer::BackdropFilter(_)
            | Layer::Follower(_)
            | Layer::AnnotatedRegion(_)
            | Layer::MeshSurface(_)
            | Layer::Popup(_)
            | Layer::OverPopups(_) => Offset::ZERO,
        }
    }

    /// Whether `point`, in this layer's own space, survives the layer's clip:
    /// a clip layer with `Clip::None` and every layer that does not clip keep
    /// it. Hit-style reads (annotations, a follower's `LeaderClip::Hide`)
    /// share this one answer.
    pub(crate) fn clip_admits(&self, point: Point<f64>) -> bool {
        if !(point.x.is_finite() && point.y.is_finite()) {
            return false;
        }
        let clips = |behavior: Clip| behavior != Clip::None;
        match self {
            Layer::ClipRect(clip) => {
                !clips(clip.clip_behavior()) || clip.clip_rect().contains(point)
            }
            Layer::ClipRRect(clip) => {
                !clips(clip.clip_behavior()) || clip.clip_rrect().contains(point)
            }
            Layer::ClipSuperellipse(clip) => {
                !clips(clip.clip_behavior()) || clip.clip_superellipse().contains(point)
            }
            Layer::ClipPath(clip) => {
                !clips(clip.clip_behavior()) || clip.clip_path().contains(point)
            }
            // The subtree is drawn on a mesh, not at its place in this space: no point of the
            // space lands in it (ADR-0438).
            // A popup's subtree is on a surface of its own (ADR-0536 §5).
            Layer::MeshSurface(_) | Layer::Popup(_) => false,
            _ => true,
        }
    }

    /// The variant's name (`"Picture"`, `"ClipRect"`, …) for diagnostics and
    /// structural snapshots.
    #[must_use]
    pub const fn kind_name(&self) -> &'static str {
        match self {
            Layer::Picture(_) => "Picture",
            Layer::ClipRect(_) => "ClipRect",
            Layer::ClipRRect(_) => "ClipRRect",
            Layer::ClipPath(_) => "ClipPath",
            Layer::ClipSuperellipse(_) => "ClipSuperellipse",
            Layer::Offset(_) => "Offset",
            Layer::Transform(_) => "Transform",
            Layer::Opacity(_) => "Opacity",
            Layer::ColorFilter(_) => "ColorFilter",
            Layer::Crossing(_) => "Crossing",
            Layer::MeshMotion(_) => "MeshMotion",
            Layer::PictureMotion(_) => "PictureMotion",
            Layer::ImageFilter(_) => "ImageFilter",
            Layer::ShaderMask(_) => "ShaderMask",
            Layer::BackdropFilter(_) => "BackdropFilter",
            Layer::Leader(_) => "Leader",
            Layer::Follower(_) => "Follower",
            Layer::AnnotatedRegion(_) => "AnnotatedRegion",
            Layer::MeshSurface(_) => "MeshSurface",
            Layer::Popup(_) => "Popup",
            Layer::OverPopups(_) => "OverPopups",
        }
    }

    /// Whether `self` and `other` apply the same effect to the subtree under
    /// them: the same variant with equal parameters.
    ///
    /// The question a damage differ asks of the layers above a repaint
    /// boundary: if an ancestor's opacity, clip or filter changed, the pixels
    /// the boundary's content lands on changed even though the content did
    /// not. A `Picture` applies no effect to a
    /// subtree and answer `false`;
    /// an `AnnotatedRegion` changes no pixel, an `OverPopups` none of the window, and each answers `true` for any two.
    #[must_use]
    pub(crate) fn same_effect(&self, other: &Layer) -> bool {
        match (self, other) {
            (Layer::ClipRect(a), Layer::ClipRect(b)) => a == b,
            (Layer::ClipRRect(a), Layer::ClipRRect(b)) => a == b,
            (Layer::ClipPath(a), Layer::ClipPath(b)) => a == b,
            (Layer::ClipSuperellipse(a), Layer::ClipSuperellipse(b)) => a == b,
            (Layer::Offset(a), Layer::Offset(b)) => a == b,
            (Layer::Transform(a), Layer::Transform(b)) => a == b,
            (Layer::Opacity(a), Layer::Opacity(b)) => a == b,
            (Layer::ColorFilter(a), Layer::ColorFilter(b)) => a == b,
            (Layer::Crossing(a), Layer::Crossing(b)) => a == b,
            (Layer::MeshMotion(a), Layer::MeshMotion(b)) => a == b,
            (Layer::PictureMotion(a), Layer::PictureMotion(b)) => a == b,
            (Layer::ImageFilter(a), Layer::ImageFilter(b)) => a == b,
            (Layer::ShaderMask(a), Layer::ShaderMask(b)) => a == b,
            (Layer::BackdropFilter(a), Layer::BackdropFilter(b)) => a == b,
            (Layer::Leader(a), Layer::Leader(b)) => a == b,
            (Layer::Follower(a), Layer::Follower(b)) => a == b,
            (Layer::AnnotatedRegion(_), Layer::AnnotatedRegion(_))
            | (Layer::OverPopups(_), Layer::OverPopups(_)) => true,
            (Layer::MeshSurface(a), Layer::MeshSurface(b)) => a == b,
            (Layer::Popup(a), Layer::Popup(b)) => a == b,
            _ => false,
        }
    }

    /// The leader payload, if this is a `Leader`.
    #[inline]
    #[must_use]
    pub fn as_leader(&self) -> Option<&LeaderLayer> {
        match self {
            Layer::Leader(layer) => Some(layer),
            _ => None,
        }
    }

    /// The follower payload, if this is a `Follower`.
    #[inline]
    #[must_use]
    pub fn as_follower(&self) -> Option<&FollowerLayer> {
        match self {
            Layer::Follower(layer) => Some(layer),
            _ => None,
        }
    }
}

macro_rules! layer_from_impls {
    (
        inline { $( $inline_variant:ident => $inline_ty:ty; )* }
        shared { $( $shared_variant:ident => $shared_ty:ty; )* }
    ) => {
        $(
            impl From<$inline_ty> for Layer {
                fn from(layer: $inline_ty) -> Self {
                    Layer::$inline_variant(layer)
                }
            }
        )*
        $(
            impl From<$shared_ty> for Layer {
                fn from(layer: $shared_ty) -> Self {
                    Layer::$shared_variant(Arc::new(layer))
                }
            }
        )*
    };
}

layer_from_impls! {
    inline {
        Picture => PictureLayer;
        ClipRect => ClipRectLayer;
        ClipRRect => ClipRRectLayer;
        ClipSuperellipse => ClipSuperellipseLayer;
        Offset => OffsetLayer;
        Transform => TransformLayer;
        Opacity => OpacityLayer;
        ColorFilter => ColorFilterLayer;
        Crossing => CrossingLayer;
        MeshMotion => MeshMotionLayer;
        PictureMotion => PictureMotionLayer;
        ImageFilter => ImageFilterLayer;
        Leader => LeaderLayer;
        OverPopups => OverPopupsLayer;
    }
    shared {
        ClipPath => ClipPathLayer;
        ShaderMask => ShaderMaskLayer;
        BackdropFilter => BackdropFilterLayer;
        Follower => FollowerLayer;
        AnnotatedRegion => AnnotatedRegionLayer;
        MeshSurface => MeshSurfaceLayer;
        Popup => PopupLayer;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_effect_compares_variant_and_parameters() {
        let half = Layer::from(OpacityLayer::new(0.5));
        assert!(half.same_effect(&Layer::from(OpacityLayer::new(0.5))));
        assert!(!half.same_effect(&Layer::from(OpacityLayer::new(0.25))));
        assert!(!half.same_effect(&Layer::from(ColorFilterLayer::identity())));
        let clip = |w| {
            Layer::from(ClipRectLayer::new(
                Rect::from_xywh(0.0, 0.0, w, 10.0),
                flui_painting::paint::Clip::HardEdge,
            ))
        };
        assert!(clip(10.0).same_effect(&clip(10.0)));
        assert!(!clip(10.0).same_effect(&clip(20.0)));
        let backdrop = |sigma| {
            Layer::from(BackdropFilterLayer::new(
                flui_painting::paint::ImageFilter::blur(flui_painting::paint::FilterLength::new(
                    sigma,
                )),
                flui_painting::paint::BlendMode::SrcOver,
                Rect::from_xywh(0.0, 0.0, 10.0, 10.0),
            ))
        };
        assert!(backdrop(2.0).same_effect(&backdrop(2.0)));
        assert!(!backdrop(2.0).same_effect(&backdrop(3.0)));
        let picture = Layer::from(PictureLayer::default());
        assert!(
            !picture.same_effect(&picture.clone()),
            "a leaf is no effect"
        );
    }

    #[test]
    fn layer_fits_in_one_cache_line_without_allocating_for_2d_transforms() {
        assert!(
            std::mem::size_of::<Layer>() <= 64,
            "size_of::<Layer>() must fit in one 64-byte cache line, got {}",
            std::mem::size_of::<Layer>()
        );
        assert!(
            std::mem::size_of::<EffectLayer>() <= 64,
            "size_of::<EffectLayer>() must fit in one 64-byte cache line, got {}",
            std::mem::size_of::<EffectLayer>()
        );
        assert!(
            std::mem::size_of::<TransformLayer>() <= 64,
            "size_of::<TransformLayer>() must be <= 64 bytes, got {}",
            std::mem::size_of::<TransformLayer>()
        );
        assert!(
            std::mem::size_of::<OpacityLayer>() <= 40,
            "size_of::<OpacityLayer>() must be <= 40 bytes, got {}",
            std::mem::size_of::<OpacityLayer>()
        );
        for clip in [
            std::mem::size_of::<ClipRRectLayer>(),
            std::mem::size_of::<ClipSuperellipseLayer>(),
        ] {
            assert!(
                clip <= 56,
                "a rounded clip layer must be <= 56 bytes, got {clip}"
            );
        }
        // Exact round-trip for both 2D affine and full 3D perspective matrices.
        let affine = flui_foundation::geometry::Matrix4::translation(12.5, -7.25, 0.0)
            * flui_foundation::geometry::Matrix4::rotation_z(0.35);
        assert_eq!(TransformLayer::moving(affine).transform(), affine);
        let mut perspective = flui_foundation::geometry::Matrix4::IDENTITY;
        perspective.m[11] = -0.002;
        perspective.m[14] = 15.0;
        assert_eq!(
            TransformLayer::at_rest(perspective).transform(),
            perspective
        );
    }
}
