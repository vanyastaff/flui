//! LayerRender trait - GPU rendering extension for layer types.
//!
//! This module adds GPU rendering capabilities to the core layer types
//! from flui-layer.

use flui_layer::{
    BackdropFilterLayer, ClipPathLayer, ClipRRectLayer, ClipRectLayer, ColorFilterLayer,
    FollowerLayer, ImageFilterLayer, Layer, LeaderLayer, OffsetLayer, OpacityLayer, PictureLayer,
    ShaderMaskLayer, TransformLayer,
};

use crate::{
    layers::command_renderer::CommandRenderer, layers::routing::dispatch_commands,
    layers::state_stack::LayerStateStack,
};

// ============================================================================
// LAYER RENDER TRAIT
// ============================================================================

/// Extension trait for rendering layers via CommandRenderer.
///
/// This trait adds GPU rendering capabilities to the core layer types
/// from flui-layer.
///
/// Uses static dispatch via generics for zero-overhead renderer calls.
/// The generic parameter `R` is on the trait level for cleaner implementations.
///
/// `LayerDispatcher` implements this for every `flui_layer::Layer` variant; the
/// layer walk calls `render` on enter and `cleanup` on exit.
pub(crate) trait LayerRender<R: CommandRenderer + LayerStateStack + ?Sized> {
    /// Render this layer using the provided command renderer.
    fn render(&self, renderer: &mut R);

    /// Clean up any state pushed by render().
    ///
    /// This is called after all children have been rendered to restore
    /// the renderer state (transforms, clips, effects).
    ///
    /// The default is a no-op, correct for every layer whose `render`
    /// pushes nothing: the four clip layers are the ones that override it,
    /// through `clip_layer_cleanup!` below.
    fn cleanup(&self, _renderer: &mut R) {}
}

/// Generate the shared `cleanup` body for the SDF clip layers.
///
/// Each clip layer's `render` returns early when it clips nothing, so its
/// `cleanup` must pop only what was actually pushed — the pairing is the
/// contract, and one body keeps the two from drifting apart.
macro_rules! clip_layer_cleanup {
    () => {
        fn cleanup(&self, renderer: &mut R) {
            if self.is_clipping() {
                renderer.pop_clip();
            }
        }
    };
}

impl<R: CommandRenderer + LayerStateStack + ?Sized> LayerRender<R> for Layer {
    fn render(&self, renderer: &mut R) {
        match self {
            // Leaf layers
            Self::Picture(layer) => layer.render(renderer),

            // Clip layers
            Self::ClipRect(layer) => layer.render(renderer),
            Self::ClipRRect(layer) => layer.render(renderer),
            Self::ClipPath(layer) => layer.render(renderer),
            Self::ClipSuperellipse(layer) => layer.render(renderer),

            // Transform layers
            Self::Offset(layer) => layer.render(renderer),
            Self::Transform(layer) => layer.render(renderer),

            // Effect layers
            Self::Opacity(layer) => layer.render(renderer),
            Self::ColorFilter(layer) => layer.render(renderer),
            Self::ImageFilter(layer) => layer.render(renderer),
            Self::ShaderMask(layer) => layer.render(renderer),
            Self::BackdropFilter(layer) => layer.render(renderer),

            // Leaf layers (external content)

            // Linking layers
            Self::Leader(layer) => layer.render(renderer),
            Self::Follower(layer) => layer.render(renderer),

            // An annotation is metadata only, and the scene walk diverts a mesh surface's
            // subtree itself (`FramePainter::begin_mesh_surface`): nothing to push here.
            Self::AnnotatedRegion(_) | Self::MeshSurface(_) => {}
        }
    }

