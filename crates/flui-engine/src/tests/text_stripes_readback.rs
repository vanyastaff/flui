//! Text in the stripes of its display (ADR-0526): a glyph on an opaque place takes a coverage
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
    BackdropFilterLayer, BoundaryContent, Chunk, ContentBuilder, Effect, ImageFilterLayer, Scene,
    SceneBackground, SceneOp, SceneOwner, SurfaceKey,
};
use flui_painting::{
    BlurSigma, Canvas, FontCollection, ShapedParagraph,
    glyphs::{FontRasterizer, GlyphRasterizer},
    paint::{BlendMode, ColorMatrix, ImageFilter, Paint, Path},
    styling::{Color, LinearGradient, OpaqueColor},
    testing::colrv1_gradient_font,
    typography::{TextSpan, TextStyle},
};
use flui_platform::SubpixelOrder;

use crate::{
    frame::damage::FramePlan,
    headless::{HeadlessRenderer, RetainedCapture},
    record::cache::admission::DRAWS_TO_ADMIT,
    resources::glyph_coverage::CoverageTable,
    tests::support::shaped_paragraph,
};

const SIZE: u32 = 96;

/// How far a channel may lie from the oracle's: a blend is rounded once by the target, and a
/// group once more.
const STEPS: i32 = 2;

type Pixels = Vec<[u8; 4]>;

fn roboto() -> FontCollection {
    let fonts = FontCollection::new();
    fonts
        .register_font(include_bytes!(
            "../../../flui-painting/assets/fonts/Roboto-Regular.ttf"
        ))
        .expect("Roboto registers");
    fonts
}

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

    fn at(mut self, x: f64, y: f64) -> Self {
        self.at = Offset::new(x, y);
        self
    }

    /// Draws the text over `ground`, seen through `opacity`, as a display of `order` shows it:
    /// what an opaque place inside a group of that opacity holds once the group is composited.
    /// `None` draws grays, and `striped` says by glyph which one takes the stripes.
    fn over(
        &self,
        under: &[[u8; 4]],
        ground: Option<[u8; 3]>,
        opacity: f64,
        order: SubpixelOrder,
        striped: &[bool],
    ) -> Pixels {
        let table = CoverageTable::skia_default();
        let corrected = |coverage: u8, light: u8| {
            f64::from(table.row(usize::from(light >> 5))[usize::from(coverage)]) / 255.0
        };
        let [red, green, blue, opaque] = self.color.to_rgba8();
        let ink = [red, green, blue];
        let luma =
            (0.2126 * f64::from(ink[0]) + 0.7152 * f64::from(ink[1]) + 0.0722 * f64::from(ink[2]))
                .round() as u8;
        let mut rasterizer = FontRasterizer::new();
        let mut shown: Vec<[f64; 4]> = under.iter().map(|p| p.map(f64::from)).collect();
        let mut drawn = 0;
        for run in self.paragraph.runs() {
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
                    let pixel = &mut shown[y as usize * SIZE as usize + x as usize];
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
                            f64::from(middle) / 255.0,
                        ]
                    } else {
                        [corrected(mask.data()[texel as usize], luma); 4]
                    };
                    let alpha = covered.map(|c| c * f64::from(opaque) / 255.0);
                    for channel in 0..3 {
                        let from = ground.map_or(pixel[channel], |g| f64::from(g[channel]));
                        pixel[channel] +=
                            opacity * alpha[channel] * (f64::from(ink[channel]) - from);
                    }
                    pixel[3] += alpha[3] * opacity * (255.0 - pixel[3]);
                }
            }
        }
        assert_eq!(drawn, striped.len(), "a word for each glyph");
        shown
            .into_iter()
            .map(|p| p.map(|channel| channel.round() as u8))
            .collect()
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
    fn open(&mut self, effect: impl Into<Effect>) {
        self.content
            .push_effect(effect, RenderId::new(3), self.ordinal);
        self.ordinal += 1;
    }

    fn close(&mut self) {
        self.content.pop_effect();
    }
}

