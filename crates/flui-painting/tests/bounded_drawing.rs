//! A drawing its painter bounds (`Canvas::draw_within`): what it reaches is the bound, drawn or
//! measured, it is a scope of its canvas, and a build with debug assertions refuses ink that
//! surely left the bound (ADR-0490 §4).

use flui_foundation::geometry::{Matrix4, Offset, Point, Rect};
#[cfg(debug_assertions)]
use flui_foundation::geometry::{RRect, RSuperellipse};
use flui_painting::paint::{BlendMode, Clip, ClipOp, FilterQuality, Paint, TextureId};
use flui_painting::styling::{Color, Shadow};
use flui_painting::testing::record;
use flui_painting::typography::{TextDecoration, TextOverflow, TextSpan, TextStyle};
use flui_painting::{
    Canvas, DamageExtent, DisplayList, DrawOp, MeasuringCanvas, RecordingCanvas, TextPainter,
};

/// The bound of every drawing below that does not say another.
const BOUND: Rect<f64> = Rect::from_ltrb(10.0, 20.0, 60.0, 40.0);

type Draw = fn(&mut Canvas);

fn red() -> Paint {
    Paint::fill(Color::RED)
}

/// A drawing's extent is its bound, cut by what is open around it, whatever ink it made: on a
/// canvas that draws, on one that measures and on one that is not even lent. The two that
/// measure do not run it, and neither runs one no command of which would be recorded.
///
/// Fails against a canvas that adds up the commands of a bounded drawing: the frame that made
/// it and the one that measured it then keep other scenes.
#[test]
pub(crate) fn a_bounded_drawing_reaches_its_bound_whether_drawn_or_measured() {
    let rect = |rect| Some(DamageExtent::Bounded(rect));
    let upside_down = Rect {
        min: BOUND.max,
        max: BOUND.min,
    };
    let point = Rect::from_ltrb(5.0, 5.0, 5.0, 5.0);
    let endless = Rect::from_ltrb(0.0, 0.0, f64::INFINITY, 1.0);
    let unknown = Rect::from_ltrb(f64::NAN, 0.0, 1.0, 1.0);
    let everywhere = Some(DamageExtent::Unbounded);
    let quarter: Draw = |canvas| canvas.rotate(std::f64::consts::FRAC_PI_2);
    let cases: [(&str, Draw, Rect<f64>, Option<DamageExtent>); 11] = [
        ("as it stands", |_| {}, BOUND, rect(BOUND)),
        ("upside down", |_| {}, upside_down, rect(BOUND)),
        ("of no area", |_| {}, point, rect(point)),
        ("endless", |_| {}, endless, everywhere),
        ("not a number", |_| {}, unknown, everywhere),
        (
            "moved",
            |canvas| canvas.translate(100.0, 0.0),
            BOUND,
            rect(Rect::from_ltrb(110.0, 20.0, 160.0, 40.0)),
        ),
        (
            "scaled",
            |canvas| canvas.scale(2.0, -1.0),
            BOUND,
            rect(Rect::from_ltrb(20.0, -40.0, 120.0, -20.0)),
        ),
        (
            "turned",
            quarter,
            BOUND,
            rect(Rect::from_ltrb(-40.0, 10.0, -20.0, 60.0)),
        ),
        (
            "cut by a clip",
            |canvas| canvas.clip_rect(Rect::from_ltrb(0.0, 0.0, 30.0, 100.0)),
            BOUND,
            rect(Rect::from_ltrb(10.0, 20.0, 30.0, 40.0)),
        ),
        (
            "endless in a clip",
            |canvas| canvas.clip_rect(BOUND),
            endless,
            rect(BOUND),
        ),
        (
            "under a transform that is refused",
            |canvas| canvas.scale(f64::NAN, 1.0),
            BOUND,
            None,
        ),
    ];
    for (name, around, bounds, expected) in cases {
        let drawn = |canvas: &mut Canvas| {
            let mut runs = 0;
            around(canvas);
            canvas.draw_within(bounds, |canvas| {
                runs += 1;
                // One pixel, in a mode whose ink is not judged.
                let pixel = Rect::from_ltrb(0.0, 0.0, 1.0, 1.0);
                canvas.draw_rect(pixel, &red().with_blend_mode(BlendMode::Src));
            });
            runs
        };
        let close = |reached: Option<DamageExtent>, how: &str| match (reached, expected) {
            (Some(DamageExtent::Bounded(rect)), Some(DamageExtent::Bounded(expected))) => assert!(
                rect.expand(1e-9).contains_rect(&expected)
                    && expected.expand(1e-9).contains_rect(&rect),
                "{name}, {how}: {rect:?}"
            ),
            _ => assert_eq!(reached, expected, "{name}, {how}"),
        };
        let mut recording = RecordingCanvas::new();
        let runs = drawn(recording.start_at(Offset::ZERO));
        assert_eq!(runs, usize::from(expected.is_some()), "{name}: drawn");
        let recorded = recording.take();
        close(recorded.list.damage_extent(), "drawn");
        assert_eq!(
            recorded.list.refused().transform,
            usize::from(expected.is_none()),
            "{name}: the drawing that was not made is told of"
        );
        let clips = usize::from(name.contains("a clip"));
        assert_eq!(recorded.list.len(), runs + clips, "{name}");
        assert!(recorded.moves_with_start && recorded.drawn_blind, "{name}");

        let mut measuring = MeasuringCanvas::new();
        assert_eq!(
            drawn(measuring.start_at(Offset::ZERO)),
            0,
            "{name}: measured"
        );
        assert_eq!(measuring.is_empty(), expected.is_none(), "{name}");
        let measured = measuring.take();
        close(measured.extent, "measured");
        assert!(measured.moves_with_start && measured.drawn_blind, "{name}");
    }

    // With no canvas lent, at an origin, and joined with what a canvas lent later adds.
    let origin = Offset::new(100.0, 0.0);
    let there = Rect::from_ltrb(110.0, 20.0, 160.0, 40.0);
    let mut measuring = MeasuringCanvas::new();
    for bounds in [BOUND, upside_down] {
        measuring.add_bound(origin, bounds);
        assert!(!measuring.is_empty());
        assert_eq!(measuring.take_bounded(), rect(there));
        assert!(measuring.is_empty());
    }
    measuring.add_bound(origin, unknown);
    assert_eq!(measuring.take_bounded(), everywhere);
    measuring.add_bound(Offset::new(f64::NAN, 0.0), BOUND);
    assert_eq!(measuring.take_bounded(), None, "a canvas there refuses it");
    let far = Rect::from_ltrb(0.0, 0.0, f64::MAX, 1.0);
    measuring.add_bound(Offset::new(f64::MAX, 0.0), far);
    assert_eq!(measuring.take_bounded(), everywhere, "past every number");
    measuring.add_bound(origin, BOUND);
    let line = Rect::from_ltrb(0.0, 0.0, 1.0, 1.0);
    measuring.start_at(origin).draw_rect(line, &red());
    assert_eq!(
        measuring.take().extent,
        rect(Rect::from_ltrb(100.0, 0.0, 160.0, 40.0))
    );
    measuring.start_at(origin).draw_rect(line, &red());
    assert_eq!(
        measuring.take().extent,
        rect(Rect::from_ltrb(100.0, 0.0, 101.0, 1.0)),
        "nothing is left of the drawing before"
    );
}

