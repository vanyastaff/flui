//! [`PageView`] — a scrollable list that works page by page, plus its
//! [`PageController`].
//!
//! # Composition
//!
//! `PageView` composes a [`Scrollable`] with a [`PageSnap`] policy and a
//! [`PageController`] over a [`Viewport`] of a single
//! [`SliverFillViewport`]: one sliver whose children each fill a
//! `viewport_fraction`-sized page, over a plain eager child list (see
//! [`PageView`]'s own docs). Pages narrower than the viewport sit inside a
//! [`SliverFractionalPadding`] of half what a page leaves of the viewport at
//! each end, so the first and the last page rest centred
//! ([`PageView::pad_ends`]). A drag along the axis, a press on a moving
//! pager and an assistive scroll all settle on a page through the policy.
//!
//! # Alternatives
//!
//! A swipe is a path: the constructor takes the pager's
//! [`GestureAlternatives`] (ADR-0216). Commands that name [`PageIntent`] are
//! answered by the pager, by turning one page; a pager whose owner keeps the
//! selection (a tab view) names an intent of its own and answers it above the
//! pager. The alternatives make the pager a row of focus traversal with one
//! custom action per command for assistive technology, the commands' keys
//! while focus is in the row, and a path for one pointer, so a finger, a
//! mouse, a dwell or a switch device turns a page without a swipe: a control
//! per command, or the companion widget (page dots, a tab bar, Previous and
//! Next buttons) that already draws them.
//!
//! # Keys
//!
//! While the pager holds the focus ([`PageView::autofocus`], or a drag on
//! it), an arrow along the axis turns one page (following the
//! reading direction on a horizontal axis), PageDown/PageUp and
//! Space/Shift+Space turn one page in reading order on either axis, and
//! Home/End go to the first and last page. A key that cannot move the pager
//! bubbles to the enclosing scrollable.
//!
//! # Deferred / not modelled (v1)
//!
//! - **Eager children.** `SliverFillViewport` (`flui-widgets`) has no lazy
//!   child delegate yet — every page attaches up front, with no on-demand
//!   construction.
//! - **`on_page_changed` is listener-based and runs after the frame.** The
//!   controller's listener records a change when
//!   `round(page)` moves; the callback runs on the local post-frame lane with
//!   the `EventContext` its writes need, one frame after the change, every recorded
//!   page in order (ADR-0086; `ARCHITECTURE.md`, "`PageView` reports page changes
//!   after the frame, in order").
//! - **Non-snapping mode, `reverse`, implicit scrolling, page
//!   storage restoration, and `viewport_fraction > 1.0` centering** are not
//!   modeled — [`PageSnap`] is always applied (page snapping is the
//!   only supported mode) and [`DimensionChangePolicy::KeepFractionalPage`]
//!   already documents the `viewport_fraction > 1.0` gap it inherits.
//!   [`PageView::cache_extent`]'s default keeps no neighbouring pages laid out,
//!   the same as with implicit scrolling off — see that method's docs.
//! - **`PageController::animate_to_page`/`next_page`/`previous_page`**
//!   (ADR-0037) run as [`ScrollController::animate_to`] does; see that
//!   type's module docs for the "no `Future`" limitation this inherits, and
//!   [`PageController::next_page`]/[`PageController::previous_page`]'s own
//!   docs for end-of-range behavior.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::{Rc, Weak};
use std::time::Duration;

use flui_animation::{SharedCurve, curves};
use flui_foundation::CreationSite;
use flui_foundation::geometry::Axis;
use flui_foundation::{ChangeNotifier, Listenable, MutatedDuringBuild};
use flui_platform::input::capabilities::PointerKindSet;
use flui_rendering::view::{CacheExtentStyle, DimensionChangePolicy, ScrollPosition};
use flui_scheduler::PostFrameHandle;
use flui_view::ViewSeq;
use flui_view::prelude::StatefulView;
use flui_view::{
    BoxedView, BuildContext, EventContext, EventOutcome, IntoView, LifecycleContext, RebuildHandle,
    RebuildReason, ViewExt, ViewState, WriterSource,
};

use crate::localization::{
    BoxedWidgetsLocalizations, DefaultWidgetsLocalizations, WidgetsLocalizations,
    axis_direction_from_axis_reverse_and_directionality,
};
use crate::scroll::ScrollView;
use crate::scroll::scroll_owner::SharedSnapPolicy;
use crate::scroll::{
    PageSnap, ScrollController, ScrollMetrics, Scrollable, SliverFillViewport,
    SliverFractionalPadding, Viewport, ViewportFraction,
};
use crate::{Action, ActionOutcome, Actions, GestureAlternatives, Intent};
use flui_view::environment::MediaQuery;
use flui_view::handler::{ValueCallback, value_callback};

// ============================================================================
// PageController
// ============================================================================

/// Controls which page is visible in a [`PageView`].
///
/// `initial_page` and `viewport_fraction` are fixed at construction rather than
/// mutable builder fields; retargeting either afterwards is not supported.
#[derive(Clone, Debug)]
pub struct PageController {
    scroll: ScrollController,
    initial_page: usize,
    viewport_fraction: ViewportFraction,
    /// The page count of the [`PageView`] attached to this controller, while
    /// it is attached. Shared by every clone.
    attached_pages: Rc<AttachedPageCount>,
}

/// How many pages a [`PageView`] has, and whether it is padded at its ends, which tells where its
/// last pages rest.
#[derive(Clone, Copy, Debug)]
struct Pages {
    count: usize,
    pad_ends: bool,
}

impl Pages {
    fn of(view: &PageView) -> Self {
        Self {
            count: view.children.len(),
            pad_ends: view.pad_ends,
        }
    }

    /// The end of the range, in pages of `fraction` of the viewport: zero where nothing scrolls.
    fn end(self, fraction: f64) -> f64 {
        let beside = if self.pad_ends { 1.0 } else { 1.0 / fraction };
        (self.count as f64 - beside.max(1.0)).max(0.0)
    }

