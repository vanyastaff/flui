//! ADR-0471 §2: on the device grid, a colour glyph of a run on the
//! distance-field route draws at its device size, keyed as a grid glyph, up
//! to 256 px and that size's image magnified above it, or the largest size
//! whose image the compositor draws; under a moving scale, a rotation, a skew
//! or a non-uniform scale it keeps its 48 px field image. The face is asked
//! whether a glyph draws in colour before any key, so a resting colour glyph
//! leaves no field entry, and a glyph whose image misses the scissor, by the
//! box the rasterizer places it at, is not rasterized.

use super::glyph_route::record_frame;
use super::*;
use flui_foundation::geometry::{Matrix4, Point};
use flui_layer::TransformLayer;
use flui_painting::glyphs::{GlyphContent, GlyphKey};
use flui_painting::paint::Clip;
use flui_painting::styling::Color;
use flui_painting::testing::{
    SbixStrike, SvgDocument, colrv1_gradient_font, colrv1_large_font, colrv1_variable_font,
    sbix_strikes_font, svg_glyph_font,
};
use flui_painting::typography::{FontStyle, FontVariation, OpenTypeTag, TextSpan, TextStyle};
use flui_painting::{FontCollection, ShapedParagraph};

use crate::record::batches::COLOR_MAX_DEVICE_SIZE;
use crate::record::instancing::{GlyphInstance, GlyphPage, GlyphPageKind};
use crate::resources::glyph_atlas::{GlyphSlot, GlyphSlotKind};
use crate::tests::support::shaped_paragraph;

/// `text` in `style` over a collection holding `font` alone.
fn colour_paragraph(font: Vec<u8>, style: TextStyle, text: &str) -> Arc<ShapedParagraph> {
    let fonts = FontCollection::new();
    fonts
        .register_font(font)
        .expect("a generated colour font registers");
    shaped_paragraph(&fonts, TextSpan::styled(text, style))
}

/// `text` in the generated `COLRv1` family at 32 logical pixels.
fn colr_test(text: &str) -> Arc<ShapedParagraph> {
    colour_paragraph(
        colrv1_gradient_font(),
        TextStyle::new()
            .with_font_size(32.0)
            .with_font_family("ColrTest"),
        text,
    )
}

/// What one frame drawing a paragraph recorded: its glyph instances, the
/// atlas keys it asked for with the slots the atlas holds for them, and the
/// glyphs it rasterized.
struct Recorded {
    instances: Vec<GlyphInstance>,
    slots: Vec<(GlyphKey, GlyphSlot)>,
    misses: u64,
}

impl Recorded {
    fn keys(&self) -> Vec<GlyphKey> {
        self.slots.iter().map(|(key, _)| *key).collect()
    }
}

fn recorded(
    paragraph: &ShapedParagraph,
    position: Point<f64>,
    set_up: impl FnOnce(&mut FramePainter),
) -> Recorded {
    record_frame(
        paragraph,
        position,
        |painter| {
            set_up(painter);
            painter.glyph_atlas.log_slots();
        },
        |painter| {
            let placements = painter
                .glyph_atlas
                .take_slot_log()
                .expect("no glyph missed for a full page");
            let keys = painter.glyph_atlas.keys_of(&placements);
            Recorded {
                instances: painter.current_glyph_instances().to_vec(),
                slots: keys
                    .into_iter()
                    .map(|key| {
                        let slot = painter
                            .glyph_atlas
                            .slot(key)
                            .expect("a logged key is placed");
                        (key, slot)
                    })
                    .collect(),
                misses: painter.glyph_churn().misses,
            }
        },
    )
}

fn scaling(scale: f64) -> Matrix4 {
    Matrix4::scaling(scale, scale, 1.0)
}

const IDENTITY: [f32; 4] = [1.0, 0.0, 0.0, 1.0];

const COLOR_PAGE: Option<GlyphPage> = Some(GlyphPage::new(GlyphPageKind::Color));

