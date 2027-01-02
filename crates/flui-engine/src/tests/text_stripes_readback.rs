//! Text in the stripes of its display (ADR-0528): a glyph on an opaque place takes a coverage
//! for each channel, and one on any other place is the grayscale one, whatever stands between
//! the glyph and the window.
//!
//! The oracle blends on the CPU: the masks of a rasterizer of its own, placed by the paragraph
//! and corrected by [`CoverageTable`], over the same frame read back without its text.

use std::sync::Arc;

use flui_foundation::{
    RenderId, SurfaceGeneration,
    geometry::{Offset, Point, RRect, Rect},
};
use flui_layer::{
    BackdropFilterLayer, BoundaryContent, Chunk, ClipRectLayer, ContentBuilder, EffectLayer,
    ImageFilterLayer, Scene, SceneBackground, SceneOp, SceneOwner, SurfaceKey,
};
use flui_painting::{
    BlurSigma, Canvas, FontCollection, ShapedParagraph,
    glyphs::{FontRasterizer, GlyphRasterizer},
    paint::{
        BlendMode, BlurStyle, Clip, ColorMatrix, FilterAmount, FilterLength, GlassLens, Image,
        ImageFilter, ImageShader, MaskFilter, Paint, Path, Shader, TileMode,
    },
    styling::{Color, LinearGradient, OpaqueColor},
    testing::colrv1_gradient_font,
    typography::{TextSpan, TextStyle},
};
use flui_platform::SubpixelOrder;

use crate::{
    frame::damage::FramePlan,
    headless::HeadlessRenderer,
    record::cache::admission::DRAWS_TO_ADMIT,
    resources::glyph_coverage::CoverageTable,
    tests::{retained_capture::RetainedCapture, support::shaped_paragraph},
};

const SIZE: u32 = 96;

/// How far a channel may lie from the oracle's: a blend is rounded once by the target, and a
/// group once more.
const STEPS: i32 = 2;

type Pixels = Vec<[u8; 4]>;

pub(super) fn roboto() -> FontCollection {
    let fonts = FontCollection::new();
    fonts
        .register_font(include_bytes!(
            "../../../flui-painting/assets/fonts/Roboto-Regular.ttf"
        ))
        .expect("Roboto registers");
    fonts
}

/// A size that is drawn off a distance field.
const LARGE: f32 = 80.0;

/// Text at a place of its page.
struct Text {
    paragraph: Arc<ShapedParagraph>,
    at: Offset<f64>,
    color: Color,
}

impl Text {
    fn new(text: &str, color: Color) -> Self {
        let style = TextStyle::new()
            .with_font_family("Roboto")
            .with_font_size(22.0);
        Self {
            paragraph: shaped_paragraph(&roboto(), TextSpan::styled(text, style)),
            at: Offset::new(30.25, 30.0),
            color,
        }
    }

    /// The text in a gradient of one colour, which draws what the colour does by the
    /// gradients' pipeline.
    fn in_gradient(text: &str, color: Color) -> Self {
        let gradient = TextStyle::new().with_gradient(LinearGradient::horizontal([color; 2]));
        let style = TextStyle::new()
            .with_font_family("Roboto")
            .with_font_size(22.0);
        let text = TextSpan::styled("", style).with_child(TextSpan::styled(text, gradient));
        Self {
            paragraph: shaped_paragraph(&roboto(), text),
            ..Self::new("", color)
        }
    }

    /// The text beside a letter too large for a mask, which has the whole paragraph drawn as
    /// placed glyphs. That letter is transparent.
    fn beside_a_large(text: &str, color: Color) -> Self {
        let sized = |size: f32| {
            TextStyle::new()
                .with_font_family("Roboto")
                .with_font_size(f64::from(size))
        };
        let large = sized(LARGE).with_color(Color::TRANSPARENT);
        let text = TextSpan::styled(text, sized(22.0)).with_child(TextSpan::styled(".", large));
        Self {
            paragraph: shaped_paragraph(&roboto(), text),
            // The baseline is that of the small text alone, near enough.
            ..Self::new("", color).at(30.25, -22.0)
        }
    }

    fn at(mut self, x: f64, y: f64) -> Self {
        self.at = Offset::new(x, y);
        self
    }

