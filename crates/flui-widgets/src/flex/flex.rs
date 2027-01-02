//! [`Flex`], [`Row`], and [`Column`] — lay out children along an axis.

use std::fmt;

use flui_foundation::CreationSite;
use flui_objects::{
    CrossAxisAlignment, FlexDirection, MainAxisAlignment, MainAxisSize, RenderFlex,
    VerticalDirection,
};
use flui_painting::typography::TextBaseline;
use flui_rendering::protocol::BoxProtocol;
use flui_view::BoxedView;
use flui_view::{ConfiguredView, RenderObjectContext, ViewSeq};

use crate::generic_render_view::generic_render_view_element;
use crate::localization::Directionality;

/// A flex along `direction` as a widget sets it up: its children are centered across it.
const fn set_up(direction: FlexDirection) -> RenderFlex {
    RenderFlex::along(direction).with_cross_axis_alignment(CrossAxisAlignment::Center)
}

/// Generate the shared builder methods (main/cross alignment, main-axis size)
/// for a flex-family widget that stores its configuration in a `render: RenderFlex`.
macro_rules! flex_style_builders {
    () => {
        /// Which vertical edge is the start, for either layout axis.
        #[must_use]
        pub fn vertical_direction(mut self, direction: VerticalDirection) -> Self {
            self.render = self.render.with_vertical_direction(direction);
            self
        }

        /// How children are placed along the main axis.
        #[must_use]
        pub fn main_axis_alignment(mut self, alignment: MainAxisAlignment) -> Self {
            self.render = self.render.with_main_axis_alignment(alignment);
            self
        }

        /// How children are placed along the cross axis.
        #[must_use]
        pub fn cross_axis_alignment(mut self, alignment: CrossAxisAlignment) -> Self {
            self.render = self.render.with_cross_axis_alignment(alignment);
            self
        }

        /// Whether the main axis shrink-wraps children (`Min`) or fills the
        /// available extent (`Max`, the default).
        #[must_use]
        pub fn main_axis_size(mut self, size: MainAxisSize) -> Self {
            self.render = self.render.with_main_axis_size(size);
            self
        }

        /// Which baseline to align children on under
        /// [`CrossAxisAlignment::Baseline`]; ignored under every other cross
        /// alignment. Defaults to [`TextBaseline::Alphabetic`].
        #[must_use]
        pub fn text_baseline(mut self, baseline: TextBaseline) -> Self {
            self.render = self.render.with_text_baseline(baseline);
            self
        }

        /// How much space to place between children on the main axis.
        ///
        /// Applied
        /// strictly *between* children (never before the first or after the
        /// last), regardless of [`MainAxisAlignment`]. Defaults to `0.0`.
        #[must_use]
        pub fn spacing(mut self, spacing: f64) -> Self {
            self.render = self.render.with_spacing(spacing);
            self
        }
    };
}

/// Lays out children along a configurable [`FlexDirection`].
///
/// Prefer
/// [`Row`] / [`Column`] for the common fixed-direction cases.
///
/// Generic over `C: ViewSeq`: a static tuple `(a, b)` keeps each child
/// monomorphic (the contract-C2 fast path), while a `Vec<BoxedView>` carries a
/// dynamic, runtime-sized child list.
///
/// Resolves the ambient [`Directionality`] as follows: a horizontal flex (`Row`) consults it for
/// its *main* axis (`Start`/`End` and child order flip under `Rtl`); a
/// vertical flex (`Column`) consults it for its *cross* axis instead — its
/// main axis is governed by [`Self::vertical_direction`].
/// Defaults to [`TextDirection::Ltr`](flui_foundation::TextDirection::Ltr) with no ancestor, matching every other
/// FLUI widget that consults `Directionality`. The read goes through
/// [`RenderObjectContext::depend_on`](flui_view::RenderObjectContext::depend_on),
/// so the render object is configured again when the direction changes.
#[derive(Clone)]
pub struct Flex<C = Vec<BoxedView>> {
    render: RenderFlex,
    children: C,
    site: CreationSite,
}

impl<C> Flex<C> {
    /// A flex laid out along `direction` with the given children.
    #[track_caller]
    pub fn new(direction: FlexDirection, children: C) -> Self {
        Self {
            render: set_up(direction),
            children,
            site: CreationSite::here(),
        }
    }

