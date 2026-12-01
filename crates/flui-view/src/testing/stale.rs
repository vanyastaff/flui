//! Views that keep a result past its input on purpose, for a test that holds a tree to its
//! recomputation (ADR-0406 §3): [`UnheardRead`] plants a stale build of this layer, and
//! [`Unmarked`] mounts the render object of `flui-rendering`'s kit that plants a stale layout,
//! paint or semantics result. Each is a defect a reassemble repairs, so a recomputation that does not name it at its
//! seam is the defect of the recomputation.

use std::fmt;
use std::rc::Rc;

use flui_rendering::RenderUpdateImpact;
use flui_rendering::protocol::BoxProtocol;
use flui_rendering::testing::stale::RenderUnmarked;

use crate::{BoxedView, BuildContext, RenderObjectContext, RenderView, StatelessView};

/// A view whose `build` reads what it does not depend on: the test changes what `read` returns
/// without telling the framework, so no rebuild follows until something rebuilds the element
/// for another reason, a reassemble among them.
///
/// What `read` builds says which seam the stale result reaches: another kind of view parts the
/// `Build` record (a `build` that is not a function of its inputs), the same kind with another
/// value parts `Configuration` (an element that did not rebuild when what it reads changed).
#[derive(Clone, StatelessView)]
pub struct UnheardRead {
    read: Rc<dyn Fn() -> BoxedView>,
}

impl UnheardRead {
    /// A view that builds what `read` returns, reading it without a dependency.
    pub fn new(read: impl Fn() -> BoxedView + 'static) -> Self {
        Self {
            read: Rc::new(read),
        }
    }
}

impl fmt::Debug for UnheardRead {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("UnheardRead").finish_non_exhaustive()
    }
}

impl StatelessView for UnheardRead {
    fn build(&self, _ctx: &dyn BuildContext) -> impl crate::IntoView {
        (self.read)()
    }
}

/// A leaf view that mounts a [`RenderUnmarked`]: the render object reads a knob the test turns
/// without marking itself, and the view updates nothing, so the stale result stays until a
/// reassemble marks every render object.
#[derive(Clone, Debug)]
pub struct Unmarked {
    render: RenderUnmarked,
}

impl Unmarked {
    /// A view that mounts `render`.
    #[must_use]
    pub fn new(render: RenderUnmarked) -> Self {
        Self { render }
    }
}

impl RenderView for Unmarked {
    type Protocol = BoxProtocol;
    type RenderObject = RenderUnmarked;

    fn create_render_object(&self, _ctx: &RenderObjectContext<'_>) -> Self::RenderObject {
        self.render.clone()
    }

    /// Nothing: the render object's knob is its whole input, and it is not marked.
    fn update_render_object(
        &self,
        _ctx: &RenderObjectContext<'_>,
        _render_object: &mut Self::RenderObject,
    ) -> RenderUpdateImpact {
        RenderUpdateImpact::NONE
    }
}

crate::impl_render_view!(Unmarked);
