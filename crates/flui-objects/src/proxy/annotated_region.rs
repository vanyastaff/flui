//! [`RenderAnnotatedRegion`]: attaches a value to its box in the composited
//! scene, for readers such as the presentation's overlay-style probe.

use flui_foundation::inspect::{Fields, Inspect};
use flui_layer::AnnotationValue;
use flui_rendering::{
    RenderUpdateImpact,
    context::PaintContext,
    layout::{Hooks, Render, RenderConfig, Through},
};

/// A wrapper whose box carries a type-erased annotation.
///
/// It paints an annotated region around its child, sized to its own box;
/// [`SceneVersion::find_annotation`](flui_layer::SceneVersion::find_annotation)
/// finds the value at points inside it. Layout and hit testing are the
/// child's. Without a child it annotates nothing.
#[derive(Debug, RenderConfig)]
pub struct RenderAnnotatedRegion {
    #[affects(by = value_change)]
    value: AnnotationValue,
}

/// A value shared with the shown one is no change; any other repaints the region. The values
/// themselves are the application's and are not compared here.
fn value_change(shown: &AnnotationValue, next: &AnnotationValue) -> RenderUpdateImpact {
    if shown.ptr_eq(next) {
        RenderUpdateImpact::NONE
    } else {
        RenderUpdateImpact::PAINT
    }
}

impl RenderAnnotatedRegion {
    /// Annotates this box with `value`: an `Arc` of it, or the annotation of a region already
    /// shown.
    #[must_use]
    pub fn new(value: impl Into<AnnotationValue>) -> Self {
        Self {
            value: value.into(),
        }
    }

    /// The annotation, type-erased.
    #[must_use]
    pub const fn value(&self) -> &AnnotationValue {
        &self.value
    }
}

impl Inspect for RenderAnnotatedRegion {
    fn kind(&self) -> &'static str {
        "RenderAnnotatedRegion"
    }

    fn inspect(&self, _out: &mut Fields<'_>) {}
}

impl Render for RenderAnnotatedRegion {
    type Children = Through;

    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE.paint(|shown, ctx| {
        if ctx.child_count() > 0 {
            ctx.with_annotated_region(
                shown.node.value.clone(),
                PaintContext::paint_children_in_order,
            );
        }
    });
}
