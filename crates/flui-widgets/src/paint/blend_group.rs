//! [`BlendGroup`]: composites its child as one group, with a blend mode.

use flui_foundation::CreationSite;
use flui_objects::RenderBlendGroup;
use flui_painting::paint::BlendMode;
use flui_rendering::protocol::BoxProtocol;
use flui_view::{Child, IntoView, RenderView, impl_render_view};

/// Draws its child into a group of its own and composites the group once, with one [`BlendMode`]:
/// a shadow that multiplies the page, a highlight that screens it, a hole punched in a scrim.
///
/// The parts of the child blend with each other and not with what is behind the group, so a
/// [`BlendMode::SrcOver`] group isolates the modes used inside it from the page. The group itself
/// blends with what is under it in the nearest group around it that composites: the page, or the
/// content of a parent at half opacity.
///
/// Under a mode that changes the backdrop where the group is transparent ([`BlendMode::Clear`],
/// [`BlendMode::SrcIn`], [`BlendMode::DstIn`] and others) the group reaches the nearest clip, not
/// the child's box.
///
/// Another mode or opacity is drawn without a paint of the child, except where it hides the group,
/// shows it again, or steps between those modes and the others. Layout and hit testing are the
/// child's. At an opacity of 0 it is still hit, and under a mode that then changes nothing it is not
/// published to assistive technology.
///
/// ```
/// use flui_painting::paint::BlendMode;
/// use flui_widgets::{BlendGroup, Text};
///
/// let stamp = BlendGroup::new(BlendMode::Multiply)
///     .opacity(0.8)
///     .child(Text::new("Approved"));
/// ```
#[derive(Clone, Debug)]
pub struct BlendGroup {
    blend_mode: BlendMode,
    opacity: f64,
    child: Child,
    site: CreationSite,
}

impl BlendGroup {
    /// Composites the child with `blend_mode`.
    #[track_caller]
    pub fn new(blend_mode: BlendMode) -> Self {
        Self {
            blend_mode,
            opacity: 1.0,
            child: Child::empty(),
            site: CreationSite::here(),
        }
    }

    /// The opacity the group is composited at, 1.0 by default, in the same step as its mode. A
    /// value outside `0.0..=1.0` is clamped, and one that is not a number is 0.
    #[must_use]
    pub fn opacity(mut self, opacity: f64) -> Self {
        self.opacity = opacity;
        self
    }

    /// Set the child to composite.
    #[must_use]
    pub fn child(mut self, child: impl IntoView) -> Self {
        self.child = Child::some(child.into_view());
        self
    }
}

impl RenderView for BlendGroup {
    type Protocol = BoxProtocol;
    type RenderObject = RenderBlendGroup;

    fn create_render_object(
        &self,
        _ctx: &flui_view::RenderObjectContext<'_>,
    ) -> Self::RenderObject {
        RenderBlendGroup::new(self.blend_mode).with_opacity(self.opacity)
    }

    fn update_render_object(
        &self,
        _ctx: &flui_view::RenderObjectContext<'_>,
        render_object: &mut Self::RenderObject,
    ) -> flui_rendering::RenderUpdateImpact {
        render_object.set_blend_mode(self.blend_mode) | render_object.set_opacity(self.opacity)
    }

    flui_view::single_child_view_children!();
}

impl_render_view!(BlendGroup, site = site);
