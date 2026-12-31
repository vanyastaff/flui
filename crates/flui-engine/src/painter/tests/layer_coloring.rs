//! The quad that shows a layer applies all of its colour filters, and the one that shows what an image
//! filter makes the matrices that end it, which so take no pass and no target of their own (ADR-0429 §4).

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
    paint::{BlendMode, Clip, ColorLut, ColorMatrix, FilterAmount, Paint, UnitAmount},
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

/// `filters` with two gammas after them that undo each other: the quad runs a chain where it would run
/// one filter.
fn in_a_chain(filters: &LayerFilterChain) -> LayerFilterChain {
    let nothing = [GammaDirection::SrgbToLinear, GammaDirection::LinearToSrgb];
    let nothing = nothing.map(LayerFilter::Gamma);
    filters.iter().copied().chain(nothing).collect()
}

/// Draws `content` through `filters`, each on a layer of its own. A layer that takes the place of what is
/// under it lies between each two of them, so they stay apart.
fn one_in_another(painter: &mut FramePainter, area: Rect<f64>, filters: &[LayerFilter]) {
    let apart = Paint::fill(Color::WHITE).with_blend_mode(BlendMode::Src);
    for (at, filter) in filters.iter().rev().enumerate() {
        if at > 0 {
            painter.save_layer(Some(area), &apart);
        }
        painter.save_layer_with_filter(Some(area), *filter);
    }
    content(painter, area);
    for _ in 0..filters.len() * 2 - 1 {
        painter.restore_layer();
    }
}

fn saturation(amount: f32) -> LayerFilter {
    LayerFilter::ColorMatrix(ColorMatrix::saturation(FilterAmount::new(amount)))
}

/// Every kind of filter, alone and after another, under no clip, a rounded one and a turned one, shows
/// what a chain and what layers of one filter each show, and takes no pass.
///
/// Red-check: leave `coloring` out of the quad `PendingOpacityLayer::placed_quads` answers, take a matrix and
/// leave the blend before it out, or take the alpha of what filters make for the alpha of the layer.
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
/// -            return smallvec![Self::mode_then_matrix(*color, *blend_mode, matrix)];
/// +            return smallvec![Self::matrix(matrix)];
/// ```
///
/// ```diff
/// src/record/image_source.rs
/// -            if let Some(product) = product.filter(|one| before.is_empty() || !one.alpha_only) {
/// +            if let Some(product) = product {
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
        let [atop, over] = [BlendMode::SrcAtop, BlendMode::SrcOver].map(|blend_mode| {
            let color = [0.8, 0.2, 0.35, alpha];
            LayerFilter::Mode { color, blend_mode }
        });
        // A matrix after a matrix, after a blend, and after one that leaves the unit range.
        chains.push(smallvec::smallvec![atop, saturation(0.3)]);
        chains.push(smallvec::smallvec![over, saturation(0.3)]);
        chains.push(smallvec::smallvec![
            saturation(2.5),
            over,
            saturation(0.3),
            atop
        ]);
        chains.push(smallvec::smallvec![saturation(2.5), saturation(0.3)]);
        // What ends a chain with a product is the tint of the quad, or its alpha alone.
        for blend_mode in [
            BlendMode::Modulate,
            BlendMode::DstIn,
            BlendMode::DstOut,
            BlendMode::SrcIn,
        ] {
            let mode = LayerFilter::Mode {
                color: [0.8, 0.2, 0.35, alpha],
                blend_mode,
            };
            let lifted = LayerFilter::ColorMatrix(ColorMatrix::new([
                0.0, 0.9, 0.0, 0.0, 0.1, 0.5, 0.0, 0.5, 0.0, 0.0, 0.0, 0.3, 0.7, 0.0, 0.0, 0.0,
                0.0, 0.0, 0.6, 0.3,
            ]));
            chains.push(smallvec::smallvec![lifted, mode]);
        }
    }
    let mut stage = Stage::new(SIZE);
    let area = Rect::from_xywh(12.0, 10.0, 52.0, 44.0);
    for filters in &chains {
        for clip in 0..3 {
            let mut shown = |draw: &dyn Fn(&mut FramePainter)| -> Rendered {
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
                    draw(painter);
                    painter.restore();
                });
                frame.expect("the frame renders")
            };
            let layer = |painter: &mut FramePainter, filters: LayerFilterChain| {
                painter.save_layer_with_filter_stages(Some(area), filters);
                content(painter, area);
                painter.restore_layer();
            };
            let quad = shown(&|painter| layer(painter, filters.clone()));
            let chain = shown(&|painter| layer(painter, in_a_chain(filters)));
            let apart = shown(&|painter| one_in_another(painter, area, filters));
            for (other, most) in [(chain, 1), (apart, 2)] {
                let worst = farthest(&quad.pixels, &other.pixels);
                assert!(worst.0 <= most, "{filters:?} under {clip}: {worst:?} apart");
            }
            // The layer's and the page's, and the mask of a turned clip that reaches past the content.
            let most = 2 + u64::from(clip == 2);
            let passes = quad.work.render_passes;
            assert!(passes <= most, "{filters:?} under {clip}: {passes} passes");
        }
    }
}

