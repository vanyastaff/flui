//! An `Image` decodes its source at the size its layout shows (ADR-0422): the pixels the box
//! draws at the device pixel ratio, one step of `2^(-1/4)` at most above them on each axis, laid
//! out and answering intrinsics as the full decode does. A layout that grows past the step loads
//! once more, one that shrinks loads nothing, and a failed, short or panicking answer is not asked
//! again.

use std::cell::{Cell, RefCell};
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use std::sync::Arc;
use std::task::{Poll, Waker};

use flui_assets::{EncodedImage, ImageCache, ImageSource};
use flui_foundation::geometry::{DevicePixelRatio, Rect, Size};
use flui_foundation::panic::catch;
use flui_foundation::sync::CrossThreadMutex;
use flui_objects::RenderImage;
use flui_painting::paint::{DecodedImage, Image as PixelImage, ImageRequest};
use flui_painting::{Alignment, BoxFit, DrawOp, ImagePlacement};
use flui_rendering::constraints::BoxConstraints;
use flui_rendering::pipeline::PipelineCell;
use flui_rendering::testing::{BoxQueryRun, Probe, RenderTester, box_node};
use flui_scheduler::{OwnerFrame, PostFrameHandle, UpdateScheduler};
use flui_testing::fixture::Constrain;
use flui_testing::log_capture::capture;
use flui_testing::scenario::{Headless, ObservedWindow, TestWindow, Tester, WindowSpec};
use flui_view::__runtime::{BuildOwner, ElementTree};
use flui_view::environment::{MediaQuery, MediaQueryData};
use flui_view::{RebuildReason, ViewExt as _};
use flui_widgets::{
    Image, ImageCacheKey, ImageProvider, ImageProviderError, ImageServices, IntrinsicHeight,
    MemoryImage,
};

/// What a provider's load answers.
type Answer =
    Pin<Box<dyn Future<Output = Result<DecodedImage, ImageProviderError>> + Send + 'static>>;