/// Whatever a drawing leaves of transforms, clips, layers and saves ends with it, and it takes
/// none that was there before it, also where it panics. A list draws the same: what comes after
/// is under no clip of it, and every save is closed.
///
/// Fails against a scope that lets a clip through: the marker after the drawing is cut.
#[test]
pub(crate) fn a_bounded_drawing_is_a_scope_of_its_canvas() {
    const SMALL: Rect<f64> = Rect::from_ltrb(12.0, 22.0, 14.0, 24.0);
    let untidy: [(&str, Draw); 14] = [
        ("nothing", |_| {}),
        ("a transform", |canvas| canvas.translate(7.0, 7.0)),
        ("a refused transform", |canvas| canvas.scale(f64::NAN, 1.0)),
        ("a clip", |canvas| {
            canvas.clip_rect(SMALL);
            canvas.draw_rect(SMALL, &red());
        }),
        ("a clip after a command", |canvas| {
            canvas.draw_rect(SMALL, &red());
            canvas.clip_rect(SMALL);
        }),
        ("a clip and nothing in it", |canvas| canvas.clip_rect(SMALL)),
        ("a clip that clips nothing", |canvas| {
            canvas.clip_rect_with(SMALL, ClipOp::Intersect, Clip::None);
        }),
        ("a hole", |canvas| {
            canvas.clip_rect_with(SMALL, ClipOp::Difference, Clip::HardEdge);
        }),
        ("saves", |canvas| {
            canvas.save();
            canvas.clip_rect(SMALL);
            canvas.save();
            canvas.translate(1.0, 1.0);
        }),
        ("a layer", |canvas| {
            canvas.save_layer(Some(SMALL), &red());
            canvas.draw_rect(SMALL, &red());
        }),
        ("restores past its own", |canvas| {
            canvas.save();
            for _ in 0..5 {
                canvas.restore();
            }
            canvas.clip_rect(SMALL);
            canvas.restore();
        }),
        ("restores to the count of an empty canvas", |canvas| {
            canvas.clip_rect(SMALL);
            canvas.restore_to_count(1);
            canvas.restore_to_count(0);
        }),
        ("another drawing", |canvas| {
            canvas.save();
            canvas.draw_within(SMALL, |canvas| {
                canvas.restore_to_count(1);
                canvas.clip_rect(SMALL);
                canvas.save();
            });
            canvas.translate(3.0, 0.0);
        }),
        ("a panic", |canvas| {
            canvas.save();
            canvas.clip_rect(SMALL);
            panic!("the drawing cannot be made");
        }),
    ];
    for (name, draw) in untidy {
        for (saved, clipped) in [(true, false), (true, true), (false, false), (false, true)] {
            let name = format!("{name}, after a save: {saved}, under a clip: {clipped}");
            let mut canvas = Canvas::new();
            if saved {
                canvas.save();
            }
            canvas.translate(5.0, 0.0);
            if clipped {
                canvas.clip_rect(Rect::from_ltrb(0.0, 0.0, 200.0, 200.0));
            }
            let (saves, transform) = (canvas.save_count(), canvas.transform_matrix());
            let drawn = flui_foundation::panic::catch(|| {
                canvas.draw_within(BOUND, draw);
            });
            assert_eq!(drawn.is_err(), name.starts_with("a panic"), "{name}");
            assert_eq!(canvas.save_count(), saves, "{name}");
            assert_eq!(canvas.transform_matrix(), transform, "{name}");

            let marker = Rect::from_ltrb(0.0, 0.0, 100.0, 100.0);
            canvas.draw_rect(marker, &red());
            canvas.restore();
            assert_eq!(
                canvas.save_count(),
                1,
                "{name}: its restore is the caller's"
            );
            let list = canvas.finish();
            assert_eq!(
                list.damage_extent(),
                Some(DamageExtent::Bounded(Rect::from_ltrb(
                    5.0, 0.0, 105.0, 100.0
                ))),
                "{name}"
            );
            assert_eq!(
                clips_at_the_end(&list, &name),
                usize::from(clipped),
                "{name}"
            );
        }
    }
}