    /// Draws the text over `ground`, seen through the `veil` of each pixel, as a display of
    /// `order` shows it: what an opaque place inside a group of that opacity holds once the
    /// group is composited, or what a clip leaves. `striped` says by glyph which one takes the
    /// stripes.
    fn over(
        &self,
        under: &[[u8; 4]],
        ground: Option<[u8; 3]>,
        veil: &dyn Fn(usize) -> f64,
        order: SubpixelOrder,
        striped: &[bool],
    ) -> Expected {
        let table = CoverageTable::skia_default();
        // The corrected coverage, and how far it is from that of the next coverage up or down.
        let corrected = |coverage: u8, light: u8| {
            let row = table.row(usize::from(light >> 5));
            let [below, at, above] = [
                coverage.saturating_sub(1),
                coverage,
                coverage.saturating_add(1),
            ]
            .map(|coverage| f64::from(row[usize::from(coverage)]) / 255.0);
            (at, (at - below).max(above - at))
        };
        let [red, green, blue, opaque] = self.color.to_rgba8();
        let ink = [red, green, blue];
        let luma =
            (0.2126 * f64::from(ink[0]) + 0.7152 * f64::from(ink[1]) + 0.0722 * f64::from(ink[2]))
                .round() as u8;
        let mut rasterizer = FontRasterizer::new();
        let mut shown: Vec<[f64; 4]> = under.iter().map(|p| p.map(f64::from)).collect();
        let mut slack = vec![[0.0; 4]; shown.len()];
        let mut drawn = 0;
        let shows = self.paragraph.runs().filter(|run| run.font_size() < LARGE);
        for run in shows {
            let key = rasterizer.fonts_mut().prepare_run(&run).expect("a face");
            for glyph in run.placed_glyphs(key, (0.0, 0.0), (self.at.dx, self.at.dy), 1.0) {
                let gray = rasterizer.rasterize(glyph.key).expect("a mask");
                if gray.width() == 0 {
                    continue;
                }
                let is_striped = striped[drawn];
                drawn += 1;
                let mask = if is_striped {
                    rasterizer
                        .rasterize(glyph.key.with_subpixels(true))
                        .expect("a mask with stripes")
                } else {
                    gray
                };
                for texel in 0..mask.width() * mask.height() {
                    let x = glyph.x + mask.left() + (texel % mask.width()) as i32;
                    let y = glyph.y - mask.top() + (texel / mask.width()) as i32;
                    let sides = 0..SIZE as i32;
                    if !(sides.contains(&x) && sides.contains(&y)) {
                        continue;
                    }
                    let index = y as usize * SIZE as usize + x as usize;
                    let (pixel, seen) = (&mut shown[index], veil(index));
                    let covered = if is_striped {
                        let of = texel as usize * 4;
                        let [left, middle, right, _] =
                            mask.data()[of..of + 4].try_into().expect("four channels");
                        let [red, blue] = match order {
                            SubpixelOrder::Rgb => [left, right],
                            SubpixelOrder::Bgr => [right, left],
                        };
                        [
                            corrected(red, ink[0]),
                            corrected(middle, ink[1]),
                            corrected(blue, ink[2]),
                            (f64::from(middle) / 255.0, 1.0 / 255.0),
                        ]
                    } else {
                        [corrected(mask.data()[texel as usize], luma); 4]
                    };
                    let opacity = seen * f64::from(opaque) / 255.0;
                    for channel in 0..3 {
                        let from = ground.map_or(pixel[channel], |g| f64::from(g[channel]));
                        let (alpha, step) = covered[channel];
                        let way = opacity * (f64::from(ink[channel]) - from);
                        pixel[channel] += alpha * way;
                        slack[index][channel] += step * way.abs();
                    }
                    let (alpha, step) = covered[3];
                    slack[index][3] += step * opacity * (255.0 - pixel[3]);
                    pixel[3] += alpha * opacity * (255.0 - pixel[3]);
                }
            }
        }
        assert_eq!(drawn, striped.len(), "a word for each glyph");
        let pixels = shown
            .into_iter()
            .map(|p| p.map(|channel| channel.round() as u8))
            .collect();
        Expected { pixels, slack }
    }
}

/// What a page is painted with: the canvas of a picture, and scopes around pictures.
struct Page<'a> {
    content: ContentBuilder,
    ordinal: u32,
    owner: &'a mut SceneOwner,
    /// `None` paints the page without its text.
    text: Option<&'a Text>,
}

impl Page<'_> {
    fn picture(&mut self, draw: impl FnOnce(&mut Canvas, &dyn Fn(&mut Canvas))) {
        let mut canvas = Canvas::new();
        let text = self.text;
        draw(&mut canvas, &|canvas| {
            if let Some(text) = text {
                canvas.draw_paragraph(&text.paragraph, text.at, text.color);
            }
        });
        let version = self
            .owner
            .writer()
            .next_content_version()
            .expect("a content version");
        let owner = RenderId::new(2);
        self.content.chunk(Arc::new(Chunk::new(
            owner,
            self.ordinal,
            version,
            canvas.finish(),
        )));
        self.ordinal += 1;
    }

    /// Opens `effect`, which holds what is painted until [`Self::close`].
    fn open(&mut self, effect: impl Into<EffectLayer>) {
        self.content
            .push_effect(effect, RenderId::new(3), self.ordinal);
        self.ordinal += 1;
    }

    fn close(&mut self) {
        self.content.pop_effect();
    }
}

