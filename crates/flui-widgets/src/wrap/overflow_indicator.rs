//! A [`Wrap`] with an overflow indicator: the state that owns the wrap's
//! [`WrapSplit`] and rebuilds the indicator with the hidden count.
//!
//! The render object writes the split when a layout whose runs read no
//! stand-in commits, and runs the wake this state installs when the split
//! differs from the last one. The wake schedules one post-frame callback,
//! which asks for no frame of its own and requests the wrap's rebuild; the
//! rebuild builds the indicator with the new count and keeps the hidden
//! children out of focus and their tickers stopped. A layout that changes
//! neither count wakes nobody, and nothing runs per frame to find out. The
//! indicator follows one frame late: the frame that changed the count ends
//! before the rebuild it causes.

use std::cell::Cell;
use std::fmt;
use std::rc::Rc;

use flui_foundation::ViewKey;
use flui_objects::{RenderWrap, WrapSplit};
use flui_rendering::RenderUpdateImpact;
use flui_rendering::protocol::BoxProtocol;
use flui_view::element::ElementKind;
use flui_view::prelude::*;
use flui_view::{RenderObjectContext, ViewSeq};

use super::wrap::{Wrap, WrapLayout};
use crate::Directionality;
use crate::TickerMode;
use crate::interaction::ExcludeFocus;

/// The overflow indicator of a [`Wrap`], built with the number of hidden
/// children: the type parameter a wrap carries once
/// [`Wrap::overflow_indicator`] set one.
#[derive(Clone)]
pub struct OverflowIndicator {
    build: Rc<dyn Fn(usize) -> BoxedView>,
}

impl OverflowIndicator {
    pub(super) fn new<V: IntoView>(build: impl Fn(usize) -> V + 'static) -> Self {
        Self {
            build: Rc::new(move |hidden| build(hidden).into_view().boxed()),
        }
    }
}

impl fmt::Debug for OverflowIndicator {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OverflowIndicator").finish_non_exhaustive()
    }
}

impl<C> View for Wrap<C, ()>
where
    C: ViewSeq + Clone + 'static,
{
    fn create_element(self: Rc<Self>) -> ElementKind {
        ElementKind::stateful(self)
    }

    fn creation_site(&self) -> flui_foundation::CreationSite {
        self.site
    }
}

impl<C> StatefulView for Wrap<C, ()>
where
    C: ViewSeq + Clone + 'static,
{
    type State = WrapSplitState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        WrapSplitState::new(ctx, false)
    }
}

impl<C> View for Wrap<C, OverflowIndicator>
where
    C: ViewSeq + Clone + 'static,
{
    fn create_element(self: Rc<Self>) -> ElementKind {
        ElementKind::stateful(self)
    }

    fn creation_site(&self) -> flui_foundation::CreationSite {
        self.site
    }
}

impl<C> StatefulView for Wrap<C, OverflowIndicator>
where
    C: ViewSeq + Clone + 'static,
{
    type State = WrapSplitState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        WrapSplitState::new(ctx, true)
    }
}

/// The state behind a [`Wrap`] with an overflow indicator: the split its
/// render object writes and the wake that rebuilds the wrap when the split
/// changes. `pub` because `StatefulView::State` requires it.
///
/// The render object is the split's only writer, at each layout commit whose
/// runs read no stand-in; the state reads it in build. The wake
/// holds the wrap's rebuild handle, which does nothing once the wrap's
/// element is gone, so a wake or a callback that outlives the wrap requests
/// nothing.
pub struct WrapSplitState {
    split: WrapSplit,
}

impl fmt::Debug for WrapSplitState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WrapSplitState")
            .field("split", &self.split)
            .finish()
    }
}

impl WrapSplitState {
    /// A state with an empty split whose wake, on a change of the split,
    /// schedules one post-frame callback that requests the wrap's rebuild,
    /// and with it a frame. Without a post-frame lane (no UI runtime) the
    /// split has no wake, and the indicator reads it when the wrap rebuilds
    /// for another reason.
    fn new(ctx: &dyn LifecycleContext, has_indicator: bool) -> Self {
        let split = WrapSplit::new();
        if let Some(post_frame) = ctx.post_frame_handle() {
            let rebuild = ctx.rebuild_handle();
            let split_for_wake = split.clone();
            let last_hidden = Cell::new(0usize);
            split.set_wake(Some(Rc::new(move || {
                if !has_indicator {
                    // Without an indicator there is no indicator child to hide
                    // when everything fits, so skip the rebuild while nothing
                    // is hidden and nothing was hidden before.
                    let hidden = split_for_wake.hidden().unwrap_or(0);
                    if hidden == 0 && last_hidden.get() == 0 {
                        return;
                    }
                    last_hidden.set(hidden);
                }
                let rebuild = rebuild.clone();
                // A retired runtime drops the callback unrun, and no frame follows to
                // show the change.
                let _retired =
                    post_frame.schedule(move |_| rebuild.schedule(RebuildReason::StateChange));
            })));
        }
        Self { split }
    }
}