/// How many clips are open at the last draw of `list`, whose saves it checks are closed.
fn clips_at_the_end(list: &DisplayList, name: &str) -> usize {
    let (mut open, mut around, mut last) = (0, Vec::new(), 0);
    for command in list {
        match command.op {
            DrawOp::Save | DrawOp::SaveLayer { .. } => around.push(open),
            DrawOp::Restore | DrawOp::RestoreLayer => {
                open = around
                    .pop()
                    .unwrap_or_else(|| panic!("{name}: no save to close"));
            }
            DrawOp::ClipRect { .. } => open += 1,
            _ => last = open,
        }
    }
    assert!(around.is_empty(), "{name}: every save is closed");
    last
}

/// A painter that takes the recording, starts the canvas anew or puts another in its place
/// inside a bounded drawing is refused in a build with debug assertions, since a measure cannot
/// know of it. It has the canvas it left all the same: nothing of the drawing is put back on it,
/// and it counts as one that read back what it drew.
///
/// Fails against a drawing that puts back what it began in whatever canvas is there: the
/// recording that was swapped in is shorter than where the drawing began.
#[test]
pub(crate) fn a_bounded_drawing_that_starts_the_canvas_anew_is_refused_and_leaves_it_so() {
    let anew: [(&str, Draw); 5] = [
        ("take_recording", |canvas| drop(canvas.take_recording())),
        ("reset", Canvas::reset),
        ("mem::take", |canvas| drop(std::mem::take(canvas))),
        ("in a drawing inside", |canvas| {
            canvas.draw_within(BOUND, Canvas::reset);
        }),
        ("mem::swap with a drawing's", |canvas| {
            let mut other = Canvas::new();
            other.draw_within(BOUND, |other| std::mem::swap(canvas, other));
        }),
    ];
    let small = Rect::from_ltrb(0.0, 0.0, 1.0, 1.0);
    // How many commands stand on the canvas. A drawing begun in the canvas of another, over
    // none, is taken for the one that canvas began.
    let cases = anew.map(|(name, start_anew)| [3, 0].map(|before| (name, start_anew, before)));
    let told = |&(name, _, before): &(&str, Draw, usize)| before > 0 || !name.contains("swap");
    for (name, start_anew, before) in cases.into_iter().flatten().filter(told) {
        let mut recording = RecordingCanvas::new();
        let canvas = recording.start_at(Offset::new(5.0, 0.0));
        // In the bound where the canvas stands and at the identity, so that whichever drawing
        // finds them in its list has nothing to say of them.
        for _ in 0..before {
            canvas.draw_rect(Rect::from_ltrb(10.0, 20.0, 50.0, 40.0), &red());
        }
        let drawn = flui_foundation::panic::catch(|| {
            canvas.draw_within(BOUND, start_anew);
        });
        if cfg!(debug_assertions) {
            let refused = drawn.expect_err(name);
            let words = refused
                .payload()
                .downcast_ref::<&str>()
                .expect("words of its own");
            assert!(
                words.starts_with("draw_within must draw on the canvas it is lent"),
                "{name}: {words}"
            );
        }
        canvas.draw_rect(small, &red());
        let recorded = recording.take();
        assert!(
            !recorded.drawn_blind && !recorded.moves_with_start,
            "{name}"
        );
        assert_eq!(recorded.list.len(), 1, "{name}");
        assert_eq!(
            recorded.list.damage_extent(),
            Some(DamageExtent::Bounded(small)),
            "{name}: where the painter put them"
        );
    }
}

