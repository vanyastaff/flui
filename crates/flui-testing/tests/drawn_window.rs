//! A window mounted with a renderer (ADR-0406 §5): what the renderer is handed, the image a
//! capture holds of it, and a recomputation of it.

use std::cell::{Cell, RefCell};
use std::fmt::Write as _;
use std::num::NonZeroU32;
use std::rc::Rc;

use flui_foundation::RasterCounters;
use flui_foundation::geometry::Rect;
use flui_layer::DamageRegion;
use flui_layer::TextureRegistration;
use flui_painting::DrawOp;
use flui_painting::paint::{Image, TextureId};
use flui_painting::styling::Color;
use flui_testing::frame::{
    CapturedRenderer, DrawList, Present, RasterAdapter, RasterImage, RasterizeError, Seam,
    WindowFrame,
};
use flui_testing::scenario::{TestError, TestWindow, Tester, WindowSpec};
use flui_view::prelude::*;
use flui_widgets::{ColoredBox, Column, SizedBox, Texture};

/// What is wrong with the renderers of a [`Screen`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Fault {
    None,
    /// A frame over an image kept leaves it as it was.
    KeepsFirst,
    /// Every chunk is recorded twice, and drawn as it was.
    RecordsTwice,
    /// Every colour is lowered to another, so it is recorded so and drawn so.
    Lowers,
    /// Every colour is recorded as it is and drawn as another.
    Shades,
    /// A frame is drawn, and what was recorded for it is refused.
    Forgets,
    /// A frame is refused, after half of it is drawn.
    Refuses,
}

/// The renderers opened for one window, and what each was asked.
#[derive(Clone)]
struct Screen {
    fault: Rc<Cell<Fault>>,
    /// The damage of every frame, a list a renderer, in the order they were opened.
    frames: Rc<RefCell<Vec<Vec<DamageRegion>>>>,
}

impl Screen {
    fn new() -> Self {
        Self {
            fault: Rc::new(Cell::new(Fault::None)),
            frames: Rc::default(),
        }
    }

    /// `view` mounted in a window of 100 by 80 drawn by this screen's renderers.
    fn mount(&self, view: impl IntoView) -> Tester {
        let screen = self.clone();
        let window = TestWindow::new(WindowSpec::new(100, 80)).drawn_by(move |size| {
            let mut frames = screen.frames.borrow_mut();
            frames.push(Vec::new());
            Ok(Box::new(Rectangles {
                place: frames.len() - 1,
                screen: screen.clone(),
                size,
                rgba: vec![0; (size.0 * size.1 * 4) as usize],
                textures: Vec::new(),
                recorded: String::new(),
            }))
        });
        Tester::mount_in(view, window)
    }
}

/// A renderer of the rectangles and external textures of a scene: a texture is filled with the
/// colour of its first pixel. It writes no pixel outside the damage it is handed.
struct Rectangles {
    place: usize,
    screen: Screen,
    size: (u32, u32),
    rgba: Vec<u8>,
    textures: Vec<(TextureId, [u8; 4])>,
    /// A line a box the last frame drew any of.
    recorded: String,
}

impl Rectangles {
    /// Fills `place` where it is damaged, and answers whether any of it was.
    fn fill(&mut self, damage: DamageRegion, place: Rect, pixel: [u8; 4]) -> bool {
        let mut filled = false;
        let whole = |edge: f64, most: u32| edge.clamp(0.0, f64::from(most)).round() as u32;
        for y in whole(place.top(), self.size.1)..whole(place.bottom(), self.size.1) {
            for x in whole(place.left(), self.size.0)..whole(place.right(), self.size.0) {
                let damaged = match damage {
                    DamageRegion::Unchanged => false,
                    DamageRegion::Region(region) => region.rects().iter().any(|rect| {
                        (rect.left()..rect.right()).contains(&x)
                            && (rect.top()..rect.bottom()).contains(&y)
                    }),
                    DamageRegion::Full(_) => true,
                };
                if damaged {
                    let at = ((y * self.size.0 + x) * 4) as usize;
                    self.rgba[at..at + 4].copy_from_slice(&pixel);
                    filled = true;
                }
            }
        }
        filled
    }
}