    flex_style_builders!();
}

impl<C: ViewSeq> fmt::Debug for Flex<C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Flex")
            .field("render", &self.render)
            .field("children", &self.children.len())
            .finish_non_exhaustive()
    }
}

impl<C> ConfiguredView for Flex<C>
where
    C: ViewSeq + Clone + 'static,
{
    type Protocol = BoxProtocol;
    type Render = RenderFlex;

    fn configure(&self, ctx: &RenderObjectContext<'_>, _: Option<&RenderFlex>) -> RenderFlex {
        configured(self.render, ctx)
    }

    fn has_children(&self) -> bool {
        !self.children.is_empty()
    }

    fn visit_child_views(&self, visitor: &mut dyn FnMut(&flui_view::BoxedView)) {
        self.children.for_each(|_index, child| visitor(child));
    }
}

generic_render_view_element!(Flex, site = site);

/// Lays out children horizontally.
#[derive(Clone)]
pub struct Row<C = Vec<BoxedView>> {
    render: RenderFlex,
    children: C,
    site: CreationSite,
}

impl<C> Row<C> {
    /// A horizontal row of the given children.
    #[track_caller]
    pub fn new(children: C) -> Self {
        Self {
            render: set_up(FlexDirection::Horizontal),
            children,
            site: CreationSite::here(),
        }
    }

    flex_style_builders!();
}

impl<C: ViewSeq> fmt::Debug for Row<C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Row")
            .field("render", &self.render)
            .field("children", &self.children.len())
            .finish_non_exhaustive()
    }
}

impl<C> ConfiguredView for Row<C>
where
    C: ViewSeq + Clone + 'static,
{
    type Protocol = BoxProtocol;
    type Render = RenderFlex;

    fn configure(&self, ctx: &RenderObjectContext<'_>, _: Option<&RenderFlex>) -> RenderFlex {
        configured(self.render, ctx)
    }

    fn has_children(&self) -> bool {
        !self.children.is_empty()
    }

    fn visit_child_views(&self, visitor: &mut dyn FnMut(&flui_view::BoxedView)) {
        self.children.for_each(|_index, child| visitor(child));
    }
}

generic_render_view_element!(Row, site = site);

/// Lays out children vertically.
#[derive(Clone)]
pub struct Column<C = Vec<BoxedView>> {
    render: RenderFlex,
    children: C,
    site: CreationSite,
}

impl<C> Column<C> {
    /// A vertical column of the given children.
    #[track_caller]
    pub fn new(children: C) -> Self {
        Self {
            render: set_up(FlexDirection::Vertical),
            children,
            site: CreationSite::here(),
        }
    }

    flex_style_builders!();
}

impl<C: ViewSeq> fmt::Debug for Column<C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Column")
            .field("render", &self.render)
            .field("children", &self.children.len())
            .finish_non_exhaustive()
    }
}

impl<C> ConfiguredView for Column<C>
where
    C: ViewSeq + Clone + 'static,
{
    type Protocol = BoxProtocol;
    type Render = RenderFlex;

    fn configure(&self, ctx: &RenderObjectContext<'_>, _: Option<&RenderFlex>) -> RenderFlex {
        configured(self.render, ctx)
    }

    fn has_children(&self) -> bool {
        !self.children.is_empty()
    }

    fn visit_child_views(&self, visitor: &mut dyn FnMut(&flui_view::BoxedView)) {
        self.children.for_each(|_index, child| visitor(child));
    }
}

generic_render_view_element!(Column, site = site);

/// `flex` in the text direction where `ctx` stands. A column that begins and ends at no reading edge
/// does not read it: the read would build the widget again at each change of the direction, for a
/// layout that cannot move.
fn configured(flex: RenderFlex, ctx: &RenderObjectContext<'_>) -> RenderFlex {
    let is_read = flex.is_horizontal()
        || matches!(
            flex.cross_axis_alignment(),
            CrossAxisAlignment::Start | CrossAxisAlignment::End
        );
    if is_read {
        flex.with_text_direction(Directionality::of_render_object(ctx))
    } else {
        flex
    }
}
