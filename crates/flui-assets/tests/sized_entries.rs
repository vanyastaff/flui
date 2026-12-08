//! `ImageCache::load` with an `ImageRequest`: one entry per source, holding
//! the largest decode its requests needed and, while that decode is below the
//! source, the encoded bytes a larger request decodes again (ADR-0422 §4).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::task::Poll;

use flui_assets::{
    EncodedImage, ImageCache, ImageCacheConfig, ImageLoad, ImageLoadErrorKind, ImageRequest,
    ImageSource,
};
use flui_foundation::memory::{MemoryPressureLevel, ReclaimMemory};
use flui_foundation::sync::CrossThreadMutex;
use flui_painting::paint::DecodedImage;
use flui_platform::assets::{AssetBundle, AssetFuture, AssetKey, AssetSource};

use crate::image_load::poll;
use crate::lanes::{QueuedLanes, block_on};

/// The source size every case decodes.
const SOURCE: (u32, u32) = (400, 300);

/// A PNG of `width` by `height` pixels whose colours vary, so it does not
/// compress to nothing.
fn png(width: u32, height: u32) -> Vec<u8> {
    let image = image::RgbaImage::from_fn(width, height, |x, y| {
        let shade = u8::try_from((x * 7 + y * 13) % 256).expect("BUG: a value below 256");
        image::Rgba([shade, shade.wrapping_mul(3), 255 - shade, 255])
    });
    let mut bytes = Vec::new();
    image
        .write_to(
            &mut std::io::Cursor::new(&mut bytes),
            image::ImageFormat::Png,
        )
        .expect("the test image encodes");
    bytes
}

/// An asset source holding one image under every key, which a case may
/// replace, counting the reads it is asked for.
struct CountingAssets {
    bytes: CrossThreadMutex<Vec<u8>>,
    reads: AtomicUsize,
}

impl AssetSource for CountingAssets {
    fn load(&self, _key: &AssetKey, _limit: u64) -> AssetFuture<Vec<u8>> {
        self.reads.fetch_add(1, Ordering::SeqCst);
        let bytes = self.bytes.lock().clone();
        Box::pin(std::future::ready(Ok(bytes)))
    }
}

/// One cache, the asset it loads and the lanes it loads on.
struct Fixture {
    cache: Arc<ImageCache>,
    assets: Arc<CountingAssets>,
    bundle: AssetBundle,
    source: ImageSource,
    lanes: Arc<QueuedLanes>,
}

impl Fixture {
    fn new() -> Self {
        Self::budgeted(ImageCacheConfig::default())
    }

    fn budgeted(config: ImageCacheConfig) -> Self {
        let assets = Arc::new(CountingAssets {
            bytes: CrossThreadMutex::new(png(SOURCE.0, SOURCE.1)),
            reads: AtomicUsize::new(0),
        });
        let bundle = AssetBundle::new(Arc::clone(&assets) as Arc<dyn AssetSource>);
        let key = AssetKey::try_new("photo.png").expect("the test's asset key is valid");
        Self {
            cache: Arc::new(ImageCache::new(config)),
            assets,
            source: ImageSource::asset(key, &bundle),
            bundle,
            lanes: QueuedLanes::new(),
        }
    }

    /// Another source of the same bundle, which answers the same image.
    fn other(&self, name: &str) -> ImageSource {
        let key = AssetKey::try_new(name).expect("the test's asset key is valid");
        ImageSource::asset(key, &self.bundle)
    }

    fn load(&self, request: &ImageRequest) -> ImageLoad {
        self.load_of(&self.source, request)
    }

    fn load_of(&self, source: &ImageSource, request: &ImageRequest) -> ImageLoad {
        self.cache.load(source, request, &self.lanes.services())
    }

    /// Loads `request` and runs the lanes until it answers.
    fn settle(&self, request: &ImageRequest) -> DecodedImage {
        self.settle_of(&self.source, request)
    }

