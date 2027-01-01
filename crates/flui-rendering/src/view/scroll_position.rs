//! `ScrollPosition` — a shared, cheaply-cloneable [`ViewportOffset`] that is
//! also a [`Listenable`], so a gesture handler and `RenderViewport` can share
//! one scroll state and a `ScrollController`/`AnimatedBuilder` can subscribe
//! to it directly.
//!
//! # Content-dimension feedback
//!
//! A viewport reports its committed extents through [`ViewportOffset::apply_viewport_dimension`]
//! and [`ViewportOffset::apply_content_dimensions`]. Those two methods write
//! straight into the shared state and schedule (at most) one coalesced
//! post-frame flush — they never notify synchronously, because firing
//! listeners from inside layout can re-enter `build` while a frame is still
//! running. The flush is installed by [`ScrollPosition::set_flush_handle`]
//! (typically from `ViewState::init_state`, per ADR-0021); a position with no
//! flush handle installed (the bare, non-interactive `.offset(f64)` builder
//! path, and most unit tests) simply accumulates a dirty flag that is never
//! read — those positions have no external subscriber to notify.
//!
//! The flush tells the listeners of [`ScrollPosition::listenable`]. It tells the viewport too only
//! when that viewport reported its length and held its content's extent back, as one over a builder
//! still being built does: any other viewport has laid out under the extents it reported, and a
//! mark would lay it out again for nothing.
//!
//! A render object whose semantics describe the position is not a listener: it is marked
//! where the state changes, in layout too, so the frame that changed the extents also
//! publishes them ([`ScrollPosition::invalidate_semantics_of`]).
//!
//! # One writer
//!
//! Outside layout a position moves only through its one
//! [`ScrollOffsetWriter`], which [`ScrollPosition::with_writer`] returns
//! beside it and which names the [`OffsetWriteCause`] of every write. A
//! [`ScrollPosition::fixed`] position has no writer at all. A clone of the
//! position reads and subscribes; it cannot scroll. The owner of the writer
//! (in `flui-widgets`, the `ScrollController` that made the position) hands
//! out requests and routes each through the nested scroll channel
//! (ADR-0209 §3). A write notifies synchronously, epsilon-guarded against
//! no-op writes, after its state is committed.

use std::fmt;
use std::rc::Rc;
use std::sync::Arc;

use flui_foundation::panic::commit;
use flui_foundation::{ChangeNotifier, Listenable, ListenerCallback};
use flui_layer::{PathTrack, ScrollTrack};
use flui_scheduler::PostFrameHandle;
use std::cell::RefCell;

use crate::pipeline::LocalRenderInvalidationHandle;

use super::viewport_offset::{OffsetListeners, ScrollDirection, ViewportOffset};

/// The `ViewportOffset` fields a position tracks: the pixel offset plus the
/// viewport and content extents layout reports.
#[derive(Debug, Clone, Copy)]
struct State {
    pixels: f64,
    min_scroll_extent: f64,
    max_scroll_extent: f64,
    viewport_dimension: f64,
    /// How `apply_viewport_dimension` reconciles `pixels` across a dimension
    /// change. Lives inside `State` so the policy read and the recompute it
    /// drives happen in the one borrow `apply_viewport_dimension` already
    /// takes.
    dimension_policy: DimensionChangePolicy,
    /// Whether `apply_viewport_dimension` has ever committed a real
    /// dimension. Distinguishes "never laid out" from "laid out at literal
    /// `0.0`". The very first
    /// call must not run the `KeepFractionalPage` recompute: there is no
    /// prior dimension to divide by, so treating `viewport_dimension: 0.0`'s
    /// initial value as a real "old dimension" would reinterpret whatever
    /// pixels were seeded before layout (e.g. `ScrollPosition::with_writer`) as a
    /// page count instead of a pixel offset.
    has_applied_viewport_dimension: bool,
    /// Whether `apply_content_dimensions` has ever committed extents. The
    /// first extents are applied even when they equal the initial `0.0`
    /// pair, so a position seeded past them (`ScrollPosition::fixed`,
    /// `ScrollPosition::with_writer`) is clamped by its first layout.
    has_applied_content_dimensions: bool,
    /// The fractional page cached by `KeepFractionalPage` whenever a resize
    /// collapses the viewport to a `0.0` dimension. While the dimension is `0.0`, `pixels`
    /// itself is set to `0.0` (there is no viewport to derive a pixel offset
    /// against), so the page must live in a separate field — one a
    /// concurrent `apply_content_dimensions` clamp on `pixels` cannot
    /// corrupt — until the viewport resizes back to a real dimension.
    cached_page: Option<f64>,
    /// Whether `cached_page` was asked for while the viewport was collapsed: a run the collapse ended does
    /// not write its own over it.
    is_page_asked_for: bool,
    /// Whether a layout has told the length of the viewport and not yet the extent of the
    /// content, which a viewport holds back while a builder below it is still being built. The
    /// build may end behind a relayout boundary, so the viewport is then owed one more layout.
    owes_content_extents: bool,
    /// All that layout has corrected `pixels` by ([`ScrollPosition::corrected_by_layout`]).
    corrected: f64,
    /// Where `pixels` stood before the corrections of layout that no extents were applied after;
    /// `None` where there are none. A write starts anew from what it writes.
    before_corrections: Option<f64>,
}

impl State {
    // Compare the admitted representation, not mathematical float equality:
    // an unchanged NaN must not masquerade as input arriving during layout.
    fn same_input(&self, other: &Self) -> bool {
        let policy_matches = match (self.dimension_policy, other.dimension_policy) {
            (DimensionChangePolicy::KeepPixels, DimensionChangePolicy::KeepPixels) => true,
            (
                DimensionChangePolicy::KeepFractionalPage {
                    viewport_fraction: a,
                    initial_page: ap,
                },
                DimensionChangePolicy::KeepFractionalPage {
                    viewport_fraction: b,
                    initial_page: bp,
                },
            ) => a.to_bits() == b.to_bits() && ap.map(f64::to_bits) == bp.map(f64::to_bits),
            _ => false,
        };
        policy_matches
            && [
                self.pixels.to_bits(),
                self.min_scroll_extent.to_bits(),
                self.max_scroll_extent.to_bits(),
                self.viewport_dimension.to_bits(),
            ] == [
                other.pixels.to_bits(),
                other.min_scroll_extent.to_bits(),
                other.max_scroll_extent.to_bits(),
                other.viewport_dimension.to_bits(),
            ]
            && self.has_applied_viewport_dimension == other.has_applied_viewport_dimension
            && self.has_applied_content_dimensions == other.has_applied_content_dimensions
            && self.cached_page.map(f64::to_bits) == other.cached_page.map(f64::to_bits)
            && self.is_page_asked_for == other.is_page_asked_for
    }

    const fn zero() -> Self {
        Self {
            pixels: 0.0,
            min_scroll_extent: 0.0,
            max_scroll_extent: 0.0,
            viewport_dimension: 0.0,
            dimension_policy: DimensionChangePolicy::KeepPixels,
            has_applied_viewport_dimension: false,
            has_applied_content_dimensions: false,
            cached_page: None,
            is_page_asked_for: false,
            owes_content_extents: false,
            corrected: 0.0,
            before_corrections: None,
        }
    }
}

impl State {
    fn correct_by(&mut self, correction: f64) {
        self.before_corrections.get_or_insert(self.pixels);
        self.pixels += correction;
        self.corrected += correction;
    }

