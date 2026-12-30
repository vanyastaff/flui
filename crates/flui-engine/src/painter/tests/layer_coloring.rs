//! The quad that shows a layer, or what an image filter makes, applies the last of its colour filters,
//! which so takes no pass and no target of its own (ADR-0429 §4).

use super::{
    clip_frames::{Rendered, Stage},
    held_draws::{SIZE, farthest},
    *,
};
use crate::record::command_ir::{
    GammaDirection, ImageFilterPass, ImageFilterSpec, LayerFilter, LayerFilterChain,
};
use flui_foundation::geometry::RRect;
use flui_painting::{
    paint::{BlendMode, Clip, ColorMatrix, FilterAmount, Paint, UnitAmount},
    styling::Color,
};

/// What lies under a layer: opaque, translucent and clear pixels, and the edge of a curve.
fn content(painter: &mut FramePainter, area: Rect<f64>) {
    let inner = area.inflate(-5.0, -5.0);
    painter.draw_rrect(
        RRect::from_rect_circular(inner, 9.0),
        &Paint::fill(Color::rgb(210, 90, 40)),
    );
    let half = Rect::from_xywh(
        inner.left(),
        inner.top(),
        inner.width(),
        inner.height() / 2.0,
    );
    painter.draw_rect(half, &Paint::fill(Color::rgba(30, 60, 220, 120)));
}

fn ground(painter: &mut FramePainter) {
    let whole = Rect::from_xywh(0.0, 0.0, f64::from(SIZE.0), f64::from(SIZE.1));
    painter.draw_rect(whole, &Paint::fill(Color::rgb(90, 130, 170)));
}

/// `filters` with two matrices after them that change nothing: the quad takes the second, and every
/// one of `filters` is drawn by a pass.
fn in_passes(filters: &LayerFilterChain) -> LayerFilterChain {
    let nothing = LayerFilter::ColorMatrix(ColorMatrix::identity());
    filters.iter().copied().chain([nothing; 2]).collect()
}

fn saturation(amount: f32) -> LayerFilter {
    LayerFilter::ColorMatrix(ColorMatrix::saturation(FilterAmount::new(amount)))
}

/// Every kind of filter, alone and after another, under no clip, a rounded one and a turned one, shows
/// what its own pass shows, and takes a pass less where the quad applies the whole chain.
///
/// Red-check: leave `coloring` out of the quad `PendingOpacityLayer::placed_quads` answers, or
/// take a matrix and leave the blend before it out.
///
/// ```diff
/// src/record/command_ir/external.rs
/// -        PlacedQuad::of(self.bounds, over, coloring.faded(self.opacity), on)
/// +        let _ = coloring;
/// +        PlacedQuad::of(self.bounds, over, ImageColoring::PLAIN.faded(self.opacity), on)
/// ```
///
/// ```diff
/// src/record/image_source.rs
/// -                    ImageSourceFilter::mode_then_matrix(color, blend_mode, &matrix)
/// +                    ImageSourceFilter::matrix(&matrix)
/// ```
#[test]
fn a_quad_filters_a_layer_as_a_pass_of_its_own_does() {
    let mut chains: Vec<LayerFilterChain> = vec![
        smallvec::smallvec![saturation(0.3)],
        // Colours what the layer leaves clear.
        smallvec::smallvec![LayerFilter::ColorMatrix(ColorMatrix::new([
            0.5, 0.0, 0.0, 0.0, 0.2, 0.0, 0.5, 0.0, 0.0, 0.1, 0.0, 0.0, 0.5, 0.0, 0.0, 0.0, 0.0,
            0.0, 0.5, 0.4,
        ]))],
        smallvec::smallvec![LayerFilter::Gamma(GammaDirection::SrgbToLinear)],
        smallvec::smallvec![LayerFilter::Gamma(GammaDirection::LinearToSrgb)],
        smallvec::smallvec![
            LayerFilter::Gamma(GammaDirection::SrgbToLinear),
            saturation(0.0)
        ],
    ];
    for alpha in [1.0, 0.55, 0.0] {
        for &blend_mode in flui_painting::testing::EVERY_BLEND_MODE {
            let mode = LayerFilter::Mode {
                color: [0.8, 0.2, 0.35, alpha],
                blend_mode,
            };
            chains.push(smallvec::smallvec![mode]);
        }
        let mode = LayerFilter::Mode {
            color: [0.8, 0.2, 0.35, alpha],
            blend_mode: BlendMode::SrcAtop,
        };
        chains.push(smallvec::smallvec![mode, saturation(0.3)]);
    }
    let mut stage = Stage::new(SIZE);
    let area = Rect::from_xywh(12.0, 10.0, 52.0, 44.0);
    for filters in &chains {
        for clip in 0..3 {
            let mut shown = |filters: LayerFilterChain| -> Rendered {
                let frame = stage.frame(|painter| {
                    ground(painter);
                    painter.save();
                    let inner = RRect::from_rect_circular(area.inflate(-3.0, -3.0), 12.0);
                    match clip {
                        1 => painter.clip_rrect(inner, Clip::AntiAlias),
                        2 => {
                            painter.rotate(0.05);
                            painter.clip_rect(area.inflate(-3.0, -3.0), Clip::AntiAlias);
                        }
                        _ => {}
                    }
                    painter.save_layer_with_filter_stages(Some(area), filters);
                    content(painter, area);
                    painter.restore_layer();
                    painter.restore();
                });
                frame.expect("the frame renders")
            };
            let (quad, passes) = (shown(filters.clone()), shown(in_passes(filters)));
            let worst = farthest(&quad.pixels, &passes.pixels);
            assert!(worst.0 <= 1, "{filters:?} under {clip}: {worst:?} apart");
            // A mask cuts what colours clear pixels under the turned clip: a composite of its own.
            let is_all_the_quads =
                filters.len() == 1 || matches!(filters[0], LayerFilter::Mode { .. });
            let most = passes.work.render_passes - u64::from(clip != 2 && is_all_the_quads);
            assert!(
                quad.work.render_passes <= most,
                "{filters:?} under {clip}: {} passes",
                quad.work.render_passes
            );
        }
    }
}