/// How many commands there are, whether there is one and where they lie, a painter that asks
/// after a bounded drawing gets no answer it can go by from a measure, and one that asks before
/// it or inside it does.
#[test]
pub(crate) fn a_count_after_a_bounded_drawing_is_in_doubt() {
    let asks: [(&str, Draw); 4] = [
        ("len", |canvas| {
            let _ = canvas.len();
        }),
        ("is_empty", |canvas| {
            let _ = canvas.is_empty();
        }),
        ("bounds", |canvas| {
            let _ = canvas.bounds();
        }),
        ("display_list", |canvas| {
            let _ = canvas.display_list();
        }),
    ];
    for (name, ask) in asks {
        for (when, blind) in [("before", true), ("inside", true), ("after", false)] {
            let paint = |canvas: &mut Canvas| {
                if when == "before" {
                    ask(canvas);
                }
                canvas.draw_within(BOUND, |canvas| {
                    if when == "inside" {
                        ask(canvas);
                    }
                    canvas.draw_rect(BOUND, &red());
                });
                if when == "after" {
                    ask(canvas);
                }
            };
            // The list itself is read back wherever a painter asks for it, but inside a drawing.
            let blind = blind && !(name == "display_list" && when == "before");
            let mut recording = RecordingCanvas::new();
            paint(recording.start_at(Offset::ZERO));
            assert_eq!(recording.take().drawn_blind, blind, "{name} {when}, drawn");
            let mut measuring = MeasuringCanvas::new();
            paint(measuring.start_at(Offset::ZERO));
            assert_eq!(
                measuring.take().drawn_blind,
                blind,
                "{name} {when}, measured"
            );
        }
        let mut measuring = MeasuringCanvas::new();
        measuring.add_bound(Offset::ZERO, BOUND);
        ask(measuring.start_at(Offset::ZERO));
        assert!(
            !measuring.take().drawn_blind,
            "{name}: no canvas lent for the drawing"
        );
        ask(measuring.start_at(Offset::ZERO));
        assert_eq!(
            measuring.take().drawn_blind,
            name != "display_list",
            "{name}: the next"
        );
    }
}

/// What others replace under a list is its textures' part alone, however wide the bound around
/// them, and a drawing that recorded no command reaches nothing where it was made, there or
/// appended to another list.
#[test]
pub(crate) fn a_bound_adds_no_volatile_part_and_no_empty_drawing() {
    let picture = Rect::from_ltrb(20.0, 25.0, 30.0, 30.0);
    let list = record(|canvas| {
        canvas.draw_within(BOUND, |canvas| {
            let texture = TextureId::new(7);
            canvas.draw_texture(texture, picture, None, FilterQuality::Low, 1.0);
        });
    });
    assert_eq!(list.damage_extent(), Some(DamageExtent::Bounded(BOUND)));
    assert_eq!(list.volatile_extent(), Some(DamageExtent::Bounded(picture)));

    let mut nothing = record(|canvas| canvas.draw_within(BOUND, |_| {}));
    assert!(nothing.is_empty());
    assert_eq!(nothing.damage_extent(), None);
    let small = Rect::from_ltrb(0.0, 0.0, 1.0, 1.0);
    let mut list = record(|canvas| canvas.draw_rect(small, &red()));
    list.append(&mut nothing);
    assert_eq!(list.damage_extent(), Some(DamageExtent::Bounded(small)));
}