    /// Whether `page` rests at the end of a range that scrolls: what [`ScrollMetrics::at_the_end`]
    /// says of an offset, for a viewport that has no length.
    fn rests_at_the_end(self, page: f64, fraction: f64) -> bool {
        let end = self.end(fraction);
        end > 1e-9 && page >= end - 1e-9
    }

    /// The page a pager asked for `page` shows: the last one at the end of its range.
    fn shown(self, page: f64, fraction: f64) -> f64 {
        if self.rests_at_the_end(page, fraction) {
            self.count as f64 - 1.0
        } else {
            page.min(self.end(fraction))
        }
    }
}

/// The page count of the [`PageView`] a [`PageController`] drives.
///
/// The cell is the pager's own: the pager writes it as it takes a view, and the slot
/// only lends it to [`PageController::page`] while the pager holds the
/// [`PageCountAttachment`] that put it there. A later pager that takes the
/// controller replaces it; the pager that lets go of the controller (a swap
/// or its disposal) empties the slot only if it still holds its own cell.
#[derive(Debug, Default)]
struct AttachedPageCount(RefCell<Option<Rc<Cell<Pages>>>>);

/// A pager's hold on its controller's [`AttachedPageCount`]: dropping it
/// detaches the pager's count, unless another pager has attached since.
struct PageCountAttachment {
    slot: Rc<AttachedPageCount>,
    count: Rc<Cell<Pages>>,
}

impl Drop for PageCountAttachment {
    fn drop(&mut self) {
        let mut slot = self.slot.0.borrow_mut();
        if slot
            .as_ref()
            .is_some_and(|held| Rc::ptr_eq(held, &self.count))
        {
            *slot = None;
        }
    }
}

impl Default for PageController {
    #[track_caller]
    fn default() -> Self {
        Self::new()
    }
}

impl PageController {
    /// A controller starting at page `0`, each page as long as the viewport.
    #[must_use]
    pub fn new() -> Self {
        Self::with_params(0, ViewportFraction::FULL)
    }

    /// A controller starting at `initial_page`, with pages occupying
    /// `viewport_fraction` of the viewport.
    #[must_use]
    pub fn with_params(initial_page: usize, viewport_fraction: ViewportFraction) -> Self {
        let scroll = ScrollController::new();
        scroll
            .position()
            .set_dimension_policy(DimensionChangePolicy::KeepFractionalPage {
                viewport_fraction: viewport_fraction.get(),
                initial_page: Some(initial_page as f64),
            });
        Self {
            scroll,
            initial_page,
            viewport_fraction,
            attached_pages: Rc::<AttachedPageCount>::default(),
        }
    }

    /// The pages of the attached [`PageView`], or `None` while no pager is attached.
    fn pages(&self) -> Option<Pages> {
        self.attached_pages
            .0
            .borrow()
            .as_ref()
            .map(|pages| pages.get())
    }

    /// Their number.
    fn page_count(&self) -> Option<usize> {
        self.pages().map(|pages| pages.count)
    }

    /// Whether the pager scrolls at all: narrow pages without padding can all be in sight at once.
    fn has_way(&self) -> bool {
        self.pages()
            .is_none_or(|pages| pages.end(self.viewport_fraction()) > 1e-9)
    }

    /// Whether a pager squeezed to nothing rests at its end on `page` once it has room.
    fn rests_at_the_end_once_open(&self, page: f64) -> bool {
        self.scroll.position().cached_page().is_some()
            && self
                .pages()
                .is_some_and(|pages| pages.rests_at_the_end(page, self.viewport_fraction()))
    }

    /// Lends `count`, a pager's own page count, to this controller until the
    /// returned attachment is dropped.
    fn attach_page_count(&self, count: &Rc<Cell<Pages>>) -> PageCountAttachment {
        *self.attached_pages.0.borrow_mut() = Some(Rc::clone(count));
        PageCountAttachment {
            slot: Rc::clone(&self.attached_pages),
            count: Rc::clone(count),
        }
    }

    /// The page shown when the controlled [`PageView`] is first laid out.
    #[must_use]
    pub fn initial_page(&self) -> usize {
        self.initial_page
    }

    /// The fraction of the viewport each page occupies.
    #[must_use]
    pub fn viewport_fraction(&self) -> f64 {
        self.viewport_fraction.get()
    }

    /// The current fractional page, or `None` before the controlled
    /// [`PageView`] has completed its first layout.
    ///
    /// Consults [`ScrollPosition::cached_page`] first (the collapsed-viewport
    /// case — a page tracked while the viewport reads `0.0`, which
    /// `pixels / viewport_dimension` could never recover), falling back to
    /// the guarded [`ScrollMetrics::page`] formula — not the internal
    /// recompute `apply_viewport_dimension` drives — only when not collapsed.
    /// A `ScrollPosition` always "has pixels", so
    /// [`ScrollPosition::has_applied_viewport_dimension`] is the "not yet
    /// answerable" signal.
    ///
    /// At the maximum scroll extent of a pager that scrolls, the page is the
    /// last page of the [`PageView`] attached to this controller, also where
    /// pages narrower than the viewport and not padded at the ends
    /// ([`PageView::pad_ends`]) leave that extent short of the last page's
    /// offset. With no pager attached, the page is the scroll offset in
    /// pages.
    #[must_use]
    pub fn page(&self) -> Option<f64> {
        let position = self.scroll.position();
        if !position.has_applied_viewport_dimension() {
            return None;
        }
        if let Some(cached) = position.cached_page() {
            // A turn or a jump while it is collapsed can name a page past the last, and the end of
            // an unpadded range is short of the last page's offset.
            let fraction = self.viewport_fraction();
            return Some(
                self.pages()
                    .map_or(cached, |pages| pages.shown(cached, fraction)),
            );
        }
        let metrics = ScrollMetrics::from(&position);
        Some(current_page(
            &metrics,
            self.viewport_fraction(),
            self.page_count(),
        ))
    }

