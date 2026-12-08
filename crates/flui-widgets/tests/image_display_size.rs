//! An `Image` decodes its source at the size its layout shows (ADR-0422): the pixels the box
//! draws at the device pixel ratio, one step of `2^(-1/4)` at most above them on each axis, laid
//! out and answering intrinsics as the full decode does. A layout that grows past the step loads
//! once more, one that shrinks loads nothing, and a failed or short answer is not asked again.

use std::cell::{Cell, RefCell};
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use std::sync::Arc;

use flui_assets::{EncodedImage, ImageCache, ImageSource};
use flui_foundation::geometry::{DevicePixelRatio, Rect, Size};
use flui_objects::RenderImage;
use flui_painting::paint::{DecodedImage, Image as PixelImage, ImageRequest};
use flui_painting::{Alignment, BoxFit, ImagePlacement};
use flui_rendering::constraints::BoxConstraints;
use flui_rendering::testing::{BoxQueryRun, Probe, RenderTester, box_node};
use flui_testing::fixture::Constrain;
use flui_testing::scenario::{Headless, Observed, TestWindow, Tester, WindowSpec};
use flui_view::environment::{MediaQuery, MediaQueryData};
use flui_widgets::{
    Image, ImageCacheKey, ImageProvider, ImageProviderError, ImageServices, MemoryImage,
};

/// What a provider's load answers.
type Answer =
    Pin<Box<dyn Future<Output = Result<DecodedImage, ImageProviderError>> + Send + 'static>>;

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
struct Shown {
    pixels: Option<(u32, u32)>,
    source: Size,
    size: Size,
}

fn shown(t: &mut Tester<Headless<Observed>>) -> Shown {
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
    Shown {
        pixels,
        source,
        size: geometry.size.expect("the image is laid out"),
    }
}

/// The requests a provider was asked to load, each as the size it keeps of [`SOURCE`], and the
/// image cache it was handed.
#[derive(Debug, Default)]
struct Asked {
    loads: RefCell<Vec<(u32, u32)>>,
    cache: RefCell<Option<Arc<ImageCache>>>,
}

impl Asked {
    fn loads(&self) -> Vec<(u32, u32)> {
        self.loads.borrow().clone()
    }
}

/// An `Image::memory` provider whose loads are counted.
#[derive(Debug, Clone)]
struct CountedMemory {
    inner: MemoryImage,
    asked: Rc<Asked>,
}

impl ImageProvider for CountedMemory {
    fn resolve(&self) -> Result<PixelImage, ImageProviderError> {
        self.inner.resolve()
    }

