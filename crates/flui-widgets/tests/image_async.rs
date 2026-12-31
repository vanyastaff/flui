//! Async dispatch tests for the `Image` widget's image loads (`images`
//! feature): a retired provider's late completion cannot replace the current
//! image, and unmounting the widget cancels its in-flight load.
#![allow(
    clippy::disallowed_methods,
    reason = "tests of this crate that ask for what production may not are not moved yet (ADR-0634 §3)"
)]
#![cfg(feature = "images")]

mod common;
#[path = "common/image_cache.rs"]
mod image_cache;

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::{Duration, Instant};

use common::{lay_out, loose, size};
use flui_painting::paint::{DecodedImage, Image as PixelImage};
use flui_widgets::SizedBox;
use flui_widgets::{Image, ImageProvider, ImageProviderError};

/// Bounded budget for a real background file-read + decode to land as an
/// observed frame — generous for a 75-byte local fixture, never open-ended.
const DECODE_BUDGET: Duration = Duration::from_secs(5);
const POLL_INTERVAL: Duration = Duration::from_millis(2);

/// Pumps frames (driving the local scheduler's async step each time) until
/// `check` returns `true` or [`DECODE_BUDGET`] elapses — then panics loudly,
/// never silently passing on a stuck load. `check` runs against `laid` inside
/// the loop.
fn pump_until(laid: &mut common::LaidOut, mut check: impl FnMut(&mut common::LaidOut) -> bool) {
    let deadline = Instant::now() + DECODE_BUDGET;
    loop {
        laid.tick();
        if check(laid) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "the async load did not complete within the {DECODE_BUDGET:?} budget -- \
             the background bridge task is stuck or was never scheduled",
        );
        std::thread::sleep(POLL_INTERVAL);
    }
}

// ============================================================================
// THE SWAP MATRIX, DRIVEN BY HAND
// ============================================================================
//
// These tests need the two loads' completion ORDER to be a test input rather
// than a race, so they run against a provider whose async resolution the test
// completes by hand. Such a provider caches nothing (`ImageProvider::cached`
// stays `None`), which keeps every one of its keys a permanent cache MISS,
// and each test's own two loads independent.

/// Shared state of one [`ControlledFuture`]: the result the test will hand
/// it, the waker to fire when that happens, and whether the future was
/// dropped (cancelled) before it ever settled.
#[derive(Default)]
struct Controlled {
    result: Option<Result<PixelImage, ImageProviderError>>,
    waker: Option<std::task::Waker>,
    dropped: bool,
    completed: bool,
}

/// A handle the test uses to settle one controlled load.
#[derive(Clone, Default)]
struct Completer {
    state: Arc<flui_foundation::sync::CrossThreadMutex<Controlled>>,
}

impl Completer {
    /// Hands `image` to the pending load and wakes its task, so the next
    /// `tick()` polls it to completion.
    fn complete(&self, image: PixelImage) {
        let waker = {
            let mut state = self.state.lock();
            state.result = Some(Ok(image));
            state.waker.take()
        };
        if let Some(waker) = waker {
            waker.wake();
        }
    }

    /// Whether the load's future was dropped before settling — what
    /// cancelling an in-flight load looks like from outside.
    fn cancelled(&self) -> bool {
        let state = self.state.lock();
        state.dropped && !state.completed
    }
}

struct ControlledFuture {
    state: Arc<flui_foundation::sync::CrossThreadMutex<Controlled>>,
}

impl Future for ControlledFuture {
    type Output = Result<PixelImage, ImageProviderError>;

    fn poll(
        self: Pin<&mut Self>,
        ctx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Self::Output> {
        let mut state = self.state.lock();
        if let Some(result) = state.result.take() {
            state.completed = true;
            return std::task::Poll::Ready(result);
        }
        state.waker = Some(ctx.waker().clone());
        std::task::Poll::Pending
    }
}

impl Drop for ControlledFuture {
    fn drop(&mut self) {
        self.state.lock().dropped = true;
    }
}

/// An async provider that resolves exactly when the test says so.
#[derive(Debug)]
struct ControlledProvider {
    key: flui_widgets::ImageCacheKey,
    state: Arc<flui_foundation::sync::CrossThreadMutex<Controlled>>,
}

impl std::fmt::Debug for Controlled {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Controlled")
            .field("settled", &self.result.is_some())
            .field("waiting", &self.waker.is_some())
            .field("dropped", &self.dropped)
            .field("completed", &self.completed)
            .finish()
    }
}

