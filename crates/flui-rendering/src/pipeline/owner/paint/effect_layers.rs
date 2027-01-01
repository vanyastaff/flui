//! Mapping of recorded effect scopes and clips onto `flui-layer` layers, and the effect entries a
//! node pushed in a content.

use flui_foundation::geometry::{Matrix4, Offset, Point, Rect, Size};
use flui_layer::{
    AnnotatedRegionLayer, BackdropFilterLayer, ClipPathLayer, ClipRRectLayer, ClipRectLayer,
    ClipSuperellipseLayer, ColorFilterLayer, EffectLayer, EntryIndex, MeshMotionLayer,
    MeshSurfaceLayer, OpacityLayer, OverPopupsLayer, PopupLayer, ShaderMaskLayer, TransformLayer,
};
use smallvec::SmallVec;

use super::own_reach::OwnReach;
use crate::{
    context::FragmentScope,
    traits::{
        PaintClip, PaintEffects, PaintTransform, TransformMotion, filter_moved, resolve_path_clip,
    },
};

/// The effect entries one node pushed in a content, the origin it painted at and what the walk
/// read of its effects there, which no patch of them changes.
#[derive(Clone, Debug)]
pub(super) struct EffectSlots {
    pub(super) indices: SmallVec<[EntryIndex; OWN_EFFECTS]>,
    pub(super) origin: Offset,
    pub(super) reach: OwnReach,
}

/// The most effects a node states: an opacity, a clip, a filter and a transform.
pub(super) const OWN_EFFECTS: usize = 4;

/// Adds to `layers` the layers a node pushes for its OWN effects, in push order (outermost
/// first: opacity, clip, filter, transform), built from the single
/// [`PaintEffects`] value the paint walk reads off the node.
///
/// One value in, two callers, deliberately: the paint walk pushes these
/// while painting, and the composited-layer-update patch arm rebuilds them
/// without painting. Two copies of this construction would drift, and the
/// drift would be a wrong-looking layer on a frame no test paints.
///
/// `size` is that of the node, which a transform with a camera states as what it holds.
///
/// `origin` matters to the clip, an image filter's transform and the transform, not the opacity: a
/// clip shape, a filter's map and a transform matrix are reported in the node's LOCAL
/// coordinates while every run inside the layer space carries the
/// accumulated origin, so each is conjugated by it ([`clip_layer`] for the
/// clip, [`filter_moved`] for the filter, [`conjugate`] for the transform). The opacity layer is
/// origin-independent (always `Offset::ZERO`), which is why an alpha-only
/// update is correct no matter where the node sits.
pub(super) fn own_effect_layers(
    effects: PaintEffects,
    origin: Offset,
    size: Option<Size>,
    layers: &mut impl Extend<EffectLayer>,
) {
    if let Some(fade) = effects.fade {
        layers.extend(Some(EffectLayer::from(OpacityLayer::tracked(
            fade,
            Offset::ZERO,
        ))));
    } else if let Some(opacity) = effects.opacity {
        layers.extend(Some(EffectLayer::from(OpacityLayer::group(
            opacity.composite(),
            Offset::ZERO,
        ))));
    }
    if let Some(clip) = effects.clip {
        layers.extend(Some(clip_layer(clip, origin)));
    }
    if let Some(filter) = effects.filter {
        layers.extend(Some(filter.layer(origin)));
    }
    let held = size.map(|size| Rect::from_origin_size(Point::ZERO, size));
    if let Some(track) = effects.track {
        // The track is a motion of the node's own space, as the matrix is, so both are placed
        // at `origin` (ADR-0439 §2).
        let base = effects.transform.map_or(Matrix4::IDENTITY, |transform| {
            conjugate(*transform.matrix(), origin)
        });
        layers.extend(Some(EffectLayer::from(TransformLayer::tracked(
            base,
            track.placed_at(origin),
        ))));
    } else if let Some(transform) = effects.transform {
        // Same math and same reason as the per-child `PushTransform` fragment
        // op (RenderFlow and friends).
        layers.extend(Some(EffectLayer::from(transform_layer(
            transform, origin, held,
        ))));
    }
}

/// The layer of a node's `transform`, conjugated by its `origin` ([`conjugate`]), with the
/// motion the node stated (ADR-0425 §2) and `extent`, the box of what is drawn under it, in the
/// node's LOCAL coordinates too.
pub(super) fn transform_layer(
    transform: PaintTransform,
    origin: Offset,
    extent: Option<Rect>,
) -> TransformLayer {
    let matrix = conjugate(*transform.matrix(), origin);
    let layer = match transform.motion() {
        TransformMotion::AtRest => TransformLayer::at_rest(matrix),
        TransformMotion::Moving => TransformLayer::moving(matrix),
    };
    match extent {
        Some(extent) => layer.holding(extent.translate_offset(origin)),
        None => layer,
    }
}

/// Conjugates `matrix` so it pivots around this layer's local `origin`
/// rather than the layer tree's own (0, 0).
///
/// Both callers report a transform in LOCAL coordinates while every run
/// they bracket carries the accumulated `origin` baked into its canvas
/// transform: the per-node [`RenderObject::paint_effects`](crate::traits::RenderObject::paint_effects)
/// value's `transform` field (one transform for the whole node, applied
/// here) and the per-child [`FragmentOp::PushTransform`](crate::context::FragmentOp::PushTransform) op (`RenderFlow`
/// and any other Variable-arity node giving each child its own paint-time
/// transform). The result is `T(offset)·M·T(−offset)`.
pub(in crate::pipeline::owner) fn conjugate(
    matrix: flui_foundation::geometry::Matrix4,
    origin: Offset,
) -> flui_foundation::geometry::Matrix4 {
    if origin == Offset::ZERO {
        matrix
    } else {
        let (dx, dy) = (origin.dx, origin.dy);
        flui_foundation::geometry::Matrix4::translation(dx, dy, 0.0)
            * matrix
            * flui_foundation::geometry::Matrix4::translation(-dx, -dy, 0.0)
    }
}