    fn apply_viewport_dimension(&mut self, viewport_dimension: f64) -> bool {
        // The equality short-circuit only applies once a REAL prior
        // dimension is on record (`has_applied_viewport_dimension`).
        // A first-ever call is NEVER treated as a no-op — even when
        // it happens to carry `0.0` (a `PageView` mounted inside a
        // currently-zero-size ancestor). Comparing raw `f64` values alone
        // conflates "never established" with "established at literal
        // `0.0`": a first call of exactly `0.0` would match
        // `State::zero()`'s own default and silently short-circuit, so
        // `has_applied_viewport_dimension` would never flip true and
        // `KeepFractionalPage`'s first-establishment branch would never
        // run for that call.
        if self.has_applied_viewport_dimension
            && (self.viewport_dimension - viewport_dimension).abs() < f64::EPSILON
        {
            false
        } else {
            // Pure recompute, also used by detached layout proposals. The
            // accepting owner schedules metrics delivery after publication.
            if let DimensionChangePolicy::KeepFractionalPage {
                viewport_fraction,
                initial_page,
            } = self.dimension_policy
            {
                debug_assert!(
                    viewport_fraction.is_finite() && viewport_fraction > 0.0,
                    "BUG: set_dimension_policy admitted an unusable viewport_fraction"
                );
                // The offset below is a page's, not one layout corrected, and one squeezed to nothing
                // stands at the start until its page is laid out, so the extents hold it.
                self.before_corrections = (self.has_applied_viewport_dimension
                    && self.viewport_dimension == 0.0)
                    .then_some(self.pixels);
                // The three-way branch on the *old* dimension:
                // never established (null) is handled entirely by this
                // `if`'s absence below (see the comment after it); `0.0`
                // (a collapsed viewport) reads `cached_page` instead of
                // re-deriving it from `pixels`, which by then reads 0.0
                // and which a concurrent `apply_content_dimensions` clamp
                // could otherwise have stomped; anything else recomputes
                // via the pixels/dimension ratio.
                if self.has_applied_viewport_dimension {
                    let old_dimension = self.viewport_dimension;
                    let page = if old_dimension == 0.0 {
                        self.cached_page.unwrap_or(0.0)
                    } else {
                        // Numerator clamp: an overscrolled `pixels` below
                        // `min_scroll_extent` (allowed by
                        // `BouncingScrollPhysics`) must not encode as a
                        // negative page.
                        let raw_page = self.pixels.max(0.0) / (old_dimension * viewport_fraction);
                        round_snap_page(raw_page)
                    };

                    if viewport_dimension == 0.0 {
                        // Collapsing to zero: cache the page instead of
                        // encoding it in `pixels` — `pixels` becomes
                        // `0.0`, matching `getPixelsFromPage` evaluated at
                        // a zero dimension, and the real state survives
                        // in `cached_page` where a concurrent extent
                        // clamp cannot reach it.
                        self.cached_page = Some(page);
                        self.is_page_asked_for = false;
                        self.pixels = 0.0;
                    } else {
                        self.cached_page = None;
                        self.pixels = page * (viewport_dimension * viewport_fraction);
                    }
                } else if let Some(start_page) = initial_page {
                    // First-ever dimension establishment WITH a
                    // controller-driven startup page: mirrors
                    // `_pageToUseOnStartup`. Same zero-dimension collapse
                    // handling as the steady-state branch above — a
                    // `PageView` that never gets a real layout pass must
                    // still not divide by zero.
                    if viewport_dimension == 0.0 {
                        self.cached_page = Some(start_page);
                        self.is_page_asked_for = false;
                        self.pixels = 0.0;
                    } else {
                        self.cached_page = None;
                        self.pixels = start_page * (viewport_dimension * viewport_fraction);
                    }
                }
                // else: first-ever dimension establishment with no
                // controller-driven startup page (a bare `ScrollPosition`
                // opted into `KeepFractionalPage` directly). Behaves like
                // `KeepPixels` for this one call — the seeded `pixels`
                // value (e.g. from `ScrollPosition::with_writer`) is left
                // untouched rather than reinterpreted as a page count
                // against a never-established prior dimension.
            }
            self.has_applied_viewport_dimension = true;
            self.viewport_dimension = viewport_dimension;
            self.owes_content_extents = true;
            true
        }
    }

    fn apply_content_dimensions(
        &mut self,
        min_scroll_extent: f64,
        max_scroll_extent: f64,
    ) -> (bool, bool) {
        // Unordered or NaN extents bound no offset: they are refused, and the
        // committed range stays.
        let ordered = min_scroll_extent <= max_scroll_extent;
        if !ordered {
            tracing::warn!(
                min_scroll_extent,
                max_scroll_extent,
                "content extents that are unordered or NaN were refused"
            );
            return (false, true);
        }
        self.owes_content_extents = false;
        let before_corrections = self.before_corrections.take();
        if self.has_applied_content_dimensions
            && (self.min_scroll_extent - min_scroll_extent).abs() < f64::EPSILON
            && (self.max_scroll_extent - max_scroll_extent).abs() < f64::EPSILON
        {
            // The user may stand past an end, where a bounce or a drag put them, and the same
            // extents leave them there. A correction does not carry the offset past one.
            if let Some(stood) = before_corrections {
                let (first, last) = (min_scroll_extent.min(stood), max_scroll_extent.max(stood));
                if !(first..=last).contains(&self.pixels) {
                    self.pixels = self.pixels.max(first).min(last);
                    return (true, false);
                }
            }
            (false, true)
        } else {
            self.has_applied_content_dimensions = true;
            self.min_scroll_extent = min_scroll_extent;
            self.max_scroll_extent = max_scroll_extent;
            let clamped = self.pixels.clamp(min_scroll_extent, max_scroll_extent);
            if (self.pixels - clamped).abs() > f64::EPSILON {
                self.pixels = clamped;
                (true, false)
            } else {
                (true, true)
            }
        }
    }
}

/// Detached scroll-position layout proposal, including fractional-page state.
/// It owns no callbacks; acceptance compares the original state before publication.
#[derive(Debug)]
pub struct ScrollPositionLayout {
    original: State,
    proposed: State,
}

impl super::viewport_offset::ViewportLayout for ScrollPositionLayout {
    fn pixels(&self) -> f64 {
        self.proposed.pixels
    }
    fn apply_viewport_dimension(&mut self, dimension: f64) -> bool {
        let pixels = self.proposed.pixels.to_bits();
        self.proposed.apply_viewport_dimension(dimension);
        self.proposed.pixels.to_bits() == pixels
    }
    fn apply_content_dimensions(&mut self, min: f64, max: f64) -> bool {
        self.proposed.apply_content_dimensions(min, max).1
    }
    fn correct_by(&mut self, correction: f64) {
        self.proposed.correct_by(correction);
    }
}

/// Floating-point tolerance for snapping a recomputed fractional page back to
/// the nearest whole page when the value "should" have landed exactly on one.
///
/// A `pixels / (dimension * fraction)` division should exactly reconstruct an
/// integral page when the pixels were originally seeded from `page *
/// dimension * fraction`, but float rounding leaves residue. The tolerance is
/// chosen against the scale of a page count (small integers, typically single
/// digits to low hundreds) rather than absolute machine epsilon.
const PAGE_ROUND_EPSILON: f64 = 1e-4;

/// Snaps `page` to the nearest whole page when within [`PAGE_ROUND_EPSILON`]
/// of one; otherwise returns it unchanged.
fn round_snap_page(page: f64) -> f64 {
    let rounded = page.round();
    if (page - rounded).abs() < PAGE_ROUND_EPSILON {
        rounded
    } else {
        page
    }
}