    fn resolve_async(&self, services: &ImageServices, request: &ImageRequest) -> Answer {
        self.asked
            .loads
            .borrow_mut()
            .push(request.decode_size(SOURCE));
        self.asked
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

/// A source of `source` pixels that answers each load at once with pixels of the size it asks
/// for, or, from the indexes `fails_from` and `short_from` name, with a failure or a size of
/// their own.
#[derive(Debug, Clone)]
struct SizedSource {
    key: &'static str,
    source: (u32, u32),
    asked: Rc<Asked>,
    /// The index of the first load that fails, and of every one after it.
    fails_from: Rc<Cell<usize>>,
    /// The loads that answer a size of their own in place of the one asked.
    short_from: Rc<Cell<Option<Short>>>,
}

/// Loads from index `from` on answer `size`, whatever they asked for.
#[derive(Debug, Clone, Copy)]
struct Short {
    from: usize,
    size: (u32, u32),
}

impl SizedSource {
    fn new(key: &'static str, source: (u32, u32)) -> Self {
        Self {
            key,
            source,
            asked: Rc::default(),
            fails_from: Rc::new(Cell::new(usize::MAX)),
            short_from: Rc::new(Cell::new(None)),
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
        let index = self.asked.loads.borrow().len();
        let mut size = request.decode_size(self.source);
        self.asked.loads.borrow_mut().push(size);
        if index >= self.fails_from.get() {
            return Box::pin(std::future::ready(Err(
                ImageProviderError::AssetLoadFailed {
                    reason: "offline".to_owned(),
                },
            )));
        }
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
        Box::pin(std::future::ready(Ok(DecodedImage {
            pixels,
            source_size: self.source,
        })))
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
/// source); lay `RenderImage` out by its pixels (the intrinsics shrink to 100 by 75).
#[test]
fn a_large_memory_image_in_a_small_box_keeps_the_step_and_lays_out_as_its_source() {
    let bytes = png(SOURCE.0, SOURCE.1);
    let provider = CountedMemory {
        inner: MemoryImage::new(bytes.clone()),
        asked: Rc::default(),
    };
    let asked = Rc::clone(&provider.asked);
    let mut t = Tester::mount_in(boxed(50.0, Image::new(provider)), window(2.0));
    t.settle();

    assert_eq!(
        shown(&mut t),
        Shown {
            pixels: Some((100, 75)),
            source: Size::new(400.0, 300.0),
            size: Size::new(50.0, 50.0),
        }
    );
    assert_eq!(
        asked.loads(),
        [(100, 75)],
        "one load, after the first layout"
    );

    let cache = asked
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
/// `Cover` draws 133.3 by 100 (142 by 107), `Fill` 100 by 100 (100 by 107), alignment and a
/// repeat change nothing, and `BoxFit::None`, a nine-slice and `full_resolution` keep the source.
///
/// Red-check: size the request by the box, not the fit's scale (`Cover` keeps 100 by 100); drop
/// `full_resolution` from `DisplaySize::of` (its row keeps 100 by 75).
#[test]
fn each_placement_asks_for_the_pixels_it_draws() {
    let contain = Image::new;
    let cases: [Placed; 8] = [
        ("contain", contain, (100, 75)),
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
        let asked = Rc::clone(&source.asked);
        let mut t = Tester::mount_in(boxed(50.0, image(source)), window(2.0));
        t.settle();
        assert_eq!(asked.loads(), [kept], "{case}: asked once");
        assert_eq!(shown(&mut t).pixels, Some(kept), "{case}: shown");
        t.finish();
    }
}

/// A box that grows past the step shown loads once, for the step the new box draws, and keeps
/// showing the pixels it has until that answer; a growth within the step loads nothing.
///
/// Red-check: clear the frame when a load starts in `Core::load` (the grown box shows the
/// placeholder); compare the box with the pixels held in `Resolution::due` instead of the step
/// (the growth within the step loads again).
#[test]
fn growing_past_a_step_loads_once_and_keeps_the_old_pixels_until_the_answer() {
    let source = SizedSource::new("growing", SOURCE);
    let asked = Rc::clone(&source.asked);
    let mut t = Tester::mount_in(boxed(50.0, Image::new(source.clone())), window(2.0));
    t.settle();
    assert_eq!(asked.loads(), [(100, 75)]);

    t.replace_root(boxed(150.0, Image::new(source.clone())));
    let grown = shown(&mut t);
    assert_eq!(grown.size, Size::new(150.0, 150.0));
    assert_eq!(
        grown.pixels,
        Some((100, 75)),
        "the frame the box grew in shows the pixels held"
    );
    t.settle();
    assert_eq!(
        asked.loads(),
        [(100, 75), (337, 253)],
        "one load for the step a box of 150 draws (300 by 225)"
    );
    assert_eq!(shown(&mut t).pixels, Some((337, 253)));

    t.replace_root(boxed(160.0, Image::new(source)));
    t.settle();
    assert_eq!(
        asked.loads().len(),
        2,
        "a box of 160 draws 320 by 240, inside the step held"
    );
    t.finish();
}

/// A box that shrinks loads nothing and keeps the pixels it shows.
///
/// Red-check: load whenever the step needed differs from the one held in `Resolution::due`.
#[test]
fn shrinking_loads_nothing() {
    let source = SizedSource::new("shrinking", SOURCE);
    let asked = Rc::clone(&source.asked);
    let mut t = Tester::mount_in(boxed(150.0, Image::new(source.clone())), window(2.0));
    t.settle();
    assert_eq!(asked.loads(), [(337, 253)]);

    t.replace_root(boxed(50.0, Image::new(source)));
    t.settle();
    assert_eq!(asked.loads().len(), 1);
    assert_eq!(
        shown(&mut t),
        Shown {
            pixels: Some((337, 253)),
            source: Size::new(400.0, 300.0),
            size: Size::new(50.0, 50.0),
        }
    );
    t.finish();
}

/// A failed upgrade keeps the pixels shown and is not asked again on later frames or layouts
/// within its step; a new source is asked again.
///
/// Red-check: leave the failure unrecorded in `Resolution::fail` (every layout loads again);
/// clear the frame on a failed answer (the placeholder shows).
#[test]
fn a_failed_upgrade_keeps_the_pixels_and_is_not_asked_again() {
    let source = SizedSource::new("offline", SOURCE);
    source.fails_from.set(1);
    let asked = Rc::clone(&source.asked);
    let mut t = Tester::mount_in(boxed(50.0, Image::new(source.clone())), window(2.0));
    t.settle();

    t.replace_root(boxed(150.0, Image::new(source.clone())));
    t.settle();
    assert_eq!(asked.loads(), [(100, 75), (337, 253)]);
    assert_eq!(
        shown(&mut t).pixels,
        Some((100, 75)),
        "the pixels held stay"
    );

    for side in [151.0, 152.0, 150.0] {
        t.replace_root(boxed(side, Image::new(source.clone())));
        t.pump();
    }
    t.settle();
    assert_eq!(asked.loads().len(), 2, "the failed step is not asked again");

    let another = SizedSource::new("online", SOURCE);
    let asked_again = Rc::clone(&another.asked);
    t.replace_root(boxed(150.0, Image::new(another)));
    t.settle();
    assert_eq!(asked_again.loads(), [(337, 253)], "a new source is asked");
    assert_eq!(shown(&mut t).pixels, Some((337, 253)));
    t.finish();
}

/// An answer smaller than the pixels shown of its source does not replace them, and the step it
/// did not cover is not asked again.
///
/// Red-check: publish every answer of the current generation in `Resolution::publish`.
#[test]
fn an_answer_smaller_than_the_pixels_shown_does_not_replace_them() {
    let source = SizedSource::new("short", SOURCE);
    source.short_from.set(Some(Short {
        from: 1,
        size: (50, 37),
    }));
    let asked = Rc::clone(&source.asked);
    let mut t = Tester::mount_in(boxed(50.0, Image::new(source.clone())), window(2.0));
    t.settle();

    t.replace_root(boxed(150.0, Image::new(source.clone())));
    t.settle();
    assert_eq!(asked.loads(), [(100, 75), (337, 253)]);
    assert_eq!(shown(&mut t).pixels, Some((100, 75)));

    t.replace_root(boxed(151.0, Image::new(source)));
    t.settle();
    assert_eq!(
        asked.loads().len(),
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
#[test]
fn a_gapless_source_change_shows_the_new_sources_first_answer() {
    let old = SizedSource::new("old", SOURCE);
    let mut t = Tester::mount_in(
        boxed(50.0, Image::new(old).gapless_playback(true)),
        window(2.0),
    );
    t.settle();
    assert_eq!(shown(&mut t).pixels, Some((100, 75)));

    let new = SizedSource::new("new", (20, 10));
    t.replace_root(boxed(50.0, Image::new(new).gapless_playback(true)));
    assert_eq!(
        shown(&mut t).pixels,
        Some((100, 75)),
        "the old pixels hold while the new source loads"
    );
    t.settle();
    assert_eq!(
        shown(&mut t),
        Shown {
            pixels: Some((20, 10)),
            source: Size::new(20.0, 10.0),
            size: Size::new(50.0, 50.0),
        }
    );
    t.finish();
}

/// A move to a device pixel ratio that draws more pixels rebuilds the image and loads the step
/// it draws there; a ratio change is a `MediaQuery` the image reads, so the case varies a
/// `MediaQuery` above it.
///
/// Red-check: read the ratio once in `create_state` (the move to 2 loads nothing).
#[test]
fn a_device_pixel_ratio_change_asks_again() {
    let source = SizedSource::new("ratio", SOURCE);
    let asked = Rc::clone(&source.asked);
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
    assert_eq!(asked.loads(), [(50, 38)]);

    t.replace_root(at(2.0, source));
    t.settle();
    assert_eq!(asked.loads(), [(50, 38), (100, 75)]);
    assert_eq!(shown(&mut t).pixels, Some((100, 75)));
    t.finish();
}