/// Whether `draw`, in a bound of [`BOUND`], is refused, and with which words.
fn refused(around: Draw, draw: Draw) -> Option<String> {
    let mut canvas = Canvas::new();
    around(&mut canvas);
    let drawn = flui_foundation::panic::catch(|| {
        canvas.draw_within(BOUND, draw);
    });
    drawn.err().map(|payload| {
        payload
            .payload()
            .downcast_ref::<String>()
            .cloned()
            .expect("a formatted message")
    })
}

/// 1 px past the right edge of [`BOUND`], and in it on the other sides.
const PAST: Rect<f64> = Rect::from_ltrb(20.0, 25.0, 61.0, 35.0);

/// Ink known to lie outside the bound, by its geometry, by half a stroke or by filling the whole
/// canvas, is refused where the drawing is made, in a build with debug assertions. The words blame
/// the painter, not FLUI (`docs/PANIC-POLICY.md`).
#[cfg(debug_assertions)]
#[test]
pub(crate) fn a_bound_its_ink_leaves_is_refused() {
    let leaving: [(&str, Draw); 14] = [
        ("a rect", |canvas| canvas.draw_rect(PAST, &red())),
        ("a rounded rect", |canvas| {
            canvas.draw_rrect(RRect::from_rect_circular(PAST, 2.0), &red());
        }),
        ("a superellipse", |canvas| {
            canvas.draw_rsuperellipse(RSuperellipse::from_rect_circular(PAST, 2.0), &red());
        }),
        ("an oval", |canvas| canvas.draw_oval(PAST, &red())),
        ("a circle", |canvas| {
            canvas.draw_circle(Point::new(55.0, 30.0), 6.0, &red());
        }),
        ("half a stroke around a rect", |canvas| {
            canvas.draw_rect(BOUND, &Paint::stroke(Color::RED, 1.0));
        }),
        ("a line", |canvas| {
            let line = Paint::stroke(Color::RED, 0.1);
            canvas.draw_line(Point::new(20.0, 30.0), Point::new(61.0, 30.0), &line);
        }),
        ("half a line's width", |canvas| {
            let line = Paint::stroke(Color::RED, 4.0);
            canvas.draw_line(Point::new(20.0, 21.0), Point::new(50.0, 21.0), &line);
        }),
        ("a moved rect", |canvas| {
            canvas.translate(41.0, 0.0);
            canvas.draw_rect(Rect::from_ltrb(10.0, 25.0, 20.0, 35.0), &red());
        }),
        ("a colour", |canvas| {
            canvas.draw_color(Color::RED, BlendMode::SrcOver);
        }),
        ("a paint", |canvas| canvas.draw_paint(&red())),
        ("the faintest colour that shows", |canvas| {
            canvas.draw_rect(PAST, &Paint::fill(Color::RED.with_alpha(1)));
        }),
        ("a rect after a closed clip", |canvas| {
            canvas.save();
            canvas.clip_rect(BOUND);
            canvas.restore();
            canvas.draw_rect(PAST, &red());
        }),
        ("a rect in a drawing inside", |canvas| {
            canvas.draw_within(PAST, |canvas| canvas.draw_rect(PAST, &red()));
        }),
    ];
    let arounds: [(&str, Draw); 2] = [
        ("as it stands", |_| {}),
        ("moved and scaled", |canvas| {
            canvas.translate(3.0, 4.0);
            canvas.scale(2.0, -3.0);
        }),
    ];
    for (name, draw) in leaving {
        for (how, around) in arounds {
            let message = refused(around, draw).unwrap_or_else(|| panic!("{name}, {how}"));
            assert!(message.starts_with("draw_within("), "{name}: {message}");
        }
    }
    let turned = refused(
        |canvas| canvas.rotate(1.0),
        |canvas| canvas.draw_color(Color::RED, BlendMode::SrcOver),
    );
    assert!(turned.is_some(), "a turn leaves the whole canvas whole");
}

