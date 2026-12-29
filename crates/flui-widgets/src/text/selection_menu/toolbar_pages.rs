//! [`ToolbarPages`]: a toolbar's commands in pages of one row, a back and a
//! next button stepping between them.

use std::cell::Cell;
use std::fmt;
use std::rc::Rc;

use flui_foundation::{CreationSite, TextDirection};
use flui_interaction::pointer::HitTestBehavior;
use flui_objects::{RenderToolbarPages, ToolbarDivider, ToolbarPagesReport};
use flui_painting::styling::Color;
use flui_rendering::protocol::BoxProtocol;
use flui_semantics::SemanticsRole;
use flui_view::ViewSeq;
use flui_view::element::ElementKind;
use flui_view::prelude::*;
use flui_view::{BoxedView, RebuildHandle, RebuildReason, View};

use crate::interaction::ExcludeFocus;
use crate::interaction::node::{ControlTap, InteractiveNode};
use crate::localization::{BoxedWidgetsLocalizations, Directionality};
use crate::{Center, ExcludeSemantics, Padding, Semantics, Text, WidgetStatesController};

/// Which way a page button of a [`ToolbarPages`] steps.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[expect(
    clippy::exhaustive_enums,
    reason = "a row of pages is stepped back or forward; there is no third way"
)]
pub enum ToolbarPageStep {
    /// To the page before, from the button at the start of the row.
    Back,
    /// To the page after, from the button at the end of the row.
    Next,
}

/// Builds the look of a page button from the states of the button: the toolbar
/// wraps it in the button's role, label and tap.
type PageButtonBuilder =
    Rc<dyn Fn(ToolbarPageStep, &WidgetStatesController, &dyn BuildContext) -> BoxedView>;

/// A toolbar's commands in pages of one row: as many as fit on each page,
/// a next button at the end of every page but the last and a back button at
/// the start of every page but the first. A right-to-left toolbar mirrors
/// its pages.
///
/// Every shown child takes the height of the tallest child, the buttons a
/// page hides included, so the toolbar keeps its height from page to page
/// and every button answers a touch over the whole row. A divider of
/// [`divider`](Self::divider)'s colour and width stands between each two
/// shown neighbours. An item of another page is not painted, not hit and not
/// seen by assistive technology, and nothing in the toolbar takes the focus,
/// so a field keeps it and its input session. The toolbar goes back to its
/// first page when its number of items changes.
///
/// A design package draws the page buttons with
/// [`page_button`](Self::page_button); the toolbar gives them their role,
/// their labels ([`back_button_label`](crate::WidgetsLocalizations::back_button_label)
/// and [`more_button_label`](crate::WidgetsLocalizations::more_button_label))
/// and their tap, so every look steps and is heard alike.
///
/// [`ToolbarItems`](crate::ToolbarItems) is the other form of a toolbar too
/// narrow for its commands: it keeps one row and shows the rest in a column.
///
/// # Examples
///
/// ```rust
/// # use flui_widgets::{Text, ToolbarPages};
/// # use flui_view::ViewExt;
/// let toolbar = ToolbarPages::new(vec![Text::new("Copy").boxed(), Text::new("Share").boxed()]);
/// # let _ = toolbar;
/// ```
#[derive(Clone)]
pub struct ToolbarPages {
    items: Vec<BoxedView>,
    divider: ToolbarDivider,
    button: Option<PageButtonBuilder>,
    site: CreationSite,
}

impl ToolbarPages {
    /// A toolbar of `items`, in reading order, without dividers.
    #[must_use]
    #[track_caller]
    pub fn new(items: Vec<BoxedView>) -> Self {
        Self {
            items,
            divider: ToolbarDivider::NONE,
            button: None,
            site: CreationSite::here(),
        }
    }

    /// Draws a line `width` logical pixels wide in `color` between each two
    /// shown neighbours. A width that is not a positive finite number draws
    /// none.
    #[must_use]
    pub fn divider(mut self, color: Color, width: f64) -> Self {
        self.divider = ToolbarDivider { color, width };
        self
    }

    /// Draws the page buttons with `build`, in place of a plain "‹" and "›". The button writes its
    /// states to the controller `build` is given, `Pressed` while a contact its tap tracks is down,
    /// so a look can follow the press without a build.
    #[must_use]
    pub fn page_button(
        mut self,
        build: impl Fn(ToolbarPageStep, &WidgetStatesController, &dyn BuildContext) -> BoxedView
        + 'static,
    ) -> Self {
        self.button = Some(Rc::new(build));
        self
    }
}

impl fmt::Debug for ToolbarPages {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ToolbarPages")
            .field("items", &self.items.len())
            .field("divider", &self.divider)
            .field("button", &self.button.is_some())
            .finish_non_exhaustive()
    }
}

impl View for ToolbarPages {
    fn create_element(self: std::rc::Rc<Self>) -> ElementKind {
        ElementKind::stateful(self)
    }

    fn creation_site(&self) -> CreationSite {
        self.site
    }
}

impl StatefulView for ToolbarPages {
    type State = ToolbarPagesState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        ToolbarPagesState {
            pager: Pager {
                page: Rc::new(Cell::new(0)),
                report: ToolbarPagesReport::new(),
                handle: ctx.rebuild_handle(),
            },
            back: WidgetStatesController::default(),
            next: WidgetStatesController::default(),
        }
    }
}

/// The state of a [`ToolbarPages`]: the page it shows.
pub struct ToolbarPagesState {
    pager: Pager,
    /// The states of the back button.
    back: WidgetStatesController,
    /// The states of the next button.
    next: WidgetStatesController,
}