/// A snapshot of a [`ScrollPosition`]'s four extent fields (`pixels`,
/// `min_scroll_extent`, `max_scroll_extent`, `viewport_dimension`), read in
/// one borrow.
///
/// Exists so a caller in a higher crate can build a physics-facing metrics
/// value (e.g. `flui_widgets::ScrollMetrics`) in one call instead of four.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScrollPositionSnapshot {
    /// Current scroll offset in logical pixels.
    pub pixels: f64,
    /// The smallest in-range value for `pixels`.
    pub min_scroll_extent: f64,
    /// The largest in-range value for `pixels`.
    pub max_scroll_extent: f64,
    /// The viewport's length along the scroll axis.
    pub viewport_dimension: f64,
}

/// Controls how [`ScrollPosition::apply_viewport_dimension`] reconciles the
/// current pixel offset when the viewport's length along the scroll axis
/// changes.
///
/// # Page-preserving policy
///
/// `KeepFractionalPage` keeps the same logical page in view across a
/// viewport resize. It is a general policy on the plain `ScrollPosition`
/// (rather than bolted onto a `PageView`-only type) so any scrollable can opt
/// in. It branches three ways on the *old* dimension: never established uses
/// the startup page; collapsed to `0.0` reads the cached page; anything else
/// recomputes pixels from the page. See
/// [`ScrollPosition::apply_viewport_dimension`] for how each branch maps,
/// and the deferred pieces called out below.
///
/// # Deferred pieces
///
/// - **First-ever establishment.** The startup `page` comes from the page
///   controller's initial page. `KeepFractionalPage`'s `initial_page`
///   field carries that seed: `Some(page)` (what `PageController`,
///   `flui-widgets`, sets) seeds the first
///   `apply_viewport_dimension` call; `None` (a bare `ScrollPosition` opting
///   into this policy directly, with no controller) leaves `pixels`
///   untouched on that one call — the same as `KeepPixels` — so a value
///   seeded via [`ScrollPosition::with_writer`] is not reinterpreted as a page count
///   against a never-established prior dimension. Restoring the page from
///   saved state is not modeled.
/// - **`viewport_fraction > 1.0`.** Centering each page within a
///   wider-than-one-page viewport (an initial offset of
///   `max(0, viewportDimension * (viewportFraction - 1) / 2)` applied to both
///   conversions) is not modeled
///   here — only `viewport_fraction <= 1.0` (many small pages per viewport,
///   or exactly one) is exercised; a `viewport_fraction > 1.0` caller gets
///   the un-centered formula until a real multi-page-viewport use case
///   lands.
/// - **No public "current page" accessor on `ScrollPosition` itself.**
///   A page accessor must be safe to call at any time (including before
///   content dimensions exist): a *defensively* guarded `max(0.0,
///   clamp(pixels, min, max)) / max(1.0, viewportDimension *
///   viewportFraction)`, plus the cached page when collapsed.
///   `flui-widgets`' `PageController::page`
///   is that accessor — it reads [`ScrollPosition::cached_page`] first,
///   falling back to the guarded formula (`ScrollMetrics::page`) only when
///   the viewport isn't currently collapsed.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum DimensionChangePolicy {
    /// Keep the pixel offset unchanged across a dimension change. Today's
    /// only behavior, and the default.
    #[default]
    KeepPixels,
    /// Keep the fractional "page" — `pixels / (viewport_dimension *
    /// viewport_fraction)` — unchanged, recomputing `pixels` for the new
    /// dimension. See the enum-level docs for exactly how the old-dimension
    /// null/zero/established three-way branch is handled, and the
    /// deferred pieces.
    ///
    /// `viewport_fraction` is the fraction of the viewport one logical page
    /// occupies (`1.0` = one page per viewport). It must be finite and above
    /// zero, and `initial_page` finite: `set_dimension_policy` refuses this
    /// policy otherwise.
    KeepFractionalPage {
        /// Fraction of the viewport one logical page occupies. Must be
        /// finite and `> 0.0`.
        viewport_fraction: f64,
        /// The page to seed `pixels` from on the very first
        /// `apply_viewport_dimension` call. `None` leaves `pixels`
        /// untouched on that one call instead (a caller with no
        /// controller-driven startup page) — see the enum-level docs.
        initial_page: Option<f64>,
    },
}

/// Coalescing bookkeeping for the post-frame extent flush.
struct FlushState {
    /// Set whenever `apply_viewport_dimension`/`apply_content_dimensions`
    /// commits a real change; cleared by the flush right before it notifies.
    metrics_dirty: bool,
    /// Installed via `set_flush_handle`. `None` until a `ViewState` acquires
    /// one in `init_state`/`did_change_dependencies` — see the module doc.
    flush_handle: Option<PostFrameHandle>,
    /// Whether a flush callback is already queued on `flush_handle`'s
    /// scheduler, so repeated `apply_*` calls within one layout pass
    /// schedule exactly one callback, not one per call.
    flush_pending: bool,
}

impl FlushState {
    const fn new() -> Self {
        Self {
            metrics_dirty: false,
            flush_handle: None,
            flush_pending: false,
        }
    }
}

/// Where the run that moves a position goes on, and what its viewport made of that (ADR-0639).
#[derive(Default)]
struct Ahead {
    /// From the offset written last.
    path: Option<PathTrack>,
    /// From the offset laid out last, for what goes along with the content while the path leads on.
    track: Option<Arc<ScrollTrack>>,
    /// What the window moves the content by since the last layout, whatever became of the path: a run
    /// that took another way between two frames has not reached the window. Nothing once the offset was
    /// written after that layout.
    shown: Option<Arc<ScrollTrack>>,
    /// Whether the viewport draws something else at each offset, so that it follows no path.
    is_posed: bool,
}

impl Ahead {
    /// Withdraws the path and the track, and says whether there was one.
    fn withdraw(&mut self) -> bool {
        let was = (self.path.take(), self.track.take());
        was.0.is_some() || was.1.is_some()
    }

    /// As [`withdraw`](Self::withdraw), for an offset the window does not show yet.
    fn withdraw_for_another_offset(&mut self) -> bool {
        self.shown = None;
        self.withdraw()
    }
}

/// The heap-allocated state shared by every clone of a [`ScrollPosition`].
struct Inner {
    state: RefCell<State>,
    ahead: RefCell<Ahead>,
    /// `Listenable` sink — what `ScrollController::listenable()` and
    /// `AnimatedBuilder` subscribe to.
    notifier: ChangeNotifier,
    /// Who is content with the offset of each frame ([`ScrollPosition::listen_at_frames`]).
    at_frames: ChangeNotifier,
    /// The `ViewportOffset` trait's own listeners, kept apart from `notifier`
    /// because they are removed by `Rc` identity, not by `ListenerId`.
    offset_listeners: OffsetListeners,
    /// The render objects whose semantics describe this position. Told in layout as well,
    /// where no other listener may run, so each entry only marks its node
    /// ([`ScrollPosition::invalidate_semantics_of`]).
    described: ChangeNotifier,
    flush: RefCell<FlushState>,
    /// Scroll-activity state — whether a user drag or ballistic fling is
    /// underway, and which way the user last scrolled. Kept apart from
    /// `state` (which is pixel geometry) and notified through its own
    /// sink: activity subscribers (a floating header's snap trigger) must
    /// not be woken by every pixel change, and pixel subscribers must not
    /// be woken by drag start/stop.
    activity: RefCell<ActivityState>,
    /// Notified on every [`ActivityState`] transition — the is-scrolling
    /// and user-scroll-direction changes fused into one
    /// sink because every known consumer (snap) wants both.
    activity_notifier: ChangeNotifier,
}

#[derive(Default)]
struct ActivityState {
    is_scrolling: bool,
    /// Whether a contact holds the content still, or one that did has not said yet what it goes on as.
    is_held: bool,
    user_scroll_direction: super::ScrollDirection,
}