/// A shape whose ink touches each side of a box is told to leave the bound at the side it leaves
/// it by, and not where it touches that side.
///
/// Fails against a box of a line that leaves out its width across, or takes one end of it for the
/// other.
#[cfg(debug_assertions)]
#[test]
pub(crate) fn each_side_a_shape_leaves_its_bound_by_is_told() {
    fn line(canvas: &mut Canvas, from: (f64, f64), to: (f64, f64), width: f64) {
        let at = |(x, y)| Point::new(x, y);
        canvas.draw_line(at(from), at(to), &Paint::stroke(Color::RED, width));
    }
    const BOX: Rect<f64> = Rect::from_ltrb(-7.0, -4.0, 7.0, 4.0);
    // Each around the origin, with how far its ink reaches from there across and down.
    let shapes: [(&str, Draw, f64, f64); 14] = [
        ("a rect", |canvas| canvas.draw_rect(BOX, &red()), 7.0, 4.0),
        (
            "a stroked rect",
            |canvas| canvas.draw_rect(BOX, &Paint::stroke(Color::RED, 3.0)),
            8.5,
            5.5,
        ),
        (
            "a circle",
            |canvas| canvas.draw_circle(Point::ZERO, 5.0, &red()),
            5.0,
            5.0,
        ),
        (
            "a ring",
            |canvas| canvas.draw_circle(Point::ZERO, 5.0, &Paint::stroke(Color::RED, 2.0)),
            6.0,
            6.0,
        ),
        (
            "a thin ring",
            |canvas| canvas.draw_circle(Point::ZERO, 5.0, &Paint::stroke(Color::RED, 0.5)),
            5.25,
            5.25,
        ),
        (
            "a line",
            |c| line(c, (-8.0, 0.0), (8.0, 0.0), 6.0),
            8.0,
            3.0,
        ),
        ("back", |c| line(c, (8.0, 0.0), (-8.0, 0.0), 6.0), 8.0, 3.0),
        (
            "a line shorter than a pixel",
            |c| line(c, (-0.2, 0.0), (0.2, 0.0), 6.0),
            0.2,
            3.0,
        ),
        ("down", |c| line(c, (0.0, -8.0), (0.0, 8.0), 6.0), 3.0, 8.0),
        ("up", |c| line(c, (0.0, 8.0), (0.0, -8.0), 6.0), 3.0, 8.0),
        // Ten long and five wide: the corners lie 1.5 across and 2 down from the ends.
        (
            "slanted",
            |c| line(c, (-4.0, -3.0), (4.0, 3.0), 5.0),
            5.5,
            5.0,
        ),
        (
            "and back",
            |c| line(c, (4.0, 3.0), (-4.0, -3.0), 5.0),
            5.5,
            5.0,
        ),
        (
            "rising",
            |c| line(c, (-4.0, 3.0), (4.0, -3.0), 5.0),
            5.5,
            5.0,
        ),
        (
            "falling",
            |c| line(c, (4.0, -3.0), (-4.0, 3.0), 5.0),
            5.5,
            5.0,
        ),
    ];
    for (name, draw, across, down) in shapes {
        let touching = [
            ("left", BOUND.left() + across, 30.0, -1.0, 0.0),
            ("top", 35.0, BOUND.top() + down, 0.0, -1.0),
            ("right", BOUND.right() - across, 30.0, 1.0, 0.0),
            ("bottom", 35.0, BOUND.bottom() - down, 0.0, 1.0),
        ];
        for (side, x, y, dx, dy) in touching {
            for (past, leaves) in [(0.0, false), (0.1, true)] {
                let drawn = flui_foundation::panic::catch(|| {
                    Canvas::new().draw_within(BOUND, |canvas| {
                        canvas.translate(x + past * dx, y + past * dy);
                        draw(canvas);
                    });
                });
                assert_eq!(drawn.is_err(), leaves, "{name}, {past} past the {side}");
            }
        }
    }
}

