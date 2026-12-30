//! `ImageCache::load` with an `ImageRequest`: one entry per source, holding
//! the largest decode its requests needed and, while that decode is below the
//! source, the encoded bytes a larger request decodes again (ADR-0422 §4).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::task::Poll;

use flui_assets::{
    EncodedImage, ImageCache, ImageCacheConfig, ImageLoad, ImageLoadErrorKind, ImageSource,
};
use flui_foundation::memory::{MemoryPressureLevel, ReclaimMemory};
use flui_foundation::sync::CrossThreadMutex;
use flui_painting::paint::{DecodedImage, ImageRequest};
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
/// reports the source's size beside it; one answering a pixel, or none, keeps
/// one pixel.
///
/// Red-check: decode with `Image::decode` (the load keeps 400x300), or start
/// the decode's size above one pixel on an axis (the 1x1 request keeps 2).
/// ```diff
/// src/image_cache/loads.rs
/// -            .map_or((1, 1), |(_, decoded)| decoded);
/// +            .map_or((2, 2), |(_, decoded)| decoded);
/// ```
fn a_request_keeps_the_size_it_answers() {
    for (request, kept) in [
        (
            ImageRequest::new(|(width, height)| (width / 4, height / 4)),
            (100, 75),
        ),
        (sized(1, 1), (1, 1)),
        (sized(0, 0), (1, 1)),
    ] {
        let fixture = Fixture::new();
        let decoded = block_on(fixture.cache.load(
            &fixture.source,
            &request,
            &flui_assets::LoadServices::new(),
        ))
        .expect("the test image decodes");
        assert_eq!(pixels(&decoded), kept);
        assert_eq!(decoded.source_size, SOURCE);
        let entry = fixture
            .cache
            .get(&fixture.source, &request)
            .expect("the entry covers its own request");
        assert_eq!((pixels(&entry), entry.source_size), (kept, SOURCE));
    }
}

/// Two requests of different sizes joined to one load read the source once
/// and decode it once, at the per-axis largest of the two.
///
/// Red-check: decode at the lead's request alone (200x50, and the joined
/// request is answered short or decodes again).
/// ```diff
/// src/image_cache/loads.rs
/// -                size = (size.0.max(width), size.1.max(height));
/// +                size = if sized_by_one { size } else { (width, height) };
/// ```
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
/// ```diff
/// src/image_cache/loads.rs
/// -                        if entry.decoded.covers(size) {
/// +                        if false {
/// ```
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
/// ```diff
/// src/image_cache/loads.rs
/// -                            encoded: entry.encoded.clone(),
/// +                            encoded: None,
/// ```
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

/// An upgrade wider on one axis keeps the entry's size on the other: the
/// 200x50 entry asked for 100x150 grows to 200x150, and still covers 200x50.
///
/// Red-check: size the upgrade by its requests alone (it decodes 100x150,
/// which does not cover the entry, so the entry answers 200x50).
/// ```diff
/// src/image_cache/loads.rs
/// -                            floor: Some((source_size, pixel_size(&entry.decoded))),
/// +                            floor: None,
/// ```
fn an_upgrade_keeps_the_size_of_the_entry_on_the_other_axis() {
    let fixture = Fixture::new();
    fixture.settle(&sized(200, 50));
    let upgraded = fixture.settle(&sized(100, 150));
    assert_eq!(pixels(&upgraded), (200, 150));
    assert_eq!(
        fixture
            .cache
            .get(&fixture.source, &sized(200, 50))
            .map(|kept| pixels(&kept)),
        Some((200, 150)),
        "the entry covers both requests"
    );
    assert_eq!((fixture.reads(), fixture.lanes.computes()), (1, 2));
}

