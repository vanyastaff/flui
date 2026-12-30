//! `Image::memory` and `Image::file` decode off the owner thread, once per
//! key, through the UI runtime's image cache on its background lanes; a
//! custom provider's `DecodeJob` runs on those lanes, and on the owner thread
//! only for a host without them.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use crate::common::{LaidOut, lay_out, loose, size};
use flui_painting::paint::{DecodedImage, Image as PixelImage};
use flui_widgets::{
    DecodeJob, FileImage, Image, ImageCacheKey, ImageProvider, ImageProviderError, MemoryImage,
};

/// A 5×3 PNG.
const FIVE_BY_THREE: &[u8] = include_bytes!("fixtures/tiny.png");
/// A 4×2 PNG.
const FOUR_BY_TWO: &[u8] = include_bytes!("fixtures/tiny_4x2.png");

/// Pumps until the background work is done and its answer rebuilt the
/// widget, within a bound.
fn settle(laid: &mut LaidOut) {
    for _ in 0..8 {
        laid.tick();
        if laid.pending_background() == 0 {
            laid.tick();
            return;
        }
    }
    panic!("background work did not settle");
}

/// The bytes decode on a background lane, not inside the build that mounts
/// the widget; a rebuild with equal bytes in a new buffer decodes nothing
/// again and keeps the frame.
///
/// Red-check: give `MemoryImage` no cache key, so that `build` decodes it (the frame shows at mount
/// and no work is queued).
/// ```diff
/// src/image/local_image.rs
/// -        Some(ImageCacheKey::memory(self.image.clone()))
/// +        None
/// ```
fn memory_image_decodes_in_the_background_once_per_bytes() {
    let mut laid = lay_out(Image::memory(FIVE_BY_THREE), loose(100.0));
    assert!(
        !laid.image_has_image(laid.current_root()),
        "the mounting build shows the placeholder"
    );
    assert_eq!(laid.pending_background(), 1, "the decode is queued");
    settle(&mut laid);
    assert_eq!(laid.size(laid.current_root()), size(5.0, 3.0));

    laid.pump_widget(Image::memory(FIVE_BY_THREE.to_vec()));
    assert_eq!(laid.pending_background(), 0, "equal bytes are the same key");
    assert!(laid.image_has_image(laid.current_root()));
    assert_eq!(laid.size(laid.current_root()), size(5.0, 3.0));
}

/// A file is read and decoded in the background and shows once both answer.
fn file_image_reads_and_decodes_in_the_background() {
    let directory = std::env::temp_dir().join(format!(
        "flui-image-background-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock after epoch")
            .as_nanos()
    ));
    std::fs::create_dir_all(&directory).expect("scratch directory");
    let path = directory.join("image.png");
    std::fs::write(&path, FOUR_BY_TWO).expect("fixture writes");

    let mut laid = lay_out(Image::file(&path), loose(100.0));
    assert!(!laid.image_has_image(laid.current_root()));
    assert_eq!(laid.pending_background(), 1, "the read is queued");
    settle(&mut laid);
    assert_eq!(laid.size(laid.current_root()), size(4.0, 2.0));
    let _ = std::fs::remove_dir_all(directory);
}

/// A rebuild that changes the bytes while the first decode waits cancels it:
/// only the second image ever shows.
fn a_new_key_shows_only_the_new_bytes() {
    let mut laid = lay_out(Image::memory(FIVE_BY_THREE), loose(100.0));
    laid.hold_background();
    laid.pump_widget(Image::memory(FOUR_BY_TWO));
    laid.release_background();
    settle(&mut laid);
    assert_eq!(laid.size(laid.current_root()), size(4.0, 2.0));
}

/// Counts the decode jobs it hands out, and decodes a solid 2×2 image.
#[derive(Debug, Clone, Default)]
struct CountedDecode {
    jobs: Arc<AtomicUsize>,
    ran: Arc<AtomicUsize>,
}