/// A drawing that keeps its bound is never refused for a command whose own box leaves it: ink a
/// clip or a layer hides, ink that does not show, ink the command does not tell of, and ink under
/// a turn. A bound that is not finite holds all.
#[test]
pub(crate) fn a_bound_that_holds_is_never_refused() {
    use flui_painting::paint::{BlurStyle, MaskFilter, Path, Shader, TileMode};

    fn fade() -> Paint {
        let colors = [Color::RED, Color::TRANSPARENT];
        let end = Offset::new(61.0, 0.0);
        red().with_shader(Shader::linear_gradient(
            Offset::ZERO,
            end,
            colors,
            TileMode::Clamp,
        ))
    }
    // The corners of the box it leaves by are clear.
    fn skewed(canvas: &mut Canvas, across: f64, down: f64) {
        canvas.translate(35.0, 30.0);
        canvas.skew(across, down);
        canvas.draw_circle(Point::ZERO, 9.0, &red());
    }
    let kept: [(&str, Draw); 23] = [
        ("the bound itself", |canvas| canvas.draw_rect(BOUND, &red())),
        ("a sum in another order", |canvas| {
            canvas.draw_rect(BOUND.expand(1e-9), &red());
        }),
        ("a clip", |canvas| {
            canvas.clip_rect(BOUND);
            canvas.draw_color(Color::RED, BlendMode::SrcOver);
            canvas.draw_rect(PAST, &red());
        }),
        ("a clip around a save", |canvas| {
            canvas.clip_rect(BOUND);
            canvas.save();
            canvas.restore();
            canvas.draw_rect(PAST, &red());
        }),
        ("a hole where it leaves", |canvas| {
            let outside = Rect::from_ltrb(60.0, 0.0, 100.0, 100.0);
            canvas.clip_rect_with(outside, ClipOp::Difference, Clip::HardEdge);
            canvas.draw_rect(PAST, &red());
        }),
        ("a layer", |canvas| {
            canvas.save_layer(Some(BOUND), &Paint::fill(Color::BLACK));
            canvas.draw_rect(PAST, &red());
        }),
        ("no colour", |canvas| {
            canvas.draw_rect(PAST, &Paint::fill(Color::TRANSPARENT));
        }),
        ("no colour everywhere", |canvas| {
            canvas.draw_color(Color::TRANSPARENT, BlendMode::SrcOver);
        }),
        ("a mode that keeps what is there", |canvas| {
            canvas.draw_rect(PAST, &red().with_blend_mode(BlendMode::DstIn));
        }),
        ("no area", |canvas| {
            let line = Rect::from_ltrb(20.0, 25.0, 90.0, 25.0);
            canvas.draw_rect(line, &red());
        }),
        ("a blur", |canvas| {
            let blur = MaskFilter::blur(BlurStyle::Inner, 3.0).expect("a finite sigma");
            canvas.draw_rect(PAST, &red().with_mask_filter(blur));
        }),
        ("a shader, which may be clear anywhere", |canvas| {
            canvas.draw_rect(PAST, &fade());
        }),
        ("a shader over the whole canvas", |canvas| {
            canvas.draw_paint(&fade());
        }),
        ("a line of no length", |canvas| {
            let there = Point::new(90.0, 30.0);
            canvas.draw_line(there, there, &Paint::stroke(Color::RED, 1.0));
        }),
        ("a line longer than numbers go", |canvas| {
            let [from, to] = [f64::MIN, f64::MAX].map(|x| Point::new(x, 30.0));
            canvas.draw_line(from, to, &Paint::stroke(Color::RED, 1.0));
        }),
        ("dashes, whose gap may lie outside", |canvas| {
            let dashed = Paint::stroke(Color::RED, 1.0).with_dash(vec![30.0, 90.0], 0.0);
            canvas.draw_line(Point::new(20.0, 30.0), Point::new(90.0, 30.0), &dashed);
        }),
        ("a colour that changes no pixel", |canvas| {
            let faint = Paint::fill(Color::RED).with_opacity(0.003);
            canvas.draw_rect(PAST, &faint);
        }),
        ("a path and an arc in a part of their boxes", |canvas| {
            let mut path = Path::new();
            path.move_to(Point::new(20.0, 25.0));
            path.line_to(Point::new(30.0, 25.0));
            path.line_to(Point::new(30.0, 30.0));
            canvas.draw_path(&path, &red());
            let around = Rect::from_ltrb(-40.0, -40.0, 60.0, 60.0);
            canvas.draw_arc(around, 0.0, 0.5, false, &red());
        }),
        ("a turn whose box leaves", |canvas| {
            canvas.translate(35.0, 30.0);
            canvas.rotate(std::f64::consts::FRAC_PI_4);
            canvas.draw_circle(Point::new(0.0, 0.0), 10.0, &red());
        }),
        ("a skew across", |canvas| skewed(canvas, 2.0, 0.0)),
        ("a skew down", |canvas| skewed(canvas, 0.0, 1.0)),
        ("a rect pressed flat across", |canvas| {
            canvas.scale(0.0, 1.0);
            canvas.draw_rect(BOUND, &red());
        }),
        ("a rect pressed flat down", |canvas| {
            canvas.scale(1.0, 0.0);
            canvas.draw_rect(BOUND, &red());
        }),
    ];
    let arounds: [Draw; 2] = [|_| {}, |canvas| canvas.scale(2.0, 2.0)];
    for (name, draw) in kept {
        for around in arounds {
            assert_eq!(refused(around, draw), None, "{name}");
        }
    }
    // The clip or the turn around the whole drawing.
    let hides: [Draw; 3] = [
        |canvas| canvas.clip_rect(BOUND),
        |canvas| {
            canvas.save_layer(Some(BOUND), &Paint::fill(Color::BLACK));
        },
        |canvas| canvas.set_transform(Matrix4::rotation_z(1.0)),
    ];
    for around in hides {
        assert_eq!(
            refused(around, |canvas| canvas.draw_rect(PAST, &red())),
            None
        );
    }
    let mut canvas = Canvas::new();
    let endless = Rect::from_ltrb(0.0, 0.0, f64::INFINITY, 1.0);
    canvas.draw_within(endless, |canvas| {
        canvas.draw_color(Color::RED, BlendMode::SrcOver);
    });
    assert_eq!(canvas.finish().len(), 1);
}

