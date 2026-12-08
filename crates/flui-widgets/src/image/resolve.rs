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
//! it is larger on an axis than the pixels of that generation shown, so a
//! late answer for a smaller size never replaces a larger one and a
//! gapless image shows the old source's pixels only until the new source's
//! first answer. A load also carries a ticket, so only its own answer ends
//! the load the state counts as in flight.
//!
//! A failed load leaves the displayed frame alone and records what failed:
//! a first load, after which the generation loads nothing more, or the step
//! an upgrade asked for, after which no step at most that size is asked
//! again. An answer that does not cover the step it was asked for (a source
//! whose size changed under the cache's entry) records that step the same
//! way. Either is cleared only by a new generation, a key change or a
//! remount, so an offline resize does not fetch on every frame.
//!
//! # Cancellation
//!
//! A key change, a new load of the same generation and `dispose` drop the
//! live load's `TaskToken`, which cancels it outright: the future is
//! dropped, not merely ignored. (What that does to a *shared* load is the
//! provider's business: for the built-in providers the image cache keeps
//! loading a source another widget still awaits.) A new load is started
//! before the one it replaces is dropped, so it joins the cache's load in
//! flight instead of following its cancellation.

use std::cell::{Cell, RefCell};
use std::future::Future;
use std::pin::Pin;
use std::rc::{Rc, Weak};

use flui_objects::DisplayDemand;
use flui_painting::ImagePlacement;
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
use super::display_size::DisplaySize;
use super::provider::{ImageProvider, ImageProviderError, ImageServices};

/// What a load answers, polled on the owner thread.
type Answer = Pin<Box<dyn Future<Output = Result<DecodedImage, ImageProviderError>>>>;

/// Pixels on show, and the source generation they were answered for.
#[derive(Debug)]
struct Shown {
    decoded: DecodedImage,
    generation: u64,
}

/// The load the state counts as in flight.
#[derive(Debug, Clone, Copy)]
struct Loading {
    /// Matches the load's answer to this record.
    ticket: u64,
    /// What it was asked for.
    wanted: DisplaySize,
    /// The size it was asked to keep, when the source's size was known.
    size: Option<(u32, u32)>,
}

/// What failed of the current generation.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Failed {
    /// The first load: nothing more is asked of this generation.
    First,
    /// An upgrade to this size: no size it covers is asked again.
    Step((u32, u32)),
}

/// A load the check is to start.
#[derive(Debug, Clone, Copy)]
enum Due {
    /// The first of its generation, before the source's size is known.
    First,
    /// An upgrade to this size.
    Upgrade((u32, u32)),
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
    shown: Option<Shown>,
    loading: Option<Loading>,
    failed: Option<Failed>,
    /// The last ticket handed out.
    tickets: u64,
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
        let covers = |held: (u32, u32), need: (u32, u32)| held.0 >= need.0 && held.1 >= need.1;
        let Some(shown) = self.current() else {
            // Nothing of this generation yet: the first load, unless it
            // failed or one is in flight for the same size.
            let asked = self.loading.is_some_and(|loading| loading.wanted == wanted);
            return (self.failed.is_none() && !asked).then_some(Due::First);
        };
        let need = wanted.decode_size(shown.source_size);
        let held = (shown.pixels.width(), shown.pixels.height());
        let refused = matches!(self.failed, Some(Failed::Step(step)) if covers(step, need));
        let asked = self
            .loading
            .and_then(|loading| loading.size)
            .is_some_and(|size| covers(size, need));
        (!covers(held, need) && !refused && !asked).then_some(Due::Upgrade(need))
    }

    /// Ends the load `ticket` names, if it is still the one in flight.
    fn end_load(&mut self, ticket: u64) {
        if self.loading.is_some_and(|loading| loading.ticket == ticket) {
            self.loading = None;
        }
    }

    /// Publishes `decoded`, answered for `generation` to a load asked to keep
    /// `size`; returns whether it shows.
    fn publish(
        &mut self,
        generation: u64,
        size: Option<(u32, u32)>,
        decoded: DecodedImage,
    ) -> bool {
        if generation != self.generation {
            return false;
        }
        if let Some(size) = size
            && !decoded.covers(size)
        {
            self.failed = Some(Failed::Step(size));
        }
        let larger = self.current().is_none_or(|shown| {
            decoded.pixels.width() > shown.pixels.width()
                || decoded.pixels.height() > shown.pixels.height()
        });
        if larger {
            self.shown = Some(Shown {
                decoded,
                generation,
            });
        }
        larger
    }

    /// Records the failure of a load of `generation` asked to keep `size`;
    /// returns whether it was of the current generation.
    fn fail(&mut self, generation: u64, size: Option<(u32, u32)>) -> bool {
        if generation != self.generation {
            return false;
        }
        self.failed = Some(size.map_or(Failed::First, Failed::Step));
        true
    }

    /// Opens the next generation, keeping the pixels shown only when
    /// `keep_shown`; returns the pixels it stopped showing.
    fn next_generation(&mut self, keep_shown: bool) -> Option<Shown> {
        self.generation += 1;
        self.loading = None;
        self.failed = None;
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
    /// Where the check is registered; `None` without a UI runtime, where no
    /// load starts.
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
    source: RefCell<Source>,
    placement: Cell<ImagePlacement>,
    full_resolution: Cell<bool>,
    /// The device pixel ratio the last build read from `MediaQuery`.
    media_ratio: Cell<Option<f64>>,
    resolution: RefCell<Resolution>,
    /// Cancels the live load on drop.
    token: RefCell<Option<TaskToken>>,
    /// Whether a check waits for the end of a frame, so a frame registers
    /// one however many wakes it brings.
    check_registered: Cell<bool>,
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
        let (generation, has_frame, loading, failed) = {
            let resolution = self.core.resolution.borrow();
            (
                resolution.generation,
                resolution.shown.is_some(),
                resolution.loading.is_some(),
                resolution.failed,
            )
        };
        f.debug_struct("ImageResolver")
            .field("key", &key)
            .field("generation", &generation)
            .field("has_frame", &has_frame)
            .field("loading", &loading)
            .field("failed", &failed)
            .finish_non_exhaustive()
    }
}

