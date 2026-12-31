//! Where and when image decodes run, observed through real decoder hooks. A
//! target of its own because image hook registrations are global and cannot
//! be removed.
//!
//! Each test registers a format whose files are an eight-byte signature
//! followed by the committed PNG fixture, so its hook sees exactly its own
//! decodes. Where the order of steps matters the lanes run nothing until the test
//! says so, and a decode queued on them holds its slot; network images are
//! scripted, never fetched.

#[allow(
    dead_code,
    reason = "shared with the main test binary, which uses all of it"
)]
mod lanes;

use std::ffi::OsString;
use std::future::Future as _;
use std::io::{Seek, SeekFrom};
use std::num::NonZeroUsize;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::task::{Context, Poll, Waker};
use std::time::Duration;

use flui_assets::{EncodedImage, ImageCache, ImageCacheConfig, ImageLoad, ImageSource};
use flui_foundation::sync::CrossThreadMutex;
use flui_painting::paint::ImageRequest;
use flui_platform::assets::{AssetBundle, AssetKey, DirectoryAssets};
use flui_platform::testing::{ScriptedHttp, ScriptedResponse};
use lanes::{QueuedLanes, ThreadLanes, block_on};

const PNG: &[u8] = include_bytes!("fixtures/tiny.png");

/// Registers `signature` as an image format whose decode first calls `before`.
fn register_signed_png(
    signature: &'static [u8; 8],
    extension: &str,
    before: impl Fn() -> std::io::Result<()> + Send + Sync + 'static,
) {
    let extension = OsString::from(extension);
    assert!(image::hooks::register_decoding_hook(
        extension.clone(),
        Box::new(move |mut reader| {
            before().map_err(image::ImageError::IoError)?;
            reader.seek(SeekFrom::Start(signature.len() as u64))?;
            image::codecs::png::PngDecoder::new(reader)
                .map(|decoder| Box::new(decoder) as Box<dyn image::ImageDecoder + '_>)
        }),
    ));
    image::hooks::register_format_detection_hook(extension, signature, None);
}

/// Files of the signed format in a directory removed on drop, served by one
/// bundle so that every source of one file shares its identity.
struct SignedFiles {
    directory: PathBuf,
    bundle: AssetBundle,
}

impl SignedFiles {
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
        let bundle = AssetBundle::new(Arc::new(DirectoryAssets::new(&directory)));
        Self { directory, bundle }
    }

    /// Writes the signed file `name` and returns its source.
    fn write(&self, signature: &[u8; 8], name: &str) -> ImageSource {
        let path = self.directory.join(name);
        let mut bytes = signature.to_vec();
        bytes.extend_from_slice(PNG);
        std::fs::write(&path, bytes).expect("signed fixture is written");
        ImageSource::asset(
            AssetKey::try_new(name).expect("the test's asset key is valid"),
            &self.bundle,
        )
    }
}

impl Drop for SignedFiles {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.directory);
    }
}

/// A decode that waits for a task on the IO lane's only worker completes:
/// the decode runs on the compute lane, so the IO lane is free to run that
/// task. Decoding on the IO lane would wait for itself.
#[test]
fn decodes_leave_the_io_lane_free() {
    const SIGNATURE: &[u8; 8] = b"FLUIWRK1";
    let lanes = ThreadLanes::new();
    let worker = lanes.io_handle();
    register_signed_png(SIGNATURE, "flui-worker-probe", move || {
        let (tx, rx) = std::sync::mpsc::channel();
        worker.spawn(async move {
            let _ = tx.send(());
        });
        rx.recv_timeout(Duration::from_secs(3))
            .map_err(|_| std::io::Error::other("the IO lane's worker is blocked"))
    });
    let files = SignedFiles::new("worker-probe");
    let source = files.write(SIGNATURE, "probe.img");
    let registry = ImageCache::default();

    let image = block_on(registry.load(&source, &ImageRequest::full(), &lanes.services()))
        .expect("the decode reaches a free IO worker");
    assert_eq!((image.pixels.width(), image.pixels.height()), (4, 2));
}