    /// Loads `request` of `source` and runs the lanes until it answers.
    fn settle_of(&self, source: &ImageSource, request: &ImageRequest) -> DecodedImage {
        let mut load = self.load_of(source, request);
        self.lanes.run_until_idle();
        answered(&mut load)
    }

    /// Whether the cache keeps `source` at a size covering 100x75. A covering
    /// probe makes the entry most recently used.
    fn keeps(&self, source: &ImageSource) -> bool {
        self.cache.get(source, &sized(100, 75)).is_some()
    }

    fn reads(&self) -> usize {
        self.assets.reads.load(Ordering::SeqCst)
    }
}

/// The answer of a load that has settled.
fn answered(load: &mut ImageLoad) -> DecodedImage {
    let Poll::Ready(answer) = poll(load) else {
        panic!("the load has not answered");
    };
    answer.expect("the test image decodes")
}

fn sized(width: u32, height: u32) -> ImageRequest {
    ImageRequest::new(move |_source| (width, height))
}

fn pixels(image: &DecodedImage) -> (u32, u32) {
    (image.pixels.width(), image.pixels.height())
}

/// A request answering 100x75 for the 400x300 source keeps 100x75, and
/// reports the source's size beside it.
///
/// Red-check: decode with `Image::decode` (the load keeps 400x300).
fn a_request_keeps_the_size_it_answers() {
    let fixture = Fixture::new();
    let request = ImageRequest::new(|(width, height)| (width / 4, height / 4));
    let decoded = block_on(fixture.cache.load(
        &fixture.source,
        &request,
        &flui_assets::LoadServices::new(),
    ))
    .expect("the test image decodes");
    assert_eq!(pixels(&decoded), (100, 75));
    assert_eq!(decoded.source_size, SOURCE);
    let kept = fixture
        .cache
        .get(&fixture.source, &request)
        .expect("the entry covers its own request");
    assert_eq!((pixels(&kept), kept.source_size), ((100, 75), SOURCE));
}

/// Two requests of different sizes joined to one load read the source once
/// and decode it once, at the per-axis largest of the two.
///
/// Red-check: decode at the lead's request alone (200x50, and the joined
/// request is answered short or decodes again).
fn joined_requests_decode_once_at_their_largest() {
    let fixture = Fixture::new();
    let mut wide = fixture.load(&sized(200, 50));
    let mut tall = fixture.load(&sized(100, 150));
    assert_eq!(fixture.lanes.pending_io(), 1, "one load for both requests");
    fixture.lanes.run_until_idle();
    let (wide, tall) = (answered(&mut wide), answered(&mut tall));
    assert_eq!((pixels(&wide), pixels(&tall)), ((200, 150), (200, 150)));
    assert_eq!(
        (fixture.reads(), fixture.lanes.computes()),
        (1, 1),
        "one read and one decode"
    );
}

/// A request the entry covers answers at once: nothing is read, spawned or
/// decoded.
///
/// Red-check: treat every request as a miss (a second read and decode).
fn a_covered_request_loads_nothing() {
    let fixture = Fixture::new();
    fixture.settle(&sized(200, 150));
    let mut covered = fixture.load(&sized(100, 75));
    assert_eq!(fixture.lanes.pending_io(), 0, "nothing is spawned");
    let answer = answered(&mut covered);
    assert_eq!(pixels(&answer), (200, 150), "the entry answers");
    assert_eq!((fixture.reads(), fixture.lanes.computes()), (1, 1));
}

