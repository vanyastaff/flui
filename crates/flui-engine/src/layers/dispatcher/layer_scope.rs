//! What each layer kind records when the walk enters it and undoes when the
//! walk leaves it. [`LayerDispatcher::enter_layer`] and
//! [`LayerDispatcher::exit_layer`] are one exhaustive match each over
//! [`Layer`], side by side, so a new variant is a compile error at both and
//! the condition that guards a push is read beside the one that guards its
//! pop.

use flui_layer::{ImageFilterLayer, Layer, OffsetLayer};
use flui_painting::paint::BlendMode;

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
                    let shape = layer.clip_rrect_at(self.track_time());
                    self.push_clip_rrect(&shape, layer.clip_behavior(), layer.track().is_some());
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
                    let shape = layer.clip_superellipse_at(self.track_time());
                    self.push_clip_rsuperellipse(
                        &shape,
                        layer.clip_behavior(),
                        layer.track().is_some(),
                    );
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
                // The composite at this frame's tick: a tracked layer's sample, any
                // other layer's own (ADR-0439 §2). Enter and exit of one frame
                // read the same tick.
                let composite = layer.composite_at(self.track_time());
                if !composite.is_identity() {
                    self.push_group(composite);
                }
            }
            Layer::ColorFilter(layer) => {
                let filter = layer.color_filter_at(self.track_time());
                if !filter.is_identity() {
                    self.push_color_filter(&filter);
                }
            }
            Layer::MeshMotion(layer) => self.push_mesh(layer.mesh_at(self.track_time())),
            Layer::Leader(layer) => {
                if !layer.offset().is_zero() {
                    self.push_offset(layer.offset());
                }
            }
            // Nothing to open here. An annotation is metadata only, and
            // `recorder::record_scene` records the others itself: a picture's
            // list inside a scope of its own (ADR-0463 §1), a follower's
            // resolved transform, an image filter's group
            // ([`Self::enter_image_filter`]), a backdrop filter's ordered
            // operation, a shader mask's group and terminal draw, and a mesh
            // surface's diverted subtree, and the parts of planes that cross. A popup's subtree it skips, and that of a moving
            // decoration, which it draws itself.
            Layer::Picture(_)
            | Layer::AnnotatedRegion(_)
            | Layer::Crossing(_)
            | Layer::DecorationMotion(_)
            | Layer::Follower(_)
            | Layer::ImageFilter(_)
            | Layer::BackdropFilter(_)
            | Layer::ShaderMask(_)
            | Layer::MeshSurface(_)
            | Layer::Popup(_)
            | Layer::OverPopups(_) => {}
        }
    }

    /// Whether `layer` draws what is under it aside and composites that over what is there, at
    /// this frame's tick.
    pub(crate) fn draws_aside(&self, layer: &Layer) -> bool {
        match layer {
            Layer::Opacity(layer) => {
                let composite = layer.composite_at(self.track_time());
                composite.blend() == BlendMode::SrcOver && !composite.is_identity()
            }
            Layer::ClipRect(layer) => {
                layer.is_clipping() && Self::opens_offscreen(layer.clip_behavior())
            }
            Layer::ClipRRect(layer) => {
                layer.is_clipping() && Self::opens_offscreen(layer.clip_behavior())
            }
            Layer::ClipPath(layer) => {
                layer.is_clipping() && Self::opens_offscreen(layer.clip_behavior())
            }
            Layer::ClipSuperellipse(layer) => {
                layer.is_clipping() && Self::opens_offscreen(layer.clip_behavior())
            }
            Layer::Offset(_)
            | Layer::Transform(_)
            | Layer::ColorFilter(_)
            | Layer::Leader(_)
            | Layer::Crossing(_)
            | Layer::MeshMotion(_)
            | Layer::Picture(_)
            | Layer::AnnotatedRegion(_)
            | Layer::DecorationMotion(_)
            | Layer::Follower(_)
            | Layer::ImageFilter(_)
            | Layer::BackdropFilter(_)
            | Layer::ShaderMask(_)
            | Layer::MeshSurface(_)
            | Layer::Popup(_)
            | Layer::OverPopups(_) => false,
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
        let filter = layer.filter_at(self.track_time());
        if filter.is_identity() {
            return None;
        }
        self.push_image_filter(&filter)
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
                if !layer.composite_at(self.track_time()).is_identity() {
                    self.pop_opacity();
                }
                if layer.has_offset() {
                    self.pop_transform();
                }
            }
            Layer::ColorFilter(layer) => {
                if !layer.color_filter_at(self.track_time()).is_identity() {
                    self.pop_color_filter();
                }
            }
            Layer::ImageFilter(layer) => {
                if !layer.filter_at(self.track_time()).is_identity() {
                    self.pop_image_filter();
                }
                if layer.has_offset() {
                    self.pop_transform();
                }
            }
            Layer::MeshMotion(_) => self.pop_mesh(),
            Layer::Leader(layer) => {
                if !layer.offset().is_zero() {
                    self.pop_transform();
                }
            }
            // Nothing to close here: a picture's scope closed with its list,
            // an annotation opens nothing, and `recorder::record_scene` closes
            // the others itself.
            Layer::Picture(_)
            | Layer::AnnotatedRegion(_)
            | Layer::Crossing(_)
            | Layer::DecorationMotion(_)
            | Layer::Follower(_)
            | Layer::BackdropFilter(_)
            | Layer::ShaderMask(_)
            | Layer::MeshSurface(_)
            | Layer::Popup(_)
            | Layer::OverPopups(_) => {}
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