impl Present for Rectangles {
    fn adapter(&self) -> RasterAdapter<'_> {
        RasterAdapter::new("rectangles", "1", "memory")
    }

    fn present(&mut self, frame: WindowFrame<'_>) -> Result<RasterCounters, RasterizeError> {
        let frames = {
            let mut frames = self.screen.frames.borrow_mut();
            frames[self.place].push(frame.damage);
            frames[self.place].len()
        };
        let fault = self.screen.fault.get();
        for (id, image) in &frame.textures.frames {
            let content = image.content();
            let pixels = content.pixel_bytes().expect("a fed frame is pixels");
            let first = [pixels[0], pixels[1], pixels[2], pixels[3]];
            self.textures.retain(|(held, _)| held != id);
            self.textures.push((*id, first));
        }
        if fault == Fault::KeepsFirst && frames > 1 {
            return Ok(RasterCounters::default());
        }
        let surface = Rect::from_ltrb(0.0, 0.0, f64::from(self.size.0), f64::from(self.size.1));
        self.fill(frame.damage, surface, [255; 4]);
        if fault == Fault::Refuses {
            return Err("the device\nwas lost".into());
        }
        self.recorded.clear();
        let mut counters = RasterCounters::default();
        for command in &DrawList::of_scene(Some(frame.version), |_| true) {
            let drawn = match &command.op {
                DrawOp::Rect { rect, paint } => Some((*rect, bytes(paint.color))),
                DrawOp::Texture {
                    texture_id,
                    placement,
                } => {
                    let held = self.textures.iter().find(|(id, _)| id == texture_id);
                    held.map(|(_, first)| (command.payload(*placement).dst, *first))
                }
                _ => None,
            };
            if let Some((rect, pixel)) = drawn {
                let place = command.transform.transform_rect(&rect);
                let recorded = other_if(fault == Fault::Lowers, pixel);
                let shaded = other_if(fault == Fault::Shades, recorded);
                if self.fill(frame.damage, place, shaded) {
                    writeln!(self.recorded, "{place:?} {recorded:?}")?;
                }
                counters.chunks_recorded += 1;
            }
        }
        if fault == Fault::RecordsTwice {
            counters.chunks_recorded *= 2;
        }
        Ok(counters)
    }

    fn present_recorded(&mut self, frame: WindowFrame<'_>) -> Result<String, RasterizeError> {
        self.present(frame)?;
        if self.screen.fault.get() == Fault::Forgets {
            return Err("the record was lost".into());
        }
        Ok(self.recorded.clone())
    }

    fn kept(&self) -> Result<RasterImage, RasterizeError> {
        let (width, height) = self.size;
        Ok(RasterImage::try_new(width, height, self.rgba.clone()).expect("the bytes of its size"))
    }
}

/// `pixel`, or another colour.
fn other_if(is_other: bool, [red, green, blue, alpha]: [u8; 4]) -> [u8; 4] {
    if is_other {
        [red, !green, blue, alpha]
    } else {
        [red, green, blue, alpha]
    }
}

fn bytes(color: Color) -> [u8; 4] {
    color.to_rgba8()
}

const RED: Color = Color::rgb(200, 10, 10);
const BLUE: Color = Color::rgb(10, 10, 200);

/// A box of 20 by 10 in `first` over one in `second`.
fn boxes(first: Color, second: Color) -> Column<(SizedBox, SizedBox)> {
    let of = |color| SizedBox::new(20.0, 10.0).child(ColoredBox::new(color));
    Column::new((of(first), of(second)))
}