type Paints = fn(&mut Page<'_>);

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
            .apply(SurfaceKey {
                size: (SIZE, SIZE),
                generation: SurfaceGeneration::ZERO,
            })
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

#[track_caller]
fn assert_alike(name: &str, drawn: &[[u8; 4]], expected: &[[u8; 4]], steps: i32) {
    for (index, (drawn, expected)) in drawn.iter().zip(expected).enumerate() {
        let off = drawn
            .iter()
            .zip(expected)
            .any(|(&a, &b)| (i32::from(a) - i32::from(b)).abs() > steps);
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

fn paper() -> Paint {
    Paint::fill(PAPER)
}

fn in_mode(mode: BlendMode) -> Paint {
    Paint::fill(Color::rgb(90, 120, 60)).with_blend_mode(mode)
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
    ImageFilter::matrix(ColorMatrix::hue_rotate(90.0))
}

/// What a page shows of its text on a display with stripes.
enum Shown {
    /// The oracle's blend by channel.
    Stripes,
    /// That of an opaque place of [`PAPER`] in a group of this opacity.
    StripesIn(f64),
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
    shown: Shown,
}

fn case(name: &'static str, background: SceneBackground, shown: Shown, paint: Paints) -> Case {
    Case {
        name,
        background,
        text: Text::new("R", INK),
        paint,
        shown,
    }
}

/// Where a glyph's place is opaque and shown pixel for pixel.
fn opaque_places() -> Vec<Case> {
    use Shown::{Mixed, Stripes, StripesIn};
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
                page.open(BackdropFilterLayer::new(
                    shifted_hues(),
                    BlendMode::SrcOver,
                    beside,
                ));
                page.close();
            },
        ),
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
    use Shown::Grays;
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
                let mut half = Path::new();
                half.move_to(Point::new(16.0, 20.0));
                half.line_to(Point::new(80.0, 20.0));
                half.line_to(Point::new(16.0, 72.0));
                half.close();
                canvas.save();
                canvas.clip_path(&half);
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
            page.open(ImageFilterLayer::new(ImageFilter::blur(1.0)));
            page.picture(|canvas, text| {
                canvas.draw_rect(card(), &paper());
                text(canvas);
            });
            page.close();
        }),
        case("text under a filtered backdrop", opaque(), Grays, |page| {
            page.picture(|canvas, text| text(canvas));
            page.open(BackdropFilterLayer::new(
                shifted_hues(),
                BlendMode::SrcOver,
                card(),
            ));
            page.close();
        }),
        case("text under a shape in Hue", opaque(), Grays, |page| {
            page.picture(|canvas, text| {
                text(canvas);
                canvas.draw_rect(card(), &in_mode(BlendMode::Hue));
            });
        }),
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
            shown,
        } in opaque_places().into_iter().chain(other_places())
        {
            let grays = window.frame(background, Some(&text), paint, None);
            let drawn = window.frame(background, Some(&text), paint, Some(order));
            let under = window.frame(background, None, paint, Some(order));
            assert_ne!(grays, under, "{name}: the text is seen");
            let expected = match shown {
                Shown::Stripes => text.over(&under, None, 1.0, order, &[true]),
                Shown::StripesIn(opacity) => {
                    let [red, green, blue, _] = PAPER.to_rgba8();
                    let ground = Some([red, green, blue]);
                    text.over(&under, ground, opacity, order, &[true])
                }
                Shown::Mixed(glyphs) => text.over(&under, None, 1.0, order, glyphs),
                Shown::Grays => grays,
            };
            assert_alike(name, &drawn, &expected, STEPS);
        }
    }
}

