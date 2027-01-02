//! The resolve transaction behind [`Image`](crate::Image)'s async dispatch.
//!
//! The resolve transaction is a cache-key subscription with these rules:
//!
//! - A rebuild whose provider carries the **same** cache key is a no-op.
//!   Provider *instance* identity is deliberately not consulted: two
//!   distinct `AssetImage`s for one path are one subscription.
//! - A key change opens a new source generation, cancels the live load and,
//!   unless [`gapless_playback`](crate::Image::gapless_playback) is set,
//!   clears the displayed frame in the same frame the swap lands. The
//!   provider's [`cached`](ImageProvider::cached) entry, any size, shows at
//!   once.
//! - A load waits for a layout: the render object writes the constraints it
//!   laid out under to the state's [`DisplayDemand`] and wakes the state,
//!   which checks after the frame what size the layout needs
//!   ([`DisplaySize`]) and loads only when the pixels shown of the current
//!   generation do not cover it (ADR-0422 §1). A change of placement,
//!   of `full_resolution` or of the device pixel ratio, a key change after
//!   the first layout, and every answer check again after their frame. A
//!   load is the provider's `DecodeJob`, run on the UI runtime's background
//!   lanes (on this thread when the host has none), or else its
//!   `resolve_async` future; either way it is one future the driver polls.
//!
//! # Which answer shows
//!
//! Every load carries the generation it was made for, and an answer of an
//! older generation is dropped (ADR-0422 §5). An answer of the current
//! generation shows when nothing of that generation is shown yet, or when
//! it covers the pixels of that generation shown on both axes and exceeds
//! them on one, so a late answer for a smaller size never replaces a larger
//! one and a gapless image shows the old source's pixels only until the new
//! source's first answer. A load also carries a ticket, so only its own
//! answer ends the load the state counts as in flight.
//!
//! An upgrade asks for the per-axis maximum of the pixels shown and the
//! step the layout needs, so an answer that keeps what it asked for covers
//! the pixels shown, exceeds them on the axis the layout grew along, and
//! shows: a `Fill` box that grows wider and shorter asks for the width it
//! needs and the height it holds.
//!
//! A first load stays in flight whatever its layout asks meanwhile, a size
//! within or past the step it asked for alike: that step is known only once
//! its answer gives the source's size, and that answer checks again, so a
//! box animated during the first load starts no load per frame, a shrink
//! does not cancel a larger request, and a growth past the step loads once
//! more after the answer.
//!
//! A failed load, or a provider that panics in `cached`, `decode_job`,
//! `resolve_async` or the future it returned, leaves the displayed frame
//! alone and records what failed: a first load, after which the generation
//! loads nothing more, or the size an upgrade asked for, after which no
//! size it covers is asked again. The panic is raised again once it is
//! recorded, as the async driver raises a task's. An upgrade answered short
//! of its size (a source whose size changed under the cache's entry), or
//! answered and not shown, refuses that size the same way. The refused
//! sizes of a generation are kept apart, a few of them, and past that
//! folded into their per-axis maximum, so failures at sizes that do not
//! cover each other are not asked again in turn. Each record is cleared
//! only by a new generation, a key change or a remount, so an offline
//! resize does not fetch on every frame.
//!
//! A provider's `cache_key` runs in `init_state` and `did_update_view`
//! without containment: its panic unwinds through that hook, as a panic in
//! a view's own code does, and records nothing; a `did_update_view` whose
//! new provider panics there keeps the old provider and its subscription.
//!
//! # Without a post-frame queue
//!
//! A context with no post-frame handle runs no check: the whole source
//! loads when the subscription starts, as every keyed image did before it
//! decoded at its layout's size, and the state warns once. A post-frame
//! queue that refuses a check (its UI runtime retired) defers the same load
//! to the next build, since the refusal comes from a layout's wake or a
//! load's own task, where provider code must not run.
//!
//! # Cancellation
//!
//! A key change, a new load of the same generation and `dispose` drop the
//! live load's `TaskToken`, which cancels it outright: the future is
//! dropped, not merely ignored. (What that does to a *shared* load is the
//! provider's business: for the built-in providers the image cache keeps
//! loading a source another widget still awaits.) A new load is started
//! before the one it replaces is dropped, so it joins the cache's load in
//! flight instead of following its cancellation. A future whose destructor
//! panics as it is cancelled has its panic raised once the step that
//! cancelled it has finished: a key change still shows the new source's
//! cached entry and registers its check. A future that ends is destroyed
//! under the containment of its last poll: a destructor that panics after an
//! answer fails the load as a panic in the future does, and one that panics
//! after the poll panicked leaves the poll's panic the one raised.

use std::cell::{Cell, RefCell};
use std::future::Future;
use std::pin::Pin;
use std::rc::{Rc, Weak};
use std::task::{Context, Poll};

use super::image::Placement;
use flui_foundation::panic::{CaughtPanic, FirstPanic, catch};
use flui_objects::DisplayDemand;
use flui_painting::paint::{DecodedImage, ImageRequest};
use flui_platform::executor::SpawnError;
use flui_platform::http::HttpCapability;
use flui_rendering::pipeline::PipelineCell;
use flui_scheduler::{AsyncDriver, PostFrameHandle, TaskToken};
use flui_view::LifecycleContext;
use flui_view::background::{BackgroundCapability, BackgroundError};
use flui_view::prelude::LifecycleContextExt as _;
use flui_view::{RebuildHandle, RebuildReason};