/// A page of layers of other filters, or of chains of them, is one target and one pass over the page.
///
/// Red-check: drop the filters where two layers join (`layer_share::join`).
///
/// ```diff
/// src/record/layer_share.rs
///      two.shared = Some(SharedTarget::Of(earlier));
/// +    two.filters.clear();
/// ```
#[test]
fn a_page_of_filtered_layers_takes_two_passes() {
    let mut stage = Stage::new(SIZE);
    let mut page = |filters: fn(u32) -> LayerFilterChain, apart: bool| {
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
                painter.save_layer_with_filter_stages(Some(area), filters(at));
                content(painter, area);
                painter.restore_layer();
            }
        });
        frame.expect("the frame renders")
    };
    fn tinted(at: u32) -> LayerFilter {
        LayerFilter::Mode {
            color: [at as f32 / 8.0, 0.5, 0.2, 0.6],
            blend_mode: BlendMode::Color,
        }
    }
    let filters: [fn(u32) -> LayerFilterChain; 3] = [
        |at| smallvec::smallvec![saturation(at as f32 / 8.0)],
        |at| smallvec::smallvec![tinted(at)],
        |at| {
            let gamma = LayerFilter::Gamma(GammaDirection::SrgbToLinear);
            smallvec::smallvec![saturation(at as f32 / 8.0), gamma, tinted(at)]
        },
    ];
    for filter in filters {
        let (shared, apart) = (page(filter, false), page(filter, true));
        let worst = farthest(&shared.pixels, &apart.pixels);
        assert!(worst.0 <= 1, "{worst:?} apart");
        assert_eq!(shared.work.render_passes, 2);
    }
}

/// Matrices of colours after a blur are applied by the quad that shows the blur, unless one colours what
/// the blur leaves clear, which is more than the blur's texture holds.
///
/// Red-check: leave the test of transparent black out of `ImageColoring::take_matrices_of`.
///
/// ```diff
/// src/record/image_source.rs
/// -            ImageFilterPass::ColorMatrix(matrix) => !matrix.modifies_transparent_black(),
/// +            ImageFilterPass::ColorMatrix(_) => true,
/// ```
#[test]
fn matrices_after_a_blur_are_the_quads_unless_one_colours_transparency() {
    let half = ColorMatrix::opacity(UnitAmount::new(0.5));
    let gray = ColorMatrix::grayscale();
    let filled = ColorMatrix::new([
        1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.3, 0.0, 0.0, 0.0,
        1.0, 0.25,
    ]);
    let mut stage = Stage::new(SIZE);
    let area = Rect::from_xywh(20.0, 16.0, 40.0, 32.0);
    // No quad applies a table, so the matrices before this one, which changes nothing, are passes.
    let table = std::array::from_fn(|at| (at / 4) as u8);
    let table = ImageFilterPass::Lut(ColorLut::try_from_1d_rgba8(table).expect("a table"));
    for (matrices, own_passes) in [
        (&[gray][..], 0),
        (&[half], 0),
        (&[gray, half], 0),
        (&[filled], 1),
        (&[filled, gray], 1),
        (&[gray, filled], 2),
    ] {
        let mut shown = |matrices: &[ColorMatrix], last: Option<&ImageFilterPass>| {
            let blur = ImageFilterPass::Blur {
                sigma_x: 3.0,
                sigma_y: 3.0,
                correlation: 0.0,
                tile_mode: flui_painting::paint::TileMode::Decal,
            };
            let steps = matrices.iter().copied().map(ImageFilterPass::ColorMatrix);
            let steps = steps.chain(last.cloned());
            let chain = std::iter::once(blur).chain(steps).collect();
            let frame = stage.frame(|painter| {
                ground(painter);
                painter.save_layer_with_image_filter(ImageFilterSpec::Chain(chain));
                content(painter, area);
                painter.restore_layer();
            });
            frame.expect("the frame renders")
        };
        let blurred = shown(&[], None).work.render_passes;
        let filtered = shown(matrices, None);
        let in_passes = shown(matrices, Some(&table));
        let worst = farthest(&filtered.pixels, &in_passes.pixels);
        assert!(worst.0 <= 2, "{matrices:?}: {worst:?} apart");
        let passes = filtered.work.render_passes;
        assert_eq!(passes, blurred + own_passes, "{matrices:?}");
    }
}