    /// Jumps to `page` without animation.
    ///
    /// Three cases:
    /// - **Currently collapsed** (a real dimension was established at least
    ///   once, but the viewport currently reads `0.0`) — overwrites the
    ///   cached page directly, so a page jump requested while temporarily
    ///   hidden takes effect the moment the viewport regains a real dimension.
    /// - **Never established** — updates the pending startup page, same as
    ///   before any layout has run.
    /// - **Real, established dimension** — jumps through
    ///   [`ScrollController::jump_to`]: a programmatic step of the pager's
    ///   chain that stops the run driving it, clamped to the extents, and
    ///   refused, like [`animate_to_page`](Self::animate_to_page), while the
    ///   pager's runtime builds.
    ///
    /// # Errors
    ///
    /// [`MutatedDuringBuild`] while the pager's UI runtime is building: the
    /// position does not move (ADR-0074 §5.2).
    pub fn jump_to_page(&self, page: usize) -> Result<(), MutatedDuringBuild> {
        let page_f = page as f64;
        let position = self.scroll.position();
        if self.scroll.take_page_while_collapsed(page_f)? {
            return Ok(());
        }
        if position.has_applied_viewport_dimension() {
            let metrics = ScrollMetrics::from(&position);
            let pixels = metrics.pixels_from_page(self.viewport_fraction(), page_f);
            self.scroll.jump_to(pixels)
        } else {
            position.set_dimension_policy(DimensionChangePolicy::KeepFractionalPage {
                viewport_fraction: self.viewport_fraction(),
                initial_page: Some(page_f),
            });
            Ok(())
        }
    }

    /// Animates to `page` over `duration`, easing through `curve` — page →
    /// pixels via the guarded [`ScrollMetrics::pixels_from_page`] formula,
    /// then runs as [`ScrollController::animate_to`] does.
    ///
    /// The same three cases as [`jump_to_page`](Self::jump_to_page): a page requested while the
    /// viewport is collapsed just overwrites the cached page (there is no
    /// viewport for an animation to visibly run in), one requested before any
    /// layout has committed a real dimension updates the pending startup
    /// page, and only a real, established dimension actually starts a run.
    ///
    /// A page past the last one is where the pager would go if it had it: the run ends at the end of the
    /// range, on the last page, and on `page` itself where that many pages come before it is over.
    ///
    /// # Errors
    ///
    /// [`MutatedDuringBuild`] while the pager's UI runtime is building: the
    /// position does not move (ADR-0074 §5.2).
    pub fn animate_to_page(
        &self,
        page: usize,
        duration: Duration,
        curve: SharedCurve,
    ) -> Result<(), MutatedDuringBuild> {
        let page_f = page as f64;
        let position = self.scroll.position();
        if self.scroll.take_page_while_collapsed(page_f)? {
            return Ok(());
        }
        if position.has_applied_viewport_dimension() {
            let metrics = ScrollMetrics::from(&position);
            // The page's own offset, which an unpadded pager may be short of until it has more pages.
            let pixels = metrics.pixels_from_page(self.viewport_fraction(), page_f);
            self.scroll.animate_toward(pixels, duration, curve)
        } else {
            position.set_dimension_policy(DimensionChangePolicy::KeepFractionalPage {
                viewport_fraction: self.viewport_fraction(),
                initial_page: Some(page_f),
            });
            Ok(())
        }
    }

    /// Animates forward one page, from the page the pager is on its way to
    /// or, at rest, from the one it shows: two calls in a row turn two pages.
    /// A no-op before the first layout, when there is no page to turn from
    /// yet.
    ///
    /// From the last page there is none, so the pager stays.
    ///
    /// # Errors
    ///
    /// As [`animate_to_page`](Self::animate_to_page).
    pub fn next_page(
        &self,
        duration: Duration,
        curve: SharedCurve,
    ) -> Result<(), MutatedDuringBuild> {
        let Some(page) = self.heading_page(self.page_count()) else {
            return Ok(());
        };
        let next = (page.round() + 1.0).max(0.0) as usize;
        let last = self
            .page_count()
            .map_or(next, |count| count.saturating_sub(1));
        self.animate_to_page(next.min(last), duration, curve)
    }

    /// Animates backward one page, from the page the pager is on its way to
    /// or, at rest, from the one it shows, saturating at page `0`. From the
    /// end of an unpadded pager's range it skips the pages whose offset is
    /// that same end, as [`PageIntent::Previous`] does, so the turn moves the
    /// pager. A no-op before the first layout.
    ///
    /// # Errors
    ///
    /// As [`animate_to_page`](Self::animate_to_page).
    pub fn previous_page(
        &self,
        duration: Duration,
        curve: SharedCurve,
    ) -> Result<(), MutatedDuringBuild> {
        if self.page().is_none() {
            return Ok(());
        }
        let pages = self.page_count().unwrap_or(0);
        let page = turn_target(self, pages, PageIntent::Previous).unwrap_or(0);
        self.animate_to_page(page, duration, curve)
    }

    /// The fractional page the pager is on its way to: where a turn under way
    /// ends, or else [`page`](Self::page).
    fn heading_page(&self, page_count: Option<usize>) -> Option<f64> {
        let position = self.scroll.position();
        if !position.has_applied_viewport_dimension() || position.cached_page().is_some() {
            return self.page();
        }
        let mut metrics = ScrollMetrics::from(&position);
        metrics.pixels = self.scroll.heading();
        Some(current_page(&metrics, self.viewport_fraction(), page_count))
    }

    /// Turns to `page` as a tap, a key or an assistive action does: over
    /// [`TURN`], or at once under reduced motion.
    pub(super) fn turn_to(&self, page: usize, reduced_motion: bool) -> ActionOutcome {
        let turned = if reduced_motion {
            self.jump_to_page(page)
        } else {
            self.animate_to_page(page, TURN, SharedCurve::new(curves::EASE_IN_OUT))
        };
        ActionOutcome::performed_if(turned.is_ok())
    }