use super::cache_key::ImageCacheKey;
use super::display_size::{DisplaySize, RetainedSize};
use super::provider::{ImageProvider, ImageProviderError, ImageServices};

/// What a load answers, polled on the owner thread.
type Answer = Pin<Box<dyn Future<Output = Answered>>>;

/// A load's answer: the pixels, or why it has none.
type Answered = Result<DecodedImage, ImageProviderError>;

/// A load's answer polled under containment: a panic in the provider's
/// future ends it as a [`CaughtPanic`], so the state records the failure
/// before the panic is raised again.
///
/// The future is destroyed in the poll that ends it, under the collector
/// that holds that poll's panic: a destructor that panics after the future
/// answered fails the load in place of its answer, and one that panics after
/// the poll panicked leaves the poll's panic the first.
struct ContainedAnswer(Option<Answer>);

impl Future for ContainedAnswer {
    type Output = Result<Answered, CaughtPanic>;

    fn poll(mut self: Pin<&mut Self>, ctx: &mut Context<'_>) -> Poll<Self::Output> {
        let answer = self
            .0
            .as_mut()
            .expect("BUG: a load is not polled after it ended");
        let mut first = FirstPanic::new();
        let polled = first.contain(|| answer.as_mut().poll(ctx));
        if let Some(Poll::Pending) = polled {
            return Poll::Pending;
        }
        first.retire(self.0.take());
        Poll::Ready(match (polled, first.into_caught()) {
            (_, Some(panic)) => Err(panic),
            (Some(Poll::Ready(answered)), None) => Ok(answered),
            (Some(Poll::Pending) | None, None) => {
                unreachable!("BUG: a poll that ended without a panic answered")
            }
        })
    }
}

/// Pixels on show, and the source generation they were answered for.
#[derive(Debug)]
struct DisplayedPixels {
    decoded: DecodedImage,
    generation: u64,
}

/// The load the state counts as in flight.
#[derive(Debug, Clone, Copy)]
struct Loading {
    /// Matches the load's answer to this record.
    ticket: u64,
    /// The size it was asked to keep, when the source's size was known.
    size: Option<(u32, u32)>,
}

/// A load the check is to start.
#[derive(Debug, Clone, Copy)]
enum Due {
    /// The first of its generation, before the source's size is known.
    First,
    /// An upgrade over the pixels shown.
    Upgrade {
        /// The size asked: the per-axis maximum of `held` and the size the
        /// layout needs, so an answer that keeps it also covers the pixels
        /// shown and is published.
        ask: (u32, u32),
        /// The pixels shown, which the request keeps on each axis.
        held: RetainedSize,
    },
}

/// Whether `held` is at least `need` on each axis.
fn covers(held: (u32, u32), need: (u32, u32)) -> bool {
    held.0 >= need.0 && held.1 >= need.1
}

/// The per-axis maximum of `a` and `b`.
fn per_axis_max(a: (u32, u32), b: (u32, u32)) -> (u32, u32) {
    (a.0.max(b.0), a.1.max(b.1))
}

/// How many refused sizes [`RefusedSizes`] keeps apart before it folds them.
const REFUSED_KEPT: usize = 4;

/// The upgrade sizes of one generation that failed, panicked, were answered
/// short of their size or were answered and not shown: a size one of them
/// covers is not asked again.
///
/// A size covered by another is not kept, so the record holds sizes none of
/// which covers another. Past [`REFUSED_KEPT`] of them it folds them into
/// their per-axis maximum, which refuses at least what failed and keeps the
/// record to that many sizes. A generation whose loads keep failing at sizes
/// that do not cover each other so asks each of them once.
#[derive(Debug, Default)]
struct RefusedSizes(Vec<(u32, u32)>);

impl RefusedSizes {
    /// Whether a refused size covers `need`.
    fn covers(&self, need: (u32, u32)) -> bool {
        self.0.iter().any(|&size| covers(size, need))
    }

    /// Records `size` as refused.
    fn record(&mut self, size: (u32, u32)) {
        if self.covers(size) {
            return;
        }
        self.0.retain(|&kept| !covers(size, kept));
        if self.0.len() < REFUSED_KEPT {
            self.0.push(size);
            return;
        }
        let folded = self.0.drain(..).fold(size, per_axis_max);
        self.0.push(folded);
    }

    /// How many sizes the record keeps apart.
    fn len(&self) -> usize {
        self.0.len()
    }
}

/// One owner for what the widget shows and what it may still publish.
#[derive(Debug, Default)]
struct Resolution {
    /// The source generation loads are made for; a key change and `dispose`
    /// open the next.
    generation: u64,
    /// The pixels on show, of this generation or, while a gapless image
    /// waits for its new source, of an older one. `None` is the empty-box
    /// placeholder.
    shown: Option<DisplayedPixels>,
    loading: Option<Loading>,
    /// Whether the first load of this generation failed: nothing more is
    /// asked of it.
    first_failed: bool,
    /// The upgrade sizes of this generation not asked again.
    refused_sizes: RefusedSizes,
    /// The last ticket handed out.
    tickets: u64,
}

