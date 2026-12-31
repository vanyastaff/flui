//! A golden for each primitive: every attribute of its paint, under every clip and every
//! transform (ADR-0406). A sheet holds one primitive, so an error in one primitive's shader
//! moves its own image and leaves the rest.
//!
//! A row is one attribute. Across it the clip changes every four cells and the transform from
//! cell to cell. The clip stands under the transform, so a rectangle that clips is a scissor
//! in one cell and a mask in the next.

use std::sync::Arc;

use flui_engine::HeadlessRenderer;
use flui_foundation::geometry::{Offset, Point, RRect, RSuperellipse, Radius, Rect};
use flui_painting::{
    BlurSigma, BoxShadowSide, Canvas, FontCollection, VertexMesh,
    paint::{
        BlendMode, BlurStyle, Clip, ClipOp, ColorFilter, ColorMatrix, FilterQuality, ImageRepeat,
        MaskFilter, Paint, Path, PointMode, Shader, StrokeCap, TileMode, VertexBlendMode,
        VertexMode,
    },
    styling::{Color, LinearGradient, Shadow},
    typography::{TextDecoration, TextStyle},
};

use crate::{
    holder::{hold_rgba, renderer_or_skip},
    laid_out, scene_of, test_sprite_image,
};

/// The side of a cell in pixels: no attribute reaches a cell's last pixel under any transform, so
/// a row shows itself alone.
const CELL: u32 = 44;
/// What a primitive is drawn on: neither black nor white, so that every blend shows.
const GROUND: [u8; 3] = [196, 208, 224];
const INK: Color = Color::rgba(200, 60, 40, 230);
/// The box every primitive is drawn in, about the cell's centre.
const BOX: Rect<f64> = Rect::new(-9.0, -7.0, 9.0, 7.0);

#[derive(Clone, Copy, Debug)]
enum Clipped {
    Open,
    ByRect,
    ByRoundedRect,
    ByPath,
}

const CLIPS: [Clipped; 4] = [
    Clipped::Open,
    Clipped::ByRect,
    Clipped::ByRoundedRect,
    Clipped::ByPath,
];