/// A decode of the whole source keeps no encoded bytes beside it: two of
/// them fit a budget of twice their pixels, where with their bytes the
/// second would evict the first.
///
/// Red-check: keep the bytes of a decode at the source's size (the first
/// entry is evicted).
/// ```diff
/// src/image_cache/loads.rs
/// -            encoded: (keeps_bytes && below_source && !in_memory).then_some(encoded),
/// +            encoded: (keeps_bytes && !in_memory).then_some(encoded),
/// ```
fn a_decode_of_the_whole_source_keeps_no_bytes() {
    let encoded = png(SOURCE.0, SOURCE.1).len();
    let pixel_bytes = usize::try_from(SOURCE.0 * SOURCE.1 * 4).expect("BUG: fits a usize");
    assert!(
        encoded < pixel_bytes,
        "the case needs bytes smaller than the pixels"
    );
    let fixture = Fixture::budgeted(ImageCacheConfig::default().budget(2 * pixel_bytes));
    let (first, second) = (fixture.source.clone(), fixture.other("second.png"));
    assert_eq!(
        pixels(&fixture.settle_of(&first, &ImageRequest::full())),
        SOURCE
    );
    fixture.settle_of(&second, &ImageRequest::full());
    assert!(
        fixture.keeps(&first),
        "the first entry fits beside the second"
    );
    assert!(fixture.keeps(&second));
}

/// A decode whose pixels alone pass the budget is answered and not kept, and
/// evicts nothing: the entry already kept stays.
///
/// Red-check: keep the decode whatever its pixels (it evicts the kept entry,
/// then itself).
/// ```diff
/// src/image_cache/loads.rs
/// -            if size > self.budget {
/// -                return image;
/// -            }
/// @@
/// -        state.trim_to(self.budget - size, retired);
/// +        state.trim_to(self.budget.saturating_sub(size), retired);
/// ```
fn a_decode_over_the_budget_evicts_nothing() {
    let encoded = png(SOURCE.0, SOURCE.1).len();
    let small = 100 * 75 * 4 + encoded;
    let fixture = Fixture::budgeted(ImageCacheConfig::default().budget(small));
    let (first, second) = (fixture.source.clone(), fixture.other("second.png"));
    fixture.settle_of(&first, &sized(100, 75));
    assert_eq!(
        pixels(&fixture.settle_of(&second, &ImageRequest::full())),
        SOURCE,
        "answered though not kept"
    );
    assert!(!fixture.keeps(&second), "its pixels pass the budget");
    assert!(fixture.keeps(&first), "the kept entry stays");
}

/// Moderate memory pressure drops the kept bytes and leaves the entry: an
/// upgrade after it reads the source again.
///
/// Red-check: leave the kept bytes under pressure (one read).
/// ```diff
/// src/image_cache/loads.rs
/// -            state.drop_encoded(&mut encoded);
/// +            if false {
/// +                state.drop_encoded(&mut encoded);
/// +            }
/// ```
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
/// ```diff
/// src/image_cache/loads.rs
/// -                (None, _) if readmit => Some(Delivery::Readmit),
/// ```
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

/// A request late for five upgrades in a row, each joined after its decode
/// chose a size, is admitted again after each and never handed over: it
/// outlasts the handovers a load closed under it may take, and gets its
/// image.
///
/// Red-check: close a late waiter instead of admitting it again (the fifth
/// close answers `Abandoned`).
/// ```diff
/// src/image_cache/loads.rs
/// -                (None, _) if readmit => Some(Delivery::Readmit),
/// +                (None, _) if readmit => None,
/// ```
fn a_request_late_for_every_upgrade_is_still_served() {
    let fixture = Arc::new(Fixture::new());
    fixture.settle(&sized(100, 75));
    let late: Arc<CrossThreadMutex<Option<ImageLoad>>> = Arc::default();
    for width in 101..106 {
        // Joins the upgrade, or is polled to join it again, from inside its
        // decode, after its size is chosen.
        let armed = Arc::new(AtomicBool::new(false));
        let request = {
            let (fixture, late, armed) =
                (Arc::clone(&fixture), Arc::clone(&late), Arc::clone(&armed));
            ImageRequest::new(move |_source| {
                if armed.swap(false, Ordering::SeqCst) {
                    let mut late = late.lock();
                    match late.as_mut() {
                        Some(load) => assert!(poll(load).is_pending(), "it joins late"),
                        None => *late = Some(fixture.load(&ImageRequest::full())),
                    }
                }
                (width, 75)
            })
        };
        let mut upgrade = fixture.load(&request);
        armed.store(true, Ordering::SeqCst);
        fixture.lanes.run_until_idle();
        assert_eq!(pixels(&answered(&mut upgrade)), (width, 75));
    }
    let mut late = late
        .lock()
        .take()
        .expect("the decodes asked their requests");
    assert!(poll(&mut late).is_pending(), "admitted again, it upgrades");
    fixture.lanes.run_until_idle();
    assert_eq!(pixels(&answered(&mut late)), SOURCE);
}

