//! The resolve transaction behind [`Image`](crate::Image)'s async dispatch.
//!
//! The resolve transaction is a cache-key subscription with these rules:
//!
//! - A rebuild whose provider carries the **same** cache key is a no-op.
//!   Provider
//!   *instance* identity is deliberately not consulted: two distinct
//!   `AssetImage`s for one path are one subscription.
//! - A key change cancels the live load and, unless
//!   [`gapless_playback`](crate::Image::gapless_playback) is set, clears the
//!   displayed frame in the same frame the swap lands.
//! - A failed load leaves the displayed frame alone. With the default
//!   (non-gapless) policy there is nothing left to leave alone — the swap
//!   already cleared it.
//! - The load is the provider's `DecodeJob`, run on the UI runtime's
//!   background lanes (on this thread when the host has none), or else its
//!   `resolve_async` future. Either way it is one future the driver polls,
//!   so the rules below hold for both.
//!
//! # Cancellation, and the generation guard behind it
//!
//! A swap and `dispose` both drop the `TaskToken`, which cancels the load
//! outright — the future is dropped, not merely ignored, so an abandoned load
//! stops costing whatever it held open. (What that does to a *shared* load is
//! the provider's business, not this module's: for the built-in providers the
//! image cache keeps loading a source another widget still awaits, and
//! aborts one nobody else wants before it decodes. Either way this widget is
//! no longer a subscriber.)
//!
//! Every resolve additionally carries a monotonically increasing generation,
//! and a completion may publish only while its own generation is still
//! current — the same swap and `dispose` bump it. That makes cancellation's
//! correctness a property of this file rather than an argument about driver
//! internals: whatever order two loads settle in, and whether or not the
//! driver has already dropped the loser's task, only the live request can
//! reach the screen. The out-of-order case it exists for — a slow first
//! provider settling after a fast second one — is what a swap during a fast
//! scroll produces.

use std::cell::RefCell;
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;

use flui_painting::paint::Image as PixelImage;
use flui_platform::executor::SpawnError;
use flui_platform::http::HttpCapability;
use flui_scheduler::{AsyncDriver, TaskToken};
use flui_view::LifecycleContext;
use flui_view::background::{BackgroundCapability, BackgroundError};
use flui_view::prelude::LifecycleContextExt as _;
use flui_view::{RebuildHandle, RebuildReason};

use super::cache_key::ImageCacheKey;
use super::provider::{ImageProvider, ImageProviderError, ImageServices};

/// The frame the widget displays, plus the generation allowed to write it.
#[derive(Debug, Default)]
struct Published {
    /// The last frame published by a non-stale resolve. `None` is the
    /// empty-box placeholder.
    image: Option<PixelImage>,
    /// The current request generation. A completion carrying any other
    /// generation is stale and is dropped.
    generation: u64,
    /// Set while `spawn_local_eager` polls the freshly spawned task inline.
    /// A completion landing there must not schedule a rebuild: the build that
    /// will read it has not run yet. Same window `FutureBuilder` keeps.
    inline_window: bool,
}

impl Published {
    /// Publish `image` if `generation` is still current; returns whether a
    /// rebuild must be scheduled.
    fn publish(&mut self, generation: u64, image: PixelImage) -> bool {
        if generation != self.generation {
            return false;
        }
        self.image = Some(image);
        !self.inline_window
    }

    /// Whether `generation` is still the live request.
    fn is_current(&self, generation: u64) -> bool {
        generation == self.generation
    }
}

/// Owns one `Image` widget's subscription to a cache key.
///
/// Lives in the widget's `ViewState`, so it is created before `init_state`
/// and dropped on unmount. Not `Clone`: the subscription is the state's.
pub(super) struct ImageResolver {
    /// Shared with the in-flight task, which is why it is behind a cell:
    /// `ViewState::build` takes `&self`, and the task writes from the frame's
    /// async step. The task is a `spawn_local_eager` future polled on this
    /// thread, so the cell is owner-thread state (ADR-0323 §1). Every borrow
    /// ends before code this module does not own runs: the rebuild is
    /// scheduled, and the warning logged, after it.
    published: Rc<RefCell<Published>>,
    /// Schedules the owning element's rebuild when a load completes.
    /// `did_update_view` and `dispose` receive no context, which is why the
    /// resolver owns it.
    handle: RebuildHandle,
    /// The binding's async driver, captured in `init_state`.
    driver: Option<AsyncDriver>,
    /// The UI runtime's background lanes and image cache and the host's HTTP
    /// client, likewise captured in `init_state`; without lanes, decode jobs
    /// run on this thread.
    services: ImageServices,
    /// Cancels the live load on drop.
    token: Option<TaskToken>,
    /// The key the live subscription was created for. `None` means no async
    /// subscription — either nothing has been resolved yet, or the provider
    /// is synchronous.
    key: Option<ImageCacheKey>,
    /// The provider the live subscription resolves through. Held because
    /// `init_state` is handed no view.
    provider: Rc<dyn ImageProvider>, // the same erased provider handle `Image` itself stores
    /// Whether to keep the previous frame across a key change.
    gapless_playback: bool,
}