/// A request larger than the entry decodes again from the bytes the entry
/// kept, without a second read, and the entry grows.
///
/// Red-check: keep no encoded bytes in the entry (the upgrade reads again).
fn an_upgrade_decodes_from_the_kept_bytes() {
    let fixture = Fixture::new();
    fixture.settle(&sized(100, 75));
    let upgraded = fixture.settle(&sized(200, 150));
    assert_eq!(pixels(&upgraded), (200, 150));
    assert_eq!(
        (fixture.reads(), fixture.lanes.computes()),
        (1, 2),
        "decoded again, read once"
    );
    let full = fixture.settle(&ImageRequest::full());
    assert_eq!(pixels(&full), SOURCE);
    assert_eq!((fixture.reads(), fixture.lanes.computes()), (1, 3));
    assert_eq!(
        fixture
            .cache
            .get(&fixture.source, &sized(100, 75))
            .map(|kept| pixels(&kept)),
        Some(SOURCE),
        "the entry holds the largest decode"
    );
}

/// Moderate memory pressure drops the kept bytes and leaves the entry: an
/// upgrade after it reads the source again.
///
/// Red-check: leave the kept bytes under pressure (one read).
fn an_upgrade_after_pressure_reads_again() {
    let fixture = Fixture::new();
    fixture.settle(&sized(100, 75));
    fixture.cache.reclaim(MemoryPressureLevel::Moderate);
    assert!(
        fixture
            .cache
            .get(&fixture.source, &sized(100, 75))
            .is_some(),
        "the entry stays within half the budget"
    );
    let upgraded = fixture.settle(&sized(200, 150));
    assert_eq!(pixels(&upgraded), (200, 150));
    assert_eq!(fixture.reads(), 2, "the source is read again");
}

/// A source has one upgrade in flight. A request the entry covers answers
/// at once during it; one that joins before its decode chose a size is
/// served by it; one that joins after waits for it, then upgrades once more.
///
/// Red-check: answer a request joined after the decode chose its size with
/// that decode (the 400x300 request gets 200x150).
fn one_upgrade_in_flight_and_the_late_request_upgrades_after_it() {
    let fixture = Arc::new(Fixture::new());
    fixture.settle(&sized(100, 75));

    // Joins the upgrade from inside its decode, after its size is chosen.
    let late: Arc<CrossThreadMutex<Option<ImageLoad>>> = Arc::default();
    let armed = Arc::new(AtomicBool::new(false));
    let upgrade_request = {
        let (fixture, late, armed) = (Arc::clone(&fixture), Arc::clone(&late), Arc::clone(&armed));
        ImageRequest::new(move |_source| {
            if armed.swap(false, Ordering::SeqCst) {
                *late.lock() = Some(fixture.load(&ImageRequest::full()));
            }
            (200, 150)
        })
    };
    let mut upgrade = fixture.load(&upgrade_request);
    let mut joined = fixture.load(&sized(150, 100));
    assert_eq!(fixture.lanes.pending_io(), 1, "one upgrade in flight");
    let mut covered = fixture.load(&sized(50, 50));
    assert_eq!(
        pixels(&answered(&mut covered)),
        (100, 75),
        "the entry answers during the upgrade"
    );

    armed.store(true, Ordering::SeqCst);
    fixture.lanes.run_until_idle();
    assert_eq!(pixels(&answered(&mut upgrade)), (200, 150));
    assert_eq!(
        pixels(&answered(&mut joined)),
        (200, 150),
        "served by the upgrade it joined"
    );
    assert_eq!(fixture.lanes.computes(), 2, "the upgrade decoded once");

    let mut late = late.lock().take().expect("the decode chose its size");
    assert!(
        poll(&mut late).is_pending(),
        "the late request upgrades again"
    );
    fixture.lanes.run_until_idle();
    assert_eq!(pixels(&answered(&mut late)), SOURCE);
    assert_eq!(
        (fixture.reads(), fixture.lanes.computes()),
        (1, 3),
        "one more decode, from the kept bytes"
    );
}