/// A request asked against an entry that is replaced, before its answer is
/// used, by a decode of another source size is asked again against the new
/// entry, which answers it at once.
///
/// Red-check: use the answer whatever source size it was asked for (the
/// request misses the new entry and loads again).
/// ```diff
/// src/image_cache/loads.rs
/// -                    Some((source_size, size)) if source_size == entry.decoded.source_size => {
/// +                    Some((source_size, size)) => {
/// ```
fn a_request_asked_against_a_replaced_entry_is_asked_again() {
    let fixture = Arc::new(Fixture::new());
    fixture.settle(&sized(100, 75));
    let replace = Arc::new(AtomicBool::new(true));
    let request = {
        let (fixture, replace) = (Arc::clone(&fixture), Arc::clone(&replace));
        ImageRequest::new(move |source| {
            if replace.swap(false, Ordering::SeqCst) {
                // Evicted, rewritten at 200x100 and loaded in full meanwhile.
                fixture.cache.reclaim(MemoryPressureLevel::Critical);
                *fixture.assets.bytes.lock() = png(200, 100);
                block_on(fixture.cache.load(
                    &fixture.source,
                    &ImageRequest::full(),
                    &flui_assets::LoadServices::new(),
                ))
                .expect("the rewritten source decodes");
            }
            source
        })
    };
    let mut load = fixture.load(&request);
    assert_eq!(fixture.lanes.pending_io(), 0, "nothing loads");
    let answer = answered(&mut load);
    assert_eq!(
        (pixels(&answer), answer.source_size),
        ((200, 100), (200, 100))
    );
    assert_eq!(fixture.reads(), 2);
}

/// Memory pressure during an upgrade from the kept bytes is not undone
/// when the upgrade settles: the upgraded entry keeps no bytes, and a still
/// larger request reads the source again.
///
/// Red-check: keep the upgrade's bytes whatever pressure came after its
/// admission (the full request decodes them, and the source is read once).
/// ```diff
/// src/image_cache/loads.rs
/// -            let keeps_bytes = pending.pressure_epoch == state.pressure_epoch;
/// +            let keeps_bytes = true;
/// ```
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
/// ```diff
/// src/image_cache/loads.rs
/// -                self.bytes = self.bytes.saturating_sub(encoded.as_bytes().len());
/// ```
fn pressure_drops_the_bytes_of_every_entry_from_the_total() {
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
/// ```diff
/// src/image_cache/loads.rs
/// -                    let left = pending.take_waiter(waiter);
/// +                    let left: Option<Waiter> = None;
/// ```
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
/// ```diff
/// src/image_cache/loads.rs
/// +        sized_by_one &= failed.is_empty();
///          if !failed.is_empty() {
/// ```
fn a_panicking_request_fails_only_its_own_load() {
    let fixture = Fixture::new();
    let mut sound = fixture.load(&sized(100, 75));
    let mut failing = fixture.load(&panicking("the request's size panics"));
    fixture.lanes.run_until_idle();
    assert_eq!(pixels(&answered(&mut sound)), (100, 75));
    assert_eq!(panic_message(&mut failing), "the request's size panics");
    assert!(fixture.keeps(&fixture.source), "the decode is kept");
}

/// A value whose drop panics, captured by a request.
struct PanicsOnDrop;

impl Drop for PanicsOnDrop {
    fn drop(&mut self) {
        panic!("the request's drop panics");
    }
}

/// A waker that drops the load it holds when woken.
struct DropsOnWake(CrossThreadMutex<Option<ImageLoad>>);

impl std::task::Wake for DropsOnWake {
    fn wake(self: Arc<Self>) {
        self.wake_by_ref();
    }

    fn wake_by_ref(self: &Arc<Self>) {
        let load = self.0.lock().take();
        drop(load);
    }
}

/// A request whose last clone, dropped as its settled load hands out its
/// answers, panics in its `Drop` costs the subscribers after it no outcome:
/// the panic is raised once every one is answered. The first subscriber's
/// waker drops the second's load, so the load's own clone of the request is
/// the last. Nothing is kept, so a subscriber left unanswered loads again.
///
/// Red-check: drop a waiter's request outside containment (the third
/// subscriber is closed by the unwind, and loads again).
/// ```diff
/// src/image_cache/loads.rs
/// -            first.contain(move || drop(request));
/// +            drop(request);
/// ```
fn a_request_whose_drop_panics_costs_the_rest_no_outcome() {
    let fixture = Fixture::budgeted(ImageCacheConfig::default().budget(0));
    let drops_on_wake = Arc::new(DropsOnWake(CrossThreadMutex::new(None)));
    let mut first = fixture.load(&sized(100, 75));
    let panics_on_drop = {
        let guard = PanicsOnDrop;
        ImageRequest::new(move |_source| {
            let _guard = &guard;
            (100, 75)
        })
    };
    *drops_on_wake.0.lock() = Some(fixture.load(&panics_on_drop));
    drop(panics_on_drop);
    let mut third = fixture.load(&sized(100, 75));
    let waker = std::task::Waker::from(Arc::clone(&drops_on_wake));
    assert!(
        std::pin::Pin::new(&mut first)
            .poll(&mut std::task::Context::from_waker(&waker))
            .is_pending()
    );
    let run = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        fixture.lanes.run_until_idle();
    }));
    let payload = run.expect_err("the drop's panic is raised after the answers");
    assert_eq!(
        payload.downcast_ref::<&str>().copied(),
        Some("the request's drop panics")
    );
    flui_foundation::panic::discard_payload(payload);
    assert_eq!(pixels(&answered(&mut third)), (100, 75));
    assert_eq!(pixels(&answered(&mut first)), (100, 75));
    assert_eq!(fixture.reads(), 1, "no subscriber loaded again");
}