    /// The shared [`ScrollPosition`] backing this controller.
    #[must_use]
    pub fn position(&self) -> ScrollPosition {
        self.scroll.position()
    }

    /// The underlying [`ScrollController`], for wiring into a [`Scrollable`].
    #[must_use]
    pub fn scroll_controller(&self) -> ScrollController {
        self.scroll.clone()
    }

    /// An `Rc<dyn Listenable>` sharing this controller's position channel.
    #[must_use]
    pub fn listenable(&self) -> std::rc::Rc<dyn Listenable> {
        self.scroll.listenable()
    }
}

// ============================================================================
// PageIntent
// ============================================================================

/// How long a [`PageIntent`]'s page turn takes.
const TURN: Duration = Duration::from_millis(300);

/// Turn the enclosing [`PageView`] one page, in page order (the reading
/// order on a horizontal axis).
///
/// The pager answers it for everything inside it: the commands of its
/// [`GestureAlternatives`] name it. A turn animates over 300 ms, and lands at
/// once under reduced motion. A second turn during the first goes on from the
/// page the first one goes to. What can be turned to follows the page showing: at the first or the last page
/// the turn past it is not performed, and a turn off that page can be turned back once the next page shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[expect(
    clippy::exhaustive_enums,
    reason = "a turn goes to the next or the previous page"
)]
pub enum PageIntent {
    /// Show the page after the current one.
    Next,
    /// Show the page before the current one.
    Previous,
}

impl Intent for PageIntent {}

/// Answers [`PageIntent`] for everything inside a [`PageView`], among the
/// pages its `pages` cell counts.
struct PageAction {
    controller: PageController,
    /// The pager's own pages.
    pages: Rc<Cell<Pages>>,
    /// Under reduced motion a turn lands at once.
    reduced_motion: bool,
    /// Whether a turn back and one on are offered, as the pager last said: what the semantics
    /// layer describes again on `turns_change` alone must not answer differently before it.
    offered_turns: Rc<Cell<(bool, bool)>>,
    /// Notified when a turn becomes possible or stops being, which the
    /// controller's position changes without a rebuild.
    turns_change: ChangeNotifier,
}

/// The fractional page at `metrics` among `page_count` pages, each
/// `viewport_fraction` of the viewport: [`ScrollMetrics::page`], and at least
/// the last page at the end of the range ([`ScrollMetrics::at_the_end`]).
///
/// Unpadded pages narrower than the viewport end their scroll range before
/// the last page's offset (Flutter #115755). Every page whose offset lies
/// at that end, or within half a logical pixel of it, shares the end with
/// the last page: a jump to it rests there, where the current page is the
/// last. A range no longer than half a logical pixel has no end, so its
/// first page stays the current one.
fn current_page(metrics: &ScrollMetrics, viewport_fraction: f64, page_count: Option<usize>) -> f64 {
    let page = metrics.page(viewport_fraction);
    match page_count.and_then(|count| count.checked_sub(1)) {
        Some(last) if metrics.at_the_end(metrics.pixels) => page.max(last as f64),
        _ => page,
    }
}

/// The page `intent` turns to among `pages` from the one `controller` is on its way to or shows,
/// if there is one.
///
/// A turn back from the end of the range skips the pages at that end
/// ([`ScrollMetrics::at_the_end`]),
/// which share the end's offset with the last page: turning to one would not
/// move the pager.
pub(super) fn turn_target(
    controller: &PageController,
    pages: usize,
    intent: PageIntent,
) -> Option<usize> {
    page_beside(
        controller,
        controller.heading_page(Some(pages))?,
        pages,
        intent,
    )
}

/// The page `intent` turns to among `pages` from `current`, if there is one.
fn page_beside(
    controller: &PageController,
    current: f64,
    pages: usize,
    intent: PageIntent,
) -> Option<usize> {
    let current = current.round();
    if !current.is_finite() {
        return None;
    }
    let current = current.max(0.0) as usize;
    match intent {
        PageIntent::Next => current
            .checked_add(1)
            .filter(|page| *page < pages && controller.has_way()),
        PageIntent::Previous => {
            let mut target = current.checked_sub(1)?;
            let metrics = ScrollMetrics::from(&controller.position());
            let fraction = controller.viewport_fraction();
            while target > 0
                && (metrics.at_the_end(metrics.pixels_from_page(fraction, target as f64))
                    || controller.rests_at_the_end_once_open(target as f64))
            {
                target -= 1;
            }
            Some(target)
        }
    }
}

/// Whether `intent` leads on from the page `controller` shows among `pages`. What is offered follows the
/// page shown, which changes only as the position notifies, and not the page a turn goes to: a turn
/// that is stopped before it moved tells nobody.
fn is_offered(controller: &PageController, pages: usize, intent: PageIntent) -> bool {
    controller
        .page()
        .and_then(|shown| page_beside(controller, shown, pages, intent))
        .is_some()
}

/// Whether a turn to the previous page, and to the next, is offered.
fn possible_turns(controller: &PageController, pages: usize) -> (bool, bool) {
    (
        is_offered(controller, pages, PageIntent::Previous),
        is_offered(controller, pages, PageIntent::Next),
    )
}

impl PageAction {
    /// The page `intent` turns to, if there is one: [`turn_target`].
    fn target(&self, intent: PageIntent) -> Option<usize> {
        turn_target(&self.controller, self.pages.get().count, intent)
    }
}

impl Action<PageIntent> for PageAction {
    /// Past either end of the pages, by the page showing, the intent is not enabled, so a key there bubbles on
    /// and assistive technology is not offered the turn.
    fn is_enabled(&self, intent: &PageIntent) -> bool {
        let (back, on) = self.offered_turns.get();
        match intent {
            PageIntent::Previous => back,
            PageIntent::Next => on,
        }
    }

    fn enablement_changes(&self) -> Option<ChangeNotifier> {
        Some(self.turns_change.clone())
    }

