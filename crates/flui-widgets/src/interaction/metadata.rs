//! `Metadata`, attach an opaque payload to a subtree so a hit test can find it.
//!
//! The widget over `RenderMetadata`.

use std::any::Any;

use flui_foundation::CreationSite;
use flui_interaction::pointer::{HitMetadata, HitTestBehavior};
use flui_objects::RenderMetadata;
use flui_rendering::protocol::BoxProtocol;
use flui_view::{Child, IntoView, RenderView, impl_render_view};

/// Attaches an opaque payload to its child's position in the render tree, so
/// that a hit test at that position can identify it.
///
/// The payload arrives on the [`HitTestEntry`] for this node, where a searcher
/// downcasts it with `metadata_as::<T>()` — without knowing anything about the
/// widget that put it there. That indirection is the point: it is how a drag
/// discovers the targets it has moved over, given only a list of positions and
/// no way to ask the element tree who lives under one.
///
/// Choose [`HitTestBehavior`] with care, because it decides whether this node
/// is in a hit path at all:
///
/// - `DeferToChild` (default) — found only when the child itself is hit.
/// - `Opaque` — always found within its own bounds, even over empty space.
/// - `Translucent` — found, without stopping siblings beneath from being hit.
///
/// [`HitTestEntry`]: flui_interaction::pointer::HitTestEntry
///
/// # Example
///
/// ```ignore
/// #[derive(Debug)]
/// struct Slot(usize);
///
/// Metadata::new(Slot(3)).child(Text::new("drop here"))
/// ```
#[derive(Clone)]
#[doc(alias = "MetaData")]
pub struct Metadata {
    payload: Option<HitMetadata>,
    behavior: HitTestBehavior,
    child: Child,
    site: CreationSite,
}

impl std::fmt::Debug for Metadata {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Metadata")
            .field("has_payload", &self.payload.is_some())
            .field("behavior", &self.behavior)
            .finish_non_exhaustive()
    }
}

impl Default for Metadata {
    #[track_caller]
    fn default() -> Self {
        Self {
            payload: None,
            behavior: HitTestBehavior::DeferToChild,
            child: Child::empty(),
            site: CreationSite::here(),
        }
    }
}

impl Metadata {
    /// Attach `payload` to this subtree.
    #[must_use]
    #[track_caller]
    pub fn new(payload: impl Any) -> Self {
        Self {
            payload: Some(HitMetadata::new(payload)),
            ..Self::default()
        }
    }

    /// Attach an already-shared payload, so several nodes can carry one value.
    #[must_use]
    #[track_caller]
    pub fn shared(payload: HitMetadata) -> Self {
        Self {
            payload: Some(payload),
            ..Self::default()
        }
    }

    /// Set how this node participates in hit testing.
    #[must_use]
    pub fn behavior(mut self, behavior: HitTestBehavior) -> Self {
        self.behavior = behavior;
        self
    }

    /// Set the child this metadata is attached to.
    #[must_use]
    pub fn child(mut self, child: impl IntoView) -> Self {
        self.child = Child::some(child.into_view());
        self
    }
}

impl RenderView for Metadata {
    type Protocol = BoxProtocol;
    type RenderObject = RenderMetadata;

    fn create_render_object(
        &self,
        _ctx: &flui_view::RenderObjectContext<'_>,
    ) -> Self::RenderObject {
        let mut render_object = RenderMetadata::new();
        render_object.set_shared_metadata(self.payload.clone());
        render_object.set_behavior(self.behavior);
        render_object
    }

    fn update_render_object(
        &self,
        _ctx: &flui_view::RenderObjectContext<'_>,
        render_object: &mut Self::RenderObject,
    ) -> flui_rendering::RenderUpdateImpact {
        // Neither the payload nor the behavior affects layout or paint; both
        // are read only during a hit test, which reads live state rather than
        // anything committed by a frame.
        render_object.set_shared_metadata(self.payload.clone());
        render_object.set_behavior(self.behavior);
        flui_rendering::RenderUpdateImpact::NONE
    }

    flui_view::single_child_view_children!();
}

impl_render_view!(Metadata, site = site);