/// A waker that panics each time it is woken.
struct PanicsOnWake;

impl std::task::Wake for PanicsOnWake {
    fn wake(self: Arc<Self>) {
        self.wake_by_ref();
    }

    fn wake_by_ref(self: &Arc<Self>) {
        panic!("the waker panics");
    }
}

/// A subscriber that leaves wakes its own task twice as its waiter's
/// channels drop. With a waker that panics, the first panic reaches the
/// caller that dropped the load, once, and the subscriber still waiting
/// gets its image. A leaving subscriber's `ImageLoad` keeps its own clone of
/// the request, so its waiter's clone is never the last one here.
///
/// Red-check: drop the departing waiter bare (the second wake panics while
/// the first unwinds, and the test binary aborts).
/// ```diff
/// src/image_cache/loads.rs
/// -            left.retire(&mut first);
/// +            drop(left);
/// ```
fn a_subscriber_whose_waker_panics_as_it_leaves_costs_the_rest_nothing() {
    let fixture = Fixture::new();
    let mut staying = fixture.load(&sized(100, 75));
    let mut leaving = fixture.load(&sized(100, 75));
    let waker = std::task::Waker::from(Arc::new(PanicsOnWake));
    assert!(
        std::pin::Pin::new(&mut leaving)
            .poll(&mut std::task::Context::from_waker(&waker))
            .is_pending(),
        "the waker waits on the settle and claim channels"
    );
    let left = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || drop(leaving)));
    let payload = left.expect_err("the waker's panic reaches the caller");
    assert_eq!(
        payload.downcast_ref::<&str>().copied(),
        Some("the waker panics")
    );
    flui_foundation::panic::discard_payload(payload);
    fixture.lanes.run_until_idle();
    assert_eq!(pixels(&answered(&mut staying)), (100, 75));
    assert_eq!(
        fixture.reads(),
        1,
        "the load ran on for the one that stayed"
    );
}