/// What [`Resolution::publish`] did with an answer.
#[must_use = "the released pixels are dropped by the caller, after the borrow ends"]
struct PublishOutcome {
    /// Whether the answer shows.
    shows: bool,
    /// What the resolution let go of: the pixels the answer replaced, or the
    /// answer itself when it does not show.
    released: Option<DecodedImage>,
}

impl PublishOutcome {
    /// An answer that does not show.
    fn dropped(decoded: DecodedImage) -> Self {
        Self {
            shows: false,
            released: Some(decoded),
        }
    }
}

/// The width and height of `decoded`'s pixels.
fn dimensions(decoded: &DecodedImage) -> (u32, u32) {
    (decoded.pixels.width(), decoded.pixels.height())
}

impl Resolution {
    /// The pixels shown of the current generation.
    fn current(&self) -> Option<&DecodedImage> {
        self.shown
            .as_ref()
            .filter(|shown| shown.generation == self.generation)
            .map(|shown| &shown.decoded)
    }

    /// Whether a load is due for `wanted`, and the size it keeps when the
    /// source's size is known.
    fn due(&self, wanted: DisplaySize) -> Option<Due> {
        let Some(shown) = self.current() else {
            // Nothing of this generation yet: the first load, unless it
            // failed or one is in flight. The step that one asked for is
            // known only once its answer gives the source's size, so it is
            // kept whatever `wanted` is now; its answer checks again.
            return (!self.first_failed && self.loading.is_none()).then_some(Due::First);
        };
        let need = wanted.decode_size(shown.source_size);
        let held = dimensions(shown);
        let asked = self
            .loading
            .and_then(|loading| loading.size)
            .is_some_and(|size| covers(size, need));
        if covers(held, need) || self.refused_sizes.covers(need) || asked {
            return None;
        }
        Some(Due::Upgrade {
            ask: per_axis_max(held, need),
            held: RetainedSize {
                source: shown.source_size,
                pixels: held,
            },
        })
    }

    /// Ends the load `ticket` names, if it is still the one in flight.
    fn end_load(&mut self, ticket: u64) {
        if self.loading.is_some_and(|loading| loading.ticket == ticket) {
            self.loading = None;
        }
    }

    /// Publishes `decoded`, answered for `generation` to a load asked to keep
    /// `size`: it shows when nothing of `generation` is shown, or when it
    /// covers the pixels shown on both axes and exceeds them on one. An
    /// upgrade answered short of `size`, or not shown, refuses `size`, so a
    /// later check does not ask it again.
    fn publish(
        &mut self,
        generation: u64,
        size: Option<(u32, u32)>,
        decoded: DecodedImage,
    ) -> PublishOutcome {
        if generation != self.generation {
            return PublishOutcome::dropped(decoded);
        }
        let answer = dimensions(&decoded);
        let shows = self
            .current()
            .is_none_or(|shown| decoded.covers(dimensions(shown)) && answer != dimensions(shown));
        if let Some(size) = size
            && !(shows && decoded.covers(size))
        {
            self.refused_sizes.record(size);
        }
        if !shows {
            return PublishOutcome::dropped(decoded);
        }
        let replaced = self.shown.replace(DisplayedPixels {
            decoded,
            generation,
        });
        PublishOutcome {
            shows: true,
            released: replaced.map(|shown| shown.decoded),
        }
    }

    /// Records the failure of a load of `generation` asked to keep `size`;
    /// returns whether it was of the current generation.
    fn fail(&mut self, generation: u64, size: Option<(u32, u32)>) -> bool {
        if generation != self.generation {
            return false;
        }
        match size {
            Some(size) => self.refused_sizes.record(size),
            None => self.first_failed = true,
        }
        true
    }

    /// Opens the next generation, keeping the pixels shown only when
    /// `keep_shown`; returns the pixels it stopped showing.
    fn next_generation(&mut self, keep_shown: bool) -> Option<DisplayedPixels> {
        self.generation += 1;
        self.loading = None;
        self.first_failed = false;
        self.refused_sizes = RefusedSizes::default();
        if keep_shown { None } else { self.shown.take() }
    }
}

/// The view's configuration the check reads.
#[derive(Debug)]
struct Source {
    /// The provider the live subscription resolves through.
    provider: Rc<dyn ImageProvider>,
    /// The key the live subscription was created for. `None` means no async
    /// subscription: either nothing has been resolved yet, or the provider is
    /// synchronous.
    key: Option<ImageCacheKey>,
    /// Whether to keep the previous frame across a key change.
    gapless_playback: bool,
}