    fn invoke(&self, _ctx: &mut EventContext<'_>, intent: &PageIntent) -> ActionOutcome {
        let Some(page) = self.target(*intent) else {
            return ActionOutcome::NotPerformed;
        };
        self.controller.turn_to(page, self.reduced_motion)
    }
}

// ============================================================================
// PageView (configuration)
// ============================================================================

/// A callback fired when the displayed page changes: the dispatch's
/// `EventContext` and the new page (ADR-0086).
type OnPageChanged = ValueCallback<usize>;

/// A scrollable list that works page by page.
///
/// Each child fills [`PageController::viewport_fraction`] of the viewport
/// along [`PageView::scroll_direction`]. `PageView` is pure composition over
/// [`Scrollable`] with a [`PageSnap`] policy + [`Viewport`] +
/// [`SliverFillViewport`], in a [`SliverFractionalPadding`] that centres the
/// end pages ([`PageView::pad_ends`]). A horizontal
/// `scroll_direction` resolves its `AxisDirection` from the ambient
/// [`Directionality`](crate::Directionality) (`RightToLeft` under an RTL
/// ancestor); the vertical axis never consults it.
///
/// See the module docs for the v1 limits (eager children, listener-based
/// `on_page_changed` delivered after the frame, no non-snapping mode or
/// `reverse`).
///
/// ```rust
/// use flui_widgets::{
///     Alternative, ControlSpec, GestureAlternatives, GestureCommand, PageIntent, PageView,
///     SizedBox, Text,
/// };
///
/// let alternatives = GestureAlternatives::try_new(Alternative::VisibleControl(
///     ControlSpec::new(
///         GestureCommand::new("Previous page", PageIntent::Previous),
///         Text::new("<"),
///     )
///     .control(GestureCommand::new("Next page", PageIntent::Next), Text::new(">")),
/// ))
/// .expect("two distinct labels");
/// let pager = PageView::new(
///     alternatives,
///     vec![SizedBox::expand(), SizedBox::expand(), SizedBox::expand()],
/// );
/// ```
#[derive(Clone, StatefulView)]
pub struct PageView {
    /// `None` when the caller never called [`PageView::controller`] — in
    /// that case [`PageViewState`] owns a default [`PageController`] created
    /// once in `create_state` and kept across rebuilds (see
    /// [`PageView::controller`]'s docs for why this can't just default-clone
    /// a fresh one on every build).
    controller: Option<PageController>,
    scroll_direction: Axis,
    on_page_changed: Option<OnPageChanged>,
    cache_extent: Option<(f64, CacheExtentStyle)>,
    allowed_devices: Option<PointerKindSet>,
    autofocus: bool,
    pad_ends: bool,
    children: Vec<BoxedView>,
    alternatives: GestureAlternatives,
    #[view(site)]
    site: CreationSite,
}

impl PageView {
    /// A horizontally-scrolling page view over `children`, its pages turned
    /// without a swipe through `alternatives`, whose commands name
    /// [`PageIntent`] or an intent the surroundings answer. By default [`PageView::cache_extent`] keeps no
    /// neighbouring pages laid out.
    #[track_caller]
    pub fn new(alternatives: GestureAlternatives, children: impl ViewSeq) -> Self {
        Self {
            alternatives,
            controller: None,
            scroll_direction: Axis::Horizontal,
            on_page_changed: None,
            cache_extent: Some((0.0, CacheExtentStyle::Viewport)),
            allowed_devices: None,
            autofocus: false,
            pad_ends: true,
            children: super::sliver_list::wrap_in_repaint_boundaries(children.into_boxed_vec()),
            site: CreationSite::here(),
        }
    }

    /// Attach a [`PageController`] (position + page navigation). Multiple
    /// clones of the same controller share state.
    ///
    /// Omitting this entirely (the default) is NOT the same as calling it
    /// with a fresh [`PageController::new`] on every rebuild: `PageViewState`
    /// creates its own default controller exactly once (`create_state`) and
    /// keeps it — and the current page it's tracking — alive across rebuilds
    /// that don't pass an explicit controller. The default is only
    /// re-evaluated when the supplied controller itself changes, never
    /// unconditionally on every `build`.
    #[must_use]
    pub fn controller(mut self, controller: PageController) -> Self {
        self.controller = Some(controller);
        self
    }

    /// The scroll axis (default [`Axis::Horizontal`]).
    #[must_use]
    pub fn scroll_direction(mut self, axis: Axis) -> Self {
        self.scroll_direction = axis;
        self
    }

