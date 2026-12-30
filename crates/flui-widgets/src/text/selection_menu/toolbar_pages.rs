//! [`ToolbarPages`]: a toolbar's commands in pages of one row, stepped by a
//! back and a next button and by a swipe.

use std::cell::Cell;
use std::fmt;
use std::rc::Rc;
use std::time::Duration;

use flui_animation::{
    Animation, AnimationController, AnimationStatus, DrivenController, MotionPolicy, curves,
};
use flui_foundation::{CreationSite, Subscription, TextDirection};
use flui_interaction::pointer::HitTestBehavior;
use flui_objects::{RenderToolbarPages, ToolbarDivider, ToolbarPagesReport};
use flui_painting::styling::Color;
use flui_rendering::protocol::BoxProtocol;
use flui_semantics::SemanticsRole;
use flui_view::ViewSeq;
use flui_view::element::ElementKind;
use flui_view::environment::{MediaQuery, VsyncScope};
use flui_view::prelude::*;
use flui_view::{BoxedView, RebuildHandle, RebuildReason, View};

use crate::interaction::node::{ControlTap, InteractiveNode};
use crate::interaction::{DragSlot, ExcludeFocus, GestureDetector};
use crate::localization::{BoxedWidgetsLocalizations, Directionality};
use crate::{
    AnimatedSize, Center, ExcludeSemantics, FadeTransition, MotionBuilder, Padding, Semantics,
    Text, WidgetStatesController,
};

/// Which way a page button or a swipe of a [`ToolbarPages`] steps.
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
/// A horizontal fling over the toolbar steps too: the page follows the finger
/// out, so a fling toward the end of the row goes back and one toward its start
/// goes on. [`transition`](Self::transition) fades between the pages.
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
    transition: Duration,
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
            transition: Duration::ZERO,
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

    /// Fades a page out over `duration` when the toolbar steps, then the next
    /// page in over it while the toolbar runs to that page's width. A step made
    /// within the fade counts: two of them turn two pages. Zero, the default, or
    /// a user who asks for less motion turns the page at once.
    #[must_use]
    pub fn transition(mut self, duration: Duration) -> Self {
        self.transition = duration;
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
            .field("transition", &self.transition)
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
        let fade = AnimationController::builder(self.transition)
            .initial_value(1.0)
            .debug_label("ToolbarPages")
            .build_on(None);
        let pager = Rc::new(Pager {
            wanted: Cell::new(0),
            shown: Cell::new(0),
            fade: fade.controller().clone(),
            fades: Cell::new(false),
            report: ToolbarPagesReport::new(),
            handle: ctx.rebuild_handle(),
        });
        let turning = Rc::downgrade(&pager);
        let faded_out = fade.controller().listen_status(Rc::new(move |status| {
            if status == AnimationStatus::ReverseSettled
                && let Some(pager) = turning.upgrade()
            {
                pager.show_wanted();
            }
        }));
        ToolbarPagesState {
            pager,
            faded_out: Some(faded_out),
            fade,
            back: WidgetStatesController::default(),
            next: WidgetStatesController::default(),
        }
    }
}

/// The state of a [`ToolbarPages`]: the page it shows.
pub struct ToolbarPagesState {
    pager: Rc<Pager>,
    /// Hears the fade reach zero, where the page turns; `None` once disposed.
    faded_out: Option<Subscription>,
    /// The clock of the pager's fade.
    fade: DrivenController,
    /// The states of the back button.
    back: WidgetStatesController,
    /// The states of the next button.
    next: WidgetStatesController,
}

impl fmt::Debug for ToolbarPagesState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ToolbarPagesState")
            .field("wanted", &self.pager.wanted.get())
            .field("shown", &self.pager.shown.get())
            .field("report", &self.pager.report)
            .finish_non_exhaustive()
    }
}

/// The page a toolbar turns to, the one it lays out until its fade reaches
/// zero, and what its last layout showed: what a page button's tap and a swipe
/// reach.
struct Pager {
    wanted: Cell<usize>,
    shown: Cell<usize>,
    /// The opacity of the page: 1 at rest.
    fade: AnimationController,
    /// Whether a step fades, as the last build read it: the toolbar has a
    /// transition and the user did not ask for less motion.
    fades: Cell<bool>,
    report: ToolbarPagesReport,
    handle: RebuildHandle,
}

impl Pager {
    /// Turns to the page beside the wanted one, so two steps within one fade
    /// turn two pages. A step past the first or the last page does nothing:
    /// its button does not show, but a tap can arrive before the frame that
    /// hides it, and a swipe has no button.
    fn step(&self, step: ToolbarPageStep) {
        let Some(last) = (self.report.page_count()).and_then(|count| count.checked_sub(1)) else {
            return;
        };
        let from = self.wanted.get().min(last);
        let page = match step {
            ToolbarPageStep::Back => from.checked_sub(1),
            ToolbarPageStep::Next => Some(from + 1).filter(|&page| page <= last),
        };
        if let Some(page) = page {
            self.turn_to(page, last);
        }
    }

