//! What one effect group adds to a captured frame, by the layer that opens it.
//!
//! The question: how long a layer tree takes from recording to the last readback byte when
//! its picture sits under no effect layer, under one, and under one nested in another, for an
//! opacity group composited with `SrcOver`, `Multiply` and `DstIn`, a colour-filter group and
//! a blur, each at 128 and 512 pixels square. The difference between two depths of one kind
//! is the cost of that group on the adapter that ran it (ADR-0447 §7).
//!
//! The picture is two overlapping rectangles that cover the surface, and no layer has bounds
//! or a clip, so every group's region is the whole surface. Pixel preconditions run outside
//! timing and fail a row whose layer the renderer skipped.
use criterion::Criterion;
use flui_engine::HeadlessRenderer;
use flui_foundation::geometry::{Offset, Rect};
use flui_layer::{
    ColorFilterLayer, ImageFilterLayer, Layer, LayerTree, OffsetLayer, OpacityLayer, PictureLayer,
};
use flui_painting::{
    Canvas,
    paint::{BlendMode, ColorFilter, FilterLength, ImageFilter, Paint},
    styling::Color,
};
use std::hint::black_box;

/// The layer one row nests.
#[derive(Clone, Copy)]
enum Group {
    SrcOver,
    Multiply,
    DstIn,
    Grayscale,
    Blur,
}

impl Group {
    const ALL: [Self; 5] = [
        Self::SrcOver,
        Self::Multiply,
        Self::DstIn,
        Self::Grayscale,
        Self::Blur,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::SrcOver => "srcover",
            Self::Multiply => "multiply",
            Self::DstIn => "dstin",
            Self::Grayscale => "grayscale",
            Self::Blur => "blur",
        }
    }

    fn layer(self) -> Layer {
        match self {
            Self::SrcOver => Layer::from(OpacityLayer::new(0.5)),
            Self::Multiply => Layer::from(OpacityLayer::with_blend(
                0.5,
                Offset::ZERO,
                BlendMode::Multiply,
            )),
            Self::DstIn => Layer::from(OpacityLayer::with_blend(
                1.0,
                Offset::ZERO,
                BlendMode::DstIn,
            )),
            Self::Grayscale => Layer::from(ColorFilterLayer::new(ColorFilter::grayscale())),
            Self::Blur => Layer::from(ImageFilterLayer::new(ImageFilter::blur(FilterLength::new(
                3.0,
            )))),
        }
    }

    /// Whether `left`, a pixel of the blue rectangle, and `seam`, the first red pixel beside
    /// it, are what `depth` of this layer leaves of them over the white surface.
    fn holds(self, depth: u32, left: [u8; 4], seam: [u8; 4]) -> bool {
        if depth == 0 {
            return left == [0, 0, 255, 255] && seam == [255, 0, 0, 255];
        }
        match self {
            // Blue at half alpha, once for each group, over white.
            Self::SrcOver | Self::Multiply => {
                let faded = (255.0 * (1.0 - 0.5_f64.powi(depth.cast_signed()))).round() as u8;
                left[0].abs_diff(faded) <= 2 && left[1].abs_diff(faded) <= 2 && left[2] == 255
            }
            // One group is opaque everywhere, so it keeps the surface and draws nothing. A
            // second one inside it composites into the outer group's empty target, which
            // leaves that group transparent, and the outer one then erases the surface.
            Self::DstIn if depth == 1 => left == [255, 255, 255, 255],
            Self::DstIn => left == [0, 0, 0, 0],
            Self::Grayscale => left[0] == left[1] && left[1] == left[2] && left[0] < 128,
            Self::Blur => seam[0] > 20 && seam[0] < 235 && seam[2] > 20 && seam[2] < 235,
        }
    }
}

/// A red square of `side` pixels with a blue rectangle over its left half.
fn picture(side: u32) -> Layer {
    let mut canvas = Canvas::new();
    let side = f64::from(side);
    canvas.draw_rect(
        Rect::from_xywh(0.0, 0.0, side, side),
        &Paint::fill(Color::RED).with_anti_alias(false),
    );
    canvas.draw_rect(
        Rect::from_xywh(0.0, 0.0, side * 0.5, side),
        &Paint::fill(Color::BLUE).with_anti_alias(false),
    );
    Layer::from(PictureLayer::new(canvas.finish()))
}

fn nested(group: Group, side: u32, depth: u32) -> LayerTree {
    let mut tree = LayerTree::new(Layer::from(OffsetLayer::zero()));
    let mut parent = tree.root();
    for _ in 0..depth {
        parent = tree.push_child(parent, group.layer());
    }
    tree.push_child(parent, picture(side));
    tree
}

fn pixel(bytes: &[u8], side: u32, x: u32, y: u32) -> [u8; 4] {
    let index = ((y * side + x) * 4) as usize;
    bytes[index..index + 4].try_into().expect("RGBA pixel")
}

pub(super) fn bench(c: &mut Criterion) {
    let Ok(renderer) = pollster::block_on(HeadlessRenderer::try_new()) else {
        return;
    };
    let mut bench = c.benchmark_group("effect_group_capture_completion_readback");
    bench.sample_size(20);
    for group in Group::ALL {
        for side in [128, 512] {
            for depth in [0, 1, 2] {
                let tree = nested(group, side, depth);
                let bytes = renderer
                    .render_layer_tree(&tree, (side, side))
                    .expect("warm group capture");
                let left = pixel(&bytes, side, side / 4, side / 2);
                let seam = pixel(&bytes, side, side / 2, side / 2);
                let label = format!("{}_depth{depth}_{side}", group.label());
                assert!(
                    group.holds(depth, left, seam),
                    "{label}: every group must composite: left {left:?}, seam {seam:?}"
                );
                bench.bench_function(label, |b| {
                    b.iter(|| {
                        black_box(
                            renderer
                                .render_layer_tree(black_box(&tree), (side, side))
                                .expect("ordered capture"),
                        )
                    });
                });
            }
        }
    }
    bench.finish();
}