    /// Called whenever the page in the center of the viewport changes —
    /// when `round(page)` differs from the last reported page.
    ///
    /// The callback receives an `EventContext` and may write signals. It runs
    /// after the frame that next rebuilds this page view, never inside a
    /// build, with every recorded page delivered in order. A change observed
    /// during build or input (a drag, `jump_to_page`) is delivered after that
    /// same frame; one observed during layout (a viewport resize) is
    /// delivered after the following frame. See the module docs for why the
    /// report is not synchronous.
    #[must_use]
    #[track_caller]
    pub fn on_page_changed<F, R>(mut self, callback: F) -> Self
    where
        F: Fn(&mut EventContext<'_>, usize) -> R + 'static,
        R: EventOutcome,
    {
        self.on_page_changed = Some(value_callback(callback));
        self
    }

    /// Admit only drags and presses of these pointer kinds (default: what
    /// the [`ScrollBehavior`](crate::ScrollBehavior) answers).
    /// See [`Scrollable::allowed_devices`].
    #[must_use]
    pub fn allowed_devices(mut self, devices: PointerKindSet) -> Self {
        self.allowed_devices = Some(devices);
        self
    }

    /// Take the keyboard focus when mounted, so the page keys work without a
    /// click first (default `false`). See the module docs for the keys.
    #[must_use]
    pub fn autofocus(mut self, autofocus: bool) -> Self {
        self.autofocus = autofocus;
        self
    }

    /// Pad both ends of the pages by half of what a page leaves of the
    /// viewport, so that the first and the last page rest centred (default
    /// `true`). Pages as long as the viewport or longer are not padded.
    ///
    /// Without the padding the first page rests at the leading edge and the
    /// scroll range ends where the last page meets the trailing edge, which
    /// for pages narrower than the viewport is short of the last page's own
    /// offset; [`PageController::page`] reports the last page there, a
    /// release at rest there stays, and a turn or a jump past that extent
    /// stops at it. The pages before the last whose offset lies past that
    /// extent, at it or within half a logical pixel of it share the end with
    /// the last page: the pager never rests on one of them, and a turn back
    /// from the end skips them. That takes a viewport fraction of 0.5 or
    /// below, or one just above 0.5 where twice the fraction less one, times
    /// the viewport, is within half a logical pixel.
    #[must_use]
    pub fn pad_ends(mut self, pad_ends: bool) -> Self {
        self.pad_ends = pad_ends;
        self
    }

    /// Set how far beyond the visible page(s) to keep neighboring pages laid
    /// out and painted ([`Viewport::cache_extent`] passthrough).
    ///
    /// Defaults to `(0.0, CacheExtentStyle::Viewport)`: no neighbouring pages
    /// (implicit scrolling is not modelled). `Viewport`'s own render-object
    /// default (250px, `Pixel` style — `RenderViewport`'s general-purpose
    /// default, unrelated to `PageView`) would otherwise silently keep
    /// neighboring pages laid out and painted.
    #[must_use]
    pub fn cache_extent(mut self, cache_extent: f64, style: CacheExtentStyle) -> Self {
        self.cache_extent = Some((cache_extent, style));
        self
    }
}

impl std::fmt::Debug for PageView {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PageView")
            .field("controller", &self.controller)
            .field("scroll_direction", &self.scroll_direction)
            .field("has_on_page_changed", &self.on_page_changed.is_some())
            .field("cache_extent", &self.cache_extent)
            .field("allowed_devices", &self.allowed_devices)
            .field("pad_ends", &self.pad_ends)
            .field("children", &self.children.len())
            .field("alternatives", &self.alternatives)
            .finish_non_exhaustive()
    }
}

// ============================================================================
// State
// ============================================================================

/// Persistent state for [`PageView`].
///
/// Owns the default [`PageController`] when the view config carries none
/// (kept alive, current-page-and-all, across every rebuild that doesn't pass
/// an explicit one — see [`PageView::controller`]), and the `round(page)`-
/// change listener registered on the controller's position in
/// [`init_state`](ViewState::init_state) / re-registered on a controller swap
/// in [`did_update_view`](ViewState::did_update_view), removed in
/// [`dispose`](ViewState::dispose).
pub struct PageViewState {
    controller: PageController,
    /// The page policy for `controller`'s fraction. One `Rc` for the life of
    /// the controller: the scroll owner compares policies by identity, so a
    /// fresh one per build would replace the owner (and end its run) on every
    /// rebuild.
    snap: SharedSnapPolicy,
    /// Shared, mutable slot for the current callback. `did_update_view`
    /// writes it on every rebuild; delivery reads it when the post-frame
    /// callback runs, so a page recorded before a rebuild reaches the
    /// callback that rebuild installed.
    on_page_changed: Rc<RefCell<Option<OnPageChanged>>>,
    /// Whether a callback is installed. Read by the controller's
    /// listener, which shares only this flag and not the callback slot, so a page view
    /// nobody listens to records nothing and schedules no rebuild.
    has_callback: Rc<Cell<bool>>,
    /// Pages the listener recorded and `build` has not yet handed to the
    /// post-frame lane, oldest first. One entry per change, so FIFO order
    /// and multiplicity survive a frame that observes several.
    pending_pages: Rc<RefCell<VecDeque<usize>>>,
    /// The listener schedules the draining rebuild through it.
    rebuild: RebuildHandle,
    /// Recorded pages are delivered through it; `None` where the host has no
    /// post-frame lane.
    post_frame: Option<PostFrameHandle>,
    /// Owner-local delivery target. Queued post-frame callbacks hold only a
    /// [`Weak`] to it, so the lane cannot keep this state's callback or
    /// writer alive past teardown.
    delivery: Rc<PageChangeDelivery>,
    last_reported_page: Rc<Cell<i64>>,
    /// The listener's own subscription: its withdrawal carries its own
    /// channel, so a controller swap cannot detach somebody else's
    /// registration (the shape `AnimatedBehavior::on_view_updated`
    /// (`crates/flui-view/src/element/behavior.rs`) uses for a
    /// `Listenable` swap).
    page_listener: Option<flui_foundation::Subscription>,
    /// What the page action tells the semantics layer when a turn becomes
    /// possible or stops being: its enablement follows the controller's
    /// position, which changes with no rebuild.
    turns_change: ChangeNotifier,
    /// The pages of the view, written as a view is taken and as it is built. The
    /// listener and the page action read it, and the controller reads it
    /// through `page_count_attachment` while this pager is attached.
    page_count: Rc<Cell<Pages>>,
    /// This pager's count lent to its controller, held for as long as the
    /// listener is registered on that controller.
    page_count_attachment: Option<PageCountAttachment>,
    /// Which turns the listener last found possible among this pager's
    /// pages, so it notifies only when that pair flips.
    offered_turns: Rc<Cell<(bool, bool)>>,
}

impl std::fmt::Debug for PageViewState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PageViewState")
            .field("controller", &self.controller)
            .field("has_on_page_changed", &self.has_callback.get())
            .field("last_reported_page", &self.last_reported_page.get())
            .finish_non_exhaustive()
    }
}

/// The owner-local resources that deliver one recorded page change.
///
/// The state owns the only strong reference; a post-frame callback holds a
/// [`Weak`] one. `finalize_tree` drops an unmounted state before the frame's
/// post-frame lane runs, so a page view unmounted after `build` queued a page
/// fails the upgrade: it delivers nothing, and its callback's captures are
/// released with the state rather than by the lane.
struct PageChangeDelivery {
    callback: Rc<RefCell<Option<OnPageChanged>>>,
    writer: WriterSource,
}

