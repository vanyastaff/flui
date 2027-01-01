//! Structural and diagnostic inspection of a [`LayerTree`] for tests.
//!
//! The tree describes itself as an `InspectTree`, which a typed snapshot
//! reads; these free functions are its shortcuts for tests, named by layer
//! kind as the tree names it. `flui-rendering`'s render harness re-exports
//! them rather than reimplementing the walk. Every walk is `LayerTree::descendants`
//! (pre-order, siblings in paint order, explicit stack), so a deep chain
//! costs no Rust stack.

use flui_foundation::geometry::{Matrix4, Offset, RRect, RSuperellipse, Rect};
use flui_foundation::inspect::Inspect;
use flui_painting::paint::{Clip, ImageFilter, Path};
use flui_painting::styling::Color;

use crate::{Layer, LayerTree, TrackTime};

/// The variant name of `layer`, its [`Inspect`] kind.
#[must_use]
pub fn layer_kind(layer: &Layer) -> &'static str {
    layer.kind()
}

/// Every layer in pre-order with its depth.
fn walk(tree: &LayerTree) -> impl Iterator<Item = (usize, &Layer)> + '_ {
    tree.descendants(tree.root())
        .filter_map(move |(id, depth)| tree.layer(id).map(|layer| (depth, layer)))
}

/// Every value `pick` returns, in pre-order.
fn collect<'a, T>(tree: &'a LayerTree, mut pick: impl FnMut(&'a Layer) -> Option<T>) -> Vec<T> {
    walk(tree).filter_map(|(_, layer)| pick(layer)).collect()
}

/// Every value `pick` returns, in pre-order, given how far the `Transform` layers above that only
/// move what is under them move it together, as the one a scrolled viewport holds its scroll in.
/// The place of a boundary (an `Offset` layer) is not counted, and neither is a map that turns or
/// scales.
fn collect_moved<T>(tree: &LayerTree, pick: impl Fn(&Layer, Offset) -> Option<T>) -> Vec<T> {
    let mut moves: Vec<(usize, Offset)> = Vec::new();
    let mut picked = Vec::new();
    for (depth, layer) in walk(tree) {
        while moves.last().is_some_and(|&(above, _)| above >= depth) {
            moves.pop();
        }
        let by = moves.last().map_or(Offset::ZERO, |&(_, by)| by);
        picked.extend(pick(layer, by));
        if let Layer::Transform(transform) = layer
            && let Some((dx, dy)) = transform.transform().as_translation()
        {
            moves.push((depth, by + Offset::new(dx, dy)));
        }
    }
    picked
}

/// The first value `pick` returns, in pre-order.
fn find_first<T>(tree: &LayerTree, mut pick: impl FnMut(&Layer) -> Option<T>) -> Option<T> {
    walk(tree).find_map(|(_, layer)| pick(layer))
}

/// Variant names in pre-order: `["Offset", "ClipRect", "Picture", …]`.
#[must_use]
pub fn structure(tree: &LayerTree) -> Vec<&'static str> {
    walk(tree).map(|(_, layer)| layer.kind()).collect()
}

/// Variant names with their depth, in pre-order.
#[must_use]
pub fn structure_with_depth(tree: &LayerTree) -> Vec<(usize, &'static str)> {
    walk(tree)
        .map(|(depth, layer)| (depth, layer.kind()))
        .collect()
}

/// The bounds of the first `Picture` layer.
#[must_use]
pub fn first_picture_bounds(tree: &LayerTree) -> Option<Rect> {
    find_first(tree, |layer| match layer {
        Layer::Picture(picture) => picture.bounds(),
        _ => None,
    })
}

/// Every `Opacity` layer's alpha, in pre-order.
#[must_use]
pub fn opacity_alphas(tree: &LayerTree) -> Vec<f64> {
    collect(tree, |layer| match layer {
        Layer::Opacity(opacity) => Some(opacity.alpha()),
        _ => None,
    })
}

/// Every `Opacity` layer's alpha as the raster side draws it at `at`, in pre-order (ADR-0439 §2).
/// [`TrackTime::REST`] reads every track at rest.
#[must_use]
pub fn opacity_alphas_at(tree: &LayerTree, at: TrackTime) -> Vec<f64> {
    collect(tree, |layer| match layer {
        Layer::Opacity(opacity) => Some(opacity.composite_at(at).alpha()),
        _ => None,
    })
}

/// Every `ImageFilter` layer's filter as the raster side draws it at `at`, in pre-order
/// (ADR-0439 §2). [`TrackTime::REST`] reads every track at rest.
#[must_use]
pub fn image_filters_at(tree: &LayerTree, at: TrackTime) -> Vec<ImageFilter> {
    collect(tree, |layer| match layer {
        Layer::ImageFilter(filter) => Some(filter.filter_at(at).into_owned()),
        _ => None,
    })
}