impl Inner {
    /// Tells everyone of a change made outside layout: the nodes that describe the position,
    /// then its listeners.
    fn notify(&self) {
        let mut recovery = flui_foundation::panic::PanicRecovery::new();
        self.described
            .notify_listeners_with_recovery(&mut recovery.scope());
        self.notify_with_recovery(&mut recovery.scope());
        recovery.finish();
    }

    /// Withdraws the path and the track, and has the viewport that followed them lay out and paint
    /// its content where it stands.
    fn withdraw_path(&self) {
        let withdrawn = self.ahead.borrow_mut().withdraw();
        if withdrawn {
            self.offset_listeners.notifier().notify_listeners();
        }
    }

    /// Tells both listener channels, once each, and not the nodes that describe the position:
    /// [`notify`](Self::notify) tells those too.
    fn notify_listeners(&self) {
        let mut recovery = flui_foundation::panic::PanicRecovery::new();
        self.notify_with_recovery(&mut recovery.scope());
        recovery.finish();
    }

    /// Tells those of [`ScrollPosition::listen_at_frames`], then those of each step.
    fn tell_listeners(&self, recovery: &mut flui_foundation::panic::RecoveryScope<'_>) {
        self.at_frames.notify_listeners_with_recovery(recovery);
        self.notifier.notify_listeners_with_recovery(recovery);
    }

    fn notify_with_recovery(&self, recovery: &mut flui_foundation::panic::RecoveryScope<'_>) {
        self.tell_listeners(recovery);
        // Accepted pixel geometry must reach render invalidation even when a
        // widget listener failed. Both channels share the first failure and
        // the existing notifier's live-membership and retirement rules.
        self.offset_listeners
            .notifier()
            .notify_listeners_with_recovery(recovery);
    }

    /// Tells of extents a layout changed: the listeners after the frame, and then the nodes that
    /// describe the position, for this frame's semantics. A mark wakes the host, whose failure
    /// must not cost the listeners extents no later layout proposes again.
    fn tell_of_new_extents(self: &Rc<Self>) {
        let mut recovery = flui_foundation::panic::PanicRecovery::new();
        recovery.run(|| self.schedule_metrics_flush());
        self.described
            .notify_listeners_with_recovery(&mut recovery.scope());
        recovery.finish();
    }

    /// Tells of extents after the frame that laid them out: the position's listeners alone. The
    /// viewport that reported the extents has laid out under them, so telling it would lay it
    /// out again for nothing. The exception is a viewport that held its content's extent back.
    fn tell_flushed_extents(&self) {
        let owed = self.state.borrow().owes_content_extents;
        if owed {
            self.notify_listeners();
        } else {
            let mut recovery = flui_foundation::panic::PanicRecovery::new();
            self.tell_listeners(&mut recovery.scope());
            recovery.finish();
        }
    }

    /// Mark the extents dirty and, if a flush handle is installed and no
    /// flush is already queued, schedule one coalesced post-frame callback
    /// that clears the flag and tells the listeners exactly once.
    fn schedule_metrics_flush(self: &Rc<Self>) {
        let mut flush = self.flush.borrow_mut();
        flush.metrics_dirty = true;
        if flush.flush_pending {
            return;
        }
        let Some(handle) = flush.flush_handle.clone() else {
            // No handle installed: the flag sits harmlessly. Bare
            // `.offset(f64)`-mode positions and most unit tests have no
            // external subscriber to notify, so there is nothing to flush.
            return;
        };
        flush.flush_pending = true;
        drop(flush);

        let inner = Rc::clone(self);
        if handle
            .schedule(move |_timing| {
                let was_dirty = {
                    let mut flush = inner.flush.borrow_mut();
                    flush.flush_pending = false;
                    std::mem::take(&mut flush.metrics_dirty)
                };
                if was_dirty {
                    inner.tell_flushed_extents();
                }
            })
            .is_err()
        {
            self.flush.borrow_mut().flush_pending = false;
        }
    }
}

impl Listenable for Inner {
    fn listen(&self, listener: ListenerCallback) -> flui_foundation::Subscription {
        self.notifier.listen(listener)
    }
    fn listen_with_recovery(
        &self,
        relay: flui_foundation::ListenerObserver,
    ) -> flui_foundation::Subscription {
        self.notifier.listen_with_recovery(relay)
    }
}

/// A shared, cheaply-cloneable scroll position: a [`ViewportOffset`]
/// implementation (consumed by `RenderViewport`) that is also
/// [`Listenable`] (consumed by `ScrollController`/`AnimatedBuilder`).
///
/// All clones point at the same underlying state via an `Rc`, so a
/// `RenderViewport` holding one clone observes the writes of the position's
/// [`ScrollOffsetWriter`] immediately — no separate push step is needed. A
/// clone reads and subscribes; only the writer scrolls.
///
/// See the module docs for the content-dimension feedback contract.
#[derive(Clone)]
pub struct ScrollPosition {
    inner: Rc<Inner>,
}

impl fmt::Debug for ScrollPosition {
    // `try_borrow` rather than `borrow`: `Debug` is reachable from inside a
    // listener callback (e.g. a panic handler formatting state while
    // `notify()` is mid-iteration on another clone's stack), so this must
    // never panic on a state that is mutably borrowed.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut d = f.debug_struct("ScrollPosition");
        match self.inner.state.try_borrow().ok() {
            Some(state) => {
                d.field("pixels", &state.pixels)
                    .field("min_scroll_extent", &state.min_scroll_extent)
                    .field("max_scroll_extent", &state.max_scroll_extent)
                    .field("viewport_dimension", &state.viewport_dimension)
                    .field("dimension_policy", &state.dimension_policy)
                    .field(
                        "has_applied_viewport_dimension",
                        &state.has_applied_viewport_dimension,
                    )
                    .field(
                        "has_applied_content_dimensions",
                        &state.has_applied_content_dimensions,
                    )
                    .field("cached_page", &state.cached_page);
            }
            None => {
                d.field("state", &"<borrowed>");
            }
        }
        d.finish_non_exhaustive()
    }
}

impl Default for ScrollPosition {
    /// A [fixed](Self::fixed) position at zero.
    fn default() -> Self {
        Self::fixed(0.0)
    }
}

impl ScrollPosition {
    /// A seed that is not a number names no place, and no extents could clamp
    /// it into their range: the position starts at zero.
    fn seeded(initial_pixels: f64) -> Self {
        Self {
            inner: Rc::new(Inner {
                state: RefCell::new(State {
                    pixels: if initial_pixels.is_nan() {
                        0.0
                    } else {
                        initial_pixels
                    },
                    ..State::zero()
                }),
                ahead: RefCell::new(Ahead::default()),
                notifier: ChangeNotifier::new(),
                at_frames: ChangeNotifier::new(),
                offset_listeners: OffsetListeners::default(),
                described: ChangeNotifier::new(),
                flush: RefCell::new(FlushState::new()),
                activity: RefCell::new(ActivityState::default()),
                activity_notifier: ChangeNotifier::new(),
            }),
        }
    }

    /// A position at `pixels` that nothing writes: only layout moves it,
    /// clamping it into the extents it reports and applying corrections.
    /// The offset of a viewport that does not scroll, or of a test. A NaN is zero.
    #[must_use]
    pub fn fixed(pixels: f64) -> Self {
        Self::seeded(pixels)
    }

    /// A position at `initial_pixels`, with no known extents and no flush
    /// handle installed, and its one [`ScrollOffsetWriter`]. Whoever holds
    /// the writer owns the position's motion. An infinite value is clamped by the
    /// first extents, and a NaN is zero.
    #[must_use]
    pub fn with_writer(initial_pixels: f64) -> (Self, ScrollOffsetWriter) {
        let position = Self::seeded(initial_pixels);
        let writer = ScrollOffsetWriter {
            inner: Rc::clone(&position.inner),
        };
        (position, writer)
    }