/// The state a load's answer and the post-frame check reach: shared with
/// them through a [`Weak`], so neither keeps a disposed widget's state.
/// Owner-thread state (ADR-0323 §1): every borrow ends before code this
/// module does not own runs (a provider's method, a load's future or its
/// `Drop`, a rebuild, a post-frame registration, a log event).
struct Core {
    /// Schedules the owning element's rebuild when an answer shows.
    handle: RebuildHandle,
    /// Where the check is registered; `None` without one, where the whole
    /// source loads when the subscription starts.
    post_frame: Option<PostFrameHandle>,
    /// The ratio the check reads where no `MediaQuery` is above the image.
    pipeline: Option<PipelineCell>,
    /// Polls the loads.
    driver: Option<AsyncDriver>,
    /// The UI runtime's background lanes and image cache and the host's HTTP
    /// client; without lanes, decode jobs run on this thread.
    services: ImageServices,
    /// Where the render object writes the constraints it laid out under.
    demand: DisplayDemand,
    /// The level this image's cache loads wait at: prefetch until the render
    /// object is painted, visible from then on (ADR-0431); visible from the
    /// start without a post-frame queue, where no check would raise it.
    #[cfg(feature = "images")]
    priority: flui_assets::SharedPriority,
    source: RefCell<Source>,
    placement: Cell<Placement>,
    full_resolution: Cell<bool>,
    /// The device pixel ratio the last build read from `MediaQuery`, one
    /// where it read a ratio that is not finite and positive.
    media_ratio: Cell<Option<f64>>,
    resolution: RefCell<Resolution>,
    /// Cancels the live load on drop.
    token: RefCell<Option<TaskToken>>,
    /// Whether a check waits for the end of a frame, so a frame registers
    /// one however many wakes it brings.
    check_registered: Cell<bool>,
    /// Whether the post-frame queue refused a check, so the next build
    /// loads the whole source in its place.
    load_at_build: Cell<bool>,
    /// Whether the state has warned that it loads without a check.
    warned_unchecked: Cell<bool>,
}

/// Owns one `Image` widget's subscription to a cache key and the size its
/// layout needs.
///
/// Lives in the widget's `ViewState`, so it is created with the state and
/// dropped on unmount. Not `Clone`: the subscription is the state's.
pub(super) struct ImageResolver {
    core: Rc<Core>,
}

impl std::fmt::Debug for ImageResolver {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Read under the borrows and written after them: the formatter's
        // writer is the caller's code, which may call back here.
        let key = self.core.source.borrow().key.clone();
        let (generation, has_frame, loading, first_failed, refused) = {
            let resolution = self.core.resolution.borrow();
            (
                resolution.generation,
                resolution.shown.is_some(),
                resolution.loading.is_some(),
                resolution.first_failed,
                resolution.refused_sizes.len(),
            )
        };
        f.debug_struct("ImageResolver")
            .field("key", &key)
            .field("generation", &generation)
            .field("has_frame", &has_frame)
            .field("loading", &loading)
            .field("first_failed", &first_failed)
            .field("refused", &refused)
            .finish_non_exhaustive()
    }
}

/// The parts of an `Image` the resolver reads.
pub(super) struct ResolverView {
    pub(super) provider: Rc<dyn ImageProvider>,
    pub(super) gapless_playback: bool,
    pub(super) placement: Placement,
    pub(super) full_resolution: bool,
}

impl ImageResolver {
    /// A resolver for `view` holding the capabilities it loads with, all
    /// acquired here, and a display demand whose wake checks after the
    /// frame. Nothing is resolved until [`init`](Self::init) runs.
    pub(super) fn new(view: ResolverView, ctx: &dyn LifecycleContext) -> Self {
        let post_frame = ctx.post_frame_handle();
        #[cfg(feature = "images")]
        let priority = flui_assets::SharedPriority::new(if post_frame.is_some() {
            flui_assets::LoadPriority::Prefetch
        } else {
            flui_assets::LoadPriority::Visible
        });
        #[cfg(feature = "images")]
        let services = services(ctx).priority(priority.clone());
        #[cfg(not(feature = "images"))]
        let services = services(ctx);
        let core = Rc::new(Core {
            handle: ctx.rebuild_handle(),
            post_frame,
            pipeline: ctx.pipeline_owner(),
            driver: ctx.async_driver(),
            services,
            demand: DisplayDemand::new(),
            #[cfg(feature = "images")]
            priority,
            source: RefCell::new(Source {
                provider: view.provider,
                key: None,
                gapless_playback: view.gapless_playback,
            }),
            placement: Cell::new(view.placement),
            full_resolution: Cell::new(view.full_resolution),
            media_ratio: Cell::new(None),
            resolution: RefCell::new(Resolution::default()),
            token: RefCell::new(None),
            check_registered: Cell::new(false),
            load_at_build: Cell::new(false),
            warned_unchecked: Cell::new(false),
        });
        let woken = Rc::downgrade(&core);
        core.demand.set_wake(Some(Rc::new(move || {
            if let Some(core) = woken.upgrade() {
                Core::register_check(&core);
            }
        })));
        Self { core }
    }

    /// Start the first resolve: the provider's cached entry shows at once;
    /// a load waits for the first layout.
    pub(super) fn init(&mut self) {
        // The provider's `cache_key` is its code: no borrow is held over it.
        let provider = Rc::clone(&self.core.source.borrow().provider);
        let key = provider.cache_key();
        Core::start(&self.core, key);
    }

    /// Re-resolve only when the *cache key* changes, not when the provider
    /// instance does.
    pub(super) fn did_update(&mut self, provider: Rc<dyn ImageProvider>, gapless_playback: bool) {
        let key = provider.cache_key();
        let (unchanged, replaced) = {
            let mut source = self.core.source.borrow_mut();
            source.gapless_playback = gapless_playback;
            (
                source.key == key,
                std::mem::replace(&mut source.provider, provider),
            )
        };
        // The replaced provider's `Drop` is its code: it runs after the
        // borrow ends, and a panic there is held until the new key has
        // started, so the new provider never loads for the old key's
        // generation.
        let mut first = FirstPanic::new();
        first.retire(replaced);
        if !unchanged {
            first.contain(|| Core::start(&self.core, key));
        }
        first.resume();
    }

