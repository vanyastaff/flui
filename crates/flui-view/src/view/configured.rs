//! ConfiguredView - Views that say what their render object is configured with.

use std::any::Any;
use std::cell::RefCell;
use std::fmt;

use flui_rendering::RenderUpdateImpact;
use flui_rendering::layout::{Mounted, Render};
use flui_rendering::protocol::Protocol;
use flui_rendering::traits::RenderObject;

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
    /// in the first build, for a value that has to outlive an update. Nothing tells a view that
    /// its element is gone, so a target registered through `ctx` belongs to a [`RenderView`],
    /// whose [`did_unmount_render_object`](RenderView::did_unmount_render_object) releases it.
    fn configure(
        &self,
        ctx: &RenderObjectContext<'_>,
        shown: Option<&Self::Render>,
    ) -> Self::Render;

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
        let impact = render_object.update(&mut next);
        ctx.drop_after_update(next);
        impact
    }

    fn has_children(&self) -> bool {
        ConfiguredView::has_children(self)
    }

    fn visit_child_views(&self, visitor: &mut dyn FnMut(&crate::BoxedView)) {
        ConfiguredView::visit_child_views(self, visitor);
    }
}

/// Holds what an update replaced until the render object is back in its tree and the impact of
/// the update is applied: its `Drop` is user code, which may read the tree and may panic.
#[derive(Default)]
pub(crate) struct Replaced(RefCell<Vec<Box<dyn Any>>>);

impl Replaced {
    /// Whether an update replaced nothing whose drop runs code.
    pub(crate) fn is_empty(&self) -> bool {
        self.0.borrow().is_empty()
    }

    /// Holds `value` beside what the update holds already. A value without a `Drop` is not held.
    pub(super) fn hold<T: 'static>(&self, value: T) {
        if std::mem::needs_drop::<T>() {
            self.0.borrow_mut().push(Box::new(value));
        }
    }
}

impl fmt::Debug for Replaced {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Replaced").finish_non_exhaustive()
    }
}
