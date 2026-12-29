//! [`FractionalTranslation`] — translates its child by a fraction of the
//! child's own size when painting.

use flui_foundation::CreationSite;
use flui_objects::{RenderFractionalTranslation, TranslationFraction};
use flui_rendering::protocol::BoxProtocol;
use flui_view::{Child, ConfiguredView, IntoView, RenderObjectContext, impl_render_view};

/// Translates its child by `(dx, dy)` × the child's size before painting (e.g.
/// `dx = -0.5` shifts the child left by half its width). Layout is unaffected.
///
/// Backed by `RenderFractionalTranslation`. `transform_hit_tests` (default `true`) also
/// shifts the hit-test region with the paint.
#[derive(Clone, Debug)]
pub struct FractionalTranslation {
    dx: f64,
    dy: f64,
    transform_hit_tests: bool,
    child: Child,
    site: CreationSite,
}

impl FractionalTranslation {
    /// Translate by `(dx, dy)` fractions of the child's size.
    #[track_caller]
    pub fn new(dx: f64, dy: f64) -> Self {
        Self {
            dx,
            dy,
            transform_hit_tests: true,
            child: Child::empty(),
            site: CreationSite::here(),
        }
    }

    /// Set whether hit-testing follows the painted translation (default `true`).
    #[must_use]
    pub fn transform_hit_tests(mut self, transform_hit_tests: bool) -> Self {
        self.transform_hit_tests = transform_hit_tests;
        self
    }

    /// Set the translated child.
    #[must_use]
    pub fn child(mut self, child: impl IntoView) -> Self {
        self.child = Child::some(child.into_view());
        self
    }
}

impl ConfiguredView for FractionalTranslation {
    type Protocol = BoxProtocol;
    type Render = RenderFractionalTranslation;

    fn configure(
        &self,
        _ctx: &RenderObjectContext<'_>,
        _shown: Option<&RenderFractionalTranslation>,
    ) -> RenderFractionalTranslation {
        RenderFractionalTranslation::new(
            TranslationFraction::new(self.dx, self.dy),
            self.transform_hit_tests,
        )
    }

    flui_view::single_child_view_children!();
}

impl_render_view!(FractionalTranslation, site = site);