impl ControlledProvider {
    /// A provider for `key`, plus the completer that settles its load.
    fn new(key: &str) -> (Self, Completer) {
        let completer = Completer::default();
        let provider = Self {
            key: flui_widgets::ImageCacheKey::custom(key.to_owned()),
            state: Arc::clone(&completer.state),
        };
        (provider, completer)
    }
}

impl ImageProvider for ControlledProvider {
    fn resolve(&self) -> Result<PixelImage, ImageProviderError> {
        Err(ImageProviderError::RequiresAsyncResolve {
            provider_name: "ControlledProvider",
        })
    }

    fn resolve_async(
        &self,
        _services: &flui_widgets::ImageServices,
        _request: &flui_painting::paint::ImageRequest,
    ) -> Pin<Box<dyn Future<Output = Result<DecodedImage, ImageProviderError>> + Send + 'static>>
    {
        let pending = ControlledFuture {
            state: Arc::clone(&self.state),
        };
        Box::pin(async move { pending.await.map(DecodedImage::full) })
    }

    fn cache_key(&self) -> Option<flui_widgets::ImageCacheKey> {
        Some(self.key.clone())
    }
}

/// An opaque `w`x`h` image — only its dimensions are ever asserted on, since
/// layout size is the sole externally observable consequence of publishing a
/// frame.
fn opaque(width: u32, height: u32) -> PixelImage {
    PixelImage::from_rgba8(
        width,
        height,
        vec![255u8; width as usize * height as usize * 4],
    )
}

/// Miss-to-miss: both providers start cold, and the OLD one settles LAST.
///
/// Its result must be discarded rather than overwrite the frame the current
/// provider published — the classic swap bug: scroll fast, land on row 20,
/// and row 7's slow load paints over it. Two mechanisms stand between the two
/// outcomes: the swap cancels the superseded load outright (the sibling test
/// below observes that directly), and the generation the load was issued
/// under is retired, so a result that reaches the publish point anyway is
/// dropped there. This test asserts the end-to-end outcome; the generation
/// guard's own behaviour is pinned by the unit tests in
/// `crates/flui-widgets/src/image/resolve.rs`.
fn a_retired_providers_late_completion_cannot_replace_the_current_image() {
    let (old_provider, old_completer) = ControlledProvider::new("out-of-order-old");
    let (new_provider, new_completer) = ControlledProvider::new("out-of-order-new");

    let mut laid = lay_out(Image::new(old_provider), loose(1000.0));
    assert_eq!(
        laid.size(laid.current_root()),
        size(0.0, 0.0),
        "a cold provider shows the placeholder while its load is in flight",
    );

    // Swap before the first load ever settles.
    laid.pump_widget(Image::new(new_provider));

    // The NEW provider settles first, at 8x4.
    new_completer.complete(opaque(8, 4));
    pump_until(&mut laid, |laid| {
        laid.size(laid.current_root()) == size(8.0, 4.0)
    });

    // Only now does the retired one settle, at a size that would be
    // unmistakable if it won.
    old_completer.complete(opaque(30, 20));
    for _ in 0..10 {
        laid.tick();
        assert_eq!(
            laid.size(laid.current_root()),
            size(8.0, 4.0),
            "a completion from the retired provider must never replace the \
             frame the current one published",
        );
    }
}

/// Unmounting the widget cancels its load too — the `dispose` half of the
/// same rule, and the one that decides whether a completion can reach a state
/// that no longer exists.
fn unmounting_the_widget_cancels_its_in_flight_load() {
    let (provider, completer) = ControlledProvider::new("unmount-cancels");

    let mut laid = lay_out(Image::new(provider), loose(1000.0));
    assert!(!completer.cancelled());

    // Replace the Image with something that is not an Image at all: the
    // element is unmounted, not updated.
    laid.pump_widget(SizedBox::square(7.0));
    assert_eq!(laid.size(laid.current_root()), size(7.0, 7.0));

    assert!(
        completer.cancelled(),
        "unmounting must cancel the load the widget owned",
    );

    // A completion arriving anyway must be a no-op, not a panic or a
    // resurrection of the unmounted subtree.
    completer.complete(opaque(30, 20));
    for _ in 0..5 {
        laid.tick();
        assert_eq!(
            laid.size(laid.current_root()),
            size(7.0, 7.0),
            "a completion for an unmounted widget must publish nothing",
        );
    }
}

