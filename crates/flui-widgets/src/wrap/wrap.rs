//! [`Wrap`] widget — flow layout over [`RenderWrap`].

use std::fmt;
use std::num::NonZeroUsize;

use flui_foundation::geometry::Axis;
use flui_foundation::{CreationSite, TextDirection};
use flui_objects::{RenderWrap, VerticalDirection, WrapAlignment, WrapCrossAlignment};
use flui_painting::paint::Clip;
use flui_rendering::protocol::BoxProtocol;
use flui_view::ViewSeq;
use flui_view::{BoxedView, IntoView};

use super::overflow_indicator::OverflowIndicator;
use crate::Directionality;
use crate::support::generic_render_view_element;

/// Lays children out along [`direction`](Wrap::direction), wrapping to a new
/// run when the next child would overflow the available main-axis extent.
///
/// # Direction and axis terminology
///
/// The *main axis* is the axis along which children are placed before wrapping.
/// The *cross axis* is perpendicular — each wrap creates a new *run* in this
/// direction. For the default horizontal direction the main axis is horizontal
/// (left-to-right in LTR) and the cross axis is vertical (top-to-bottom).
///
/// # Reading direction
///
/// The ambient [`Directionality`] decides where a horizontal run starts and
/// which side a vertical wrap places its first run on: in a right-to-left
/// subtree both start at the right, and `Start` / `End` alignments name the
/// reading edge. [`vertical_direction`](Wrap::vertical_direction) decides the
/// vertical sense the same way: with the default `Down` horizontal runs stack
/// top to bottom and a vertical run fills from the top, and with `Up` both
/// start at the bottom.
///
/// # A wrap that stops
///
/// [`max_runs`](Wrap::max_runs) lays out at most that many runs and hides the
/// children after the last: they stay mounted, and are neither painted, hit
/// nor published. [`overflow_indicator`](Wrap::overflow_indicator) adds an
/// indicator built with the number of hidden children, placed at the end of
/// the last run, which gives up as many children as the indicator needs.
/// The count reaches the indicator in the frame after the layout that changed
/// it; a wrap with an indicator is therefore stateful, and one without stays
/// stateless.
///
/// # Example
///
/// ```rust,ignore
/// Wrap::new(vec![
///     SizedBox::new(80.0, 40.0).boxed(),
///     SizedBox::new(80.0, 40.0).boxed(),
///     SizedBox::new(80.0, 40.0).boxed(),
/// ])
/// .spacing(8.0)
/// .run_spacing(4.0)
/// .alignment(WrapAlignment::Center)
/// ```
///
/// Generic over `C: ViewSeq`: a `Vec<BoxedView>` carries a dynamic child list;
/// a static tuple `(a, b)` keeps each child monomorphic. `I` is the overflow
/// indicator: `()` for none, [`OverflowIndicator`] once
/// [`overflow_indicator`](Wrap::overflow_indicator) set one.
#[derive(Clone)]
pub struct Wrap<C = Vec<BoxedView>, I = ()> {
    pub(super) layout: WrapLayout,
    pub(super) children: C,
    pub(super) indicator: I,
    pub(super) site: CreationSite,
}

/// The configuration a [`Wrap`] hands its [`RenderWrap`], with either
/// indicator.
#[derive(Clone, Copy, Debug)]
pub(super) struct WrapLayout {
    direction: Axis,
    alignment: WrapAlignment,
    spacing: f64,
    run_alignment: WrapAlignment,
    run_spacing: f64,
    cross_axis_alignment: WrapCrossAlignment,
    vertical_direction: VerticalDirection,
    clip_behavior: Clip,
    max_runs: Option<NonZeroUsize>,
}

impl WrapLayout {
    /// A render object with this configuration, reading `text_direction`.
    pub(super) fn render_object(&self, text_direction: TextDirection) -> RenderWrap {
        RenderWrap::new()
            .with_direction(self.direction)
            .with_alignment(self.alignment)
            .with_spacing(self.spacing)
            .with_run_alignment(self.run_alignment)
            .with_run_spacing(self.run_spacing)
            .with_cross_axis_alignment(self.cross_axis_alignment)
            .with_vertical_direction(self.vertical_direction)
            .with_clip_behavior(self.clip_behavior)
            .with_max_runs(self.max_runs)
            .with_text_direction(text_direction)
    }

    /// Hands this configuration and `text_direction` to `render_object`.
    pub(super) fn update(
        &self,
        text_direction: TextDirection,
        render_object: &mut RenderWrap,
    ) -> flui_rendering::RenderUpdateImpact {
        render_object.update_configuration(
            self.direction,
            self.alignment,
            self.spacing,
            self.run_alignment,
            self.run_spacing,
            self.cross_axis_alignment,
        ) | render_object.set_text_direction(text_direction)
            | render_object.set_vertical_direction(self.vertical_direction)
            | render_object.set_clip_behavior(self.clip_behavior)
            | render_object.set_max_runs(self.max_runs)
    }
}

impl<C> Wrap<C> {
    /// Creates a horizontal `Wrap` with all alignments defaulting to
    /// [`WrapAlignment::Start`] and zero spacing.
    #[track_caller]
    pub fn new(children: C) -> Self {
        Self {
            layout: WrapLayout {
                direction: Axis::Horizontal,
                alignment: WrapAlignment::Start,
                spacing: 0.0,
                run_alignment: WrapAlignment::Start,
                run_spacing: 0.0,
                cross_axis_alignment: WrapCrossAlignment::Start,
                vertical_direction: VerticalDirection::Down,
                clip_behavior: Clip::None,
                max_runs: None,
            },
            children,
            indicator: (),
            site: CreationSite::here(),
        }
    }