/// A window with a renderer is drawn by the damage of each frame, and the image kept over them
/// is the scene drawn whole, which the recomputation says at `Pixels`.
///
/// Fails if a frame over an image kept is handed full damage, if the damage misses a box that
/// changed, or if the recomputation compares the kept image with itself.
#[test]
fn a_window_s_kept_image_is_its_scene_drawn_whole() {
    let screen = Screen::new();
    let mut t = screen.mount(boxes(RED, RED));
    t.replace_root(boxes(RED, BLUE));
    drop(t.settle());

    {
        let frames = screen.frames.borrow();
        let [window] = frames.as_slice() else {
            panic!("one renderer draws the window: {frames:?}");
        };
        assert!(matches!(window[0], DamageRegion::Full(_)), "{window:?}");
        let last = window.last().expect("a frame of the new root");
        let DamageRegion::Region(region) = last else {
            panic!("the box that changed is all of the damage: {last:?}");
        };
        assert!(region.area() < 100 * 80 / 4, "{region:?}");
    }

    let report = t.frame().report().raster;
    assert_eq!(
        report.map(|counters| counters.chunks_recorded),
        Some(2),
        "the frame's report carries what its renderer did"
    );
    assert_eq!(
        t.frame().capture().taken_on().renderer,
        CapturedRenderer::Drew("rectangles, 1, memory".to_owned())
    );

    let opened = screen.frames.borrow().len();
    let recomputed = t.recompute();
    assert_eq!(recomputed.held.last(), Some(&Seam::Pixels));
    assert_eq!(
        screen.frames.borrow().len(),
        opened + 1,
        "the frame computed whole is drawn by a renderer opened for it"
    );
}

/// A renderer that leaves its first image as it was is the one defect of the frame: the
/// recomputation blames `Pixels` alone, at the first row of device pixels that differs.
///
/// Fails if the kept image is read from the scene, or if the divergence is not at the row the
/// box stands at.
#[test]
fn an_image_kept_past_its_scene_is_named_at_the_pixels() {
    let screen = Screen::new();
    let mut t = screen.mount(boxes(RED, RED));
    screen.fault.set(Fault::KeepsFirst);
    t.replace_root(boxes(RED, BLUE));

    let error = t.try_recompute();
    let Err(TestError::Stale { divergences, .. }) = &error else {
        panic!("the recomputation answered {error:?}");
    };
    let [parted] = divergences.blamed.as_slice() else {
        panic!("one seam is blamed, not {divergences:?}");
    };
    assert_eq!(parted.seam, Seam::Pixels, "{parted}");
    assert!(
        parted.ours.starts_with("  row 10: ") && parted.theirs.starts_with("  row 10: "),
        "the second box starts at row 10: {parted}"
    );
}

/// A frame the renderer refuses leaves the capture without an image and its header with the
/// reason in one line, a recomputation answers the refusal, and the next frame is drawn whole by
/// a renderer opened anew.
///
/// Fails if a refusal passes as an image, if it is dropped from the header, or if a frame is
/// drawn over what a refused one left.
#[test]
fn a_refused_frame_leaves_no_image_and_the_next_is_drawn_whole() {
    let screen = Screen::new();
    let mut t = screen.mount(boxes(RED, RED));
    screen.fault.set(Fault::Refuses);
    t.replace_root(boxes(RED, BLUE));
    drop(t.settle());

    let capture = t.frame().capture();
    assert_eq!(capture.record(Seam::Pixels), None);
    assert_eq!(
        capture.taken_on().renderer,
        CapturedRenderer::Refused("the device was lost".to_owned())
    );
    let refused = t.try_recompute();
    let Err(TestError::NotDrawn { reason, .. }) = &refused else {
        panic!("the recomputation answered {refused:?}");
    };
    assert_eq!(reason, "the device was lost");
    drop(refused);

    screen.fault.set(Fault::None);
    let opened = screen.frames.borrow().len();
    t.replace_root(boxes(BLUE, BLUE));
    drop(t.settle());
    {
        let frames = screen.frames.borrow();
        assert_eq!(frames.len(), opened + 1);
        assert!(matches!(frames[opened][0], DamageRegion::Full(_)));
    }
    assert_eq!(t.recompute().held.last(), Some(&Seam::Pixels));
}

