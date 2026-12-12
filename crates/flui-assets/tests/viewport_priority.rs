//! Loads wait for their slots by level, then by admission (ADR-0431): a load
//! some subscriber asks for as `LoadPriority::Visible` is served before every
//! `LoadPriority::Prefetch` load, and a `SharedPriority` set while its loads
//! wait moves them.

use std::future::Future;
use std::num::NonZeroUsize;
use std::sync::Arc;
use std::task::{Context, Poll};

use flui_assets::{
    EncodedImage, ImageCache, ImageCacheConfig, ImageLoad, ImageSource, LoadPriority,
    SharedPriority,
};
use flui_foundation::sync::CrossThreadMutex;
use flui_foundation::testing::CountingWaker;
use flui_painting::paint::ImageRequest;

use crate::lanes::QueuedLanes;

/// Rows in the list.
const ROWS: usize = 10_000;
/// Rows the viewport shows at once, and how far one frame of the fling moves.
const VIEWPORT: usize = 10;
/// Rows laid out past each edge of the viewport and prefetched.
const CACHE_EXTENT: usize = 10;
/// Load slots of a cache with one decode thread (`LOADS_PER_DECODE_THREAD`).
const LOAD_SLOTS: usize = 4;

/// A one-pixel PNG whose colour spells `row`, so no two rows share an entry.
fn png(row: usize) -> EncodedImage {
    let [low, high, ..] = row.to_le_bytes();
    let image = image::RgbaImage::from_pixel(1, 1, image::Rgba([low, high, 7, 255]));
    let mut bytes = Vec::new();
    image
        .write_to(
            &mut std::io::Cursor::new(&mut bytes),
            image::ImageFormat::Png,
        )
        .expect("the test image encodes");
    EncodedImage::new(bytes)
}

/// A waker that logs `row` into `log` at its first wake: a load wakes its
/// subscriber on each of its channels.
fn logging_waker(row: usize, log: &Arc<CrossThreadMutex<Vec<usize>>>) -> std::task::Waker {
    let log = Arc::clone(log);
    CountingWaker::calling(move || {
        let mut log = log.lock();
        if !log.contains(&row) {
            log.push(row);
        }
    })
    .shared()
    .waker()
}

/// One row laid out: its image's priority and its load.
struct Row {
    priority: SharedPriority,
    load: ImageLoad,
}

/// The level a row at `row` waits at while the viewport starts at `top`.
fn level(row: usize, top: usize) -> LoadPriority {
    if (top..top + VIEWPORT).contains(&row) {
        LoadPriority::Visible
    } else {
        LoadPriority::Prefetch
    }
}

