//! [`RenderBackdropFilter`]: filters whatever was already painted behind a
//! single child before painting that child on top.
//!
//! # Engine note
//!
//! The engine records backdrop sampling in the ordered command stream and
//! runs any image filter chain a layer filter runs over one copy of the
//! backdrop (ADR-0468). What the host cannot draw, a target format outside
//! RGBA8, BGRA8 and Rgba16Float or a chain with more stages than one pass
//! list holds, produces the typed
//! `flui_engine::Error::UnsupportedBackdropFilter` rather than silently
//! painting only the child.

use flui_foundation::inspect::{DebugField, Fields, Inspect, Value};
use flui_layer::{BackdropGroupKey, LensTrack};
use flui_painting::paint::{BlendMode, GlassLens, ImageFilter};
use flui_rendering::context::PaintContext;
use flui_rendering::layout::{Hooks, Render, RenderConfig, Through};

/// A render object that filters the backdrop behind its child, inside its own box.
///
/// While it is disabled the child is painted without the filter. While it is enabled and has no
/// child it paints nothing, not even the filtered backdrop.
///
/// Filters of one [`BackdropGroupKey`] on one compositing surface sample a single shared backdrop
/// (ADR-0230).
#[derive(Debug, RenderConfig)]
pub struct RenderBackdropFilter {
    #[affects(paint)]
    filter: ImageFilter,
    #[affects(paint)]
    blend_mode: BlendMode,
    #[affects(paint)]
    enabled: bool,
    #[affects(paint)]
    group: Option<BackdropGroupKey>,
    #[affects(paint)]
    lens: Option<GlassLens>,
}

impl RenderBackdropFilter {
    /// Filters the backdrop through `filter`, composited with `BlendMode::SrcOver`.
    #[must_use]
    pub const fn new(filter: ImageFilter) -> Self {
        Self {
            filter,
            blend_mode: BlendMode::SrcOver,
            enabled: true,
            group: None,
            lens: None,
        }
    }

    /// The pane of glass the filtered backdrop is seen through, as large as the box: it shows inside
    /// the corners of the lens alone. `None`, the default, shows it flat all over the box.
    #[must_use]
    pub fn with_lens(mut self, lens: impl Into<Option<GlassLens>>) -> Self {
        self.lens = lens.into();
        self
    }

    /// The backdrop the filter samples: the one shared by `group`, or its own with `None`, the
    /// default.
    #[must_use]
    pub fn with_group(mut self, group: impl Into<Option<BackdropGroupKey>>) -> Self {
        self.group = group.into();
        self
    }

    /// How the filtered backdrop is composited.
    #[must_use]
    pub const fn with_blend_mode(mut self, blend_mode: BlendMode) -> Self {
        self.blend_mode = blend_mode;
        self
    }

    /// Whether the filter applies.
    #[must_use]
    pub const fn with_enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    /// The filter.
    #[must_use]
    pub const fn filter(&self) -> &ImageFilter {
        &self.filter
    }
}

impl Inspect for RenderBackdropFilter {
    fn kind(&self) -> &'static str {
        "RenderBackdropFilter"
    }

    fn inspect(&self, out: &mut Fields<'_>) {
        #[expect(
            deprecated,
            reason = "ImageFilter is a composite of blur, matrix and compose variants with no typed value"
        )]
        out.value("filter", Value::Debug(DebugField::new(&self.filter)));
        out.field("blend_mode", &self.blend_mode);
        out.field("enabled", &self.enabled).default(&true);
        if let Some(lens) = &self.lens {
            #[expect(deprecated, reason = "a lens is a composite with no typed value")]
            out.value("lens", Value::Debug(DebugField::new(lens)));
        }
    }
}

impl Render for RenderBackdropFilter {
    type Children = Through;

    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE.paint(|shown, ctx| {
        let node = shown.node;
        if !node.enabled {
            ctx.paint_child();
        } else if ctx.child_count() > 0 {
            ctx.with_backdrop_filter(
                node.filter.clone(),
                node.blend_mode,
                node.group.clone(),
                node.lens.map(LensTrack::from),
                PaintContext::paint_children_in_order,
            );
        }
    });
}