/// The report of a move of the clock counts what the renderer did over the frames of that move,
/// as its other sections count theirs: a move that draws nothing has no raster section, and one
/// of two frames has the work of both.
///
/// Fails if the section holds the last frame alone, or keeps an earlier move's.
#[test]
fn a_report_s_raster_section_covers_the_frames_of_its_move() {
    let screen = Screen::new();
    let mut t = screen.mount(boxes(RED, RED));
    let drawn = |t: &mut Tester| {
        let frame = t.frame();
        let report = frame.report();
        (
            report.pipeline.frames_produced,
            report.raster.map(|counters| counters.chunks_recorded),
        )
    };
    t.replace_root(boxes(RED, BLUE));
    assert_eq!(drawn(&mut t), (1, Some(2)), "a frame of two boxes");
    t.pump();
    assert_eq!(drawn(&mut t), (0, None), "a frame with nothing to draw");
    t.resize(110, 90, NonZeroU32::new(2).expect("two frames"));
    assert_eq!(drawn(&mut t), (2, Some(4)), "two frames of two boxes");
}

/// A renderer that records a chunk again for nothing moves the raster keys a baseline holds and
/// no other: the frame's own work reads as it did, so a failed hold names the raster side.
///
/// Fails if the counters of a window with a renderer leave out what the renderer did.
#[test]
fn a_chunk_recorded_twice_moves_only_the_raster_keys() {
    let counters = |fault| {
        let screen = Screen::new();
        let mut t = screen.mount(boxes(RED, RED));
        screen.fault.set(fault);
        t.replace_root(boxes(RED, BLUE));
        t.frame().report().counters()
    };
    let (held, moved) = (counters(Fault::None), counters(Fault::RecordsTwice));
    assert_eq!(held.len(), moved.len());
    let moved: Vec<_> = held
        .into_iter()
        .zip(moved)
        .filter(|(held, moved)| held != moved)
        .collect();
    assert_eq!(moved, [(("chunks_recorded", 2), ("chunks_recorded", 4))]);
}

/// A window of another size is drawn whole by a renderer of that size.
///
/// Fails if the image keeps the size the window was mounted at.
#[test]
fn a_resized_window_is_drawn_at_its_new_size() {
    let screen = Screen::new();
    let mut t = screen.mount(boxes(RED, BLUE));
    t.resize(120, 90, NonZeroU32::MIN);
    let capture = t.frame().capture();
    let pixels = capture.record(Seam::Pixels).expect("the window is drawn");
    assert_eq!(pixels.lines().next(), Some("120 by 90"));
    assert_eq!(t.recompute().held.last(), Some(&Seam::Pixels));
}

/// The registration of the texture a [`Video`] shows, for the test to feed.
type Feed = Rc<RefCell<Option<TextureRegistration>>>;

#[derive(Clone)]
struct Video(Feed);

struct Showing(Option<TextureId>);

impl View for Video {
    fn create_element(self: Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::stateful(self)
    }
}

impl StatefulView for Video {
    type State = Showing;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Showing {
        let registry = ctx.texture_registry().expect("a window has textures");
        let registration = registry.register().expect("a texture id");
        let id = registration.id();
        *self.0.borrow_mut() = Some(registration);
        Showing(Some(id))
    }
}

impl ViewState<Video> for Showing {
    fn build(&self, _view: &Video, _ctx: &dyn BuildContext) -> impl IntoView {
        SizedBox::new(20.0, 10.0).child(Texture::new(self.0.expect("made with the state")))
    }
}