impl<C> ViewState<Wrap<C, ()>> for WrapSplitState
where
    C: ViewSeq + Clone + 'static,
{
    fn build(&self, view: &Wrap<C, ()>, _ctx: &dyn BuildContext) -> impl IntoView {
        let mut children = Vec::with_capacity(view.children.len());
        if view.layout.max_runs.is_some() {
            let shown = self.split.shown();
            view.children.for_each(|index, child| {
                children.push(ShownChild::boxed(
                    child.clone(),
                    shown.is_none_or(|shown| index < shown),
                ));
            });
        } else {
            view.children.for_each(|_index, child| {
                children.push(child.clone());
            });
        }
        SplitWrap {
            layout: view.layout,
            split: self.split.clone(),
            indicator_count: None,
            children,
        }
    }
}

impl<C> ViewState<Wrap<C, OverflowIndicator>> for WrapSplitState
where
    C: ViewSeq + Clone + 'static,
{
    fn build(&self, view: &Wrap<C, OverflowIndicator>, _ctx: &dyn BuildContext) -> impl IntoView {
        // Before the first measured layout every child counts as shown.
        let shown = self.split.shown();
        let hidden = self.split.hidden().unwrap_or(0);
        let mut children = Vec::with_capacity(view.children.len() + 1);
        view.children.for_each(|index, child| {
            children.push(ShownChild::boxed(
                child.clone(),
                shown.is_none_or(|shown| index < shown),
            ));
        });
        children.push(ShownChild::boxed(
            (view.indicator.build)(hidden),
            shown.is_none() || hidden > 0,
        ));
        SplitWrap {
            layout: view.layout,
            split: self.split.clone(),
            indicator_count: Some(hidden),
            children,
        }
    }
}

/// The render view of a [`Wrap`]: its children (with the indicator last when
/// present), the split its render object writes, and the hidden count the
/// indicator was built with.
#[derive(Clone)]
struct SplitWrap {
    layout: WrapLayout,
    split: WrapSplit,
    indicator_count: Option<usize>,
    children: Vec<BoxedView>,
}

impl RenderView for SplitWrap {
    type Protocol = BoxProtocol;
    type RenderObject = RenderWrap;

    fn create_render_object(&self, ctx: &RenderObjectContext<'_>) -> RenderWrap {
        let mut render = self
            .layout
            .render_object(Directionality::of_render_object(ctx))
            .with_split(self.split.clone());
        if let Some(count) = self.indicator_count {
            render = render.with_indicator(true).with_indicator_count(count);
        }
        render
    }

    /// The split is the state's for its whole life, so a rebuild carries
    /// the configuration and, when an indicator is present, the count it was
    /// built with, which tells the render object a relabelled indicator from a
    /// replaced one.
    fn update_render_object(
        &self,
        ctx: &RenderObjectContext<'_>,
        render_object: &mut RenderWrap,
    ) -> RenderUpdateImpact {
        let mut impact = self
            .layout
            .update(Directionality::of_render_object(ctx), render_object);
        if let Some(count) = self.indicator_count {
            impact |= render_object.set_indicator_count(count);
        }
        impact
    }

    fn has_children(&self) -> bool {
        !self.children.is_empty()
    }

    fn visit_child_views(&self, visitor: &mut dyn FnMut(&BoxedView)) {
        for child in &self.children {
            visitor(child);
        }
    }
}

flui_view::impl_render_view!(SplitWrap);

/// A child of a wrap with an indicator, kept out of focus and with its
/// tickers stopped while the last layout hid it, as `Visibility` keeps a
/// child it does not show. The wrappers never change type, so a child keeps
/// its element when it is hidden or shown again, and the wrapper is matched
/// by the child's key, a global key excepted, which finds the child's own
/// element.
#[derive(Clone)]
struct ShownChild {
    child: BoxedView,
    shown: bool,
}

impl ShownChild {
    fn boxed(child: BoxedView, shown: bool) -> BoxedView {
        Self { child, shown }.into_view().boxed()
    }
}

impl StatelessView for ShownChild {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        ExcludeFocus::new(TickerMode::new(self.child.clone()).enabled(self.shown))
            .excluding(!self.shown)
    }
}

impl View for ShownChild {
    flui_view::__adopt_element!(flui_view::element::StatelessElement<Self>);

    fn create_element(self: Rc<Self>) -> ElementKind {
        ElementKind::stateless(self)
    }

    fn key(&self) -> Option<&dyn ViewKey> {
        self.child.key().filter(|key| !key.is_global_key())
    }
}

flui_view::__adopter_entry!(ShownChild, flui_view::element::StatelessElement<ShownChild>);