    /// Adds an overflow indicator, built by `build` with the number of hidden
    /// children and placed at the end of the last run while children are
    /// left over; with nothing left over it is hidden. Without
    /// [`max_runs`](Self::max_runs) nothing is left over.
    ///
    /// The count is the one the last layout found, so the indicator is built
    /// again in the frame after a layout that changed it, and a layout that
    /// changes neither the shown nor the hidden count builds nothing. While a
    /// relabelled indicator grows, the wrap keeps room for the widest of the
    /// sizes it last measured for each count, so the count settles, for an
    /// indicator that animates its size too. Before the first layout `build` is
    /// called with zero.
    #[must_use]
    pub fn overflow_indicator<V: IntoView>(
        self,
        build: impl Fn(usize) -> V + 'static,
    ) -> Wrap<C, OverflowIndicator> {
        Wrap {
            layout: self.layout,
            children: self.children,
            indicator: OverflowIndicator::new(build),
            site: self.site,
        }
    }
}

impl<C, I> Wrap<C, I> {
    /// How content that overflows this wrap is clipped. Semantics and the
    /// input regions are cut where paint is.
    ///
    /// `Clip::None` by default, matching the reference: a wrap is a layout
    /// rather than a viewport, and most never overflow, so it does not pay
    /// for a clip layer it does not need. A wrap that DOES overflow paints
    /// past its own bounds until this is set.
    #[must_use]
    pub const fn clip_behavior(mut self, clip_behavior: Clip) -> Self {
        self.layout.clip_behavior = clip_behavior;
        self
    }

    /// Sets the main-axis direction (`Horizontal` by default).
    #[must_use]
    pub fn direction(mut self, direction: Axis) -> Self {
        self.layout.direction = direction;
        self
    }

    /// Sets how children are aligned within each run along the main axis.
    #[must_use]
    pub fn alignment(mut self, alignment: WrapAlignment) -> Self {
        self.layout.alignment = alignment;
        self
    }

    /// Sets the minimum gap between adjacent children within a run. A
    /// negative or non-finite gap is taken as 0.
    #[must_use]
    pub fn spacing(mut self, spacing: f64) -> Self {
        self.layout.spacing = spacing;
        self
    }

    /// Sets how runs are aligned along the cross axis.
    #[must_use]
    pub fn run_alignment(mut self, run_alignment: WrapAlignment) -> Self {
        self.layout.run_alignment = run_alignment;
        self
    }

    /// Sets the minimum gap between adjacent runs. A negative or non-finite
    /// gap is taken as 0.
    #[must_use]
    pub fn run_spacing(mut self, run_spacing: f64) -> Self {
        self.layout.run_spacing = run_spacing;
        self
    }

    /// Sets how each child is positioned within its run on the cross axis.
    #[must_use]
    pub fn cross_axis_alignment(mut self, alignment: WrapCrossAlignment) -> Self {
        self.layout.cross_axis_alignment = alignment;
        self
    }

    /// Sets the vertical sense (`Down` by default): `Up` starts horizontal runs
    /// at the bottom and fills a vertical run from the bottom, so `Start` and
    /// `End` on the vertical axis name the bottom and the top.
    #[must_use]
    pub fn vertical_direction(mut self, vertical_direction: VerticalDirection) -> Self {
        self.layout.vertical_direction = vertical_direction;
        self
    }

    /// Lays out at most `max_runs` runs and hides the children after the
    /// last. A hidden child stays mounted and is neither painted, hit nor
    /// published.
    ///
    /// Without an [`overflow_indicator`](Wrap::overflow_indicator) the wrap
    /// stays stateless and does not learn which children it hid, so a hidden
    /// child can still take the focus and its tickers run; with one, the
    /// hidden children are kept out of focus and their tickers stop from the
    /// frame after the layout that hid them.
    #[must_use]
    pub fn max_runs(mut self, max_runs: NonZeroUsize) -> Self {
        self.layout.max_runs = Some(max_runs);
        self
    }
}

impl<C: ViewSeq, I: fmt::Debug> fmt::Debug for Wrap<C, I> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Wrap")
            .field("layout", &self.layout)
            .field("children", &self.children.len())
            .field("indicator", &self.indicator)
            .finish_non_exhaustive()
    }
}

impl<C> flui_view::RenderView for Wrap<C>
where
    C: ViewSeq + Clone + 'static,
{
    type Protocol = BoxProtocol;
    type RenderObject = RenderWrap;

    fn create_render_object(&self, ctx: &flui_view::RenderObjectContext<'_>) -> RenderWrap {
        self.layout
            .render_object(Directionality::of_render_object(ctx))
    }

    fn update_render_object(
        &self,
        ctx: &flui_view::RenderObjectContext<'_>,
        render_object: &mut RenderWrap,
    ) -> flui_rendering::RenderUpdateImpact {
        self.layout
            .update(Directionality::of_render_object(ctx), render_object)
    }

    fn has_children(&self) -> bool {
        !self.children.is_empty()
    }

    fn visit_child_views(&self, visitor: &mut dyn FnMut(&flui_view::BoxedView)) {
        self.children.for_each(|_index, child| visitor(child));
    }
}

generic_render_view_element!(Wrap, site = site);