/// Groups of filters in one another, with nothing between them, are one quad's while it has room for the filters of
/// all, and past that a layer of their own; what they show is the same.
///
/// Red-check: join them whatever their number.
///
/// ```diff
/// src/painter/layer/restore.rs
/// -            && group.filters.len() + more <= MOST_QUAD_FILTERS
/// +            && group.filters.len() + more <= usize::MAX
/// ```
#[test]
fn filters_past_what_a_quad_holds_take_a_layer_more() {
    let mut stage = Stage::new(SIZE);
    let area = Rect::from_xywh(12.0, 10.0, 52.0, 44.0);
    // The channels move round, so the number that ran is the number of turns. Each may leave the unit range by
    // a little, so no two of them are one matrix.
    let turn = LayerFilter::ColorMatrix(ColorMatrix::new([
        0.0, 1.0, 0.0, 0.0, 0.0001, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0,
        0.0, 1.0, 0.0,
    ]));
    let mut nested = |filters: usize| {
        let frame = stage.frame(|painter| {
            ground(painter);
            for _ in 0..filters {
                painter.save_layer_with_filter(None, turn);
            }
            content(painter, area);
            for _ in 0..filters {
                painter.restore_layer();
            }
        });
        frame.expect("the frame renders")
    };
    let turned = [1, 2, 3].map(&mut nested);
    for (filters, passes) in [(15, 2), (16, 2), (17, 3), (32, 3), (33, 4)] {
        let shown = nested(filters);
        assert_eq!(shown.work.render_passes, passes, "{filters} filters");
        let worst = farthest(&shown.pixels, &turned[(filters - 1) % 3].pixels);
        assert!(worst.0 <= 2, "{filters} filters: {worst:?} apart");
    }
}

/// The colour filters of quads count against the work of a frame, each for the pixels it is applied to, so a small
/// scene cannot ask for hours of it: on the page, and in the input of an image filter.
///
/// Red-check: count none of them.
///
/// ```diff
/// src/replay/flush/external_images.rs
/// -        (ctx.resources).admit_effect_work(work.fold(0, usize::saturating_add))?;
/// +        let _ = work;
/// ```
#[test]
fn colour_filters_count_as_work() {
    let window = (1024, 1024);
    let mut stage = Stage::new(window);
    let area = Rect::from_xywh(0.0, 0.0, 1024.0, 1024.0);
    // 16 stages over 2^20 pixels, 64 times: past the thousand million of a frame.
    let layers = |painter: &mut FramePainter| {
        for _ in 0..64 {
            painter.save_layer_with_filter_stages(
                Some(area),
                smallvec::smallvec![saturation(2.5); 16],
            );
            painter.draw_rect(area, &Paint::fill(Color::rgba(200, 40, 40, 9)));
            painter.restore_layer();
        }
    };
    let in_a_filter = |painter: &mut FramePainter| {
        let blur = ImageFilterPass::Blur {
            sigma_x: 1.0,
            sigma_y: 1.0,
            correlation: 0.0,
            tile_mode: flui_painting::paint::TileMode::Decal,
        };
        painter.save_layer_with_image_filter(ImageFilterSpec::Chain(smallvec::smallvec![blur]));
        layers(painter);
        painter.restore_layer();
    };
    let pages: [&dyn Fn(&mut FramePainter); 2] = [&layers, &in_a_filter];
    for page in pages {
        let refused = stage.frame(page).err().expect("the frame is refused");
        let refused = refused.to_string();
        assert!(
            refused.contains("cumulative effect sampling work"),
            "{refused}"
        );
    }
}