impl fmt::Debug for ToolbarPagesState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ToolbarPagesState")
            .field("page", &self.pager.page.get())
            .field("report", &self.pager.report)
            .finish_non_exhaustive()
    }
}

/// The page a toolbar asks for, what its last layout showed, and the
/// handle that rebuilds it: what a page button's tap reaches.
#[derive(Clone)]
struct Pager {
    page: Rc<Cell<usize>>,
    report: ToolbarPagesReport,
    handle: RebuildHandle,
}

impl Pager {
    /// Asks for the page beside the one the last layout showed, and
    /// rebuilds. A step past the first or the last page does nothing: its
    /// button does not show, but a tap can arrive before the frame that
    /// hides it.
    fn step(&self, step: ToolbarPageStep) {
        let (Some(shown), Some(count)) = (self.report.page(), self.report.page_count()) else {
            return;
        };
        let page = match step {
            ToolbarPageStep::Back => shown.checked_sub(1),
            ToolbarPageStep::Next => Some(shown + 1).filter(|&page| page < count),
        };
        if let Some(page) = page {
            self.page.set(page);
            self.handle.schedule(RebuildReason::StateChange);
        }
    }
}

impl ViewState<ToolbarPages> for ToolbarPagesState {
    fn build(&self, view: &ToolbarPages, ctx: &dyn BuildContext) -> impl IntoView {
        let strings = BoxedWidgetsLocalizations::of(ctx);
        let button = |step: ToolbarPageStep, label: &str| {
            let states = match step {
                ToolbarPageStep::Back => &self.back,
                ToolbarPageStep::Next => &self.next,
            };
            let look = match &view.button {
                Some(build) => build(step, states, ctx),
                None => plain_look(step),
            };
            page_button(&self.pager, step, states, label, look)
        };
        // The back button leads, so assistive technology meets the buttons
        // in the order they stand.
        let mut children = Vec::with_capacity(view.items.len() + 2);
        children.push(button(ToolbarPageStep::Back, strings.back_button_label()));
        children.extend(view.items.iter().cloned());
        children.push(button(ToolbarPageStep::Next, strings.more_button_label()));
        // A toolbar never takes the focus, so a field keeps it and its input
        // session, and no item of another page can hold it.
        ExcludeFocus::new(PagedRow {
            page: self.pager.page.get(),
            divider: view.divider,
            direction: Directionality::maybe_of(ctx).unwrap_or(TextDirection::Ltr),
            report: self.pager.report.clone(),
            children,
        })
    }

    fn did_update_view(&mut self, old_view: &ToolbarPages, new_view: &ToolbarPages) {
        if old_view.items.len() != new_view.items.len() {
            // Back to the first page, quietly: this build shows it.
            self.pager.page.set(0);
        }
    }
}

/// A page button: `look`, heard as a button named `label`, stepping the
/// toolbar when chosen.
fn page_button(
    pager: &Pager,
    step: ToolbarPageStep,
    states: &WidgetStatesController,
    label: &str,
    look: BoxedView,
) -> BoxedView {
    let pager = pager.clone();
    Semantics::new()
        .container(true)
        .role(SemanticsRole::Button)
        .label(label)
        .child(
            InteractiveNode::new(ExcludeSemantics::new().child(look))
                .behavior(HitTestBehavior::Opaque)
                .tap(ControlTap::new().on_tap(move |_ctx| pager.step(step)))
                .states(states.clone()),
        )
        .boxed()
}

/// The plain look of a page button: "‹" or "›".
fn plain_look(step: ToolbarPageStep) -> BoxedView {
    let glyph = match step {
        ToolbarPageStep::Back => "\u{2039}",
        ToolbarPageStep::Next => "\u{203A}",
    };
    // The toolbar may be taller than the glyph: a line of commands with icons.
    let glyph = Center::new()
        .width_factor(1.0)
        .height_factor(1.0)
        .child(Text::new(glyph));
    Padding::symmetric(12.0, 8.0).child(glyph).boxed()
}

/// The render view of a [`ToolbarPages`]: the back button, its items, then the
/// next button.
#[derive(Clone)]
struct PagedRow {
    page: usize,
    divider: ToolbarDivider,
    direction: TextDirection,
    report: ToolbarPagesReport,
    children: Vec<BoxedView>,
}

impl fmt::Debug for PagedRow {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PagedRow")
            .field("page", &self.page)
            .field("direction", &self.direction)
            .field("children", &self.children.len())
            .finish_non_exhaustive()
    }
}

impl View for PagedRow {
    fn create_element(self: std::rc::Rc<Self>) -> ElementKind {
        ElementKind::render_variable(self)
    }
}

impl flui_view::RenderView for PagedRow {
    type Protocol = BoxProtocol;
    type RenderObject = RenderToolbarPages;

    fn create_render_object(
        &self,
        _ctx: &flui_view::RenderObjectContext<'_>,
    ) -> Self::RenderObject {
        RenderToolbarPages::new(self.report.clone())
            .with_page(self.page)
            .with_divider(self.divider)
            .with_text_direction(self.direction)
    }

    fn update_render_object(
        &self,
        _ctx: &flui_view::RenderObjectContext<'_>,
        render_object: &mut Self::RenderObject,
    ) -> flui_rendering::RenderUpdateImpact {
        let mut impact = flui_rendering::RenderUpdateImpact::NONE;
        impact |= render_object.set_page(self.page);
        impact |= render_object.set_divider(self.divider);
        impact |= render_object.set_text_direction(self.direction);
        impact
    }

    fn has_children(&self) -> bool {
        !self.children.is_empty()
    }

    fn visit_child_views(&self, visitor: &mut dyn FnMut(&BoxedView)) {
        self.children.for_each(|_index, child| visitor(child));
    }
}