/// A leaving subscriber whose waker panics and whose request is the last
/// clone of a value whose `Drop` panics: both drops run, the waker's panic
/// reaches the caller once, and the subscriber still waiting gets its image.
///
/// Red-check: drop `ImageLoad`'s fields bare (the request's drop panics while
/// the waker's panic unwinds, and the test binary aborts).
/// ```diff
/// src/image_cache/loads.rs
/// -        first.retire(std::mem::replace(&mut self.state, LoadState::Unadmitted));
/// +        drop(std::mem::replace(&mut self.state, LoadState::Unadmitted));
/// ```
fn a_leaving_subscriber_drops_its_request_after_its_wakers_panic() {
    let fixture = Fixture::new();
    let mut staying = fixture.load(&sized(100, 75));
    let panics_on_drop = {
        let guard = PanicsOnDrop;
        ImageRequest::new(move |_source| {
            let _guard = &guard;
            (100, 75)
        })
    };
    let mut leaving = fixture.load(&panics_on_drop);
    drop(panics_on_drop);
    let waker = std::task::Waker::from(Arc::new(PanicsOnWake));
    assert!(
        std::pin::Pin::new(&mut leaving)
            .poll(&mut std::task::Context::from_waker(&waker))
            .is_pending(),
        "the waker waits on the settle and claim channels"
    );
    let left = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || drop(leaving)));
    let payload = left.expect_err("the waker's panic reaches the caller");
    assert_eq!(
        payload.downcast_ref::<&str>().copied(),
        Some("the waker panics")
    );
    flui_foundation::panic::discard_payload(payload);
    fixture.lanes.run_until_idle();
    assert_eq!(pixels(&answered(&mut staying)), (100, 75));
}

/// A departed subscriber's request whose last clone is the one the decode
/// took to ask it: its `Drop` panics as the decode lets it go, which fails
/// no waiter, and the decode is kept. The request still waiting drops the
/// other load from inside its size function, after the decode cloned both.
///
/// Red-check: drop the decode's clones bare (the panic fails the decode, and
/// the waiter still waiting answers `Panicked`).
/// ```diff
/// src/image_cache/loads.rs
/// -            drop_contained(request);
/// +            drop(request);
/// ```
fn a_departed_requests_drop_in_the_decode_fails_no_waiter() {
    let fixture = Fixture::new();
    let departing: Arc<CrossThreadMutex<Option<ImageLoad>>> = Arc::default();
    let staying_request = {
        let departing = Arc::clone(&departing);
        ImageRequest::new(move |_source| {
            let load = departing.lock().take();
            drop(load);
            (100, 75)
        })
    };
    let mut staying = fixture.load(&staying_request);
    let panics_on_drop = {
        let guard = PanicsOnDrop;
        ImageRequest::new(move |_source| {
            let _guard = &guard;
            (100, 75)
        })
    };
    *departing.lock() = Some(fixture.load(&panics_on_drop));
    drop(panics_on_drop);
    fixture.lanes.run_until_idle();
    assert!(
        departing.lock().is_none(),
        "the subscriber left in the decode"
    );
    assert_eq!(pixels(&answered(&mut staying)), (100, 75));
    assert!(fixture.keeps(&fixture.source), "the decode is kept");
}

/// When every joined request panics each load answers its own panic, and
/// the next load of the source decodes at its own size.
///
/// Red-check: fail the load with the first request's panic (the second
/// load answers the first one's message).
/// ```diff
/// src/image_cache/loads.rs
/// -                (Some(kind), _) => Some(Delivery::Settled(Err(kind))),
/// +                (Some(_), answer) => answer.clone().map(Delivery::Settled),
/// ```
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
/// ```diff
/// src/image_cache/loads.rs
/// -                    Some(Err(_)) => sizing == Sizing::EveryRequestPanicked,
/// +                    Some(Err(_)) => false,
/// ```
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

/// Bytes that do not decode fail before the decode asks any request for
/// its size, so no request joined to the load is late for it: each one
/// answers the decode error, from one read. The rule for a late request after
/// a failure, which only a failure past the size reaches, is pinned by
/// `a_late_waiter_answers_the_sources_failure_and_not_the_requests_panics`
/// beside `complete`.
///
/// Red-check: ask the requests before the bytes decode (a size function
/// runs).
/// ```diff
/// src/image_cache/loads.rs
/// +            let _ = images.decode_size(&key, &ticket, (1, 1), floor);
///              let decoded = caught.contain(|| {
/// ```
fn a_decode_error_reaches_every_joined_request_from_one_read() {
    let fixture = Fixture::new();
    *fixture.assets.bytes.lock() = b"not an image".to_vec();
    let asked = Arc::new(AtomicUsize::new(0));
    let counting = {
        let asked = Arc::clone(&asked);
        ImageRequest::new(move |_source| {
            asked.fetch_add(1, Ordering::SeqCst);
            (100, 75)
        })
    };
    let mut first = fixture.load(&counting);
    let mut joined = fixture.load(&counting);
    fixture.lanes.run_until_idle();
    for load in [&mut first, &mut joined] {
        let Poll::Ready(Err(error)) = poll(load) else {
            panic!("the load has not failed");
        };
        assert!(
            matches!(error.kind(), ImageLoadErrorKind::Decode(_)),
            "{error}"
        );
    }
    assert_eq!(asked.load(Ordering::SeqCst), 0, "no request was asked");
    assert_eq!(fixture.reads(), 1);
}