impl std::fmt::Debug for ImageResolver {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Read under the borrow and written after it: the formatter's writer
        // is the caller's code, which may call back here.
        let (generation, has_frame) = {
            let published = self.published.borrow();
            (published.generation, published.image.is_some())
        };
        f.debug_struct("ImageResolver")
            .field("key", &self.key)
            .field("generation", &generation)
            .field("has_frame", &has_frame)
            .field("loading", &self.token.is_some())
            .field("gapless_playback", &self.gapless_playback)
            .finish_non_exhaustive()
    }
}

impl ImageResolver {
    /// Creates a resolver for `provider` that schedules rebuilds through
    /// `handle`. Nothing is resolved until [`init`](Self::init) runs.
    pub(super) fn new(
        provider: Rc<dyn ImageProvider>,
        gapless_playback: bool,
        handle: RebuildHandle,
    ) -> Self {
        Self {
            published: Rc::new(RefCell::new(Published::default())),
            handle,
            driver: None,
            services: ImageServices::new(),
            token: None,
            key: None,
            provider,
            gapless_playback,
        }
    }

    /// Capture the lifecycle capabilities, then start the first resolve.
    pub(super) fn init(&mut self, ctx: &dyn LifecycleContext) {
        self.driver = ctx.async_driver();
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
        self.services = services;
        let key = self.provider.cache_key();
        self.start(key);
    }

    /// Re-resolve only when the *cache key*
    /// changes, not when the provider instance does.
    pub(super) fn did_update(&mut self, provider: Rc<dyn ImageProvider>, gapless_playback: bool) {
        let key = provider.cache_key();
        self.provider = provider;
        self.gapless_playback = gapless_playback;
        if key == self.key {
            return;
        }
        self.start(key);
    }

    /// The frame to display right now.
    pub(super) fn frame(&self) -> Option<PixelImage> {
        self.published.borrow().image.clone()
    }

    /// Whether this resolver holds a subscription at all — false for a
    /// provider that opted out of async resolution, whose widget resolves
    /// inline on every build instead. Read in `build`, where re-asking the
    /// provider for its key would allocate one every frame.
    pub(super) fn is_subscribed(&self) -> bool {
        self.key.is_some()
    }

    /// Cancel the load and retire its generation, so a
    /// completion already in flight cannot publish into a disposed state.
    pub(super) fn dispose(&mut self) {
        self.token = None; // Drop cancels.
        self.key = None;
        self.published.borrow_mut().generation += 1;
    }

    /// Cancel the live load, open a new generation, and resolve `key`.
    ///
    /// A `None` key is a provider that has opted out of async resolution;
    /// there is nothing to subscribe to, and the widget resolves
    /// synchronously on every build instead.
    fn start(&mut self, key: Option<ImageCacheKey>) {
        self.token = None; // Drop cancels the previous load.
        self.key.clone_from(&key);

        let generation = {
            let mut published = self.published.borrow_mut();
            published.generation += 1;
            if !self.gapless_playback {
                published.image = None;
            }
            published.generation
        };

        if key.is_none() {
            return;
        }

        // An image the provider already holds resolves in this very frame,
        // with no placeholder.
        if let Some(hit) = self.provider.cached(&self.services) {
            self.published.borrow_mut().publish(generation, hit);
            return;
        }

        let Some(driver) = self.driver.clone() else {
            // No binding installed a driver: nothing will ever poll the load.
            // Report it rather than spawn into a driver nobody drives.
            tracing::warn!(
                "Image: no async driver on this BuildContext; the image load will \
                 never be polled. Is the tree bound to a binding?"
            );
            return;
        };
        let handle = self.handle.clone();

        // A decode job runs on the background lanes (or, without them, on
        // this thread); any other provider loads through its own future.
        let future: Pin<Box<dyn Future<Output = Result<PixelImage, ImageProviderError>>>> =
            match self.provider.decode_job() {
                Some(job) => {
                    let provider = Rc::clone(&self.provider);
                    let on_lanes = job.run(self.services.background().cloned());
                    Box::pin(async move {
                        match on_lanes.await {
                            // A lane too full, or unable, to take a step would
                            // leave the image blank for as long as its key
                            // lives: run a fresh job on this thread instead.
                            Err(ImageProviderError::Background(BackgroundError::Refused(
                                SpawnError::Saturated | SpawnError::Unavailable,
                            ))) => {
                                tracing::debug!(
                                    "Image: a background lane refused the decode; it runs \
                                     on the owner thread"
                                );
                                match provider.decode_job() {
                                    Some(job) => job.run(None).await,
                                    None => provider.resolve(),
                                }
                            }
                            answer => answer,
                        }
                    })
                }
                None => self.provider.resolve_async(&self.services),
            };
        let published = Rc::clone(&self.published);
        self.published.borrow_mut().inline_window = true;

        let token = driver.spawn_local_eager(Box::pin(async move {
            match future.await {
                Ok(image) => {
                    let schedule = published.borrow_mut().publish(generation, image);
                    if schedule {
                        handle.schedule(RebuildReason::AsyncCompletion);
                    }
                }
                Err(err) => {
                    if published.borrow().is_current(generation) {
                        // Neither `?provider` nor `%err`: the provider's
                        // `Debug` holds the file path or URL, and the error's
                        // `Display` interpolates it. For a user-picked photo
                        // that is their data.
                        tracing::warn!(
                            error_kind = err.kind(),
                            "image provider failed to resolve asynchronously; showing \
                             empty placeholder box"
                        );
                    }
                }
            }
        }));

        self.published.borrow_mut().inline_window = false;
        self.token = token;
    }
}