    fn cleanup(&self, renderer: &mut R) {
        match self {
            // Leaf layers - no cleanup needed
            Self::Picture(layer) => layer.cleanup(renderer),

            // Clip layers
            Self::ClipRect(layer) => layer.cleanup(renderer),
            Self::ClipRRect(layer) => layer.cleanup(renderer),
            Self::ClipPath(layer) => layer.cleanup(renderer),
            Self::ClipSuperellipse(layer) => layer.cleanup(renderer),

            // Transform layers
            Self::Offset(layer) => layer.cleanup(renderer),
            Self::Transform(layer) => layer.cleanup(renderer),

            // Effect layers
            Self::Opacity(layer) => layer.cleanup(renderer),
            Self::ColorFilter(layer) => layer.cleanup(renderer),
            Self::ImageFilter(layer) => layer.cleanup(renderer),
            Self::ShaderMask(layer) => layer.cleanup(renderer),
            Self::BackdropFilter(layer) => layer.cleanup(renderer),

            // Leaf layers (external content)

            // Linking layers
            Self::Leader(layer) => layer.cleanup(renderer),
            Self::Follower(layer) => layer.cleanup(renderer),

            // Metadata and a diverted subtree: no cleanup needed
            Self::AnnotatedRegion(_) | Self::MeshSurface(_) => {}
        }
    }
}

// ============================================================================
// LEAF LAYERS
// ============================================================================

impl<R: CommandRenderer + LayerStateStack + ?Sized> LayerRender<R> for PictureLayer {
    fn render(&self, renderer: &mut R) {
        dispatch_commands(self.picture(), renderer);
    }
}

// ============================================================================
// CLIP LAYERS
// ============================================================================

impl<R: CommandRenderer + LayerStateStack + ?Sized> LayerRender<R> for ClipRectLayer {
    fn render(&self, renderer: &mut R) {
        if !self.is_clipping() {
            return;
        }
        let rect = self.clip_rect();
        renderer.push_clip_rect(&rect, self.clip_behavior());
    }

    clip_layer_cleanup!();
}

impl<R: CommandRenderer + LayerStateStack + ?Sized> LayerRender<R> for ClipRRectLayer {
    fn render(&self, renderer: &mut R) {
        if !self.is_clipping() {
            return;
        }
        let rrect = self.clip_rrect();
        renderer.push_clip_rrect(rrect, self.clip_behavior());
    }

    clip_layer_cleanup!();
}

impl<R: CommandRenderer + LayerStateStack + ?Sized> LayerRender<R> for ClipPathLayer {
    fn render(&self, renderer: &mut R) {
        if !self.is_clipping() {
            return;
        }
        let path = self.clip_path();
        renderer.push_clip_path(path, self.clip_behavior());
    }

    clip_layer_cleanup!();
}

impl<R: CommandRenderer + LayerStateStack + ?Sized> LayerRender<R>
    for flui_layer::ClipSuperellipseLayer
{
    fn render(&self, renderer: &mut R) {
        if !self.is_clipping() {
            return;
        }
        // The squircle goes to the shaper of squircles, not through a
        // tessellated path: `push_clip_path` clips to the path's bounding box,
        // which for a squircle is its outer rect, not the shape, so this
        // routing is what earns the corners.
        renderer.push_clip_rsuperellipse(self.clip_superellipse(), self.clip_behavior());
    }

    clip_layer_cleanup!();
}

// ============================================================================
// TRANSFORM LAYERS
// ============================================================================

impl<R: CommandRenderer + LayerStateStack + ?Sized> LayerRender<R> for OffsetLayer {
    fn render(&self, renderer: &mut R) {
        if self.is_zero() {
            return;
        }
        renderer.push_offset(self.offset());
    }

    fn cleanup(&self, renderer: &mut R) {
        if !self.is_zero() {
            renderer.pop_transform();
        }
    }
}

impl<R: CommandRenderer + LayerStateStack + ?Sized> LayerRender<R> for TransformLayer {
    fn render(&self, renderer: &mut R) {
        if self.is_identity() {
            return;
        }
        renderer.push_transform(self);
    }

    fn cleanup(&self, renderer: &mut R) {
        if !self.is_identity() {
            renderer.pop_transform();
        }
    }
}

// ============================================================================
// EFFECT LAYERS
// ============================================================================

/// Whether an opacity layer's composite is the identity — opaque, SrcOver —
/// so no opacity group is pushed. An opaque layer in any other mode MUST
/// still be pushed: an advanced mode reads the backdrop, a Porter-Duff mode
/// such as `Src` or `DstOver` composites its whole region with its own
/// factors, and neither is what painting the children straight onto the
/// parent does.
fn opacity_is_identity(alpha: f64, layer: &OpacityLayer) -> bool {
    alpha >= 1.0 && layer.blend() == flui_painting::paint::BlendMode::SrcOver
}