impl ImageProvider for CountedDecode {
    fn resolve(&self) -> Result<PixelImage, ImageProviderError> {
        Ok(PixelImage::from_rgba8(2, 2, vec![255; 16]))
    }

    fn cache_key(&self) -> Option<ImageCacheKey> {
        Some(ImageCacheKey::custom("counted"))
    }

    fn decode_job(&self, _request: &flui_painting::paint::ImageRequest) -> Option<DecodeJob> {
        self.jobs.fetch_add(1, Ordering::SeqCst);
        let ran = Arc::clone(&self.ran);
        Some(DecodeJob::decode(move || {
            ran.fetch_add(1, Ordering::SeqCst);
            Ok(DecodedImage::full(PixelImage::from_rgba8(
                2,
                2,
                vec![255; 16],
            )))
        }))
    }
}

/// On a host without background lanes, a decode job runs on the owner
/// thread, and the image still shows.
///
/// Red-check: skip the job when the capability is missing (nothing runs).
/// ```diff
/// src/image/resolve.rs
/// +    if services.background().is_none() {
/// +        return Box::pin(std::future::pending());
/// +    }
///      let provider = Rc::clone(provider);
///      let request = request.clone();
/// ```
fn without_background_lanes_a_decode_job_runs_on_the_owner_thread() {
    use flui_platform::capability::ProviderContext;
    use flui_platform::{Unsupported, UnsupportedReason};
    use flui_testing::scenario::{TestWindow, Tester, WindowSpec};
    use flui_view::background::BackgroundCapability;

    let window = TestWindow::new(WindowSpec::new(10, 10)).capability::<BackgroundCapability>(
        |_: &ProviderContext<'_>| Err(Unsupported::new(UnsupportedReason::NotOnThisPlatform)),
    );
    let provider = CountedDecode::default();
    let mut t = Tester::mount_in(Image::new(provider.clone()), window);
    t.pump();
    assert_eq!(provider.jobs.load(Ordering::SeqCst), 1);
    assert_eq!(
        provider.ran.load(Ordering::SeqCst),
        1,
        "the job ran on the owner thread"
    );
    t.finish();
}

/// Refuses every spawn, as a saturated lane does.
struct Saturated;

impl flui_platform::executor::Executor for Saturated {
    fn spawn_compute(
        &self,
        _job: flui_platform::executor::ComputeJob,
    ) -> Result<(), flui_platform::executor::SpawnError> {
        Err(flui_platform::executor::SpawnError::Saturated)
    }

    fn spawn_io(
        &self,
        _future: flui_platform::executor::IoFuture,
    ) -> Result<(), flui_platform::executor::SpawnError> {
        Err(flui_platform::executor::SpawnError::Saturated)
    }

    /// Never has room.
    fn room(&self, _lane: flui_platform::executor::Lane) -> flui_platform::executor::RoomFuture {
        flui_platform::executor::RoomFuture::new(std::future::pending())
    }
}

/// A lane too full to take the decode does not leave the image blank: the
/// widget runs a fresh job on the owner thread.
///
/// Red-check: answer the refusal as the load's failure (nothing runs).
/// ```diff
/// src/image/resolve.rs
/// -                SpawnError::Saturated | SpawnError::Unavailable,
/// +                SpawnError::Unavailable,
/// ```
fn a_saturated_lane_decodes_on_the_owner_thread() {
    use flui_platform::capability::ProviderContext;
    use flui_testing::scenario::{TestWindow, Tester, WindowSpec};
    use flui_view::background::{Background, BackgroundCapability};

    let window = TestWindow::new(WindowSpec::new(10, 10)).capability::<BackgroundCapability>(
        |ctx: &ProviderContext<'_>| {
            Ok(Background::new(
                Arc::new(Saturated),
                ctx.completions().clone(),
            ))
        },
    );
    let provider = CountedDecode::default();
    let mut t = Tester::mount_in(Image::new(provider.clone()), window);
    for _ in 0..2 {
        t.pump();
    }
    assert_eq!(provider.jobs.load(Ordering::SeqCst), 2, "a fresh job");
    assert_eq!(
        provider.ran.load(Ordering::SeqCst),
        1,
        "the fresh job ran on the owner thread"
    );
    t.finish();
}