    /// Take the placement, `full_resolution` and the device pixel ratio a
    /// build reads; a change checks the size again after the frame. A check
    /// the post-frame queue refused loads the whole source here instead.
    pub(super) fn apply(
        &mut self,
        placement: Placement,
        full_resolution: bool,
        media_ratio: Option<f64>,
    ) {
        let core = &self.core;
        // A NaN never equals itself: stored as it is, it would check again
        // after every build.
        let media_ratio = media_ratio.map(device_ratio);
        // Each is stored whatever the others did.
        let placed = core.placement.replace(placement) != placement;
        let resolved = core.full_resolution.replace(full_resolution) != full_resolution;
        let rated = core.media_ratio.replace(media_ratio) != media_ratio;
        if core.load_at_build.take() {
            Core::load_unchecked(core);
        }
        if placed || resolved || rated {
            Core::register_check(core);
        }
    }

    /// The frame to display right now.
    pub(super) fn frame(&self) -> Option<DecodedImage> {
        self.core
            .resolution
            .borrow()
            .shown
            .as_ref()
            .map(|shown| shown.decoded.clone())
    }

    /// The record the render object writes its layout's constraints to.
    pub(super) fn demand(&self) -> &DisplayDemand {
        &self.core.demand
    }

    /// Whether this resolver holds a subscription at all: false for a
    /// provider that opted out of async resolution, whose widget resolves
    /// inline on every build instead. Read in `build`, where re-asking the
    /// provider for its key would allocate one every frame.
    pub(super) fn is_subscribed(&self) -> bool {
        self.core.source.borrow().key.is_some()
    }

    /// Cancel the load and retire its generation, so an answer already in
    /// flight cannot publish into a disposed state.
    pub(super) fn dispose(&mut self) {
        let core = &self.core;
        core.source.borrow_mut().key = None;
        let replaced = core.resolution.borrow_mut().next_generation(true);
        drop(replaced);
        let cancelled = core.token.borrow_mut().take();
        core.demand.set_wake(None);
        // The cancelled future's destructor is the provider's code, and the
        // last step: a panic there leaves the state retired.
        drop(cancelled);
    }
}

/// `ratio` where it is finite and positive, else one (ADR-0422 §2).
fn device_ratio(ratio: f64) -> f64 {
    if ratio.is_finite() && ratio > 0.0 {
        ratio
    } else {
        1.0
    }
}

/// The UI runtime's lanes and image cache, the host's HTTP client and asset
/// bundle, as `ctx` provides them.
fn services(ctx: &dyn LifecycleContext) -> ImageServices {
    let mut services = ImageServices::new();
    match ctx.capability::<BackgroundCapability>() {
        Ok(background) => services = services.with_background(background),
        Err(unsupported) => tracing::debug!(
            %unsupported,
            "Image: no background lanes; decode jobs run on the owner thread"
        ),
    }
    match ctx.capability::<HttpCapability>() {
        Ok(http) => services = services.with_http(http),
        Err(unsupported) => tracing::debug!(
            %unsupported,
            "Image: no HTTP client; a network image fails to load"
        ),
    }
    #[cfg(feature = "images")]
    match ctx.capability::<flui_assets::ImageCacheCapability>() {
        Ok(cache) => services = services.with_image_cache(cache),
        Err(unsupported) => tracing::debug!(
            %unsupported,
            "Image: no image cache; an asset or network image fails to load, and a memory or file image decodes again for each request"
        ),
    }
    #[cfg(feature = "images")]
    match ctx.capability::<flui_platform::assets::AssetBundleCapability>() {
        Ok(bundle) => services = services.with_asset_bundle(bundle),
        Err(unsupported) => tracing::debug!(
            %unsupported,
            "Image: no asset bundle; an asset image fails to load"
        ),
    }
    services
}

/// Ends its load's record when the load's future is dropped unanswered:
/// cancelled, or unwound by a panic in the provider's future.
struct LoadEnd {
    core: Weak<Core>,
    ticket: u64,
}

impl Drop for LoadEnd {
    fn drop(&mut self) {
        if let Some(core) = self.core.upgrade() {
            core.resolution.borrow_mut().end_load(self.ticket);
        }
    }
}

impl Core {
    /// Open a new generation for `key`, cancel the live load, and show the
    /// provider's cached entry. A `None` key is a provider that has opted out
    /// of async resolution: the widget resolves synchronously on every build
    /// instead.
    fn start(this: &Rc<Self>, key: Option<ImageCacheKey>) {
        let (provider, gapless) = {
            let mut source = this.source.borrow_mut();
            source.key.clone_from(&key);
            (Rc::clone(&source.provider), source.gapless_playback)
        };
        let (generation, replaced) = {
            let mut resolution = this.resolution.borrow_mut();
            let replaced = resolution.next_generation(gapless);
            (resolution.generation, replaced)
        };
        drop(replaced);
        // The cancelled future's destructor is the provider's code: a panic
        // there is held until the new source has started, which a key that
        // is already recorded would never start again.
        let cancelled = this.token.borrow_mut().take();
        let mut first = FirstPanic::new();
        first.retire(cancelled);
        if key.is_some() {
            first.contain(|| Self::subscribe(this, &provider, generation));
        }
        first.resume();
    }

