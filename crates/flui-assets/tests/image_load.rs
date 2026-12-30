//! `ImageCache::load`: a decoded-image load on the lanes it is
//! given, shared by every request for a source and owned by the cache
//! rather than by any one request. A load the lanes or its request drop
//! unfinished is handed over to the next request still waiting.

use std::num::NonZeroUsize;
use std::sync::{Arc, OnceLock};

use flui_assets::{
    ImageCache, ImageCacheConfig, ImageLoadError, ImageLoadErrorKind, ImageSource, LoadServices,
};
use flui_foundation::memory::{MemoryPressureLevel, ReclaimMemory};
use flui_painting::paint::{DecodedImage, ImageRequest};
use flui_platform::assets::{AssetBundle, AssetKey, DirectoryAssets};
use flui_platform::executor::{Lane, SpawnError};
use flui_platform::testing::MemoryAssets;

use crate::lanes::{QueuedLanes, ThreadLanes, block_on};

/// Absolute path to the committed 4x2 RGBA fixture PNG.
fn fixture_path() -> &'static str {
    concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/tiny.png")
}

fn key(name: &str) -> AssetKey {
    AssetKey::try_new(name).expect("the test's asset key is valid")
}

/// A bundle over `directory`: the one value every load that must share an
/// identity goes through, since a new bundle is a new identity.
fn directory_bundle(directory: impl Into<std::path::PathBuf>) -> AssetBundle {
    AssetBundle::new(Arc::new(DirectoryAssets::new(directory)))
}

