//! What a list's own clips cut of its damage extent: a draw is said to change no pixel its clips
//! keep it from, and every one they let it reach.

use flui_foundation::geometry::{Matrix4, Point, RRect, RSuperellipse, Rect};
use flui_painting::paint::{BlendMode, Clip, ClipOp, FilterQuality, Paint, Path};
use flui_painting::styling::Color;
use flui_painting::testing::record;
use flui_painting::{Canvas, DamageExtent, DisplayList};

/// The box every clip below opens, and a draw that leaves it on every side.
const OPEN: Rect<f64> = Rect::from_ltrb(20.0, 30.0, 60.0, 50.0);

fn fill(canvas: &mut Canvas) {
    canvas.draw_circle(Point::new(40.0, 40.0), 500.0, &Paint::fill(Color::RED));
}

fn extent(draw: impl FnOnce(&mut Canvas)) -> Option<DamageExtent> {
    record(draw).damage_extent()
}

/// A draw larger than the clip around it, or one that fills whatever its clip is, reaches the
/// box of the clip, in the list's own space.
///
/// Fails against an extent that asks no clip: a circle of 500 then reaches 500 every way, and a
/// colour fill everywhere.
pub(crate) fn a_clip_cuts_how_far_a_draw_reaches() {
    let rrect = RRect::from_rect_circular(OPEN, 8.0);
    let squircle = RSuperellipse::from_rect_circular(OPEN, 8.0);
    let mut diamond = Path::new();
    diamond.move_to(Point::new(40.0, 30.0));
    diamond.line_to(Point::new(60.0, 40.0));
    diamond.line_to(Point::new(40.0, 50.0));
    diamond.line_to(Point::new(20.0, 40.0));
    diamond.close();
    type Draw<'a> = &'a dyn Fn(&mut Canvas);
    let clips: [(&str, Draw<'_>, Rect<f64>); 7] = [
        ("a rectangle", &|c| c.clip_rect(OPEN), OPEN),
        ("a rounded rectangle", &|c| c.clip_rrect(rrect), OPEN),
        (
            "a rounded superellipse",
            &|c| c.clip_rsuperellipse(squircle),
            OPEN,
        ),
        ("a path", &|c| c.clip_path(&diamond), OPEN),
        (
            "two clips",
            &|c| {
                c.clip_rect(Rect::from_ltrb(0.0, 30.0, 60.0, 90.0));
                c.clip_rect(Rect::from_ltrb(20.0, 0.0, 90.0, 50.0));
            },
            OPEN,
        ),
        (
            "a clip under a transform",
            &|c| {
                c.translate(10.0, 10.0);
                c.scale(2.0, 0.5);
                c.clip_rect(Rect::from_ltrb(5.0, 40.0, 25.0, 80.0));
            },
            OPEN,
        ),
        (
            "a turned clip",
            &|c| {
                c.translate(40.0, 40.0);
                c.rotate(std::f64::consts::FRAC_PI_2);
                c.clip_rect(Rect::from_ltrb(-10.0, -20.0, 10.0, 20.0));
            },
            OPEN,
        ),
    ];
    let draws: [(&str, Draw<'_>); 4] = [
        ("a circle", &fill),
        ("a colour", &|c| {
            c.draw_color(Color::RED, BlendMode::SrcOver);
        }),
        ("a paint", &|c| c.draw_paint(&Paint::fill(Color::RED))),
        ("a layer", &|c| {
            c.save_layer(None, &Paint::fill(Color::RED));
            c.restore();
        }),
    ];
    for (clip_name, clip, expected) in clips {
        for (name, draw) in draws {
            let reached = extent(|canvas| {
                clip(canvas);
                draw(canvas);
            });
            let Some(DamageExtent::Bounded { rect, spread: 0.0 }) = reached else {
                panic!("{name} under {clip_name}: {reached:?}");
            };
            let off = [
                rect.min.x - expected.min.x,
                rect.min.y - expected.min.y,
                rect.max.x - expected.max.x,
                rect.max.y - expected.max.y,
            ];
            assert!(
                off.iter().all(|off| off.abs() < 1e-9),
                "{name} under {clip_name} reaches {rect:?}"
            );
        }
    }
}

/// A clip cuts what is drawn while it is open and nothing else: not what comes before it or
/// after its scope, not a draw that lies in it, and a clip that cuts a hole or that has no
/// effect cuts nothing.
pub(crate) fn a_clip_cuts_only_what_is_drawn_under_it() {
    let whole = extent(fill);
    let inner = Rect::from_ltrb(25.0, 35.0, 30.0, 40.0);
    let small = |canvas: &mut Canvas| canvas.draw_rect(inner, &Paint::fill(Color::RED));
    let open = Some(DamageExtent::rect(OPEN));
    type Draw<'a> = &'a dyn Fn(&mut Canvas);
    let cases: [(&str, Draw<'_>, Option<DamageExtent>); 10] = [
        (
            "a draw after the scope",
            &|c| {
                c.save();
                c.clip_rect(OPEN);
                c.restore();
                fill(c);
            },
            whole,
        ),
        (
            "a draw before the clip",
            &|c| {
                fill(c);
                c.clip_rect(OPEN);
            },
            whole,
        ),
        (
            "a scope inside the clip's",
            &|c| {
                c.clip_rect(OPEN);
                c.save();
                c.clip_rect(inner);
                c.restore();
                fill(c);
            },
            open,
        ),
        (
            "a draw that lies in the clip",
            &|c| {
                c.clip_rect(OPEN);
                small(c);
            },
            extent(small),
        ),
        (
            "a clip that cuts a hole",
            &|c| {
                c.clip_rect_with(OPEN, ClipOp::Difference, Clip::AntiAlias);
                fill(c);
            },
            whole,
        ),
        (
            "a clip that has no effect",
            &|c| {
                c.clip_rect_with(OPEN, ClipOp::Intersect, Clip::None);
                fill(c);
            },
            whole,
        ),
        (
            "a layer's bounds",
            &|c| {
                c.save_layer(Some(OPEN), &Paint::fill(Color::RED));
                fill(c);
                c.restore();
            },
            open,
        ),
        (
            "a draw after the layer",
            &|c| {
                c.save_layer(Some(OPEN), &Paint::fill(Color::RED));
                c.restore();
                fill(c);
            },
            whole,
        ),
        (
            "a clip of no area",
            &|c| {
                c.clip_rect(Rect::from_xywh(20.0, 30.0, 0.0, 20.0));
                fill(c);
                c.draw_color(Color::RED, BlendMode::SrcOver);
            },
            None,
        ),
        (
            "a clip of no area in another",
            &|c| {
                c.clip_rect(OPEN);
                c.rotate(0.5);
                c.clip_rect(Rect::from_xywh(200.0, 30.0, 0.0, 20.0));
                c.draw_color(Color::RED, BlendMode::SrcOver);
            },
            None,
        ),
    ];
    for (name, draw, expected) in cases {
        assert_eq!(extent(draw), expected, "{name}");
    }

    // The box layout reads is the draws', whatever shows of them.
    let clipped = record(|canvas| {
        canvas.clip_rect(OPEN);
        fill(canvas);
    });
    assert_eq!(clipped.bounds(), record(fill).bounds(), "bounds");

    let mut canvas = Canvas::new();
    canvas.clip_rect(OPEN);
    let _ = canvas.take_recording();
    fill(&mut canvas);
    assert_eq!(
        canvas.take_recording().damage_extent(),
        whole,
        "a taken canvas"
    );
    canvas.clip_rect(OPEN);
    canvas.reset();
    fill(&mut canvas);
    assert_eq!(canvas.finish().damage_extent(), whole, "a reset canvas");
}

/// A clip the list refuses clips everything until its scope ends, so nothing drawn under it
/// changes a pixel, and a layer refused with it is bounded by the clip around it alone.
pub(crate) fn a_refused_clip_leaves_nothing_to_reach() {
    let refused = Rect::from_ltrb(0.0, 0.0, f64::NAN, 10.0);
    let list = record(|canvas| {
        canvas.clip_rect(OPEN);
        canvas.save();
        canvas.clip_rect(refused);
        fill(canvas);
        canvas.restore();
    });
    assert_eq!(list.refused().geometry, 1);
    assert_eq!(list.damage_extent(), None);
    let list = record(|canvas| {
        canvas.clip_rect(OPEN);
        canvas.save_layer(Some(refused), &Paint::fill(Color::RED));
        fill(canvas);
        canvas.restore();
    });
    assert_eq!(list.damage_extent(), Some(DamageExtent::rect(OPEN)));
}

/// The part of the list whose pixels others replace is cut with the rest: a texture past its
/// clip is damaged each frame no farther than the clip.
pub(crate) fn a_clip_cuts_the_volatile_extent() {
    let list = record(|canvas| {
        canvas.clip_rect(OPEN);
        canvas.draw_texture(
            flui_painting::paint::TextureId::new(7),
            Rect::from_ltrb(0.0, 0.0, 200.0, 200.0),
            None,
            FilterQuality::Low,
            1.0,
        );
    });
    assert_eq!(list.volatile_extent(), Some(DamageExtent::rect(OPEN)));
}

/// One axis of a scene: the ends of `rect` along it.
fn across(rect: Rect<f64>) -> (f64, f64) {
    (rect.min.x, rect.max.x)
}

/// Whether the two intervals share more than an end.
fn overlap(a: (f64, f64), b: (f64, f64)) -> bool {
    a.0 < b.1 && b.0 < a.1
}

/// Every pixel that touches both a draw and the clips over it lies under the extent, wherever
/// the list is placed and however it is scaled: an anti-aliased edge colours the part of a pixel
/// it crosses, so ink that ends short of a clip still shows in the pixel where both have an
/// edge.
///
/// Fails against a plain intersection of the two boxes, which is empty there, and against one
/// that keeps the nearest edge of the clip alone, which has no area to be damaged.
pub(crate) fn a_pixel_shared_by_ink_and_clip_is_in_the_extent() {
    let clips: [&[(f64, f64)]; 5] = [
        &[(4.1, 7.9)],
        &[(4.1, 7.9), (6.0, 10.0)],
        &[(4.1, 7.9), (9.0, 12.0)],
        &[(9.0, 12.0), (4.1, 7.9)],
        &[(7.0, 7.3)],
    ];
    let mut shown = 0;
    for clips in clips {
        for step in 0..60 {
            let start = f64::from(step) * 0.25;
            for (width, sigma) in [(0.2, 0.0), (3.0, 0.0), (0.2, 0.4), (3.0, 0.4)] {
                let ink = Rect::from_ltrb(start, 1.0, start + width, 9.0);
                let list = record(|canvas| {
                    for &(left, right) in clips {
                        canvas.clip_rect(Rect::from_ltrb(left, 2.0, right, 8.0));
                    }
                    draw_blurred(canvas, ink, sigma);
                });
                let reach = blur_reach(sigma);
                for (scale, stretch) in [(0.03, 1.0), (0.4, 1.0), (1.0, 3.0), (2.5, 1.0)] {
                    let place = Matrix4::translation(0.15, 0.0, 0.0)
                        * Matrix4::scaling(scale, scale * stretch, 1.0);
                    let on_target = |rect: Rect<f64>| across(place.transform_rect(&rect));
                    let covered = list
                        .damage_extent()
                        .expect("no clip here is without area")
                        .transformed(&place)
                        .covering_rect()
                        .expect("a finite extent");
                    let (left, right) = on_target(ink);
                    // The blur is as wide on every axis as on the one stretched most.
                    let blurred = reach * scale * stretch;
                    let inked = (left - blurred, right + blurred);
                    for pixel in -1..60 {
                        let pixel = (f64::from(pixel), f64::from(pixel) + 1.0);
                        let shows = overlap(pixel, inked)
                            && clips.iter().all(|&(left, right)| {
                                let clip = Rect::from_ltrb(left, 2.0, right, 8.0);
                                overlap(pixel, on_target(clip))
                            });
                        shown += usize::from(shows);
                        assert!(
                            !shows || overlap(pixel, across(covered)),
                            "ink {ink:?} blurred by {sigma} under {clips:?} at scale {scale}: \
                             {pixel:?} is not in {covered:?}"
                        );
                    }
                }
            }
        }
    }
    assert!(shown > 1000, "{shown} pixels show ink");
}

/// How far past its ink a draw blurred by `sigma` is said to reach.
fn blur_reach(sigma: f64) -> f64 {
    if sigma > 0.0 { 3.0 * sigma + 1.0 } else { 0.0 }
}

fn draw_blurred(canvas: &mut Canvas, ink: Rect<f64>, sigma: f64) {
    use flui_painting::paint::{BlurStyle, MaskFilter};

    let paint = Paint::fill(Color::RED);
    let paint = match MaskFilter::blur(BlurStyle::Normal, sigma) {
        Some(filter) if sigma > 0.0 => paint.with_mask_filter(filter),
        _ => paint,
    };
    canvas.draw_rect(ink, &paint);
}

/// Ink beside a clip is said to reach a strip of the clip and not the whole of it: rows drawn
/// past the end of a clipped list add nothing to speak of.
pub(crate) fn ink_beside_a_clip_reaches_a_strip_of_it() {
    let beside = [
        (
            Rect::from_ltrb(0.0, 35.0, 10.0, 40.0),
            Rect::from_ltrb(20.0, 35.0, 21.0, 40.0),
        ),
        (
            Rect::from_ltrb(70.0, 35.0, 90.0, 40.0),
            Rect::from_ltrb(59.0, 35.0, 60.0, 40.0),
        ),
        (
            Rect::from_ltrb(25.0, 0.0, 30.0, 30.0),
            Rect::from_ltrb(25.0, 30.0, 30.0, 31.0),
        ),
        (
            Rect::from_ltrb(25.0, 50.0, 30.0, 90.0),
            Rect::from_ltrb(25.0, 49.0, 30.0, 50.0),
        ),
        (
            Rect::from_ltrb(900.0, 900.0, 901.0, 901.0),
            Rect::from_ltrb(59.0, 49.0, 60.0, 50.0),
        ),
    ];
    for (ink, strip) in beside {
        let reached = extent(|canvas| {
            canvas.clip_rect(OPEN);
            canvas.draw_rect(ink, &Paint::fill(Color::RED));
        });
        assert_eq!(reached, Some(DamageExtent::rect(strip)), "{ink:?}");
    }
}

/// A blurred draw whose blur leaves its clip is said to reach the smaller of its own box, the
/// blur included, and the clip; one that the clip cuts, or that lies beside it, the clip: under a
/// shear outside the list the blur of what is cut off stands in the clip as well.
pub(crate) fn a_blurred_draw_reaches_no_more_than_its_clip() {
    let blurred = |clip: Rect<f64>, shape: Rect<f64>| {
        extent(|canvas| {
            canvas.clip_rect(clip);
            draw_blurred(canvas, shape, 4.0);
        })
    };
    let wide = Rect::from_ltrb(0.0, 0.0, 400.0, 400.0);
    let at_an_edge = Rect::from_ltrb(0.0, 0.0, 10.0, 10.0);
    assert_eq!(
        blurred(wide, at_an_edge),
        Some(DamageExtent::Bounded {
            rect: at_an_edge,
            spread: blur_reach(4.0)
        }),
        "a small draw at the edge of a large clip"
    );
    let as_the_clip = [
        (
            "a blur wider than the clip",
            at_an_edge.expand(5.0),
            at_an_edge,
        ),
        (
            "a draw larger than the clip",
            Rect::from_ltrb(5.0, 5.0, 15.0, 15.0),
            wide,
        ),
        (
            "a draw cut on one side",
            Rect::from_ltrb(-300.0, 0.0, 300.0, 20.0),
            Rect::from_ltrb(30.0, 0.0, 200.0, 40.0),
        ),
        (
            "a draw beside the clip",
            wide,
            Rect::from_ltrb(0.0, 900.0, 10.0, 910.0),
        ),
    ];
    for (name, clip, shape) in as_the_clip {
        assert_eq!(
            blurred(clip, shape),
            Some(DamageExtent::rect(clip)),
            "{name}"
        );
    }
}

/// A drawing that is measured reaches what the same drawing recorded reaches, its clips
/// included.
pub(crate) fn a_measure_cuts_as_a_recording_does() {
    use flui_foundation::TextDirection;
    use flui_foundation::geometry::Offset;
    use flui_painting::typography::{TextSpan, TextStyle};
    use flui_painting::{FontCollection, MeasuringCanvas, TextContext, TextPainter};

    let mut painter = TextPainter::new()
        .with_text(TextSpan::styled(
            "a line longer than its clip",
            TextStyle::new().with_font_size(20.0),
        ))
        .with_text_direction(TextDirection::Ltr);
    painter
        .layout(
            &mut TextContext::new(&FontCollection::new()),
            0.0,
            f64::INFINITY,
        )
        .expect("lays out");
    let clip = Rect::from_ltrb(0.0, 0.0, 40.0, 20.0);
    let draw = |canvas: &mut Canvas| {
        canvas.save();
        canvas.clip_rect(clip);
        painter.paint(canvas, Offset::ZERO);
        canvas.restore();
    };
    let recorded: DisplayList = record(draw);
    let mut measuring = MeasuringCanvas::new();
    draw(measuring.start_at(Offset::ZERO));
    assert_eq!(measuring.take().extent, recorded.damage_extent());
    assert_eq!(recorded.damage_extent(), Some(DamageExtent::rect(clip)));
}