/// Memory pressure during an upgrade from the kept bytes is not undone
/// when the upgrade settles: the upgraded entry keeps no bytes, and a still
/// larger request reads the source again.
///
/// Red-check: keep the upgrade's bytes whatever pressure came after its
/// admission (the full request decodes them, and the source is read once).
fn pressure_during_an_upgrade_keeps_its_bytes_out() {
    let fixture = Fixture::new();
    fixture.settle(&sized(100, 75));
    let mut upgrade = fixture.load(&sized(200, 150));
    fixture.cache.reclaim(MemoryPressureLevel::Moderate);
    fixture.lanes.run_until_idle();
    assert_eq!(pixels(&answered(&mut upgrade)), (200, 150));
    assert_eq!(fixture.reads(), 1, "the upgrade decoded the bytes it held");
    let full = fixture.settle(&ImageRequest::full());
    assert_eq!(pixels(&full), SOURCE);
    assert_eq!(fixture.reads(), 2, "the bytes left with the pressure");
}

/// Moderate pressure drops the kept bytes of every entry, and the budget's
/// total drops with them: a third entry then fits beside the two whose bytes
/// went, where with their bytes it would evict the first.
///
/// Red-check: drop the bytes of one entry only, or leave the total charged
/// for the bytes dropped (the first entry is evicted).
fn pressure_drops_every_entrys_bytes_from_the_total() {
    let encoded = png(SOURCE.0, SOURCE.1).len();
    let pixel_bytes = 100 * 75 * 4;
    assert!(
        encoded > pixel_bytes,
        "the case needs bytes larger than the pixels"
    );
    let fixture =
        Fixture::budgeted(ImageCacheConfig::default().budget(2 * (pixel_bytes + encoded)));
    let (first, second, third) = (
        fixture.source.clone(),
        fixture.other("second.png"),
        fixture.other("third.png"),
    );
    fixture.settle_of(&first, &sized(100, 75));
    fixture.settle_of(&second, &sized(100, 75));
    fixture.cache.reclaim(MemoryPressureLevel::Moderate);
    assert!(
        fixture.keeps(&first) && fixture.keeps(&second),
        "two entries without bytes stay within half the budget"
    );
    // Three entries with their bytes would pass the budget; two without and
    // one with fit it.
    fixture.settle_of(&third, &sized(100, 75));
    assert!(
        fixture.keeps(&first),
        "the first entry fits beside the rest"
    );
    assert!(fixture.keeps(&second) && fixture.keeps(&third));
}

/// A request whose subscriber left before the decode chose its size does
/// not size it: the entry keeps the size of the request still waiting,
/// whether the one that left led the load or joined it.
///
/// Red-check: leave a departed subscriber's waiter in the load (the decode
/// keeps 200x150).
fn a_request_that_left_does_not_size_the_decode() {
    for large_leads in [false, true] {
        let fixture = Fixture::new();
        let (mut small, large) = if large_leads {
            let large = fixture.load(&sized(200, 150));
            (fixture.load(&sized(100, 75)), large)
        } else {
            let small = fixture.load(&sized(100, 75));
            (small, fixture.load(&sized(200, 150)))
        };
        drop(large);
        fixture.lanes.run_until_idle();
        assert_eq!(
            pixels(&answered(&mut small)),
            (100, 75),
            "the larger request leading: {large_leads}"
        );
        assert!(
            fixture
                .cache
                .get(&fixture.source, &sized(200, 150))
                .is_none(),
            "the entry holds the size still asked for"
        );
    }
}

/// A request that panics on the size `message` names.
fn panicking(message: &'static str) -> ImageRequest {
    ImageRequest::new(move |_source| panic!("{message}"))
}

/// The panic message a settled load answered.
fn panic_message(load: &mut ImageLoad) -> String {
    let Poll::Ready(Err(error)) = poll(load) else {
        panic!("the load has not answered an error");
    };
    let ImageLoadErrorKind::Panicked { message } = error.kind() else {
        panic!("the load answered {error}, not a panic");
    };
    message.as_deref().unwrap_or("no message").to_owned()
}

