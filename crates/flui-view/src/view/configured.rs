//! ConfiguredView - Views that say what their render object is configured with.

use flui_rendering::RenderUpdateImpact;
use flui_rendering::layout::{Mounted, Render};
use flui_rendering::protocol::Protocol;
use flui_rendering::traits::RenderObject;

use super::render::RenderUpdate;
use super::{RenderObjectContext, RenderView, View};

/// A view of a render object that is written as its configuration
/// (`flui_rendering::layout`, ADR-0521).
///
/// It answers what the render object is configured with, and that is the whole of an update: the
/// configuration is compared with the one shown, and each field that differs says what its change
/// marks. Such a view is a [`RenderView`], so it is a [`View`] by
/// [`impl_render_view!`](crate::impl_render_view) and lists its children as one.
///
/// ```
/// use flui_objects::RenderOpacity;
/// use flui_rendering::protocol::BoxProtocol;
/// use flui_view::{Child, ConfiguredView, RenderObjectContext, impl_render_view};
///
/// /// Paints its child at half its strength.
/// #[derive(Clone)]
/// struct Dimmed {
///     child: Child,
/// }
///
/// impl ConfiguredView for Dimmed {
///     type Protocol = BoxProtocol;
///     type Render = RenderOpacity;
///
///     fn configure(&self, _: &RenderObjectContext<'_>, _: Option<&RenderOpacity>) -> RenderOpacity {
///         RenderOpacity::new(0.5)
///     }
///
///     flui_view::single_child_view_children!();
/// }
///
/// impl_render_view!(Dimmed);
/// ```
pub trait ConfiguredView: View + Clone
where
    Mounted<Self::Render>: RenderObject<Self::Protocol>,
{
    /// The layout protocol of the tree this view stands in.
    type Protocol: Protocol;

    /// What the render object is configured with. Its kind of children says which protocols it
    /// serves.
    type Render: Render;

    /// The configuration of the render object, in full.
    ///
    /// Every build of the element calls it. `shown` is the configuration mounted by then, `None`
    /// in the first build: a target registered through `ctx` is carried over from it, and its
    /// handler replaced, and [`unmounted`](Self::unmounted) releases it. Where this panics, or a
    /// comparison of the values it answers does, what the call registered is withdrawn.
    fn configure(
        &self,
        ctx: &RenderObjectContext<'_>,
        shown: Option<&Self::Render>,
    ) -> Self::Render;

    /// Releases what [`configure`](Self::configure) registered through `ctx`: the element is
    /// leaving the tree, and `last` is what its render object was configured with.
    fn unmounted(&self, _ctx: &RenderObjectContext<'_>, _last: &Self::Render) {}

    /// Whether this view can have children, as [`RenderView::has_children`].
    fn has_children(&self) -> bool {
        false
    }

    /// Visits the child views, as [`RenderView::visit_child_views`].
    fn visit_child_views(&self, _visitor: &mut dyn FnMut(&crate::BoxedView)) {}
}

impl<V> RenderView for V
where
    V: ConfiguredView,
    Mounted<V::Render>: RenderObject<<V as ConfiguredView>::Protocol>,
{
    type Protocol = <V as ConfiguredView>::Protocol;
    type RenderObject = Mounted<V::Render>;

    fn create_render_object(&self, ctx: &RenderObjectContext<'_>) -> Self::RenderObject {
        Mounted::new(self.configure(ctx, None))
    }

    fn update_render_object(
        &self,
        ctx: &RenderObjectContext<'_>,
        render_object: &mut Self::RenderObject,
    ) -> RenderUpdateImpact {
        let mut next = self.configure(ctx, Some(render_object.configuration()));
        render_object.update(&mut next)
    }

    fn lend_update(&self, apply: &mut dyn FnMut(&mut RenderUpdate<'_, Self::RenderObject>)) {
        // Outlives `apply`: the `Drop` of what the update replaced is user code, which may read
        // the tree and may panic.
        let mut next = None;
        apply(&mut |ctx, render_object| {
            let next = next.insert(self.configure(ctx, Some(render_object.configuration())));
            render_object.update(next)
        });
    }

    fn did_unmount_render_object(
        &self,
        ctx: &RenderObjectContext<'_>,
        render_object: &mut Self::RenderObject,
    ) {
        self.unmounted(ctx, render_object.configuration());
    }

    fn has_children(&self) -> bool {
        ConfiguredView::has_children(self)
    }

    fn visit_child_views(&self, visitor: &mut dyn FnMut(&crate::BoxedView)) {
        ConfiguredView::visit_child_views(self, visitor);
    }
}
