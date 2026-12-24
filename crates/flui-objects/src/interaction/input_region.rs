//! `RenderInputRegion`: a wrapper that claims its box as an input region of
//! one kind, such as system-gesture exclusion (ADR-0217 §5).
//!
//! Layout, paint and hit-testing are the child's. The object reports its own box, which
//! `PipelineOwner::input_regions` maps into the window on every composited frame.

use flui_foundation::geometry::{Point, Rect};
use flui_foundation::inspect::{Fields, Inspect};
use flui_interaction::pointer::{FirstClickTarget, HitMetadata};
use flui_rendering::input_regions::InputRegionKind;
use flui_rendering::layout::{Hit, Hooks, Render, RenderConfig, Targets, Through};

/// A render object whose box is a `kind` input region while it is enabled.
///
/// An enabled [`InputRegionKind::FirstClick`] region also joins every hit path that runs
/// through its child, a translucent target's included, carrying a [`FirstClickTarget`]:
/// that is how the gesture binding knows a press marked first click reached this box
/// rather than a widget painted over it.
#[derive(Debug, RenderConfig)]
pub struct RenderInputRegion {
    #[affects(paint)]
    kind: InputRegionKind,
    #[affects(paint)]
    enabled: bool,
}

impl RenderInputRegion {
    /// Claims this object's box as a `kind` region.
    #[must_use]
    pub const fn new(kind: InputRegionKind) -> Self {
        Self {
            kind,
            enabled: true,
        }
    }

    /// Whether the box is claimed. On by default.
    #[must_use]
    pub const fn with_enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    /// Whether the box accepts the first click now.
    const fn accepts_first_click(&self) -> bool {
        self.enabled && matches!(self.kind, InputRegionKind::FirstClick)
    }
}

impl Inspect for RenderInputRegion {
    fn kind(&self) -> &'static str {
        "RenderInputRegion"
    }

    fn inspect(&self, out: &mut Fields<'_>) {
        out.field("kind", &self.kind);
        out.field("disabled", &!self.enabled).default(&false);
    }
}

impl Render for RenderInputRegion {
    type Children = Through;

    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE
        .hit(|node| {
            if node.accepts_first_click() {
                Hit::CHILD.joining()
            } else {
                Hit::CHILD
            }
        })
        // Made for each hit: only a first-click box, a rare widget, pays it.
        .targets(|node| {
            Targets::NONE.with_metadata(
                node.accepts_first_click()
                    .then(|| HitMetadata::new(FirstClickTarget)),
            )
        })
        .adds_regions(|shown, regions| {
            if shown.node.enabled {
                regions.add(
                    shown.node.kind,
                    Rect::from_origin_size(Point::ZERO, shown.size),
                );
            }
        });
}
