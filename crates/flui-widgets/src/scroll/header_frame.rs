//! [`HeaderFrame`]: what a child-sized header's layout decided, read by its
//! child in build, and [`HeaderFrameState`], the state that delivers it.
//!
//! The header's render object writes a [`HeaderFrameRecord`] when its layout
//! commits and runs the wake this state installs when the value differs from
//! the last one. The wake schedules one post-frame callback, which asks for
//! no frame of its own and requests the header's rebuild; the rebuild hands
//! the record's value to [`HeaderFrame`], whose dependents rebuild when it
//! changed. A scroll that changes no value wakes nobody, and nothing runs per
//! frame to find out. The child follows one frame late: the frame that
//! changed the value ends before the rebuild it causes.

use std::rc::Rc;

use flui_foundation::CreationSite;
use flui_objects::HeaderFrameRecord;
pub use flui_objects::HeaderLayout;
use flui_view::prelude::*;
use flui_view::{InheritedView, impl_inherited_view};

/// What the nearest enclosing child-sized header ([`PinnedHeaderSliver`],
/// [`SliverResizingHeader`], [`SliverFloatingHeader`]) decided at its last
/// layout: its minimum and maximum extent and whether content is scrolled
/// under it.
///
/// The current extent is not here: it is the child's own constraint, which
/// a `LayoutBuilder` reads in the same frame. This value reaches the child
/// one frame after the layout that changed it.
///
/// [`PinnedHeaderSliver`]: crate::PinnedHeaderSliver
/// [`SliverResizingHeader`]: crate::SliverResizingHeader
/// [`SliverFloatingHeader`]: crate::SliverFloatingHeader
#[derive(Clone)]
pub struct HeaderFrame {
    layout: Option<HeaderLayout>,
    child: BoxedView,
    site: CreationSite,
}

impl HeaderFrame {
    /// The frame of the nearest enclosing child-sized header, and a
    /// dependency on it: the caller rebuilds when it changes.
    ///
    /// `None` outside a child-sized header, and inside one before its first
    /// layout has reached the child.
    #[must_use]
    pub fn of(ctx: &dyn BuildContext) -> Option<HeaderLayout> {
        ctx.depend_on::<Self, _>(|frame| frame.layout).flatten()
    }
}

impl std::fmt::Debug for HeaderFrame {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HeaderFrame")
            .field("layout", &self.layout)
            .finish_non_exhaustive()
    }
}

impl InheritedView for HeaderFrame {
    type Data = Option<HeaderLayout>;

    fn data(&self) -> &Self::Data {
        &self.layout
    }

    fn child(&self) -> &BoxedView {
        &self.child
    }

    fn update_should_notify(&self, old: &Self) -> bool {
        self.layout != old.layout
    }
}

impl_inherited_view!(HeaderFrame, site = site);

/// The state behind a child-sized header: the record its render object
/// writes and the wake that rebuilds the header when the record changes.
/// `pub` because `StatefulView::State` requires it.
///
/// The render object is the record's only writer, at each layout commit; the
/// state reads it in build. The wake holds the header's rebuild handle, which
/// does nothing once the header's element is gone, so a wake or a callback
/// that outlives the header requests nothing.
pub struct HeaderFrameState {
    record: HeaderFrameRecord,
}

impl std::fmt::Debug for HeaderFrameState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HeaderFrameState")
            .field("layout", &self.record.layout())
            .finish()
    }
}

impl HeaderFrameState {
    /// A state with an empty record whose wake, on a change of the record,
    /// schedules one post-frame callback that requests the header's rebuild,
    /// and with it a frame. Without a post-frame lane (no UI runtime) the
    /// record has no wake, and the child reads it when the header rebuilds
    /// for another reason.
    pub(crate) fn new(ctx: &dyn LifecycleContext) -> Self {
        let record = HeaderFrameRecord::new();
        if let Some(post_frame) = ctx.post_frame_handle() {
            let rebuild = ctx.rebuild_handle();
            record.set_wake(Some(Rc::new(move || {
                let rebuild = rebuild.clone();
                // A retired runtime drops the callback unrun, and no frame follows to
                // show the change.
                let _retired =
                    post_frame.schedule(move |_| rebuild.schedule(RebuildReason::StateChange));
            })));
        }
        Self { record }
    }

    /// The record the header's render object writes.
    pub(crate) fn record(&self) -> &HeaderFrameRecord {
        &self.record
    }

    /// The header's child inside the [`HeaderFrame`] of the record's value.
    pub(crate) fn scope(&self, child: &BoxedView) -> BoxedView {
        HeaderFrame {
            layout: self.record.layout(),
            child: child.clone(),
            site: CreationSite::here(),
        }
        .into_view()
        .boxed()
    }
}