impl Clipped {
    fn apply(self, canvas: &mut Canvas) {
        let window = Rect::new(-12.0, -5.0, 5.5, 12.0);
        match self {
            Self::Open => {}
            Self::ByRect => canvas.clip_rect_with(window, ClipOp::Intersect, Clip::AntiAlias),
            Self::ByRoundedRect => canvas.clip_rrect_with(
                RRect::from_rect_circular(window, 5.0),
                ClipOp::Intersect,
                Clip::AntiAlias,
            ),
            Self::ByPath => canvas.clip_path_with(
                &polygon(&[(-12.0, 9.0), (-3.0, -11.0), (10.0, 3.0)]),
                ClipOp::Intersect,
                Clip::AntiAlias,
            ),
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum Transformed {
    /// Moved by parts of a pixel.
    Moved,
    /// Scaled by another factor each way.
    Stretched,
    Turned,
    Sheared,
}

const TRANSFORMS: [Transformed; 4] = [
    Transformed::Moved,
    Transformed::Stretched,
    Transformed::Turned,
    Transformed::Sheared,
];

impl Transformed {
    fn apply(self, canvas: &mut Canvas) {
        match self {
            Self::Moved => canvas.translate(0.3, 0.6),
            Self::Stretched => canvas.scale(1.3, 0.7),
            Self::Turned => canvas.rotate(0.5),
            Self::Sheared => canvas.skew(0.4, 0.0),
        }
    }
}

/// An attribute of a primitive's paint, and the primitive drawn with it in [`BOX`].
type Row<'a> = (&'static str, Box<dyn Fn(&mut Canvas) + 'a>);

fn polygon(corners: &[(f64, f64)]) -> Path {
    let mut path = Path::new();
    for (index, &(x, y)) in corners.iter().enumerate() {
        let corner = Point::new(x, y);
        if index == 0 {
            path.move_to(corner);
        } else {
            path.line_to(corner);
        }
    }
    path.close();
    path
}

/// A gradient across [`BOX`], from an opaque colour to a translucent one.
fn gradient() -> Shader {
    Shader::linear_gradient(
        Offset::new(BOX.left(), BOX.top()),
        Offset::new(BOX.right(), BOX.bottom()),
        [Color::rgb(20, 90, 200), Color::rgba(250, 200, 40, 160)],
        TileMode::Clamp,
    )
}

fn blurred(paint: Paint, style: BlurStyle) -> Paint {
    paint.with_mask_filter(MaskFilter::blur(style, 1.5).expect("a positive sigma"))
}

/// The attributes a fill and a stroke have.
fn paints() -> [(&'static str, Paint); 8] {
    let (fill, stroke) = (Paint::fill(INK), Paint::stroke(INK, 3.0));
    [
        ("fill", fill.clone()),
        ("aliased fill", fill.clone().with_anti_alias(false)),
        ("stroke", stroke.clone()),
        ("gradient fill", fill.clone().with_shader(gradient())),
        ("gradient stroke", stroke.with_shader(gradient())),
        (
            "multiplied fill",
            fill.clone().with_blend_mode(BlendMode::Multiply),
        ),
        (
            "overlaid fill",
            fill.clone().with_blend_mode(BlendMode::Overlay),
        ),
        ("blurred fill", blurred(fill, BlurStyle::Normal)),
    ]
}

/// A row for each of `paints`, drawn by `draw`.
fn painted<'a>(
    paints: impl IntoIterator<Item = (&'static str, Paint)>,
    draw: impl Fn(&mut Canvas, &Paint) + Copy + 'a,
) -> Vec<Row<'a>> {
    paints
        .into_iter()
        .map(|(name, paint)| {
            let row: Row<'a> = (name, Box::new(move |canvas| draw(canvas, &paint)));
            row
        })
        .collect()
}

/// Draws every row under every clip and transform, finds something drawn in each cell, and
/// holds the sheet against the golden `matrix_<name>`.
fn hold_sheet(name: &str, rows: &[Row<'_>]) {
    let Some(renderer) = renderer_or_skip() else {
        return;
    };
    let columns = CLIPS
        .into_iter()
        .flat_map(|clip| TRANSFORMS.map(|transform| (clip, transform)));
    let mut canvas = Canvas::new();
    let [red, green, blue] = GROUND;
    canvas.draw_color(Color::rgb(red, green, blue), BlendMode::Src);
    for (y, (_, draw)) in (0_u32..).zip(rows) {
        for (x, (clip, transform)) in (0_u32..).zip(columns.clone()) {
            canvas.save();
            let centre = |index| f64::from(CELL * index) + f64::from(CELL) / 2.0;
            canvas.translate(centre(x), centre(y));
            transform.apply(&mut canvas);
            clip.apply(&mut canvas);
            draw(&mut canvas);
            canvas.restore();
        }
    }
    let width = CELL * u32::try_from(CLIPS.len() * TRANSFORMS.len()).expect("sixteen columns");
    let height = CELL * u32::try_from(rows.len()).expect("a few rows");
    let size = (width, height);
    let rgba = renderer
        .render_scene(&scene_of(canvas.finish()), size)
        .unwrap_or_else(|error| panic!("{name}: the sheet does not render: {error}"));
    for (y, (row, _)) in (0_u32..).zip(rows) {
        for (x, (clip, transform)) in (0_u32..).zip(columns.clone()) {
            assert!(
                has_ink(&rgba, width, (x, y)),
                "{name}: {row}, {clip:?}, {transform:?}: nothing is drawn"
            );
            assert!(
                border_is_ground(&rgba, width, (x, y)),
                "{name}: {row}, {clip:?}, {transform:?}: reaches the edge of its cell"
            );
        }
    }
    hold(&renderer, name, size, &rgba);
}

fn hold(renderer: &HeadlessRenderer, name: &str, size: (u32, u32), rgba: &[u8]) {
    hold_rgba(renderer, &format!("matrix_{name}"), size, rgba);
}

/// The pixel at `(x, y)` of the cell at `(column, row)`.
fn pixel(rgba: &[u8], width: u32, (column, row): (u32, u32), (x, y): (u32, u32)) -> [u8; 3] {
    let at = ((row * CELL + y) * width + column * CELL + x) as usize * 4;
    [rgba[at], rgba[at + 1], rgba[at + 2]]
}

/// Whether a pixel of the cell differs from [`GROUND`] by more than a rounding.
fn has_ink(rgba: &[u8], width: u32, cell: (u32, u32)) -> bool {
    (0..CELL * CELL).any(|index| {
        pixel(rgba, width, cell, (index % CELL, index / CELL))
            .into_iter()
            .zip(GROUND)
            .any(|(drawn, ground)| drawn.abs_diff(ground) > 24)
    })
}

/// Whether the outermost pixels of the cell are [`GROUND`]: what is drawn in it stays in it.
fn border_is_ground(rgba: &[u8], width: u32, cell: (u32, u32)) -> bool {
    let last = CELL - 1;
    (0..CELL).all(|at| {
        [(at, 0), (at, last), (0, at), (last, at)]
            .into_iter()
            .all(|place| pixel(rgba, width, cell, place) == GROUND)
    })
}

#[test]
fn matrix_rect() {
    hold_sheet(
        "rect",
        &painted(paints(), |canvas, paint| canvas.draw_rect(BOX, paint)),
    );
}

/// Four corners of their own: elliptical, square, circular, and one as high as the box allows.
fn uneven() -> RRect {
    RRect::from_rect_and_corners(
        BOX,
        Radius::elliptical(7.0, 3.0),
        Radius::circular(0.0),
        Radius::circular(5.0),
        Radius::elliptical(2.0, 9.0),
    )
}

#[test]
fn matrix_rounded_rect() {
    hold_sheet(
        "rounded_rect",
        &painted(paints(), |canvas, paint| canvas.draw_rrect(uneven(), paint)),
    );
}

#[test]
fn matrix_superellipse() {
    hold_sheet(
        "superellipse",
        &painted(paints(), |canvas, paint| {
            canvas.draw_rsuperellipse(RSuperellipse::from_rect_circular(BOX, 6.0), paint);
        }),
    );
}

#[test]
fn matrix_circle() {
    hold_sheet(
        "circle",
        &painted(paints(), |canvas, paint| {
            canvas.draw_circle(Point::new(0.0, 0.0), 7.5, paint);
        }),
    );
}

#[test]
fn matrix_oval() {
    hold_sheet(
        "oval",
        &painted(paints(), |canvas, paint| canvas.draw_oval(BOX, paint)),
    );
}

#[test]
fn matrix_arc() {
    hold_sheet(
        "arc",
        &painted(paints(), |canvas, paint| {
            canvas.draw_arc(BOX, 0.4, 4.2, true, paint);
        }),
    );
}

#[test]
fn matrix_ring() {
    let hole = RRect::from_rect_circular(Rect::new(-5.0, -4.0, 6.0, 3.0), 2.0);
    hold_sheet(
        "ring",
        &painted(paints(), |canvas, paint| {
            canvas.draw_drrect(uneven(), hole, paint);
        }),
    );
}

/// A contour with a curve and a sharp corner, and a hole in it.
#[test]
fn matrix_path() {
    let mut path = Path::new();
    path.move_to(Point::new(-9.0, 6.0));
    path.cubic_to(
        Point::new(-8.0, -14.0),
        Point::new(4.0, -4.0),
        Point::new(8.0, -7.0),
    );
    path.line_to(Point::new(3.0, 7.0));
    path.close();
    path.move_to(Point::new(-4.0, 3.0));
    path.line_to(Point::new(1.0, 3.0));
    path.line_to(Point::new(0.0, -2.0));
    path.close();
    hold_sheet(
        "path",
        &painted(paints(), |canvas, paint| canvas.draw_path(&path, paint)),
    );
}

/// A line and three points, which have ends and no inside.
#[test]
fn matrix_line() {
    let stroke = Paint::stroke(INK, 3.5);
    let round = stroke.clone().with_stroke_cap(StrokeCap::Round);
    let paints = [
        ("butt caps", stroke.clone()),
        ("round caps", round.clone()),
        (
            "square caps",
            stroke.clone().with_stroke_cap(StrokeCap::Square),
        ),
        ("aliased", stroke.clone().with_anti_alias(false)),
        ("gradient", stroke.with_shader(gradient())),
        (
            "overlaid",
            round.clone().with_blend_mode(BlendMode::Overlay),
        ),
        ("blurred", blurred(round, BlurStyle::Normal)),
    ];
    hold_sheet(
        "line",
        &painted(paints, |canvas, paint| {
            canvas.draw_line(Point::new(-8.0, 4.0), Point::new(7.0, -5.0), paint);
            canvas.draw_points_with_mode(
                PointMode::Points,
                vec![
                    Point::new(-5.0, -5.0),
                    Point::new(0.0, 5.0),
                    Point::new(6.0, 4.0),
                ],
                paint,
            );
        }),
    );
}

#[test]
fn matrix_mesh() {
    let mesh = |colors| {
        VertexMesh::new(
            VertexMode::Triangles,
            vec![
                Point::new(-9.0, 6.0),
                Point::new(-3.0, -8.0),
                Point::new(9.0, -2.0),
                Point::new(5.0, 7.0),
            ],
            colors,
            None,
            vec![0, 1, 2, 0, 2, 3],
        )
    };
    let corners = vec![
        Color::rgb(250, 60, 60),
        Color::rgb(60, 250, 60),
        Color::rgb(60, 60, 250),
        Color::rgb(250, 250, 60),
    ];
    let (plain, coloured) = (mesh(None), mesh(Some(corners)));
    let fill = Paint::fill(INK);
    let plain_paints = [
        ("fill", fill.clone()),
        ("gradient", fill.clone().with_shader(gradient())),
        (
            "multiplied",
            fill.clone().with_blend_mode(BlendMode::Multiply),
        ),
        ("overlaid", fill.clone().with_blend_mode(BlendMode::Overlay)),
    ];
    let draw = |canvas: &mut Canvas, paint: &Paint| {
        canvas.draw_vertices(plain.clone(), VertexBlendMode::Modulate, paint);
    };
    let mut rows = painted(plain_paints, draw);
    for (name, mode, paint) in [
        ("its own colours", VertexBlendMode::Dst, fill.clone()),
        (
            "its own colours by a gradient",
            VertexBlendMode::Modulate,
            fill.with_shader(gradient()),
        ),
    ] {
        let coloured = &coloured;
        rows.push((
            name,
            Box::new(move |canvas| canvas.draw_vertices(coloured.clone(), mode, &paint)),
        ));
    }
    hold_sheet("mesh", &rows);
}

#[test]
fn matrix_image() {
    // Of an odd side: drawn over an even count of pixels, no pixel's centre falls between two of
    // its texels, where each card takes the one it likes.
    let image = test_sprite_image::<17>();
    let white = Paint::fill(Color::WHITE);
    let paints = [
        (
            "nearest",
            white.clone().with_filter_quality(FilterQuality::None),
        ),
        (
            "linear",
            white.clone().with_filter_quality(FilterQuality::Low),
        ),
        (
            "cubic",
            white.clone().with_filter_quality(FilterQuality::High),
        ),
        ("translucent", white.clone().with_opacity(0.5)),
        (
            "multiplied",
            white.clone().with_blend_mode(BlendMode::Multiply),
        ),
        ("overlaid", white.with_blend_mode(BlendMode::Overlay)),
    ];
    let mut rows = painted(paints, |canvas, paint| {
        canvas.draw_image(image.clone(), BOX, Some(paint));
    });
    rows.push((
        "a part of it",
        Box::new(|canvas| {
            let part = Rect::new(2.0, 5.0, 11.0, 16.0);
            canvas.draw_image_region(image.clone(), part, BOX, None);
        }),
    ));
    rows.push((
        "filtered",
        Box::new(|canvas| {
            let grey = ColorFilter::Matrix(ColorMatrix::grayscale());
            canvas.draw_image_filtered(image.clone(), BOX, grey, None);
        }),
    ));
    rows.push((
        "repeated",
        Box::new(|canvas| {
            let place = Rect::new(-12.0, -9.0, 12.0, 9.0);
            canvas.draw_image_repeat(image.clone(), place, ImageRepeat::Repeat, None);
        }),
    ));
    hold_sheet("image", &rows);
}

#[test]
fn matrix_text() {
    let fonts = FontCollection::new();
    let style = TextStyle::new().with_font_size(15.0).with_color(INK);
    let word = |style: TextStyle| laid_out(&fonts, "Rg", style);
    let gradient =
        LinearGradient::horizontal([Color::rgb(20, 90, 200), Color::rgba(250, 60, 40, 200)]);
    let rows: Vec<Row<'_>> = [
        ("one colour", word(style.clone())),
        ("a gradient", word(style.clone().with_gradient(gradient))),
        (
            "underlined",
            word(style.clone().with_decoration(TextDecoration::UNDERLINE)),
        ),
        (
            "over its shadow",
            word(style.with_shadows(Arc::from([Shadow::new(
                Color::rgb(20, 40, 120),
                Offset::new(1.5, 2.0),
                2.0,
            )]))),
        ),
    ]
    .into_iter()
    .map(|(name, word)| {
        let row: Row<'_> = (
            name,
            Box::new(move |canvas| word.paint(canvas, Offset::new(-9.0, -9.0))),
        );
        row
    })
    .collect();
    hold_sheet("text", &rows);
}

#[test]
fn matrix_shadow() {
    let shade = Color::rgba(10, 20, 60, 220);
    let caster = Path::from_rrect(uneven());
    let contour = polygon(&[(-8.0, 6.0), (-4.0, -7.0), (8.0, 2.0)]);
    let sigma = BlurSigma::try_new(1.5).expect("a positive sigma");
    let cast = |side| {
        move |canvas: &mut Canvas| {
            canvas.draw_box_shadow(uneven(), side, Offset::new(2.0, 1.0), sigma, shade);
        }
    };
    hold_sheet(
        "shadow",
        &[
            (
                "of a rounded rectangle",
                Box::new(|canvas| canvas.draw_shadow(&caster, shade, 2.0)),
            ),
            (
                "of a contour",
                Box::new(|canvas| canvas.draw_shadow(&contour, shade, 2.0)),
            ),
            ("outside its box", Box::new(cast(BoxShadowSide::Outer))),
            ("inside its box", Box::new(cast(BoxShadowSide::inset(0.0)))),
        ],
    );
}