/// A source in memory keeps no encoded bytes beside its entry: its key
/// holds them already, and they are charged once, as the key's, through an
/// upgrade that replaces the entry and an eviction that drops it. The budget
/// is exact, so a byte charged twice, or left charged after the eviction,
/// evicts an entry the case expects kept.
///
/// Red-check: keep the bytes of a source in memory in its entry (the asset
/// evicts it), or leave a replaced or evicted entry's key bytes charged.
/// ```diff
/// src/image_cache/loads.rs
/// -            encoded: (keeps_bytes && below_source && !in_memory).then_some(encoded),
/// +            encoded: (keeps_bytes && below_source).then_some(encoded),
/// ```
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
/// ```diff
/// src/image_cache/loads.rs
/// +            if matches!(outcome, Some(Err(_))) {
/// +                state.entries.pop(&source.key);
/// +            }
///              let keeps_bytes = pending.pressure_epoch == state.pressure_epoch;
/// ```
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
/// ```diff
/// src/image_cache/loads.rs
/// -        if let Some(entry) = state.entries.get(key)
/// +        if let Some(entry) = state.entries.get(key).filter(|_| false)
/// ```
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
/// ```diff
/// src/image_cache/loads.rs
/// -        .saturating_add(kept)
/// ```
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

/// An entry's kept bytes go before another entry's pixels: with a budget one
/// byte short of a full decode beside a reduced one and its bytes, the
/// reduced one is kept without its bytes and the full one stays.
///
/// Red-check: keep the new entry's bytes whenever they fit the budget alone
/// (the full decode is evicted to make room for them).
/// ```diff
/// src/image_cache/loads.rs
/// -            .is_none_or(|total| total > self.budget)
/// +            .is_none_or(|_| size > self.budget)
/// ```
fn kept_bytes_never_evict_another_entry() {
    let encoded = png(SOURCE.0, SOURCE.1).len();
    let (full, reduced) = (400 * 300 * 4, 100 * 75 * 4);
    let fixture =
        Fixture::budgeted(ImageCacheConfig::default().budget(full + reduced + encoded - 1));
    let (whole, small) = (fixture.source.clone(), fixture.other("small.png"));
    fixture.settle_of(&whole, &ImageRequest::full());
    fixture.settle_of(&small, &sized(100, 75));
    assert!(fixture.keeps(&whole), "the full decode stays");
    assert!(fixture.keeps(&small), "the reduced decode is kept");
    assert_eq!(fixture.reads(), 2);
    fixture.settle_of(&small, &sized(200, 150));
    assert_eq!(fixture.reads(), 3, "the reduced entry kept no bytes");
}

/// `get` and `load` ask the request for its size against the entry
/// contained: one that panics makes `get` answer `None` without unwinding
/// into the caller and `load` answer the panic without loading, and the
/// entry stays.
///
/// Red-check: ask the request bare in `get` (the case unwinds), or leave the
/// load with no answer once its request panicked (its poll panics).
/// ```diff
/// src/image_cache/loads.rs
/// -        let size = FirstPanic::new().contain(|| request.decode_size(kept.source_size))?;
/// +        let size = request.decode_size(kept.source_size);
/// ```
fn a_request_panicking_against_the_entry_is_contained() {
    let fixture = Fixture::new();
    fixture.settle(&sized(100, 75));
    let panicking = panicking("the request's size panics");
    assert!(fixture.cache.get(&fixture.source, &panicking).is_none());
    let mut load = fixture.load(&panicking);
    assert_eq!(fixture.lanes.pending_io(), 0, "nothing loads");
    assert_eq!(panic_message(&mut load), "the request's size panics");
    assert!(fixture.keeps(&fixture.source), "the entry stays");
}

