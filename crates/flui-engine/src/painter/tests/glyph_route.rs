//! ADR-0430: a run's glyphs are hinted masks on the device grid of a frame at
//! rest and uniformly scaled up to 64 pixels per em, and canonical distance
//! fields anywhere else; a field glyph whose mapped quad misses the scissor
//! records no instance.

use super::*;
use flui_foundation::geometry::{Matrix4, Point};
use flui_layer::TransformLayer;
use flui_painting::paint::Clip;
use flui_painting::styling::Color;
use flui_painting::typography::{TextSpan, TextStyle};
use flui_painting::{FontCollection, ShapedParagraph};

use crate::record::instancing::PlacedGlyphInstance;
use crate::tests::support::shaped_paragraph;

/// "Glyph" shaped at `size` logical pixels.
pub(super) fn paragraph(size: f64) -> Arc<ShapedParagraph> {
    shaped_paragraph(
        &FontCollection::new(),
        TextSpan::styled("Glyph", TextStyle::new().with_font_size(size)),
    )
}

/// Whether an instance was placed by a linear part rather than on the grid.
fn is_field(instance: &PlacedGlyphInstance) -> bool {
    instance.atlas[2] == 3.0 && instance.transform != [1.0, 0.0, 0.0, 1.0]
}

/// The glyph instances one paragraph at `size` records at `position` under
/// `set_up`, which pushes the transform and clips around it.
fn recorded(
    size: f64,
    position: Point<f64>,
    set_up: impl FnOnce(&mut FramePainter),
) -> Vec<PlacedGlyphInstance> {
    record_frame(&paragraph(size), position, set_up, |painter| {
        painter.current_glyphs()
    })
}

/// What `read` finds once a 128 px frame has drawn `paragraph` in black at
/// `position` under `set_up`, which pushes the transform and clips around
/// it and may start the atlas's logs.
pub(super) fn record_frame<T>(
    paragraph: &ShapedParagraph,
    position: Point<f64>,
    set_up: impl FnOnce(&mut FramePainter),
    read: impl FnOnce(&mut FramePainter) -> T,
) -> T {
    let (device, queue) = test_device_and_queue();
    let mut out = None;
    render_to_rgba(&device, &queue, 128, wgpu::Color::WHITE, |painter| {
        let depth = painter.state.depth();
        painter.save();
        set_up(painter);
        painter.draw_paragraph(paragraph, position, Color::BLACK);
        out = Some(read(painter));
        // A transform layer opens its own save, which the set-up leaves open.
        while painter.state.depth() > depth {
            painter.restore();
        }
    });
    out.expect("the frame draws")
}

#[test]
fn each_run_takes_the_route_its_transform_and_size_give_it() {
    let scaling = |s: f64| Matrix4::scaling(s, s, 1.0);
    // (row, font size, transform layer, field expected)
    let rows: [(&str, f64, TransformLayer, bool); 6] = [
        (
            "at rest, 16 px at 1x",
            16.0,
            TransformLayer::at_rest(scaling(1.0)),
            false,
        ),
        (
            "at rest, 16 px at 4x: 64 px",
            16.0,
            TransformLayer::at_rest(scaling(4.0)),
            false,
        ),
        (
            "at rest, 16 px at 4.5x: 72 px",
            16.0,
            TransformLayer::at_rest(scaling(4.5)),
            true,
        ),
        (
            "moving translation",
            16.0,
            TransformLayer::moving(Matrix4::translation(3.25, 1.5, 0.0)),
            false,
        ),
        (
            "moving uniform zoom",
            16.0,
            TransformLayer::moving(scaling(1.5)),
            true,
        ),
        (
            "at rest, non-uniform",
            16.0,
            TransformLayer::at_rest(Matrix4::scaling(2.0, 1.0, 1.0)),
            true,
        ),
    ];
    for (row, size, layer, field) in rows {
        let instances = recorded(size, Point::new(4.0, 4.0), |painter| {
            painter.open_transform_layer(&layer);
        });
        assert!(!instances.is_empty(), "{row}: the paragraph records glyphs");
        assert!(
            instances.iter().all(|instance| is_field(instance) == field),
            "{row}: every glyph is {}",
            if field {
                "a distance field"
            } else {
                "a grid mask"
            }
        );
    }
}

