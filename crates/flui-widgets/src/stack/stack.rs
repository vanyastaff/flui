//! [`Stack`] and [`IndexedStack`] — overlap children, aligning non-positioned ones.

use std::fmt;

use flui_foundation::CreationSite;
use flui_objects::{RenderIndexedStack, RenderStack, StackFit};
use flui_painting::Alignment;
use flui_painting::AlignmentGeometry;
use flui_painting::paint::Clip;
use flui_rendering::protocol::BoxProtocol;
use flui_view::BoxedView;
use flui_view::ViewExt;
use flui_view::{ConfiguredView, RenderObjectContext, ViewSeq};

use crate::generic_render_view::generic_render_view_element;
use crate::interaction::hidden_scope::HiddenScope;
use crate::localization::{Directionality, resolve_alignment};

/// The stack of these values where `ctx` stands. The reading direction is read also where the
/// alignment does not need it: it says which edge the `start` of a positioned child is.
fn configured(
    alignment: AlignmentGeometry,
    fit: StackFit,
    clip_behavior: Clip,
    ctx: &RenderObjectContext<'_>,
) -> RenderStack {
    let text_direction = Directionality::of_render_object(ctx);
    RenderStack::new()
        .with_alignment(resolve_alignment(alignment, || text_direction))
        .with_text_direction(text_direction)
        .with_fit(fit)
        .with_clip_behavior(clip_behavior)
}

/// Overlaps its children, sizing itself to the largest non-positioned child and
/// aligning each by `alignment`.
///
/// Defaults are `alignment = Alignment::TOP_LEFT`, `fit = StackFit::Loose` and
/// `clip_behavior = Clip::HardEdge`. Wrap a child in
/// [`Positioned`](crate::Positioned) to place it at explicit edges instead of
/// being aligned.
///
/// Generic over `C: ViewSeq`: a tuple `(a, b)`, an array of one type,
/// or a dynamic `Vec<BoxedView>`.
#[derive(Clone)]
pub struct Stack<C = Vec<BoxedView>> {
    alignment: AlignmentGeometry,
    fit: StackFit,
    clip_behavior: Clip,
    children: C,
    site: CreationSite,
}

impl<C> Stack<C> {
    /// A stack of the given children with the default alignment, fit and clip.
    #[track_caller]
    pub fn new(children: C) -> Self {
        Self {
            alignment: Alignment::TOP_LEFT.into(),
            fit: StackFit::Loose,
            clip_behavior: Clip::HardEdge,
            children,
            site: CreationSite::here(),
        }
    }

    /// How a child that reaches outside the stack is painted: a positioned
    /// one placed past an edge, or one aligned beyond -1..=1.
    /// `Clip::HardEdge` (the default) clips its paint to the stack's box;
    /// `Clip::None` lets it paint outside. Semantics and the input regions are
    /// cut where paint is. A pointer outside the stack never reaches a child
    /// whatever the clip.
    #[must_use]
    pub fn clip_behavior(mut self, clip_behavior: Clip) -> Self {
        self.clip_behavior = clip_behavior;
        self
    }

    /// How non-positioned children are aligned within the stack — an
    /// [`Alignment`] converts to an absolute geometry, an
    /// [`AlignmentDirectional`](flui_painting::AlignmentDirectional) to a
    /// direction-sensitive one resolved against the ambient [`Directionality`].
    #[must_use]
    pub fn alignment(mut self, alignment: impl Into<AlignmentGeometry>) -> Self {
        self.alignment = alignment.into();
        self
    }

    /// How non-positioned children are sized (`Loose` = own size, `Expand` =
    /// fill the stack).
    #[must_use]
    pub fn fit(mut self, fit: StackFit) -> Self {
        self.fit = fit;
        self
    }
}

impl<C: ViewSeq> fmt::Debug for Stack<C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Stack")
            .field("alignment", &self.alignment)
            .field("fit", &self.fit)
            .field("clip_behavior", &self.clip_behavior)
            .field("children", &self.children.len())
            .finish_non_exhaustive()
    }
}