    /// The smallest pixel value reachable without overscroll.
    #[must_use]
    pub fn min_scroll_extent(&self) -> f64 {
        self.inner.state.borrow_mut().min_scroll_extent
    }

    /// The largest pixel value reachable without overscroll.
    #[must_use]
    pub fn max_scroll_extent(&self) -> f64 {
        self.inner.state.borrow_mut().max_scroll_extent
    }

    /// The viewport's length along the scroll axis, as last committed by
    /// `apply_viewport_dimension`.
    #[must_use]
    pub fn viewport_dimension(&self) -> f64 {
        self.inner.state.borrow_mut().viewport_dimension
    }

    /// Whether `apply_viewport_dimension` has ever committed a real
    /// dimension. The "has this position ever been laid out" signal (see
    /// [`DimensionChangePolicy`]'s docs for why dimension-application, not
    /// pixel-nullity, plays that role here); `PageController::page`/
    /// `jump_to_page` (`flui-widgets`) consult this to decide whether a page
    /// request can be resolved to real pixels yet or must instead update the
    /// pending startup page.
    #[must_use]
    pub fn has_applied_viewport_dimension(&self) -> bool {
        self.inner.state.borrow_mut().has_applied_viewport_dimension
    }

    /// The page a [`DimensionChangePolicy::KeepFractionalPage`] policy is
    /// currently caching for a collapsed (`viewport_dimension == 0.0`)
    /// viewport, if any.
    ///
    /// `PageController::page` (`flui-widgets`) reads this first, falling back
    /// to the guarded `ScrollMetrics::page` formula only when it is `None`.
    /// Always `None` while not collapsed: every branch of
    /// `apply_viewport_dimension` that establishes a real (non-zero)
    /// dimension clears it in the same borrow.
    #[must_use]
    pub fn cached_page(&self) -> Option<f64> {
        self.inner.state.borrow_mut().cached_page
    }

    /// Snapshots `pixels`, `min_scroll_extent`, `max_scroll_extent`, and
    /// `viewport_dimension` in one borrow. See
    /// [`ScrollPositionSnapshot`].
    #[must_use]
    pub fn extents_snapshot(&self) -> ScrollPositionSnapshot {
        let state = self.inner.state.borrow_mut();
        ScrollPositionSnapshot {
            pixels: state.pixels,
            min_scroll_extent: state.min_scroll_extent,
            max_scroll_extent: state.max_scroll_extent,
            viewport_dimension: state.viewport_dimension,
        }
    }

    /// What moves the content of the viewport since its last layout, while a run that stated its path
    /// scrolls it ([`ScrollOffsetWriter::set_pixels_along`]): where the content stands on the screen
    /// at a time, which a late frame finds ahead of [`pixels`](ViewportOffset::pixels).
    #[must_use]
    pub fn track(&self) -> Option<Arc<ScrollTrack>> {
        self.inner.ahead.borrow().track.clone()
    }

    /// The track by which the window moves the content between two frames, which goes on until the next
    /// layout though the run that stated it took another way since. `None` where the content stands as
    /// laid out, and once the offset was written after that.
    #[must_use]
    pub fn track_shown(&self) -> Option<Arc<ScrollTrack>> {
        self.inner.ahead.borrow().shown.clone()
    }

    /// Whether the viewport moves its content along a path stated with the offset
    /// ([`ScrollOffsetWriter::set_pixels_along`]), as far as its last layout tells. One that holds a
    /// sliver that [does not move along](crate::constraints::MovesAlong::NOT) waits for the
    /// frame of each, and whoever moves it need not tell where it goes.
    #[must_use]
    pub fn takes_paths(&self) -> bool {
        !self.inner.ahead.borrow().is_posed
    }

    /// Sets how a future `apply_viewport_dimension` call reconciles `pixels`
    /// when the viewport's dimension changes. See [`DimensionChangePolicy`].
    ///
    /// A [`DimensionChangePolicy::KeepFractionalPage`] whose
    /// `viewport_fraction` isn't a finite number above zero, or whose
    /// `initial_page` isn't finite, would turn `pixels` into NaN or infinity.
    /// It is refused with a warning, and the policy before it stays.
    pub fn set_dimension_policy(&self, policy: DimensionChangePolicy) {
        if let DimensionChangePolicy::KeepFractionalPage {
            viewport_fraction,
            initial_page,
        } = policy
        {
            let usable_fraction = viewport_fraction.is_finite() && viewport_fraction > 0.0;
            if !usable_fraction || initial_page.is_some_and(|page| !page.is_finite()) {
                tracing::warn!(
                    viewport_fraction,
                    ?initial_page,
                    "refused a page-keeping scroll policy whose fraction isn't finite and above \
                     zero, or whose initial page isn't finite"
                );
                return;
            }
        }
        self.inner.state.borrow_mut().dimension_policy = policy;
    }

    /// Overwrites the page a [`DimensionChangePolicy::KeepFractionalPage`]
    /// policy is currently holding cached for a collapsed
    /// (`viewport_dimension == 0.0`) viewport, without waiting for a real
    /// dimension to recompute `pixels` against. Returns `true` if the
    /// overwrite took effect.
    ///
    /// A no-op (returns `false`) when `page` isn't finite, the policy isn't
    /// `KeepFractionalPage`, the viewport isn't currently collapsed, or there
    /// is no page *already* cached to overwrite (the guard that keeps this
    /// method's name honest):
    /// this method replaces an existing cache entry, it never establishes one
    /// from nothing. In practice a genuinely collapsed `KeepFractionalPage`
    /// position always has one already (every branch of
    /// `apply_viewport_dimension` that lands on `viewport_dimension == 0.0`
    /// sets `cached_page` in that same call), but the check makes that an
    /// enforced precondition rather than an implicit fact a future edit to
    /// those branches could quietly break.
    ///
    /// # Why it exists
    ///
    /// A `PageView` resize sequence can pass through a collapsed viewport more than once
    /// (e.g. hidden inside a currently-zero-size ancestor, then a page jump
    /// request arrives, then the ancestor grows back) — [`set_dimension_policy`](Self::set_dimension_policy)
    /// alone only affects the *next* `apply_viewport_dimension` call's
    /// never-established branch, which does not run again once
    /// `has_applied_viewport_dimension` is already `true`; the steady-state
    /// branch that runs instead reads the private `cached_page`, not the
    /// policy's `initial_page`. `PageController::jump_to_page`
    /// (`flui-widgets`) calls this specifically for that already-collapsed
    /// case.
    #[must_use]
    pub fn set_cached_page_while_collapsed(&self, page: f64) -> bool {
        if !page.is_finite() {
            return false;
        }
        let mut state = self.inner.state.borrow_mut();
        if !matches!(
            state.dimension_policy,
            DimensionChangePolicy::KeepFractionalPage { .. }
        ) {
            return false;
        }
        if !state.has_applied_viewport_dimension || state.viewport_dimension != 0.0 {
            return false;
        }
        if state.cached_page.is_none() {
            // Genuinely collapsed under `KeepFractionalPage` but nothing was
            // ever cached — e.g. the policy was switched to
            // `KeepFractionalPage` only AFTER the position had already
            // collapsed under a different policy (`KeepPixels` never
            // touches `cached_page`). Replacing, not establishing: no-op.
            return false;
        }
        state.cached_page = Some(page);
        state.is_page_asked_for = true;
        true
    }