    /// Show `provider`'s cached entry for `generation`, and load or check
    /// what the layout needs.
    fn subscribe(this: &Rc<Self>, provider: &Rc<dyn ImageProvider>, generation: u64) {
        // Whatever size the cache keeps shows in this very frame, with no
        // placeholder; the check asks for more once a layout says how much.
        let any = ImageRequest::new(|_| (1, 1));
        match catch(|| provider.cached(&this.services, &any)) {
            Ok(Some(hit)) => {
                let publish_outcome = this.resolution.borrow_mut().publish(generation, None, hit);
                drop(publish_outcome.released);
            }
            Ok(None) => {}
            Err(panic) => {
                // A provider that panics loads nothing more of this source.
                let _current = this.resolution.borrow_mut().fail(generation, None);
                panic.raise();
            }
        }
        if this.post_frame.is_none() {
            Self::load_unchecked(this);
            return;
        }
        // Before the first layout the layout's wake asks; after it, the
        // check runs at the end of this frame.
        if this.demand.constraints().is_some() {
            Self::register_check(this);
        }
    }

    /// The device pixel ratio the image is shown at: the `MediaQuery`'s,
    /// else the pipeline's, else one; one also for a ratio that is not
    /// finite and positive.
    fn ratio(&self) -> f64 {
        // `apply` stores the `MediaQuery`'s ratio already read as one where it
        // is not finite and positive; a `DevicePixelRatio` is finite and
        // positive by construction.
        self.media_ratio
            .get()
            .or_else(|| {
                self.pipeline
                    .as_ref()
                    .map(|pipeline| pipeline.device_pixel_ratio().get())
            })
            .unwrap_or(1.0)
    }

    /// Run the check after the frame under way, once however often asked
    /// within it. A registration asks for no frame (ADR-0367): a wake comes
    /// from a layout and an answer schedules a rebuild, so a frame runs.
    ///
    /// Without a post-frame handle no check runs: `start` loaded the whole
    /// source, which covers every layout. A queue that refuses the check
    /// (its UI runtime retired) gets the same load at the next build: a
    /// registration comes from a layout's wake or from a load's own task,
    /// where a provider's code must not run and the live load's token must
    /// not be replaced, and a retired runtime that builds no more shows
    /// nothing a load could give it.
    fn register_check(this: &Rc<Self>) {
        if this.check_registered.replace(true) {
            return;
        }
        let Some(post_frame) = &this.post_frame else {
            this.check_registered.set(false);
            return;
        };
        let checked = Rc::downgrade(this);
        let registered = post_frame.schedule(move |_| {
            if let Some(core) = checked.upgrade() {
                Self::check(&core);
            }
        });
        if registered.is_err() {
            this.check_registered.set(false);
            this.load_at_build.set(true);
        }
    }

    /// Load the whole source, if nothing shown or in flight covers it, where
    /// no check can run after the frame; warn once per state.
    fn load_unchecked(this: &Rc<Self>) {
        if !this.warned_unchecked.replace(true) {
            tracing::warn!(
                "Image: no post-frame queue runs checks for this BuildContext; the whole \
                 source loads, whatever size the layout shows"
            );
        }
        Self::load_due(this, DisplaySize::Full);
    }

    /// After a frame: load what the last layout needs, if nothing shown or
    /// in flight covers it.
    fn check(this: &Rc<Self>) {
        this.check_registered.set(false);
        // Painted: shown in the viewport, so the load in flight and every
        // later one wait ahead of the prefetched images (ADR-0431). Set
        // before the load below starts, so a first load starts visible.
        #[cfg(feature = "images")]
        if this.demand.painted() {
            this.priority.set(flui_assets::LoadPriority::Visible);
        }
        let Some(constraints) = this.demand.constraints() else {
            return;
        };
        let wanted = DisplaySize::of(
            constraints,
            this.ratio(),
            this.placement.get(),
            this.full_resolution.get(),
        );
        Self::load_due(this, wanted);
    }

    /// Load `wanted` for the current generation of a live subscription, if
    /// nothing shown or in flight covers it and no failure refuses it.
    fn load_due(this: &Rc<Self>, wanted: DisplaySize) {
        let (provider, subscribed) = {
            let source = this.source.borrow();
            (Rc::clone(&source.provider), source.key.is_some())
        };
        if !subscribed {
            return;
        }
        let (generation, due) = {
            let resolution = this.resolution.borrow();
            (resolution.generation, resolution.due(wanted))
        };
        if let Some(due) = due {
            let (request, size) = match due {
                Due::First => (wanted.request(None), None),
                Due::Upgrade { ask, held } => (wanted.request(Some(held)), Some(ask)),
            };
            Self::load(this, &provider, generation, &request, size);
        }
    }

