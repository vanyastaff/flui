//! A frame that redraws several rects at once, and what it leaves between them.

use super::*;

/// Renders `before` in full, warms the retained target, marks `rects` and
/// renders `after` one pass per rect, whatever their box would cost. Answers
/// the capture, after that frame.
fn region_frame(
    renderer: &crate::headless::HeadlessRenderer,
    before: &Scene,
    after: &Scene,
    rects: &[Rect<f64>],
) -> RetainedCapture {
    region_frame_over(renderer, before, after, rects).0
}

/// [`region_frame`], answering also the retained pixels the region frame
/// started from.
fn region_frame_over(
    renderer: &crate::headless::HeadlessRenderer,
    before: &Scene,
    after: &Scene,
    rects: &[Rect<f64>],
) -> (RetainedCapture, Vec<u8>) {
    let mut capture = renderer
        .retained_capture((SIDE, SIDE))
        .expect("capture target");
    capture.pin_region_shape(Some(RegionShape::Rects));
    capture.mark_full_repaint();
    capture
        .render_scene(before)
        .expect("the first frame renders");
    warm(&mut capture, before);
    let retained = capture.read_retained_rgba().expect("readback");
    for &rect in rects {
        capture.mark_dirty(rect);
    }
    capture
        .render_scene(after)
        .expect("the region frame renders");
    (capture, retained)
}

/// How many pixels outside `rects` differ between `before` and `after`, in
/// any byte.
fn written_outside(before: &[u8], after: &[u8], rects: &[flui_layer::DamageRect]) -> usize {
    let inside = |x: u32, y: u32| {
        rects
            .iter()
            .any(|r| (r.left()..r.right()).contains(&x) && (r.top()..r.bottom()).contains(&y))
    };
    (0..SIDE)
        .flat_map(|y| (0..SIDE).map(move |x| (x, y)))
        .filter(|&(x, y)| !inside(x, y) && px(before, x, y) != px(after, x, y))
        .count()
}

/// The plan's rects, or `None` for a frame that was not partial.
fn planned_rects(capture: &RetainedCapture) -> Option<Vec<flui_layer::DamageRect>> {
    match capture.last_plan() {
        Some(FramePlan::RetainedPartial(plan)) => Some(plan.rects().to_vec()),
        _ => None,
    }
}

/// On a hand-built tree, a region of two distant rects is redrawn rect by
/// rect, and a backdrop filter in the gap between them, which neither rect
/// meets and whose backdrop did not change, is left as the last frame drew
/// it: the closure adds nothing and the frame draws as a full one. The
/// region's bounding box would redraw the gap, cutting the filter there.
#[test]
fn a_backdrop_reader_in_the_gap_between_a_regions_rects_is_left_alone() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let (root, background) = (ContentToken::mint(), ContentToken::mint());
    let build = |color: Color| {
        backdrop_scene(&root, &background, &striped_backdrop, &|tree, root_id| {
            tree.push_child(
                root_id,
                rect_picture(Rect::from_xywh(0.0, 0.0, 30.0, 100.0), color),
            );
            tree.push_child(
                root_id,
                rect_picture(Rect::from_xywh(70.0, 0.0, 30.0, 100.0), color),
            );
            tree.push_child(
                root_id,
                Layer::from(BackdropFilterLayer::new(
                    ImageFilter::blur(FilterLength::new(3.0)),
                    BlendMode::SrcOver,
                    Rect::from_ltrb(45.0, 60.0, 55.0, 120.0),
                )),
            );
        })
    };
    let (before, after) = (build(Color::RED), build(Color::WHITE));
    let (partial, retained) = region_frame_over(
        &renderer,
        &before,
        &after,
        &[
            Rect::from_xywh(0.0, 0.0, 30.0, 100.0),
            Rect::from_xywh(70.0, 0.0, 30.0, 100.0),
        ],
    );
    let rects = planned_rects(&partial).expect("a partial frame");
    assert_eq!(rects.len(), 2, "one pass per rect: {rects:?}");
    assert_eq!(partial.counters().region_passes, 2, "one pass per rect");
    assert!(
        rects.iter().all(|rect| rect.bottom() <= 100),
        "the closure added nothing below the boxes: {rects:?}"
    );
    let pixels = partial.read_rgba().expect("readback");
    let stale = mismatches(&pixels, &full_frame_pixels(&renderer, &after), 2);
    assert!(stale.is_empty(), "stale pixels at {stale:?}");
    // The filter's gap, and every other pixel outside the rects, holds the
    // bytes the frame started from.
    let now = partial.read_retained_rgba().expect("readback");
    let rewritten = written_outside(&retained, &now, &rects);
    assert_eq!(rewritten, 0, "pixels outside the rects were rewritten");
}