impl PageChangeDelivery {
    fn deliver(&self, page: usize) {
        // Cloned out: the borrow ends before the callback runs, so a callback
        // that rebuilds this page view cannot collide with it.
        let callback = self.callback.borrow().clone();
        if let Some(callback) = callback {
            self.writer.write(|ctx| callback(ctx, page));
        }
    }
}

impl PageViewState {
    /// Hand every page the listener recorded since the last `build` to the
    /// local post-frame lane, one lane entry per page. Called at the top of
    /// `build`, which is where the recording listener's rebuild lands.
    ///
    /// One entry per page, not one for the batch: a callback that panics
    /// takes only its own entry with it, and the pages after it still run
    /// in order. A context with no local post-frame lane, or a closed one,
    /// has no moment after the frame to offer; running the callback here
    /// would run it inside `build`, where its writes are refused, so the
    /// pages are dropped with a warning instead.
    fn drain_page_changes(&self) {
        let mut pending = std::mem::take(&mut *self.pending_pages.borrow_mut());
        if pending.is_empty() {
            return;
        }
        let Some(handle) = self.post_frame.as_ref() else {
            tracing::warn!(
                count = pending.len(),
                "PageView: dropping page changes — the context has no local post-frame \
                 lane, and running on_page_changed now would run it inside build"
            );
            return;
        };
        let delivery = &self.delivery;
        while let Some(page) = pending.pop_front() {
            let delivery: Weak<PageChangeDelivery> = Rc::downgrade(delivery);
            if let Err(error) = handle.schedule(move |_timing| {
                if let Some(delivery) = delivery.upgrade() {
                    delivery.deliver(page);
                }
            }) {
                tracing::warn!(
                    ?error,
                    dropped = pending.len() + 1,
                    "PageView: dropping page changes — the owning lane is gone"
                );
                break;
            }
        }
    }

    /// Follows the controller of `view` instead of the one before.
    fn follow_controller(&mut self, view: &PageView) {
        // No explicit controller in this build: keep the state-owned
        // default (and its live subscription) across the rebuild; see
        // `PageView::controller`'s docs for why this must NOT unconditionally
        // adopt a fresh default every build.
        let Some(new_controller) = &view.controller else {
            return;
        };

        // Detect an actual controller SWAP by listenable identity, which mirrors
        // `AnimatedBehavior::on_view_updated`'s `Rc::ptr_eq` guard
        // (`crates/flui-view/src/element/behavior.rs`): a rebuild that hands
        // back the SAME controller (by far the common case when one IS
        // explicitly supplied) must not tear down and rebuild the
        // subscription.
        let old_listenable = self.controller.listenable();
        let new_listenable = new_controller.listenable();
        let controller_swapped = !std::rc::Rc::ptr_eq(&old_listenable, &new_listenable);

        self.controller = new_controller.clone();

        if controller_swapped {
            self.snap = page_snap(&self.controller);
            // The subscription withdraws through its own channel: another
            // controller's registrations cannot detach somebody else's.
            drop(self.page_listener.take());
            drop(self.page_count_attachment.take());
            self.register_page_listener();
        }
    }

    /// Subscribes to `self.controller`'s current listenable, tracking
    /// `round(page)` changes, and lends this pager's page count to the
    /// controller for as long as the subscription lasts. A change is recorded,
    /// and a rebuild scheduled to deliver it; the listener never runs user
    /// code. Stores the listenable alongside the returned id so
    /// [`dispose`](ViewState::dispose) and a later controller swap in
    /// [`did_update_view`](ViewState::did_update_view) remove from the exact
    /// listenable this registered on.
    fn register_page_listener(&mut self) {
        let follower = self.page_follower();
        let listenable = self.controller.listenable();
        self.page_listener = Some(listenable.listen(std::rc::Rc::new(move || follower.follow())));
        self.page_count_attachment = Some(self.controller.attach_page_count(&self.page_count));
    }

    fn page_follower(&self) -> PageFollower {
        PageFollower {
            controller: self.controller.clone(),
            pages: Rc::clone(&self.page_count),
            offered_turns: Rc::clone(&self.offered_turns),
            turns_change: self.turns_change.clone(),
            last_reported: Rc::clone(&self.last_reported_page),
            has_callback: Rc::clone(&self.has_callback),
            pending: Rc::clone(&self.pending_pages),
            rebuild: self.rebuild.clone(),
        }
    }
}

/// What follows the page a pager is on: the turns offered, the callback and the label.
struct PageFollower {
    controller: PageController,
    pages: Rc<Cell<Pages>>,
    offered_turns: Rc<Cell<(bool, bool)>>,
    turns_change: ChangeNotifier,
    last_reported: Rc<Cell<i64>>,
    has_callback: Rc<Cell<bool>>,
    pending: Rc<RefCell<VecDeque<usize>>>,
    rebuild: RebuildHandle,
}

impl PageFollower {
    /// The page shown, by this pager's own count: another pager may have the controller too.
    fn page(&self) -> Option<f64> {
        let position = self.controller.position();
        if !position.has_applied_viewport_dimension() {
            return None;
        }
        let (pages, fraction) = (self.pages.get(), self.controller.viewport_fraction());
        Some(match position.cached_page() {
            Some(cached) => pages.shown(cached, fraction),
            None => current_page(&ScrollMetrics::from(&position), fraction, Some(pages.count)),
        })
    }

    /// Tells who offers the turns when which are possible changed.
    fn follow_turns(&self) {
        let turns = possible_turns(&self.controller, self.pages.get().count);
        if self.offered_turns.replace(turns) != turns {
            self.turns_change.notify_listeners();
        }
    }