    /// The sum of the corrections by which layout has kept the content in view in place as what is above it
    /// turned out longer or shorter. How far it grew since tells a target chosen earlier where its content
    /// is now; a move by a clamp to the extents is no part of it.
    #[must_use]
    pub fn corrected_by_layout(&self) -> f64 {
        self.inner.state.borrow_mut().corrected
    }

    /// Where an `offset` chosen in a viewport `from` long is in the viewport as it is now: on the same
    /// page under [`DimensionChangePolicy::KeepFractionalPage`], as the shown offset is rescaled, and
    /// the same offset under any other policy.
    #[must_use]
    pub fn offset_from_viewport(&self, offset: f64, from: f64) -> f64 {
        let state = self.inner.state.borrow_mut();
        match state.dimension_policy {
            DimensionChangePolicy::KeepFractionalPage {
                viewport_fraction, ..
            } if from > 0.0 && from.to_bits() != state.viewport_dimension.to_bits() => {
                round_snap_page(offset / (from * viewport_fraction))
                    * (state.viewport_dimension * viewport_fraction)
            }
            _ => offset,
        }
    }

    /// Puts a collapsed viewport on the page `offset` is on in a viewport `from` long, where a run the
    /// collapse ended was going. Returns whether it did: not under a policy that keeps no page, and not
    /// over a page asked for since the collapse
    /// ([`set_cached_page_while_collapsed`](Self::set_cached_page_while_collapsed)).
    #[must_use]
    pub fn rest_at_while_collapsed(&self, offset: f64, from: f64) -> bool {
        let mut state = self.inner.state.borrow_mut();
        let DimensionChangePolicy::KeepFractionalPage {
            viewport_fraction, ..
        } = state.dimension_policy
        else {
            return false;
        };
        if from <= 0.0 || state.cached_page.is_none() || state.is_page_asked_for {
            return false;
        }
        state.cached_page = Some(round_snap_page(offset / (from * viewport_fraction)));
        true
    }

    /// Installs the post-frame capability that lets `apply_viewport_dimension`/
    /// `apply_content_dimensions` flush a coalesced notification after
    /// layout instead of firing synchronously mid-frame. Acquire `handle`
    /// from `ViewState::init_state`/`did_change_dependencies` (ADR-0021) —
    /// never from `build`/`perform_layout`.
    pub fn set_flush_handle(&self, handle: PostFrameHandle) {
        self.inner.flush.borrow_mut().flush_handle = Some(handle);
    }

    // ========== Scroll activity ==========

    /// Whether a user drag or ballistic fling is currently underway.
    #[must_use]
    pub fn is_scrolling(&self) -> bool {
        self.inner.activity.borrow().is_scrolling
    }

    /// Whether a contact that stopped the content holds it still: it goes on as a drag, or lifts and
    /// lets the content come to rest. The place a held position stands at is nobody's choice yet.
    #[must_use]
    pub fn is_held(&self) -> bool {
        self.inner.activity.borrow().is_held
    }

    /// The direction of the user's current scroll, `Idle` when none is
    /// underway.
    #[must_use]
    pub fn user_scroll_direction(&self) -> super::ScrollDirection {
        self.inner.activity.borrow().user_scroll_direction
    }

    /// Subscribe to activity transitions (scrolling started/stopped, user
    /// direction changed). The pixel [`Listenable`] is deliberately a
    /// different sink — see the `activity` field's own doc.
    ///
    /// The subscription detaches on drop; `detach` for an early exit.
    pub fn add_activity_listener(
        &self,
        listener: flui_foundation::ListenerCallback,
    ) -> flui_foundation::Subscription {
        self.inner.activity_notifier.listen(listener)
    }

    /// [`add_activity_listener`](Self::add_activity_listener) for a relay that
    /// delivers into the notifying round's recovery scope, as
    /// [`Listenable::listen_with_recovery`] does for the pixel channel.
    pub fn add_activity_listener_with_recovery(
        &self,
        relay: flui_foundation::ListenerObserver,
    ) -> flui_foundation::Subscription {
        self.inner.activity_notifier.listen_with_recovery(relay)
    }

    /// Calls `listener` after each change of what the viewport shows for this position: of the offset,
    /// and of the [`track`](Self::track) its content follows where the offset stays. Not of extents
    /// alone, which [`listenable`](Self::listenable) tells.
    pub fn listen_offset(
        &self,
        listener: flui_foundation::ListenerCallback,
    ) -> flui_foundation::Subscription {
        self.inner.offset_listeners.notifier().listen(listener)
    }

    /// Returns an `Rc<dyn Listenable>` sharing this position's notification channel.
    /// Each call retains the same channel identity without allocating a new notifier.
    #[must_use]
    pub fn listenable(&self) -> Rc<dyn Listenable> {
        Rc::clone(&self.inner) as Rc<dyn Listenable>
    }

    /// Hears what a listener of [`listenable`](Self::listenable) hears, before each of those, and is
    /// content with the offset of the frames the tree makes. While a run scrolls the content, the
    /// window moves it between two of them and the tree makes few: a listener of `listenable` has each
    /// refresh of the window make one, so that it hears each step
    /// ([`is_heard_at_each_step`](Self::is_heard_at_each_step)).
    pub fn listen_at_frames(&self, listener: ListenerCallback) -> flui_foundation::Subscription {
        self.inner.at_frames.listen(listener)
    }

    /// Whether somebody hears each step of a run that scrolls this position, which a frame of the tree
    /// alone makes.
    #[must_use]
    pub fn is_heard_at_each_step(&self) -> bool {
        self.inner.notifier.has_listeners()
    }

    /// Whether any listeners are currently registered on this position's
    /// notifier.
    ///
    /// Disposal-testing hook, mirroring `TransformationController::has_listeners`
    /// (`interaction/transformation_controller.rs`) — a caller that mounts a
    /// widget against this position (e.g. a `PageView`'s `on_page_changed`
    /// subscription) and unmounts it, or swaps it for a different one, can
    /// assert this returns `false` afterward, proving the subscription was
    /// actually removed rather than left dangling into a torn-down subtree
    /// or leaked past a controller swap.
    #[must_use]
    pub fn has_listeners(&self) -> bool {
        !self.is_empty()
    }

    /// The number of listeners currently registered on this position's
    /// notifier. See [`has_listeners`](Self::has_listeners).
    #[must_use]
    pub fn len(&self) -> usize {
        self.inner.notifier.len() + self.inner.at_frames.len()
    }

    /// Whether this position's notifier currently has no listeners. See
    /// [`len`](Self::len).
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Marks the semantics of `node`, which describes this position, each time the position
    /// changes: on a write, and when a layout commits other extents or a corrected offset.
    /// Either way before any listener runs, so a listener that panics does not leave the node
    /// describing the old state. The returned subscription ends it.
    ///
    /// It takes a node and not a callback because layout must run no listener.
    #[must_use = "dropping the subscription stops the marks"]
    pub fn invalidate_semantics_of(
        &self,
        node: LocalRenderInvalidationHandle,
    ) -> flui_foundation::Subscription {
        self.inner.described.listen(Rc::new(move || {
            // A node that left the tree refuses the mark, and describes nothing.
            let _ = node.mark_needs_semantics();
        }))
    }

    /// Whether `self` and `other` are clones of the same underlying position
    /// (share one `Rc`-backed inner state), not merely equal by value. A
    /// widget reconciling an injected `ScrollPosition` against the one
    /// already installed on its render object uses this to decide whether a
    /// swap is actually a change — replacing a same-identity offset would
    /// discard layout-committed extents for no reason.
    #[must_use]
    pub fn ptr_eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.inner, &other.inner)
    }
}