/// A laid-out text states its box joined with the ink its glyphs put outside it, which is what its
/// painting says of itself. Where a shadow, a background, a decoration or a cut line draws, it
/// states nothing.
///
/// Fails against a bound of the text's box: glyphs whose ink leaves it are lost out of view.
#[test]
pub(crate) fn a_text_states_its_ink_where_its_lines_tell_it() {
    use flui_foundation::TextDirection;
    use flui_painting::{FontCollection, TextContext};

    let fonts = FontCollection::new();
    let mut context = TextContext::new(&fonts);
    let mut laid_out = |span: TextSpan, lines: Option<u32>, overflow: TextOverflow| {
        let mut painter = TextPainter::new()
            .with_text(span)
            .with_text_direction(TextDirection::Ltr)
            .with_max_lines(lines)
            .with_overflow(overflow);
        assert_eq!(painter.ink_bounds(), None, "not laid out");
        let laid = painter.layout(&mut context, 0.0, 60.0);
        laid.expect("the fixture lays out");
        painter
    };
    let words = "Agjf words over lines";
    let shadow = Shadow::new(Color::BLACK, Offset::new(0.0, 40.0), 0.0);
    let styled = |style| TextSpan::styled(words, style);
    let plain = TextStyle::new;
    let on_red = plain().with_background_color(Color::RED);
    let underlined = plain().with_decoration(TextDecoration::UNDERLINE);
    let (whole, ellipsis) = (TextOverflow::Visible, TextOverflow::Ellipsis);
    let low = styled(plain().with_height(0.3));
    let mut left_the_box = false;
    let cases = [
        ("plain", TextSpan::new(words), None, whole, true),
        (
            "coloured",
            styled(plain().with_color(Color::RED)),
            None,
            whole,
            true,
        ),
        ("taller than its line", low, None, whole, true),
        ("kept lines", TextSpan::new(words), Some(1), whole, true),
        ("a cut line", TextSpan::new(words), Some(1), ellipsis, false),
        (
            "a shadow",
            styled(plain().with_shadow(shadow)),
            None,
            whole,
            false,
        ),
        ("a background", styled(on_red), None, whole, false),
        ("an underline", styled(underlined), None, whole, false),
    ];
    for (name, span, lines, overflow, states) in cases {
        let painter = laid_out(span, lines, overflow);
        let bounds = painter.ink_bounds();
        assert_eq!(bounds.is_some(), states, "{name}");
        let Some(bounds) = bounds else { continue };
        let list = record(|canvas| painter.paint(canvas, Offset::ZERO));
        let extent = list.damage_extent().expect("it draws");
        assert_eq!(Some(bounds), extent.covering_rect(), "{name}");
        let laid_out = Rect::from_origin_size(Point::ZERO, painter.size());
        assert!(bounds.contains_rect(&laid_out), "{name}: its box too");
        left_the_box |= !laid_out.contains_rect(&bounds);
    }
    assert!(left_the_box, "some ink lies outside the box of its text");
    let blank = laid_out(TextSpan::new(""), None, whole).ink_bounds();
    assert!(blank.is_none_or(|bounds| bounds.is_empty()), "{blank:?}");
}

/// A painter that bounds a blurred shape asks the sigma how far the blur goes past it.
#[test]
pub(crate) fn a_blur_leaves_its_shape_by_the_reach_of_its_sigma() {
    use flui_painting::BlurSigma;
    use flui_painting::paint::{BlurStyle, MaskFilter};

    for sigma in [0.5, 3.0] {
        let reach = BlurSigma::try_new(sigma).expect("a finite sigma").reach();
        assert!(reach > 0.0, "{sigma}");
        let blur = MaskFilter::blur(BlurStyle::Normal, sigma).expect("a finite sigma");
        let list = record(|canvas| canvas.draw_rect(BOUND, &red().with_mask_filter(blur)));
        let drawn = list.damage_extent().and_then(DamageExtent::covering_rect);
        assert_eq!(drawn, Some(BOUND.expand(reach)), "{sigma}");
    }
}