/// A layout case: its name, the constraints, the fit, the box laid out and the pixels kept.
type Laid = (&'static str, BoxConstraints, BoxFit, Size, (u32, u32));

/// A placement case: its name, the image it builds over a source, and the pixels it keeps.
type Placed = (&'static str, fn(SizedSource) -> Image, (u32, u32));

/// The source size every case decodes.
const SOURCE: (u32, u32) = (400, 300);

/// A PNG of `width` by `height` pixels whose colours vary, so it does not compress to nothing.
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

/// A window at `ratio` device pixels per logical pixel.
fn window(ratio: f64) -> TestWindow {
    TestWindow::new(
        WindowSpec::new(800, 600).scale(DevicePixelRatio::try_new(ratio).expect("a screen ratio")),
    )
}

/// What the frame shows of its one `RenderImage`: the pixels drawn, the source size it lays out
/// by and its box.
#[derive(Debug, Clone, Copy, PartialEq)]
struct ImageSnapshot {
    pixels: Option<(u32, u32)>,
    source: Size,
    size: Size,
}

fn image_snapshot(t: &mut Tester<Headless<ObservedWindow>>) -> ImageSnapshot {
    let images = t
        .frame()
        .read_all::<RenderImage, (Option<(u32, u32)>, Size)>(|image| {
            (
                image
                    .image()
                    .map(|pixels| (pixels.width(), pixels.height())),
                image.source_size(),
            )
        });
    let [(geometry, (pixels, source))] =
        <[_; 1]>::try_from(images).expect("the frame shows one image");
    ImageSnapshot {
        pixels,
        source,
        size: geometry.size.expect("the image is laid out"),
    }
}

/// How many builds an answer scheduled over the next `frames` frames.
fn answered_builds(t: &mut Tester<Headless<ObservedWindow>>, frames: usize) -> usize {
    (0..frames)
        .map(|_| {
            t.pump();
            t.frame()
                .report()
                .build
                .count(RebuildReason::AsyncCompletion)
        })
        .sum()
}

/// The requests a provider was asked to load, each as the size it keeps of [`SOURCE`], and the
/// image cache it was handed.
#[derive(Debug, Default)]
struct LoadLog {
    loads: RefCell<Vec<(u32, u32)>>,
    cache: RefCell<Option<Arc<ImageCache>>>,
}

impl LoadLog {
    fn loads(&self) -> Vec<(u32, u32)> {
        self.loads.borrow().clone()
    }
}

/// An `Image::memory` provider whose loads are counted.
#[derive(Debug, Clone)]
struct CountedMemory {
    inner: MemoryImage,
    load_log: Rc<LoadLog>,
}

impl ImageProvider for CountedMemory {
    fn resolve(&self) -> Result<PixelImage, ImageProviderError> {
        self.inner.resolve()
    }

    fn resolve_async(&self, services: &ImageServices, request: &ImageRequest) -> Answer {
        self.load_log
            .loads
            .borrow_mut()
            .push(request.decode_size(SOURCE));
        self.load_log
            .cache
            .replace(services.image_cache().map(Arc::clone));
        self.inner.resolve_async(services, request)
    }

    fn cached(&self, services: &ImageServices, request: &ImageRequest) -> Option<DecodedImage> {
        self.inner.cached(services, request)
    }

    fn cache_key(&self) -> Option<ImageCacheKey> {
        self.inner.cache_key()
    }
}

/// A source of `source` pixels that answers each load with pixels of the size it asks for, or,
/// from the indexes `fails_from`, `short_from` and `panics` name, with a failure, a size of their
/// own or a panic; a load answers once its `gate` is open, and with `cached_panics` set its
/// `cached` panics.
#[derive(Debug, Clone)]
struct SizedSource {
    key: &'static str,
    source: (u32, u32),
    load_log: Rc<LoadLog>,
    /// The index of the first load that fails, and of every one after it.
    fails_from: Rc<Cell<usize>>,
    /// The loads that answer a size of their own in place of the one asked.
    short_from: Rc<Cell<Option<Short>>>,
    /// The loads that panic.
    panics: Rc<Cell<Option<Panics>>>,
    /// Holds the answers of the loads while it is closed.
    gate: Gate,
    /// Whether `cached` panics.
    cached_panics: Rc<Cell<bool>>,
}

/// Holds back the answers of loads while it is closed; opening it releases every answer it holds.
/// Open as it is made, so a load answers as soon as it is polled.
#[derive(Debug, Clone, Default)]
struct Gate(Arc<CrossThreadMutex<GateState>>);

#[derive(Debug, Default)]
struct GateState {
    closed: bool,
    /// The wakers of the answers held.
    held: Vec<Waker>,
}

impl Gate {
    fn close(&self) {
        self.0.lock().closed = true;
    }

    fn open(&self) {
        let held = {
            let mut state = self.0.lock();
            state.closed = false;
            std::mem::take(&mut state.held)
        };
        for waker in held {
            waker.wake();
        }
    }

    /// `answer`, once the gate is open.
    fn hold<T: Send + 'static>(&self, answer: T) -> impl Future<Output = T> + Send + 'static {
        let gate = self.clone();
        let mut answer = Some(answer);
        std::future::poll_fn(move |ctx| {
            let mut state = gate.0.lock();
            if state.closed {
                state.held.push(ctx.waker().clone());
                return Poll::Pending;
            }
            Poll::Ready(
                answer
                    .take()
                    .expect("BUG: an answer is polled once it is ready"),
            )
        })
    }
}

/// Loads from index `from` on answer `size`, whatever they asked for.
#[derive(Debug, Clone, Copy)]
struct Short {
    from: usize,
    size: (u32, u32),
}

/// Loads from index `from` on panic, where `at` says.
#[derive(Debug, Clone, Copy)]
struct Panics {
    from: usize,
    at: PanicAt,
}

/// Where a load panics.
#[derive(Debug, Clone, Copy)]
enum PanicAt {
    /// In `resolve_async` itself.
    Call,
    /// In a poll of the future it returns.
    Poll,
    /// In the destructor of the future it returns, which answers as it would without the panic.
    Drop,
    /// In a poll of the future it returns and then in its destructor.
    PollAndDrop,
}

/// What a panic in the provider's call raises.
const CALL_PANIC: &str = "the provider fails";
/// What a panic in a poll of the provider's future raises.
const POLL_PANIC: &str = "the provider's future fails";
/// What a panic in the destructor of the provider's future raises.
const DROP_PANIC: &str = "the provider's future fails as it is dropped";

/// A load that answers as the one it wraps does and panics as it is dropped, unless the thread
/// unwinds.
struct PanicsOnDrop(Answer);

impl Future for PanicsOnDrop {
    type Output = Result<DecodedImage, ImageProviderError>;

    fn poll(mut self: Pin<&mut Self>, ctx: &mut std::task::Context<'_>) -> Poll<Self::Output> {
        self.0.as_mut().poll(ctx)
    }
}

impl Drop for PanicsOnDrop {
    fn drop(&mut self) {
        assert!(std::thread::panicking(), "{DROP_PANIC}");
    }
}

impl SizedSource {
    fn new(key: &'static str, source: (u32, u32)) -> Self {
        Self {
            key,
            source,
            load_log: Rc::default(),
            fails_from: Rc::new(Cell::new(usize::MAX)),
            short_from: Rc::new(Cell::new(None)),
            panics: Rc::new(Cell::new(None)),
            gate: Gate::default(),
            cached_panics: Rc::new(Cell::new(false)),
        }
    }
}

impl ImageProvider for SizedSource {
    fn resolve(&self) -> Result<PixelImage, ImageProviderError> {
        Err(ImageProviderError::RequiresAsyncResolve {
            provider_name: "SizedSource",
        })
    }

    fn resolve_async(&self, _services: &ImageServices, request: &ImageRequest) -> Answer {
        let index = self.load_log.loads.borrow().len();
        let mut size = request.decode_size(self.source);
        self.load_log.loads.borrow_mut().push(size);
        let panics = self
            .panics
            .get()
            .filter(|panics| index >= panics.from)
            .map(|panics| panics.at);
        match panics {
            Some(PanicAt::Call) => panic!("{CALL_PANIC}"),
            Some(PanicAt::Poll) => return Box::pin(async { panic!("{POLL_PANIC}") }),
            Some(PanicAt::PollAndDrop) => {
                return Box::pin(PanicsOnDrop(Box::pin(async { panic!("{POLL_PANIC}") })));
            }
            Some(PanicAt::Drop) | None => {}
        }
        let answer: Answer = if index >= self.fails_from.get() {
            Box::pin(self.gate.hold(Err(ImageProviderError::AssetLoadFailed {
                reason: "offline".to_owned(),
            })))
        } else {
            if let Some(Short { from, size: short }) = self.short_from.get()
                && index >= from
            {
                size = short;
            }
            let pixels = PixelImage::from_rgba8(
                size.0,
                size.1,
                [0, 0, 255, 255].repeat((size.0 * size.1) as usize),
            );
            Box::pin(self.gate.hold(Ok(DecodedImage::new(pixels, self.source))))
        };
        match panics {
            Some(PanicAt::Drop) => Box::pin(PanicsOnDrop(answer)),
            _ => answer,
        }
    }

    fn cached(&self, _services: &ImageServices, _request: &ImageRequest) -> Option<DecodedImage> {
        assert!(!self.cached_panics.get(), "the provider's cache fails");
        None
    }

    fn cache_key(&self) -> Option<ImageCacheKey> {
        Some(ImageCacheKey::custom(self.key))
    }
}

/// `image` laid out at exactly `side` by `side` logical pixels.
fn boxed(side: f64, image: Image) -> Constrain {
    Constrain::tight(Size::new(side, side)).child(image)
}

/// An `Image::memory` of a 400 by 300 source shown in a 50 by 50 box at a device pixel ratio of
/// 2 decodes once, at 100 by 75, the pixels it draws: the runtime's cache keeps that step and
/// not the source, and the image lays out and answers intrinsics by the source, as the full
/// decode does.
///
/// Red-check: request `ImageRequest::full()` in `DisplaySize::request` (the cache keeps the
/// source).
/// ```diff
/// src/image/display_size.rs
/// -match self {
/// +match Self::Full {
/// ```
/// Red-check: lay `RenderImage` out by its pixels (the intrinsics shrink to 100 by 75).
/// ```diff
/// src/image/image.rs
/// -f64::from(decoded.source_size.0),
/// -f64::from(decoded.source_size.1),
/// +f64::from(decoded.pixels.width()),
/// +f64::from(decoded.pixels.height()),
/// ```
#[test]
fn a_large_memory_image_in_a_small_box_keeps_the_step_and_lays_out_as_its_source() {
    let bytes = png(SOURCE.0, SOURCE.1);
    let provider = CountedMemory {
        inner: MemoryImage::new(bytes.clone()),
        load_log: Rc::default(),
    };
    let load_log = Rc::clone(&provider.load_log);
    let mut t = Tester::mount_in(boxed(50.0, Image::new(provider)), window(2.0));
    t.settle();

    assert_eq!(
        image_snapshot(&mut t),
        ImageSnapshot {
            pixels: Some((100, 75)),
            source: Size::new(400.0, 300.0),
            size: Size::new(50.0, 50.0),
        }
    );
    assert_eq!(
        load_log.loads(),
        [(100, 75)],
        "one load, after the first layout"
    );

    let cache = load_log
        .cache
        .borrow()
        .clone()
        .expect("the load went through the runtime's cache");
    let source = ImageSource::memory(EncodedImage::new(bytes));
    let entry = cache
        .get(&source, &ImageRequest::new(|_| (1, 1)))
        .expect("the cache keeps the step");
    assert_eq!(
        (
            entry.pixels.width(),
            entry.pixels.height(),
            entry.source_size
        ),
        (100, 75, SOURCE)
    );
    assert!(
        cache.get(&source, &ImageRequest::full()).is_none(),
        "the cache keeps no decode of the whole source"
    );

    // The render object, taken out of the frame without its demand, answers as one laid out by
    // the full decode does.
    let mut reduced = t
        .frame()
        .read_all::<RenderImage, RenderImage>(RenderImage::clone)
        .pop()
        .expect("one image")
        .1;
    let _ = reduced.set_display_demand(None);
    let full = RenderImage::from_image(
        PixelImage::from_rgba8(400, 300, [0, 0, 0, 255].repeat(400 * 300)),
        ImagePlacement::fitted(BoxFit::Contain, Alignment::CENTER),
    );
    let unbounded = BoxConstraints::new(0.0, f64::INFINITY, 0.0, f64::INFINITY);
    let answers = [full, reduced].map(|image| {
        let mut run = RenderTester::mount(box_node(image))
            .with_constraints(unbounded)
            .run_layout();
        let root = run.root();
        (
            run.box_geometry(root),
            [20.0, f64::INFINITY].map(|extent| {
                [
                    run.max_intrinsic_width(root, extent),
                    run.max_intrinsic_height(root, extent),
                ]
            }),
        )
    });
    assert_eq!(answers[0], answers[1]);
    assert_eq!(answers[1].0, Size::new(400.0, 300.0));
    t.finish();
}

/// Each placement asks for the pixels it draws of a 400 by 300 source in a 50 by 50 box at a
/// device pixel ratio of 2: `Contain` draws 100 by 75 (kept at the steps of 100 and 75),
/// `Cover` draws 133.3 by 100 (142 by 107), `Fill` 100 by 100 (100 by 107), `ScaleDown` and
/// `FitWidth` draw as `Contain` and `FitHeight` as `Cover` for this source, alignment and a
/// repeat change nothing (a contained tile repeats over a box taller than it), and
/// `BoxFit::None`, a nine-slice and `full_resolution` keep the source.
///
/// Red-check: size the request by the box, not the fit's scale (`Cover` keeps 100 by 100).
/// ```diff
/// src/image/display_size.rs
/// -let drawn_width = natural.width * (fitted.destination.width / fitted.source.width) * ratio;
/// +let drawn_width = fitted.destination.width * ratio;
/// @@
/// -natural.height * (fitted.destination.height / fitted.source.height) * ratio;
/// +fitted.destination.height * ratio;
/// ```
/// Red-check: drop `full_resolution` from `DisplaySize::of` (its row keeps 100 by 75).
/// ```diff
/// src/image/display_size.rs
/// -if full_resolution {
/// +if false {
/// ```
#[test]
fn each_placement_asks_for_the_pixels_it_draws() {
    let contain = Image::new;
    let cases: [Placed; 12] = [
        ("contain", contain, (100, 75)),
        (
            "scale down, which contains a source larger than the box",
            |source| Image::new(source).fit(BoxFit::ScaleDown),
            (100, 75),
        ),
        (
            "fit width, which contains a source wider than the box",
            |source| Image::new(source).fit(BoxFit::FitWidth),
            (100, 75),
        ),
        (
            "fit height, which covers a source wider than the box",
            |source| Image::new(source).fit(BoxFit::FitHeight),
            (142, 107),
        ),
        (
            "contain, repeated over the rest of the box",
            |source| Image::new(source).repeat(flui_painting::paint::ImageRepeat::Repeat),
            (100, 75),
        ),
        (
            "cover",
            |source| Image::new(source).fit(BoxFit::Cover),
            (142, 107),
        ),
        (
            "fill",
            |source| Image::new(source).fit(BoxFit::Fill),
            (100, 107),
        ),
        (
            "cover, aligned and repeated",
            |source| {
                Image::new(source)
                    .fit(BoxFit::Cover)
                    .alignment(Alignment::TOP_LEFT)
                    .repeat(flui_painting::paint::ImageRepeat::Repeat)
            },
            (142, 107),
        ),
        (
            "none",
            |source| Image::new(source).fit(BoxFit::None),
            SOURCE,
        ),
        (
            "a nine-slice",
            |source| Image::new(source).center_slice(Rect::from_ltrb(10.0, 10.0, 390.0, 290.0)),
            SOURCE,
        ),
        (
            "full resolution",
            |source| Image::new(source).full_resolution(),
            SOURCE,
        ),
        (
            "full resolution, covered",
            |source| Image::new(source).fit(BoxFit::Cover).full_resolution(),
            SOURCE,
        ),
    ];
    for (case, image, kept) in cases {
        let source = SizedSource::new("placement", SOURCE);
        let load_log = Rc::clone(&source.load_log);
        let mut t = Tester::mount_in(boxed(50.0, image(source)), window(2.0));
        t.settle();
        assert_eq!(load_log.loads(), [kept], "{case}: asked once");
        assert_eq!(image_snapshot(&mut t).pixels, Some(kept), "{case}: shown");
        t.finish();
    }
}

/// A box that grows past the step shown loads once, for the step the new box draws, and keeps
/// showing the pixels it has until that answer; a growth within the step loads nothing.
///
/// Red-check: clear the frame when a load starts in `Core::load` (the grown box shows the
/// placeholder).
/// ```diff
/// src/image/resolve.rs
/// -resolution.tickets += 1;
/// +resolution.tickets += 1;
/// +resolution.shown = None;
/// ```
/// Red-check: ask for the pixels drawn instead of their step in `DisplaySize::decode_size` (the
/// growth within the step loads again).
/// ```diff
/// src/image/display_size.rs
/// -decode_step(source.0, drawn_width).max(1),
/// -decode_step(source.1, drawn_height).max(1),
/// +(drawn_width.ceil() as u32).min(source.0).max(1),
/// +(drawn_height.ceil() as u32).min(source.1).max(1),
/// ```
#[test]
fn growing_past_a_step_loads_once_and_keeps_the_old_pixels_until_the_answer() {
    let source = SizedSource::new("growing", SOURCE);
    let load_log = Rc::clone(&source.load_log);
    let gate = source.gate.clone();
    let mut t = Tester::mount_in(boxed(50.0, Image::new(source.clone())), window(2.0));
    t.settle();
    assert_eq!(load_log.loads(), [(100, 75)]);
    gate.close();

    t.replace_root(boxed(150.0, Image::new(source.clone())));
    let grown = image_snapshot(&mut t);
    assert_eq!(grown.size, Size::new(150.0, 150.0));
    assert_eq!(
        grown.pixels,
        Some((100, 75)),
        "the frame the box grew in shows the pixels held"
    );
    t.replace_root(boxed(150.0, Image::new(source.clone())));
    assert_eq!(
        image_snapshot(&mut t).pixels,
        Some((100, 75)),
        "a rebuild while the load runs shows them still"
    );
    gate.open();
    assert_eq!(
        answered_builds(&mut t, 3),
        1,
        "the answer shown rebuilds the image once"
    );
    t.settle();
    assert_eq!(
        load_log.loads(),
        [(100, 75), (337, 253)],
        "one load for the step a box of 150 draws (300 by 225)"
    );
    assert_eq!(image_snapshot(&mut t).pixels, Some((337, 253)));

    t.replace_root(boxed(160.0, Image::new(source)));
    t.settle();
    assert_eq!(
        load_log.loads().len(),
        2,
        "a box of 160 draws 320 by 240, inside the step held"
    );
    t.finish();
}

/// A box that shrinks loads nothing and keeps the pixels it shows.
///
/// Red-check: load whenever the step needed differs from the one held in `Resolution::due`.
/// ```diff
/// src/image/resolve.rs
/// -        if covers(held, need) || self.refused_sizes.covers(need) || asked {
/// +if held == need || self.refused_sizes.covers(need) || asked {
/// ```
#[test]
fn shrinking_loads_nothing() {
    let source = SizedSource::new("shrinking", SOURCE);
    let load_log = Rc::clone(&source.load_log);
    let mut t = Tester::mount_in(boxed(150.0, Image::new(source.clone())), window(2.0));
    t.settle();
    assert_eq!(load_log.loads(), [(337, 253)]);

    t.replace_root(boxed(50.0, Image::new(source)));
    t.settle();
    assert_eq!(load_log.loads().len(), 1);
    assert_eq!(
        image_snapshot(&mut t),
        ImageSnapshot {
            pixels: Some((337, 253)),
            source: Size::new(400.0, 300.0),
            size: Size::new(50.0, 50.0),
        }
    );
    t.finish();
}

/// A failed upgrade keeps the pixels shown, warns once, and is not asked again on later frames or
/// layouts within its step; a new source is asked for that step again.
///
/// Red-check: leave the failure unrecorded in `Resolution::fail` (every layout loads again).
/// ```diff
/// src/image/resolve.rs
/// -            Some(size) => self.refused_sizes.record(size),
/// +Some(_) => {}
/// ```
/// Red-check: clear the frame on a failed answer (the placeholder shows).
/// ```diff
/// src/image/resolve.rs
/// -resolution.fail(generation, size)
/// +resolution.shown = None;
/// +resolution.fail(generation, size)
/// ```
/// Red-check: keep the refused sizes across a key change in `Resolution::next_generation` (the
/// new source's step is not asked).
/// ```diff
/// src/image/resolve.rs
/// -        self.refused_sizes = RefusedSizes::default();
/// ```
#[test]
fn a_failed_upgrade_keeps_the_pixels_and_is_not_asked_again() {
    let source = SizedSource::new("offline", SOURCE);
    source.fails_from.set(1);
    let load_log = Rc::clone(&source.load_log);
    let mut t = Tester::mount_in(boxed(50.0, Image::new(source.clone())), window(2.0));
    t.settle();

    let ((), log) = capture(|| {
        t.replace_root(boxed(150.0, Image::new(source.clone())));
        t.settle();
    });
    assert_eq!(load_log.loads(), [(100, 75), (337, 253)]);
    assert_eq!(
        log.count_containing("failed to resolve asynchronously"),
        1,
        "the failure of the current source warns: {log}"
    );
    assert_eq!(
        image_snapshot(&mut t).pixels,
        Some((100, 75)),
        "the pixels held stay"
    );

    for side in [151.0, 152.0, 150.0] {
        t.replace_root(boxed(side, Image::new(source.clone())));
        t.pump();
    }
    t.settle();
    assert_eq!(
        load_log.loads().len(),
        2,
        "the failed step is not asked again"
    );

    let another = SizedSource::new("online", SOURCE);
    let asked_again = Rc::clone(&another.load_log);
    t.replace_root(boxed(50.0, Image::new(another.clone())));
    t.settle();
    t.replace_root(boxed(150.0, Image::new(another)));
    t.settle();
    assert_eq!(
        asked_again.loads(),
        [(100, 75), (337, 253)],
        "a new source is asked for the step refused of the old one"
    );
    assert_eq!(image_snapshot(&mut t).pixels, Some((337, 253)));
    t.finish();
}

/// A source whose first load fails loads nothing more as its box grows, and a new source in its
/// place loads.
///
/// Red-check: keep the failed first load across a key change in `Resolution::next_generation`
/// (the new source never loads).
/// ```diff
/// src/image/resolve.rs
/// -self.first_failed = false;
/// ```
#[test]
fn a_failed_first_load_asks_nothing_more_of_its_source_and_a_new_source_loads() {
    let source = SizedSource::new("broken", SOURCE);
    source.fails_from.set(0);
    let load_log = Rc::clone(&source.load_log);
    let mut t = Tester::mount_in(boxed(50.0, Image::new(source.clone())), window(2.0));
    t.settle();
    t.replace_root(boxed(150.0, Image::new(source)));
    t.settle();
    assert_eq!(load_log.loads(), [(100, 75)]);
    assert_eq!(image_snapshot(&mut t).pixels, None);

    let mended = SizedSource::new("mended", SOURCE);
    let asked_again = Rc::clone(&mended.load_log);
    t.replace_root(boxed(150.0, Image::new(mended)));
    t.settle();
    assert_eq!(asked_again.loads(), [(337, 253)]);
    assert_eq!(image_snapshot(&mut t).pixels, Some((337, 253)));
    t.finish();
}

/// An answer smaller than the pixels shown of its source does not replace them nor rebuild the
/// image, and the step it did not cover is not asked again.
///
/// Red-check: publish every answer of the current generation in `Resolution::publish`.
/// ```diff
/// src/image/resolve.rs
/// -.is_none_or(|shown| decoded.covers(dimensions(shown)) && answer != dimensions(shown));
/// +.is_none_or(|_| true);
/// ```
/// Red-check: schedule a rebuild for every answer in `Core::settle` (the answer not shown
/// rebuilds the image).
/// ```diff
/// src/image/resolve.rs
/// -if shows {
/// +if true {
/// ```
#[test]
fn an_answer_smaller_than_the_pixels_shown_does_not_replace_them() {
    let source = SizedSource::new("short", SOURCE);
    source.short_from.set(Some(Short {
        from: 1,
        size: (50, 37),
    }));
    let load_log = Rc::clone(&source.load_log);
    let mut t = Tester::mount_in(boxed(50.0, Image::new(source.clone())), window(2.0));
    t.settle();

    t.replace_root(boxed(150.0, Image::new(source.clone())));
    assert_eq!(answered_builds(&mut t, 3), 0, "the answer not shown");
    t.settle();
    assert_eq!(load_log.loads(), [(100, 75), (337, 253)]);
    assert_eq!(image_snapshot(&mut t).pixels, Some((100, 75)));

    t.replace_root(boxed(151.0, Image::new(source)));
    t.settle();
    assert_eq!(
        load_log.loads().len(),
        2,
        "the step answered short is not asked again"
    );
    t.finish();
}

/// A `gapless_playback` image keeps the old source's pixels until the new source's first
/// answer, which shows whatever its size.
///
/// Red-check: publish only an answer larger than what is shown, whatever its generation (the
/// new source's smaller first answer never shows).
/// ```diff
/// src/image/resolve.rs
///  let shows = self
/// -.current()
/// +.shown.as_ref().map(|shown| &shown.decoded)
/// ```
#[test]
fn a_gapless_source_change_shows_the_new_sources_first_answer() {
    let old = SizedSource::new("old", SOURCE);
    let mut t = Tester::mount_in(
        boxed(50.0, Image::new(old).gapless_playback(true)),
        window(2.0),
    );
    t.settle();
    assert_eq!(image_snapshot(&mut t).pixels, Some((100, 75)));

    let new = SizedSource::new("new", (20, 10));
    t.replace_root(boxed(50.0, Image::new(new).gapless_playback(true)));
    assert_eq!(
        image_snapshot(&mut t).pixels,
        Some((100, 75)),
        "the old pixels hold while the new source loads"
    );
    t.settle();
    assert_eq!(
        image_snapshot(&mut t),
        ImageSnapshot {
            pixels: Some((20, 10)),
            source: Size::new(20.0, 10.0),
            size: Size::new(50.0, 50.0),
        }
    );
    t.finish();
}

/// A source change clears the frame in the frame it lands unless the new view is gapless: the
/// flag the new view carries decides, not the one the image mounted with.
///
/// Red-check: keep the frame on every key change in `Resolution::next_generation` (the first
/// row holds the old pixels).
/// ```diff
/// src/image/resolve.rs
/// -if keep_shown { None } else { self.shown.take() }
/// +None
/// ```
/// Red-check: leave the flag of the mount in `ImageResolver::did_update` (the last two rows
/// swap).
/// ```diff
/// src/image/resolve.rs
/// -source.gapless_playback = gapless_playback;
/// ```
#[test]
fn a_source_change_clears_the_frame_unless_the_new_view_is_gapless() {
    for (case, mounted, changed, held) in [
        ("neither gapless", false, false, None),
        ("gapless from the change", false, true, Some((100, 75))),
        ("gapless until the change", true, false, None),
    ] {
        let old = SizedSource::new("old", SOURCE);
        let mut t = Tester::mount_in(
            boxed(50.0, Image::new(old).gapless_playback(mounted)),
            window(2.0),
        );
        t.settle();
        let new = SizedSource::new("new", SOURCE);
        new.gate.close();
        t.replace_root(boxed(
            50.0,
            Image::new(new.clone()).gapless_playback(changed),
        ));
        assert_eq!(
            image_snapshot(&mut t).pixels,
            held,
            "{case}: while the new source loads"
        );
        new.gate.open();
        t.settle();
        assert_eq!(
            image_snapshot(&mut t).pixels,
            Some((100, 75)),
            "{case}: the new source shows"
        );
        t.finish();
    }
}

/// An upgrade in flight is kept while its box changes within the step it asked for, and a box
/// grown past that step starts one load in its place. The load it replaces is cancelled, and its
/// end does not end the record of the load that replaced it, so the boxes after that start
/// nothing either.
///
/// Red-check: leave the upgrade in flight out of `Resolution::due` (each frame loads again).
/// ```diff
/// src/image/resolve.rs
/// -        if covers(held, need) || self.refused_sizes.covers(need) || asked {
/// +if covers(held, need) || self.refused_sizes.covers(need) {
/// ```
/// Red-check: end the record in `Resolution::end_load` whatever ticket ends it (the cancelled
/// upgrade ends its replacement's record, and the next frame loads again).
/// ```diff
/// src/image/resolve.rs
/// -if self.loading.is_some_and(|loading| loading.ticket == ticket) {
/// +if self.loading.is_some() {
/// ```
/// Red-check: hand every load the same ticket in `Core::load`, with the same effect.
/// ```diff
/// src/image/resolve.rs
/// -resolution.tickets += 1;
/// ```
#[test]
fn an_upgrade_in_flight_is_kept_until_its_box_grows_past_the_step_it_asked_for() {
    let source = SizedSource::new("upgrading", SOURCE);
    let load_log = Rc::clone(&source.load_log);
    let mut t = Tester::mount_in(boxed(50.0, Image::new(source.clone())), window(2.0));
    t.settle();
    source.gate.close();
    for side in [150.0, 151.0, 152.0, 149.0] {
        t.replace_root(boxed(side, Image::new(source.clone())));
        t.pump();
    }
    assert_eq!(
        load_log.loads(),
        [(100, 75), (337, 253)],
        "one upgrade for the boxes within its step"
    );
    for side in [300.0, 301.0, 302.0] {
        t.replace_root(boxed(side, Image::new(source.clone())));
        t.pump();
    }
    assert_eq!(
        load_log.loads(),
        [(100, 75), (337, 253), SOURCE],
        "one more for the boxes past it"
    );
    assert_eq!(
        image_snapshot(&mut t).pixels,
        Some((100, 75)),
        "premise: the upgrades are in flight"
    );
    source.gate.open();
    t.settle();
    assert_eq!(image_snapshot(&mut t).pixels, Some(SOURCE));
    assert_eq!(load_log.loads().len(), 3);
    t.finish();
}

/// The answer of a first load checks the size again after its frame: a box grown past the step
/// that load asked for while it was in flight loads its own step once the answer gives the
/// source's size, with no layout after the answer to ask for it.
///
/// Red-check: drop the check `Core::settle` registers after an answer (the grown box keeps the
/// first step).
/// ```diff
/// src/image/resolve.rs
/// -Self::register_check(this);
/// -None
/// +None
/// ```
#[test]
fn a_box_grown_while_its_first_load_is_in_flight_loads_its_step_after_the_answer() {
    let source = SizedSource::new("late", SOURCE);
    source.gate.close();
    let load_log = Rc::clone(&source.load_log);
    let mut t = Tester::mount_in(boxed(50.0, Image::new(source.clone())), window(2.0));
    t.pump();
    t.replace_root(boxed(150.0, Image::new(source.clone())));
    t.pump();
    assert_eq!(
        load_log.loads(),
        [(100, 75)],
        "premise: the first load is kept"
    );

    source.gate.open();
    t.settle();
    assert_eq!(load_log.loads(), [(100, 75), (337, 253)]);
    assert_eq!(image_snapshot(&mut t).pixels, Some((337, 253)));
    t.finish();
}

/// A move to a device pixel ratio that draws more pixels rebuilds the image and loads the step
/// it draws there; a ratio change is a `MediaQuery` the image reads, so the case varies a
/// `MediaQuery` above it.
///
/// Red-check: keep the first ratio a build reads in `ImageResolver::apply` (the move to 2 loads
/// nothing).
/// ```diff
/// src/image/resolve.rs
/// -let rated = core.media_ratio.replace(media_ratio) != media_ratio;
/// +let rated = core.media_ratio.get().is_none()
/// +    && core.media_ratio.replace(media_ratio) != media_ratio;
/// ```
#[test]
fn a_device_pixel_ratio_change_asks_again() {
    let source = SizedSource::new("ratio", SOURCE);
    let load_log = Rc::clone(&source.load_log);
    let at = |ratio: f64, source: SizedSource| {
        MediaQuery::new(
            MediaQueryData {
                device_pixel_ratio: ratio,
                ..MediaQueryData::default()
            },
            boxed(50.0, Image::new(source)),
        )
    };
    let mut t = Tester::mount_in(at(1.0, source.clone()), window(1.0));
    t.settle();
    assert_eq!(load_log.loads(), [(50, 38)]);

    t.replace_root(at(2.0, source));
    t.settle();
    assert_eq!(load_log.loads(), [(50, 38), (100, 75)]);
    assert_eq!(image_snapshot(&mut t).pixels, Some((100, 75)));
    t.finish();
}

/// Each layout asks for the pixels it draws of a 400 by 300 source at a device pixel ratio of 2:
/// a box at most 50 wide, with a minimum height of 60 and no bound on its height, lays out at 50
/// by 60, where `Contain` draws 100 by 75 and `Cover` 160 by 120 (kept at 169 by 127); a box of
/// no size draws nothing and keeps one pixel.
#[test]
fn each_layout_asks_for_the_pixels_it_draws() {
    let unbounded = BoxConstraints::new(0.0, 50.0, 60.0, f64::INFINITY);
    let cases: [Laid; 3] = [
        (
            "an unbounded height with a minimum, contained",
            unbounded,
            BoxFit::Contain,
            Size::new(50.0, 60.0),
            (100, 75),
        ),
        (
            "an unbounded height with a minimum, covered",
            unbounded,
            BoxFit::Cover,
            Size::new(50.0, 60.0),
            (169, 127),
        ),
        (
            "a box of no size",
            BoxConstraints::tight(Size::ZERO),
            BoxFit::Contain,
            Size::ZERO,
            (1, 1),
        ),
    ];
    for (case, constraints, fit, laid_out, kept) in cases {
        let source = SizedSource::new("layout", SOURCE);
        let load_log = Rc::clone(&source.load_log);
        let mut t = Tester::mount_in(
            Constrain::new(constraints).child(Image::new(source).fit(fit)),
            window(2.0),
        );
        t.settle();
        assert_eq!(load_log.loads(), [kept], "{case}: asked once");
        let image_snapshot = image_snapshot(&mut t);
        assert_eq!(
            (image_snapshot.pixels, image_snapshot.size),
            (Some(kept), laid_out),
            "{case}"
        );
        t.finish();
    }
}

/// An image under `IntrinsicHeight` lays out first by the empty image's intrinsic height, a box
/// of no height that asks for one pixel, and loads once more when the source's size lands and
/// the box takes the height that size gives it (ADR-0422 §6).
#[test]
fn an_image_under_intrinsic_height_loads_once_more_when_its_source_size_lands() {
    let source = SizedSource::new("intrinsic", SOURCE);
    let load_log = Rc::clone(&source.load_log);
    let mut t = Tester::mount_in(
        Constrain::new(BoxConstraints::new(50.0, 50.0, 0.0, 600.0))
            .child(IntrinsicHeight::new().child(Image::new(source))),
        window(2.0),
    );
    t.settle();
    assert_eq!(load_log.loads(), [(1, 1), (100, 75)]);
    assert_eq!(
        image_snapshot(&mut t),
        ImageSnapshot {
            pixels: Some((100, 75)),
            source: Size::new(400.0, 300.0),
            size: Size::new(50.0, 37.5),
        }
    );
    t.finish();
}

/// A first load stays in flight while its box changes, frame after frame, within the step it
/// asked for or past it: one load starts and no layout cancels it (ADR-0422 §5). Its answer, the
/// step of the box it mounted in, checks again with no layout after it, and the box of 150 the
/// load ended under, which draws 300 by 225, loads its step of 337 by 253 and shows it.
///
/// Red-check: start a first load again in `Resolution::due` while one is in flight (each frame
/// starts a load).
/// ```diff
/// src/image/resolve.rs
/// -return (!self.first_failed && self.loading.is_none()).then_some(Due::First);
/// +return (!self.first_failed).then_some(Due::First);
/// ```
/// Red-check: drop the check `Core::settle` registers after an answer (the box of 150 keeps
/// the first step).
/// ```diff
/// src/image/resolve.rs
/// -Self::register_check(this);
/// -None
/// +None
/// ```
#[test]
fn a_first_load_in_flight_is_kept_while_its_box_changes() {
    let source = SizedSource::new("animated", SOURCE);
    source.gate.close();
    let load_log = Rc::clone(&source.load_log);
    let mut t = Tester::mount_in(boxed(50.0, Image::new(source.clone())), window(2.0));
    t.pump();
    assert_eq!(load_log.loads(), [(100, 75)]);
    for side in [49.0, 48.0, 47.0, 50.0, 46.0, 45.0, 150.0, 40.0, 150.0] {
        t.replace_root(boxed(side, Image::new(source.clone())));
        t.pump();
    }
    assert_eq!(
        load_log.loads(),
        [(100, 75)],
        "neither a box within the step asked nor one of 150, past it, asks again"
    );
    assert_eq!(
        image_snapshot(&mut t).pixels,
        None,
        "premise: the load is in flight"
    );

    source.gate.open();
    t.settle();
    assert_eq!(
        load_log.loads(),
        [(100, 75), (337, 253)],
        "the answer checks again under the box it ended in"
    );
    assert_eq!(image_snapshot(&mut t).pixels, Some((337, 253)));
    t.finish();
}

/// A provider that panics in `resolve_async`, in a poll of the future it returned, in that
/// future's destructor after it answered, or in a poll and then the destructor, has its first
/// panic raised from the frame that asked, keeps the pixels shown, and is not asked for that
/// step again on later layouts (ADR-0422 §5).
///
/// Red-check: leave the caught panic unrecorded in `Core::load` and `Core::settle` (each layout
/// asks again).
/// ```diff
/// src/image/resolve.rs
/// -let _current = this.resolution.borrow_mut().fail(generation, size);
/// @@
/// -let _current = resolution.fail(generation, size);
/// ```
/// Red-check: destroy the future after `ContainedAnswer` answers, outside its containment (the
/// destructor's panic records nothing, and replaces the poll's).
/// ```diff
/// src/image/resolve.rs
/// -first.retire(self.0.take());
/// +drop(self.0.take());
/// ```
#[test]
fn a_provider_that_panics_is_not_asked_again() {
    for (at, raises) in [
        (PanicAt::Call, CALL_PANIC),
        (PanicAt::Poll, POLL_PANIC),
        (PanicAt::Drop, DROP_PANIC),
        (PanicAt::PollAndDrop, POLL_PANIC),
    ] {
        let source = SizedSource::new("panics", SOURCE);
        source.panics.set(Some(Panics { from: 1, at }));
        let load_log = Rc::clone(&source.load_log);
        let mut t = Tester::mount_in(boxed(50.0, Image::new(source.clone())), window(2.0));
        t.settle();
        let raised = catch(|| {
            t.replace_root(boxed(150.0, Image::new(source.clone())));
            t.settle();
        })
        .expect_err("the provider's panic is raised");
        assert_eq!(
            raised.text(),
            Some(raises),
            "{at:?}: the first panic is raised"
        );
        assert_eq!(load_log.loads(), [(100, 75), (337, 253)]);
        for side in [151.0, 152.0, 150.0] {
            t.replace_root(boxed(side, Image::new(source.clone())));
            t.pump();
        }
        t.settle();
        assert_eq!(
            load_log.loads().len(),
            2,
            "{at:?}: the step that panicked is not asked again"
        );
        assert_eq!(
            image_snapshot(&mut t).pixels,
            Some((100, 75)),
            "the pixels held stay"
        );
        t.finish_unchecked("a frame of the test raised a panic on purpose");
    }
}

/// A source change whose cancelled load panics as it is dropped has that panic raised from the
/// update, and the new source still starts. A tree whose update is not contained keeps the state
/// the panic left: a bare `BuildOwner` with only an async driver, where a source loads in full as
/// it starts, and a later update with the same source starts nothing.
///
/// Red-check: drop the cancelled load's token in `Core::start` outside the collector, before the
/// new source subscribes (the panic skips the new source's load, and it never loads).
/// ```diff
/// src/image/resolve.rs
/// -first.retire(cancelled);
/// +drop(cancelled);
/// ```
#[test]
fn a_cancelled_load_that_panics_as_it_drops_still_starts_the_new_source() {
    let scheduler = UpdateScheduler::new();
    let frame = OwnerFrame::try_new(&scheduler).expect("the scheduler has no live owner frame");
    let mut owner = BuildOwner::new();
    owner.set_async_driver(frame.async_driver());
    let old = SizedSource::new("old", SOURCE);
    old.panics.set(Some(Panics {
        from: 0,
        at: PanicAt::Drop,
    }));
    old.gate.close();
    let mut tree = ElementTree::new();
    let root = tree.mount_root(
        &Image::new(old.clone()).boxed(),
        &mut owner.element_owner_mut(),
    );
    owner.schedule_build_for(root, 0, RebuildReason::InitialMount);
    owner.build_scope(&mut tree);
    assert_eq!(
        old.load_log.loads(),
        [SOURCE],
        "premise: the old load is in flight"
    );

    let new = SizedSource::new("new", SOURCE);
    let load_log = Rc::clone(&new.load_log);
    let raised = catch(|| {
        tree.update(
            root,
            &Image::new(new.clone()),
            &mut owner.element_owner_mut(),
        );
    })
    .expect_err("the cancelled load's panic is raised");
    assert_eq!(raised.text(), Some(DROP_PANIC));
    tree.update(root, &Image::new(new), &mut owner.element_owner_mut());
    owner.schedule_build_for(root, 0, RebuildReason::InitialMount);
    owner.build_scope(&mut tree);
    assert_eq!(load_log.loads(), [SOURCE], "the new source loads once");
}

/// A `MediaQuery` ratio that is not finite and positive reads as one, not as the window's 2:
/// the image asks for the size it draws at a ratio of one, once, and rebuilds under the same
/// ratio ask nothing more.
///
/// Red-check: store the ratio as `MediaQuery` gives it in `ImageResolver::apply`, the one place
/// that reads it as one (zero asks for one pixel, NaN for the whole source).
/// ```diff
/// src/image/resolve.rs
/// -let media_ratio = media_ratio.map(device_ratio);
/// ```
#[test]
fn a_device_pixel_ratio_that_is_not_finite_and_positive_reads_as_one() {
    for ratio in [0.0, f64::NAN, -2.0, f64::INFINITY] {
        let source = SizedSource::new("ratio", SOURCE);
        let load_log = Rc::clone(&source.load_log);
        let at = |source: SizedSource| {
            MediaQuery::new(
                MediaQueryData {
                    device_pixel_ratio: ratio,
                    ..MediaQueryData::default()
                },
                boxed(50.0, Image::new(source)),
            )
        };
        let mut t = Tester::mount_in(at(source.clone()), window(2.0));
        t.settle();
        for _ in 0..3 {
            t.replace_root(at(source.clone()));
            t.pump();
        }
        t.settle();
        assert_eq!(load_log.loads(), [(50, 38)], "a ratio of {ratio}");
        t.finish();
    }
}

/// A rebuild that changes the fit, `full_resolution`, or both at once asks for what the new view
/// says: the cover's step, or the whole source.
///
/// Red-check: compare the three in one `||` chain in `ImageResolver::apply` (the placement's
/// change stores no `full_resolution`, and the cover's step is asked).
/// ```diff
/// src/image/resolve.rs
/// -let placed = core.placement.replace(placement) != placement;
/// -let resolved = core.full_resolution.replace(full_resolution) != full_resolution;
/// -let rated = core.media_ratio.replace(media_ratio) != media_ratio;
/// +if core.placement.replace(placement) != placement
/// +    || core.full_resolution.replace(full_resolution) != full_resolution
/// +    || core.media_ratio.replace(media_ratio) != media_ratio
/// +{
/// +    Core::register_check(core);
/// +}
/// +let (placed, resolved, rated) = (false, false, false);
/// ```
/// Red-check: check again on a change of the placement alone (the other row asks nothing).
/// ```diff
/// src/image/resolve.rs
/// -if placed || resolved || rated {
/// +if placed || rated {
/// ```
/// Red-check: check again on a change of `full_resolution` alone (the other row asks nothing).
/// ```diff
/// src/image/resolve.rs
/// -if placed || resolved || rated {
/// +if resolved || rated {
/// ```
#[test]
fn a_rebuild_that_changes_the_placement_or_full_resolution_asks_again() {
    let cases: [Placed; 3] = [
        (
            "the fit",
            |source| Image::new(source).fit(BoxFit::Cover),
            (142, 107),
        ),
        (
            "full resolution",
            |source| Image::new(source).full_resolution(),
            SOURCE,
        ),
        (
            "both",
            |source| Image::new(source).fit(BoxFit::Cover).full_resolution(),
            SOURCE,
        ),
    ];
    for (case, image, asked_again) in cases {
        let source = SizedSource::new("rebuilt", SOURCE);
        let load_log = Rc::clone(&source.load_log);
        let mut t = Tester::mount_in(boxed(50.0, Image::new(source.clone())), window(2.0));
        t.settle();
        t.replace_root(boxed(50.0, image(source)));
        t.settle();
        assert_eq!(load_log.loads(), [(100, 75), asked_again], "{case}");
        t.finish();
    }
}

/// A memory image whose loads stay pending: it shows only what the cache already keeps.
#[derive(Debug)]
struct StalledMemory(MemoryImage);

impl ImageProvider for StalledMemory {
    fn resolve(&self) -> Result<PixelImage, ImageProviderError> {
        self.0.resolve()
    }

    fn resolve_async(&self, _services: &ImageServices, _request: &ImageRequest) -> Answer {
        Box::pin(std::future::pending())
    }

    fn cached(&self, services: &ImageServices, request: &ImageRequest) -> Option<DecodedImage> {
        self.0.cached(services, request)
    }

    fn cache_key(&self) -> Option<ImageCacheKey> {
        self.0.cache_key()
    }
}

/// A nine-slice of a source another `Image` left in the cache at 100 by 75 of its 400 by 300
/// shows those pixels as it mounts, sliced at its centre scaled to them, while the whole source
/// it asks for loads (ADR-0422 §6).
///
/// Red-check: slice the centre as given in `RenderImage::paint` (it lies outside the pixels and
/// nothing draws).
/// ```diff
/// /crates/flui-objects/src/image/render_image.rs
/// -self.placement_over(image.size()).paint(
/// +self.placement.paint(
/// ```
#[test]
fn a_nine_slice_of_a_source_cached_reduced_draws_at_its_scaled_centre() {
    let bytes = png(SOURCE.0, SOURCE.1);
    let mut t = Tester::mount_in(boxed(50.0, Image::memory(bytes.clone())), window(2.0));
    t.settle();
    assert_eq!(
        image_snapshot(&mut t).pixels,
        Some((100, 75)),
        "premise: the cache keeps the step"
    );

    let sliced = Image::new(StalledMemory(MemoryImage::new(bytes)))
        .center_slice(Rect::from_ltrb(100.0, 75.0, 300.0, 225.0));
    // Under a parent of another type, a new `Image` mounts and probes the cache.
    // Larger than the corners, so every slice draws.
    let room = Size::new(500.0, 400.0);
    t.replace_root(Constrain::tight(room).child(Constrain::tight(room).child(sliced)));
    assert_eq!(image_snapshot(&mut t).pixels, Some((100, 75)));
    let sources: Vec<Rect> = t
        .frame()
        .draw_list()
        .iter()
        .filter_map(|command| match &command.op {
            DrawOp::ImageRegion { region, .. } => Some(command.payload(*region).src),
            _ => None,
        })
        .collect();
    assert_eq!(sources.len(), 9, "{sources:#?}");
    assert_eq!(sources[4], Rect::from_ltrb(25.0, 18.75, 75.0, 56.25));
    t.finish();
}

/// A source the cache keeps at one pixel on an axis shows those pixels as a new image of it
/// mounts: the probe a mount makes asks for one pixel on each axis, which any decode covers.
///
/// Red-check: probe the cache for two pixels on an axis in `Core::subscribe` (the one-pixel entry
/// is not found, and the placeholder shows).
/// ```diff
/// src/image/resolve.rs
/// -let any = ImageRequest::new(|_| (1, 1));
/// +let any = ImageRequest::new(|_| (2, 1));
/// ```
#[test]
fn a_source_cached_at_one_pixel_shows_as_an_image_of_it_mounts() {
    let bytes = png(SOURCE.0, SOURCE.1);
    let mut t = Tester::mount_in(
        Constrain::tight(Size::ZERO).child(Image::memory(bytes.clone())),
        window(2.0),
    );
    t.settle();
    assert_eq!(
        image_snapshot(&mut t).pixels,
        Some((1, 1)),
        "premise: the cache keeps one pixel"
    );

    // Under a parent of another type, a new `Image` mounts and probes the cache.
    let room = Size::new(50.0, 50.0);
    t.replace_root(
        Constrain::tight(room).child(
            Constrain::tight(room).child(Image::new(StalledMemory(MemoryImage::new(bytes)))),
        ),
    );
    assert_eq!(image_snapshot(&mut t).pixels, Some((1, 1)));
    t.finish();
}

/// In a context with no post-frame queue, where no check can run after a frame, an image loads
/// its whole source as it mounts, with no layout, as every keyed image did before it decoded at
/// its layout's size, and warns once: a new source loads in full too, with no second warning. A
/// bare `BuildOwner` given only an async driver is such a context.
///
/// Red-check: return from `Core::subscribe` before `Core::load_unchecked` (nothing loads).
/// ```diff
/// src/image/resolve.rs
///  if this.post_frame.is_none() {
/// -Self::load_unchecked(this);
/// ```
/// Red-check: warn on each unchecked load (the new source warns again).
/// ```diff
/// src/image/resolve.rs
/// -if !this.warned_unchecked.replace(true) {
/// +if true {
/// ```
#[test]
fn without_a_post_frame_queue_an_image_loads_its_whole_source_as_it_mounts() {
    let scheduler = UpdateScheduler::new();
    let frame = OwnerFrame::try_new(&scheduler).expect("the scheduler has no live owner frame");
    let mut owner = BuildOwner::new();
    owner.set_async_driver(frame.async_driver());
    let source = SizedSource::new("unchecked", SOURCE);
    let load_log = Rc::clone(&source.load_log);
    let mut tree = ElementTree::new();
    let (root, mounted) = capture(|| {
        let root = tree.mount_root(&Image::new(source).boxed(), &mut owner.element_owner_mut());
        owner.schedule_build_for(root, 0, RebuildReason::InitialMount);
        owner.build_scope(&mut tree);
        root
    });
    assert_eq!(load_log.loads(), [SOURCE]);
    let warning = "no post-frame queue runs checks";
    assert_eq!(mounted.count_containing(warning), 1, "{mounted}");

    let another = SizedSource::new("unchecked again", SOURCE);
    let asked_again = Rc::clone(&another.load_log);
    let ((), changed) = capture(|| {
        tree.update(root, &Image::new(another), &mut owner.element_owner_mut());
        owner.schedule_build_for(root, 0, RebuildReason::InitialMount);
        owner.build_scope(&mut tree);
    });
    assert_eq!(asked_again.loads(), [SOURCE]);
    assert_eq!(
        changed.count_containing(warning),
        0,
        "warned once per state: {changed}"
    );
}

/// A load the async driver refuses, its UI runtime gone, ends as it is refused: the state counts
/// no load in flight, so the next build that loads asks again. A bare `BuildOwner` whose owner
/// frame has dropped refuses every spawn, and its post-frame queue refuses every check, so a
/// placement change loads the whole source at the next build.
///
/// Red-check: leave the record of a load whose future is dropped in place in `LoadEnd::drop`
/// (the load counts as in flight forever, and the later builds ask nothing).
/// ```diff
/// src/image/resolve.rs
/// -core.resolution.borrow_mut().end_load(self.ticket);
/// ```
#[test]
fn a_load_the_driver_refuses_is_not_counted_in_flight() {
    let scheduler = UpdateScheduler::new();
    let frame = OwnerFrame::try_new(&scheduler).expect("the scheduler has no live owner frame");
    let mut owner = BuildOwner::new();
    owner.set_async_driver(frame.async_driver());
    drop(frame);
    owner.set_post_frame_handle(PostFrameHandle::new(&UpdateScheduler::new()));
    let source = SizedSource::new("refused", SOURCE);
    let load_log = Rc::clone(&source.load_log);
    let mut tree = ElementTree::new();
    let root = tree.mount_root(
        &Image::new(source.clone()).boxed(),
        &mut owner.element_owner_mut(),
    );
    owner.schedule_build_for(root, 0, RebuildReason::InitialMount);
    owner.build_scope(&mut tree);
    for fit in [BoxFit::Cover, BoxFit::Fill, BoxFit::Contain] {
        tree.update(
            root,
            &Image::new(source.clone()).fit(fit),
            &mut owner.element_owner_mut(),
        );
        owner.schedule_build_for(root, 0, RebuildReason::InitialMount);
        owner.build_scope(&mut tree);
    }
    assert_eq!(
        load_log.loads(),
        [SOURCE, SOURCE],
        "each build after a refused check asks again"
    );
}

/// `image` laid out at exactly `width` by `height` logical pixels, filling it.
fn filled(width: f64, height: f64, image: Image) -> Constrain {
    Constrain::tight(Size::new(width, height)).child(image.fit(BoxFit::Fill))
}

/// A `Fill` box that grows wider and shorter than the pixels shown asks once for the width it
/// needs and the height it holds, and shows that answer: at 50 by 50 it holds 100 by 107, and at
/// 100 by 25 it needs 200 by 54, wider and shorter than the pixels shown. Both a
/// provider that answers exactly what it is asked and the memory image through the runtime's
/// cache load once more and no more, frame after frame.
///
/// Red-check: ask for the layout's need alone in `DisplaySize::request` (the answer of 200 by 54
/// does not cover the 107 rows shown and is not shown).
/// ```diff
/// src/image/display_size.rs
/// -(need.0.max(held.pixels.0), need.1.max(held.pixels.1))
/// +need
/// ```
#[test]
fn a_fill_box_grown_wider_and_shorter_loads_once_and_shows_both_axes() {
    let source = SizedSource::new("fill", SOURCE);
    let load_log = Rc::clone(&source.load_log);
    grow_fill_wider_and_shorter(
        "answered as asked",
        || Image::new(source.clone()),
        &load_log,
    );

    let memory = CountedMemory {
        inner: MemoryImage::new(png(SOURCE.0, SOURCE.1)),
        load_log: Rc::default(),
    };
    let load_log = Rc::clone(&memory.load_log);
    grow_fill_wider_and_shorter(
        "through the cache",
        || Image::new(memory.clone()),
        &load_log,
    );
}

/// Mounts `image` filling 50 by 50, then 100 by 25 for several frames, and checks that `load_log`
/// saw one load for each.
fn grow_fill_wider_and_shorter(case: &str, image: impl Fn() -> Image, load_log: &LoadLog) {
    let mut t = Tester::mount_in(filled(50.0, 50.0, image()), window(2.0));
    t.settle();
    assert_eq!(load_log.loads(), [(100, 107)], "{case}: premise");

    t.replace_root(filled(100.0, 25.0, image()));
    t.settle();
    for _ in 0..3 {
        t.replace_root(filled(100.0, 25.0, image()));
        t.pump();
    }
    t.settle();
    assert_eq!(
        load_log.loads(),
        [(100, 107), (200, 107)],
        "{case}: one load, for the width needed and the height held"
    );
    assert_eq!(image_snapshot(&mut t).pixels, Some((200, 107)), "{case}");
    t.finish();
}

/// Upgrades that fail at sizes neither of which covers the other are each asked once: a `Fill`
/// image of 50 by 50 holding 100 by 107 grows to 150 by 50 (it asks 337 by 107) and to 50 by 150
/// (100 by 300) in turn, and each failure is kept beside the other.
///
/// Red-check: keep only the last refused size in `RefusedSizes::record` (each turn asks again).
/// ```diff
/// src/image/resolve.rs
/// -self.0.retain(|&kept| !covers(size, kept));
/// +self.0.clear();
/// ```
#[test]
fn failures_at_sizes_that_do_not_cover_each_other_are_each_asked_once() {
    let source = SizedSource::new("alternating", SOURCE);
    source.fails_from.set(1);
    let load_log = Rc::clone(&source.load_log);
    let image = || Image::new(source.clone());
    let mut t = Tester::mount_in(filled(50.0, 50.0, image()), window(2.0));
    t.settle();
    for _ in 0..3 {
        t.replace_root(filled(150.0, 50.0, image()));
        t.settle();
        t.replace_root(filled(50.0, 150.0, image()));
        t.settle();
    }
    assert_eq!(load_log.loads(), [(100, 107), (337, 107), (100, 300)]);
    assert_eq!(
        image_snapshot(&mut t).pixels,
        Some((100, 107)),
        "the pixels held stay"
    );
    t.finish();
}

/// A provider whose `cached` panics as its key changes has the panic raised from the update and
/// loads nothing of that source afterwards (ADR-0422 §5). A tree whose update is not contained
/// keeps the state the panic left: a bare `BuildOwner` with a post-frame queue that refuses
/// every check, where the build after a placement change loads in its place.
///
/// Red-check: leave the caught panic unrecorded in `Core::subscribe` (the build after the
/// placement change loads the whole source).
/// ```diff
/// src/image/resolve.rs
/// -let _current = this.resolution.borrow_mut().fail(generation, None);
/// ```
#[test]
fn a_provider_whose_cached_panics_loads_nothing_of_that_source() {
    let scheduler = UpdateScheduler::new();
    let frame = OwnerFrame::try_new(&scheduler).expect("the scheduler has no live owner frame");
    let mut owner = BuildOwner::new();
    owner.set_async_driver(frame.async_driver());
    owner.set_post_frame_handle(PostFrameHandle::new(&UpdateScheduler::new()));
    let first = SizedSource::new("before", SOURCE);
    let mut tree = ElementTree::new();
    let root = tree.mount_root(&Image::new(first).boxed(), &mut owner.element_owner_mut());
    owner.schedule_build_for(root, 0, RebuildReason::InitialMount);
    owner.build_scope(&mut tree);

    let source = SizedSource::new("cache fails", SOURCE);
    source.cached_panics.set(true);
    let load_log = Rc::clone(&source.load_log);
    let raised = catch(|| {
        tree.update(
            root,
            &Image::new(source.clone()),
            &mut owner.element_owner_mut(),
        );
    })
    .expect_err("the provider's panic is raised");
    assert!(
        raised
            .text()
            .is_some_and(|text| text.contains("cache fails")),
        "raised {raised:?}"
    );
    for fit in [BoxFit::Cover, BoxFit::Fill, BoxFit::Contain] {
        tree.update(
            root,
            &Image::new(source.clone()).fit(fit),
            &mut owner.element_owner_mut(),
        );
        owner.schedule_build_for(root, 0, RebuildReason::InitialMount);
        owner.build_scope(&mut tree);
    }
    assert_eq!(load_log.loads(), [], "nothing of the source is loaded");
}

/// A provider that records, at each load, whether the render tree was free: a load started inside
/// a layout finds it checked out.
#[derive(Debug, Clone)]
struct TreeFreeAtLoad {
    inner: SizedSource,
    pipeline: PipelineCell,
    free: Rc<RefCell<Vec<bool>>>,
}

impl ImageProvider for TreeFreeAtLoad {
    fn resolve(&self) -> Result<PixelImage, ImageProviderError> {
        self.inner.resolve()
    }

    fn resolve_async(&self, services: &ImageServices, request: &ImageRequest) -> Answer {
        self.free.borrow_mut().push(self.pipeline.is_free());
        self.inner.resolve_async(services, request)
    }

    fn cache_key(&self) -> Option<ImageCacheKey> {
        self.inner.cache_key()
    }
}

/// Where the post-frame queue refuses the check a layout registers, the whole source loads at
/// the next build and not inside the layout that asked: a provider's code does not run in
/// `perform_layout`. The window's build owner is given a queue that refuses every
/// registration, as a retired UI runtime's does, before the image mounts. A new source, whose
/// check the queue refuses too, loads at the build that brings it.
///
/// Red-check: load the whole source at once in `Core::register_check` when the queue refuses
/// (the load runs inside the layout, with the render tree checked out).
/// ```diff
/// src/image/resolve.rs
/// -this.load_at_build.set(true);
/// +Self::load_unchecked(this);
/// ```
/// Red-check: keep the check marked registered after a refusal in `Core::register_check` (the
/// new source never loads).
/// ```diff
/// src/image/resolve.rs
///  if registered.is_err() {
/// -this.check_registered.set(false);
/// ```
#[test]
fn a_refused_check_loads_the_whole_source_at_the_next_build_not_in_layout() {
    let mut t = Tester::mount(Constrain::tight(Size::new(50.0, 50.0)));
    t.platform().with_build_owner(|owner| {
        owner.set_post_frame_handle(PostFrameHandle::new(&UpdateScheduler::new()));
    });
    let source = TreeFreeAtLoad {
        inner: SizedSource::new("refused", SOURCE),
        pipeline: t.platform().pipeline_owner(),
        free: Rc::default(),
    };
    let load_log = Rc::clone(&source.inner.load_log);
    t.replace_root(boxed(50.0, Image::new(source.clone())));
    assert_eq!(
        load_log.loads(),
        [],
        "the layout's refused check loads nothing in the layout"
    );

    t.replace_root(boxed(50.0, Image::new(source.clone())));
    assert_eq!(
        load_log.loads(),
        [SOURCE],
        "the next build loads the whole source"
    );
    assert_eq!(*source.free.borrow(), [true], "outside the layout");

    let another = TreeFreeAtLoad {
        inner: SizedSource::new("refused again", SOURCE),
        pipeline: t.platform().pipeline_owner(),
        free: Rc::clone(&source.free),
    };
    let asked_again = Rc::clone(&another.inner.load_log);
    t.replace_root(boxed(50.0, Image::new(another)));
    assert_eq!(
        asked_again.loads(),
        [SOURCE],
        "a new source, whose check the queue refuses too, loads at the build that brings it"
    );
    assert_eq!(*source.free.borrow(), [true, true], "outside the layout");
    t.finish();
}

/// A provider with no cache key, resolved inline on every build, never loads, even where the
/// post-frame queue refuses the check each placement change registers and the next build would
/// load a keyed source in its place.
///
/// Red-check: load in `Core::load_due` whether or not a key subscribes (the build after a
/// refused check asks the provider for the whole source).
/// ```diff
/// src/image/resolve.rs
/// -if !subscribed {
/// +if false {
/// ```
#[test]
fn a_provider_without_a_key_never_loads() {
    let mut t = Tester::mount(Constrain::tight(Size::new(50.0, 50.0)));
    t.platform().with_build_owner(|owner| {
        owner.set_post_frame_handle(PostFrameHandle::new(&UpdateScheduler::new()));
    });
    let source = Keyless(SizedSource::new("keyless", SOURCE));
    let load_log = Rc::clone(&source.0.load_log);
    for fit in [
        BoxFit::Contain,
        BoxFit::Cover,
        BoxFit::Fill,
        BoxFit::Contain,
    ] {
        t.replace_root(boxed(50.0, Image::new(source.clone()).fit(fit)));
    }
    assert_eq!(load_log.loads(), []);
    t.finish();
}

/// A [`SizedSource`] with no cache key: it resolves inline, and counts any load asked of it.
#[derive(Debug, Clone)]
struct Keyless(SizedSource);

impl ImageProvider for Keyless {
    fn resolve(&self) -> Result<PixelImage, ImageProviderError> {
        Ok(PixelImage::from_rgba8(1, 1, vec![0, 0, 255, 255]))
    }

    fn resolve_async(&self, services: &ImageServices, request: &ImageRequest) -> Answer {
        self.0.resolve_async(services, request)
    }
}