/// Why a [`ScrollOffsetWriter`] moved its position.
///
/// The owner of the writer knows what drove each write, and says so: the
/// cause travels with the write into its diagnostics. The offset an owner
/// starts from is no write; it is the seed [`ScrollPosition::with_writer`]
/// takes. A layout-time correction or clamp is no write either: layout
/// applies it through [`ViewportOffset`] and notifies nobody.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OffsetWriteCause {
    /// A step of the user's own input: a drag, a wheel or trackpad packet,
    /// a key, an assistive scroll action.
    UserInput,
    /// Inertia the platform delivers after the user let go (trackpad
    /// momentum).
    Momentum,
    /// Motion the framework drives after a release or for the user: a
    /// fling, a ballistic or snap settle, a spring back into range, a drop
    /// autoscroll.
    Ballistic,
    /// An application request: a controller jump, a frame of its
    /// animation, a reveal, a resting place an owner picks when the motion
    /// that moved it is gone.
    Programmatic,
}

/// The one writer of a [`ScrollPosition`] made by
/// [`ScrollPosition::with_writer`].
///
/// It is not `Clone`, so a position has at most one, and not `Send`, as the
/// position it writes is not. Every pixel write names its
/// [`OffsetWriteCause`]. Each write commits the position's state before any
/// listener runs, so a listener reads the new value back and may write
/// again; a listener that panics does not stop the others, and the first
/// panic resumes once all of them ran (ADR-0287).
///
/// The methods take `&self`: the owner that holds the writer shares it
/// among its own handles, and a write that re-enters from a listener must
/// find no borrow of the writer held.
///
/// `tests/compile_fail/scroll_offset_writer_cannot_be_cloned.rs` pins the diagnostic (`tests/compile_fail.rs`).
///
/// A clone of the position cannot scroll:
///
/// `tests/compile_fail/a_position_clone_cannot_scroll.rs` pins the diagnostic (`tests/compile_fail.rs`).
pub struct ScrollOffsetWriter {
    inner: Rc<Inner>,
}

impl fmt::Debug for ScrollOffsetWriter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let pixels = self.inner.state.try_borrow().ok().map(|state| state.pixels);
        f.debug_struct("ScrollOffsetWriter")
            .field("pixels", &pixels)
            .finish_non_exhaustive()
    }
}

impl ScrollOffsetWriter {
    /// Move the offset to `pixels`, unclamped, for `cause`, withdraw the path of the run before, and
    /// notify both listener channels when it changed (epsilon-guarded: a same-value
    /// write, or a value that is not finite, changes and notifies nothing).
    ///
    /// # Panics
    ///
    /// Resumes the first panic of a listener, after every listener ran and
    /// with the new offset committed.
    pub fn set_pixels(&self, pixels: f64, cause: OffsetWriteCause) {
        let withdrawn = (self.inner.ahead.borrow_mut()).withdraw_for_another_offset();
        if !self.write(pixels, cause) && withdrawn {
            self.inner.offset_listeners.notifier().notify_listeners();
        }
    }

    /// Move the offset to `pixels` as a run does at each tick: as [`set_pixels`](Self::set_pixels)
    /// does, with the way the run goes on from there. The raster side moves the content along it
    /// while the next tick is late (ADR-0639). `None` says that nobody can tell it.
    ///
    /// # Panics
    ///
    /// As [`set_pixels`](Self::set_pixels).
    pub fn set_pixels_along(&self, pixels: f64, path: Option<PathTrack>, cause: OffsetWriteCause) {
        if path.is_none() || !pixels.is_finite() {
            self.set_pixels(pixels, cause);
            return;
        }
        // The track the content follows now stays until the layout this write asks for.
        {
            let mut ahead = self.inner.ahead.borrow_mut();
            (ahead.path, ahead.shown) = (path, None);
        }
        if !self.write(pixels, cause) {
            // A run that begins where the offset is has its way ahead to be laid out all the same.
            self.inner.offset_listeners.notifier().notify_listeners();
        }
    }

    /// Withdraw the path of a run that ended or is to be paced otherwise. The viewport lays its
    /// content out where the offset stands.
    ///
    /// # Panics
    ///
    /// Resumes the first panic of a host a mark woke, with the path withdrawn.
    pub fn withdraw_path(&self) {
        self.inner.withdraw_path();
    }

    /// Commits `pixels` and notifies; whether it changed the offset.
    fn write(&self, pixels: f64, cause: OffsetWriteCause) -> bool {
        // Every scroll step writes here, and a step allocates nothing, so the
        // write commits by hand rather than through an `Outbox`: the borrow
        // closes, with the new offset in place, before any listener runs,
        // and nothing in it can panic.
        {
            let mut state = self.inner.state.borrow_mut();
            if !pixels.is_finite() || (state.pixels - pixels).abs() <= f64::EPSILON {
                return false;
            }
            state.pixels = pixels;
            state.before_corrections = None;
        }
        self.inner.notify();
        // After the listeners: a subscriber is user code, and the state it
        // reads back is committed.
        tracing::trace!(pixels, ?cause, "scroll offset written");
        true
    }

    /// Say the same content by another offset: it now ranges over `0..=max_scroll_extent`, and
    /// what is shown stands at `pixels` of it. The owner changed what an offset means (the
    /// extent of each of its items), so nothing scrolled. As a layout that corrects the offset
    /// does, it tells the nodes that describe the position, and the viewport to lay out;
    /// listeners hear after the frame, and only of a changed extent. Values that are not finite,
    /// or an extent below 0, change nothing.
    ///
    /// # Panics
    ///
    /// Resumes the first panic of a host a mark woke, with the offset committed.
    pub fn restate(&self, pixels: f64, max_scroll_extent: f64) {
        if !(pixels.is_finite() && max_scroll_extent.is_finite() && max_scroll_extent >= 0.0) {
            return;
        }
        let _ = (self.inner.ahead.borrow_mut()).withdraw_for_another_offset();
        let extents_changed = {
            let mut state = self.inner.state.borrow_mut();
            // Before the offset, which may stand past them, pulled there by a finger.
            let (changed, _) = state.apply_content_dimensions(0.0, max_scroll_extent);
            state.pixels = pixels;
            state.before_corrections = None;
            changed
        };
        let mut recovery = flui_foundation::panic::PanicRecovery::new();
        if extents_changed {
            // No later layout proposes these extents as new ones.
            recovery.run(|| self.inner.schedule_metrics_flush());
        }
        self.inner
            .described
            .notify_listeners_with_recovery(&mut recovery.scope());
        self.inner
            .offset_listeners
            .notifier()
            .notify_listeners_with_recovery(&mut recovery.scope());
        recovery.finish();
    }

    /// Notify both listener channels once, now, whether or not anything
    /// changed: the owner changed what its listeners act on without moving
    /// the offset (new extents it applied itself, a request it queued). A
    /// coalesced post-frame flush already queued for the same change is
    /// consumed, so it does not notify a second time.
    ///
    /// # Panics
    ///
    /// Resumes the first panic of a listener, after every listener ran.
    pub fn notify(&self) {
        {
            let mut flush = self.inner.flush.borrow_mut();
            flush.metrics_dirty = false;
            flush.flush_pending = false;
        }
        self.inner.notify();
    }