/// A new image of an external texture is drawn where the texture stands, on a frame whose scene
/// changed nothing, and a renderer opened for the frame computed whole is given the image fed
/// before it was opened, as is one opened for a window of another size.
///
/// Fails if the kept image misses a texture's new image, or if the cold renderer draws the
/// texture without one.
#[test]
fn a_texture_s_new_image_reaches_the_kept_image_and_the_one_drawn_whole() {
    let screen = Screen::new();
    let feed = Feed::default();
    let mut t = screen.mount(Column::new((Video(Rc::clone(&feed)), boxes(RED, BLUE))));
    let show = |shade: u8| {
        let image = Image::from_rgba8(1, 1, vec![shade, 0, 0, 255]);
        feed.borrow()
            .as_ref()
            .expect("registered")
            .submit_frame(image);
    };
    show(40);
    drop(t.settle());
    let earlier = t.frame().capture();
    show(90);
    drop(t.settle());
    let later = t.frame().capture();
    assert_eq!(earlier.record(Seam::Scene), later.record(Seam::Scene));
    assert_ne!(earlier.record(Seam::Pixels), later.record(Seam::Pixels));
    assert_eq!(t.recompute().held.last(), Some(&Seam::Pixels));
    t.resize(120, 90, NonZeroU32::MIN);
    assert_eq!(t.recompute().held.last(), Some(&Seam::Pixels));
}

/// A window mounted with no renderer holds no image, and its header says so.
#[test]
fn a_window_with_no_renderer_holds_no_image() {
    let mut t = Tester::mount(boxes(RED, BLUE));
    let capture = t.frame().capture();
    assert_eq!(capture.record(Seam::Pixels), None);
    assert_eq!(capture.taken_on().renderer, CapturedRenderer::Absent);
}

/// What a renderer records and what it draws have a record each: a colour lowered wrongly moves
/// both and is blamed on `Raster`, one drawn wrongly is blamed on `Pixels`, and one the view
/// chose is blamed above both. The record is of the scene drawn whole, by a renderer opened for
/// it, whatever the window's own drew last.
///
/// Fails if the capture leaves out what was recorded, if it is taken from the window's own
/// renderer, or if `Pixels` is not held to read `Raster`.
#[test]
fn what_the_renderer_recorded_is_told_from_what_it_drew() {
    let taken = |first: Color, fault: Fault| {
        let screen = Screen::new();
        screen.fault.set(fault);
        let mut t = screen.mount(boxes(first, RED));
        t.replace_root(boxes(first, BLUE));
        drop(t.settle());
        t.frame().capture()
    };
    let sound = taken(RED, Fault::None);
    let recorded = sound.record(Seam::Raster).expect("the scene is recorded");
    assert_eq!(recorded.lines().count(), 2, "both boxes: {recorded}");

    for (planted, blamed, moves) in [
        (
            taken(RED, Fault::Lowers),
            Seam::Raster,
            [Seam::Raster, Seam::Pixels].as_slice(),
        ),
        (taken(RED, Fault::Shades), Seam::Pixels, &[Seam::Pixels]),
        (
            taken(BLUE, Fault::None),
            Seam::Configuration,
            &[
                Seam::Configuration,
                Seam::Paint,
                Seam::Scene,
                Seam::Raster,
                Seam::Pixels,
            ],
        ),
    ] {
        let parted = sound.divergence(&planted).expect("one size and scale");
        assert!(parted.absent.is_empty(), "{:?}", parted.absent);
        let [parted] = parted.blamed.as_slice() else {
            panic!("one seam is blamed, not {:?}", parted.blamed);
        };
        assert_eq!(parted.seam, blamed, "{parted}");
        let moved: Vec<Seam> = (sound.seams().iter().copied())
            .filter(|seam| sound.record(*seam) != planted.record(*seam))
            .collect();
        assert_eq!(moved, moves);
    }
}

/// A capture whose renderer cannot say what it recorded holds no part of the engine: its header
/// has the reason, and a window's own image is not read as one that has a record beneath it.
///
/// Fails if the refusal is dropped and the image held alone.
#[test]
fn a_record_refused_leaves_no_image() {
    let screen = Screen::new();
    let mut t = screen.mount(boxes(RED, BLUE));
    screen.fault.set(Fault::Forgets);
    let capture = t.frame().capture();
    assert_eq!(capture.record(Seam::Raster), None);
    assert_eq!(capture.record(Seam::Pixels), None);
    assert_eq!(
        capture.taken_on().renderer,
        CapturedRenderer::Refused("the record was lost".to_owned())
    );
}
