//! Pages of cards that a program masks: what they cost, and what is shown of one whose program is refused.

use super::{
    clip_frames::{Rendered, Stage},
    held_draws::{SIZE, farthest},
    shown_contents::frame,
    *,
};
use flui_painting::{
    paint::{
        BlendMode, FragmentProgram, FragmentShader, ImageShader, ImageSlot, Paint, Shader, TileMode,
    },
    styling::Color,
};

/// How a card is mixed by its mask: by the blender, with a copy of what is under it, and by a shader of
/// one source.
const MODES: [BlendMode; 7] = [
    BlendMode::DstIn,
    BlendMode::SrcIn,
    BlendMode::Modulate,
    BlendMode::SrcOver,
    BlendMode::Overlay,
    BlendMode::Multiply,
    BlendMode::Luminosity,
];

/// A program that fades from one side to the other.
fn fade() -> Shader {
    let source = "fn flui_fragment(_fc: vec2<f32>, uv: vec2<f32>) -> vec4<f32> \
                  { return vec4<f32>(uv.x); }";
    let program = FragmentProgram::try_new("fade", source, 0).expect("a valid program");
    Shader::fragment(program.shader())
}

/// A program that reads an image it is not given.
fn refused() -> Shader {
    let source = "fn flui_fragment(_fc: vec2<f32>, uv: vec2<f32>) -> vec4<f32> \
                  { return flui_image(0u, uv); }";
    let program = FragmentProgram::try_new("refused", source, 0).expect("a valid program");
    let missing = ImageShader::new(TileMode::Clamp, TileMode::Clamp);
    let shader: FragmentShader = (program.shader())
        .try_image(ImageSlot::SLOT_0, missing)
        .expect("the program has the slot");
    Shader::fragment(shader)
}

fn masked(
    painter: &mut FramePainter,
    area: Rect<f64>,
    (mask, mode): (&Shader, BlendMode),
    inner: impl FnOnce(&mut FramePainter),
) {
    assert!(
        painter
            .begin_shader_mask(area, mask)
            .expect("the mask begins")
    );
    painter.draw_rect(area, &Paint::fill(Color::rgb(200, 90, 40)));
    inner(painter);
    (painter.end_shader_mask(area, mask, mode)).expect("the mask ends");
}

/// The card `at` of a page of rows of four, which touches the next.
fn card(at: u32) -> Rect<f64> {
    let (column, row) = (f64::from(at % 4), f64::from(at / 4));
    Rect::from_xywh(column * 40.0, row * 30.0, 40.0, 30.0)
}

fn ground(painter: &mut FramePainter) {
    let whole = Rect::from_xywh(0.0, 0.0, f64::from(SIZE.0), f64::from(SIZE.1));
    painter.draw_rect(whole, &Paint::fill(Color::rgb(90, 160, 220)));
}

fn work_of(frame: &Rendered) -> (u64, u64) {
    (frame.work.render_passes, frame.work.texture_copies)
}

/// Cards that touch, each masked by a program, share one texture and look as each in its own. A mask that is mixed with
/// a copy of its card has a layer of its own, which shares as the cards do.
///
/// Red-check: say that a mask changes no pixel beside its box, so that nothing cuts it to its card, leave each
/// fill of a mask in passes of its own, or the card of a mask in a target of its own.
/// ```diff
/// src/record/ink.rs
/// -ShaderFillGeometry::Box if fill.is_mask() => {
/// +ShaderFillGeometry::Box if fill.is_mask() && false => {
/// ```
/// ```diff
/// src/record/command_ir/shader_fills.rs
/// -if !blends_in_place {
/// +if self.is_mask() || !blends_in_place {
/// ```
/// ```diff
/// src/record/layer_share.rs
/// -&& pixels_of(layer.target()).meets(on.pixels)
/// +&& pixels_of(layer.target()).meets(on.pixels)
/// +&& !layer.final_segment.shader_fills.iter().any(|fill| fill.is_mask())
/// ```
#[test]
fn cards_masked_by_a_program_share_their_passes() {
    let mask = fade();
    for two in [false, true] {
        let Some(mut stage) = Stage::with_two_blend_sources(two, SIZE) else {
            continue;
        };
        for mode in MODES {
            let mut page = |apart: bool| {
                frame(&mut stage, apart, |painter| {
                    ground(painter);
                    for at in 0..16 {
                        masked(painter, card(at), (&mask, mode), |_| {});
                    }
                })
            };
            let (own, shared) = (page(true), page(false));
            let worst = farthest(&own.pixels, &shared.pixels);
            assert!(worst.0 <= 1, "{mode:?}: {worst:?} levels off, x, y");
            let expected = match mode {
                BlendMode::Multiply if two => (3, 0),
                BlendMode::Overlay | BlendMode::Multiply | BlendMode::Luminosity => (4, 1),
                _ => (2, 0),
            };
            assert_eq!(work_of(&shared), expected, "{mode:?}, two sources {two}");
        }
    }
}