/// Grouped backdrop filters damaged in two corners of a rect-by-rect frame
/// share one rect: the closure takes the rect over every member, so the one
/// pass that redraws them captures at the first, as a full frame does.
#[test]
fn a_backdrop_group_takes_one_rect_of_a_region_frame() {
    use flui_layer::BackdropGroupKey;
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let (root, background) = (ContentToken::mint(), ContentToken::mint());
    let group = BackdropGroupKey::new();
    let build = |color: Color| {
        backdrop_scene(&root, &background, &green_background, &|tree, root_id| {
            tree.push_child(
                root_id,
                rect_picture(Rect::from_xywh(4.0, 4.0, 24.0, 24.0), color),
            );
            tree.push_child(
                root_id,
                rect_picture(Rect::from_xywh(100.0, 100.0, 24.0, 24.0), color),
            );
            for bounds in [
                Rect::from_ltrb(8.0, 8.0, 24.0, 24.0),
                Rect::from_ltrb(104.0, 104.0, 120.0, 120.0),
            ] {
                tree.push_child(
                    root_id,
                    Layer::from(
                        BackdropFilterLayer::new(
                            ImageFilter::blur(FilterLength::new(3.0)),
                            BlendMode::SrcOver,
                            bounds,
                        )
                        .with_group(Some(group.clone())),
                    ),
                );
            }
        })
    };
    let (before, after) = (build(Color::RED), build(Color::BLUE));
    let partial = region_frame(
        &renderer,
        &before,
        &after,
        &[
            Rect::from_xywh(4.0, 4.0, 24.0, 24.0),
            Rect::from_xywh(100.0, 100.0, 24.0, 24.0),
        ],
    );
    assert_eq!(
        planned_rects(&partial).map(|rects| rects.len()),
        Some(1),
        "both corners join the rect over the group"
    );
    assert_eq!(partial.counters().region_passes, 1);
    let pixels = partial.read_rgba().expect("readback");
    let full = full_frame_pixels(&renderer, &after);
    let stale = mismatches(&pixels, &full, 2);
    assert!(stale.is_empty(), "stale pixels at {stale:?}");
    for (x, y) in [(16, 16), (112, 112)] {
        assert!(
            px(&full, x, y)[2] > 200,
            "precondition: filter at ({x}, {y}) blurs the blue box"
        );
    }
}

