//! [`MatrixTransition`] shows its child through a matrix an [`Animation`] holds.

use std::rc::Rc;

use flui_animation::Animation;
use flui_foundation::CreationSite;
use flui_foundation::geometry::Matrix4;
use flui_objects::RenderAnimatedMatrix;
use flui_painting::Alignment;
use flui_rendering::protocol::BoxProtocol;
use flui_view::{Child, ConfiguredView, IntoView, RenderObjectContext, impl_render_view};

/// Shows its child through the [`Matrix4`] an [`Animation`] holds: a scene that a gesture pans and
/// zooms.
///
/// The render object hears the animation itself, so a new matrix is a patch of the child's layer,
/// with no build and no layout. The child is laid out as if the matrix were not there, and is hit
/// where it is shown.
///
/// ```
/// # use std::rc::Rc;
/// # use flui_foundation::geometry::Matrix4;
/// # use flui_widgets::scene::SceneController;
/// # use flui_widgets::{MatrixTransition, Text};
/// let scene = SceneController::new(Matrix4::IDENTITY);
/// let shown = MatrixTransition::new(scene.animation()).child(Text::new("A plan of the house"));
/// scene.set_place(Matrix4::translation(40.0, 0.0, 0.0)); // the next frame shows it there
/// ```
#[derive(Clone)]
pub struct MatrixTransition {
    matrix: Rc<dyn Animation<Matrix4>>,
    alignment: Option<Alignment>,
    child: Child,
    site: CreationSite,
}

impl MatrixTransition {
    /// Shows a child through the matrix of `matrix`, about its top left corner.
    #[must_use]
    #[track_caller]
    pub fn new(matrix: Rc<dyn Animation<Matrix4>>) -> Self {
        Self {
            matrix,
            alignment: None,
            child: Child::empty(),
            site: CreationSite::here(),
        }
    }

    /// The point of the child the matrix is taken about.
    #[must_use]
    pub fn alignment(mut self, alignment: impl Into<Option<Alignment>>) -> Self {
        self.alignment = alignment.into();
        self
    }

    /// Sets the child.
    #[must_use]
    pub fn child(mut self, child: impl IntoView) -> Self {
        self.child = Child::some(child.into_view());
        self
    }

    /// Hands over an optional child as it is, for a widget that keeps its own child slot.
    pub(crate) fn child_slot(mut self, child: Child) -> Self {
        self.child = child;
        self
    }
}

impl std::fmt::Debug for MatrixTransition {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MatrixTransition")
            .field("matrix", &self.matrix.value())
            .field("alignment", &self.alignment)
            .finish_non_exhaustive()
    }
}

impl ConfiguredView for MatrixTransition {
    type Protocol = BoxProtocol;
    type Render = RenderAnimatedMatrix;

    fn configure(
        &self,
        _ctx: &RenderObjectContext<'_>,
        _shown: Option<&Self::Render>,
    ) -> Self::Render {
        RenderAnimatedMatrix::new(Rc::clone(&self.matrix)).with_alignment(self.alignment)
    }

    flui_view::single_child_view_children!();
}

impl_render_view!(MatrixTransition, site = site);