impl<R: CommandRenderer + LayerStateStack + ?Sized> LayerRender<R> for OpacityLayer {
    /// The layer's offset applies to its children whatever the alpha, and
    /// alpha 0 is a real opacity group, not a skip — the walk still descends,
    /// so the children composite at zero alpha. That keeps the pushed
    /// translation equal to `Layer::local_translation`, which the follower
    /// resolver sums.
    fn render(&self, renderer: &mut R) {
        if self.has_offset() {
            renderer.push_offset(self.offset());
        }
        // The alpha at this frame's tick: a tracked layer's sample, any other layer's own
        // (ADR-0439 §2). `render` and `cleanup` of one frame read the same tick.
        let alpha = self.alpha_at(renderer.track_time());
        if !opacity_is_identity(alpha, self) {
            renderer.push_opacity_blend(alpha as f32, self.blend());
        }
    }

    fn cleanup(&self, renderer: &mut R) {
        // Pop in reverse order: first opacity, then offset.
        // The alpha at this frame's tick: a tracked layer's sample, any other layer's own
        // (ADR-0439 §2). `render` and `cleanup` of one frame read the same tick.
        let alpha = self.alpha_at(renderer.track_time());
        if !opacity_is_identity(alpha, self) {
            renderer.pop_opacity();
        }
        if self.has_offset() {
            renderer.pop_transform();
        }
    }
}

impl<R: CommandRenderer + LayerStateStack + ?Sized> LayerRender<R> for ColorFilterLayer {
    fn render(&self, renderer: &mut R) {
        if self.is_identity() {
            return;
        }
        // `color_filter()` returns `ColorFilter` by value (Copy); take a reference
        // to match the `&ColorFilter` trait parameter.
        let filter = self.color_filter();
        renderer.push_color_filter(&filter);
    }

    fn cleanup(&self, renderer: &mut R) {
        if !self.is_identity() {
            renderer.pop_color_filter();
        }
    }
}

impl<R: CommandRenderer + LayerStateStack + ?Sized> LayerRender<R> for ImageFilterLayer {
    fn render(&self, renderer: &mut R) {
        if self.has_offset() {
            renderer.push_offset(self.offset());
        }
        renderer.push_image_filter(self.filter());
    }

    fn cleanup(&self, renderer: &mut R) {
        // Pop in reverse order: first filter, then offset
        renderer.pop_image_filter();
        if self.has_offset() {
            renderer.pop_transform();
        }
    }
}

impl<R: CommandRenderer + LayerStateStack + ?Sized> LayerRender<R> for ShaderMaskLayer {
    fn render(&self, _renderer: &mut R) {
        // The shared record_scene visitor owns mask group entry and terminal shader draw.
    }
    fn cleanup(&self, _renderer: &mut R) {}
}

impl<R: CommandRenderer + LayerStateStack + ?Sized> LayerRender<R> for BackdropFilterLayer {
    fn render(&self, _renderer: &mut R) {
        // The shared recording visitor emits an ordered backdrop operation.
        // Replay selects the active attachment, including isolated child groups.
    }

    fn cleanup(&self, _renderer: &mut R) {
        // No-op — see render() comment above.
    }
}

// ============================================================================
// LINKING LAYERS
// ============================================================================

impl<R: CommandRenderer + LayerStateStack + ?Sized> LayerRender<R> for LeaderLayer {
    fn render(&self, renderer: &mut R) {
        if !self.offset().is_zero() {
            renderer.push_offset(self.offset());
        }
    }

    fn cleanup(&self, renderer: &mut R) {
        if !self.offset().is_zero() {
            renderer.pop_transform();
        }
    }
}

impl<R: CommandRenderer + LayerStateStack + ?Sized> LayerRender<R> for FollowerLayer {
    fn render(&self, _renderer: &mut R) {
        // Transform is calculated by the compositor
    }

    fn cleanup(&self, _renderer: &mut R) {
        // No state to clean up
    }
}