/// Asynchronous image loads are owned by the widget that started them: a retired
/// provider's late completion is dropped, and unmounting cancels the load in flight.
#[test]
fn async_image_loads_are_owned_by_their_widget() {
    a_retired_providers_late_completion_cannot_replace_the_current_image();
    unmounting_the_widget_cancels_its_in_flight_load();
}

/// Async consumers reuse a completed decode, including after a failed cold
/// request has recovered. Removing the source proves the hit performs no I/O.
#[test]
fn asset_image_async_reuses_completed_decodes_after_cold_failure_recovery() {
    common::cases::run_cases(
        "completed decoded cache",
        &[
            ("completed source", completed_source),
            ("failed source recovers", failed_source_recovers),
        ],
    );
}

fn completed_source() {
    reuse_decoded_source(false);
}

fn failed_source_recovers() {
    reuse_decoded_source(true);
}

fn reuse_decoded_source(fail_first: bool) {
    struct TestDirectory(std::path::PathBuf);
    impl Drop for TestDirectory {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(self.0.join("image.png"));
            let _ = std::fs::remove_dir(&self.0);
        }
    }

    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("source test runtime starts")
        .block_on(async {
            let directory = TestDirectory(std::env::temp_dir().join(format!(
            "flui-decoded-cache-{}-{}-{fail_first}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("test clock is after epoch")
                .as_nanos()
        )));
            std::fs::create_dir(&directory.0).expect("test directory created");
            let path = directory.0.join("image.png");
            let bundle = flui_platform::assets::AssetBundle::new(Arc::new(
                flui_platform::assets::DirectoryAssets::new(&directory.0),
            ));
            let services = flui_widgets::ImageServices::new()
                .with_asset_bundle(bundle)
                .with_image_cache(Arc::new(flui_assets::ImageCache::default()));
            let provider = flui_widgets::AssetImage::new("image.png");
            assert!(
                provider
                    .cached(&services, &flui_painting::paint::ImageRequest::full())
                    .is_none(),
                "a new source is cold"
            );
            if fail_first {
                assert!(
                    tokio::time::timeout(
                        DECODE_BUDGET,
                        provider
                            .resolve_async(&services, &flui_painting::paint::ImageRequest::full())
                    )
                    .await
                    .expect("missing source completes")
                    .is_err(),
                    "failed loads must not become completed cache entries"
                );
            }
            std::fs::write(&path, include_bytes!("fixtures/tiny.png"))
                .expect("source fixture writes");
            let first = tokio::time::timeout(
                DECODE_BUDGET,
                provider.resolve_async(&services, &flui_painting::paint::ImageRequest::full()),
            )
            .await
            .expect("first decode completes")
            .expect("available source decodes");
            assert_eq!((first.pixels.width(), first.pixels.height()), (5, 3));
            assert_eq!(
                provider
                    .cached(&services, &flui_painting::paint::ImageRequest::full())
                    .map(|kept| (kept.pixels.width(), kept.pixels.height())),
                Some((5, 3)),
                "a decoded source is kept for the probe"
            );
            std::fs::remove_file(&path).expect("remove source after successful decode");
            let repeated = tokio::time::timeout(
                DECODE_BUDGET,
                provider
                    .clone()
                    .resolve_async(&services, &flui_painting::paint::ImageRequest::full()),
            )
            .await
            .expect("cached decode completes")
            .expect("completed cache hit must not reload the missing source");
            assert_eq!((repeated.pixels.width(), repeated.pixels.height()), (5, 3));
            assert_eq!(
                repeated.pixels.content().pixel_bytes(),
                first.pixels.content().pixel_bytes()
            );
        });
}