    /// Record that scrolling started or stopped. Activity listeners hear the
    /// transition only: a same-value write is silent, so an owner may set
    /// it at each gesture edge. Stopping resets the user's scroll direction
    /// to `Idle`, since no drag or fling remains to have one.
    ///
    /// # Panics
    ///
    /// Resumes the first panic of an activity listener, after every one ran.
    pub fn set_is_scrolling(&self, is_scrolling: bool) {
        let inner = &self.inner;
        commit(&inner.activity, |activity, outbox| {
            // A scroll that begins is what the contact went on as.
            activity.is_held &= !is_scrolling;
            if activity.is_scrolling == is_scrolling {
                return;
            }
            activity.is_scrolling = is_scrolling;
            if !is_scrolling {
                activity.user_scroll_direction = super::ScrollDirection::Idle;
            }
            let inner = Rc::clone(inner);
            outbox.call(move || inner.activity_notifier.notify_listeners());
        });
    }

    /// Record that a contact holds the content, before it stops what moves it: the listeners that
    /// hear of the stop read [`ScrollPosition::is_held`]. A scroll that begins ends the hold.
    pub fn hold(&self) {
        self.inner.activity.borrow_mut().is_held = true;
    }

    /// Record that the contact let go. Activity listeners hear of it where the content stands still
    /// from then on.
    ///
    /// # Panics
    ///
    /// Resumes the first panic of an activity listener, after every one ran.
    pub fn release_hold(&self) {
        let inner = &self.inner;
        commit(&inner.activity, |activity, outbox| {
            if std::mem::take(&mut activity.is_held) && !activity.is_scrolling {
                let inner = Rc::clone(inner);
                outbox.call(move || inner.activity_notifier.notify_listeners());
            }
        });
    }

    /// Record the direction of the user's scroll. Activity listeners hear a
    /// change only. A direction other than `Idle` is recorded only while
    /// scrolling is underway, so "`Idle` when none is underway" holds by
    /// construction.
    ///
    /// # Panics
    ///
    /// Resumes the first panic of an activity listener, after every one ran.
    pub fn set_user_scroll_direction(&self, direction: super::ScrollDirection) {
        let inner = &self.inner;
        commit(&inner.activity, |activity, outbox| {
            if !activity.is_scrolling && direction != super::ScrollDirection::Idle {
                return;
            }
            if activity.user_scroll_direction == direction {
                return;
            }
            activity.user_scroll_direction = direction;
            let inner = Rc::clone(inner);
            outbox.call(move || inner.activity_notifier.notify_listeners());
        });
    }
}

impl ViewportOffset for ScrollPosition {
    type Layout = ScrollPositionLayout;

    fn begin_layout(&self) -> Self::Layout {
        let original = *self.inner.state.borrow();
        ScrollPositionLayout {
            original,
            proposed: original,
        }
    }

    fn accept_layout(&mut self, layout: Self::Layout) -> crate::RenderResult<()> {
        let changed = {
            let mut state = self.inner.state.borrow_mut();
            if !state.same_input(&layout.original) {
                return Err(crate::RenderError::ViewportOffsetChanged);
            }
            let changed = !state.same_input(&layout.proposed);
            *state = layout.proposed;
            changed
        };
        if changed {
            self.inner.tell_of_new_extents();
        }
        Ok(())
    }

    fn pixels(&self) -> f64 {
        self.inner.state.borrow_mut().pixels
    }

    fn has_pixels(&self) -> bool {
        true
    }

    fn apply_viewport_dimension(&mut self, viewport_dimension: f64) -> bool {
        let (changed, accepted) = {
            let mut state = self.inner.state.borrow_mut();
            let pixels = state.pixels.to_bits();
            let changed = state.apply_viewport_dimension(viewport_dimension);
            (changed, state.pixels.to_bits() == pixels)
        };
        if changed {
            self.inner.tell_of_new_extents();
        }
        accepted
    }

    fn apply_content_dimensions(&mut self, min_scroll_extent: f64, max_scroll_extent: f64) -> bool {
        let (changed, accepted) = self
            .inner
            .state
            .borrow_mut()
            .apply_content_dimensions(min_scroll_extent, max_scroll_extent);
        if changed {
            self.inner.tell_of_new_extents();
        }
        accepted
    }

    fn correct_by(&mut self, correction: f64) {
        // Only the nodes that describe it: a layout-time correction must not fire
        // listeners (ADR-0051: anchor correction is not a scroll).
        self.inner.state.borrow_mut().correct_by(correction);
        self.inner.described.notify_listeners();
    }

    fn path_ahead(&self) -> Option<PathTrack> {
        self.inner.ahead.borrow().path.clone()
    }

    fn set_posed_by_offset(&mut self, is_posed: bool) {
        self.inner.ahead.borrow_mut().is_posed = is_posed;
    }

    fn commit_track(&mut self, track: Option<Arc<ScrollTrack>>) {
        let mut ahead = self.inner.ahead.borrow_mut();
        ahead.shown.clone_from(&track);
        ahead.track = track;
    }

    fn user_scroll_direction(&self) -> ScrollDirection {
        // The activity state IS the tracked direction — the render layer
        // (`ViewportCore::layout_child_sequence` in flui-objects reading this through
        // `dyn ViewportOffset`) must see the same answer the widget layer
        // sees, or direction-dependent sliver behavior (a floating header's
        // reveal) runs on a permanently-Idle constraint.
        Self::user_scroll_direction(self)
    }

    fn add_listener(&self, listener: Rc<dyn Fn()>) {
        self.inner.offset_listeners.add(listener);
    }

    fn remove_listener(&self, listener: &Rc<dyn Fn()>) {
        if let Some(subscription) = self.inner.offset_listeners.take(listener) {
            let mut recovery = flui_foundation::panic::PanicRecovery::new();
            self.inner.notifier.inherit_failure(&mut recovery.scope());
            self.inner.at_frames.inherit_failure(&mut recovery.scope());
            self.inner
                .offset_listeners
                .notifier()
                .inherit_failure(&mut recovery.scope());
            recovery.retire(subscription);
            recovery.finish();
        }
    }
}

#[cfg(test)]
mod tests {

    use std::sync::atomic::{AtomicUsize, Ordering};

    use flui_scheduler::{OwnerFrame, UpdateScheduler};
    // Lower-crate test drives a frame through the composition-root seam
    // (ADR-0081 §4) until the raw-owner suites mount under the UI runtime's
    // root scopes (ADR-0083 6b).
    use flui_scheduler::__runtime::DriveFrame as _;

    use super::*;

    static_assertions::assert_not_impl_any!(ScrollOffsetWriter: Send, Sync);

    #[test]
    fn coalesces_multiple_apply_calls_into_one_flushed_notify() {
        let scheduler = UpdateScheduler::new();
        let handle = PostFrameHandle::new(&scheduler);

        let mut position = ScrollPosition::fixed(0.0);
        position.set_flush_handle(handle);

        let notified = Rc::new(AtomicUsize::new(0));
        let counter = Rc::clone(&notified);
        let _listening = position.listenable().listen(Rc::new(move || {
            counter.fetch_add(1, Ordering::SeqCst);
        }));

        // Three separate layout-time calls before any frame completes.
        assert!(position.apply_viewport_dimension(300.0));
        assert!(position.apply_content_dimensions(0.0, 500.0));
        assert!(position.apply_content_dimensions(0.0, 600.0));

        assert_eq!(
            notified.load(Ordering::SeqCst),
            0,
            "the flush must not fire before the frame completes"
        );

        OwnerFrame::try_new(&scheduler)
            .expect("the scheduler has no live owner frame")
            .drive_frame(flui_scheduler::Instant::now(), || {}, || {})
            .expect("live owner frame");

        assert_eq!(
            notified.load(Ordering::SeqCst),
            1,
            "three apply_* calls in one layout pass must coalesce into exactly one flushed notify"
        );
    }

    // DimensionChangePolicy -----------------------------------------------

    // `initial_page` (`_pageToUseOnStartup` wiring) -------------------------

    // set_cached_page_while_collapsed -------------------------------------
}
