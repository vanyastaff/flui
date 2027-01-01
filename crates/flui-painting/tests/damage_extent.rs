//! Damage-extent contracts of `DisplayList`: how far each recorded op can
//! change pixels, which the frame damage producer unions into the region it
//! repaints. Every extent must cover what the renderer actually writes, so a
//! partial repaint never leaves part of an op stale.

use flui_foundation::geometry::{Matrix4, Rect};
use flui_painting::styling::Color;
use flui_painting::{Canvas, DisplayList, DrawOp, paint::Paint};

/// The rect covering a bounded damage extent in the list's own space.
fn bounded(list: &DisplayList) -> Rect<f64> {
    list.damage_extent()
        .and_then(flui_painting::DamageExtent::covering_rect)
        .unwrap_or_else(|| panic!("expected a bounded damage extent, got {list:?}"))
}

/// A full-canvas fill has no `bounds()` (it is not a layout box), but it
/// changes every pixel its clip allows, so a damage region built from the
/// layout answer would leave the rest of the fill stale.
#[test]
pub(crate) fn a_color_fill_makes_the_extent_unbounded() {
    let rect = Rect::from_xywh(10.0, 10.0, 20.0, 20.0);
    let list = flui_painting::testing::record(|canvas| {
        canvas.draw_rect(rect, &Paint::fill(Color::RED));
        canvas.draw_color(Color::BLUE, flui_painting::paint::BlendMode::SrcOver);
    });
    assert_eq!(list.bounds(), Some(rect), "the layout box ignores the fill");
    assert_eq!(
        list.damage_extent(),
        Some(flui_painting::DamageExtent::Unbounded)
    );

    let paint_fill = flui_painting::testing::record(|canvas| {
        canvas.draw_paint(&Paint::fill(Color::RED));
    });
    assert_eq!(
        paint_fill.damage_extent(),
        Some(flui_painting::DamageExtent::Unbounded)
    );
    let unbounded_layer = flui_painting::testing::record(|canvas| {
        canvas.save_layer(None, &Paint::fill(Color::RED));
        canvas.restore();
    });
    assert_eq!(
        unbounded_layer.damage_extent(),
        Some(flui_painting::DamageExtent::Unbounded)
    );
    assert_eq!(
        flui_painting::testing::record(|canvas| canvas.clip_rect(rect)).damage_extent(),
        None,
        "a clip draws nothing"
    );
}

/// A mark the font raises over its letter, or hangs below it, takes the ink as
/// far as it moved.
#[test]
pub(crate) fn a_mark_off_the_baseline_takes_the_ink_with_it() {
    use flui_foundation::TextDirection;
    use flui_painting::typography::{TextSpan, TextStyle};
    use flui_painting::{FontCollection, TextContext, TextPainter};

    let mut ctx = TextContext::new(&FontCollection::new());
    // The ink's top and bottom, and the highest and lowest pen of its glyphs.
    let mut ink = |text: &str| {
        let style = TextStyle::new().with_font_size(40.0);
        let mut painter = TextPainter::new()
            .with_text(TextSpan::styled(text, style))
            .with_text_direction(TextDirection::Ltr);
        painter
            .layout(&mut ctx, 0.0, f64::INFINITY)
            .expect("lays out");
        let paragraph = flui_painting::testing::record(|canvas| {
            painter.paint(canvas, flui_foundation::geometry::Offset::ZERO);
        })
        .iter()
        .find_map(|command| match &command.op {
            DrawOp::Paragraph { paragraph, .. } => Some(std::sync::Arc::clone(paragraph)),
            _ => None,
        })
        .expect("a paragraph is drawn");
        let pens = paragraph
            .runs()
            .flat_map(|run| run.glyphs().iter().map(|glyph| f64::from(glyph.dy)))
            .fold((0.0_f64, 0.0_f64), |(high, low), dy| {
                (high.min(dy), low.max(dy))
            });
        let ink = paragraph.ink_bounds().expect("Roboto states its bounds");
        (ink.min.y, ink.max.y, pens)
    };
    let (top, bottom, level) = ink("Q");
    assert_eq!(level, (0.0, 0.0));
    let mut moved = (0.0_f64, 0.0_f64);
    for text in ["Q\u{301}", "Q\u{323}", "Q\u{327}"] {
        let (high, low, pens) = ink(text);
        assert!(
            (high - (top + pens.0)).abs() < 1e-3,
            "{text:?}: top {high}, {pens:?}"
        );
        assert!(
            (low - (bottom + pens.1)).abs() < 1e-3,
            "{text:?}: bottom {low}, {pens:?}"
        );
        moved = (moved.0.min(pens.0), moved.1.max(pens.1));
    }
    assert!(
        moved.0 < 0.0 && moved.1 > 0.0,
        "one mark is raised and one hangs: {moved:?}"
    );
}