/// Every `Image::asset` of one UI runtime loads through that runtime's one
/// image cache, another runtime keeps its own, and a critical memory-pressure
/// notice to the runtime empties it.
///
/// Red-check: leave the runtime's caches out of what a memory-pressure notice trims (the image
/// stays kept), or `ImageCacheCapability` out of what `Image` acquires (the load answers
/// `ImageCacheUnavailable` and nothing is kept).
/// ```diff
/// /crates/flui-runtime/src/ui_runtime/presentation_lifecycle.rs
/// -            self.owner_jobs.locals().reclaim(*level, &mut first);
/// ```
/// ```diff
/// src/image/resolve.rs
/// -        Ok(cache) => services = services.with_image_cache(cache),
/// +        Ok(_cache) => {}
/// ```
#[test]
fn asset_images_share_their_runtimes_cache_until_memory_pressure() {
    let directory = std::env::temp_dir().join(format!(
        "flui-runtime-image-cache-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("test clock is after epoch")
            .as_nanos()
    ));
    std::fs::create_dir(&directory).expect("test directory created");
    let path = directory.join("image.png");
    std::fs::write(&path, include_bytes!("fixtures/tiny.png")).expect("source fixture writes");

    let mut host = flui_testing::host::HeadlessHost::new(
        flui_testing::host::HeadlessWindow::new(100, 100)
            .with_assets(flui_platform::assets::DirectoryAssets::new(&directory)),
    );
    let cache = image_cache::runtime_image_cache(&mut host);
    // The runtime's bundle is the identity of its assets' cache keys, so the
    // probe is built from the bundle the runtime hands its widgets.
    let bundle = image_cache::runtime_asset_bundle(&mut host, Image::asset("image.png"));
    let source = flui_assets::ImageSource::asset(
        flui_platform::assets::AssetKey::try_new("image.png").expect("the asset key is valid"),
        &bundle,
    );
    let deadline = Instant::now() + DECODE_BUDGET;
    while cache
        .get(&source, &flui_painting::paint::ImageRequest::full())
        .is_none()
    {
        assert!(
            Instant::now() < deadline,
            "the asset image did not decode within the {DECODE_BUDGET:?} budget"
        );
        let _ = host.pump(Duration::ZERO);
        std::thread::sleep(POLL_INTERVAL);
    }
    std::fs::remove_file(&path).expect("remove source after decode");
    std::fs::remove_dir(&directory).expect("remove test directory");

    assert!(
        Arc::ptr_eq(&cache, &image_cache::runtime_image_cache(&mut host)),
        "one UI runtime keeps one cache"
    );
    let mut other =
        flui_testing::host::HeadlessHost::new(flui_testing::host::HeadlessWindow::new(100, 100));
    let other_cache = image_cache::runtime_image_cache(&mut other);
    assert!(
        !Arc::ptr_eq(&cache, &other_cache)
            && other_cache
                .get(&source, &flui_painting::paint::ImageRequest::full())
                .is_none(),
        "another UI runtime keeps its own"
    );

    host.notify(flui_platform::SystemNotice::MemoryPressure(
        flui_platform::MemoryPressureLevel::Critical,
    ));
    assert!(
        cache
            .get(&source, &flui_painting::paint::ImageRequest::full())
            .is_none(),
        "critical pressure drops the runtime's decoded images"
    );
}

/// Polls `host` until `cache` keeps `source`, within the decode budget.
fn pump_until_kept(
    host: &mut flui_testing::host::HeadlessHost,
    cache: &flui_assets::ImageCache,
    source: &flui_assets::ImageSource,
) {
    let deadline = Instant::now() + DECODE_BUDGET;
    while cache
        .get(source, &flui_painting::paint::ImageRequest::full())
        .is_none()
    {
        assert!(
            Instant::now() < deadline,
            "`{source}` did not decode within the {DECODE_BUDGET:?} budget"
        );
        let _ = host.pump(Duration::ZERO);
        std::thread::sleep(POLL_INTERVAL);
    }
}