/// The compact shaders of the early-Z pass, with a clip and without one, and the gradients'
/// shader draw the stripes the instanced shader does.
#[test]
fn each_glyph_shader_draws_the_stripes() {
    let sheet: Paints = |page| {
        page.picture(|canvas, text| {
            canvas.draw_rect(Rect::from_ltrb(0.0, 0.0, 96.0, 96.0), &paper());
            text(canvas);
        });
    };
    let clipped: Paints = |page| {
        page.picture(|canvas, text| {
            canvas.draw_rect(Rect::from_ltrb(0.0, 0.0, 96.0, 96.0), &paper());
            canvas.clip_rrect(RRect::from_rect_circular(card(), 10.0));
            text(canvas);
        });
    };
    let plain = Text::new("R", INK);
    let gradient = Text::in_gradient("R", INK);
    for (name, text, paint, is_compact) in [
        ("over a sheet", &plain, sheet, true),
        ("over a sheet, clipped", &plain, clipped, true),
        ("in a gradient", &gradient, sheet, false),
    ] {
        // Each on a painter of its own, which remembers a compact glyph.
        let Some(mut window) = window() else {
            return;
        };
        let order = SubpixelOrder::Rgb;
        let under = window.frame(transparent(), None, paint, Some(order));
        let drawn = window.frame(transparent(), Some(text), paint, Some(order));
        let compact = window.capture.painter_mut().compact_glyphs_drawn();
        assert_eq!(compact, is_compact, "{name}: the shader");
        let expected = text.over(&under, None, 1.0, order, &[true]);
        assert_alike(name, &drawn, &expected, STEPS + i32::from(!is_compact));
    }
}

/// A frame repainted in part, across a glyph, shows what the whole frame does.
#[test]
fn a_partial_frame_draws_text_as_the_whole_frame_does() {
    let Some(mut window) = window() else {
        return;
    };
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
            canvas.draw_rect(Rect::from_ltrb(36.0, 40.0, 44.0, 48.0), &Paint::fill(INK));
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
        window
            .capture
            .mark_dirty(Rect::from_ltrb(36.0, 40.0, 44.0, 48.0));
        window.capture.render_scene(&scene).expect("a frame");
        let plan = window.capture.last_plan();
        assert!(
            matches!(plan, Some(FramePlan::RetainedPartial(_))),
            "the frame is partial: {plan:?}"
        );
        let partial = window.pixels();
        let whole = window.draw(&scene, order);
        assert_alike("the partial frame", &partial, &whole, 0);
        let grays = window.draw(&scene, None);
        assert_ne!(whole, grays, "the text is in stripes");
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
    let expected = text.over(&paper, None, 1.0, order, &[true]);
    assert_alike("over an opaque window", &striped, &expected, STEPS);

    let misses = window.capture.glyph_churn().misses;
    let mut over = |background| {
        window.owner.writer().set_background(background);
        window
            .owner
            .apply(SurfaceKey {
                size: (SIZE, SIZE),
                generation: SurfaceGeneration::ZERO,
            })
            .expect("the scene applies");
        Scene::from_version(window.owner.current().clone())
    };
    let (clear, again) = (over(transparent()), over(opaque()));
    let gray = window.draw(&clear, Some(order));
    let expected = text.over(&vec![[0; 4]; gray.len()], None, 1.0, order, &[false]);
    // The oracle blends straight colours over nothing: it is told the premultiplied one.
    let premultiplied: Pixels = expected
        .iter()
        .map(|&[.., alpha]| {
            let [red, green, blue, _] = INK.to_rgba8();
            let of = |c: u8| (f64::from(c) * f64::from(alpha) / 255.0).round() as u8;
            [of(red), of(green), of(blue), alpha]
        })
        .collect();
    assert_alike("over a transparent window", &gray, &premultiplied, STEPS);
    let back = window.draw(&again, Some(order));
    assert_alike("over an opaque window again", &back, &striped, 0);
    assert_eq!(window.capture.recording_cache_work().0, 1, "it is kept");
    assert_eq!(
        window.capture.glyph_churn().misses,
        misses,
        "nothing is rasterized again"
    );

    // A display without stripes asks for a recording of its own.
    let grays = window.draw(&again, None);
    let expected = text.over(&paper, None, 1.0, order, &[false]);
    assert_alike("without stripes", &grays, &expected, STEPS);
}