/// The device pixels an instance covers, `[x, y, w, h]`: its quad through
/// its transform about its origin, which on the grid is the quad itself.
fn device_rect(instance: &GlyphInstance) -> [f32; 4] {
    let [left, top, width, height] = instance.dst_rect;
    let [scale_x, shear_y, shear_x, scale_y] = instance.transform;
    assert!(
        shear_x == 0.0 && shear_y == 0.0,
        "a resting colour glyph is scaled, not turned"
    );
    [
        instance.origin[0] + scale_x * left,
        instance.origin[1] + scale_y * top,
        scale_x * width,
        scale_y * height,
    ]
}

/// A 128 px `COLR` glyph at rest is rasterized at 128 px and drawn 1:1 on
/// the grid, and so is one whose translation moves; at 320 px it is the
/// 256 px image magnified by 1.25 about its pen, a quarter pixel right of the
/// grid where its bin puts it, the image's box as the rasterizer placed it;
/// in a zoom, and at rest under a rotation, it is the 48 px field image. At
/// rest the frame rasterizes one glyph and asks for no field key.
#[test]
fn a_resting_colour_glyph_draws_at_its_device_size() {
    let paragraph = colr_test("A");
    let field = |key: &GlyphKey| key.msdf() && key.size() == GlyphContent::MSDF_CANONICAL_SIZE;

    for (row, set_up) in [
        (
            "at rest",
            Box::new(|painter: &mut FramePainter| {
                painter.open_transform_layer(&TransformLayer::at_rest(scaling(4.0)));
            }) as Box<dyn FnOnce(&mut FramePainter)>,
        ),
        (
            "under a moving translation",
            Box::new(|painter: &mut FramePainter| {
                painter.open_transform_layer(&TransformLayer::at_rest(scaling(4.0)));
                painter.open_transform_layer(&TransformLayer::moving(Matrix4::translation(
                    3.0, 1.0, 0.0,
                )));
            }),
        ),
    ] {
        let at_128 = recorded(&paragraph, Point::new(0.0, 0.0), set_up);
        let keys = at_128.keys();
        let [key] = keys.as_slice() else {
            panic!("{row}, 128 px: one key, {keys:?}");
        };
        assert!(
            !key.msdf() && key.size() == 128.0,
            "{row}, 128 px: the key is the grid's at the device size, {key:?}"
        );
        assert_eq!(
            at_128.misses, 1,
            "{row}, 128 px: one glyph rasterized, no field probe"
        );
        let [instance] = at_128.instances.as_slice() else {
            panic!("{row}, 128 px: one instance, {:?}", at_128.instances);
        };
        assert_eq!(
            instance.page(),
            COLOR_PAGE,
            "{row}, 128 px: drawn from the colour page"
        );
        assert_eq!(
            instance.transform, IDENTITY,
            "{row}, 128 px: drawn on the grid"
        );
        let slot = at_128.slots[0].1;
        assert_eq!(
            instance.dst_rect[2..],
            [slot.size[0] as f32, slot.size[1] as f32],
            "{row}, 128 px: the quad is the 128 px image's"
        );
    }

    // A tenth of a quarter pixel: a quarter device pixel at 10x.
    let at_320 = recorded(&paragraph, Point::new(0.025, 0.0), |painter| {
        painter.open_transform_layer(&TransformLayer::at_rest(scaling(10.0)));
    });
    let [(key, slot)] = at_320.slots.as_slice() else {
        panic!("320 px: one key, {:?}", at_320.keys());
    };
    assert!(
        !key.msdf() && key.size() == COLOR_MAX_DEVICE_SIZE,
        "320 px: the key is the 256 px grid key, {key:?}"
    );
    let [instance] = at_320.instances.as_slice() else {
        panic!("320 px: one instance, {:?}", at_320.instances);
    };
    assert_eq!(
        instance.transform,
        [1.25, 0.0, 0.0, 1.25],
        "320 px: the 256 px image magnified"
    );
    let baseline = paragraph
        .runs()
        .next()
        .expect("the paragraph has a run")
        .baseline();
    assert_eq!(
        instance.origin[0], 0.25,
        "320 px: the pen is the placed origin plus its quarter-pixel bin"
    );
    assert!(
        (instance.origin[1] - baseline * 10.0).abs() <= 0.5,
        "320 px: the pen is on the baseline, {:?} against {baseline} x 10",
        instance.origin
    );
    assert_eq!(
        instance.dst_rect,
        [
            slot.left as f32,
            -(slot.top as f32),
            slot.size[0] as f32,
            slot.size[1] as f32
        ],
        "320 px: the quad is the 256 px image's box about the pen"
    );
    assert_eq!(
        instance.page(),
        COLOR_PAGE,
        "320 px: drawn from the colour page"
    );

    for (row, layer) in [
        ("a zoom", TransformLayer::moving(scaling(4.0))),
        (
            "a rotation at rest",
            TransformLayer::at_rest(scaling(4.0) * Matrix4::rotation_z(0.3)),
        ),
    ] {
        let drawn = recorded(&paragraph, Point::new(0.0, 0.0), |painter| {
            painter.open_transform_layer(&layer);
        });
        let keys = drawn.keys();
        assert!(
            !keys.is_empty() && keys.iter().all(field),
            "{row}: the 48 px field key, {keys:?}"
        );
        assert!(
            !drawn.instances.is_empty() && drawn.instances.iter().all(|i| i.transform != IDENTITY),
            "{row}: the field image mapped by the transform"
        );
    }
}