/// The parts of an `Image` the resolver reads.
pub(super) struct ResolverView {
    pub(super) provider: Rc<dyn ImageProvider>,
    pub(super) gapless_playback: bool,
    pub(super) placement: ImagePlacement,
    pub(super) full_resolution: bool,
}

impl ImageResolver {
    /// A resolver for `view` holding the capabilities it loads with, all
    /// acquired here, and a display demand whose wake checks after the
    /// frame. Nothing is resolved until [`init`](Self::init) runs.
    pub(super) fn new(view: ResolverView, ctx: &dyn LifecycleContext) -> Self {
        let core = Rc::new(Core {
            handle: ctx.rebuild_handle(),
            post_frame: ctx.post_frame_handle(),
            pipeline: ctx.pipeline_owner(),
            driver: ctx.async_driver(),
            services: services(ctx),
            demand: DisplayDemand::new(),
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
        let key = self.core.source.borrow().provider.cache_key();
        Core::start(&self.core, key);
    }

    /// Re-resolve only when the *cache key* changes, not when the provider
    /// instance does.
    pub(super) fn did_update(&mut self, provider: Rc<dyn ImageProvider>, gapless_playback: bool) {
        let key = provider.cache_key();
        let unchanged = {
            let mut source = self.core.source.borrow_mut();
            source.provider = provider;
            source.gapless_playback = gapless_playback;
            source.key == key
        };
        if !unchanged {
            Core::start(&self.core, key);
        }
    }

    /// Take the placement, `full_resolution` and the device pixel ratio a
    /// build reads; a change checks the size again after the frame.
    pub(super) fn apply(
        &mut self,
        placement: ImagePlacement,
        full_resolution: bool,
        media_ratio: Option<f64>,
    ) {
        let core = &self.core;
        let changed = core.placement.replace(placement) != placement
            || core.full_resolution.replace(full_resolution) != full_resolution
            || core.media_ratio.replace(media_ratio) != media_ratio;
        if changed {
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
        drop(cancelled);
        core.demand.set_wake(None);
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
        let cancelled = this.token.borrow_mut().take();
        drop(cancelled);
        if key.is_none() {
            return;
        }
        // Whatever size the cache keeps shows in this very frame, with no
        // placeholder; the check asks for more once a layout says how much.
        let any = ImageRequest::new(|_| (1, 1));
        if let Some(hit) = provider.cached(&this.services, &any) {
            let _shown = this.resolution.borrow_mut().publish(generation, None, hit);
        }
        // Before the first layout the layout's wake asks; after it, the
        // check runs at the end of this frame.
        if this.demand.constraints().is_some() {
            Self::register_check(this);
        }
    }

    /// The device pixel ratio the image is shown at.
    fn ratio(&self) -> f64 {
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
        }
    }

    /// After a frame: load what the last layout needs, if nothing shown or
    /// in flight covers it.
    fn check(this: &Rc<Self>) {
        this.check_registered.set(false);
        let Some(constraints) = this.demand.constraints() else {
            return;
        };
        let (provider, subscribed) = {
            let source = this.source.borrow();
            (Rc::clone(&source.provider), source.key.is_some())
        };
        if !subscribed {
            return;
        }
        let wanted = DisplaySize::of(
            constraints,
            this.ratio(),
            this.placement.get(),
            this.full_resolution.get(),
        );
        let (generation, due) = {
            let resolution = this.resolution.borrow();
            (resolution.generation, resolution.due(wanted))
        };
        if let Some(due) = due {
            let size = match due {
                Due::First => None,
                Due::Upgrade(size) => Some(size),
            };
            Self::load(this, &provider, generation, wanted, size);
        }
    }

    /// Start a load of `wanted` for `generation`, keeping `size` when the
    /// source's size is known, and cancel the one it replaces after it
    /// started.
    fn load(
        this: &Rc<Self>,
        provider: &Rc<dyn ImageProvider>,
        generation: u64,
        wanted: DisplaySize,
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
        let answer = answer(provider, &this.services, &wanted.request());
        let ticket = {
            let mut resolution = this.resolution.borrow_mut();
            resolution.tickets += 1;
            let ticket = resolution.tickets;
            resolution.loading = Some(Loading {
                ticket,
                wanted,
                size,
            });
            ticket
        };
        let end = LoadEnd {
            core: Rc::downgrade(this),
            ticket,
        };
        let token = driver.spawn_local_eager(Box::pin(async move {
            let answered = answer.await;
            if let Some(core) = end.core.upgrade() {
                Self::settle(&core, generation, ticket, size, answered);
            }
            drop(end);
        }));
        let replaced = this.token.replace(token);
        drop(replaced);
    }

    /// Take a load's answer: show it if it is of the current generation and
    /// larger than what that generation shows, record a failure, and check
    /// again after the frame.
    fn settle(
        this: &Rc<Self>,
        generation: u64,
        ticket: u64,
        size: Option<(u32, u32)>,
        answered: Result<DecodedImage, ImageProviderError>,
    ) {
        match answered {
            Ok(decoded) => {
                let shows = {
                    let mut resolution = this.resolution.borrow_mut();
                    resolution.end_load(ticket);
                    resolution.publish(generation, size, decoded)
                };
                if shows {
                    this.handle.schedule(RebuildReason::AsyncCompletion);
                }
                // The answer may be for the constraints of an earlier
                // layout: the check asks for what the last one needs.
                Self::register_check(this);
            }
            Err(err) => {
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

    use super::{Failed, Resolution};

    fn decoded(width: u32, height: u32) -> DecodedImage {
        DecodedImage {
            pixels: Image::from_rgba8(width, height, vec![255; (width * height * 4) as usize]),
            source_size: (400, 300),
        }
    }

    fn shown(resolution: &Resolution) -> Option<(u32, u32)> {
        resolution
            .shown
            .as_ref()
            .map(|shown| (shown.decoded.pixels.width(), shown.decoded.pixels.height()))
    }

    #[test]
    fn a_late_answer_of_an_older_generation_is_dropped() {
        let mut resolution = Resolution::default();
        let old = resolution.generation;
        let _replaced = resolution.next_generation(false);
        assert!(resolution.publish(resolution.generation, None, decoded(8, 4)));
        assert!(!resolution.publish(old, None, decoded(30, 20)));
        assert_eq!(shown(&resolution), Some((8, 4)));
        assert!(!resolution.fail(old, Some((60, 40))));
        assert_eq!(resolution.failed, None, "an old failure records nothing");
    }

    #[test]
    fn an_answer_shows_only_when_larger_than_its_generation_shows() {
        let mut resolution = Resolution::default();
        let generation = resolution.generation;
        assert!(resolution.publish(generation, None, decoded(100, 75)));
        assert!(!resolution.publish(generation, Some((50, 37)), decoded(50, 37)));
        assert!(
            resolution.publish(generation, Some((100, 107)), decoded(100, 107)),
            "larger on one axis"
        );
        assert_eq!(shown(&resolution), Some((100, 107)));
        assert_eq!(resolution.failed, None);
    }

    #[test]
    fn a_gapless_generation_shows_its_first_answer_whatever_its_size() {
        let mut resolution = Resolution::default();
        assert!(resolution.publish(resolution.generation, None, decoded(100, 75)));
        let _kept = resolution.next_generation(true);
        assert_eq!(shown(&resolution), Some((100, 75)), "the old pixels hold");
        assert!(resolution.publish(resolution.generation, None, decoded(20, 10)));
        assert_eq!(shown(&resolution), Some((20, 10)));
    }

    #[test]
    fn an_answer_short_of_its_step_records_the_step() {
        let mut resolution = Resolution::default();
        let generation = resolution.generation;
        assert!(resolution.publish(generation, None, decoded(100, 75)));
        assert!(resolution.publish(generation, Some((337, 253)), decoded(200, 150)));
        assert_eq!(resolution.failed, Some(Failed::Step((337, 253))));
    }
}