type Paints = fn(&mut Page<'_>);

/// Nothing between the text and the eye.
fn unveiled(_: usize) -> f64 {
    1.0
}

/// A window whose frames are read back.
struct Window {
    capture: RetainedCapture,
    owner: SceneOwner,
}

impl Window {
    fn new(renderer: &HeadlessRenderer) -> Self {
        Self {
            capture: renderer.retained_capture((SIZE, SIZE)).expect("a capture"),
            owner: SceneOwner::new(),
        }
    }

    fn scene(&mut self, background: SceneBackground, text: Option<&Text>, paint: Paints) -> Scene {
        let mut page = Page {
            content: BoundaryContent::builder(),
            ordinal: 0,
            owner: &mut self.owner,
            text,
        };
        paint(&mut page);
        let content = Arc::new(page.content.finish());
        let mut writer = self.owner.writer();
        writer.set_background(background);
        writer.push(SceneOp::Publish {
            node: writer.current().root(),
            content,
        });
        self.owner
            .apply(SurfaceKey::new((SIZE, SIZE), SurfaceGeneration::ZERO))
            .expect("the scene applies");
        Scene::from_version(self.owner.current().clone())
    }

    /// The whole of `scene` as a display of `order` is sent it.
    fn draw(&mut self, scene: &Scene, order: Option<SubpixelOrder>) -> Pixels {
        self.capture.painter_mut().draw_text_for(order);
        self.capture.mark_full_repaint();
        self.capture.render_scene(scene).expect("the frame renders");
        self.pixels()
    }

    /// How much a clip leaves of each pixel, from what `paint` shows of black under it.
    fn cut_by(&mut self, paint: Paints) -> Vec<f64> {
        let black = self.frame(transparent(), None, paint, None);
        let left = black.iter().map(|&[.., alpha]| f64::from(alpha) / 255.0);
        left.collect()
    }

    fn pixels(&self) -> Pixels {
        let pixels = self.capture.read_rgba().expect("readback");
        pixels.as_chunks::<4>().0.to_vec()
    }

    fn frame(
        &mut self,
        background: SceneBackground,
        text: Option<&Text>,
        paint: Paints,
        order: Option<SubpixelOrder>,
    ) -> Pixels {
        let scene = self.scene(background, text, paint);
        self.draw(&scene, order)
    }
}

/// The pixels an oracle asks for.
struct Expected {
    pixels: Pixels,
    /// How far each channel moves for one step of the glyph's coverage, a byte. The sampler
    /// weighs texels in steps of 1/256, so it may answer a texel at its centre one step off, and the
    /// correction makes up to six levels of that step where dark ink is nearly whole.
    slack: Vec<[f64; 4]>,
}

impl From<Pixels> for Expected {
    fn from(pixels: Pixels) -> Self {
        let slack = vec![[0.0; 4]; pixels.len()];
        Self { pixels, slack }
    }
}

#[track_caller]
fn assert_alike(name: &str, drawn: &[[u8; 4]], expected: impl Into<Expected>, steps: i32) {
    let Expected { pixels, slack } = expected.into();
    for (index, ((drawn, expected), slack)) in drawn.iter().zip(&pixels).zip(&slack).enumerate() {
        let off = (0..4).any(|channel| {
            let off = f64::from(drawn[channel]) - f64::from(expected[channel]);
            off.abs() > f64::from(steps) + slack[channel]
        });
        let (x, y) = (index as u32 % SIZE, index as u32 / SIZE);
        assert!(
            !off,
            "{name}: {drawn:?} at ({x}, {y}), expected {expected:?}"
        );
    }
}

/// A window, unless the device has no second blend source to test with.
fn window() -> Option<Window> {
    let renderer = crate::tests::support::renderer_or_skip()?;
    if !renderer.supports_dual_source_blending() {
        eprintln!("skipping: this adapter does not expose DUAL_SOURCE_BLENDING");
        return None;
    }
    Some(Window::new(&renderer))
}

const PAPER: Color = Color::rgb(250, 246, 235);
const INK: Color = Color::rgb(20, 60, 150);

fn opaque() -> SceneBackground {
    SceneBackground::Opaque(OpaqueColor::try_new(PAPER).expect("opaque"))
}

fn transparent() -> SceneBackground {
    SceneBackground::for_window(OpaqueColor::WHITE, true)
}

/// A card under every pixel of [`Text::new`].
fn card() -> Rect<f64> {
    Rect::from_ltrb(16.0, 20.0, 80.0, 72.0)
}

/// A place beside the text.
fn chip() -> Rect<f64> {
    Rect::from_ltrb(0.0, 0.0, 8.0, 8.0)
}

/// A place across a glyph of the text.
fn blot() -> Rect<f64> {
    Rect::from_ltrb(36.0, 40.0, 44.0, 48.0)
}

fn paper() -> Paint {
    Paint::fill(PAPER)
}

fn in_mode(mode: BlendMode) -> Paint {
    Paint::fill(Color::rgb(90, 120, 60)).with_blend_mode(mode)
}

/// An image tiled over a shape in `Hue`, which stays among the draws of its segment.
fn image_in_hue() -> Paint {
    let image = Image::from_rgba8(2, 2, [90, 120, 60, 255].repeat(4));
    let tiled = ImageShader::from_image(image, TileMode::Repeat, TileMode::Repeat);
    in_mode(BlendMode::Hue).with_shader(Shader::image(tiled))
}

/// The text painted twice, a pixel apart: a group of it is not folded into its draws.
fn doubled(canvas: &mut Canvas, text: &dyn Fn(&mut Canvas)) {
    text(canvas);
    canvas.save();
    canvas.translate(1.0, 0.0);
    text(canvas);
    canvas.restore();
}

fn shifted_hues() -> ImageFilter {
    ImageFilter::matrix(ColorMatrix::hue_rotate(FilterAmount::new(90.0)))
}

/// What a page shows of its text on a display with stripes.
enum Antialiasing {
    /// The oracle's blend by channel.
    Stripes,
    /// That of an opaque place of [`PAPER`] in a group of this opacity.
    StripesIn(f64),
    /// That under the clip which cuts what this paints in black on nothing.
    StripesUnder(Paints),
    /// Colours of their own, which the oracle does not tell: a later draw spreads them.
    Spread,
    /// By glyph, one that takes the stripes or one that does not.
    Mixed(&'static [bool]),
    /// Each pixel of the frame a display without stripes gets.
    Grays,
}

struct Case {
    name: &'static str,
    background: SceneBackground,
    text: Text,
    paint: Paints,
    antialiasing: Antialiasing,
}

fn case(
    name: &'static str,
    background: SceneBackground,
    antialiasing: Antialiasing,
    paint: Paints,
) -> Case {
    Case {
        name,
        background,
        text: Text::new("R", INK),
        paint,
        antialiasing,
    }
}

fn blurred(tile_mode: TileMode) -> ImageFilter {
    ImageFilter::blur_with_tile_mode(FilterLength::new(1.0), FilterLength::new(1.0), tile_mode)
}

/// Shows what lies in `bounds` through a pane of glass.
fn glass(page: &mut Page<'_>, bounds: Rect<f64>) {
    let clear = ImageFilter::blur(FilterLength::ZERO);
    let lens = GlassLens::new(4.0).depth(FilterLength::new(16.0));
    page.open(BackdropFilterLayer::new(clear, BlendMode::SrcOver, bounds).with_lens(Some(lens)));
    page.close();
}

/// Filters what lies in `bounds` and composites it there in `mode`.
fn frost(page: &mut Page<'_>, filter: ImageFilter, mode: BlendMode, bounds: Rect<f64>) {
    page.open(BackdropFilterLayer::new(filter, mode, bounds));
    page.close();
}

/// A clip whose upper left curve runs through [`Text::new`].
fn curve() -> RRect {
    RRect::from_rect_circular(Rect::from_ltrb(28.0, 28.0, 80.0, 80.0), 24.0)
}

fn black_under_the_curve(page: &mut Page<'_>) {
    page.picture(|canvas, _| {
        canvas.clip_rrect(curve());
        canvas.draw_rect(window_bounds(), &Paint::fill(Color::BLACK));
    });
}

fn window_bounds() -> Rect<f64> {
    Rect::from_ltrb(0.0, 0.0, 96.0, 96.0)
}

fn across_the_card(colors: [Color; 2]) -> Shader {
    let (from, to) = (Offset::new(16.0, 0.0), Offset::new(80.0, 0.0));
    Shader::linear_gradient(from, to, colors, TileMode::Clamp)
}

fn triangle(left: f64, top: f64, right: f64, bottom: f64) -> Path {
    let mut path = Path::new();
    path.move_to(Point::new(left, top));
    path.line_to(Point::new(right, top));
    path.line_to(Point::new(left, bottom));
    path.close();
    path
}

/// Punches a hole over the text's place, then paints the text.
fn punched(page: &mut Page<'_>, punch: impl FnOnce(&mut Canvas)) {
    page.picture(|canvas, text| {
        punch(canvas);
        text(canvas);
    });
}

/// Where a glyph's place is opaque and shown pixel for pixel.
fn opaque_places() -> Vec<Case> {
    use Antialiasing::{Mixed, Spread, Stripes, StripesIn, StripesUnder};
    let mut cases = vec![
        case("an opaque window", opaque(), Stripes, |page| {
            page.picture(|canvas, text| text(canvas));
        }),
        case(
            "a card in a transparent window",
            transparent(),
            Stripes,
            |page| {
                page.picture(|canvas, text| {
                    canvas.draw_rect(card(), &paper());
                    text(canvas);
                });
            },
        ),
        case("a rounded card", transparent(), Stripes, |page| {
            page.picture(|canvas, text| {
                canvas.draw_rrect(RRect::from_rect_circular(card(), 8.0), &paper());
                text(canvas);
            });
        }),
        case("a sheet under many chips", transparent(), Stripes, |page| {
            page.picture(|canvas, text| {
                canvas.draw_rect(Rect::from_ltrb(0.0, 0.0, 96.0, 96.0), &paper());
                for chip in 0..40 {
                    let (x, y) = (f64::from(chip % 10) * 9.0, f64::from(chip / 10) * 4.0);
                    canvas.draw_rect(Rect::from_xywh(x, y, 7.0, 3.0), &paper());
                }
                text(canvas);
            });
        }),
        case("text under a rounded clip", opaque(), Stripes, |page| {
            page.picture(|canvas, text| {
                canvas.clip_rrect(RRect::from_rect_circular(card(), 10.0));
                text(canvas);
            });
        }),
        case(
            "a card under a rounded clip",
            transparent(),
            Stripes,
            |page| {
                page.picture(|canvas, text| {
                    canvas.save();
                    canvas.clip_rrect(RRect::from_rect_circular(card(), 20.0));
                    canvas.draw_rect(card(), &paper());
                    canvas.restore();
                    text(canvas);
                });
            },
        ),
        case("a hole closed again", opaque(), Stripes, |page| {
            page.picture(|canvas, text| {
                canvas.draw_rect(
                    Rect::from_ltrb(36.0, 40.0, 60.0, 52.0),
                    &in_mode(BlendMode::Clear),
                );
                canvas.draw_rect(card(), &paper());
                text(canvas);
            });
        }),
        case(
            "a group with a background",
            opaque(),
            StripesIn(0.5),
            |page| {
                page.picture(|canvas, text| {
                    canvas.save_layer_opacity(Some(card()), 0.5);
                    canvas.draw_rect(card(), &paper());
                    text(canvas);
                    canvas.restore();
                });
            },
        ),
        case(
            "a filtered backdrop beside the text",
            opaque(),
            Stripes,
            |page| {
                page.picture(|canvas, text| text(canvas));
                let beside = Rect::from_ltrb(60.0, 0.0, 96.0, 96.0);
                frost(page, shifted_hues(), BlendMode::SrcOver, beside);
            },
        ),
        case("a magnifier beside the text", opaque(), Stripes, |page| {
            page.picture(|canvas, text| text(canvas));
            let glass = Rect::from_ltrb(60.0, 0.0, 96.0, 96.0);
            let grown = ImageFilter::try_magnify(Point::new(78.0, 48.0), 2.0);
            let grown = grown.expect("a finite scale");
            frost(page, grown, BlendMode::SrcOver, glass);
        }),
        case("text on frosted glass", transparent(), Stripes, |page| {
            page.picture(|canvas, _| {
                canvas.draw_rect(card(), &paper());
            });
            let glass = Rect::from_ltrb(24.0, 28.0, 60.0, 60.0);
            frost(page, blurred(TileMode::Decal), BlendMode::SrcOver, glass);
            page.picture(|canvas, text| text(canvas));
        }),
        case("text under a plain blur", opaque(), Spread, |page| {
            page.picture(|canvas, text| text(canvas));
            frost(page, blurred(TileMode::Clamp), BlendMode::SrcOver, card());
        }),
        case(
            "text under a clip's curve",
            opaque(),
            StripesUnder(black_under_the_curve),
            |page| {
                page.picture(|canvas, text| {
                    canvas.clip_rrect(curve());
                    text(canvas);
                });
            },
        ),
        case(
            "beside a path drawn at four samples",
            opaque(),
            Stripes,
            |page| {
                page.picture(|canvas, text| {
                    let shared = paper().with_shared_edges(true);
                    canvas.draw_path(&triangle(2.0, 2.0, 20.0, 20.0), &shared);
                    text(canvas);
                });
            },
        ),
        case("text over a backdrop in Hue", opaque(), Stripes, |page| {
            page.picture(|_, _| {});
            frost(page, shifted_hues(), BlendMode::Hue, card());
            page.picture(|canvas, text| text(canvas));
        }),
        case(
            "text on glass a matrix reads beside it",
            opaque(),
            Stripes,
            |page| {
                let glass = Rect::from_ltrb(24.0, 0.0, 96.0, 96.0);
                frost(page, blurred(TileMode::Clamp), BlendMode::SrcOver, glass);
                page.picture(|canvas, text| text(canvas));
                let beside = Rect::from_ltrb(70.0, 0.0, 96.0, 96.0);
                frost(page, shifted_hues(), BlendMode::SrcOver, beside);
            },
        ),
        case("text over a shape in Hue", opaque(), Stripes, |page| {
            page.picture(|canvas, text| {
                canvas.draw_rect(card(), &in_mode(BlendMode::Hue));
                text(canvas);
            });
        }),
        case("text over an image in Hue", opaque(), Stripes, |page| {
            page.picture(|canvas, text| {
                canvas.draw_rect(card(), &image_in_hue());
                text(canvas);
            });
        }),
        case("text over a blurred path", opaque(), Stripes, |page| {
            page.picture(|canvas, text| {
                let soft = MaskFilter::blur(BlurStyle::Normal, 2.0).expect("a finite sigma");
                let path = triangle(16.0, 20.0, 96.0, 96.0);
                canvas.draw_path(&path, &paper().with_mask_filter(soft));
                text(canvas);
            });
        }),
        case("text over a group", opaque(), Stripes, |page| {
            page.picture(|canvas, text| {
                canvas.save_layer_opacity(Some(card()), 0.5);
                canvas.draw_rect(card(), &paper());
                canvas.draw_rect(card(), &paper());
                canvas.restore();
                text(canvas);
            });
        }),
        case("a wash that keeps the alpha", opaque(), Stripes, |page| {
            page.picture(|canvas, text| {
                canvas.draw_rect(card(), &paper().with_shader(across_the_card([PAPER, INK])));
                text(canvas);
            });
        }),
        Case {
            text: Text::new("R", Color::display_p3(1.0, 0.0, 0.0, 1.0)),
            ..case("a colour outside of sRGB", transparent(), Stripes, |page| {
                page.picture(|canvas, text| {
                    canvas.draw_rect(card(), &Paint::fill(Color::rgb(20, 20, 20)));
                    text(canvas);
                });
            })
        },
        Case {
            text: Text::new("R", INK).at(-5.75, 30.0),
            ..case("across the window's edge", opaque(), Stripes, |page| {
                page.picture(|canvas, text| text(canvas));
            })
        },
    ];
    // The second glyph stands across the card's edge.
    cases.push(Case {
        text: Text::new("T T", INK).at(20.25, 30.0),
        ..case(
            "a glyph across a card's edge",
            transparent(),
            Mixed(&[true, false]),
            |page| {
                page.picture(|canvas, text| {
                    canvas.draw_rect(Rect::from_ltrb(10.0, 20.0, 46.0, 72.0), &paper());
                    text(canvas);
                });
            },
        )
    });
    cases
}

/// Where a glyph's place is translucent, or not shown as it is.
fn other_places() -> Vec<Case> {
    use Antialiasing::Grays;
    vec![
        case("a transparent window", transparent(), Grays, |page| {
            page.picture(|canvas, text| text(canvas));
        }),
        case("a translucent card", transparent(), Grays, |page| {
            page.picture(|canvas, text| {
                canvas.draw_rect(card(), &Paint::fill(PAPER.with_alpha(250)));
                text(canvas);
            });
        }),
        case("a ring", transparent(), Grays, |page| {
            page.picture(|canvas, text| {
                canvas.draw_rect(card(), &Paint::stroke(PAPER, 2.0));
                text(canvas);
            });
        }),
        case(
            "a rounded clip's corner over a card",
            transparent(),
            Grays,
            |page| {
                page.picture(|canvas, text| {
                    let clip = Rect::from_ltrb(28.0, 30.0, 80.0, 72.0);
                    canvas.save();
                    canvas.clip_rrect(RRect::from_rect_circular(clip, 20.0));
                    canvas.draw_rect(card(), &paper());
                    canvas.restore();
                    text(canvas);
                });
            },
        ),
        case(
            "a card under two rounded clips",
            transparent(),
            Grays,
            |page| {
                page.picture(|canvas, text| {
                    canvas.save();
                    canvas.clip_rrect(RRect::from_rect_circular(card(), 8.0));
                    canvas.clip_rrect(RRect::from_rect_circular(card(), 6.0));
                    canvas.draw_rect(card(), &paper());
                    canvas.restore();
                    text(canvas);
                });
            },
        ),
        case("a card under a path clip", transparent(), Grays, |page| {
            page.picture(|canvas, text| {
                canvas.save();
                canvas.clip_path(&triangle(16.0, 20.0, 80.0, 72.0));
                canvas.draw_rect(card(), &paper());
                canvas.restore();
                text(canvas);
            });
        }),
        case("a hole", opaque(), Grays, |page| {
            page.picture(|canvas, text| {
                canvas.draw_rect(card(), &in_mode(BlendMode::Clear));
                text(canvas);
            });
        }),
        case("a hole cut by a gradient", opaque(), Grays, |page| {
            punched(page, |canvas| {
                let fading = across_the_card([PAPER, PAPER.with_alpha(128)]);
                canvas.draw_rect(chip(), &paper().with_shader(fading.clone()));
                canvas.draw_rect(card(), &in_mode(BlendMode::DstOut).with_shader(fading));
            });
        }),
        case("a hole cut by an image", opaque(), Grays, |page| {
            punched(page, |canvas| {
                let image = Image::from_rgba8(1, 1, vec![90, 120, 60, 128]);
                canvas.draw_image(image.clone(), chip(), None);
                canvas.draw_image(image, card(), Some(&in_mode(BlendMode::DstIn)));
            });
        }),
        case("a hole cut by a path", opaque(), Grays, |page| {
            punched(page, |canvas| {
                let path = triangle(16.0, 20.0, 96.0, 96.0);
                canvas.draw_path(&triangle(0.0, 0.0, 8.0, 8.0), &paper());
                canvas.draw_path(&path, &in_mode(BlendMode::DstOut));
            });
        }),
        case("a hole cut by a mesh", opaque(), Grays, |page| {
            punched(page, |canvas| {
                let path = triangle(16.0, 20.0, 96.0, 96.0);
                let paint = in_mode(BlendMode::DstOut).with_shared_edges(true);
                let shared = paper().with_shared_edges(true);
                canvas.draw_path(&triangle(0.0, 0.0, 8.0, 8.0), &shared);
                canvas.draw_path(&path, &paint);
            });
        }),
        case("a hole cut by a blurred path", opaque(), Grays, |page| {
            punched(page, |canvas| {
                let path = triangle(16.0, 20.0, 96.0, 96.0);
                let soft = MaskFilter::blur(BlurStyle::Normal, 2.0).expect("a finite sigma");
                canvas.draw_path(&path, &in_mode(BlendMode::DstOut).with_mask_filter(soft));
            });
        }),
        case("a hole cut by a backdrop", opaque(), Grays, |page| {
            page.picture(|_, _| {});
            frost(page, blurred(TileMode::Clamp), BlendMode::DstOut, card());
            page.picture(|canvas, text| text(canvas));
        }),
        case("text a dilation reads", opaque(), Grays, |page| {
            page.picture(|canvas, text| text(canvas));
            let beside = Rect::from_ltrb(50.0, 0.0, 96.0, 96.0);
            frost(
                page,
                ImageFilter::dilate(FilterLength::new(8.0)),
                BlendMode::SrcOver,
                beside,
            );
        }),
        case("text blurred and shifted in hue", opaque(), Grays, |page| {
            page.picture(|canvas, text| text(canvas));
            let beside = Rect::from_ltrb(50.0, 0.0, 96.0, 96.0);
            let filter = ImageFilter::Compose(vec![
                ImageFilter::blur(FilterLength::new(4.0)),
                shifted_hues(),
            ]);
            frost(page, filter, BlendMode::SrcOver, beside);
        }),
        case("text a blur carries to a matrix", opaque(), Grays, |page| {
            page.picture(|canvas, text| text(canvas));
            let glass = Rect::from_ltrb(28.0, 0.0, 96.0, 96.0);
            let blur = ImageFilter::blur(FilterLength::new(4.0));
            frost(page, blur, BlendMode::SrcOver, glass);
            let beside = Rect::from_ltrb(50.0, 0.0, 96.0, 96.0);
            frost(page, shifted_hues(), BlendMode::SrcOver, beside);
        }),
        case("text behind the rim of glass", opaque(), Grays, |page| {
            page.picture(|canvas, text| text(canvas));
            glass(page, card());
        }),
        case("text glass reads past its clip", opaque(), Grays, |page| {
            page.picture(|canvas, text| text(canvas));
            let edge = Rect::from_ltrb(0.0, 0.0, 26.0, 96.0);
            page.open(ClipRectLayer::new(edge, Clip::HardEdge));
            glass(page, card());
            page.close();
        }),
        case("text a magnifier reads", opaque(), Grays, |page| {
            page.picture(|canvas, text| text(canvas));
            // It shows at its left edge what lies thirty pixels further left.
            let glass = Rect::from_ltrb(60.0, 0.0, 96.0, 96.0);
            let shrunk = ImageFilter::try_magnify(Point::new(90.0, 48.0), 0.5);
            let shrunk = shrunk.expect("a finite scale");
            frost(page, shrunk, BlendMode::SrcOver, glass);
        }),
        case(
            "text under a blurred backdrop in Hue",
            opaque(),
            Grays,
            |page| {
                page.picture(|canvas, text| text(canvas));
                frost(page, blurred(TileMode::Clamp), BlendMode::Hue, card());
            },
        ),
        case("a hole cut by a group", opaque(), Grays, |page| {
            page.picture(|canvas, text| {
                canvas.save_layer_blend(Some(card()), BlendMode::DstOut);
                canvas.draw_rect(card(), &paper());
                canvas.draw_rect(card(), &paper());
                canvas.restore();
                text(canvas);
            });
        }),
        case("a group without a background", opaque(), Grays, |page| {
            page.picture(|canvas, text| {
                canvas.save_layer_opacity(Some(card()), 0.5);
                doubled(canvas, text);
                canvas.restore();
            });
        }),
        case("a group in Hue", opaque(), Grays, |page| {
            page.picture(|canvas, text| {
                canvas.save_layer_blend(Some(card()), BlendMode::Hue);
                canvas.draw_rect(card(), &paper());
                text(canvas);
                canvas.restore();
            });
        }),
        case(
            "a group whose colours are filtered",
            opaque(),
            Grays,
            |page| {
                page.open(ImageFilterLayer::new(shifted_hues()));
                page.picture(|canvas, text| {
                    canvas.draw_rect(card(), &paper());
                    text(canvas);
                });
                page.close();
            },
        ),
        case("a blurred group", opaque(), Grays, |page| {
            page.open(ImageFilterLayer::new(ImageFilter::blur(FilterLength::new(
                1.0,
            ))));
            page.picture(|canvas, text| {
                canvas.draw_rect(card(), &paper());
                text(canvas);
            });
            page.close();
        }),
        case("text under a filtered backdrop", opaque(), Grays, |page| {
            page.picture(|canvas, text| text(canvas));
            frost(page, shifted_hues(), BlendMode::SrcOver, card());
        }),
        case("text under a shape in Hue", opaque(), Grays, |page| {
            page.picture(|canvas, text| {
                text(canvas);
                canvas.draw_rect(card(), &in_mode(BlendMode::Hue));
            });
        }),
        case("text under an image in Hue", opaque(), Grays, |page| {
            page.picture(|canvas, text| {
                text(canvas);
                canvas.draw_rect(card(), &image_in_hue());
            });
        }),
        case(
            "text in a group under an image in Hue",
            opaque(),
            Grays,
            |page| {
                page.picture(|canvas, text| {
                    canvas.save_layer_alpha(Some(card()), 200);
                    canvas.draw_rect(card(), &paper());
                    doubled(canvas, text);
                    canvas.restore();
                    canvas.draw_rect(card(), &image_in_hue());
                });
            },
        ),
        case(
            "text in a group that an image in Hue ends",
            opaque(),
            Grays,
            |page| {
                page.picture(|canvas, text| {
                    canvas.save_layer_alpha(Some(card()), 200);
                    canvas.draw_rect(card(), &paper());
                    doubled(canvas, text);
                    canvas.draw_rect(chip(), &in_mode(BlendMode::Hue));
                    canvas.draw_rect(card(), &image_in_hue());
                    canvas.restore();
                });
            },
        ),
        case("a turned text", opaque(), Grays, |page| {
            page.picture(|canvas, text| {
                canvas.rotate(0.1);
                text(canvas);
            });
        }),
    ]
}

#[test]
fn text_takes_stripes_where_its_place_is_opaque() {
    let Some(mut window) = window() else {
        return;
    };
    for order in [SubpixelOrder::Rgb, SubpixelOrder::Bgr] {
        for Case {
            name,
            background,
            text,
            paint,
            antialiasing,
        } in opaque_places().into_iter().chain(other_places())
        {
            let grays = window.frame(background, Some(&text), paint, None);
            let drawn = window.frame(background, Some(&text), paint, Some(order));
            let under = window.frame(background, None, paint, Some(order));
            assert_ne!(grays, under, "{name}: the text is seen");
            let expected = match antialiasing {
                Antialiasing::Stripes => text.over(&under, None, &unveiled, order, &[true]),
                Antialiasing::StripesIn(opacity) => {
                    let [red, green, blue, _] = PAPER.to_rgba8();
                    let ground = Some([red, green, blue]);
                    text.over(&under, ground, &|_| opacity, order, &[true])
                }
                Antialiasing::StripesUnder(clip) => {
                    let veil = window.cut_by(clip);
                    text.over(&under, None, &|pixel| veil[pixel], order, &[true])
                }
                Antialiasing::Mixed(glyphs) => text.over(&under, None, &unveiled, order, glyphs),
                Antialiasing::Spread => {
                    assert_ne!(drawn, grays, "{name}: the text is in stripes");
                    continue;
                }
                Antialiasing::Grays => grays.into(),
            };
            assert_alike(name, &drawn, expected, STEPS);
        }
    }
}

/// Each pipeline of a glyph draws the stripes: the instanced ones and the compact ones of the
/// early-Z pass and the placed ones, with a clip that cuts the glyph and without one, and the
/// gradients'.
#[test]
fn each_glyph_shader_draws_the_stripes() {
    let sheet: Paints = |page| {
        page.picture(|canvas, text| {
            canvas.draw_rect(window_bounds(), &paper());
            text(canvas);
        });
    };
    let clipped: Paints = |page| {
        page.picture(|canvas, text| {
            canvas.draw_rect(window_bounds(), &paper());
            canvas.clip_rrect(curve());
            text(canvas);
        });
    };
    let alone: Paints = |page| page.picture(|canvas, text| text(canvas));
    let alone_clipped: Paints = |page| {
        page.picture(|canvas, text| {
            canvas.clip_rrect(curve());
            text(canvas);
        });
    };
    let plain = Text::new("R", INK);
    let gradient = Text::in_gradient("R", INK);
    let placed = Text::beside_a_large("R", INK);
    for (pipeline, text, background, paint, is_cut) in [
        (
            "Instanced Glyph Unclipped Stripes Pipeline",
            &plain,
            opaque(),
            alone,
            false,
        ),
        (
            "Instanced Glyph Stripes Pipeline",
            &plain,
            opaque(),
            alone_clipped,
            true,
        ),
        (
            "Instanced Glyph Compact Early-Z Stripes Pipeline",
            &plain,
            transparent(),
            sheet,
            false,
        ),
        (
            "Instanced Glyph Compact Clipped Early-Z Stripes Pipeline",
            &plain,
            transparent(),
            clipped,
            true,
        ),
        (
            "Placed Glyph Unclipped Stripes Pipeline",
            &placed,
            opaque(),
            alone,
            false,
        ),
        (
            "Placed Glyph Stripes Pipeline",
            &placed,
            opaque(),
            alone_clipped,
            true,
        ),
        (
            "Instanced Glyph Gradient Stripes Pipeline",
            &gradient,
            transparent(),
            sheet,
            false,
        ),
    ] {
        // Each on a device of its own, which remembers the pipelines it built.
        let Some(mut window) = window() else {
            return;
        };
        let order = SubpixelOrder::Rgb;
        let under = window.frame(background, None, paint, Some(order));
        let drawn = window.frame(background, Some(text), paint, Some(order));
        let domain = window.capture.painter_mut().domain();
        let mut built = domain.pipeline_table().watch.begun();
        built.retain(|label| label.contains("Stripes"));
        assert_eq!(built, [pipeline]);
        let veil = if is_cut {
            window.cut_by(black_under_the_curve)
        } else {
            vec![1.0; drawn.len()]
        };
        let expected = text.over(&under, None, &|pixel| veil[pixel], order, &[true]);
        // A gradient's colour is rounded once more.
        let steps = STEPS + i32::from(pipeline.contains("Gradient"));
        assert_alike(pipeline, &drawn, expected, steps);
    }
}

/// A frame repainted in part, across a glyph, shows what the whole frame does.
///
/// Red-check: leave the text of a partial frame unsettled (`StripedText::settle` over its rects in
/// `FramePainter::render_with_load`) and the glyph is gray beside the blot.
/// ```diff
/// src/painter.rs
/// -                let parts = partial_rects.iter().map(PartialRectRun::part);
/// -                StripedText::settle(order, items, parts);
/// ```
#[test]
fn a_partial_frame_draws_text_as_the_whole_frame_does() {
    let Some(mut window) = window() else {
        return;
    };
    let damage = blot().expand(8.0);
    let before: Paints = |page| {
        page.picture(|canvas, text| {
            canvas.draw_rect(card(), &paper());
            text(canvas);
        });
    };
    let after: Paints = |page| {
        page.picture(|canvas, text| {
            canvas.draw_rect(card(), &paper());
            text(canvas);
            canvas.draw_rect(blot(), &Paint::fill(INK));
        });
    };
    let text = Text::new("R", INK);
    let order = Some(SubpixelOrder::Rgb);
    for background in [opaque(), transparent()] {
        let scene = window.scene(background, Some(&text), before);
        window.draw(&scene, order);
        // Into the retained target, so that the next frame can be partial.
        window
            .capture
            .mark_dirty(Rect::from_ltrb(0.0, 0.0, 1.0, 1.0));
        window.capture.render_scene(&scene).expect("a frame");

        let scene = window.scene(background, Some(&text), after);
        window.capture.mark_dirty(damage);
        window.capture.render_scene(&scene).expect("a frame");
        let plan = window.capture.last_plan();
        assert!(
            matches!(plan, Some(FramePlan::RetainedPartial(_))),
            "the frame is partial: {plan:?}"
        );
        let partial = window.pixels();
        let whole = window.draw(&scene, order);
        assert_alike("the partial frame", &partial, whole.clone(), 0);
        let grays = window.draw(&scene, None);
        let beside_the_blot = |pixels: &[[u8; 4]]| {
            let shown = |index: usize| {
                let (x, y) = (index as u32 % SIZE, index as u32 / SIZE);
                let pixel = Point::new(f64::from(x) + 0.5, f64::from(y) + 0.5);
                damage.contains(pixel) && !blot().contains(pixel)
            };
            let kept = pixels.iter().enumerate().filter(|(index, _)| shown(*index));
            kept.map(|(_, pixel)| *pixel).collect::<Vec<_>>()
        };
        assert_ne!(
            beside_the_blot(&whole),
            beside_the_blot(&grays),
            "the frame repaints text in stripes"
        );
    }
}

/// A glyph that takes no stripes, whatever its kind, draws in the stripes' pipeline what it
/// draws in its own: one beside striped text in one frame is that of a display without stripes.
#[test]
fn the_grays_of_a_striped_window_are_those_of_any() {
    let Some(mut window) = window() else {
        return;
    };
    let paint: Paints = |page| {
        page.picture(|canvas, text| {
            text(canvas);
            let turned = Text::new("Rg", INK);
            canvas.save();
            canvas.translate(50.0, -20.0);
            canvas.rotate(0.3);
            canvas.draw_paragraph(&turned.paragraph, Offset::ZERO, Color::rgb(200, 40, 40));
            canvas.restore();
            let shadowed = Text::new("S", INK);
            canvas.draw_paragraph_shadow(
                &shadowed.paragraph,
                Offset::new(70.25, 50.0),
                Color::BLACK,
                BlurSigma::ZERO,
            );
            let fonts = FontCollection::new();
            fonts
                .register_font(colrv1_gradient_font())
                .expect("a generated font registers");
            let style = TextStyle::new()
                .with_font_family("ColrTest")
                .with_font_size(20.0);
            let image = shaped_paragraph(&fonts, TextSpan::styled("A", style));
            canvas.draw_paragraph(&image, Offset::new(4.5, 60.0), INK);
            let wide = Text::new("g", Color::display_p3(1.0, 0.0, 0.0, 1.0));
            canvas.save();
            canvas.translate(4.0, 4.0);
            canvas.rotate(0.3);
            canvas.draw_paragraph(&wide.paragraph, Offset::ZERO, wide.color);
            canvas.restore();
        });
    };
    let text = Text::new("R", INK);
    let grays = window.frame(opaque(), Some(&text), paint, None);
    let drawn = window.frame(opaque(), Some(&text), paint, Some(SubpixelOrder::Rgb));
    let blank = window.frame(opaque(), None, |_| {}, None);
    let (mut inked, mut striped) = (0, 0);
    for (index, (drawn, gray)) in drawn.iter().zip(&grays).enumerate() {
        let (x, y) = (index as u32 % SIZE, index as u32 / SIZE);
        if (28..48).contains(&x) && (30..58).contains(&y) {
            striped += u32::from(drawn != gray);
            continue;
        }
        inked += u32::from(*gray != blank[index]);
        let is_alike = drawn.iter().zip(gray).all(|(&a, &b)| a.abs_diff(b) <= 1);
        assert!(
            is_alike,
            "{drawn:?} at ({x}, {y}), {gray:?} without stripes"
        );
    }
    assert!(inked > 200, "the other glyphs are drawn: {inked}");
    assert!(striped > 20, "the text is in stripes: {striped}");
}

/// One kept recording gives stripes over an opaque background and grays over a transparent
/// one, and nothing is rasterized for the change.
#[test]
fn a_kept_recording_takes_stripes_by_the_place_it_is_replayed_in() {
    let Some(mut window) = window() else {
        return;
    };
    let paint: Paints = |page| page.picture(|canvas, text| text(canvas));
    let text = Text::new("R", INK);
    let order = SubpixelOrder::Rgb;
    let scene = window.scene(opaque(), Some(&text), paint);
    let mut striped = Vec::new();
    for _ in 0..=DRAWS_TO_ADMIT {
        striped = window.draw(&scene, Some(order));
    }
    assert_eq!(window.capture.recording_cache_work().0, 1, "it is kept");
    let paper = vec![[250, 246, 235, 255]; striped.len()];
    let expected = text.over(&paper, None, &unveiled, order, &[true]);
    assert_alike("over an opaque window", &striped, expected, STEPS);

    let misses = window.capture.glyph_churn().misses;
    let mut over = |background| {
        window.owner.writer().set_background(background);
        window
            .owner
            .apply(SurfaceKey::new((SIZE, SIZE), SurfaceGeneration::ZERO))
            .expect("the scene applies");
        Scene::from_version(window.owner.current().clone())
    };
    let (clear, again) = (over(transparent()), over(opaque()));
    let gray = window.draw(&clear, Some(order));
    let expected = text.over(&vec![[0; 4]; gray.len()], None, &unveiled, order, &[false]);
    // The oracle blends straight colours over nothing: it is told the premultiplied one.
    let pixels: Pixels = expected
        .pixels
        .iter()
        .map(|&[.., alpha]| {
            let [red, green, blue, _] = INK.to_rgba8();
            let of = |c: u8| (f64::from(c) * f64::from(alpha) / 255.0).round() as u8;
            [of(red), of(green), of(blue), alpha]
        })
        .collect();
    let premultiplied = Expected { pixels, ..expected };
    assert_alike("over a transparent window", &gray, premultiplied, STEPS);
    let back = window.draw(&again, Some(order));
    assert_alike("over an opaque window again", &back, striped, 0);
    assert_eq!(window.capture.recording_cache_work().0, 1, "it is kept");
    assert_eq!(
        window.capture.glyph_churn().misses,
        misses,
        "nothing is rasterized again"
    );

    // A display without stripes asks for a recording of its own.
    let grays = window.draw(&again, None);
    let expected = text.over(&paper, None, &unveiled, order, &[false]);
    assert_alike("without stripes", &grays, expected, STEPS);
}