/// A glyph's ink box is its face's bounds about its pen: it grows with the size of
/// the text and the constant margin does not, a leaning face reaches as far again on
/// either side, and a second glyph moves the right edge by the first one's advance.
#[test]
pub(crate) fn an_ink_box_is_the_faces_bounds_about_the_pens() {
    use flui_foundation::TextDirection;
    use flui_painting::typography::{FontStyle, TextBaseline, TextSpan, TextStyle};
    use flui_painting::{FontCollection, TextContext, TextPainter};

    let mut ctx = TextContext::new(&FontCollection::new());
    // The box, its top and bottom told from the baseline.
    let mut ink = |text: &str, style: TextStyle| {
        let mut painter = TextPainter::new()
            .with_text(TextSpan::styled(text, style))
            .with_text_direction(TextDirection::Ltr);
        painter
            .layout(&mut ctx, 0.0, f64::INFINITY)
            .expect("lays out");
        let baseline = painter.compute_distance_to_actual_baseline(TextBaseline::Alphabetic);
        let ink = flui_painting::testing::record(|canvas| {
            painter.paint(canvas, flui_foundation::geometry::Offset::ZERO);
        })
        .iter()
        .find_map(|command| match &command.op {
            DrawOp::Paragraph { paragraph, .. } => paragraph.ink_bounds(),
            _ => None,
        })
        .expect("Roboto states its bounds");
        let sides = [
            -ink.min.x,
            baseline - ink.min.y,
            ink.max.x,
            ink.max.y - baseline,
        ];
        (sides, painter.width())
    };
    let sized = |size| TextStyle::new().with_font_size(size);
    let near = |was: f64, is: f64| (was - is).abs() < 0.05;

    let (small, advance) = ink("n", sized(40.0));
    let (large, _) = ink("n", sized(80.0));
    for (small, large) in small.into_iter().zip(large) {
        let margin = 2.0 * small - large;
        assert!(near(margin, 2.0), "{small} at 40 px, {large} at 80 px");
        assert!(small > 2.0 + 0.05 * 40.0, "the face has bounds: {small}");
    }

    let (two, _) = ink("nn", sized(40.0));
    assert!(near(two[2], small[2] + advance), "{two:?}, {small:?}");
    assert!(near(two[0], small[0]), "{two:?}, {small:?}");

    let (leaning, _) = ink("n", sized(40.0).with_font_style(FontStyle::Italic));
    let lean = leaning[0] - small[0];
    assert!(
        lean > 1.0,
        "a synthetic oblique leans: {leaning:?}, {small:?}"
    );
    assert!(near(leaning[2], small[2] + lean), "{leaning:?}, {small:?}");
}

/// Every glyph bitmap the rasterizer produces for a paragraph lies inside
/// the list's damage extent, however far the ink reaches past the laid-out
/// box: under a line height a third of the font size, the glyphs' ascenders
/// and descenders stand well outside the line box; a synthetic bold grows
/// each outline and a synthetic oblique leans it; a trailing break adds an
/// empty line; CJK and emoji faces come from the host.
///
/// The oracle is the rasterizer itself: each glyph's bitmap placed as the
/// engine places it (`ShapedRun::placed_glyphs` plus the bitmap's bearings,
/// drawn by a `FontRasterizer`), not a restatement of how the extent is
/// computed.
#[test]
pub(crate) fn paragraph_extent_covers_every_rasterized_glyph() {
    use flui_foundation::TextDirection;
    use flui_foundation::geometry::Offset;
    use flui_painting::glyphs::FontRasterizer;
    use flui_painting::typography::{FontStyle, FontWeight, TextSpan, TextStyle};
    use flui_painting::{FontCollection, TextPainter, glyphs::GlyphRasterizer};

    let bundled = FontCollection::new();
    let scan = flui_painting::HostFonts::scan();
    let host = FontCollection::with_host_fonts(&scan);
    let size = TextStyle::new().with_font_size(40.0);
    let rows: [(&str, &str, TextStyle, bool); 8] = [
        // The heaviest weight under a skew, at a display size where the
        // emboldener's miters at the apexes reach farthest, and at a size
        // below 9 px, where the fake-bold ratio is widest.
        (
            "synthetic_black_italic",
            "WAVE",
            TextStyle::new()
                .with_font_size(200.0)
                .with_font_weight(FontWeight::W900)
                .with_font_style(FontStyle::Italic),
            false,
        ),
        (
            "synthetic_black_small",
            "WAVE",
            TextStyle::new()
                .with_font_size(8.0)
                .with_font_weight(FontWeight::W900),
            false,
        ),
        ("latin", "Hello, FLUI!", size.clone(), false),
        (
            "tight_line_height",
            "Hgjpqy|",
            size.clone().with_height(0.3),
            false,
        ),
        (
            "synthetic_bold",
            "Hamburg",
            size.clone().with_font_weight(FontWeight::W700),
            false,
        ),
        (
            "synthetic_italic",
            "Hamburg",
            size.clone().with_font_style(FontStyle::Italic),
            false,
        ),
        ("multi_line", "Hg\nqy\n", size.clone(), false),
        ("cjk_and_emoji", "你好 😀", size, true),
    ];
    for (name, text, style, on_host) in rows {
        if on_host && !flui_painting::testing::host_chain_covers(&scan, text) {
            println!("{name}: skipped, no host face covers {text:?}");
            continue;
        }
        let tight = style.height().is_some();
        let mut painter = TextPainter::new()
            .with_text(TextSpan::new(text).with_style(style))
            .with_text_direction(TextDirection::Ltr);
        painter
            .layout(
                &mut flui_painting::TextContext::new(if on_host { &host } else { &bundled }),
                0.0,
                f64::INFINITY,
            )
            .expect("valid fixture lays out");
        let origin = Offset::new(40.0, 50.0);
        let mut canvas = Canvas::new();
        painter.paint(&mut canvas, origin);
        let list = canvas.finish();
        let extent = bounded(&list);

        let (paragraph, offset) = list
            .iter()
            .find_map(|command| match &command.op {
                DrawOp::Paragraph {
                    paragraph, offset, ..
                } => Some((paragraph.clone(), *offset)),
                _ => None,
            })
            .expect("the painter records a paragraph");
        let mut rasterizer = FontRasterizer::new();
        let mut glyphs = 0;
        let mut past_box = false;
        let layout_box = list.bounds().expect("a painted span has bounds");
        for run in paragraph.runs() {
            let key = rasterizer
                .fonts_mut()
                .prepare_run(&run)
                .expect("a shaped face registers");
            for glyph in run.placed_glyphs(key, (0.0, 0.0), (offset.dx, offset.dy), 1.0) {
                let Some(image) = rasterizer.rasterize(glyph.key) else {
                    continue;
                };
                if image.width() == 0 || image.height() == 0 {
                    continue;
                }
                glyphs += 1;
                let ink = Rect::from_xywh(
                    f64::from(glyph.x + image.left()),
                    f64::from(glyph.y - image.top()),
                    f64::from(image.width()),
                    f64::from(image.height()),
                );
                past_box |= !layout_box.contains_rect(&ink);
                assert!(
                    extent.contains_rect(&ink),
                    "{name}: glyph ink {ink:?} escapes the damage extent {extent:?}"
                );
            }
        }
        assert!(glyphs > 0, "precondition: {name} rasterizes glyphs");
        if tight {
            assert!(
                past_box,
                "precondition: under a tight line height the ink leaves the layout box \
                 {layout_box:?}"
            );
        }
    }
}