/// A joined request whose size function panics fails its own load alone:
/// the sound request joined to the same decode gets its image.
///
/// Red-check: ask every joined request inside one containment (the sound
/// request answers `Panicked` too).
fn a_panicking_request_fails_only_its_own_load() {
    let fixture = Fixture::new();
    let mut sound = fixture.load(&sized(100, 75));
    let mut failing = fixture.load(&panicking("the request's size panics"));
    fixture.lanes.run_until_idle();
    assert_eq!(pixels(&answered(&mut sound)), (100, 75));
    assert_eq!(panic_message(&mut failing), "the request's size panics");
    assert!(fixture.keeps(&fixture.source), "the decode is kept");
}

/// When every joined request panics each load answers its own panic, and
/// the next load of the source decodes at its own size.
///
/// Red-check: fail the load with the first request's panic (the second
/// load answers the first one's message).
fn every_request_panicking_fails_each_with_its_own() {
    let fixture = Fixture::new();
    let mut first = fixture.load(&panicking("the first request panics"));
    let mut second = fixture.load(&panicking("the second request panics"));
    fixture.lanes.run_until_idle();
    assert_eq!(panic_message(&mut first), "the first request panics");
    assert_eq!(panic_message(&mut second), "the second request panics");
    assert!(!fixture.keeps(&fixture.source), "nothing is kept");
    assert_eq!(pixels(&fixture.settle(&sized(100, 75))), (100, 75));
    assert_eq!(fixture.reads(), 2, "the failed load is not kept");
}

/// A request that joins after the decode asked its requests, when every one
/// of them panicked, never ran: it is admitted again and gets its image.
///
/// Red-check: answer a late waiter the load's failure (it answers the
/// panic it had no part in).
fn a_late_request_is_not_failed_by_the_panics_before_it() {
    let fixture = Arc::new(Fixture::new());
    let late: Arc<CrossThreadMutex<Option<ImageLoad>>> = Arc::default();
    let failing_request = {
        let (fixture, late) = (Arc::clone(&fixture), Arc::clone(&late));
        ImageRequest::new(move |_source| {
            *late.lock() = Some(fixture.load(&sized(100, 75)));
            panic!("the request's size panics")
        })
    };
    let mut failing = fixture.load(&failing_request);
    fixture.lanes.run_until_idle();
    assert_eq!(panic_message(&mut failing), "the request's size panics");
    let mut late = late.lock().take().expect("the decode asked the request");
    assert!(poll(&mut late).is_pending(), "admitted again, it loads");
    fixture.lanes.run_until_idle();
    assert_eq!(pixels(&answered(&mut late)), (100, 75));
}

/// A source in memory keeps no encoded bytes beside its entry: its key
/// holds them already, and they are charged once, as the key's, through an
/// upgrade that replaces the entry and an eviction that drops it. The budget
/// is exact, so a byte charged twice, or left charged after the eviction,
/// evicts an entry the case expects kept.
///
/// Red-check: keep the bytes of a source in memory in its entry (the asset
/// evicts it), or leave a replaced or evicted entry's key bytes charged.
fn a_source_in_memory_is_charged_its_bytes_once() {
    let bytes = png(SOURCE.0, SOURCE.1);
    let (small, large) = (100 * 75 * 4, 200 * 150 * 4);
    // The asset's entry keeps encoded bytes as long as the memory source's.
    let (in_memory, asset) = (large + bytes.len(), small + bytes.len());
    let fixture = Fixture::budgeted(ImageCacheConfig::default().budget(in_memory + asset));
    let memory = ImageSource::memory(EncodedImage::new(bytes));
    let (first, second) = (fixture.source.clone(), fixture.other("second.png"));

    fixture.settle_of(&memory, &sized(100, 75));
    assert_eq!(
        pixels(&fixture.settle_of(&memory, &sized(200, 150))),
        (200, 150)
    );
    fixture.settle_of(&first, &sized(100, 75));
    assert!(
        fixture.keeps(&memory) && fixture.keeps(&first),
        "the upgraded entry and the asset fill the budget exactly"
    );

    // The least recently used, the source in memory, goes.
    fixture.settle_of(&second, &sized(100, 75));
    assert!(!fixture.keeps(&memory));
    assert!(fixture.keeps(&first) && fixture.keeps(&second));

    // Back at its upgraded size, it evicts the first asset alone.
    fixture.settle_of(&memory, &sized(200, 150));
    assert!(!fixture.keeps(&first), "the least recently used goes");
    assert!(
        fixture.keeps(&second) && fixture.keeps(&memory),
        "nothing of the evicted entry is still charged"
    );
}

