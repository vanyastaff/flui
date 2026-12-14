//! The render view the transform transitions share: one
//! [`RenderAnimatedTransform`] per transition, created once and updated in
//! place, so an animation tick never rebuilds the element tree.

use flui_foundation::TextDirection;
use flui_layer::TransformTrack;
use flui_objects::{RenderAnimatedTransform, TransformMotion};
use flui_rendering::RenderUpdateImpact;
use flui_rendering::protocol::BoxProtocol;
use flui_view::{Child, RenderObjectContext, RenderView, impl_render_view};

/// Carries the transition's motion (whose proxy the transition's state owns)
/// and the two settings a rebuild may change.
#[derive(Clone)]
pub(crate) struct AnimatedTransformView {
    pub(crate) motion: TransformMotion,
    pub(crate) transform_hit_tests: bool,
    pub(crate) text_direction: TextDirection,
    /// The motion over `motion`'s value the raster side draws (ADR-0439 §2), `None` for
    /// the animation alone.
    pub(crate) track: Option<TransformTrack>,
    pub(crate) child: Child,
}

impl std::fmt::Debug for AnimatedTransformView {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("AnimatedTransformView")
            .field("transform_hit_tests", &self.transform_hit_tests)
            .field("text_direction", &self.text_direction)
            .finish_non_exhaustive()
    }
}

impl RenderView for AnimatedTransformView {
    type Protocol = BoxProtocol;
    type RenderObject = RenderAnimatedTransform;

    fn create_render_object(&self, _ctx: &RenderObjectContext<'_>) -> Self::RenderObject {
        let mut node = RenderAnimatedTransform::new(self.motion.clone());
        let _ = node.set_transform_hit_tests(self.transform_hit_tests);
        let _ = node.set_text_direction(self.text_direction);
        let _ = node.set_track(self.track);
        node
    }

    fn update_render_object(
        &self,
        _ctx: &RenderObjectContext<'_>,
        render_object: &mut Self::RenderObject,
    ) -> RenderUpdateImpact {
        render_object.set_transform_hit_tests(self.transform_hit_tests)
            | render_object.set_text_direction(self.text_direction)
            | render_object.set_track(self.track)
    }

    flui_view::single_child_view_children!();
}

impl_render_view!(AnimatedTransformView);
