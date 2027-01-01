//! RenderTexture — draws an external texture into its whole box.

use flui_foundation::Leaf;
use flui_foundation::geometry::{Rect, Size};
use flui_foundation::inspect::{Fields, Inspect};
use flui_painting::paint::{FilterQuality, TextureId};
use flui_rendering::RenderResult;
use flui_rendering::context::PaintContext;
use flui_rendering::layout::{BoxLayout, Hooks, LayoutContext, Render, RenderConfig, Room};

/// Draws an external texture's current frame over its whole box.
///
/// The box takes the largest size the constraints allow (the smallest on an
/// unbounded axis): a texture has no intrinsic size of its own. A new frame
/// of the texture repaints nothing: the presentation publishes the version it
/// holds with the frame, and the raster side damages the texture's users in
/// it (ADR-0304 §8, §9).
///
/// Not a repaint boundary itself: the `Texture` widget wraps it in one, so
/// the texture is composited in a layer of its own.
#[derive(Debug, Clone, RenderConfig)]
pub struct RenderTexture {
    #[affects(paint)]
    texture: TextureId,
    #[affects(paint)]
    filter_quality: FilterQuality,
}

impl RenderTexture {
    /// Draws `texture`, sampled with `filter_quality`.
    #[must_use]
    pub const fn new(texture: TextureId, filter_quality: FilterQuality) -> Self {
        Self {
            texture,
            filter_quality,
        }
    }

    /// The texture drawn.
    #[must_use]
    pub const fn texture(&self) -> TextureId {
        self.texture
    }

    /// How the texture is sampled.
    #[must_use]
    pub const fn filter_quality(&self) -> FilterQuality {
        self.filter_quality
    }

    fn paint(&self, size: Size, ctx: &mut PaintContext<'_, Leaf>) {
        ctx.canvas().draw_texture(
            self.texture,
            Rect::from_xywh(0.0, 0.0, size.width, size.height),
            None,
            self.filter_quality,
            1.0,
        );
    }
}

impl Inspect for RenderTexture {
    fn kind(&self) -> &'static str {
        "RenderTexture"
    }

    fn inspect(&self, out: &mut Fields<'_>) {
        out.field("texture", &self.texture);
    }
}

impl Render for RenderTexture {
    type Children = ();

    const HOOKS: Hooks<Self> =
        Hooks::<Self>::NONE.paint(|shown, ctx| shown.node.paint(shown.size, ctx));
}

impl BoxLayout for RenderTexture {
    fn layout(&self, room: Room, (): (), _: &mut LayoutContext<'_, Self>) -> RenderResult<Size> {
        Ok(room.fill(Size::ZERO))
    }
}