/// An upgrade that fails answers its error and leaves the entry in place,
/// still served to every request it covers.
///
/// Red-check: remove the source's entry when its load fails (the covered
/// request misses).
fn a_failed_upgrade_keeps_the_entry() {
    let fixture = Fixture::new();
    fixture.settle(&sized(100, 75));
    // The kept bytes go, so the upgrade reads the rewritten source.
    fixture.cache.reclaim(MemoryPressureLevel::Moderate);
    *fixture.assets.bytes.lock() = b"not an image".to_vec();
    let mut upgrade = fixture.load(&ImageRequest::full());
    fixture.lanes.run_until_idle();
    let Poll::Ready(Err(error)) = poll(&mut upgrade) else {
        panic!("the upgrade has not failed");
    };
    assert!(
        matches!(error.kind(), ImageLoadErrorKind::Decode(_)),
        "{error}"
    );
    assert!(fixture.keeps(&fixture.source), "the entry stays");
}

/// An upgrade whose source now answers another size keeps the entry and
/// answers it: the image decoded first shows until it is evicted.
///
/// Red-check: replace the entry with whatever the upgrade decoded (the
/// answer is 200x100 of a 200x100 source).
fn an_upgrade_of_another_source_size_keeps_the_entry() {
    let fixture = Fixture::new();
    fixture.settle(&sized(100, 75));
    // The kept bytes go, so the upgrade reads the rewritten source.
    fixture.cache.reclaim(MemoryPressureLevel::Moderate);
    *fixture.assets.bytes.lock() = png(200, 100);
    let answer = fixture.settle(&ImageRequest::full());
    assert_eq!(fixture.reads(), 2, "the upgrade read the rewritten source");
    assert_eq!((pixels(&answer), answer.source_size), ((100, 75), SOURCE));
    let kept = fixture
        .cache
        .get(&fixture.source, &sized(100, 75))
        .expect("the entry is kept");
    assert_eq!((pixels(&kept), kept.source_size), ((100, 75), SOURCE));
}

/// The budget counts the encoded bytes an entry keeps beside its pixels. An
/// entry whose pixels fit but whose pixels and bytes do not is kept without
/// its bytes, so a larger request reads the source again; one whose pixels
/// do not fit is not kept.
///
/// Red-check: charge an entry its pixels alone (the budget one byte short
/// keeps the bytes, and the upgrade reads once), or refuse the whole entry
/// when its bytes do not fit (the budget one byte short keeps nothing).
fn the_budget_counts_the_kept_bytes() {
    let encoded = png(SOURCE.0, SOURCE.1).len();
    let pixel_bytes = 100 * 75 * 4;
    // The budget, whether the entry is kept, and the reads once a larger
    // request has loaded.
    for (budget, kept, reads) in [
        (pixel_bytes + encoded, true, 1),
        (pixel_bytes + encoded - 1, true, 2),
        (pixel_bytes, true, 2),
        (pixel_bytes - 1, false, 2),
    ] {
        let fixture = Fixture::budgeted(ImageCacheConfig::default().budget(budget));
        let answer = fixture.settle(&sized(100, 75));
        assert_eq!(pixels(&answer), (100, 75), "answered either way");
        assert_eq!(
            fixture
                .cache
                .get(&fixture.source, &sized(100, 75))
                .is_some(),
            kept,
            "a budget of {budget} for {pixel_bytes} pixel and {encoded} encoded bytes"
        );
        fixture.settle(&sized(200, 150));
        assert_eq!(
            fixture.reads(),
            reads,
            "a budget of {budget}: the upgrade decodes the kept bytes or reads again"
        );
    }
}