/// Maps a recorded effect-layer scope onto its `flui-layer` layer.
///
/// Scope shapes/bounds are recorded in the node's LOCAL coordinates, while
/// the runs they bracket carry the accumulated `origin` baked into their
/// canvas transforms — so every variant is shifted by `origin` here
/// (a clip rect is `clipRect.shift(offset)`; a shader mask's rect and a
/// backdrop filter's bounds follow the same `offset & size` convention),
/// or a scope away from the
/// parent origin would apply at the layer's (0,0) instead of the node's
/// position.
///
/// Always a real layer today; lowering a clip that needs no layer back into
/// a canvas clip inside a picture is a composer-side optimization:
/// correctness is identical
/// either way, so the recording API does not expose the choice.
pub(super) fn scope_layer(scope: FragmentScope, origin: Offset) -> EffectLayer {
    match scope {
        FragmentScope::Opacity(opacity) => {
            EffectLayer::from(OpacityLayer::group(opacity.composite(), Offset::ZERO))
        }
        FragmentScope::Clip(clip) => clip_layer(clip, origin),
        FragmentScope::Tint(track) => EffectLayer::from(ColorFilterLayer::tint(track)),
        FragmentScope::Crossing(layer) => EffectLayer::from(layer.translated(origin)),
        FragmentScope::MoveMesh(track) => EffectLayer::from(MeshMotionLayer::new(track)),
        FragmentScope::MovePicture(layer) => EffectLayer::from(layer.translated(origin)),
        FragmentScope::Fade(track) => EffectLayer::from(OpacityLayer::tracked(track, Offset::ZERO)),
        FragmentScope::Move(track) => EffectLayer::from(TransformLayer::tracked(
            Matrix4::IDENTITY,
            track.placed_at(origin),
        )),
        FragmentScope::ShaderMask {
            shader,
            blend_mode,
            bounds,
        } => EffectLayer::from(ShaderMaskLayer::new(
            shader,
            blend_mode,
            bounds.translate_offset(origin),
        )),
        FragmentScope::BackdropFilter {
            filter,
            blend_mode,
            bounds,
            group,
            lens,
        } => EffectLayer::from(
            BackdropFilterLayer::new(
                filter_moved(filter, origin),
                blend_mode,
                bounds.translate_offset(origin),
            )
            .with_group(group)
            .with_lens(lens),
        ),
        FragmentScope::AnnotatedRegion { value, bounds } => EffectLayer::from(
            AnnotatedRegionLayer::from_value(bounds.translate_offset(origin), value),
        ),
        // A leader's size, ends and boxes are in its own space, so its offset alone moves.
        FragmentScope::Leader(leader) => EffectLayer::from(leader.translate_offset(origin)),
        // `Layer::Follower` carries no resolved transform at all — its
        // anchors and offsets are inputs to the composite-time
        // `SceneVersion::follower_transform`. `target_offset` is
        // recorded as-authored (not origin-shifted), like `size`; the
        // layer is told where its subtree is painted from.
        FragmentScope::Follower(follower) => EffectLayer::from(follower.with_origin(origin)),
        FragmentScope::MeshSurface {
            id,
            bounds,
            viewport,
            zoom,
        } => EffectLayer::from(
            MeshSurfaceLayer::new(
                id,
                bounds.translate_offset(origin),
                viewport.translate_offset(origin),
            )
            .with_zoom(zoom),
        ),
        FragmentScope::OverPopups => EffectLayer::from(OverPopupsLayer),
        FragmentScope::Popup { id, page } => {
            EffectLayer::from(PopupLayer::new(id, page.translate_offset(origin)))
        }
    }
}

/// Maps a recorded [`PaintClip`] onto its `flui-layer` clip layer.
///
/// Shifted by `origin` for the same reason every [`scope_layer`] variant
/// is (see its doc): each shape is translated into layer space. A `Path`
/// moves into the layer as it is at a zero origin; elsewhere
/// [`Path::translate`](flui_painting::paint::Path::translate) records the
/// move without building curves for a constructor's shape (a card's rounded
/// rectangle) and copies them only for a path that has them. `PathTarget`
/// resolves through [`resolve_path_clip`] first (never by the producer, and
/// inside the walk that calls this function), then takes the same route.
fn clip_layer(clip: PaintClip, origin: Offset) -> EffectLayer {
    let path_layer = |path: flui_painting::paint::Path, behavior| {
        let path = if origin == Offset::ZERO {
            path
        } else {
            path.translate(origin)
        };
        EffectLayer::from(ClipPathLayer::new(path, behavior))
    };
    match clip {
        PaintClip::Rect { rect, behavior } => {
            EffectLayer::from(ClipRectLayer::new(rect.translate_offset(origin), behavior))
        }
        PaintClip::RRect { rrect, behavior } => EffectLayer::from(ClipRRectLayer::new(
            rrect.translate_offset(origin),
            behavior,
        )),
        PaintClip::RSuperellipse {
            rsuperellipse,
            behavior,
        } => EffectLayer::from(ClipSuperellipseLayer::new(
            rsuperellipse.translate_offset(origin),
            behavior,
        )),
        PaintClip::Path { path, behavior } => path_layer(path, behavior),
        PaintClip::PathTarget {
            target,
            size,
            behavior,
        } => path_layer(resolve_path_clip(target, size), behavior),
    }
}