    /// Start a load of `request` for `generation`, keeping `size` when the
    /// source's size is known, and cancel the one it replaces after it
    /// started. A provider that panics while it builds the load, or in the
    /// future it returned, records the load as failed before its panic is
    /// raised again.
    fn load(
        this: &Rc<Self>,
        provider: &Rc<dyn ImageProvider>,
        generation: u64,
        request: &ImageRequest,
        size: Option<(u32, u32)>,
    ) {
        let Some(driver) = this.driver.clone() else {
            // No binding installed a driver: nothing will ever poll the load.
            tracing::warn!(
                "Image: no async driver on this BuildContext; the image load will \
                 never be polled. Is the tree bound to a binding?"
            );
            return;
        };
        let answer = match catch(|| answer(provider, &this.services, request)) {
            Ok(answer) => answer,
            Err(panic) => {
                let _current = this.resolution.borrow_mut().fail(generation, size);
                panic.raise();
            }
        };
        let ticket = {
            let mut resolution = this.resolution.borrow_mut();
            resolution.tickets += 1;
            let ticket = resolution.tickets;
            resolution.loading = Some(Loading { ticket, size });
            ticket
        };
        let end = LoadEnd {
            core: Rc::downgrade(this),
            ticket,
        };
        let token = driver.spawn_local_eager(Box::pin(async move {
            let answered = ContainedAnswer(Some(answer)).await;
            let raised = match end.core.upgrade() {
                Some(core) => Self::settle(&core, generation, ticket, size, answered),
                None => answered.err(),
            };
            drop(end);
            if let Some(panic) = raised {
                panic.raise();
            }
        }));
        let replaced = this.token.replace(token);
        drop(replaced);
    }

    /// Take a load's answer: show it if it is of the current generation and
    /// covers and exceeds what that generation shows, record a failure, and
    /// check again after the frame. Hands back the panic of a provider's
    /// future, recorded as a failure, for the load to raise.
    fn settle(
        this: &Rc<Self>,
        generation: u64,
        ticket: u64,
        size: Option<(u32, u32)>,
        answered: Result<Answered, CaughtPanic>,
    ) -> Option<CaughtPanic> {
        match answered {
            Ok(Ok(decoded)) => {
                let PublishOutcome { shows, released } = {
                    let mut resolution = this.resolution.borrow_mut();
                    resolution.end_load(ticket);
                    resolution.publish(generation, size, decoded)
                };
                drop(released);
                if shows {
                    this.handle.schedule(RebuildReason::AsyncCompletion);
                }
                // The answer may be for the constraints of an earlier
                // layout: the check asks for what the last one needs.
                Self::register_check(this);
                None
            }
            Ok(Err(err)) => {
                let current = {
                    let mut resolution = this.resolution.borrow_mut();
                    resolution.end_load(ticket);
                    resolution.fail(generation, size)
                };
                if current {
                    // Neither `?provider` nor `%err`: the provider's `Debug`
                    // holds the file path or URL, and the error's `Display`
                    // interpolates it. For a user-picked photo that is their
                    // data.
                    tracing::warn!(
                        error_kind = err.kind(),
                        "image provider failed to resolve asynchronously; showing what \
                         was shown"
                    );
                }
                None
            }
            Err(panic) => {
                {
                    let mut resolution = this.resolution.borrow_mut();
                    resolution.end_load(ticket);
                    let _current = resolution.fail(generation, size);
                }
                Some(panic)
            }
        }
    }
}

/// The load of `provider` for `request`: its decode job on the background
/// lanes (or, without them, on this thread), else its own future.
fn answer(
    provider: &Rc<dyn ImageProvider>,
    services: &ImageServices,
    request: &ImageRequest,
) -> Answer {
    let Some(job) = provider.decode_job(request) else {
        return provider.resolve_async(services, request);
    };
    let provider = Rc::clone(provider);
    let request = request.clone();
    let on_lanes = job.run(services.background().cloned());
    Box::pin(async move {
        match on_lanes.await {
            // A lane too full, or unable, to take a step would leave the
            // image blank for as long as its key lives: run a fresh job on
            // this thread instead.
            Err(ImageProviderError::Background(BackgroundError::Refused(
                SpawnError::Saturated | SpawnError::Unavailable,
            ))) => {
                tracing::debug!(
                    "Image: a background lane refused the decode; it runs on the owner thread"
                );
                match provider.decode_job(&request) {
                    Some(job) => job.run(None).await,
                    None => provider.resolve().map(DecodedImage::full),
                }
            }
            answer => answer,
        }
    })
}

#[cfg(test)]
mod tests {
    //! The publish rules of [`Resolution`], which a widget test reaches only through a
    //! provider's answer: a load the widget cancelled never answers, so the generation guard
    //! is pinned here.

    use flui_painting::paint::{DecodedImage, Image};

    use super::{RefusedSizes, Resolution, device_ratio};

    fn decoded(width: u32, height: u32) -> DecodedImage {
        DecodedImage::new(
            Image::from_rgba8(width, height, vec![255; (width * height * 4) as usize]),
            (400, 300),
        )
    }

    fn shown(resolution: &Resolution) -> Option<(u32, u32)> {
        resolution
            .shown
            .as_ref()
            .map(|shown| (shown.decoded.pixels.width(), shown.decoded.pixels.height()))
    }

    /// Whether `resolution` shows `answer`, published for `generation` to a load asked to keep
    /// `size`.
    fn shows(
        resolution: &mut Resolution,
        generation: u64,
        size: Option<(u32, u32)>,
        answer: DecodedImage,
    ) -> bool {
        resolution.publish(generation, size, answer).shows
    }