/// A stroke's miter reaches a full width past the geometry (the layout box
/// adds half), and a shadow reaches 3.5 elevations: three blur sigmas of one
/// elevation each past a copy offset half an elevation down, the reach of the
/// GPU's analytic shadow (the layout box adds one elevation).
#[test]
pub(crate) fn stroke_and_shadow_extents_cover_their_outsets() {
    let rect = Rect::from_xywh(100.0, 100.0, 50.0, 50.0);
    let stroked = flui_painting::testing::record(|canvas| {
        canvas.draw_rect(rect, &Paint::stroke(Color::RED, 8.0));
    });
    assert_eq!(stroked.bounds(), Some(rect.expand(4.0)));
    assert_eq!(bounded(&stroked), rect.expand(8.0));

    let path = flui_painting::paint::Path::rectangle(rect);
    let shadow = flui_painting::testing::record(|canvas| {
        canvas.draw_shadow(&path, Color::BLACK, 6.0);
    });
    assert_eq!(shadow.bounds(), Some(rect.expand(6.0)));
    assert_eq!(bounded(&shadow), rect.expand(21.0));

    // A transform maps the widened local rect, as `bounds()` does.
    let scaled = flui_painting::testing::record(|canvas| {
        canvas.scale(2.0, 2.0);
        canvas.draw_rect(rect, &Paint::stroke(Color::RED, 8.0));
    });
    assert_eq!(
        bounded(&scaled),
        Matrix4::scaling(2.0, 2.0, 1.0).transform_rect(&rect.expand(8.0))
    );
}

/// A shadow's blur is carried by the map with its path: under `scale(4, 0.25)` its 3.5 elevations
/// reach four times as far across and a quarter as far down, whether the scale is the canvas's own
/// or a layer's above the list.
#[test]
pub(crate) fn a_shadows_extent_is_carried_by_a_scale_of_the_axes_apart() {
    use flui_painting::DamageExtent;

    let rect = Rect::from_xywh(10.0, 20.0, 10.0, 40.0);
    let path = flui_painting::paint::Path::rectangle(rect);
    let scale = Matrix4::scaling(4.0, 0.25, 1.0);
    // 3.5 x 2 = 7 past the path, scaled with it.
    let expected = Rect::from_ltrb(12.0, 3.25, 108.0, 16.75);

    let scaled = flui_painting::testing::record(|canvas| {
        canvas.scale(4.0, 0.25);
        canvas.draw_shadow(&path, Color::BLACK, 2.0);
    });
    assert_eq!(bounded(&scaled), expected, "a canvas scale");

    let plain = flui_painting::testing::record(|canvas| {
        canvas.draw_shadow(&path, Color::BLACK, 2.0);
    });
    assert_eq!(
        plain
            .damage_extent()
            .map(|extent| extent.transformed(&scale))
            .and_then(DamageExtent::covering_rect),
        Some(expected),
        "a layer's scale above the list"
    );
}