/// On a hand-built tree, a backdrop group reads the backdrop as it stood at
/// its first member, in a partial frame as in a full one. Damage that meets
/// only the second member still makes the group capture at the first, so
/// the second does not blur a box painted between the two. Each row puts
/// the first member somewhere the damage does not reach, and each frame has
/// a second rect far from the group, redrawn in a pass of its own.
#[test]
fn a_backdrop_group_outside_the_damage_still_captures_at_its_first_member() {
    use flui_layer::BackdropGroupKey;
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let box_under = Rect::from_xywh(100.0, 4.0, 24.0, 24.0);
    // Over everything the second member reads and writes.
    let box_over = Rect::from_xywh(90.0, 0.0, 38.0, 36.0);
    let far = Rect::from_xywh(50.0, 100.0, 10.0, 10.0);
    // (case, the damaged box, the first member in its own boundary)
    for (case, near, first_alone) in [
        ("first member under the root", box_under, false),
        ("first member in its own boundary", box_under, true),
        ("damage over the whole second member", box_over, true),
    ] {
        let (root, background, holder) = (
            ContentToken::mint(),
            ContentToken::mint(),
            ContentToken::mint(),
        );
        let group = BackdropGroupKey::new();
        let grouped = |bounds: Rect<f64>| {
            Layer::from(
                BackdropFilterLayer::new(
                    ImageFilter::blur(FilterLength::new(3.0)),
                    BlendMode::SrcOver,
                    bounds,
                )
                .with_group(Some(group.clone())),
            )
        };
        let build = |color: Color| {
            backdrop_scene(&root, &background, &striped_backdrop, &|tree, root_id| {
                tree.push_child(root_id, rect_picture(near, color));
                tree.push_child(root_id, rect_picture(far, color));
                let first = grouped(Rect::from_ltrb(8.0, 8.0, 24.0, 24.0));
                if first_alone {
                    let alone = tree.push_child(
                        root_id,
                        LayerNode::new(Layer::from(OffsetLayer::new(Offset::ZERO)))
                            .with_boundary(id(5), holder.clone()),
                    );
                    tree.push_child(alone, first);
                } else {
                    tree.push_child(root_id, first);
                }
                // Painted after the group's capture: the second member must
                // not see it.
                tree.push_child(
                    root_id,
                    rect_picture(Rect::from_xywh(106.0, 10.0, 12.0, 12.0), Color::WHITE),
                );
                tree.push_child(root_id, grouped(Rect::from_ltrb(104.0, 8.0, 120.0, 24.0)));
            })
        };
        let (before, after) = (build(Color::RED), build(Color::BLUE));
        let full = full_frame_pixels(&renderer, &after);
        assert!(
            px(&full, 112, 16)[0] < 200,
            "{case}: precondition: the second member blurs the backdrop without the white box"
        );
        let partial = region_frame(&renderer, &before, &after, &[near, far]);
        assert!(
            matches!(partial.last_plan(), Some(FramePlan::RetainedPartial(_))),
            "{case}: the frame is partial: {:?}",
            partial.last_plan()
        );
        // The group's members share one rect, the far box has its own.
        assert_eq!(partial.counters().region_passes, 2, "{case}: two passes");
        let pixels = partial.read_rgba().expect("readback");
        let stale = mismatches(&pixels, &full, 2);
        assert!(stale.is_empty(), "{case}: stale pixels at {stale:?}");
    }
}

/// On a hand-built scene, an advanced-blend shape across a rect of a
/// rect-by-rect frame is redrawn whole: the damage is closed over the chunk
/// that reads the destination (ADR-0304 §6), so the frame matches a full
/// render and the next one stays partial, whether the shape crosses the
/// first rect, the second or lies inside one.
#[test]
fn a_destination_reading_shape_across_a_region_pass_is_redrawn_whole() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let (root, background) = (ContentToken::mint(), ContentToken::mint());
    let rects = [
        Rect::from_xywh(4.0, 4.0, 20.0, 20.0),
        Rect::from_xywh(100.0, 100.0, 20.0, 20.0),
    ];
    // (case, the Darken shape)
    let cases = [
        (
            "across the first rect",
            Rect::from_xywh(14.0, 14.0, 20.0, 20.0),
        ),
        (
            "across the second rect",
            Rect::from_xywh(90.0, 90.0, 20.0, 20.0),
        ),
        (
            "inside the second rect",
            Rect::from_xywh(104.0, 104.0, 12.0, 12.0),
        ),
    ];
    for (case, shape) in cases {
        let build = |color: Color| {
            backdrop_scene(&root, &background, &striped_backdrop, &|tree, root_id| {
                for rect in rects {
                    tree.push_child(root_id, rect_picture(rect, color));
                }
                let mut canvas = Canvas::new();
                canvas.draw_rect(
                    shape,
                    &Paint::fill(Color::rgba(128, 128, 255, 255))
                        .with_blend_mode(BlendMode::Darken),
                );
                tree.push_child(root_id, Layer::from(PictureLayer::new(canvas.finish())));
            })
        };
        let (before, after) = (build(Color::RED), build(Color::BLUE));
        let full = full_frame_pixels(&renderer, &after);
        let mut capture = region_frame(&renderer, &before, &after, &rects);
        assert!(
            matches!(capture.last_plan(), Some(FramePlan::RetainedPartial(_))),
            "{case}: the frame is partial: {:?}",
            capture.last_plan()
        );
        let pixels = capture.read_rgba().expect("readback");
        let stale = mismatches(&pixels, &full, 2);
        assert!(stale.is_empty(), "{case}: stale pixels at {stale:?}");

        capture.mark_dirty(Rect::from_xywh(4.0, 4.0, 1.0, 1.0));
        capture
            .render_scene(&after)
            .expect("the next frame renders");
        assert!(
            matches!(capture.last_plan(), Some(FramePlan::RetainedPartial(_))),
            "{case}: the next frame stays partial: {:?}",
            capture.last_plan()
        );
    }
}