    /// Fades the shown page out toward `page`, or back in when it is `page`;
    /// `last` is the last page, which shows where a later one was asked for.
    fn turn_to(&self, page: usize, last: usize) {
        if !self.fades.get() {
            self.settle_on(page);
            self.handle.schedule(RebuildReason::StateChange);
            return;
        }
        self.wanted.set(page);
        let run = if page == self.shown.get().min(last) {
            self.fade.forward()
        } else {
            self.fade.reverse()
        };
        if run.is_err() {
            // A fade that cannot run still turns the page.
            self.show_wanted();
        }
    }

    /// Lays the wanted page out and fades it in.
    fn show_wanted(&self) {
        self.shown.set(self.wanted.get());
        self.handle.schedule(RebuildReason::StateChange);
        let _run = self.fade.forward();
    }

    /// Rests on `page` with no fade. The caller brings the build that shows it.
    fn settle_on(&self, page: usize) {
        self.wanted.set(page);
        self.shown.set(page);
        let _settled = self.fade.set_value(1.0);
    }
}

impl ViewState<ToolbarPages> for ToolbarPagesState {
    fn init_state(&mut self, ctx: &dyn LifecycleContext) {
        self.did_change_dependencies(ctx);
    }

    fn did_change_dependencies(&mut self, ctx: &dyn LifecycleContext) {
        if let Err(error) = self.fade.rebind(VsyncScope::maybe_of(ctx).as_ref()) {
            tracing::error!(%error, "ToolbarPages lost its frame registry");
        }
    }

    fn build(&self, view: &ToolbarPages, ctx: &dyn BuildContext) -> impl IntoView {
        let strings = BoxedWidgetsLocalizations::of(ctx);
        let fades =
            !view.transition.is_zero() && MediaQuery::motion_of(ctx) != Some(MotionPolicy::Reduce);
        self.pager.fades.set(fades);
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
        let direction = Directionality::maybe_of(ctx).unwrap_or(TextDirection::Ltr);
        let pager = Rc::clone(&self.pager);
        let row = GestureDetector::new()
            .gestures_offered_by("the back and next buttons of the row")
            .drag(DragSlot::horizontal().on_end(move |_ctx, details| {
                let velocity = details.fling_velocity().pixels_per_second.dx;
                if let Some(step) = swiped(velocity, direction) {
                    pager.step(step);
                }
            }))
            .child(PagedRow {
                page: self.pager.shown.get(),
                divider: view.divider,
                direction,
                report: self.pager.report.clone(),
                children,
            });
        let row = if fades {
            // The page stays in the semantics tree at zero opacity: it is
            // about to show, and assistive technology keeps its place.
            FadeTransition::new(Rc::new(self.pager.fade.clone()))
                .always_include_semantics(true)
                .child(
                    AnimatedSize::new()
                        .duration(view.transition)
                        .curve(curves::DECELERATE)
                        .child(row),
                )
                .boxed()
        } else {
            row.boxed()
        };
        // A toolbar never takes the focus, so a field keeps it and its input
        // session, and no item of another page can hold it.
        ExcludeFocus::new(row)
    }

    fn did_update_view(&mut self, old_view: &ToolbarPages, new_view: &ToolbarPages) {
        if old_view.transition != new_view.transition {
            self.pager.fade.set_duration(new_view.transition);
        }
        if old_view.items.len() != new_view.items.len() {
            self.pager.settle_on(0);
        }
    }

    fn dispose(&mut self) {
        drop(self.faded_out.take());
        self.fade.dispose();
    }
}

/// The step of a swipe that ends at `velocity` logical pixels a second along
/// x: the page follows the finger out, and the one beside it on that side comes
/// in. None for a swipe too slow to be a fling, whose velocity is zero.
fn swiped(velocity: f64, direction: TextDirection) -> Option<ToolbarPageStep> {
    let toward_end = match direction {
        TextDirection::Ltr => velocity,
        TextDirection::Rtl => -velocity,
    };
    if toward_end > 0.0 {
        Some(ToolbarPageStep::Back)
    } else if toward_end < 0.0 {
        Some(ToolbarPageStep::Next)
    } else {
        None
    }
}

/// A page button: `look`, heard as a button named `label`, stepping the
/// toolbar when chosen.
fn page_button(
    pager: &Rc<Pager>,
    step: ToolbarPageStep,
    states: &WidgetStatesController,
    label: &str,
    look: BoxedView,
) -> BoxedView {
    let pager = Rc::clone(pager);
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
