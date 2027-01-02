//! A glyph page that grows or shrinks keeps the glyphs drawn from it: those
//! of an earlier frame, and those an earlier flush of the same frame encoded.

use std::sync::Arc;

use flui_foundation::geometry::Point;
use flui_foundation::memory::MemoryPressureLevel;
use flui_painting::paint::{Paint, Path};
use flui_painting::styling::Color;
use flui_painting::typography::{TextSpan, TextStyle};
use flui_painting::{FontCollection, ShapedParagraph};

use super::{FramePainter, READBACK_FORMAT, test_device_and_queue};
use crate::device::encoder::GpuWork;
use crate::resources::glyph_atlas::GlyphChurn;

use crate::tests::support::shaped_paragraph;

const SIZE: u32 = 1024;

/// Where the target is drawn before the page grows and after it, and the rows
/// it inks from there; the glyphs the page grows for are drawn below both.
const BEFORE: Point<f64> = Point::new(8.0, 4.0);
const AFTER: Point<f64> = Point::new(8.0, 84.0);
const TARGET_ROWS: u32 = 72;
const FILLERS: Point<f64> = Point::new(0.0, 180.0);

/// A painter over a target of its own.
struct Canvas {
    device: Arc<wgpu::Device>,
    queue: Arc<wgpu::Queue>,
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    painter: FramePainter,
}

impl Canvas {
    fn new(device: &Arc<wgpu::Device>, queue: &Arc<wgpu::Queue>) -> Self {
        let (texture, view) = crate::tests::support::create_target(
            device,
            "glyph page growth",
            SIZE,
            SIZE,
            READBACK_FORMAT,
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        );
        let painter = FramePainter::with_shared_device(
            Arc::clone(device),
            Arc::clone(queue),
            READBACK_FORMAT,
            (SIZE, SIZE),
        );
        Self {
            device: Arc::clone(device),
            queue: Arc::clone(queue),
            texture,
            view,
            painter,
        }
    }

    /// Draws a frame of `flushes`, each a list of paragraphs, over white or
    /// over what the target shows, and answers the work it encoded.
    fn frame(
        &mut self,
        clear: bool,
        flushes: &[&[(&Arc<ShapedParagraph>, Point<f64>)]],
    ) -> GpuWork {
        let mut encoder = crate::device::encoder::FrameEncoder::new(&self.device, None);
        self.painter.begin_frame().expect("the frame begins");
        for (at, flush) in flushes.iter().enumerate() {
            for (paragraph, position) in *flush {
                self.painter
                    .draw_paragraph(paragraph, *position, Color::BLACK);
            }
            let load = if clear && at == 0 {
                wgpu::LoadOp::Clear(wgpu::Color::WHITE)
            } else {
                wgpu::LoadOp::Load
            };
            self.painter
                .render_to_view_with_load(&self.view, load, &mut encoder)
                .expect("the flush encodes");
        }
        let work = encoder.work();
        self.painter.submit_encoder(encoder).expect("submits");
        self.painter.finish_frame();
        work
    }

    fn pixels(&self) -> Vec<u8> {
        let mut pixels = crate::tests::support::readback_bytes(
            &self.device,
            &self.queue,
            &self.texture,
            SIZE,
            SIZE,
        );
        pixels.truncate((SIZE * (AFTER.y as u32 + TARGET_ROWS) * 4) as usize);
        pixels
    }
}