/// The answer of `load`, which has settled.
fn answered(mut load: ImageLoad) {
    let mut ctx = Context::from_waker(Waker::noop());
    let Poll::Ready(image) = Pin::new(&mut load).poll(&mut ctx) else {
        panic!("the lanes are idle and the load has no answer");
    };
    let image = image.expect("the image decodes");
    assert_eq!((image.pixels.width(), image.pixels.height()), (4, 2));
}

/// With the only decode slot taken, loads abandoned while they wait never
/// decode, and a live load queued after them is the next to decode.
///
/// Red-check: a load nobody waits for any more is kept.
/// ```diff
/// src/image_cache/loads.rs
/// -                    if pending.subscribers == 0 {
/// +                    if pending.subscribers == usize::MAX {
/// ```
#[test]
fn abandoned_loads_never_decode_and_do_not_delay_a_live_one() {
    const SIGNATURE: &[u8; 8] = b"FLUIGAT1";
    let decodes = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&decodes);
    register_signed_png(SIGNATURE, "flui-counted", move || {
        counted.fetch_add(1, Ordering::SeqCst);
        Ok(())
    });
    let files = SignedFiles::new("counted");
    let lanes = QueuedLanes::new();
    let registry = ImageCache::new(ImageCacheConfig::default().decode_threads(NonZeroUsize::MIN));

    let blocker = registry.load(
        &files.write(SIGNATURE, "blocker.img"),
        &ImageRequest::full(),
        &lanes.services(),
    );
    lanes.run_io_until_idle();
    assert_eq!(lanes.computes(), 1, "the blocker's decode has the slot");
    let stale: Vec<_> = (0..5)
        .map(|index| {
            registry.load(
                &files.write(SIGNATURE, &format!("stale-{index}.img")),
                &ImageRequest::full(),
                &lanes.services(),
            )
        })
        .collect();
    // The stale loads the load slots let in are read, and wait for the decode slot.
    lanes.run_io_until_idle();
    drop(stale);
    let live_source = files.write(SIGNATURE, "live.img");
    let live = registry.load(&live_source, &ImageRequest::full(), &lanes.services());
    lanes.run_io_until_idle();
    assert_eq!(lanes.computes(), 1, "no decode starts beside the blocker's");

    lanes.run_until_idle();
    answered(blocker);
    answered(live);
    assert_eq!(
        decodes.load(Ordering::SeqCst),
        2,
        "only the blocker and the live load decode; the abandoned ones never do"
    );
    assert!(
        registry.get(&live_source, &ImageRequest::full()).is_some(),
        "the live image is kept"
    );
}

/// With one decode thread a registry lets four loads past admission: while a
/// decode holds its load slot, only three more requests go out, and the next
/// one starts once that decode returns.
///
/// Red-check: one load more is let past admission.
/// ```diff
/// src/image_cache/loads.rs
/// -pub(crate) const LOADS_PER_DECODE_THREAD: usize = 4;
/// +pub(crate) const LOADS_PER_DECODE_THREAD: usize = 5;
/// ```
#[test]
fn loads_past_admission_are_bounded_by_count() {
    let http = ScriptedHttp::new();
    let urls: Vec<String> = (0..5)
        .map(|index| format!("https://example.test/{index}.img"))
        .collect();
    for url in &urls {
        http.hold(url.clone());
    }
    let requests = || http.requests().len();
    let lanes = QueuedLanes::new();
    let registry = ImageCache::new(ImageCacheConfig::default().decode_threads(NonZeroUsize::MIN));

    let blocker = registry.load(
        &ImageSource::memory(EncodedImage::new(PNG.to_vec())),
        &ImageRequest::full(),
        &lanes.services(),
    );
    lanes.run_io_until_idle();
    assert_eq!(lanes.computes(), 1, "the blocker's decode is held");
    let held: Vec<_> = urls
        .iter()
        .map(|url| {
            registry.load(
                &ImageSource::network(url.as_str(), &http.handle()),
                &ImageRequest::full(),
                &lanes.services(),
            )
        })
        .collect();
    lanes.run_io_until_idle();
    assert_eq!(
        requests(),
        3,
        "the blocker and three requests hold the four load slots"
    );

    lanes.run_until_idle();
    answered(blocker);
    assert_eq!(requests(), 4, "one freed slot, one request");
    drop(held);
}