/// A file past the encoded-image limit is refused before it is read, and
/// bytes whose header asks for more pixels than the decoded-image limit are
/// refused before they are decoded: a sparse 256 MiB file and a 5x3 PNG
/// re-headed to 60000x60000 allocate neither.
fn an_untrusted_image_is_bounded_before_it_is_held() {
    fn png_declaring(width: u32, height: u32) -> Vec<u8> {
        fn crc32(bytes: &[u8]) -> u32 {
            let mut crc = !0_u32;
            for &byte in bytes {
                crc ^= u32::from(byte);
                for _ in 0..8 {
                    crc = if crc & 1 == 1 {
                        (crc >> 1) ^ 0xEDB8_8320
                    } else {
                        crc >> 1
                    };
                }
            }
            !crc
        }
        let mut png = FIVE_BY_THREE.to_vec();
        assert_eq!(&png[12..16], b"IHDR", "the fixture starts with its header");
        png[16..20].copy_from_slice(&width.to_be_bytes());
        png[20..24].copy_from_slice(&height.to_be_bytes());
        let crc = crc32(&png[12..29]);
        png[29..33].copy_from_slice(&crc.to_be_bytes());
        png
    }

    let services = flui_widgets::ImageServices::new()
        .with_image_cache(Arc::new(flui_assets::ImageCache::default()));
    let answer = |provider: &dyn ImageProvider| {
        let mut load =
            provider.resolve_async(&services, &flui_painting::paint::ImageRequest::full());
        let mut ctx = std::task::Context::from_waker(std::task::Waker::noop());
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        loop {
            if let std::task::Poll::Ready(answer) = load.as_mut().poll(&mut ctx) {
                break answer;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "the load did not answer"
            );
            std::thread::sleep(Duration::from_millis(1));
        }
    };

    let header = png_declaring(60_000, 60_000);
    let refused = MemoryImage::new(header.clone()).resolve();
    assert!(
        matches!(&refused, Err(ImageProviderError::DecodeFailed { reason }) if reason.contains("larger than")),
        "a 60000x60000 header is refused by size, got {refused:?}"
    );
    let refused = answer(&MemoryImage::new(header));
    assert!(
        matches!(&refused, Err(ImageProviderError::DecodeFailed { reason }) if reason.contains("larger than")),
        "a 60000x60000 header is refused by size through the cache, got {refused:?}"
    );

    let directory =
        std::env::temp_dir().join(format!("flui-image-oversized-{}", std::process::id()));
    std::fs::create_dir_all(&directory).expect("scratch directory");
    let path = directory.join("huge.png");
    std::fs::File::create(&path)
        .and_then(|file| file.set_len(flui_painting::paint::MAX_ENCODED_IMAGE_BYTES + 1))
        .expect("a sparse oversized file is made");
    let refused = answer(&FileImage::new(&path));
    let _ = std::fs::remove_dir_all(directory);
    assert!(
        matches!(&refused, Err(ImageProviderError::AssetLoadFailed { reason }) if reason.contains("larger than")),
        "an oversized file is refused by its length, got {refused:?}"
    );
    assert_eq!(
        refused.as_ref().map_err(ImageProviderError::kind).err(),
        Some("asset-load-failed"),
        "the kind a log names carries no path"
    );
}

/// `Image::memory` and `Image::file` decode once per key on the background
/// lanes, a new key shows only the new image, and a host without lanes
/// runs the decode on the owner thread, as does a lane too full to take it.
#[test]
fn image_decodes_in_the_background() {
    memory_image_decodes_in_the_background_once_per_bytes();
    file_image_reads_and_decodes_in_the_background();
    a_new_key_shows_only_the_new_bytes();
    without_background_lanes_a_decode_job_runs_on_the_owner_thread();
    a_saturated_lane_decodes_on_the_owner_thread();
    an_untrusted_image_is_bounded_before_it_is_held();
}