/// The bundle over the committed fixtures directory.
fn fixtures() -> &'static AssetBundle {
    static FIXTURES: OnceLock<AssetBundle> = OnceLock::new();
    FIXTURES
        .get_or_init(|| directory_bundle(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures")))
}

/// The fixture PNG, as the fixtures bundle serves it.
fn fixture_source() -> ImageSource {
    ImageSource::asset(key("tiny.png"), fixtures())
}

fn registry() -> ImageCache {
    ImageCache::default()
}

/// Loads asset `name` of `bundle` on a native host's default lanes and waits
/// for it.
fn load(
    registry: &ImageCache,
    bundle: &AssetBundle,
    name: &str,
) -> Result<DecodedImage, ImageLoadError> {
    block_on(registry.load(
        &ImageSource::asset(key(name), bundle),
        &ImageRequest::full(),
        &ThreadLanes::new().services(),
    ))
}

fn assert_fixture(image: &DecodedImage) {
    assert_eq!(
        (
            image.pixels.width(),
            image.pixels.height(),
            image.source_size
        ),
        (4, 2, (4, 2)),
        "the decoded image keeps the fixture's 4x2 dimensions"
    );
}

/// The file is read on the IO lane and decoded on the compute lane.
fn loads_on_the_given_lanes() {
    let lanes = QueuedLanes::new();
    let registry = registry();
    let pending = registry.load(&fixture_source(), &ImageRequest::full(), &lanes.services());
    assert_eq!(lanes.pending_io(), 1, "the read waits on the IO lane");
    lanes.run_until_idle();
    assert_eq!(lanes.computes(), 1, "the decode ran on the compute lane");
    assert_fixture(&block_on(pending).expect("the fixture decodes"));
}

/// With no lanes the load runs inside the request, where it is polled.
fn without_lanes_the_load_runs_where_it_is_polled() {
    let image = block_on(registry().load(
        &fixture_source(),
        &ImageRequest::full(),
        &LoadServices::new(),
    ))
    .expect("the fixture decodes");
    assert_fixture(&image);
}

/// Lanes with no room for the load leave its read to the request, which
/// runs it where it is polled; its decode waits for room on the compute
/// lane rather than running there too.
///
/// Red-check: answer the refusal as the load's failure.
/// ```diff
/// src/image_cache/loads.rs
/// -                Err(SpawnError::Saturated | SpawnError::Unavailable) => {
/// +                Err(SpawnError::Unavailable) => {
/// ```
fn saturated_lanes_leave_the_load_to_the_request() {
    let lanes = QueuedLanes::new();
    lanes.refuse(SpawnError::Saturated);
    let mut load = registry().load(&fixture_source(), &ImageRequest::full(), &lanes.services());
    poll_until(&mut load, || lanes.waiting_for_room() > 0);
    assert_eq!(
        (lanes.pending_io(), lanes.computes()),
        (0, 0),
        "read where it is polled"
    );

    lanes.make_room();
    assert!(poll(&mut load).is_pending(), "the decode is on the lane");
    assert_eq!(lanes.computes(), 1);
    lanes.run_until_idle();
    let std::task::Poll::Ready(image) = poll(&mut load) else {
        panic!("the decode answered");
    };
    assert_fixture(&image.expect("the fixture decodes"));
}

/// A load read on the IO lane whose compute lane is full waits for room
/// there, leaving the IO lane's worker free, and decodes on the compute
/// lane once there is room.
///
/// Red-check: decode where the load runs when the compute lane refuses.
/// ```diff
/// src/image_cache/loads.rs
/// +                Err(SpawnError::Saturated) => break,
///                  Err(SpawnError::Saturated) => match lanes.room(Lane::Compute).await {
/// ```
fn a_full_compute_lane_is_waited_for_off_the_io_lane() {
    let lanes = QueuedLanes::new();
    lanes.refuse_lane(Lane::Compute, SpawnError::Saturated);
    let mut load = registry().load(&fixture_source(), &ImageRequest::full(), &lanes.services());
    lanes.run_io_until_idle();
    assert_eq!(lanes.waiting_for_room(), 1, "waits for the compute lane");
    assert_eq!(
        lanes.pending_io(),
        1,
        "the IO future yields while it waits, decoding nothing"
    );
    assert!(poll(&mut load).is_pending());

    lanes.make_room();
    lanes.run_until_idle();
    assert_eq!(lanes.computes(), 1, "the decode ran on the compute lane");
    assert_eq!(lanes.pending_io(), 0);
    let std::task::Poll::Ready(image) = poll(&mut load) else {
        panic!("the decode answered");
    };
    assert_fixture(&image.expect("the fixture decodes"));
}

/// A compute lane shutting down while a decode waits for room on it ends
/// the wait: the run ends, its decode not run, and gives up its place on
/// the IO lane.
///
/// Red-check: have the run wait on when the room it asks for is refused as shutting down (it never
/// ends).
/// ```diff
/// src/image_cache/loads.rs
///                      Ok(()) => {}
/// -                    Err(SpawnError::ShuttingDown) => return None,
/// +                    Err(SpawnError::ShuttingDown) => std::future::pending().await,
/// ```
fn a_lane_shutting_down_ends_the_wait_for_room() {
    let lanes = QueuedLanes::new();
    lanes.refuse_lane(Lane::Compute, SpawnError::Saturated);
    let load = registry().load(&fixture_source(), &ImageRequest::full(), &lanes.services());
    lanes.run_io_until_idle();
    assert_eq!(lanes.waiting_for_room(), 1);

    lanes.refuse_lane(Lane::Compute, SpawnError::ShuttingDown);
    lanes.run_io_until_idle();
    assert_eq!(
        (
            lanes.waiting_for_room(),
            lanes.pending_io(),
            lanes.computes()
        ),
        (0, 0, 0),
        "the run ended without its decode"
    );
    drop(load);
}

pub(crate) fn poll<F: std::future::Future + Unpin>(load: &mut F) -> std::task::Poll<F::Output> {
    std::pin::Pin::new(load).poll(&mut std::task::Context::from_waker(std::task::Waker::noop()))
}

/// Polls `load` until `done`, which must hold before it settles.
fn poll_until<F: std::future::Future + Unpin>(load: &mut F, done: impl Fn() -> bool) {
    for _ in 0..1_000 {
        if done() {
            return;
        }
        assert!(poll(load).is_pending(), "settled before it waited");
    }
    panic!("never waited");
}

/// A missing file resolves to a typed error, and the next load succeeds.
fn a_missing_file_is_an_error_and_the_next_load_succeeds() {
    let registry = registry();
    let result = load(&registry, fixtures(), "does-not-exist.png");
    assert!(
        matches!(&result, Err(error) if matches!(error.kind(), ImageLoadErrorKind::NotFound)),
        "a nonexistent key is a typed error, got {result:?}",
    );
    assert_fixture(&load(&registry, fixtures(), "tiny.png").expect("the next load succeeds"));
}

/// Dropping one of two requests, the one that started the load or the one
/// that joined it, leaves the load running for the other.
///
/// Red-check: cancel the load when any subscriber leaves.
/// ```diff
/// src/image_cache/loads.rs
/// -                    if pending.subscribers == 0 {
/// +                    if true {
/// ```
fn a_request_that_leaves_does_not_cancel_the_load_for_the_rest() {
    for drop_lead in [false, true] {
        let lanes = QueuedLanes::new();
        let registry = registry();
        let lead = registry.load(&fixture_source(), &ImageRequest::full(), &lanes.services());
        let joined = registry.load(&fixture_source(), &ImageRequest::full(), &lanes.services());
        assert_eq!(lanes.pending_io(), 1, "one load for both requests");
        let kept = if drop_lead {
            drop(lead);
            joined
        } else {
            drop(joined);
            lead
        };
        lanes.run_until_idle();
        assert_fixture(&block_on(kept).expect("the load ran for the request still waiting"));
    }
}

/// A load running inside a request that leaves is taken over by the next
/// request still waiting.
///
/// Red-check: answer a closed load as a failure instead of handing it over.
/// ```diff
/// src/image_cache/loads.rs
/// -                Poll::Ready(None) => self.hand_over(),
/// +                Poll::Ready(None) => {
/// +                    let closed = ImageLoadErrorKind::Panicked { message: None };
/// +                    return Poll::Ready(self.answer(Err(closed)));
/// +                }
/// ```
fn a_load_whose_request_left_is_taken_over() {
    let registry = registry();
    let lead = registry.load(
        &fixture_source(),
        &ImageRequest::full(),
        &LoadServices::new(),
    );
    let joined = registry.load(
        &fixture_source(),
        &ImageRequest::full(),
        &LoadServices::new(),
    );
    drop(lead);
    assert_fixture(&block_on(joined).expect("the waiting request took the load over"));
}

/// Lanes that shut down with a load queued drop it; a request from another
/// runtime still waiting takes it over on its own lanes. A new request on
/// the retired lanes is refused with a typed error.
///
/// Red-check: answer a closed load as a failure instead of handing it over.
/// ```diff
/// src/image_cache/loads.rs
/// -                Poll::Ready(None) => self.hand_over(),
/// +                Poll::Ready(None) => {
/// +                    let closed = ImageLoadErrorKind::Panicked { message: None };
/// +                    return Poll::Ready(self.answer(Err(closed)));
/// +                }
/// ```
fn a_load_on_lanes_that_shut_down_is_taken_over_on_other_lanes() {
    let retiring = QueuedLanes::new();
    let other = ThreadLanes::new();
    let registry = registry();
    let first = registry.load(
        &fixture_source(),
        &ImageRequest::full(),
        &retiring.services(),
    );
    let second = registry.load(&fixture_source(), &ImageRequest::full(), &other.services());
    retiring.shut_down();
    assert_fixture(&block_on(second).expect("the other runtime's request took the load over"));
    assert_fixture(&block_on(first).expect("the first request then finds the image kept"));

    let refused = block_on(registry.load(
        &ImageSource::asset(key("never-loaded.png"), fixtures()),
        &ImageRequest::full(),
        &retiring.services(),
    ));
    assert!(
        matches!(
            &refused,
            Err(error) if matches!(
                error.kind(),
                ImageLoadErrorKind::LanesRefused(SpawnError::ShuttingDown)
            )
        ),
        "retired lanes refuse a new load, got {refused:?}"
    );
}

/// A load cancelled before its read never asks for a decode slot or reaches
/// the decoder, and the one slot stays free for the next load.
///
/// Red-check: poll the read before the cancel signal and skip the cancelled
/// check before the decode slot (the decoder is reached).
/// ```diff
/// src/image_cache/loads.rs
/// -        if Pin::new(&mut cancel).poll(ctx).is_ready() {
/// -            return Poll::Ready(());
/// -        }
/// -        run.as_mut().poll(ctx)
/// +        let polled = run.as_mut().poll(ctx);
/// +        if Pin::new(&mut cancel).poll(ctx).is_ready() {
/// +            return Poll::Ready(());
/// +        }
/// +        polled
/// @@
/// -        if ticket.is_cancelled() {
/// -            return None;
/// -        }
///          let slot = self.decodes.acquire(ticket.order, &ticket.rank).await?;
/// ```
fn a_cancelled_load_never_reaches_the_decoder() {
    let lanes = QueuedLanes::new();
    let registry = ImageCache::new(ImageCacheConfig::default().decode_threads(NonZeroUsize::MIN));
    drop(registry.load(&fixture_source(), &ImageRequest::full(), &lanes.services()));
    lanes.run_until_idle();
    assert_eq!(lanes.computes(), 0, "the cancelled load never decoded");
    assert_eq!(lanes.pending_io(), 0, "and its read is gone");

    // Bytes already held are ready at the first poll, so only the cancel signal's turn before it
    // keeps them from the decoder.
    let held = ImageSource::memory(flui_assets::EncodedImage::new(
        include_bytes!("fixtures/tiny.png").to_vec(),
    ));
    drop(registry.load(&held, &ImageRequest::full(), &lanes.services()));
    lanes.run_until_idle();
    assert_eq!(
        lanes.computes(),
        0,
        "a cancelled load of held bytes never decoded"
    );

    let next = registry.load(&fixture_source(), &ImageRequest::full(), &lanes.services());
    lanes.run_until_idle();
    assert_fixture(&block_on(next).expect("the decode slot is free"));
}

/// The compute lane retires before the IO lane and drops the decode it
/// accepted: the load closes unsettled and the request on other lanes takes
/// it over, rather than every request failing with the retiring lanes.
///
/// Red-check: settle a dropped decode as `DecodeFailed`.
/// ```diff
/// src/image_cache/loads.rs
/// -                Ok(()) => return rx.await.ok().flatten(),
/// +                Ok(()) => {
/// +                    let dropped = ImageLoadErrorKind::Panicked { message: None };
/// +                    return rx.await.unwrap_or(Some(Err(dropped)));
/// +                }
/// ```
fn a_decode_its_lanes_drop_is_taken_over_on_other_lanes() {
    let retiring = QueuedLanes::new();
    let other = ThreadLanes::new();
    let registry = registry();
    let first = registry.load(
        &fixture_source(),
        &ImageRequest::full(),
        &retiring.services(),
    );
    let second = registry.load(&fixture_source(), &ImageRequest::full(), &other.services());
    retiring.run_io_until_idle();
    assert_eq!(
        retiring.computes(),
        1,
        "the read is done and its decode queued"
    );
    retiring.drop_compute();
    retiring.run_io_until_idle();
    assert_fixture(&block_on(second).expect("the other lanes' request took the load over"));
    assert_fixture(&block_on(first).expect("the first request then finds the image kept"));
}

/// Lanes shutting down refuse the decode: the load closes unsettled instead
/// of decoding on the retiring IO lane, and the request on other lanes takes
/// it over.
///
/// Red-check: decode a `ShuttingDown` refusal inline (the image is decoded
/// on the retiring lane).
/// ```diff
/// src/image_cache/loads.rs
///                  // decode included: it closes unsettled, as above.
/// -                Err(SpawnError::ShuttingDown) => return None,
/// +                Err(SpawnError::ShuttingDown) => break,
/// ```
fn a_decode_refused_by_retiring_lanes_is_taken_over_on_other_lanes() {
    let retiring = QueuedLanes::new();
    let other = ThreadLanes::new();
    let registry = registry();
    let first = registry.load(
        &fixture_source(),
        &ImageRequest::full(),
        &retiring.services(),
    );
    let second = registry.load(&fixture_source(), &ImageRequest::full(), &other.services());
    retiring.refuse(SpawnError::ShuttingDown);
    retiring.run_until_idle();
    let source = fixture_source();
    assert!(
        registry.get(&source, &ImageRequest::full()).is_none(),
        "the retiring IO lane decoded nothing"
    );
    assert_fixture(&block_on(second).expect("the other lanes' request took the load over"));
    drop(first);
}

/// Loads with no lanes run only while polled, so ones their caller holds
/// unpolled hold nothing: the load it awaits gets a load slot even when
/// there are more held loads than slots, and a request for a held source
/// runs the load itself instead of waiting on a run nobody drives.
///
/// Red-check: admit a load without lanes when it is created (the awaited
/// load never starts).
/// ```diff
/// src/image_cache/loads.rs
/// -        if load.services.lanes.is_some() {
/// +        if true {
/// ```
fn loads_held_unpolled_leave_the_load_to_the_awaited_one() {
    let registry = ImageCache::new(ImageCacheConfig::default().decode_threads(NonZeroUsize::MIN));
    let held: Vec<_> = (0..8)
        .map(|index| {
            registry.load(
                &ImageSource::asset(key(&format!("held-{index}.png")), fixtures()),
                &ImageRequest::full(),
                &LoadServices::new(),
            )
        })
        .collect();
    assert_fixture(
        &block_on(registry.load(
            &fixture_source(),
            &ImageRequest::full(),
            &LoadServices::new(),
        ))
        .expect("the awaited load runs"),
    );
    drop(held);

    let shared = ImageCache::default();
    let held = shared.load(
        &fixture_source(),
        &ImageRequest::full(),
        &LoadServices::new(),
    );
    let lanes = ThreadLanes::new();
    assert_fixture(
        &block_on(shared.load(&fixture_source(), &ImageRequest::full(), &lanes.services()))
            .expect("the request for the held source loads it"),
    );
    drop(held);
}

/// A key that names no regular file is refused as `NotAFile`: the bundle
/// opens only a regular file (ADR-0384 §2), and the cache keeps its kind.
///
/// Red-check: map `AssetLoadError::NotAFile` to `Io` in `from_asset`.
/// ```diff
/// src/error.rs
/// -            AssetLoadError::NotAFile { .. } => Self::NotAFile,
/// +            AssetLoadError::NotAFile { .. } => Self::Io(Arc::new(std::io::ErrorKind::Other.into())),
/// ```
fn a_path_that_is_not_a_regular_file_is_refused() {
    let refused = block_on(registry().load(
        &ImageSource::asset(
            key("fixtures"),
            &directory_bundle(concat!(env!("CARGO_MANIFEST_DIR"), "/tests")),
        ),
        &ImageRequest::full(),
        &LoadServices::new(),
    ));
    assert!(
        matches!(&refused, Err(error) if matches!(error.kind(), ImageLoadErrorKind::NotAFile)),
        "a directory is refused, got {refused:?}"
    );
}

/// Two bundles never share an image under one key: each is its own identity,
/// so the cache loads, keeps and answers `get` for each separately, as two
/// applications' assets of one name would need.
///
/// Red-check: leave the bundle out of the source's cache identity (the second
/// load answers the first bundle's 4x2 image, and `get` finds it).
/// ```diff
/// src/image_cache/loads.rs
/// -                authority: bundle.authority(),
/// +                authority: {
/// +                    static FIRST: std::sync::OnceLock<AssetAuthority> = std::sync::OnceLock::new();
/// +                    FIRST.get_or_init(|| bundle.authority()).clone()
/// +                },
/// ```
fn two_bundles_never_share_an_image_under_one_key() {
    let mut wide = Vec::new();
    image::RgbaImage::new(2, 3)
        .write_to(
            &mut std::io::Cursor::new(&mut wide),
            image::ImageFormat::Png,
        )
        .expect("the second image encodes");
    let tiny = std::fs::read(fixture_path()).expect("the fixture is read");
    let first = AssetBundle::new(Arc::new(MemoryAssets::new().asset(key("a.png"), tiny)));
    let second = AssetBundle::new(Arc::new(MemoryAssets::new().asset(key("a.png"), wide)));
    let cache = registry();

    assert_fixture(&load(&cache, &first, "a.png").expect("the first bundle's image decodes"));
    let source = ImageSource::asset(key("a.png"), &second);
    assert!(
        cache.get(&source, &ImageRequest::full()).is_none(),
        "the first bundle's image is not the second's"
    );
    let image = load(&cache, &second, "a.png").expect("the second bundle's image decodes");
    assert_eq!(
        (image.pixels.width(), image.pixels.height()),
        (2, 3),
        "the second bundle answers its own bytes"
    );
    assert_eq!(
        cache
            .get(&source, &ImageRequest::full())
            .map(|kept| (kept.pixels.width(), kept.pixels.height())),
        Some((2, 3))
    );
    assert_fixture(
        &cache
            .get(
                &ImageSource::asset(key("a.png"), &first),
                &ImageRequest::full(),
            )
            .expect("the first bundle's image is still kept"),
    );

    let empty = AssetBundle::new(Arc::new(MemoryAssets::new()));
    let missing = load(&cache, &empty, "a.png");
    assert!(
        matches!(&missing, Err(error) if matches!(error.kind(), ImageLoadErrorKind::NotFound)),
        "a bundle without the key does not borrow another's image, got {missing:?}"
    );
}

/// An asset over the 256 MiB encoded-image cap fails with `TooLarge`: the
/// cache asks the bundle for at most that many bytes, and the bundle refuses
/// before it buffers. `set_len` makes the file without writing its bytes.
fn an_oversized_file_is_refused_before_it_is_read() {
    let files = FixtureCopies::new("oversized");
    let path = files.directory.join("huge.png");
    std::fs::File::create(&path)
        .and_then(|file| file.set_len(256 * 1024 * 1024 + 1))
        .expect("oversized test file is created");
    let registry = budgeted(FIXTURE_BYTES);
    let result = load(&registry, &files.bundle, "huge.png");
    assert!(
        matches!(&result, Err(error)
            if matches!(error.kind(), ImageLoadErrorKind::TooLarge { limit } if *limit == 256 * 1024 * 1024)),
        "an oversized file is refused by size, got {result:?}"
    );
}

/// Copies of the 4x2 fixture (32 decoded bytes each) under distinct keys, in
/// a directory removed on drop, served by one bundle.
struct FixtureCopies {
    directory: std::path::PathBuf,
    bundle: AssetBundle,
}

/// Decoded bytes of one fixture image.
const FIXTURE_BYTES: usize = 4 * 2 * 4;

impl FixtureCopies {
    fn new(name: &str) -> Self {
        let directory = std::env::temp_dir().join(format!(
            "flui-assets-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("test clock is after the epoch")
                .as_nanos()
        ));
        std::fs::create_dir(&directory).expect("test directory is created");
        let bundle = directory_bundle(&directory);
        Self { directory, bundle }
    }

    fn copy(&self, name: &str) -> String {
        let path = self.directory.join(name);
        std::fs::copy(fixture_path(), &path).expect("fixture is copied");
        name.to_owned()
    }
}

impl Drop for FixtureCopies {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.directory);
    }
}