/// A `COLR` glyph whose 256 px image is wider than the 512 pixels the
/// compositor draws is drawn, at 600 px, from the largest size whose image
/// fits, magnified, on the colour page: never from its outline as a mask in
/// the text colour.
#[test]
fn an_oversized_colour_glyph_draws_the_largest_image_that_fits() {
    let paragraph = colour_paragraph(
        colrv1_large_font(),
        TextStyle::new()
            .with_font_size(30.0)
            .with_font_family("ColrLarge"),
        "A",
    );
    let drawn = recorded(&paragraph, Point::new(0.0, 0.0), |painter| {
        painter.open_transform_layer(&TransformLayer::at_rest(scaling(20.0)));
    });
    let [(key, slot)] = drawn.slots.as_slice() else {
        panic!("one key, {:?}", drawn.keys());
    };
    assert!(
        !key.msdf() && key.size() > 128.0 && key.size() < COLOR_MAX_DEVICE_SIZE,
        "the key is a grid key below 256 px, {key:?}"
    );
    assert_eq!(
        slot.kind,
        GlyphSlotKind::Color,
        "the slot is a colour image"
    );
    assert!(
        slot.size[0].max(slot.size[1]) <= 512,
        "the image fits the compositor, {:?}",
        slot.size
    );
    let [instance] = drawn.instances.as_slice() else {
        panic!("one instance, {:?}", drawn.instances);
    };
    assert_eq!(instance.page(), COLOR_PAGE, "drawn from the colour page");
    let ratio = 600.0 / key.size();
    assert!(
        (instance.transform[0] - ratio).abs() < 1e-4
            && instance.transform[0] == instance.transform[3],
        "the image magnified to 600 px, {:?}",
        instance.transform
    );
}