/// Text of a mesh's surface is hinted while the surface has its own size, and a distance field where
/// its size follows the camera (ADR-0568 §3): that of a surface inside a magnified one does as well.
///
/// Red-check: enter every surface unresampled in `begin_mesh_surface`, forget the one around it, or
/// have `Ctm::concat_resampled` keep the grid under a pure translation.
///
/// ```diff
/// src/painter/mesh_surface.rs
/// -        self.state.enter_offscreen(&to_texels, is_zoomed);
/// +        self.state.enter_offscreen(&to_texels, false);
/// ```
///
/// ```diff
/// src/painter/mesh_surface.rs
/// -        let is_zoomed = layer.zoom() != [1.0; 2]
/// -            || (self.mesh_surfaces.open.last()).is_some_and(|around| around.is_zoomed);
/// +        let is_zoomed = layer.zoom() != [1.0; 2];
/// ```
///
/// ```diff
/// src/record/ctm.rs
///          self.draw *= *to_texels;
/// -        self.grid = Grid::Off;
/// +        if to_texels.x_axis.x != 1.0 || to_texels.y_axis.y != 1.0 {
/// +            self.grid = Grid::Off;
/// +        }
/// ```
#[test]
fn text_of_a_magnified_surface_is_a_distance_field() {
    use flui_layer::MeshSurfaceLayer;
    use flui_painting::scene3d::MeshSurfaceId;

    let (device, queue) = test_device_and_queue();
    let paragraph = paragraph(16.0);
    for (around, zooms, field) in [
        (1.0, &[1.0][..], false),
        (1.0, &[2.0], true),
        (1.0, &[1.0, 1.0], false),
        (1.0, &[2.0, 1.0], true),
        // A texel for each unit: the surface is as magnified as at any other size.
        (0.5, &[2.0], true),
    ] {
        render_to_rgba(&device, &queue, 128, wgpu::Color::WHITE, |painter| {
            let bounds = Rect::from_xywh(0.0, 0.0, 64.0, 64.0);
            let around_it = Matrix4::scaling(around, around, 1.0);
            painter
                .state
                .concat(&around_it, flui_layer::TransformMotion::AtRest);
            for zoom in zooms {
                let surface = MeshSurfaceLayer::new(MeshSurfaceId::mint(), bounds, bounds)
                    .with_zoom([*zoom; 2]);
                assert!(painter.begin_mesh_surface(&surface), "the surface opens");
            }
            painter.draw_paragraph(&paragraph, Point::new(4.0, 4.0), Color::BLACK);
            let glyphs = painter.current_glyphs();
            assert!(
                !glyphs.is_empty(),
                "{zooms:?} under {around}: the paragraph records glyphs"
            );
            assert!(
                glyphs.iter().all(|glyph| is_field(glyph) == field),
                "{zooms:?} under {around}: each glyph is a distance field: {field}"
            );
            for _ in zooms {
                painter.end_mesh_surface();
            }
            painter.end_mesh_surfaces();
        });
    }
}

#[test]
fn a_field_glyph_outside_the_scissor_records_no_instance() {
    let spin = |painter: &mut FramePainter| {
        painter.open_transform_layer(&TransformLayer::moving(Matrix4::rotation_z(0.3)));
    };
    // The clip is installed before the rotation, so the scissor is the
    // device rectangle (0, 0)..(32, 32).
    let clipped = |painter: &mut FramePainter| {
        painter.clip_rect(Rect::from_xywh(0.0, 0.0, 32.0, 32.0), Clip::HardEdge);
        spin(painter);
    };
    let inside = recorded(16.0, Point::new(2.0, 2.0), clipped);
    assert!(
        !inside.is_empty() && inside.iter().all(is_field),
        "a rotated paragraph inside the scissor records field glyphs"
    );
    let unclipped = recorded(16.0, Point::new(80.0, 80.0), spin);
    assert!(
        !unclipped.is_empty(),
        "the same paragraph far from the origin records its glyphs without a scissor"
    );
    let outside = recorded(16.0, Point::new(80.0, 80.0), clipped);
    assert!(
        outside.is_empty(),
        "every mapped quad misses the scissor, so none is recorded, got {}",
        outside.len()
    );
}