fn budgeted(bytes: usize) -> flui_assets::ImageCache {
    ImageCache::new(ImageCacheConfig::default().budget(bytes))
}

fn is_kept(registry: &flui_assets::ImageCache, bundle: &AssetBundle, name: &str) -> bool {
    registry
        .get(
            &ImageSource::asset(key(name), bundle),
            &ImageRequest::full(),
        )
        .is_some()
}

fn budget_evicts_the_least_recently_used_image() {
    let files = FixtureCopies::new("budget");
    let registry = budgeted(2 * FIXTURE_BYTES);
    let [a, b, c] = ["a.png", "b.png", "c.png"].map(|name| files.copy(name));
    for path in [&a, &b, &c] {
        load(&registry, &files.bundle, path.as_str()).expect("fixture decodes");
    }
    assert!(
        !is_kept(&registry, &files.bundle, &a),
        "the oldest image goes past the budget"
    );
    assert!(is_kept(&registry, &files.bundle, &b) && is_kept(&registry, &files.bundle, &c));
}

fn an_image_over_the_budget_is_returned_but_not_kept() {
    let files = FixtureCopies::new("over-budget");
    let registry = budgeted(FIXTURE_BYTES - 1);
    let path = files.copy("large.png");
    let image = load(&registry, &files.bundle, path.as_str()).expect("fixture decodes");
    assert_eq!((image.pixels.width(), image.pixels.height()), (4, 2));
    assert!(!is_kept(&registry, &files.bundle, &path));
}