/// A resting colour glyph is culled by the box the rasterizer places its
/// image at: the strike its size picks, with that strike's origin offset,
/// the shear of its synthetic italic, its variation instance, and above
/// 256 px the 256 px image magnified about its pen. A scissor that shows the
/// image's last two columns or its top row but one draws it; one a pixel past
/// either edge draws nothing and rasterizes nothing.
#[test]
fn a_resting_colour_glyph_is_culled_by_the_box_its_image_lies_in() {
    let strike = |ppem: u16, origin: (i16, i16)| {
        let side = usize::from(ppem);
        (ppem, origin, [255, 0, 0, 255].repeat(side * side))
    };
    let texels = [strike(72, (3, -2)), strike(160, (-5, 4))];
    let strikes: Vec<SbixStrike<'_>> = texels
        .iter()
        .map(|(ppem, origin, rgba)| SbixStrike {
            ppem: *ppem,
            width: u32::from(*ppem),
            height: u32::from(*ppem),
            origin: *origin,
            rgba,
        })
        .collect();
    let colr = |size: f64| {
        TextStyle::new()
            .with_font_size(size)
            .with_font_family("ColrTest")
    };
    /// A row's name, and one glyph in its font and style at its position
    /// under a resting scale.
    type Row<'a> = (&'a str, Vec<u8>, TextStyle, f64, Point<f64>);
    // Above the 64 px masks stop at, and at 320 px the 256 px image
    // magnified, placed so that its right and top edges lie inside the
    // target.
    let rows: [Row<'_>; 5] = [
        (
            "COLR",
            colrv1_gradient_font(),
            colr(16.5),
            4.0,
            Point::new(2.0, 8.0),
        ),
        (
            "COLR, synthetic italic",
            colrv1_gradient_font(),
            colr(16.5).with_font_style(FontStyle::Italic),
            4.0,
            Point::new(2.0, 8.0),
        ),
        (
            "variable COLR at its heaviest",
            colrv1_variable_font(),
            TextStyle {
                font_variations: vec![FontVariation::new(OpenTypeTag::new(*b"wght"), 900.0)].into(),
                ..TextStyle::new()
                    .with_font_size(16.5)
                    .with_font_family("ColrVariable")
            },
            4.0,
            Point::new(2.0, 8.0),
        ),
        (
            "bitmap strikes at 70 px",
            sbix_strikes_font(&strikes),
            TextStyle::new()
                .with_font_size(17.5)
                .with_font_family("SbixTest"),
            4.0,
            Point::new(2.0, 8.0),
        ),
        (
            "COLR at 320 px, magnified",
            colrv1_gradient_font(),
            colr(32.0),
            10.0,
            Point::new(-24.975, 4.0),
        ),
    ];
    let mut failed = Vec::new();
    for (row, font, style, scale, position) in rows {
        let at_rest = |painter: &mut FramePainter| {
            painter.open_transform_layer(&TransformLayer::at_rest(scaling(scale)));
        };
        let paragraph = colour_paragraph(font, style, "A");
        let whole = recorded(&paragraph, position, at_rest);
        let [instance] = whole.instances.as_slice() else {
            panic!("{row}: one instance, {:?}", whole.instances);
        };
        let [(key, slot)] = whole.slots.as_slice() else {
            panic!("{row}: one key, {:?}", whole.keys());
        };
        let magnified = key.size() == COLOR_MAX_DEVICE_SIZE;
        assert!(
            !key.msdf()
                && instance.page() == COLOR_PAGE
                && (instance.transform == IDENTITY) != magnified,
            "{row}: precondition: a colour image, on the grid or magnified, {key:?}"
        );
        assert_eq!(
            instance.dst_rect[2..],
            [slot.size[0] as f32, slot.size[1] as f32],
            "{row}: the quad is the image the rasterizer placed"
        );
        let [x, y, w, h] = device_rect(instance).map(f64::from);
        if !magnified {
            // The pen lies on whole device pixels: the first glyph of a run
            // at `position`, on a baseline the grid rounds.
            let baseline = paragraph
                .runs()
                .next()
                .expect("the paragraph has a run")
                .baseline();
            let pen_y = position.y * scale + f64::from(baseline) * scale;
            assert!(
                x == position.x * scale + f64::from(slot.left)
                    && (y - (pen_y - f64::from(slot.top))).abs() <= 0.5,
                "{row}: the quad lies where the rasterizer placed the image about the pen, \
                 {:?} against left {} and top {} of the pen at {}, {pen_y}",
                [x, y],
                slot.left,
                slot.top,
                position.x * scale
            );
        }
        assert!(
            y >= 4.0 && x + w >= 4.0 && x + w + 4.0 <= 128.0,
            "{row}: precondition: the image's right and top edges lie inside the target, {:?}",
            [x, y, w, h]
        );
        let (right, top) = (x + w, y);
        // (strip, the scissor, drawn)
        let strips = [
            (
                "its last two columns",
                Rect::from_xywh(right - 2.0, 0.0, 2.0, 128.0),
                true,
            ),
            (
                "past its right edge",
                Rect::from_xywh(right + 1.0, 0.0, 2.0, 128.0),
                false,
            ),
            (
                "its top row but one",
                Rect::from_xywh(0.0, top + 1.0, 128.0, 1.0),
                true,
            ),
            (
                "above its top edge",
                Rect::from_xywh(0.0, top - 3.0, 128.0, 2.0),
                false,
            ),
        ];
        for (strip, clip, drawn) in strips {
            let got = recorded(&paragraph, position, |painter| {
                painter.clip_rect(clip, Clip::HardEdge);
                at_rest(painter);
            });
            let want = (usize::from(drawn), u64::from(drawn));
            if (got.instances.len(), got.misses) != want {
                failed.push(format!(
                    "{row}, a scissor showing {strip}: {} instances and {} rasterized, want {want:?}",
                    got.instances.len(),
                    got.misses
                ));
            }
        }
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

/// A resting colour glyph whose image misses the scissor is not rasterized:
/// of a row of four 128 px glyphs clipped to the first, one is.
#[test]
fn a_resting_colour_glyph_outside_the_scissor_is_not_rasterized() {
    let paragraph = colr_test("AAAA");
    let drawn = recorded(&paragraph, Point::new(0.0, 0.0), |painter| {
        painter.clip_rect(Rect::from_xywh(0.0, 0.0, 40.0, 128.0), Clip::HardEdge);
        painter.open_transform_layer(&TransformLayer::at_rest(scaling(4.0)));
    });
    assert_eq!(
        drawn.instances.len(),
        1,
        "one glyph inside the scissor, {:?}",
        drawn.instances
    );
    assert_eq!(drawn.misses, 1, "only the glyph inside is rasterized");
}

/// The resting colour glyphs the atlas could not place are counted by the
/// painter, not by the atlas that counted them: replacing the atlas for
/// another font namespace keeps the count for the frame's report.
#[test]
fn an_unplaced_count_outlives_the_atlas_a_font_source_replaces() {
    let paragraph = colr_test("A");
    let (device, queue) = test_device_and_queue();
    let draw = |painter: &mut FramePainter, layer: TransformLayer| {
        let depth = painter.state.depth();
        painter.save();
        painter.open_transform_layer(&layer);
        painter.draw_paragraph(&paragraph, Point::new(0.0, 0.0), Color::BLACK);
        while painter.state.depth() > depth {
            painter.restore();
        }
    };
    let mut counts = None;
    render_to_rgba(&device, &queue, 128, wgpu::Color::WHITE, |painter| {
        // A zoom places the field image; at rest, held full, the atlas
        // cannot place the 128 px image, and the field image draws.
        draw(painter, TransformLayer::moving(scaling(4.0)));
        painter.hold_glyph_atlas_full(true);
        draw(painter, TransformLayer::at_rest(scaling(4.0)));
        let kept = painter.take_color_glyphs_unplaced();
        draw(painter, TransformLayer::at_rest(scaling(4.0)));
        painter.select_font_source(crate::frame::protocol::FontSource::Ordinary, true);
        counts = Some((kept, painter.take_color_glyphs_unplaced()));
    });
    let (kept, carried) = counts.expect("the frame draws");
    assert_eq!(kept, 1, "precondition: the unplaced glyph is counted");
    assert_eq!(carried, 1, "the count survives the atlas's replacement");
}

/// The `SVG ` glyphs the atlas's rasterizer refused are counted by the
/// painter once read: replacing the atlas for another font namespace keeps a
/// refusal no report read yet (ADR-0476 §4).
#[test]
fn an_svg_refusal_count_outlives_the_atlas_a_font_source_replaces() {
    let refused = r#"<svg xmlns="http://www.w3.org/2000/svg"><g id="glyph1"><filter id="f"/><rect width="10" height="10"/></g></svg>"#;
    let paragraph = colour_paragraph(
        svg_glyph_font(&[SvgDocument::plain(1..=1, refused)], &[]),
        TextStyle::new()
            .with_font_size(32.0)
            .with_font_family("SvgTest"),
        "A",
    );
    let (device, queue) = test_device_and_queue();
    let mut counts = None;
    render_to_rgba(&device, &queue, 64, wgpu::Color::WHITE, |painter| {
        painter.draw_paragraph(&paragraph, Point::new(0.0, 0.0), Color::BLACK);
        painter.draw_paragraph(&paragraph, Point::new(0.0, 0.0), Color::BLACK);
        painter.select_font_source(crate::frame::protocol::FontSource::Ordinary, true);
        let carried = painter.take_svg_glyphs_drawn_as_fallback();
        let taken = painter.take_svg_glyphs_drawn_as_fallback();
        counts = Some((carried, taken));
    });
    assert_eq!(
        counts,
        Some((1, 0)),
        "(the refusal carried past the replacement, a second read)"
    );
}