/// What a refused mask is to hide is not shown, and no more than that: the cards beside it, one of them masked as well,
/// share its texture and are drawn as without it, and so is what lies under it. A layer in the card and a layer around the
/// card change nothing of that, and neither does a mask that is mixed with a copy.
///
/// Red-check: show the layer of a refused mask, show the layer around where the mask has one of its own, or
/// withhold all of the texture.
/// ```diff
/// src/replay/offscreen.rs
/// -graph.withhold_part(content, hidden);
/// +let _ = (graph, content, hidden);
/// ```
/// ```diff
/// src/painter/shader_mask.rs
/// -painter.draw_fragment_mask(bounds, frag, Hides::TheLayerAroundToo, &paint);
/// +painter.draw_fragment_mask(bounds, frag, Hides::ItsLayer, &paint);
/// ```
/// ```diff
/// src/graph/frame.rs
/// -of == content && pixels.meets(PixelBox::of(*output))
/// +of == content && !pixels.is_empty()
/// ```
#[test]
fn a_refused_mask_hides_its_own_card_alone() {
    let mut stage = Stage::new(SIZE);
    let (fade, refused) = (fade(), refused());
    let label = |painter: &mut FramePainter, area: Rect<f64>| {
        painter.save_layer(Some(area), &Paint::fill(Color::BLACK).with_opacity(0.5));
        painter.draw_rect(area, &Paint::fill(Color::WHITE));
        painter.draw_rect(area.inflate(-3.0, -3.0), &Paint::fill(Color::BLACK));
        painter.restore_layer();
    };
    for mode in MODES {
        for is_grouped in [false, true] {
            let mut page = |shows_the_refused: bool| {
                frame(&mut stage, false, |painter| {
                    ground(painter);
                    for at in 0..8 {
                        let area = card(at);
                        if is_grouped {
                            let faded = Paint::fill(Color::BLACK).with_opacity(0.8);
                            painter.save_layer(Some(area), &faded);
                            painter.draw_rect(area.inflate(-16.0, 0.0), &Paint::fill(Color::RED));
                        }
                        match at % 4 {
                            0 => label(painter, area),
                            1 if shows_the_refused => {
                                masked(painter, area, (&refused, mode), |painter| {
                                    label(painter, area.inflate(-8.0, -8.0));
                                });
                            }
                            1 => {}
                            _ => masked(painter, area, (&fade, mode), |painter| {
                                label(painter, area.inflate(-8.0, -8.0));
                            }),
                        }
                        if is_grouped {
                            painter.restore_layer();
                        }
                    }
                })
            };
            let (with, without) = (page(true), page(false));
            let worst = farthest(&with.pixels, &without.pixels);
            let about = format!("{mode:?}, grouped {is_grouped}");
            assert!(worst.0 <= 1, "{about}: {worst:?} levels off, x, y");
        }
    }
}

/// A refused mask that is alone in its target, beside a card with none, is shown as nothing as well and leaves that card
/// be: its quad is wider than the layer it masks, and what it hides is not.
///
/// Red-check: withhold all its quad covers.
/// ```diff
/// src/replay/offscreen.rs
/// -let hidden = mask.pixels.cut_to(held);
/// +let hidden = mask.pixels;
/// ```
#[test]
fn a_refused_mask_leaves_the_card_beside_it_be() {
    let mut stage = Stage::new(SIZE);
    let refused = refused();
    for mode in MODES {
        for (at, beside) in [(0, 1), (1, 0), (1, 5), (5, 1)] {
            let mut page = |shows_the_refused: bool| {
                frame(&mut stage, false, |painter| {
                    ground(painter);
                    let plain = |painter: &mut FramePainter| {
                        let faded = Paint::fill(Color::BLACK).with_opacity(0.5);
                        painter.save_layer(Some(card(beside)), &faded);
                        painter.draw_rect(card(beside), &Paint::fill(Color::WHITE));
                        let inner = card(beside).inflate(-3.0, -3.0);
                        painter.draw_rect(inner, &Paint::fill(Color::BLACK));
                        painter.restore_layer();
                    };
                    if beside < at {
                        plain(painter);
                    }
                    if shows_the_refused {
                        masked(painter, card(at), (&refused, mode), |_| {});
                    }
                    if beside > at {
                        plain(painter);
                    }
                })
            };
            let worst = farthest(&page(true).pixels, &page(false).pixels);
            assert!(worst.0 <= 1, "{mode:?} {at} {beside}: {worst:?}");
        }
    }
}