/// Every `BackdropFilter` layer's filter as the raster side draws it at `at`, in pre-order
/// (ADR-0439 §2). [`TrackTime::REST`] reads every track at rest.
#[must_use]
pub fn backdrop_filters_at(tree: &LayerTree, at: TrackTime) -> Vec<ImageFilter> {
    collect(tree, |layer| match layer {
        Layer::BackdropFilter(filter) => Some(filter.filter_at(at).into_owned()),
        _ => None,
    })
}

/// The colour of every tint by a track, a [`ColorFilterLayer::tint`](crate::ColorFilterLayer::tint),
/// as the raster side draws it at `at`, in pre-order (ADR-0439 §2). [`TrackTime::REST`] reads
/// every track at rest.
#[must_use]
pub fn tints_at(tree: &LayerTree, at: TrackTime) -> Vec<Color> {
    collect(tree, |layer| match layer {
        Layer::ColorFilter(filter) => filter.track().map(|track| track.color_at(at)),
        _ => None,
    })
}

/// Every `Transform` layer's matrix, in pre-order.
#[must_use]
pub fn transform_matrices(tree: &LayerTree) -> Vec<Matrix4> {
    collect(tree, |layer| match layer {
        Layer::Transform(transform) => Some(transform.transform()),
        _ => None,
    })
}

/// Every `Transform` layer's matrix as the raster side draws it at `at`, in pre-order: a
/// tracked layer's matrix under the one its track has at `at` (ADR-0439 §2). [`TrackTime::REST`] reads every track at rest.
#[must_use]
pub fn transform_matrices_at(tree: &LayerTree, at: TrackTime) -> Vec<Matrix4> {
    collect(tree, |layer| match layer {
        Layer::Transform(transform) => Some(transform.sample(at).0),
        _ => None,
    })
}

/// The matrix of the first `Transform` layer.
#[must_use]
pub fn first_transform_matrix(tree: &LayerTree) -> Option<Matrix4> {
    find_first(tree, |layer| match layer {
        Layer::Transform(transform) => Some(transform.transform()),
        _ => None,
    })
}

/// Every `ClipRect` layer's rectangle, in pre-order, moved by the translations above it.
#[must_use]
pub fn clip_rects(tree: &LayerTree) -> Vec<Rect> {
    collect_moved(tree, |layer, by| match layer {
        Layer::ClipRect(clip) => Some(clip.clip_rect().translate_offset(by)),
        _ => None,
    })
}

/// Every `ClipRect` layer that clips, in pre-order: how it clips and its rectangle, moved by the
/// translations above it. A layer under `Clip::None` is left out, since it lets everything through.
#[must_use]
pub fn clipping_rects(tree: &LayerTree) -> Vec<(Clip, Rect)> {
    collect_moved(tree, |layer, by| match layer {
        Layer::ClipRect(clip) if clip.clip_behavior() != Clip::None => {
            Some((clip.clip_behavior(), clip.clip_rect().translate_offset(by)))
        }
        _ => None,
    })
}

/// Every `ClipRRect` layer's rounded rectangle, in pre-order, moved by the translations above it.
#[must_use]
pub fn clip_rrects(tree: &LayerTree) -> Vec<RRect> {
    collect_moved(tree, |layer, by| match layer {
        Layer::ClipRRect(clip) => Some(clip.clip_rrect().translate_offset(by)),
        _ => None,
    })
}

/// Every `ClipRRect` layer's rounded rectangle as the raster side draws it at `at`, in pre-order
/// (ADR-0439 §2). [`TrackTime::REST`] reads every track at rest.
/// It is moved by the translations above it.
#[must_use]
pub fn clip_rrects_at(tree: &LayerTree, at: TrackTime) -> Vec<RRect> {
    collect_moved(tree, |layer, by| match layer {
        Layer::ClipRRect(clip) => Some(clip.clip_rrect_at(at).translate_offset(by)),
        _ => None,
    })
}

/// Every `ClipSuperellipse` layer's shape as the raster side draws it at `at`, in pre-order
/// (ADR-0439 §2). [`TrackTime::REST`] reads every track at rest.
/// It is moved by the translations above it.
#[must_use]
pub fn clip_superellipses_at(tree: &LayerTree, at: TrackTime) -> Vec<RSuperellipse> {
    collect_moved(tree, |layer, by| match layer {
        Layer::ClipSuperellipse(clip) => Some(clip.clip_superellipse_at(at).translate_offset(by)),
        _ => None,
    })
}

/// Every `ClipPath` layer's path, in pre-order.
///
/// Borrows the recorded paths; assert on containment, since `Path` has no `PartialEq`.
#[must_use]
pub fn clip_paths(tree: &LayerTree) -> Vec<&Path> {
    collect(tree, |layer| match layer {
        Layer::ClipPath(clip) => Some(clip.clip_path()),
        _ => None,
    })
}

/// How many `Picture` layers the tree holds.
#[must_use]
pub fn picture_count(tree: &LayerTree) -> usize {
    walk(tree)
        .filter(|(_, layer)| matches!(layer, Layer::Picture(_)))
        .count()
}