/// A fling over every row, a viewport a frame, faster than one decode: each
/// row is laid out ahead as prefetch, shown, demoted behind, and dropped
/// once past the cache extent, which cancels its load. The IO lane runs
/// between frames and the compute lane not at all, so loads hold their slots
/// and queue for the decoder. When the fling stops, the rows shown decode
/// before every row that waited for a load slot.
#[test]
fn visible_rows_decode_first_after_a_fling_over_ten_thousand_rows() {
    let sources: Vec<ImageSource> = (0..ROWS).map(|row| ImageSource::memory(png(row))).collect();
    let cache = ImageCache::new(ImageCacheConfig::default().decode_threads(NonZeroUsize::MIN));
    let lanes = QueuedLanes::new();
    let mut laid_out: Vec<Option<Row>> = (0..ROWS).map(|_| None).collect();

    let last_top = ROWS - CACHE_EXTENT - VIEWPORT;
    for top in (0..=last_top).step_by(VIEWPORT) {
        let band = top.saturating_sub(CACHE_EXTENT)..(top + VIEWPORT + CACHE_EXTENT).min(ROWS);
        for (row, slot) in laid_out.iter_mut().enumerate() {
            match (band.contains(&row), slot.as_ref()) {
                (true, Some(laid)) => laid.priority.set(level(row, top)),
                (true, None) => {
                    let priority = SharedPriority::new(level(row, top));
                    let load = cache.load(
                        &sources[row],
                        &ImageRequest::full(),
                        &lanes.services().priority(priority.clone()),
                    );
                    *slot = Some(Row { priority, load });
                }
                (false, Some(_)) => *slot = None,
                (false, None) => {}
            }
        }
        lanes.run_io_until_idle();
    }

    // Each live row logs its settle as its load first wakes it; one decode
    // thread settles one load at a time.
    let settled = Arc::new(CrossThreadMutex::new(Vec::new()));
    for (row, laid) in laid_out.iter_mut().enumerate() {
        let Some(laid) = laid else { continue };
        let waker = logging_waker(row, &settled);
        let poll = std::pin::Pin::new(&mut laid.load).poll(&mut Context::from_waker(&waker));
        assert!(
            poll.is_pending(),
            "row {row} decoded while the decoder was held"
        );
    }
    lanes.run_until_idle();

    // The load slots the rows dropped behind freed at the last frame went to
    // the rows shown then; the rows demoted behind wait at the prefetch level
    // beside the rows ahead, in admission order.
    let shown = last_top..last_top + VIEWPORT;
    let behind = last_top - CACHE_EXTENT..last_top;
    let ahead = shown.end..ROWS;
    let expected: Vec<usize> = shown.chain(behind).chain(ahead).collect();
    assert_eq!(
        *settled.lock(),
        expected,
        "the shown rows decode first, then the prefetched ones by admission"
    );
    for (row, laid) in laid_out.iter_mut().enumerate() {
        let Some(laid) = laid else { continue };
        let waker = CountingWaker::new().shared().waker();
        let poll = std::pin::Pin::new(&mut laid.load).poll(&mut Context::from_waker(&waker));
        assert!(
            matches!(poll, Poll::Ready(Ok(_))),
            "row {row} decodes once the decoder runs"
        );
    }
}

/// One caller's demotion leaves a load another caller still shows at the
/// visible level, and a promotion moves a load that already waits.
#[test]
fn a_load_waits_at_the_highest_level_its_subscribers_ask_for() {
    let cache = ImageCache::new(ImageCacheConfig::default().decode_threads(NonZeroUsize::MIN));
    let lanes = QueuedLanes::new();
    let request = ImageRequest::full();
    let load = |row: usize, priority: &SharedPriority| {
        cache.load(
            &ImageSource::memory(png(row)),
            &request,
            &lanes.services().priority(priority.clone()),
        )
    };
    // Four loads take the four load slots and the decoder; the rest queue.
    let holders: Vec<ImageLoad> = (0..LOAD_SLOTS)
        .map(|row| load(row, &SharedPriority::new(LoadPriority::Visible)))
        .collect();
    let early = SharedPriority::new(LoadPriority::Prefetch);
    let early_load = load(100, &early);
    let shared_by_two = SharedPriority::new(LoadPriority::Visible);
    let demoting = SharedPriority::new(LoadPriority::Visible);
    let shared_load = load(101, &shared_by_two);
    let shared_again = load(101, &demoting);
    let promoted = SharedPriority::new(LoadPriority::Prefetch);
    let promoted_load = load(102, &promoted);
    let late = load(103, &SharedPriority::new(LoadPriority::Visible));

    demoting.set(LoadPriority::Prefetch);
    promoted.set(LoadPriority::Visible);

    let settled = Arc::new(CrossThreadMutex::new(Vec::new()));
    let mut waiting = vec![
        (100, early_load),
        (101, shared_load),
        (1101, shared_again),
        (102, promoted_load),
        (103, late),
    ];
    waiting.extend((0..LOAD_SLOTS).zip(holders));
    for (row, load) in &mut waiting {
        let row = *row;
        let waker = logging_waker(row, &settled);
        let poll = std::pin::Pin::new(load).poll(&mut Context::from_waker(&waker));
        assert!(poll.is_pending(), "row {row} waits for the lanes");
    }
    lanes.run_until_idle();

    let order = settled.lock().clone();
    let after_holders: Vec<usize> = order.iter().copied().filter(|row| *row >= 100).collect();
    assert_eq!(
        after_holders,
        [101, 1101, 102, 103, 100],
        "visible loads by admission, a demotion another subscriber outvotes, a promotion, then the prefetch load"
    );
}