    #[test]
    fn a_late_answer_of_an_older_generation_is_dropped() {
        let mut resolution = Resolution::default();
        let old = resolution.generation;
        let _replaced = resolution.next_generation(false);
        let current = resolution.generation;
        assert!(shows(&mut resolution, current, None, decoded(8, 4)));
        assert!(!shows(&mut resolution, old, None, decoded(30, 20)));
        assert_eq!(shown(&resolution), Some((8, 4)));
        assert!(!resolution.fail(old, Some((60, 40))));
        assert!(
            !resolution.first_failed && resolution.refused_sizes.len() == 0,
            "an old failure records nothing"
        );
    }

    #[test]
    fn an_answer_shows_only_when_it_covers_and_exceeds_what_its_generation_shows() {
        let mut resolution = Resolution::default();
        let generation = resolution.generation;
        assert!(shows(&mut resolution, generation, None, decoded(100, 75)));
        assert!(
            !shows(&mut resolution, generation, None, decoded(50, 37)),
            "smaller"
        );
        assert!(
            !shows(&mut resolution, generation, None, decoded(100, 75)),
            "the same size"
        );
        assert!(
            !shows(&mut resolution, generation, None, decoded(120, 60)),
            "wider but shorter"
        );
        assert_eq!(shown(&resolution), Some((100, 75)));
        assert!(
            shows(&mut resolution, generation, None, decoded(100, 107)),
            "as wide and taller"
        );
        assert_eq!(shown(&resolution), Some((100, 107)));
        assert_eq!(resolution.refused_sizes.len(), 0);
    }

    #[test]
    fn a_publication_releases_what_it_replaced_or_did_not_show() {
        let mut resolution = Resolution::default();
        let generation = resolution.generation;
        let first = resolution.publish(generation, None, decoded(100, 75));
        assert!(first.shows && first.released.is_none());
        let larger = resolution.publish(generation, None, decoded(200, 150));
        assert_eq!(
            larger.released.as_ref().map(super::dimensions),
            Some((100, 75)),
            "the replaced pixels"
        );
        let smaller = resolution.publish(generation, None, decoded(50, 37));
        assert_eq!(
            smaller.released.as_ref().map(super::dimensions),
            Some((50, 37)),
            "the answer not shown"
        );
    }

    #[test]
    fn a_gapless_generation_shows_its_first_answer_whatever_its_size() {
        let mut resolution = Resolution::default();
        let first = resolution.generation;
        assert!(shows(&mut resolution, first, None, decoded(100, 75)));
        let _kept = resolution.next_generation(true);
        assert_eq!(shown(&resolution), Some((100, 75)), "the old pixels hold");
        let next = resolution.generation;
        assert!(shows(&mut resolution, next, None, decoded(20, 10)));
        assert_eq!(shown(&resolution), Some((20, 10)));
    }

    #[test]
    fn an_answer_short_of_its_step_records_the_step() {
        let mut resolution = Resolution::default();
        let generation = resolution.generation;
        assert!(shows(&mut resolution, generation, None, decoded(100, 75)));
        assert!(shows(
            &mut resolution,
            generation,
            Some((337, 253)),
            decoded(200, 150)
        ));
        assert!(resolution.refused_sizes.covers((337, 253)));
    }

    #[test]
    fn an_upgrade_answered_and_not_shown_refuses_its_size() {
        let mut resolution = Resolution::default();
        let generation = resolution.generation;
        assert!(shows(&mut resolution, generation, None, decoded(100, 107)));
        assert!(!shows(
            &mut resolution,
            generation,
            Some((200, 54)),
            decoded(200, 54)
        ));
        assert!(resolution.refused_sizes.covers((200, 54)));
    }

    #[test]
    fn refused_sizes_keep_apart_until_the_bound_and_then_fold() {
        let mut refused_sizes = RefusedSizes::default();
        refused_sizes.record((200, 100));
        refused_sizes.record((100, 200));
        refused_sizes.record((150, 50));
        assert_eq!(refused_sizes.len(), 2, "a size another covers is not kept");
        assert!(
            !refused_sizes.covers((150, 150)),
            "neither covers both axes"
        );
        refused_sizes.record((300, 300));
        assert_eq!(
            refused_sizes.len(),
            1,
            "a size that covers the others replaces them"
        );

        let mut refused_sizes = RefusedSizes::default();
        for size in [(10, 50), (20, 40), (30, 30), (40, 20)] {
            refused_sizes.record(size);
        }
        assert_eq!(refused_sizes.len(), super::REFUSED_KEPT);
        assert!(!refused_sizes.covers((40, 50)));
        refused_sizes.record((50, 10));
        assert_eq!(refused_sizes.len(), 1, "past the bound the sizes fold");
        assert!(refused_sizes.covers((50, 50)), "their per-axis maximum");
    }

    #[test]
    fn a_device_ratio_is_kept_where_it_is_finite_and_positive() {
        for (ratio, read) in [
            (0.5, 0.5),
            (2.0, 2.0),
            (0.0, 1.0),
            (-2.0, 1.0),
            (f64::INFINITY, 1.0),
        ] {
            assert_eq!(device_ratio(ratio), read, "{ratio}");
        }
        assert_eq!(device_ratio(f64::NAN), 1.0, "NaN");
    }
}