impl<C> ConfiguredView for Stack<C>
where
    C: ViewSeq + Clone + 'static,
{
    type Protocol = BoxProtocol;
    type Render = RenderStack;

    fn configure(&self, ctx: &RenderObjectContext<'_>, _: Option<&RenderStack>) -> RenderStack {
        configured(self.alignment, self.fit, self.clip_behavior, ctx)
    }

    fn has_children(&self) -> bool {
        !self.children.is_empty()
    }

    fn visit_child_views(&self, visitor: &mut dyn FnMut(&flui_view::BoxedView)) {
        self.children.for_each(|_index, child| visitor(child));
    }
}

generic_render_view_element!(Stack, site = site);

/// Overlaps its children like [`Stack`], but displays only one child by index.
///
/// All children are still laid out, so the stack's size is
/// resolved exactly like [`Stack`]. Only the selected child participates in
/// paint, hit testing, semantics, and baseline reporting. `index = None`
/// displays no child. A Router in a child it does not show takes no Back
/// (ADR-0443 §3).
#[derive(Clone)]
pub struct IndexedStack<C = Vec<BoxedView>> {
    alignment: AlignmentGeometry,
    fit: StackFit,
    clip_behavior: Clip,
    index: Option<usize>,
    children: C,
    site: CreationSite,
}

impl<C> IndexedStack<C> {
    /// An indexed stack with the default alignment, fit and clip, and
    /// `index = 0`.
    #[track_caller]
    pub fn new(children: C) -> Self {
        Self {
            alignment: Alignment::TOP_LEFT.into(),
            fit: StackFit::Loose,
            clip_behavior: Clip::HardEdge,
            index: Some(0),
            children,
            site: CreationSite::here(),
        }
    }

    /// How the shown child is clipped, as [`Stack::clip_behavior`]:
    /// `Clip::HardEdge` by default, `Clip::None` to let it paint outside. The
    /// clip applies while the shown child lies outside the stack after the
    /// last layout; a hidden child is neither painted nor published, so where
    /// it lies does not matter.
    #[must_use]
    pub fn clip_behavior(mut self, clip_behavior: Clip) -> Self {
        self.clip_behavior = clip_behavior;
        self
    }

    /// How non-positioned children are aligned within the stack — an
    /// [`Alignment`] converts to an absolute geometry, an
    /// [`AlignmentDirectional`](flui_painting::AlignmentDirectional) to a
    /// direction-sensitive one resolved against the ambient [`Directionality`].
    #[must_use]
    pub fn alignment(mut self, alignment: impl Into<AlignmentGeometry>) -> Self {
        self.alignment = alignment.into();
        self
    }

    /// How non-positioned children are sized (`Loose` = own size, `Expand` =
    /// fill the stack).
    #[must_use]
    pub fn fit(mut self, fit: StackFit) -> Self {
        self.fit = fit;
        self
    }

    /// Which child is displayed. `None` displays no child.
    #[must_use]
    pub fn index(mut self, index: Option<usize>) -> Self {
        self.index = index;
        self
    }
}

impl<C: ViewSeq> fmt::Debug for IndexedStack<C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("IndexedStack")
            .field("alignment", &self.alignment)
            .field("fit", &self.fit)
            .field("clip_behavior", &self.clip_behavior)
            .field("index", &self.index)
            .field("children", &self.children.len())
            .finish_non_exhaustive()
    }
}

impl<C> ConfiguredView for IndexedStack<C>
where
    C: ViewSeq + Clone + 'static,
{
    type Protocol = BoxProtocol;
    type Render = RenderIndexedStack;

    fn configure(
        &self,
        ctx: &RenderObjectContext<'_>,
        _: Option<&RenderIndexedStack>,
    ) -> RenderIndexedStack {
        RenderIndexedStack::of(configured(
            self.alignment,
            self.fit,
            self.clip_behavior,
            ctx,
        ))
        .with_index(self.index)
    }

    fn has_children(&self) -> bool {
        !self.children.is_empty()
    }

    fn visit_child_views(&self, visitor: &mut dyn FnMut(&flui_view::BoxedView)) {
        // Each child sits in a hidden scope that is lifted only for the shown
        // one, so a Router in an unselected child takes no Back (ADR-0443 §3),
        // as Flutter's `IndexedStack` wraps each child in a `_VisibilityScope`.
        self.children.for_each(|index, child| {
            let hidden = self.index != Some(index);
            let scope = HiddenScope::new(hidden, child.clone()).boxed();
            visitor(&scope.in_place_of(child));
        });
    }
}

generic_render_view_element!(IndexedStack, site = site);