fn trims_by_pressure_level(level: MemoryPressureLevel, older_kept: bool, newer_kept: bool) {
    let files = FixtureCopies::new("pressure");
    let registry = budgeted(2 * FIXTURE_BYTES);
    let [older, newer] = ["older.png", "newer.png"].map(|name| files.copy(name));
    for path in [&older, &newer] {
        load(&registry, &files.bundle, path.as_str()).expect("fixture decodes");
    }

    registry.reclaim(level);

    assert_eq!(
        is_kept(&registry, &files.bundle, &older),
        older_kept,
        "{level:?}"
    );
    assert_eq!(
        is_kept(&registry, &files.bundle, &newer),
        newer_kept,
        "{level:?}"
    );
    let reloaded = load(&registry, &files.bundle, older.as_str()).expect("reloads");
    assert_eq!((reloaded.pixels.width(), reloaded.pixels.height()), (4, 2));
}

fn moderate_pressure_trims_to_half_the_budget() {
    trims_by_pressure_level(MemoryPressureLevel::Moderate, false, true);
}

fn critical_pressure_drops_every_image() {
    trims_by_pressure_level(MemoryPressureLevel::Critical, false, false);
}

/// A registry keeps decoded images within its byte budget, least recently used
/// first, and gives them back under memory pressure by level.
#[test]
fn decoded_images_stay_within_their_byte_budget_and_give_back_under_pressure() {
    crate::cases::run_cases(&[
        (
            "budget evicts the least recent",
            budget_evicts_the_least_recently_used_image,
        ),
        (
            "an image over the budget",
            an_image_over_the_budget_is_returned_but_not_kept,
        ),
        (
            "moderate pressure",
            moderate_pressure_trims_to_half_the_budget,
        ),
        ("critical pressure", critical_pressure_drops_every_image),
    ]);
}