/// A `get` or a `load` the entry covers makes it the most recently used, and
/// one it does not cover leaves its place in the eviction order: the entry
/// probed and missed is still the first evicted, the one probed and served
/// is not. The `load` it misses starts an upgrade, dropped before it runs.
///
/// Red-check: make the entry most recently used before checking that it
/// covers the request, in `get` or in `load` (the other entry is evicted
/// instead), or leave a covered entry's place (it is evicted).
/// ```diff
/// src/image_cache/loads.rs
/// -                            state.entries.promote(&source.key);
///                              return Admission::Cached(kept);
/// ```
fn a_hit_moves_only_the_entry_it_serves() {
    let encoded = png(SOURCE.0, SOURCE.1).len();
    let entry_bytes = 100 * 75 * 4 + encoded;
    // The probe, whether it loads or gets, and whether the probed entry
    // outlasts the other.
    for (probe, loads, covered) in [
        (sized(200, 150), false, false),
        (sized(100, 75), false, true),
        (sized(200, 150), true, false),
        (sized(100, 75), true, true),
    ] {
        let fixture = Fixture::budgeted(ImageCacheConfig::default().budget(2 * entry_bytes));
        let (first, second, third) = (
            fixture.source.clone(),
            fixture.other("second.png"),
            fixture.other("third.png"),
        );
        let case = format!("a probe covered: {covered}, by a load: {loads}");
        fixture.settle_of(&first, &sized(100, 75));
        fixture.settle_of(&second, &sized(100, 75));
        let served = if loads {
            let mut load = fixture.load_of(&first, &probe);
            let served = poll(&mut load).is_ready();
            // A miss started an upgrade: dropped, it is cancelled unrun.
            drop(load);
            served
        } else {
            fixture.cache.get(&first, &probe).is_some()
        };
        assert_eq!(served, covered, "{case}");
        fixture.settle_of(&third, &sized(100, 75));
        // The entry not evicted is probed last: a probe it covers moves it.
        assert_eq!(fixture.keeps(&second), !covered, "{case}");
        assert_eq!(fixture.keeps(&first), covered, "{case}");
        assert!(fixture.keeps(&third), "{case}");
    }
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
            "kept bytes and another entry",
            kept_bytes_never_evict_another_entry,
        ),
        (
            "a request panicking against the entry",
            a_request_panicking_against_the_entry_is_contained,
        ),
        (
            "a hit and the eviction order",
            a_hit_moves_only_the_entry_it_serves,
        ),
        (
            "pressure during an upgrade",
            pressure_during_an_upgrade_keeps_its_bytes_out,
        ),
        (
            "pressure drops every entry's bytes",
            pressure_drops_the_bytes_of_every_entry_from_the_total,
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
            "a decode error and the requests joined to it",
            a_decode_error_reaches_every_joined_request_from_one_read,
        ),
        (
            "a source in memory",
            a_source_in_memory_is_charged_its_bytes_once,
        ),
        ("a failed upgrade", a_failed_upgrade_keeps_the_entry),
        (
            "an upgrade on one axis",
            an_upgrade_keeps_the_size_of_the_entry_on_the_other_axis,
        ),
        (
            "a decode of the whole source",
            a_decode_of_the_whole_source_keeps_no_bytes,
        ),
        (
            "a decode over the budget",
            a_decode_over_the_budget_evicts_nothing,
        ),
        (
            "a request late for every upgrade",
            a_request_late_for_every_upgrade_is_still_served,
        ),
        (
            "a request asked against a replaced entry",
            a_request_asked_against_a_replaced_entry_is_asked_again,
        ),
        (
            "a request whose drop panics",
            a_request_whose_drop_panics_costs_the_rest_no_outcome,
        ),
        (
            "a subscriber whose waker panics as it leaves",
            a_subscriber_whose_waker_panics_as_it_leaves_costs_the_rest_nothing,
        ),
        (
            "a leaving subscriber's request after its waker",
            a_leaving_subscriber_drops_its_request_after_its_wakers_panic,
        ),
        (
            "a departed request dropped in the decode",
            a_departed_requests_drop_in_the_decode_fails_no_waiter,
        ),
    ]);
}