/// A page of layers of other filters is one target and one pass over the page.
///
/// Red-check: drop `coloring` where two layers join (`layer_share::join`).
///
/// ```diff
/// src/record/layer_share.rs
///      two.shared = Some(SharedTarget::Of(earlier));
/// +    two.coloring = None;
/// ```
#[test]
fn a_page_of_filtered_layers_takes_two_passes() {
    let mut stage = Stage::new(SIZE);
    let mut page = |filter: fn(u32) -> LayerFilter, apart: bool| {
        let frame = stage.frame(|painter| {
            painter
                .replay_resources
                .frame_graph_mut()
                .keeps_composites_apart = apart;
            ground(painter);
            for at in 0..8 {
                let place = (
                    f64::from(at % 4) * 24.0 + 2.0,
                    f64::from(at / 4) * 24.0 + 2.0,
                );
                let area = Rect::from_xywh(place.0, place.1, 22.0, 22.0);
                painter.save_layer_with_filter(Some(area), filter(at));
                content(painter, area);
                painter.restore_layer();
            }
        });
        frame.expect("the frame renders")
    };
    let filters: [fn(u32) -> LayerFilter; 2] = [
        |at| saturation(at as f32 / 8.0),
        |at| LayerFilter::Mode {
            color: [at as f32 / 8.0, 0.5, 0.2, 0.6],
            blend_mode: BlendMode::Color,
        },
    ];
    for filter in filters {
        let (shared, apart) = (page(filter, false), page(filter, true));
        let worst = farthest(&shared.pixels, &apart.pixels);
        assert!(worst.0 <= 1, "{worst:?} apart");
        assert_eq!(shared.work.render_passes, 2);
    }
}

/// A matrix of colours after a blur is applied by the quad that shows the blur, unless it colours what
/// the blur leaves clear, which is more than the blur's texture holds.
///
/// Red-check: leave the test of transparent black out of `FilterOp::color_in_its_quad`.
///
/// ```diff
/// src/record/command_ir/external.rs
/// -        if matrix.modifies_transparent_black() {
/// -            return;
/// -        }
/// ```
#[test]
fn a_matrix_after_a_blur_is_the_quads_unless_it_colours_transparency() {
    let half = ColorMatrix::opacity(UnitAmount::new(0.5));
    let gray = ColorMatrix::grayscale();
    let filled = ColorMatrix::new([
        1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.3, 0.0, 0.0, 0.0,
        1.0, 0.25,
    ]);
    let mut stage = Stage::new(SIZE);
    let area = Rect::from_xywh(20.0, 16.0, 40.0, 32.0);
    for (matrix, is_the_quads) in [(gray, true), (half, true), (filled, false)] {
        let mut shown = |tail: &[ColorMatrix]| {
            let blur = ImageFilterPass::Blur {
                sigma_x: 3.0,
                sigma_y: 3.0,
                correlation: 0.0,
                tile_mode: flui_painting::paint::TileMode::Decal,
            };
            let steps = tail.iter().copied().map(ImageFilterPass::ColorMatrix);
            let chain = std::iter::once(blur).chain(steps).collect();
            let frame = stage.frame(|painter| {
                ground(painter);
                painter.save_layer_with_image_filter(ImageFilterSpec::Chain(chain));
                content(painter, area);
                painter.restore_layer();
            });
            frame.expect("the frame renders")
        };
        let blurred = shown(&[]).work.render_passes;
        let filtered = shown(&[matrix]);
        let in_passes = shown(&[matrix, ColorMatrix::identity()]);
        let worst = farthest(&filtered.pixels, &in_passes.pixels);
        assert!(worst.0 <= 1, "{matrix:?}: {worst:?} apart");
        if is_the_quads {
            assert_eq!(filtered.work.render_passes, blurred, "{matrix:?}");
        } else {
            assert!(filtered.work.render_passes > blurred, "{matrix:?}");
        }
    }
}
