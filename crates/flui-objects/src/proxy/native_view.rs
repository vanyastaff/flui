//! [`RenderNativeView`]: the place of a system's view in the interface (ADR-0577 §1, §5).

use flui_foundation::NativeViewId;
use flui_foundation::geometry::{Point, Rect};
use flui_foundation::inspect::{Fields, Inspect};
use flui_rendering::RenderUpdateImpact;
use flui_rendering::input_regions::InputRegionKind;
use flui_rendering::layout::{Hit, Hooks, Render, RenderConfig, SubtreeAnchor, Through};

/// A render object over whose box the system shows a view of its own: a web page, a map.
///
/// The box is its child's, which stands in for the view. While there is a view to
/// [show](Self::showing) the frame leaves a hole over the box, and the view, which lies under the
/// window's surface, shows through it. The child is painted all the same, under the hole: a
/// frame that cannot show the view (under a filter, on the page of a popup, on a surface without
/// alpha) shows the child, with no frame of nothing between the two.
///
/// While the frame on the screen shows the view ([`seen`](Self::seen)) it takes the pointer of its
/// box and speaks to the screen reader for itself, in the place the semantics tree keeps for it.
/// The child does both while it is what the user sees.
#[derive(Debug, RenderConfig)]
pub struct RenderNativeView {
    #[affects(by = shown_change)]
    shown: Option<NativeViewId>,
    #[affects(by = shown_change)]
    is_seen: bool,
    #[affects(none)]
    stands: SubtreeAnchor,
}

/// What a view that comes, or goes, marks: the regions of a frame are walked after its paint.
fn shown_change<T: PartialEq>(shown: &T, next: &T) -> RenderUpdateImpact {
    if shown == next {
        return RenderUpdateImpact::NONE;
    }
    RenderUpdateImpact::PAINT | RenderUpdateImpact::SEMANTICS
}

impl RenderNativeView {
    /// The place of a view that is not there yet. It names itself in `stands`, by which the window
    /// reads the size the view starts with.
    #[must_use]
    pub const fn new(stands: SubtreeAnchor) -> Self {
        Self {
            shown: None,
            is_seen: false,
            stands,
        }
    }

    /// Shows `view`, which has something to show; the child alone with `None`.
    #[must_use]
    pub const fn showing(mut self, view: Option<NativeViewId>) -> Self {
        self.shown = view;
        self
    }

    /// Whether the frame on the screen shows the view, by the window's word on it.
    #[must_use]
    pub const fn seen(mut self, is_seen: bool) -> Self {
        self.is_seen = is_seen;
        self
    }

    /// The view the user sees in the child's place.
    const fn in_sight(&self) -> Option<NativeViewId> {
        if self.is_seen { self.shown } else { None }
    }
}

impl Inspect for RenderNativeView {
    fn kind(&self) -> &'static str {
        "RenderNativeView"
    }

    fn inspect(&self, out: &mut Fields<'_>) {
        out.field("shown", &self.shown.map(NativeViewId::get));
        out.field("is_seen", &self.is_seen);
    }
}

impl Render for RenderNativeView {
    type Children = Through;

    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE
        .identity(|node| Some(&node.stands))
        .paint(|shown, ctx| {
            ctx.paint_child();
            if let Some(view) = shown.node.shown {
                let place = Rect::from_origin_size(Point::ZERO, shown.size);
                ctx.canvas().draw_native_view(view, place);
            }
        })
        .hit(|node| match node.in_sight() {
            Some(_) => Hit::ABSORB,
            None => Hit::CHILD,
        })
        .visits(|shown, _slot| shown.node.in_sight().is_none())
        .semantics(|node, configuration| {
            if let Some(view) = node.in_sight() {
                configuration.set_native_view(view);
            }
        })
        // The walk leaves out of it what lies over the view and takes presses.
        .adds_regions(|shown, regions| {
            if let Some(view) = shown.node.in_sight() {
                let place = Rect::from_origin_size(Point::ZERO, shown.size);
                regions.add(InputRegionKind::NativeView(view), place);
            }
        })
        // In a title bar a press on it does not move the window.
        .claims_presses(|node| node.in_sight().is_some());
}