/// `Image::memory` and `Image::file` load through their UI runtime's image
/// cache: the image each widget decoded is kept under its bytes or its path,
/// and a provider of equal bytes in another allocation, or of the same path
/// after the file is gone, finds it there. Another path is another key.
///
/// Red-check: decode `MemoryImage` and `FileImage` through a cache of their own even where the host
/// keeps one: nothing is kept and the probe never hits.
/// ```diff
/// src/image/provider.rs
/// -        if let Some(cache) = self.image_cache() {
/// -            return self.load_through(cache, source, request);
/// -        }
/// ```
#[test]
fn memory_and_file_images_share_their_runtimes_cache() {
    let bytes = include_bytes!("fixtures/tiny.png");
    let directory = std::env::temp_dir().join(format!(
        "flui-runtime-local-images-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("test clock is after epoch")
            .as_nanos()
    ));
    std::fs::create_dir(&directory).expect("test directory created");
    let path = directory.join("image.png");
    std::fs::write(&path, bytes).expect("source fixture writes");

    let mut host =
        flui_testing::host::HeadlessHost::new(flui_testing::host::HeadlessWindow::new(100, 100));
    let cache = image_cache::runtime_image_cache(&mut host);
    let window = host.open_window(flui_testing::host::HeadlessWindow::new(100, 100));
    host.attach_to(
        window,
        &flui_widgets::Row::new((Image::memory(bytes.to_vec()), Image::file(&path))),
    )
    .expect("root attaches");

    let equal_bytes =
        flui_assets::ImageSource::memory(flui_assets::EncodedImage::new(bytes.to_vec()));
    pump_until_kept(&mut host, &cache, &equal_bytes);
    pump_until_kept(&mut host, &cache, &flui_assets::ImageSource::file(&path));
    std::fs::remove_file(&path).expect("remove source after decode");
    std::fs::remove_dir(&directory).expect("remove test directory");

    let kept = flui_widgets::MemoryImage::new(bytes.to_vec())
        .cached(
            &flui_widgets::ImageServices::new().with_image_cache(Arc::clone(&cache)),
            &flui_painting::paint::ImageRequest::full(),
        )
        .expect("a provider of equal bytes finds the kept image");
    assert_eq!((kept.pixels.width(), kept.pixels.height()), (5, 3));
    assert!(
        flui_widgets::FileImage::new(&path)
            .cached(
                &flui_widgets::ImageServices::new().with_image_cache(Arc::clone(&cache)),
                &flui_painting::paint::ImageRequest::full(),
            )
            .is_some(),
        "a provider of the same path finds the kept image after the file is gone"
    );
    assert_ne!(
        flui_widgets::FileImage::new(&path).cache_key(),
        flui_widgets::FileImage::new(directory.join("other.png")).cache_key(),
        "two paths are two keys"
    );
    assert!(
        matches!(
            flui_widgets::FileImage::new(&path).resolve(),
            Err(ImageProviderError::RequiresAsyncResolve {
                provider_name: "FileImage"
            })
        ),
        "a file is never read on the calling thread"
    );
}

/// A host that keeps no image cache still shows `Image::memory` and
/// `Image::file`: each request decodes on its own.
///
/// Red-check: answer `ImageCacheUnavailable` without a cache, as an asset or
/// network image does: both loads fail.
/// ```diff
/// src/image/provider.rs
/// +        return self.load(source, request);
///          if let Some(cache) = self.image_cache() {
/// ```
#[test]
fn memory_and_file_images_decode_without_a_cache() {
    let bytes = include_bytes!("fixtures/tiny.png");
    let directory = std::env::temp_dir().join(format!(
        "flui-uncached-local-images-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("test clock is after epoch")
            .as_nanos()
    ));
    std::fs::create_dir(&directory).expect("test directory created");
    let path = directory.join("image.png");
    std::fs::write(&path, bytes).expect("source fixture writes");

    let services = flui_widgets::ImageServices::new();
    let memory = flui_widgets::MemoryImage::new(bytes.to_vec());
    let file = flui_widgets::FileImage::new(&path);
    let decoded = [
        poll_to_end(memory.resolve_async(&services, &flui_painting::paint::ImageRequest::full())),
        poll_to_end(file.resolve_async(&services, &flui_painting::paint::ImageRequest::full())),
    ];
    std::fs::remove_dir_all(&directory).expect("remove test directory");
    for image in decoded {
        let image = image.expect("an image without a cache still decodes");
        assert_eq!((image.pixels.width(), image.pixels.height()), (5, 3));
    }
    assert!(
        memory
            .cached(&services, &flui_painting::paint::ImageRequest::full())
            .is_none()
            && file
                .cached(&services, &flui_painting::paint::ImageRequest::full())
                .is_none(),
        "without a cache a probe finds nothing and does not fail"
    );
    assert_eq!(
        memory.bytes(),
        bytes,
        "the provider holds the bytes it was given"
    );
}

/// Polls `load`, which runs where it is polled, to its answer within the
/// decode budget.
fn poll_to_end(
    mut load: Pin<Box<dyn Future<Output = Result<DecodedImage, ImageProviderError>> + Send>>,
) -> Result<DecodedImage, ImageProviderError> {
    let deadline = Instant::now() + DECODE_BUDGET;
    let mut ctx = std::task::Context::from_waker(std::task::Waker::noop());
    loop {
        if let std::task::Poll::Ready(answer) = load.as_mut().poll(&mut ctx) {
            return answer;
        }
        assert!(
            Instant::now() < deadline,
            "the load did not answer within the {DECODE_BUDGET:?} budget"
        );
        std::thread::sleep(POLL_INTERVAL);
    }
}