/// Under a scissor that cuts a paragraph of many lines, the glyphs recorded are the ones of the
/// whole paragraph the scissor holds a pixel of, whatever the transform: the runs asked for reach
/// every row the scissor shows, a letter many lines tall among them.
///
/// Red-check: let `InkReach::add` keep the smaller reach, or `VisibleText::of` map the scissor by the
/// transform instead of its inverse.
///
/// ```diff
/// /crates/flui-painting/src/display_list/ink_box.rs
/// -        self.above = self.above.max(up(baseline - top));
/// -        self.below = self.below.max(up(bottom - baseline));
/// +        self.above = self.above.min(up(baseline - top));
/// +        self.below = self.below.min(up(bottom - baseline));
/// ```
///
/// ```diff
/// src/record/batches/text.rs
/// -        let shown = mapped_bounds(to_device.inverse(), cull.inflate(padding, padding));
/// +        let shown = mapped_bounds(to_device, cull.inflate(padding, padding));
/// ```
#[test]
fn a_cut_paragraph_records_every_glyph_the_scissor_shows() {
    use crate::record::batches::{field_quad_bounds, outside_scissor};

    let style = TextStyle::new().with_font_size(10.0);
    let lines = "jump\n".repeat(30);
    let text = TextSpan::styled(lines.clone(), style)
        .with_child(TextSpan::styled(
            "Ag\n",
            TextStyle::new().with_font_size(90.0),
        ))
        .with_child(TextSpan::new(lines));
    let paragraph = shaped_paragraph(&FontCollection::new(), text);
    let middle = paragraph.size().height / 2.0;
    let around = |x: f64, y: f64| Matrix4::translation(x, y, 0.0);
    let scaling = |x: f64, y: f64| Matrix4::scaling(x, y, 1.0);
    let rows = [
        ("at rest, the top", around(4.3, 0.4)),
        ("at rest, the middle", around(4.3, 60.0 - middle)),
        (
            "at rest, above the tall letters",
            around(4.3, 60.0 - middle + 90.0),
        ),
        (
            "at rest, below the tall letters",
            around(4.3, 60.0 - middle - 90.0),
        ),
        (
            "at 2x",
            around(4.0, 60.0 - 2.0 * middle) * scaling(2.0, 2.0),
        ),
        ("stretched", around(4.0, 60.0 - middle) * scaling(3.0, 1.0)),
        (
            "mirrored",
            around(100.0, 60.0 + middle) * scaling(-1.0, -1.0),
        ),
        (
            "turned a quarter",
            around(60.0 + middle, 10.0) * Matrix4::rotation_z(std::f64::consts::FRAC_PI_2),
        ),
        (
            "turned a little",
            around(60.0 + middle * 0.3_f64.sin(), 60.0 - middle * 0.3_f64.cos())
                * Matrix4::rotation_z(0.3),
        ),
    ];
    let placed = |glyphs: &[PlacedGlyphInstance]| {
        let place = |glyph: &PlacedGlyphInstance| (glyph.dst_rect, glyph.transform, glyph.origin);
        glyphs.iter().map(place).collect::<Vec<_>>()
    };
    let scissor = crate::pixel_space::RootRect::new(20, 30, 64, 40);
    for (row, transform) in rows {
        let layer = TransformLayer::at_rest(transform);
        let draw = |cut: bool| {
            record_frame(
                &paragraph,
                Point::new(1.5, 0.0),
                |painter| {
                    // The target cuts what no clip does, so the whole is drawn under a wide one.
                    let wide = Rect::from_xywh(-1e6, -1e6, 2e6, 2e6);
                    let clip = if cut { scissor.bounds() } else { wide };
                    painter.clip_rect(clip, Clip::HardEdge);
                    painter.open_transform_layer(&layer);
                },
                |painter| painter.current_glyphs(),
            )
        };
        let whole = draw(false);
        let shown = whole
            .iter()
            .filter(|glyph| {
                let origin = [glyph.origin[0], glyph.origin[1]];
                let (x, y, width, height) =
                    field_quad_bounds(glyph.transform, origin, glyph.dst_rect)
                        .expect("a finite glyph");
                !outside_scissor(Some(scissor), x, y, width, height)
            })
            .copied()
            .collect::<Vec<PlacedGlyphInstance>>();
        assert!(
            !shown.is_empty() && shown.len() < whole.len() / 2,
            "{row}: precondition: the scissor shows {} of {} glyphs",
            shown.len(),
            whole.len()
        );
        assert_eq!(placed(&draw(true)), placed(&shown), "{row}");
    }
}

/// A letter keeps a colour of a wide gamut (ADR-0470), its channels outside `0.0..=1.0` with it.
///
/// Red-check: let `GlyphInstance::set_color` take every colour for a narrow one.
///
/// ```diff
/// src/record/glyph_quad.rs
/// -        let is_narrow = color.iter().all(|channel| (0.0..=1.0).contains(channel));
/// +        let is_narrow = true;
/// ```
#[test]
fn a_letter_keeps_a_colour_of_a_wide_gamut() {
    let wide = Color::display_p3(1.0, 0.0, 0.0, 0.5);
    let style = TextStyle::new().with_font_size(16.0).with_color(wide);
    let word = TextSpan::styled("lyph", style.clone());
    let text = TextSpan::styled("G", style.with_color(Color::BLACK)).with_child(word);
    let text = shaped_paragraph(&FontCollection::new(), text);
    let letters = record_frame(
        &text,
        Point::new(4.0, 4.0),
        |_| {},
        |painter| painter.current_letters().to_vec(),
    );
    assert_eq!(letters.len(), 5);
    let kept = wide.to_rgba_f32_array();
    assert!(kept[0] > 1.0 && kept[1] < 0.0, "precondition: {kept:?}");
    for letter in &letters[1..] {
        let near = |(got, want): (f32, f32)| (got - want).abs() < 1e-3;
        assert!(
            letter.color().into_iter().zip(kept).all(near),
            "{letter:?}: {kept:?}"
        );
    }
}