    fn follow(&self) {
        // Nobody knows before the first layout.
        let Some(page) = self.page() else {
            return;
        };
        // Before anything else: the turns an action offers follow the
        // position whether or not a page was crossed or anyone listens.
        self.follow_turns();
        let page = page.round().max(0.0) as i64;
        if page != self.last_reported.get() {
            self.last_reported.set(page);
            if self.has_callback.get() {
                self.pending.borrow_mut().push_back(page as usize);
            }
            // The page label assistive technology reads follows the page.
            self.rebuild.schedule(RebuildReason::StateChange);
        }
    }
}

/// The page policy for pages of `controller`'s fraction of the viewport.
fn page_snap(controller: &PageController) -> SharedSnapPolicy {
    Rc::new(PageSnap::new(controller.viewport_fraction))
}

impl StatefulView for PageView {
    type State = PageViewState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        let controller = self.controller.clone().unwrap_or_default();
        let on_page_changed = Rc::new(RefCell::new(self.on_page_changed.clone()));
        PageViewState {
            last_reported_page: Rc::new(Cell::new(controller.initial_page() as i64)),
            snap: page_snap(&controller),
            controller,
            delivery: Rc::new(PageChangeDelivery {
                callback: Rc::clone(&on_page_changed),
                writer: ctx.writer_source(),
            }),
            on_page_changed,
            has_callback: Rc::new(Cell::new(self.on_page_changed.is_some())),
            pending_pages: Rc::new(RefCell::new(VecDeque::new())),
            rebuild: ctx.rebuild_handle(),
            post_frame: ctx.post_frame_handle(),
            page_listener: None,
            turns_change: ChangeNotifier::new(),
            page_count: Rc::new(Cell::new(Pages::of(self))),
            page_count_attachment: None,
            offered_turns: Rc::new(Cell::new((false, false))),
        }
    }
}

impl ViewState<PageView> for PageViewState {
    fn init_state(&mut self, _ctx: &dyn LifecycleContext) {
        self.register_page_listener();
    }

    fn build(&self, view: &PageView, ctx: &dyn BuildContext) -> impl IntoView {
        self.drain_page_changes();
        let controller = self.controller.clone();
        let viewport_fraction = controller.viewport_fraction();
        let scroll_direction = view.scroll_direction;
        // `reverse` isn't modeled on `PageView` yet (see the module docs'
        // deferred-divergences list), so it's always `false` here — the
        // resolution still consults ambient `Directionality` for a
        // horizontal `scroll_direction`.
        let axis_direction =
            axis_direction_from_axis_reverse_and_directionality(ctx, scroll_direction, false);
        let children = view.children.clone();
        let cache_extent = view.cache_extent;
        let page_count = view.children.len();
        self.page_count.set(Pages::of(view));
        // Half of what a page leaves of the viewport, at each end, centres the
        // first and the last page. Pages as long as the viewport or longer
        // need none, and the filter keeps their padding, zero or negative, out
        // of `SliverFractionalPadding`.
        let end_padding = view
            .pad_ends
            .then_some((1.0 - viewport_fraction) / 2.0)
            .filter(|padding| *padding > 0.0);
        let mut scrollable = Scrollable::new(move |position: ScrollPosition| {
            let pages = SliverFillViewport::new(viewport_fraction, children.clone());
            let sliver = match end_padding {
                Some(padding) => SliverFractionalPadding::try_new(padding)
                    .expect("BUG: the filter passes only a finite positive padding")
                    .child(pages)
                    .boxed(),
                None => pages.boxed(),
            };
            let mut viewport = Viewport::new(position, (sliver,)).axis_direction(axis_direction);
            if let Some((extent, style)) = cache_extent {
                viewport = viewport.cache_extent(extent, style);
            }
            viewport.boxed()
        })
        .controller(controller.scroll_controller())
        .snap_policy(Rc::clone(&self.snap))
        .autofocus(view.autofocus)
        .scroll_direction(scroll_direction);
        if let Some(devices) = view.allowed_devices {
            scrollable = scrollable.allowed_devices(devices);
        }
        if page_count > 0 {
            let page = usize::try_from(self.last_reported_page.get())
                .unwrap_or(0)
                .min(page_count - 1);
            let label = match BoxedWidgetsLocalizations::maybe_of(ctx) {
                Some(localizations) => localizations.page_label(page + 1, page_count),
                None => DefaultWidgetsLocalizations.page_label(page + 1, page_count),
            };
            scrollable = scrollable.semantic_label(label);
        }
        // The viewport above is built with this SAME `axis_direction`;
        // handing it to `Scrollable` keeps gesture orientation equal to what
        // the viewport paints by construction.
        let scrollable = scrollable.axis_direction(axis_direction);
        Actions::new(view.alternatives.clone().child(scrollable))
            .action(PageAction {
                controller,
                pages: Rc::clone(&self.page_count),
                offered_turns: Rc::clone(&self.offered_turns),
                turns_change: self.turns_change.clone(),
                reduced_motion: MediaQuery::motion_of(ctx)
                    == Some(flui_animation::MotionPolicy::Reduce),
            })
            .boxed()
    }

    fn did_update_view(&mut self, _old_view: &PageView, new_view: &PageView) {
        // The callback lives behind the shared slot delivery reads when it
        // runs (see `on_page_changed`'s docs) — no listener re-registration
        // needed for a callback-only change, including a `None` -> `Some`
        // transition. Pages already recorded, from this controller or one
        // swapped out below, are still delivered: they happened.
        self.on_page_changed
            .borrow_mut()
            .clone_from(&new_view.on_page_changed);
        self.has_callback.set(new_view.on_page_changed.is_some());

        self.page_count.set(Pages::of(new_view));

        self.follow_controller(new_view);
        let follower = self.page_follower();
        if self.controller.position().cached_page().is_some() {
            // No layout of a pager without room moves its position, which would tell.
            follower.follow();
        } else {
            follower.follow_turns();
        }
    }

    fn dispose(&mut self) {
        drop(self.page_listener.take());
        drop(self.page_count_attachment.take());
    }
}