/// A load runs on the lanes it is given, or where it is polled without
/// them, is shared by every request for its source, is handed over when it
/// is dropped unfinished, and never decodes once cancelled.
#[test]
fn image_loads_run_on_their_lanes_and_survive_the_requests_that_leave() {
    crate::cases::run_cases(&[
        ("on the given lanes", loads_on_the_given_lanes),
        ("a bundle that panics", a_bundle_that_panics),
        (
            "without lanes",
            without_lanes_the_load_runs_where_it_is_polled,
        ),
        (
            "saturated lanes",
            saturated_lanes_leave_the_load_to_the_request,
        ),
        (
            "a full compute lane is waited for off the IO lane",
            a_full_compute_lane_is_waited_for_off_the_io_lane,
        ),
        (
            "a lane shutting down ends the wait for room",
            a_lane_shutting_down_ends_the_wait_for_room,
        ),
        (
            "missing file recovery",
            a_missing_file_is_an_error_and_the_next_load_succeeds,
        ),
        (
            "oversized file",
            an_oversized_file_is_refused_before_it_is_read,
        ),
        (
            "a request leaves",
            a_request_that_leaves_does_not_cancel_the_load_for_the_rest,
        ),
        (
            "the running request leaves",
            a_load_whose_request_left_is_taken_over,
        ),
        (
            "lanes shut down",
            a_load_on_lanes_that_shut_down_is_taken_over_on_other_lanes,
        ),
        (
            "cancelled before the read",
            a_cancelled_load_never_reaches_the_decoder,
        ),
        (
            "compute lane retires first",
            a_decode_its_lanes_drop_is_taken_over_on_other_lanes,
        ),
        (
            "compute lane refuses while shutting down",
            a_decode_refused_by_retiring_lanes_is_taken_over_on_other_lanes,
        ),
        (
            "unpolled loads hold nothing",
            loads_held_unpolled_leave_the_load_to_the_awaited_one,
        ),
        (
            "not a regular file",
            a_path_that_is_not_a_regular_file_is_refused,
        ),
        (
            "two bundles under one key",
            two_bundles_never_share_an_image_under_one_key,
        ),
    ]);
}