/// Text drawn before its page grows and drawn again after it reads back as
/// the same text on a page that never grew, on the mask page and on the
/// colour page: where the page grows in a frame after, and where it grows in
/// a later flush of the frame, whose earlier flush reads the old texture. The
/// texels the page had are copied, not sent again.
///
/// Red-check: leave the copies of `PageTexture::resize` out, and the text
/// drawn after the growth is missing.
///
/// ```diff
/// src/resources/glyph_atlas/page_texture.rs
/// -copies
/// -.get_or_insert_with(|| FrameEncoder::new(device, Some("Glyph Page Copies")))
/// -.copy_texture_to_texture(
/// -at(&old.texture, corner(from, cell)),
/// -at(&texture, corner(tile.block, cell)),
/// -wgpu::Extent3d {
/// -width: from.columns * cell,
/// -height: from.rows * cell,
/// -depth_or_array_layers: 1,
/// -},
/// -);
/// ```
#[test]
fn text_drawn_before_and_after_its_page_grows_is_the_same() {
    let (device, queue) = test_device_and_queue();
    let fonts = FontCollection::new();
    fonts
        .register_font(flui_painting::testing::colrv1_foreground_font())
        .expect("the generated COLR font registers");

    // Every letter and digit at four sizes, a mask each.
    let alphabet: String = ('A'..='Z').chain('a'..='z').chain('0'..='9').collect();
    let sized = |text: &str, size: f64| {
        shaped_paragraph(
            &fonts,
            TextSpan::styled(text, TextStyle::new().with_font_size(size)),
        )
    };
    // The foreground glyph in a colour per span, a bitmap each.
    let coloured = |size: f64, colours: &[Color]| {
        let spans = colours
            .iter()
            .map(|colour| TextSpan::styled("A", TextStyle::new().with_color(*colour)))
            .collect();
        let style = TextStyle::new()
            .with_font_size(size)
            .with_font_family("ColrForeground");
        shaped_paragraph(&fonts, TextSpan::with_children(spans).with_style(style))
    };
    let masks = [60.0, 61.0, 62.0, 63.0].map(|size| sized(&alphabet, size));
    let many: Vec<_> = (0..64_u8)
        .map(|at| Color::rgb(at * 4, 255 - at * 4, 90))
        .collect();
    let colours = many
        .chunks(8)
        .map(|eight| coloured(80.0, eight))
        .collect::<Vec<_>>();
    type Grows = fn(GlyphChurn) -> u64;
    let pages: [(&str, _, &[_], Grows); 2] = [
        ("mask", sized("Grow", 48.0), &masks, |churn| {
            churn.mask_grows
        }),
        (
            "colour",
            coloured(40.0, &[Color::rgb(200, 0, 0)]),
            &colours,
            |churn| churn.color_grows,
        ),
    ];

    for (page, target, fillers, grows) in &pages {
        let mut reference = Canvas::new(&device, &queue);
        reference.frame(true, &[&[(target, BEFORE), (target, AFTER)]]);
        let reference_pixels = reference.pixels();
        assert!(
            reference_pixels
                .as_chunks::<4>()
                .0
                .iter()
                .any(|pixel| pixel[1] < 128),
            "{page}: precondition: the target inks its rows"
        );

        let first = [(target, BEFORE)];
        let second: Vec<_> = fillers
            .iter()
            .map(|filler| (filler, FILLERS))
            .chain([(target, AFTER)])
            .collect();
        for (row, in_one_frame) in [("in the next frame", false), ("in a later flush", true)] {
            let mut grown = Canvas::new(&device, &queue);
            let work = if in_one_frame {
                grown.frame(true, &[&first, &second])
            } else {
                let _ = grown.frame(true, &[&first]);
                grown.frame(false, &[&second])
            };
            assert_eq!(work.texture_copies, 1, "{page} {row}: the first tile");
            let churn = grown.painter.glyph_churn();
            assert_eq!(grows(churn), 2, "{page} {row}: precondition: {churn:?}");
            let difference = grown
                .pixels()
                .iter()
                .zip(&reference_pixels)
                .map(|(a, b)| a.abs_diff(*b))
                .max();
            assert_eq!(difference, Some(0), "{page} page, grown {row}");
        }
    }
}

