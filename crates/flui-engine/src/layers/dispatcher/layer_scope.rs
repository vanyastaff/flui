//! What each layer kind records when the walk enters it and undoes when the
//! walk leaves it. [`LayerDispatcher::enter_layer`] and
//! [`LayerDispatcher::exit_layer`] are one exhaustive match each over
//! [`Layer`], side by side, so a new variant is a compile error at both and
//! the condition that guards a push is read beside the one that guards its
//! pop.

use flui_layer::{ImageFilterLayer, Layer, OffsetLayer, OpacityLayer};

use super::LayerDispatcher;
use crate::record::filter_chain::DrawnKernels;

impl LayerDispatcher<'_> {
    /// Record what `layer` opens before its children: the clip, transform or
    /// effect its subtree is drawn under.
    pub(crate) fn enter_layer(&mut self, layer: &Layer) {
        match layer {
            Layer::ClipRect(layer) => {
                if layer.is_clipping() {
                    let rect = layer.clip_rect();
                    self.push_clip_rect(&rect, layer.clip_behavior());
                }
            }
            Layer::ClipRRect(layer) => {
                if layer.is_clipping() {
                    self.push_clip_rrect(layer.clip_rrect(), layer.clip_behavior());
                }
            }
            Layer::ClipPath(layer) => {
                if layer.is_clipping() {
                    self.push_clip_path(layer.clip_path(), layer.clip_behavior());
                }
            }
            Layer::ClipSuperellipse(layer) => {
                // The superellipse clips by its own operation: its draws are
                // cut by the curve itself, where a path of it is a mask.
                if layer.is_clipping() {
                    self.push_clip_rsuperellipse(layer.clip_superellipse(), layer.clip_behavior());
                }
            }
            Layer::Offset(layer) => self.enter_offset(layer),
            Layer::Transform(layer) => {
                if !layer.is_identity() {
                    self.push_transform(layer);
                }
            }
            Layer::Opacity(layer) => {
                // The layer's offset applies to its children whatever the
                // alpha, and alpha 0 is a real opacity group, not a skip: the
                // walk still descends, so the children composite at zero
                // alpha. That keeps the pushed translation equal to
                // `Layer::local_translation`, which the follower resolver sums.
                if layer.has_offset() {
                    self.push_offset(layer.offset());
                }
                // The alpha at this frame's tick: a tracked layer's sample, any
                // other layer's own (ADR-0439 §2). Enter and exit of one frame
                // read the same tick.
                let alpha = layer.alpha_at(self.track_time());
                if !opacity_is_identity(alpha, layer) {
                    self.push_opacity_blend(alpha as f32, layer.blend());
                }
            }
            Layer::ColorFilter(layer) => {
                if !layer.color_filter().is_identity() {
                    // `color_filter()` returns `ColorFilter` by value (Copy).
                    let filter = layer.color_filter();
                    self.push_color_filter(&filter);
                }
            }
            Layer::Leader(layer) => {
                if !layer.offset().is_zero() {
                    self.push_offset(layer.offset());
                }
            }
            // Nothing to open here. An annotation is metadata only, and
            // `walk::record_scene` records the others itself: a picture's
            // list inside a scope of its own (ADR-0463 §1), a follower's
            // resolved transform, an image filter's group
            // ([`Self::enter_image_filter`]), a backdrop filter's ordered
            // operation, a shader mask's group and terminal draw, and a mesh
            // surface's diverted subtree.
            Layer::Picture(_)
            | Layer::AnnotatedRegion(_)
            | Layer::Follower(_)
            | Layer::ImageFilter(_)
            | Layer::BackdropFilter(_)
            | Layer::ShaderMask(_)
            | Layer::MeshSurface(_) => {}
        }
    }

    /// Record what an image filter's `layer` opens before its children, its
    /// offset and the group its filter is drawn from, no group for a filter
    /// that changes nothing; [`Self::exit_layer`] undoes both. Answers how the
    /// filter's kernels are drawn, `None` for a filter with no group or one
    /// refused.
    pub(crate) fn enter_image_filter(&mut self, layer: &ImageFilterLayer) -> Option<DrawnKernels> {
        if layer.has_offset() {
            self.push_offset(layer.offset());
        }
        if layer.filter().is_identity() {
            return None;
        }
        self.push_image_filter(layer.filter())
    }

    /// Undo what [`Self::enter_layer`] opened for `layer`, after its children:
    /// each pop is guarded by the condition that guarded its push, in reverse
    /// order.
    pub(crate) fn exit_layer(&mut self, layer: &Layer) {
        match layer {
            Layer::ClipRect(layer) => {
                if layer.is_clipping() {
                    self.pop_clip();
                }
            }
            Layer::ClipRRect(layer) => {
                if layer.is_clipping() {
                    self.pop_clip();
                }
            }
            Layer::ClipPath(layer) => {
                if layer.is_clipping() {
                    self.pop_clip();
                }
            }
            Layer::ClipSuperellipse(layer) => {
                if layer.is_clipping() {
                    self.pop_clip();
                }
            }
            Layer::Offset(layer) => self.exit_offset(layer),
            Layer::Transform(layer) => {
                if !layer.is_identity() {
                    self.pop_transform();
                }
            }
            Layer::Opacity(layer) => {
                let alpha = layer.alpha_at(self.track_time());
                if !opacity_is_identity(alpha, layer) {
                    self.pop_opacity();
                }
                if layer.has_offset() {
                    self.pop_transform();
                }
            }
            Layer::ColorFilter(layer) => {
                if !layer.color_filter().is_identity() {
                    self.pop_color_filter();
                }
            }
            Layer::ImageFilter(layer) => {
                if !layer.filter().is_identity() {
                    self.pop_image_filter();
                }
                if layer.has_offset() {
                    self.pop_transform();
                }
            }
            Layer::Leader(layer) => {
                if !layer.offset().is_zero() {
                    self.pop_transform();
                }
            }
            // Nothing to close here: a picture's scope closed with its list,
            // an annotation opens nothing, and `walk::record_scene` closes
            // the others itself.
            Layer::Picture(_)
            | Layer::AnnotatedRegion(_)
            | Layer::Follower(_)
            | Layer::BackdropFilter(_)
            | Layer::ShaderMask(_)
            | Layer::MeshSurface(_) => {}
        }
    }

    /// Push an offset layer's translation, if it has one. The walk places a
    /// scene node's content through an `OffsetLayer` of its own, so this is
    /// called for `Layer::Offset` and for that placement alike.
    pub(crate) fn enter_offset(&mut self, layer: &OffsetLayer) {
        if !layer.is_zero() {
            self.push_offset(layer.offset());
        }
    }

    /// Pop what [`Self::enter_offset`] pushed for `layer`.
    pub(crate) fn exit_offset(&mut self, layer: &OffsetLayer) {
        if !layer.is_zero() {
            self.pop_transform();
        }
    }
}

/// Whether an opacity layer's composite is the identity (opaque, `SrcOver`),
/// so no opacity group is pushed. An opaque layer in any other mode is still
/// pushed: a mode such as `Overlay` mixes with the backdrop, a Porter-Duff mode such as
/// `Src` or `DstOver` composites its whole region with its own factors, and
/// neither is what painting the children straight onto the parent does.
fn opacity_is_identity(alpha: f64, layer: &OpacityLayer) -> bool {
    alpha >= 1.0 && layer.blend() == flui_painting::paint::BlendMode::SrcOver
}