/// A draw an engine route blurs through its paint's mask filter (a
/// rectangle, an oval, a rounded rectangle and superellipse, a circle, an arc, a ring, a line,
/// a set of points, a path) covers three sigma of the blur and a pixel past
/// its ink, carried by the map: under `scale(4, 0.25)` four times as far across and a quarter as
/// far down. An image, whose mask filter
/// is dropped (ADR-0455 §2), and the same rectangle without a mask filter,
/// grow by nothing.
///
/// Red-check: return `extent` unchanged from `mask_blurred` and every blurred row covers its bare
/// ink only.
/// ```diff
/// src/display_list/command_ops.rs
/// -        Some(filter) => extent.map(|extent| extent.grown(3.0 * filter.sigma() + 1.0)),
/// +        Some(_) => extent,
/// ```
#[test]
pub(crate) fn a_mask_filters_extent_holds_its_blur() {
    use flui_foundation::geometry::{Point, RRect, RSuperellipse};
    use flui_painting::DamageExtent;
    use flui_painting::paint::{BlurStyle, Image, MaskFilter, Path, PointMode, StrokeJoin};

    let rect = Rect::from_xywh(10.0, 20.0, 30.0, 40.0);
    let sigma = 4.0;
    // Three sigma and a pixel.
    let reach = 13.0;
    let filter = MaskFilter::blur(BlurStyle::Normal, sigma).expect("a positive sigma");
    let blurred = Paint::fill(Color::RED).with_mask_filter(filter);
    type Draw<'a> = &'a dyn Fn(&mut flui_painting::Canvas, &Paint);
    let draws: [(&str, Draw<'_>, Rect<f64>); 12] = [
        ("rectangle", &|c, p| c.draw_rect(rect, p), rect),
        ("oval", &|c, p| c.draw_oval(rect, p), rect),
        (
            "rounded rectangle",
            &|c, p| c.draw_rrect(RRect::from_rect_circular(rect, 4.0), p),
            rect,
        ),
        (
            "rounded superellipse",
            &|c, p| c.draw_rsuperellipse(RSuperellipse::from_rect_circular(rect, 4.0), p),
            rect,
        ),
        (
            "circle",
            &|c, p| c.draw_circle(Point::new(25.0, 40.0), 15.0, p),
            Rect::from_ltrb(10.0, 25.0, 40.0, 55.0),
        ),
        (
            "line",
            &|c, p| c.draw_line(Point::new(10.0, 20.0), Point::new(40.0, 20.0), p),
            // A fill-style line reaches two stroke widths of at least one pixel.
            Rect::from_ltrb(8.0, 18.0, 42.0, 22.0),
        ),
        (
            "points (width 0 hairline)",
            &|c, p| c.draw_points_with_mode(PointMode::Points, vec![Point::new(10.0, 20.0)], p),
            Rect::from_ltrb(8.0, 18.0, 12.0, 22.0),
        ),
        (
            "points (lines)",
            &|c, p| {
                c.draw_points_with_mode(
                    PointMode::Lines,
                    vec![Point::new(10.0, 20.0), Point::new(40.0, 20.0)],
                    p,
                );
            },
            Rect::from_ltrb(8.0, 18.0, 42.0, 22.0),
        ),
        (
            "points (polygon)",
            &|c, p| {
                c.draw_points_with_mode(
                    PointMode::Polygon,
                    vec![
                        Point::new(10.0, 20.0),
                        Point::new(40.0, 20.0),
                        Point::new(40.0, 50.0),
                    ],
                    p,
                );
            },
            Rect::from_ltrb(8.0, 18.0, 42.0, 52.0),
        ),
        ("path", &|c, p| c.draw_path(&Path::rectangle(rect), p), rect),
        ("arc", &|c, p| c.draw_arc(rect, 0.4, 2.0, true, p), rect),
        (
            "ring",
            &|c, p| {
                c.draw_drrect(
                    RRect::from_rect_circular(rect, 4.0),
                    RRect::from_rect_circular(rect.expand(-6.0), 2.0),
                    p,
                );
            },
            rect,
        ),
    ];
    for (name, draw, ink) in draws {
        let list = flui_painting::testing::record(|canvas| draw(canvas, &blurred));
        assert_eq!(
            list.damage_extent(),
            Some(DamageExtent::Bounded(ink.expand(reach))),
            "{name}"
        );
        let scaled = flui_painting::testing::record(|canvas| {
            canvas.scale(4.0, 0.25);
            draw(canvas, &blurred);
        });
        let device = Matrix4::scaling(4.0, 0.25, 1.0).transform_rect(&ink.expand(reach));
        assert_eq!(bounded(&scaled), device, "{name} under scale(4, 0.25)");
    }

    let sharp = flui_painting::testing::record(|canvas| {
        canvas.draw_rect(rect, &Paint::fill(Color::RED));
        canvas.draw_image(Image::from_rgba8(1, 1, vec![255; 4]), rect, Some(&blurred));
    });
    assert_eq!(sharp.damage_extent(), Some(DamageExtent::Bounded(rect)));

    // A ring's stroke follows the inner contour where that one stands past the outer one, and a
    // fill never reaches it.
    let past = rect.translate_offset(flui_foundation::geometry::Offset::new(100.0, 0.0));
    let ring_of = |paint: &Paint| {
        flui_painting::testing::record(|canvas| {
            canvas.draw_drrect(
                RRect::from_rect_circular(rect, 4.0),
                RRect::from_rect_circular(past, 4.0),
                paint,
            );
        })
    };
    assert_eq!(bounded(&ring_of(&Paint::fill(Color::RED))), rect);
    let stroked = ring_of(&Paint::stroke(Color::RED, 2.0));
    assert_eq!(bounded(&stroked), rect.union(&past).expand(4.0));
    assert_eq!(stroked.bounds(), Some(rect.union(&past).expand(1.0)));

    // Stroked points of positive width and mitred polylines combine their
    // stroke reach with the `3 * sigma + 1` of the blur.
    let stroked_point = flui_painting::testing::record(|canvas| {
        canvas.draw_points_with_mode(
            PointMode::Points,
            vec![Point::new(50.0, 60.0)],
            &Paint::stroke(Color::RED, 6.0).with_mask_filter(filter),
        );
    });
    assert_eq!(
        stroked_point.damage_extent(),
        Some(DamageExtent::Bounded(
            Rect::from_ltrb(38.0, 48.0, 62.0, 72.0).expand(reach)
        )),
        "stroked point width 6"
    );
    let stroked_lines = flui_painting::testing::record(|canvas| {
        canvas.draw_points_with_mode(
            PointMode::Lines,
            vec![Point::new(10.0, 20.0), Point::new(40.0, 20.0)],
            &Paint::stroke(Color::RED, 6.0).with_mask_filter(filter),
        );
    });
    assert_eq!(
        stroked_lines.damage_extent(),
        Some(DamageExtent::Bounded(
            Rect::from_ltrb(-2.0, 8.0, 52.0, 32.0).expand(reach)
        )),
        "stroked lines width 6"
    );
    let mitred_poly = flui_painting::testing::record(|canvas| {
        canvas.draw_points_with_mode(
            PointMode::Polygon,
            vec![
                Point::new(16.0, 56.0),
                Point::new(60.0, 64.0),
                Point::new(16.0, 72.0),
            ],
            &Paint::stroke(Color::RED, 12.0)
                .with_stroke_join(StrokeJoin::Miter)
                .with_stroke_miter_limit(8.0)
                .with_mask_filter(filter),
        );
    });
    assert_eq!(
        mitred_poly.damage_extent(),
        Some(DamageExtent::Bounded(
            Rect::from_ltrb(16.0, 56.0, 60.0, 72.0)
                .expand(48.0)
                .expand(reach)
        )),
        "mitred polygon width 12 limit 8"
    );
}

/// A line and a point are stroked whatever the paint's style: the renderer
/// draws a fill-style `draw_line` at its raw `stroke_width`, and a point as a
/// circle of half of it, so their extents reach that far too rather than
/// collapsing to the bare geometry.
#[test]
pub(crate) fn fill_style_lines_and_points_reach_their_stroke_width() {
    use flui_foundation::geometry::Point;
    use flui_painting::paint::PointMode;

    let mut paint = Paint::fill(Color::RED);
    paint.stroke_width = 6.0;
    let line = flui_painting::testing::record(|canvas| {
        canvas.draw_line(Point::new(10.0, 20.0), Point::new(90.0, 20.0), &paint);
    });
    let extent = bounded(&line);
    assert!(
        extent.contains_rect(&Rect::from_ltrb(7.0, 17.0, 93.0, 23.0)),
        "the line's 6 px body is covered: {extent:?}"
    );

    let points = flui_painting::testing::record(|canvas| {
        canvas.draw_points_with_mode(PointMode::Points, vec![Point::new(50.0, 50.0)], &paint);
    });
    let extent = bounded(&points);
    assert!(
        extent.contains_rect(&Rect::from_ltrb(47.0, 47.0, 53.0, 53.0)),
        "the point's 3 px radius is covered: {extent:?}"
    );
}

/// A mitred join reaches `limit / 2` stroke widths past its corner before it is bevelled
/// (ADR-0455 §3), past the two widths a square cap on a corner reaches once the limit passes 4:
/// a path, a polyline of points and a pie cover their miter tips at limits of 8 and 16, and a
/// bevelled or rounded join, or a miter under a limit of 4, keeps the two widths.
#[test]
pub(crate) fn a_mitred_join_extent_reaches_its_miter_limit() {
    use flui_foundation::geometry::Point;
    use flui_painting::paint::{Path, PointMode, StrokeCap, StrokeJoin};

    // An acute V with its corner at (60, 64): its segments meet at about 20.6 degrees, a miter
    // ratio of 1 / sin(10.3 degrees) ~= 5.59, so a 12-wide miter's tip is at x ~= 93.5.
    let corner = [
        Point::new(16.0, 56.0),
        Point::new(60.0, 64.0),
        Point::new(16.0, 72.0),
    ];
    let tip = Rect::from_ltrb(60.0, 63.0, 93.6, 65.0);
    let mut v = Path::new();
    v.move_to(corner[0]);
    v.line_to(corner[1]);
    v.line_to(corner[2]);
    let mitred = Paint::stroke(Color::RED, 12.0).with_stroke_miter_limit(8.0);

    let path = flui_painting::testing::record(|canvas| canvas.draw_path(&v, &mitred));
    let extent = bounded(&path);
    assert!(extent.contains_rect(&tip), "a path's miter tip: {extent:?}");

    let polyline = flui_painting::testing::record(|canvas| {
        canvas.draw_points_with_mode(PointMode::Polygon, corner.to_vec(), &mitred);
    });
    let extent = bounded(&polyline);
    assert!(
        extent.contains_rect(&tip),
        "a polyline's miter tip: {extent:?}"
    );

    // A pie of 8 degrees around (64, 64), radius 40: its centre join, of the same 8 degrees,
    // has a ratio of 1 / sin(4 degrees) ~= 14.3, so at a limit of 16 a 12-wide miter reaches
    // 86 left of the centre, past the oval's rect and two widths around it.
    let pie_paint = mitred.clone().with_stroke_miter_limit(16.0);
    let pie = flui_painting::testing::record(|canvas| {
        canvas.draw_arc(
            Rect::from_ltrb(24.0, 24.0, 104.0, 104.0),
            (-4.0_f64).to_radians(),
            8.0_f64.to_radians(),
            true,
            &pie_paint,
        );
    });
    let extent = bounded(&pie);
    assert!(
        extent.contains_rect(&Rect::from_ltrb(-21.5, 63.0, 64.0, 65.0)),
        "a pie's centre miter: {extent:?}"
    );

    // Under a limit of 4 a miter reaches less than the two widths a square cap on a corner
    // does, and the extent keeps those two widths.
    for limit in [1.0, 2.0, 3.0] {
        let paint = mitred
            .clone()
            .with_stroke_miter_limit(limit)
            .with_stroke_cap(StrokeCap::Square);
        let path = flui_painting::testing::record(|canvas| canvas.draw_path(&v, &paint));
        assert_eq!(
            bounded(&path),
            Rect::from_ltrb(16.0, 56.0, 60.0, 72.0).expand(24.0),
            "a miter limit of {limit}: two widths"
        );
    }

    for join in [StrokeJoin::Bevel, StrokeJoin::Round] {
        let paint = mitred.clone().with_stroke_join(join);
        let path = flui_painting::testing::record(|canvas| canvas.draw_path(&v, &paint));
        assert_eq!(
            bounded(&path),
            Rect::from_ltrb(16.0, 56.0, 60.0, 72.0).expand(24.0),
            "{join:?}: two widths"
        );
    }
}

/// An extent that leaves the `f64` range is unbounded: a miter limit whose reach overflows, a
/// finite reach that carries an edge past `f64::MAX`, a scale that carries a finite extent past
/// it, and a reach that grows a finite rect past it. No damage is published with an infinite
/// edge, which a transform's zero entries would turn into `NaN`.
#[test]
pub(crate) fn an_extent_past_the_f64_range_is_unbounded() {
    use flui_foundation::geometry::Point;
    use flui_painting::DamageExtent;
    use flui_painting::paint::Path;

    let mut v = Path::new();
    v.move_to(Point::new(0.0, 0.0));
    v.line_to(Point::new(40.0, 20.0));
    v.line_to(Point::new(0.0, 40.0));
    let huge_limit = Paint::stroke(Color::RED, 12.0).with_stroke_miter_limit(f64::MAX);
    let list = flui_painting::testing::record(|canvas| canvas.draw_path(&v, &huge_limit));
    assert_eq!(
        list.damage_extent(),
        Some(DamageExtent::Unbounded),
        "a miter reach past f64"
    );

    let mut far = Path::new();
    far.move_to(Point::new(0.0, 0.0));
    far.line_to(Point::new(1.7e308, 0.0));
    far.line_to(Point::new(0.0, 40.0));
    let wide = Paint::stroke(Color::RED, 1e307);
    let list = flui_painting::testing::record(|canvas| canvas.draw_path(&far, &wide));
    assert_eq!(
        list.damage_extent(),
        Some(DamageExtent::Unbounded),
        "a finite reach of 2e307 past an edge at 1.7e308"
    );

    let near = Rect::from_ltrb(0.0, 0.0, 1e308, 1e308);
    assert_eq!(
        DamageExtent::Bounded(near).transformed(&Matrix4::scaling(4.0, 4.0, 1.0)),
        DamageExtent::Unbounded,
        "a scale of 4 past f64"
    );
    assert_eq!(
        DamageExtent::Bounded(near.expand(1e308)).covering_rect(),
        None,
        "a reach of 1e308 past f64"
    );
}

/// An atlas sprite's extent is where the renderer lands it, the sprite's size
/// at its transform's translation, not the source rect mapped by the
/// transform (which is where the sprite sits in the image).
#[test]
pub(crate) fn atlas_extent_covers_the_sprite_destination() {
    let image = flui_painting::paint::Image::solid_color(64, 64, Color::RED);
    // Two sprites at non-zero atlas source offsets:
    // - Sprite 0: 10x10 at source (50, 50) translated to (100, 100) -> (100, 100)-(110, 110).
    // - Sprite 1: 15x8 at source (20, 40) scaled 2x then translated to (200, 50) -> (200, 50)-(230, 66).
    let scaled_translated =
        Matrix4::translation(200.0, 50.0, 0.0) * Matrix4::scaling(2.0, 2.0, 1.0);
    let list = flui_painting::testing::record(|canvas| {
        canvas.draw_atlas(
            image.clone(),
            vec![
                Rect::from_ltrb(50.0, 50.0, 60.0, 60.0),
                Rect::from_ltrb(20.0, 40.0, 35.0, 48.0),
            ],
            vec![Matrix4::translation(100.0, 100.0, 0.0), scaled_translated],
            None,
            flui_painting::paint::BlendMode::SrcOver,
            None,
        );
    });
    let expected = Rect::from_ltrb(100.0, 50.0, 230.0, 110.0);
    assert_eq!(
        list.bounds(),
        Some(expected),
        "DisplayList::bounds() unions each sprite's local (0, 0, w, h) quad mapped by its transform"
    );
    let extent = bounded(&list);
    assert!(
        extent.contains_rect(&expected),
        "damage extent covers all placed and transformed sprites: {extent:?}"
    );

    // Projective per-sprite transform in a non-first slot reports unbounded damage.
    let mut projective = Matrix4::translation(10.0, 20.0, 0.0);
    projective.m[3] = 0.05;
    let projective_list = flui_painting::testing::record(|canvas| {
        canvas.draw_atlas(
            image,
            vec![
                Rect::from_ltrb(0.0, 0.0, 8.0, 8.0),
                Rect::from_ltrb(32.0, 16.0, 48.0, 24.0),
            ],
            vec![Matrix4::IDENTITY, projective],
            None,
            flui_painting::paint::BlendMode::SrcOver,
            None,
        );
    });
    assert_eq!(
        projective_list.damage_extent(),
        Some(flui_painting::DamageExtent::Unbounded)
    );
}

/// An empty bounded save layer's extent is its bounds mapped through the
/// transform it was recorded under: the region the engine composites it
/// over, which a destination-replacing mode changes in full. Under
/// `translate(4, 0) scale(2)`, local `(0, 0, 16, 16)` is `(4, 0)-(36, 32)`.
///
/// This pins the extent the damage producer already reported before the
/// engine honoured it; it is the damage half of ADR-0099, whose pixels
/// `flui-engine`'s readbacks pin.
#[test]
pub(crate) fn a_bounded_save_layer_extent_is_its_mapped_bounds() {
    let list = flui_painting::testing::record(|canvas| {
        canvas.translate(4.0, 0.0);
        canvas.scale(2.0, 2.0);
        canvas.save_layer(
            Some(Rect::from_xywh(0.0, 0.0, 16.0, 16.0)),
            &Paint::fill(Color::WHITE).with_blend_mode(flui_painting::paint::BlendMode::Src),
        );
        canvas.restore();
    });
    assert_eq!(bounded(&list), Rect::from_ltrb(4.0, 0.0, 36.0, 32.0));
}

/// Every blend mode's coverage class, checked against what `Color::blend`,
/// the CPU blend the damage and filter predicates stand for, does with it: a
/// transparent source, the destination factor, coverage folded into the
/// source against coverage interpolated, and a source over a transparent
/// destination. The list is complete by construction, so no mode escapes.
#[test]
pub(crate) fn every_blend_mode_is_classified_by_its_cpu_blend() {
    use flui_painting::paint::{ColorFilter, CoverageClass};

    fn premultiplied(color: Color) -> [f32; 4] {
        let [r, g, b, a] = color.to_rgba_f32_array();
        [r * a, g * a, b * a, a]
    }
    fn close(a: [f32; 4], b: [f32; 4], tolerance: f32) -> bool {
        a.iter().zip(b).all(|(a, b)| (a - b).abs() <= tolerance)
    }
    let opaque = Color::rgba(200, 120, 60, 255);
    let translucent = Color::rgba(40, 180, 220, 128);
    let coverage = 0.5;

    for &mode in flui_painting::testing::EVERY_BLEND_MODE {
        let class = mode.coverage_class();
        // Coverage folded into the source alpha, and the coverage-correct
        // `mix(destination, blend(source, destination), coverage)`.
        let folded = |source: Color, destination: Color| {
            let [r, g, b, a] = source.to_rgba_f32_array();
            let source = Color::from_rgba_f32_array([r, g, b, a * coverage]);
            premultiplied(source.blend(destination, mode))
        };
        let mixed = |source: Color, destination: Color| -> [f32; 4] {
            let destination_pm = premultiplied(destination);
            let full = premultiplied(source.blend(destination, mode));
            std::array::from_fn(|i| destination_pm[i] + (full[i] - destination_pm[i]) * coverage)
        };

        // A transparent source keeps the destination.
        let keeps = match class {
            CoverageClass::Absorbing | CoverageClass::Saturating | CoverageClass::Advanced => true,
            CoverageClass::Replacing | CoverageClass::Masking => false,
        };
        for destination in [opaque, translucent] {
            let kept = close(
                premultiplied(Color::TRANSPARENT.blend(destination, mode)),
                premultiplied(destination),
                1e-4,
            );
            assert_eq!(
                kept, keeps,
                "{mode:?} is {class:?}: a transparent source over {destination:?}"
            );
        }

        // The destination factor: a faint black source contributes nothing
        // of its own, so what is left of an opaque destination is that factor
        // times the destination.
        let faint = Color::rgba(0, 0, 0, 64);
        let left = premultiplied(faint.blend(opaque, mode));
        let destination = premultiplied(opaque);
        let alpha = 64.0 / 255.0;
        let scaled = |k: f32| -> [f32; 4] { std::array::from_fn(|i| destination[i] * k) };
        let rgb = |c: [f32; 4]| [c[0], c[1], c[2], 0.0];
        let factor_matches = match class {
            // `One`, `1 - srcAlpha`, or `1 - src`, which is `One` for black.
            CoverageClass::Absorbing => {
                close(rgb(left), rgb(destination), 2.0 / 255.0)
                    || close(rgb(left), rgb(scaled(1.0 - alpha)), 2.0 / 255.0)
            }
            // `One`, plus a source that adds nothing.
            CoverageClass::Saturating => close(rgb(left), rgb(destination), 2.0 / 255.0),
            // `Zero`.
            CoverageClass::Replacing => close(rgb(left), [0.0; 4], 1e-4),
            // `srcAlpha`.
            CoverageClass::Masking => close(rgb(left), rgb(scaled(alpha)), 2.0 / 255.0),
            // A blend function of the destination colour: no single factor.
            CoverageClass::Advanced => true,
        };
        assert!(
            factor_matches,
            "{mode:?} is {class:?}, but a faint black source leaves {left:?} of {destination:?}"
        );

        // Folding coverage into the source agrees with interpolating it,
        // except where the class says it cannot.
        let translucent_green = Color::rgba(0, 220, 40, 128);
        let light = Color::rgba(200, 200, 200, 255);
        match class {
            CoverageClass::Absorbing | CoverageClass::Advanced => {
                for source in [translucent_green, light] {
                    for destination in [opaque, translucent] {
                        let (folded, mixed) =
                            (folded(source, destination), mixed(source, destination));
                        assert!(
                            close(folded, mixed, 2.0 / 255.0),
                            "{mode:?} is {class:?}: {source:?} over {destination:?} folds to \
                             {folded:?}, interpolates to {mixed:?}"
                        );
                    }
                }
            }
            // The sum saturates: folding agrees only below the clamp.
            CoverageClass::Saturating => {
                assert!(
                    close(
                        folded(translucent_green, opaque),
                        mixed(translucent_green, opaque),
                        2.0 / 255.0
                    ),
                    "{mode:?}: below the clamp, folding is exact"
                );
                let (folded, mixed) = (folded(light, opaque), mixed(light, opaque));
                assert!(
                    (folded[0] - mixed[0]).abs() >= 16.0 / 255.0,
                    "{mode:?}: past the clamp, folding saturates early ({folded:?} against \
                     {mixed:?})"
                );
            }
            // The exact gap is 100/255 in red; assert well inside it.
            CoverageClass::Replacing | CoverageClass::Masking => {
                let (folded, mixed) = (
                    folded(translucent_green, opaque),
                    mixed(translucent_green, opaque),
                );
                assert!(
                    mixed[0] - folded[0] >= 64.0 / 255.0,
                    "{mode:?} is {class:?}: folding should lose the uncovered destination \
                     ({folded:?} against {mixed:?})"
                );
            }
        }

        // The dual question: a source over a transparent destination.
        assert_eq!(
            ColorFilter::mode(Color::BLUE, mode).modifies_transparent_black(),
            Color::BLUE
                .blend(Color::TRANSPARENT, mode)
                .to_rgba_f32_array()[3]
                > 0.0,
            "{mode:?}: a blue filter over a transparent pixel"
        );
    }
}

/// Which colour filters paint a transparent pixel: the answer a damage
/// producer widens a filter layer's footprint by. The blend half,
/// `ColorFilter::Mode` per blend mode, is
/// `every_blend_mode_is_classified_by_its_cpu_blend`.
#[test]
pub(crate) fn transparent_black_predicates() {
    use flui_painting::paint::{
        BlendMode, ColorAdjustment, ColorFilter, ColorMatrix, FilterAmount, FilterLength,
        ImageFilter,
    };
    let [one, two] = [1.0, 2.0].map(FilterLength::new);

    assert!(
        !ColorFilter::Mode {
            color: Color::TRANSPARENT,
            blend_mode: BlendMode::Src,
        }
        .modifies_transparent_black()
    );
    assert!(!ColorFilter::grayscale().modifies_transparent_black());
    let mut offset = [0.0_f32; 20];
    offset[19] = 1.0;
    let visible = ColorMatrix::new(offset);
    assert!(ColorFilter::matrix(visible).modifies_transparent_black());
    assert!(!ColorFilter::linear_to_srgb_gamma().modifies_transparent_black());

    // A blend and then a matrix paints a transparent pixel when its blend does,
    // whatever the matrix, or when its matrix lifts the alpha of the
    // transparent black its blend left.
    let invert = ColorMatrix::invert();
    assert!(
        !ColorFilter::mode_then_matrix(Color::BLUE, BlendMode::SrcIn, invert)
            .modifies_transparent_black()
    );
    assert!(
        ColorFilter::mode_then_matrix(Color::BLUE, BlendMode::Src, invert)
            .modifies_transparent_black()
    );
    assert!(
        ColorFilter::mode_then_matrix(Color::BLUE, BlendMode::SrcIn, visible)
            .modifies_transparent_black()
    );

    // An image filter answers as the colour matrix it applies, through a
    // composition too; a blur or a morphology keeps transparent transparent.
    let mut colour_only = *ColorMatrix::identity().values();
    colour_only[4] = 1.0;
    let colour_only = ColorMatrix::new(colour_only);
    assert!(ImageFilter::Matrix(visible).modifies_transparent_black());
    assert!(!ImageFilter::Matrix(colour_only).modifies_transparent_black());
    assert!(
        ImageFilter::ColorAdjust(ColorAdjustment::Matrix(visible)).modifies_transparent_black()
    );
    assert!(
        !ImageFilter::ColorAdjust(ColorAdjustment::Brightness(FilterAmount::new(0.5)))
            .modifies_transparent_black()
    );
    assert!(
        ImageFilter::Compose(vec![ImageFilter::blur(two), ImageFilter::Matrix(visible)])
            .modifies_transparent_black()
    );
    for filter in [
        ImageFilter::blur(two),
        ImageFilter::dilate(two),
        ImageFilter::erode(two),
        ImageFilter::Compose(vec![ImageFilter::blur(two), ImageFilter::dilate(one)]),
    ] {
        assert!(!filter.modifies_transparent_black(), "{filter:?}");
    }
}

/// A border whose sides differ in colour changes the pixels of its outer edge, a side aligned
/// outside its box included, and one more off an axis-parallel map.
#[test]
pub(crate) fn a_border_extent_is_its_outer_edge() {
    use flui_foundation::geometry::DevicePixelRatio;
    use flui_painting::styling::{
        Border, BorderSide, BorderStyle, BoxDecoration, DecorationPaintOptions,
    };

    let side = |color, width| BorderSide::new(color, width, BorderStyle::Solid);
    let border = Border {
        top: Some(side(Color::RED, 4.0).with_stroke_align(1.0)),
        right: Some(side(Color::BLUE, 4.0)),
        bottom: Some(side(Color::RED, 4.0)),
        left: Some(side(Color::BLUE, 4.0).with_stroke_align(1.0)),
    };
    let rect = Rect::from_xywh(10.0, 20.0, 40.0, 60.0);
    let outer = Rect::from_ltrb(6.0, 16.0, 50.0, 80.0);
    for map in [
        Matrix4::IDENTITY,
        Matrix4::scaling(4.0, 0.25, 1.0),
        Matrix4::rotation_z(0.5),
    ] {
        let list = flui_painting::testing::record(|canvas| {
            canvas.transform(map);
            BoxDecoration::new().set_border(Some(border)).paint(
                canvas,
                rect,
                DevicePixelRatio::ONE,
                DecorationPaintOptions::default(),
            );
        });
        assert_eq!(list.len(), 1);
        assert_eq!(bounded(&list), map.transform_rect(&outer), "{map:?}");
        assert_eq!(list.bounds(), Some(map.transform_rect(&outer)), "{map:?}");
    }
}

/// A box's outer shadow changes the pixels of its silhouette at its offset and,
/// past them, three sigma of its blur and one pixel in every direction of the
/// target; a sharp one changes nothing past the silhouette, and an inner one
/// nothing outside its box. `bounds()` holds the same reach.
///
/// Red-check: drop the offset and the outer rows differ.
/// ```diff
/// src/display_list/command_ops.rs
/// -                    BoxShadowSide::Outer => DamageExtent::Bounded(
/// -                        silhouette.translate_offset(*offset).expand(sigma.reach()),
/// +                    BoxShadowSide::Outer => DamageExtent::Bounded(
/// +                        silhouette.expand(sigma.reach()),
/// ```
///
/// Red-check: answer with the elevation's 3.5 times the blur and the blurred outer row differs.
/// ```diff
/// src/display_list/command_ops.rs
/// -                        silhouette.translate_offset(*offset).expand(sigma.reach()),
/// -                    ),
/// +                        silhouette
/// +                            .translate_offset(*offset)
/// +                            .expand(SHADOW_REACH * f64::from(sigma.get())),
/// +                    ),
/// ```
#[test]
pub(crate) fn a_box_shadow_extent_is_its_moved_silhouette_and_its_blur() {
    use flui_foundation::geometry::{Offset, RRect};
    use flui_painting::{BlurSigma, BoxShadowSide};

    let rect = Rect::from_xywh(10.0, 20.0, 40.0, 60.0);
    let offset = Offset::new(-6.0, 8.0);
    let moved = Rect::from_xywh(4.0, 28.0, 40.0, 60.0);
    let blurred = BlurSigma::try_new(4.0).expect("a sigma in range");
    let shadow = |side: BoxShadowSide, sigma: BlurSigma, scale: (f64, f64)| {
        flui_painting::testing::record(|canvas| {
            canvas.scale(scale.0, scale.1);
            canvas.draw_box_shadow(
                RRect::from_rect_circular(rect, 6.0),
                side,
                offset,
                sigma,
                Color::BLACK,
            );
        })
    };
    let inset = BoxShadowSide::inset(3.0);
    for (what, side, sigma, covered) in [
        (
            "blurred outside",
            BoxShadowSide::Outer,
            blurred,
            moved.expand(13.0),
        ),
        (
            "sharp outside",
            BoxShadowSide::Outer,
            BlurSigma::ZERO,
            moved,
        ),
        ("blurred inside", inset, blurred, rect),
        ("sharp inside", inset, BlurSigma::ZERO, rect),
    ] {
        let list = shadow(side, sigma, (1.0, 1.0));
        assert_eq!(bounded(&list), covered, "{what}");
        assert_eq!(list.bounds(), Some(covered), "{what}: the layout box");
    }
    // The map carries the blur with the box.
    let stretched = shadow(BoxShadowSide::Outer, blurred, (4.0, 0.25));
    assert_eq!(
        bounded(&stretched),
        Rect::from_ltrb(16.0 - 52.0, 7.0 - 3.25, 176.0 + 52.0, 22.0 + 3.25),
        "under scale(4, 0.25)"
    );
}