/// A page that gets smaller between two frames, for memory the host asks
/// back, has its smaller texture before the call returns, since no frame may
/// follow; the glyphs of the last draw move to it, and the next frame draws
/// them from there as they were. Where the GPU refuses the copies, that frame
/// draws them anew.
///
/// Red-check: leave `fit_glyph_pages` out of `reclaim`, and the page keeps
/// the texture it had; send every tile to the cell it left, and the text
/// shows what lies there; look at no fault of the copies, and the text is
/// missing.
///
/// ```diff
/// src/painter/memory.rs
///  self.overlay_marks.shrink();
///  }
///  self.follow_eviction();
/// -self.fit_glyph_pages();
/// ```
///
/// ```diff
/// src/resources/glyph_atlas/page_texture.rs
/// -at(&texture, corner(tile.block, cell)),
/// +at(&texture, corner(from, cell)),
/// ```
///
/// ```diff
/// src/painter/memory.rs
/// -if let Some(fault) = faults.close() {
/// +if let Some(fault) = faults.close().filter(|_| false) {
/// ```
#[test]
fn text_whose_page_shrinks_between_frames_is_the_same() {
    let (device, queue) = test_device_and_queue();
    let fonts = FontCollection::new();
    let style = |size| TextStyle::new().with_font_size(size);
    let target = shaped_paragraph(&fonts, TextSpan::styled("Shrink", style(48.0)));
    let alphabet: String = ('A'..='Z').chain('a'..='z').chain('0'..='9').collect();
    let fillers = [58.0, 59.0, 60.0, 61.0, 62.0, 63.0]
        .map(|size| shaped_paragraph(&fonts, TextSpan::styled(alphabet.as_str(), style(size))));

    for lost in [false, true] {
        let mut canvas = Canvas::new(&device, &queue);
        // The target's glyphs come last, on a tile in the page's second row.
        let first: Vec<_> = fillers
            .iter()
            .map(|filler| (filler, FILLERS))
            .chain([(&target, BEFORE), (&target, AFTER)])
            .collect();
        let _ = canvas.frame(true, &[&first]);
        let before = canvas.pixels();
        let _ = canvas.frame(true, &[&[(&target, BEFORE)]]);
        let cell = 512 * 512;
        assert_eq!(canvas.painter.glyph_atlas.page_bytes(), 4 * cell);
        if lost {
            canvas.painter.glyph_atlas.destroy_textures();
        }
        canvas.painter.memory_mut().set_explicit_budget(Some(1));
        canvas.painter.reclaim(MemoryPressureLevel::Moderate);
        let raised = canvas.painter.domain().frame_errors().take_log();
        assert_eq!(raised.len(), usize::from(lost), "the copies: {raised:?}");
        assert_eq!(
            canvas.painter.glyph_atlas.page_bytes(),
            if lost { 0 } else { 2 * cell },
            "lost {lost}: the target's tile and a free cell are left"
        );
        assert!(!canvas.painter.glyph_atlas.is_resized(), "and its texture");

        let placed = canvas.painter.glyph_churn().misses;
        let _ = canvas.frame(true, &[&[(&target, BEFORE), (&target, AFTER)]]);
        assert_eq!(
            canvas.painter.glyph_churn().misses > placed,
            lost,
            "lost {lost}: drawn anew"
        );
        assert!(canvas.pixels() == before, "lost {lost}: other texels");
    }
}

/// The budget held before a chunk sends no glyph page that grew in the
/// frame: the frame sends it once, before its passes are encoded, and a
/// refusal there fails the frame.
///
/// Red-check: call `fit_glyph_pages` in `hold_budget`.
///
/// ```diff
/// src/painter/memory.rs
///          if eviction_result.bytes > 0 {
/// +self.fit_glyph_pages();
/// ```
#[test]
fn the_budget_held_within_a_frame_leaves_the_glyph_pages_to_the_frame() {
    let (device, queue) = test_device_and_queue();
    let fonts = FontCollection::new();
    let text = |text, size| {
        shaped_paragraph(
            &fonts,
            TextSpan::styled(text, TextStyle::new().with_font_size(size)),
        )
    };
    let mut canvas = Canvas::new(&device, &queue);
    let painter = &mut canvas.painter;
    let mut triangle = Path::new();
    triangle.move_to(BEFORE);
    triangle.line_to(AFTER);
    triangle.line_to(FILLERS);
    triangle.close();
    painter.begin_frame().expect("the frame begins");
    painter.draw_path(&triangle, &Paint::stroke(Color::BLACK, 1.5));
    painter.finish_frame();
    assert_eq!(painter.batcher.path_cache.len(), 1, "precondition");

    painter.begin_frame().expect("the frame begins");
    painter.draw_paragraph(&text("Grow", 40.0), BEFORE, Color::BLACK);
    assert!(painter.glyph_atlas.is_resized(), "precondition");
    painter.memory_mut().set_explicit_budget(Some(1));
    painter.hold_budget();
    assert_eq!(
        painter.batcher.path_cache.len(),
        0,
        "precondition: it evicted something"
    );
    assert!(painter.glyph_atlas.is_resized(), "sent within the frame");
    painter.finish_frame();
}