/// A boundary holding a `DrawOp::Points` point with `MaskFilter::blur`
/// (`stroke_width = 3.0` and `stroke_width = 0.0` hairline) damages its full
/// `3 * sigma + 1` blur halo when moved on a partial frame: the old halo is
/// cleared, the new halo renders unclipped to match a full frame, and a
/// sentinel outside the damage stays intact.
///
/// Red-check: drop `mask_blurred` from the `DrawOp::Points` arm of
/// `DrawOp::damage_bounds` and the partial scissor clips the new blur halo
/// while leaving the old halo stained around `(32, 32)`.
/// ```diff
/// /crates/flui-painting/src/display_list/command_ops.rs
/// -                mask_blurred(
/// -                    point_bounds(points.iter()).map(|b| stroked_extent(b, reach)),
/// -                    paint,
/// -                )
/// +                point_bounds(points.iter()).map(|b| stroked_extent(b, reach))
/// ```
#[test]
fn a_blurred_point_repaints_its_full_halo_on_partial_damage() {
    use flui_foundation::geometry::Point;
    use flui_painting::paint::{BlurStyle, MaskFilter, PointMode, StrokeCap};

    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let bg_rect = Rect::from_xywh(0.0, 0.0, f64::from(SIDE), f64::from(SIDE));
    let wide_points: Vec<Point<f64>> = (-2..=2)
        .map(|i| Point::new(0.0, f64::from(i) * 3.0))
        .collect();
    let hairline_points: Vec<Point<f64>> = (-8..=8)
        .map(|i| Point::new(0.5, f64::from(i) + 0.5))
        .collect();

    // Unblurred X reach is `2 * width.max(1)` plus `DamageRect`'s 1 px AA
    // margin: `[25, 39)` for width 3 at `x = 32.0` and `[29, 36)` for width 0
    // at `x = 32.5`. `halo_dx` samples strictly past that unblurred damage box:
    // `x = 39` (`dx = 7`) and `x = 36` (`dx = 4`).
    // A card rounds the tail of a blur its own way: the hairline's halo there is 248 of green on an
    // RTX 3070 Ti, where one cut off is 255.
    const HALO: u8 = 252;
    for (label, width, sigma, points, halo_dx) in [
        ("width 3", 3.0, 5.0, &wide_points, 7_u32),
        ("hairline width 0", 0.0, 3.0, &hairline_points, 4_u32),
    ] {
        let filter = MaskFilter::blur(BlurStyle::Normal, sigma).expect("positive sigma");
        let mut capture = renderer
            .retained_capture((SIDE, SIDE))
            .expect("capture target");
        let (root, backdrop_tok, moving) = (
            ContentToken::mint(),
            ContentToken::mint(),
            ContentToken::mint(),
        );
        let paint = Paint::stroke(Color::RED, width)
            .with_stroke_cap(StrokeCap::Round)
            .with_mask_filter(filter);
        let build = |at: Offset<f64>| {
            scene(
                &root,
                &[
                    Boundary {
                        id: 2,
                        token: &backdrop_tok,
                        at: Offset::ZERO,
                        paint: &|canvas: &mut Canvas| {
                            canvas.draw_rect(bg_rect, &Paint::fill(Color::WHITE));
                        },
                    },
                    Boundary {
                        id: 3,
                        token: &moving,
                        at,
                        paint: &|canvas: &mut Canvas| {
                            canvas.draw_points_with_mode(PointMode::Points, points.clone(), &paint);
                        },
                    },
                ],
                None,
            )
        };

        let (a, a_moved) = (Offset::new(32.0, 32.0), Offset::new(32.0, 92.0));
        let mut differ = LayerDiffer::default();
        let first = build(a);
        let region = differ.diff(&first.tree, (SIDE, SIDE));
        frame(&mut capture, &first, region, |plan| {
            plan == FramePlan::Direct
        });
        warm(&mut capture, &first);

        let initial = capture.read_rgba().expect("initial readback");
        assert!(
            px(&initial, 32 + halo_dx, 32)[1] < HALO,
            "{label}: precondition: blur halo is visible past unblurred reach at ({}, 32), got {:?}",
            32 + halo_dx,
            px(&initial, 32 + halo_dx, 32)
        );

        let sentinel = (96, 8, 8, 8);
        capture.paint_retained(sentinel, GREEN);

        let second = build(a_moved);
        let region = differ.diff(&second.tree, (SIDE, SIDE));
        assert!(
            matches!(region, DamageRegion::Region(_)),
            "{label}: {region:?}"
        );
        frame(&mut capture, &second, region, |plan| {
            matches!(plan, FramePlan::RetainedPartial(_))
        });

        let partial = capture.read_rgba().expect("partial readback");
        assert_eq!(
            px(&partial, 100, 12),
            GREEN,
            "{label}: sentinel outside damage stays untouched"
        );
        assert_eq!(
            px(&partial, 32 + halo_dx, 32),
            WHITE,
            "{label}: old blur halo at ({}, 32) is cleared",
            32 + halo_dx
        );
        assert!(
            px(&partial, 32 + halo_dx, 92)[1] < HALO,
            "{label}: new blur halo at ({}, 92) is painted unclipped, got {:?}",
            32 + halo_dx,
            px(&partial, 32 + halo_dx, 92)
        );

        // Compare every non-sentinel pixel against a full render of `second`.
        let full = full_frame_pixels(&renderer, &second);
        for y in 0..SIDE {
            for x in 0..SIDE {
                if (96..104).contains(&x) && (8..16).contains(&y) {
                    continue;
                }
                assert!(
                    near(px(&partial, x, y), px(&full, x, y), 2),
                    "{label}: partial pixel ({x}, {y}) {:?} != full {:?}",
                    px(&partial, x, y),
                    px(&full, x, y)
                );
            }
        }
    }
}