/// A source whose `load` itself panics, before it returns a future,
/// counting its calls.
struct PanickingAssets {
    loads: std::sync::atomic::AtomicUsize,
}

impl flui_platform::assets::AssetSource for PanickingAssets {
    fn load(&self, _key: &AssetKey, _limit: u64) -> flui_platform::assets::AssetFuture<Vec<u8>> {
        self.loads.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        panic!("the bundle failed");
    }
}

/// A bundle whose `load` panics fails the load with `Panicked` and its
/// message, on lanes and without them, unwinding through neither the lane
/// nor the request, and nothing reads before the load is run.
///
/// Red-check: call `bundle.load` in `fetch` rather than inside the future
/// it returns (the panic unwinds out of `ImageCache::load` without lanes).
/// ```diff
/// src/image_cache/loads.rs
/// -            Box::pin(async move {
/// -                bundle
/// -                    .load(&key, MAX_ENCODED_IMAGE_BYTES)
/// -                    .await
/// +            let read = bundle.load(&key, MAX_ENCODED_IMAGE_BYTES);
/// +            Box::pin(async move {
/// +                read.await
/// ```
fn a_bundle_that_panics() {
    let source = Arc::new(PanickingAssets {
        loads: std::sync::atomic::AtomicUsize::new(0),
    });
    let bundle =
        AssetBundle::new(Arc::clone(&source) as Arc<dyn flui_platform::assets::AssetSource>);
    let key = AssetKey::try_new("logo.png").expect("a valid key");
    let panicked = |answered: &Result<DecodedImage, ImageLoadError>| {
        matches!(
            answered,
            Err(error) if matches!(
                error.kind(),
                ImageLoadErrorKind::Panicked { message: Some(message) }
                    if message.as_ref() == "the bundle failed"
            )
        )
    };

    let cache = registry();
    let lanes = QueuedLanes::new();
    let pending = cache.load(
        &ImageSource::asset(key.clone(), &bundle),
        &ImageRequest::full(),
        &lanes.services(),
    );
    assert_eq!(
        source.loads.load(std::sync::atomic::Ordering::SeqCst),
        0,
        "nothing is read before the load runs"
    );
    lanes.run_until_idle();
    let answered = block_on(pending);
    assert!(panicked(&answered), "on lanes: {answered:?}");

    let answered = block_on(cache.load(
        &ImageSource::asset(key, &bundle),
        &ImageRequest::full(),
        &LoadServices::new(),
    ));
    assert!(panicked(&answered), "without lanes: {answered:?}");
    assert_eq!(source.loads.load(std::sync::atomic::Ordering::SeqCst), 2);
}