/// With one decode thread, a decode slot goes to the earliest-admitted load
/// whose bytes are ready. With the decoder free, a file load decodes while a
/// network load admitted before it still waits for its response: the decoder
/// does not idle behind a slow fetch. With both waiting behind a running
/// decode, the earlier-admitted network load goes first, although the file's
/// bytes were ready before the response arrived.
///
/// Red-check: the load admitted last decodes first.
/// ```diff
/// src/image_cache/loads.rs
/// -        let slot = self.decodes.acquire(ticket.order, &ticket.rank).await?;
/// +        let slot = self.decodes.acquire(u64::MAX - ticket.order, &ticket.rank).await?;
/// ```
#[test]
fn decode_slots_go_to_the_earliest_admitted_ready_load() {
    const NETWORK: &[u8; 8] = b"FLUIORDN";
    const FILE: &[u8; 8] = b"FLUIORDF";
    let order = Arc::new(CrossThreadMutex::new(Vec::new()));
    for (signature, extension, name) in [
        (NETWORK, "flui-order-network", "network"),
        (FILE, "flui-order-file", "file"),
    ] {
        let order = Arc::clone(&order);
        register_signed_png(signature, extension, move || {
            order.lock().push(name);
            Ok(())
        });
    }
    let files = SignedFiles::new("order");
    let lanes = QueuedLanes::new();
    let registry = ImageCache::new(ImageCacheConfig::default().decode_threads(NonZeroUsize::MIN));
    let http = ScriptedHttp::new();
    let mut response = NETWORK.to_vec();
    response.extend_from_slice(PNG);
    let fetch = |url: &str| {
        http.hold(url);
        http.respond(url, ScriptedResponse::ok(response.clone()));
        let load = registry.load(
            &ImageSource::network(url, &http.handle()),
            &ImageRequest::full(),
            &lanes.services(),
        );
        lanes.run_io_until_idle();
        assert_eq!(http.requests_to(url), 1, "the request for {url} is out");
        load
    };

    // A ready load does not wait for an earlier one still fetching.
    let slow = "https://example.test/slow.img";
    let fetching = fetch(slow);
    let ready = registry.load(
        &files.write(FILE, "ready.img"),
        &ImageRequest::full(),
        &lanes.services(),
    );
    lanes.run_until_idle();
    answered(ready);
    assert_eq!(
        *order.lock(),
        ["file"],
        "the ready file decodes while the earlier network load still fetches"
    );
    http.release(slow);
    lanes.run_until_idle();
    answered(fetching);
    order.lock().clear();

    // With both ready and waiting, the earlier admission wins.
    let decoded = lanes.computes();
    let blocker = registry.load(
        &ImageSource::memory(EncodedImage::new(PNG.to_vec())),
        &ImageRequest::full(),
        &lanes.services(),
    );
    lanes.run_io_until_idle();
    let held = "https://example.test/held.img";
    let network = fetch(held);
    let file = registry.load(
        &files.write(FILE, "file.img"),
        &ImageRequest::full(),
        &lanes.services(),
    );
    // The file is read and waits for the slot before the response is even sent; then the network
    // load's bytes arrive and it waits too.
    lanes.run_io_until_idle();
    http.release(held);
    lanes.run_io_until_idle();
    assert_eq!(lanes.computes(), decoded + 1, "both wait for the blocker");
    lanes.run_until_idle();

    for load in [blocker, network, file] {
        answered(load);
    }
    assert_eq!(
        *order.lock(),
        ["network", "file"],
        "the freed slot goes to the waiting load admitted first"
    );
}