/// A box in the flat middle of a pane of glass shows again in its rim: a frame that redraws the box
/// redraws the rim with it.
#[test]
fn a_box_under_glass_repaints_the_rim_that_bends_it() {
    use flui_painting::paint::GlassLens;

    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let (root, background) = (ContentToken::mint(), ContentToken::mint());
    let pane = Rect::from_xywh(16.0, 16.0, 96.0, 96.0);
    let under = Rect::from_xywh(40.0, 48.0, 6.0, 32.0);
    let lens = GlassLens::new(16.0)
        .bevel(FilterLength::new(20.0))
        .depth(FilterLength::new(40.0));
    let build = |color: Color| {
        backdrop_scene(&root, &background, &striped_backdrop, &|tree, root_id| {
            tree.push_child(root_id, rect_picture(under, color));
            let clear = ImageFilter::blur(FilterLength::ZERO);
            let glass = BackdropFilterLayer::new(clear, BlendMode::SrcOver, pane);
            tree.push_child(root_id, Layer::from(glass.with_lens(Some(lens))));
        })
    };
    let (before, after) = (build(Color::RED), build(Color::BLUE));
    let partial = region_frame(&renderer, &before, &after, &[under]);
    let rects = planned_rects(&partial).expect("a partial frame");
    assert!(rects.iter().all(|rect| rect.right() < 120), "{rects:?}");
    let pixels = partial.read_rgba().expect("readback");
    // The mirror of the box in the bevel, far from the box itself.
    let mirrored = px(&pixels, 17, 64);
    assert!(
        mirrored[2] > 200 && mirrored[0] < 80,
        "the rim shows no blue: {mirrored:?}"
    );
    let stale = mismatches(&pixels, &full_frame_pixels(&renderer, &after), 2);
    assert!(stale.is_empty(), "stale pixels at {stale:?}");
}