/// `get` asks the request for its size contained: one that panics answers
/// `None` without unwinding into the caller, and the entry stays.
///
/// Red-check: ask the request bare in `get` (the case unwinds).
fn a_get_whose_request_panics_answers_none() {
    let fixture = Fixture::new();
    fixture.settle(&sized(100, 75));
    let panicking = ImageRequest::new(|_source| panic!("the request's size panics"));
    assert!(fixture.cache.get(&fixture.source, &panicking).is_none());
    assert!(fixture.keeps(&fixture.source), "the entry stays");
}

/// A `get` the entry does not cover leaves the entry's place in the
/// eviction order: the entry probed and missed is still the first evicted.
///
/// Red-check: make the entry most recently used before checking that it
/// covers the request (the other entry is evicted instead).
fn a_get_miss_keeps_the_eviction_order() {
    let encoded = png(SOURCE.0, SOURCE.1).len();
    let entry_bytes = 100 * 75 * 4 + encoded;
    let fixture = Fixture::budgeted(ImageCacheConfig::default().budget(2 * entry_bytes));
    let (first, second, third) = (
        fixture.source.clone(),
        fixture.other("second.png"),
        fixture.other("third.png"),
    );
    fixture.settle_of(&first, &sized(100, 75));
    fixture.settle_of(&second, &sized(100, 75));
    assert!(
        fixture.cache.get(&first, &sized(200, 150)).is_none(),
        "the entry does not cover the larger request"
    );
    fixture.settle_of(&third, &sized(100, 75));
    assert!(!fixture.keeps(&first), "the least recently used goes");
    assert!(fixture.keeps(&second) && fixture.keeps(&third));
}

/// Every request for a source shares its one entry and its one load, which
/// decodes at the size the requests need.
#[test]
fn image_requests_share_one_entry_per_source() {
    crate::cases::run_cases(&[
        (
            "a request keeps the size it answers",
            a_request_keeps_the_size_it_answers,
        ),
        (
            "joined requests decode once at their largest",
            joined_requests_decode_once_at_their_largest,
        ),
        ("a covered request", a_covered_request_loads_nothing),
        (
            "an upgrade decodes from the kept bytes",
            an_upgrade_decodes_from_the_kept_bytes,
        ),
        (
            "an upgrade after pressure",
            an_upgrade_after_pressure_reads_again,
        ),
        (
            "one upgrade in flight",
            one_upgrade_in_flight_and_the_late_request_upgrades_after_it,
        ),
        (
            "an upgrade of another source size",
            an_upgrade_of_another_source_size_keeps_the_entry,
        ),
        (
            "the budget counts the kept bytes",
            the_budget_counts_the_kept_bytes,
        ),
        (
            "a get whose request panics",
            a_get_whose_request_panics_answers_none,
        ),
        ("a get miss", a_get_miss_keeps_the_eviction_order),
        (
            "pressure during an upgrade",
            pressure_during_an_upgrade_keeps_its_bytes_out,
        ),
        (
            "pressure drops every entry's bytes",
            pressure_drops_every_entrys_bytes_from_the_total,
        ),
        (
            "a request that left",
            a_request_that_left_does_not_size_the_decode,
        ),
        (
            "a panicking request",
            a_panicking_request_fails_only_its_own_load,
        ),
        (
            "every request panicking",
            every_request_panicking_fails_each_with_its_own,
        ),
        (
            "a late request after the panics",
            a_late_request_is_not_failed_by_the_panics_before_it,
        ),
        (
            "a source in memory",
            a_source_in_memory_is_charged_its_bytes_once,
        ),
        ("a failed upgrade", a_failed_upgrade_keeps_the_entry),
    ]);
}
