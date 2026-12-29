//! [`AnnotatedRegion`] — attaches a value to its child's box in the
//! composited scene.

use std::{fmt, sync::Arc};

use flui_foundation::CreationSite;
use flui_objects::RenderAnnotatedRegion;
use flui_rendering::protocol::BoxProtocol;
use flui_view::{Child, ConfiguredView, IntoView, RenderObjectContext};

/// Attaches `value` to the box its child occupies, for readers of the
/// composited scene.
///
/// The presentation reads a
/// [`SystemUiOverlayStyle`](flui_platform::SystemUiOverlayStyle) region at
/// the top and at the bottom edge of the window after every frame and hands
/// the topmost one of each, for the bar the system draws there, to
/// the window's system chrome. Any other `T` is found with
/// [`SceneVersion::find_annotation`](flui_layer::SceneVersion::find_annotation).
/// Layout and hit testing are the child's; an equal value on rebuild does not
/// repaint.
pub struct AnnotatedRegion<T> {
    value: Arc<T>,
    child: Child,
    site: CreationSite,
}

impl<T> AnnotatedRegion<T> {
    /// Annotates `child`'s box with `value`.
    #[track_caller]
    pub fn new(value: T, child: impl IntoView) -> Self {
        Self {
            value: Arc::new(value),
            child: Child::some(child.into_view()),
            site: CreationSite::here(),
        }
    }
}

impl<T> Clone for AnnotatedRegion<T> {
    fn clone(&self) -> Self {
        Self {
            value: Arc::clone(&self.value),
            child: self.child.clone(),
            site: self.site,
        }
    }
}

impl<T: fmt::Debug> fmt::Debug for AnnotatedRegion<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AnnotatedRegion")
            .field("value", &self.value)
            .finish_non_exhaustive()
    }
}

impl<T> ConfiguredView for AnnotatedRegion<T>
where
    T: PartialEq + fmt::Debug + Send + Sync + 'static,
{
    type Protocol = BoxProtocol;
    type Render = RenderAnnotatedRegion;

    /// A value equal to the shown one keeps the shown one, so it is no change.
    fn configure(
        &self,
        _ctx: &RenderObjectContext<'_>,
        shown: Option<&RenderAnnotatedRegion>,
    ) -> RenderAnnotatedRegion {
        let shown = shown.map(RenderAnnotatedRegion::value);
        match shown.filter(|value| value.downcast_ref::<T>() == Some(&*self.value)) {
            Some(value) => RenderAnnotatedRegion::new(value.clone()),
            None => RenderAnnotatedRegion::new(Arc::clone(&self.value)),
        }
    }

    flui_view::single_child_view_children!();
}

impl<T> flui_view::View for AnnotatedRegion<T>
where
    T: PartialEq + fmt::Debug + Send + Sync + 'static,
{
    flui_view::__adopt_element!(flui_view::element::RenderElement<Self>);

    fn create_element(self: std::rc::Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::render_variable(self)
    }

    fn creation_site(&self) -> CreationSite {
        self.site
    }
}
