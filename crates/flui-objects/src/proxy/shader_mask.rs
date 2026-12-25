//! `RenderShaderMask`: a GPU shader as a mask over a child.

use flui_foundation::Single;
use flui_foundation::geometry::{Point, Rect};
use flui_foundation::inspect::{Fields, Inspect};
use flui_interaction::pointer::{ShaderMaskTarget, resolve_shader_mask_target};
use flui_painting::paint::{BlendMode, Shader};
use flui_rendering::context::PaintContext;
use flui_rendering::layout::{Hooks, Render, RenderConfig, Through};

/// Masks its child with a GPU shader.
///
/// The shader is asked for once per paint. A static mask is a [`Shader`]. One that depends on the
/// bounds is a [`ShaderMaskTarget`], whose function stays in the owner lane and is asked with the
/// node's own rectangle (origin zero, extent the node's size); the static one stands in where it
/// cannot answer. The mask changes the picture alone: the child is hit and described whole.
/// Without a child nothing is drawn, not even an empty mask.
///
/// The composed shader-mask layer carries the bounds, the shader and the blend mode to the
/// engine, which records a mask scope around the child's output and composites it with that blend
/// mode. Engine readbacks in `layer_effects_capture_as_specified` cover the visual effect.
#[derive(Debug, Clone, PartialEq, RenderConfig)]
pub struct RenderShaderMask {
    #[affects(paint)]
    shader: Shader,
    #[affects(paint)]
    target: Option<ShaderMaskTarget>,
    #[affects(paint)]
    blend_mode: BlendMode,
}

impl RenderShaderMask {
    /// A mask by `shader`, blended by [`BlendMode::Modulate`].
    #[must_use]
    pub const fn new(shader: Shader) -> Self {
        Self {
            shader,
            target: None,
            blend_mode: BlendMode::Modulate,
        }
    }

    /// The same mask blended by another mode.
    #[must_use]
    pub const fn with_blend_mode(mut self, blend_mode: BlendMode) -> Self {
        self.blend_mode = blend_mode;
        self
    }

    /// The same mask by the shader that a function in the owner lane gives for the bounds.
    #[must_use]
    pub fn with_shader_target(mut self, target: ShaderMaskTarget) -> Self {
        self.target = Some(target);
        self
    }

    /// The static shader.
    #[must_use]
    pub const fn shader(&self) -> &Shader {
        &self.shader
    }

    /// The target of the function that gives the shader for the bounds.
    #[must_use]
    pub const fn shader_target(&self) -> Option<&ShaderMaskTarget> {
        self.target.as_ref()
    }

    /// How the masked child is blended.
    #[must_use]
    pub const fn blend_mode(&self) -> BlendMode {
        self.blend_mode
    }

    fn shader_for(&self, bounds: Rect) -> Shader {
        self.target
            .clone()
            .and_then(|target| match resolve_shader_mask_target(target, bounds) {
                Ok(shader) => Some(shader),
                Err(error) => {
                    tracing::warn!(
                        ?error,
                        "RenderShaderMask shader target resolution failed; using fallback shader"
                    );
                    None
                }
            })
            .unwrap_or_else(|| self.shader.clone())
    }
}

impl Render for RenderShaderMask {
    type Children = Through;
    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE.paint(|shown, ctx| {
        if ctx.child_count() == 0 {
            return;
        }
        let bounds = Rect::from_origin_size(Point::ZERO, shown.size);
        let shader = shown.node.shader_for(bounds);
        ctx.with_shader_mask(
            shader,
            shown.node.blend_mode,
            PaintContext::<Single>::paint_child,
        );
    });
}

impl Inspect for RenderShaderMask {
    fn kind(&self) -> &'static str {
        "RenderShaderMask"
    }

    fn inspect(&self, out: &mut Fields<'_>) {
        out.field("blend_mode", &self.blend_mode);
        out.field("shader_target", &self.target.is_some())
            .default(&false);
    }
}
