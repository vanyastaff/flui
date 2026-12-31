//! Content that leaves the scene leaves no ink: shadows, hairlines, text, sprites, and layers
//! whose effect reaches past their children.

use super::*;

/// A removed boundary's shadow leaves no penumbra behind: the damage its
/// display list reports reaches as far as the GPU shadow's ink, which the
/// analytic rounded-rect shadow spreads three sigma past a rect offset half
/// a sigma down (sigma = elevation), so 3.5 x elevation below the shape.
///
/// The removed boundary is the only change, so the damage is its old
/// extent alone and any ink outside it survives the partial frame. The
/// comparison is exact: both frames paint only background there.
#[test]
fn a_removed_shadow_leaves_no_penumbra() {
    use flui_foundation::geometry::RRect;

    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let (root, card) = (ContentToken::mint(), ContentToken::mint());
    let shadowed = |canvas: &mut Canvas| {
        let shape = Path::from_rrect(RRect::from_rect_circular(
            Rect::from_xywh(0.0, 0.0, 32.0, 16.0),
            4.0,
        ));
        assert!(shape.rrect_hint().is_some(), "precondition: analytic path");
        canvas.draw_shadow(&shape, Color::BLACK, 8.0);
    };
    let before = scene(
        &root,
        &[Boundary {
            id: 2,
            token: &card,
            at: Offset::new(40.0, 40.0),
            paint: &shadowed,
        }],
        None,
    );
    let after = scene(&root, &[], None);

    let mut partial = renderer
        .retained_capture((SIDE, SIDE))
        .expect("capture target");
    let mut differ = LayerDiffer::default();
    let region = differ.diff(&before.tree, (SIDE, SIDE));
    frame(&mut partial, &before, region, |plan| {
        plan == FramePlan::Direct
    });
    warm(&mut partial, &before);
    let region = differ.diff(&after.tree, (SIDE, SIDE));
    frame(&mut partial, &after, region, |plan| {
        matches!(plan, FramePlan::RetainedPartial(_))
    });
    let partial_pixels = partial.read_rgba().expect("readback");
    let full_pixels = full_frame_pixels(&renderer, &after);

    let stale = mismatches(&partial_pixels, &full_pixels, 0);
    assert!(
        stale.is_empty(),
        "the old shadow's penumbra survived outside the damage at \
         (x, y, partial, full): {stale:?}"
    );
}

/// A removed shadow under `scale(4, 0.25)` leaves no penumbra on either axis: its blur is
/// carried by the scale, eight pixels across and half a pixel down, and the damage reaches as
/// far as it does along each.
#[test]
fn a_removed_shadow_under_a_non_uniform_scale_leaves_no_penumbra() {
    use flui_foundation::geometry::RRect;

    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let (root, card) = (ContentToken::mint(), ContentToken::mint());
    let shadowed = |canvas: &mut Canvas| {
        let shape = Path::from_rrect(RRect::from_rect_circular(
            Rect::from_xywh(0.0, 0.0, 8.0, 64.0),
            1.0,
        ));
        canvas.scale(4.0, 0.25);
        canvas.draw_shadow(&shape, Color::BLACK, 2.0);
    };
    let before = scene(
        &root,
        &[Boundary {
            id: 2,
            token: &card,
            at: Offset::new(40.0, 40.0),
            paint: &shadowed,
        }],
        None,
    );
    let after = scene(&root, &[], None);

    let mut partial = renderer
        .retained_capture((SIDE, SIDE))
        .expect("capture target");
    let mut differ = LayerDiffer::default();
    let region = differ.diff(&before.tree, (SIDE, SIDE));
    frame(&mut partial, &before, region, |plan| {
        plan == FramePlan::Direct
    });
    warm(&mut partial, &before);
    let shadowed_pixels = partial.read_rgba().expect("readback");
    assert_ne!(
        px(&shadowed_pixels, 84, 48),
        WHITE,
        "precondition: the penumbra reaches far beside the shape on the stretched axis"
    );
    assert_ne!(
        px(&shadowed_pixels, 56, 56),
        WHITE,
        "precondition: the penumbra reaches below the shape on the compressed axis"
    );
    let region = differ.diff(&after.tree, (SIDE, SIDE));
    frame(&mut partial, &after, region, |plan| {
        matches!(plan, FramePlan::RetainedPartial(_))
    });
    let partial_pixels = partial.read_rgba().expect("readback");
    let full_pixels = full_frame_pixels(&renderer, &after);

    let stale = mismatches(&partial_pixels, &full_pixels, 0);
    assert!(
        stale.is_empty(),
        "the old shadow's penumbra survived outside the damage at \
         (x, y, partial, full): {stale:?}"
    );
}

#[test]
fn a_removed_hairline_square_cap_under_a_non_uniform_scale_leaves_no_ink() {
    use flui_foundation::geometry::Point;
    use flui_painting::paint::StrokeCap;

    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let (root, card) = (ContentToken::mint(), ContentToken::mint());
    let hairline = |canvas: &mut Canvas| {
        canvas.scale(4.0, 0.125);
        canvas.draw_line(
            Point::new(10.0, 164.0),
            Point::new(20.0, 164.0),
            &Paint::stroke(Color::BLACK, 0.0).with_stroke_cap(StrokeCap::Square),
        );
    };
    let before = scene(
        &root,
        &[Boundary {
            id: 2,
            token: &card,
            at: Offset::new(0.0, 20.0),
            paint: &hairline,
        }],
        None,
    );
    let after = scene(&root, &[], None);

    let mut partial = renderer
        .retained_capture((SIDE, SIDE))
        .expect("capture target");
    let mut differ = LayerDiffer::default();
    let region = differ.diff(&before.tree, (SIDE, SIDE));
    frame(&mut partial, &before, region, |plan| {
        plan == FramePlan::Direct
    });
    warm(&mut partial, &before);
    assert_ne!(
        px(&partial.read_rgba().expect("readback"), 60, 40),
        WHITE,
        "precondition: hairline paints at (60, 40)"
    );
    let region = differ.diff(&after.tree, (SIDE, SIDE));
    frame(&mut partial, &after, region, |plan| {
        matches!(plan, FramePlan::RetainedPartial(_))
    });
    let partial_pixels = partial.read_rgba().expect("readback");
    let full_pixels = full_frame_pixels(&renderer, &after);

    let stale = mismatches(&partial_pixels, &full_pixels, 0);
    assert!(
        stale.is_empty(),
        "stale square-cap hairline pixels survived outside partial damage: {stale:?}"
    );
}

/// The corners of a removed stroke that is drawn a pixel wide leave no ink: a mitred one reaches
/// past the path by no more than the pixel around it the damage has.
#[test]
fn a_removed_corner_of_a_hairline_leaves_no_ink() {
    use flui_foundation::geometry::Point;

    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    for (width, scale, limit) in [(0.0, 1.0, 4.0), (0.0, 1.0, 20.0), (0.5, 0.5, 4.0)] {
        // Half the width of the corner at 20 pixels from its tip: the longest miters the limit
        // of 4 leaves, and those a lower one cuts.
        for (half, clip) in [5.3, 8.0, 11.0, 14.0]
            .into_iter()
            .flat_map(|half| [None, Some(40.0), Some(39.5)].map(|clip| (half, clip)))
        {
            let (root, card) = (ContentToken::mint(), ContentToken::mint());
            let corner = |canvas: &mut Canvas| {
                let at = |x: f64, y: f64| Point::new(x / scale, y / scale);
                let mut path = Path::new();
                path.move_to(at(60.5 - half, 60.0));
                path.line_to(at(60.5, 40.0));
                path.line_to(at(60.5 + half, 60.0));
                // Only what the corner reaches past its tip shows above the clip's edge.
                if let Some(bottom) = clip {
                    canvas.clip_rect(Rect::from_ltrb(0.0, 0.0, 120.0, bottom));
                }
                canvas.scale(scale, scale);
                let line = Paint::stroke(Color::BLACK, width).with_stroke_miter_limit(limit);
                canvas.draw_path(&path, &line);
            };
            let boundary = Boundary {
                id: 2,
                token: &card,
                at: Offset::ZERO,
                paint: &corner,
            };
            let before = scene(&root, &[boundary], None);
            let after = scene(&root, &[], None);
            let mut partial = renderer
                .retained_capture((SIDE, SIDE))
                .expect("capture target");
            let mut differ = LayerDiffer::default();
            let region = differ.diff(&before.tree, (SIDE, SIDE));
            frame(&mut partial, &before, region, |plan| {
                plan == FramePlan::Direct
            });
            warm(&mut partial, &before);
            let drawn = mismatches(
                &partial.read_rgba().expect("readback"),
                &full_frame_pixels(&renderer, &after),
                0,
            );
            assert!(
                clip.is_some() || !drawn.is_empty(),
                "precondition: the corner is drawn"
            );
            let region = differ.diff(&after.tree, (SIDE, SIDE));
            frame(&mut partial, &after, region, |plan| {
                matches!(plan, FramePlan::RetainedPartial(_))
            });
            let left = mismatches(
                &partial.read_rgba().expect("readback"),
                &full_frame_pixels(&renderer, &after),
                0,
            );
            assert!(
                left.is_empty(),
                "width {width} at {scale}, limit {limit}, half {half}, clip {clip:?}: {left:?}"
            );
        }
    }
}

/// Removed text leaves no ink behind when its glyphs stand far outside its
/// line box: under a line height a third of the font size, ascenders and
/// descenders reach well past half a line.
#[test]
fn removed_text_under_a_tight_line_height_leaves_no_ink() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let (root, card) = (ContentToken::mint(), ContentToken::mint());
    let text = |canvas: &mut Canvas| {
        let mut painter = TextPainter::new()
            .with_text(
                TextSpan::new("Hgjy").with_style(
                    TextStyle::new()
                        .with_font_size(24.0)
                        .with_height(0.3)
                        .with_color(Color::BLACK),
                ),
            )
            .with_text_direction(TextDirection::Ltr);
        painter
            .layout(
                &mut flui_painting::TextContext::new(&flui_painting::FontCollection::new()),
                0.0,
                100.0,
            )
            .expect("readback fixture has valid layout inputs");
        painter.paint(canvas, Offset::ZERO);
    };
    let before = scene(
        &root,
        &[Boundary {
            id: 2,
            token: &card,
            at: Offset::new(30.0, 50.0),
            paint: &text,
        }],
        None,
    );
    let after = scene(&root, &[], None);

    let mut partial = renderer
        .retained_capture((SIDE, SIDE))
        .expect("capture target");
    let mut differ = LayerDiffer::default();
    let region = differ.diff(&before.tree, (SIDE, SIDE));
    frame(&mut partial, &before, region, |plan| {
        plan == FramePlan::Direct
    });
    warm(&mut partial, &before);
    let region = differ.diff(&after.tree, (SIDE, SIDE));
    frame(&mut partial, &after, region, |plan| {
        matches!(plan, FramePlan::RetainedPartial(_))
    });
    let partial_pixels = partial.read_rgba().expect("readback");
    let full_pixels = full_frame_pixels(&renderer, &after);

    let stale = mismatches(&partial_pixels, &full_pixels, 0);
    assert!(
        stale.is_empty(),
        "the old glyphs' ink survived outside the damage at \
         (x, y, partial, full): {stale:?}"
    );
}

/// A removed atlas sprite leaves nothing where the renderer placed it: the
/// sprite's size at its transform's translation, far from the source rect's
/// position in the image.
#[test]
fn a_removed_atlas_sprite_leaves_nothing_at_its_destination() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let (root, card) = (ContentToken::mint(), ContentToken::mint());
    let sprites = |canvas: &mut Canvas| {
        canvas.draw_atlas(
            flui_painting::paint::Image::solid_color(64, 64, Color::RED),
            vec![Rect::from_ltrb(40.0, 40.0, 56.0, 56.0)],
            vec![Matrix4::translation(8.0, 8.0, 0.0)],
            None,
            BlendMode::SrcOver,
            None,
        );
    };
    let before = scene(
        &root,
        &[Boundary {
            id: 2,
            token: &card,
            at: Offset::ZERO,
            paint: &sprites,
        }],
        None,
    );
    let after = scene(&root, &[], None);
    let (partial, full) = partial_and_full(&renderer, &before, &after);
    assert_eq!(px(&full, 16, 16), WHITE);
    assert_eq!(px(&partial, 16, 16), WHITE, "the sprite is gone");
    let stale = mismatches(&partial, &full, 0);
    assert!(stale.is_empty(), "stale pixels at {stale:?}");
}

/// A removed fill-style line and point leave nothing behind: the renderer
/// strokes both at the paint's raw `stroke_width` whatever its style.
#[test]
fn removed_fill_style_lines_and_points_leave_nothing() {
    use flui_foundation::geometry::Point;
    use flui_painting::paint::PointMode;

    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let (root, card) = (ContentToken::mint(), ContentToken::mint());
    let strokes = |canvas: &mut Canvas| {
        let mut paint = Paint::fill(Color::BLACK);
        paint.stroke_width = 6.0;
        canvas.draw_line(Point::new(10.0, 20.0), Point::new(90.0, 20.0), &paint);
        canvas.draw_points_with_mode(PointMode::Points, vec![Point::new(60.0, 60.0)], &paint);
    };
    let before = scene(
        &root,
        &[Boundary {
            id: 2,
            token: &card,
            at: Offset::ZERO,
            paint: &strokes,
        }],
        None,
    );
    let drawn = full_frame_pixels(&renderer, &before);
    assert_ne!(px(&drawn, 50, 22), WHITE, "precondition: the line is drawn");
    assert_ne!(
        px(&drawn, 60, 62),
        WHITE,
        "precondition: the point is drawn"
    );

    let after = scene(&root, &[], None);
    let (partial, full) = partial_and_full(&renderer, &before, &after);
    let stale = mismatches(&partial, &full, 0);
    assert!(stale.is_empty(), "stale pixels at {stale:?}");
}

/// A save layer recorded under a transform leaves nothing behind when
/// removed. While present it composites its whole bounds, mapped through the
/// transform, the pixels its content left transparent included, and nothing
/// outside them, the corners of a rotated layer's bounding box included; the
/// damage, which covers the mapped bounds, covers every pixel it changed.
#[test]
fn a_removed_translated_src_save_layer_leaves_nothing_behind() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let (root, background, card) = (
        ContentToken::mint(),
        ContentToken::mint(),
        ContentToken::mint(),
    );
    // Name, the boundary's picture, what the full frame must read.
    type Row = (
        &'static str,
        fn(&mut Canvas),
        &'static [((u32, u32), [u8; 4])],
    );
    let rows: [Row; 4] = [
        (
            "translated Src",
            translated_src_layer,
            TRANSLATED_LAYER_SAMPLES,
        ),
        (
            "translated and scaled Src",
            translated_scaled_src_layer,
            TRANSLATED_LAYER_SAMPLES,
        ),
        (
            "empty Clear",
            translated_empty_clear_layer,
            &[
                ((70, 66), [0, 0, 0, 0]),
                ((42, 50), GREEN),
                ((10, 10), GREEN),
                ((78, 74), GREEN),
                ((100, 100), GREEN),
                ((50, 46), [0, 0, 0, 0]),
            ],
        ),
        (
            "rotated opaque SrcOver",
            rotated_opaque_layer_with_oversized_ink,
            // The centre, then a bounding-box corner the ink covers but the
            // diamond does not, then a point past the bounding box.
            &[((60, 60), RED), ((46, 46), GREEN), ((40, 60), GREEN)],
        ),
    ];
    let mut failed = Vec::new();
    for (name, layered, expected) in rows {
        let backdrop = Boundary {
            id: 3,
            token: &background,
            at: Offset::ZERO,
            paint: &green_background,
        };
        let before = scene(
            &root,
            &[
                backdrop,
                Boundary {
                    id: 2,
                    token: &card,
                    at: Offset::new(40.0, 40.0),
                    paint: &layered,
                },
            ],
            None,
        );
        let after = scene(&root, &[backdrop], None);

        let drawn = full_frame_pixels(&renderer, &before);
        for &((x, y), want) in expected {
            let got = px(&drawn, x, y);
            if got != want {
                failed.push(format!(
                    "{name}: ({x}, {y}) drawn {got:?}, expected {want:?}"
                ));
            }
        }

        let (partial, full) = partial_and_full(&renderer, &before, &after);
        let stale = mismatches(&partial, &full, 0);
        if !stale.is_empty() {
            failed.push(format!("{name}: stale pixels at {stale:?}"));
        }
    }
    assert!(failed.is_empty(), "{failed:#?}");
}

/// A removed shader mask leaves nothing behind: the boundary's damage covers
/// the mask's whole bounds, which contain every pixel its composite writes.
/// White `Modulate` preserves the child inside the isolated group. Its result
/// composites SrcOver (ADR-0099 §4), keeping the surrounding backdrop intact.
#[test]
fn a_removed_shader_mask_leaves_nothing_behind() {
    use flui_layer::ShaderMaskLayer;
    use flui_painting::paint::Shader;

    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };

    many_backdrops_and_mask_render_with_default_profile(&renderer);
    let (root, background, card) = (
        ContentToken::mint(),
        ContentToken::mint(),
        ContentToken::mint(),
    );
    let build = |masked: bool| {
        let mut tree = StampedTree::new(
            LayerNode::new(Layer::from(TransformLayer::at_rest(Matrix4::IDENTITY)))
                .with_boundary(id(1), root.clone()),
        );
        let root_id = tree.root();
        let backdrop = tree.push_child(
            root_id,
            LayerNode::new(Layer::from(OffsetLayer::new(Offset::ZERO)))
                .with_boundary(id(3), background.clone()),
        );
        let mut canvas = Canvas::new();
        green_background(&mut canvas);
        tree.push_child(backdrop, Layer::from(PictureLayer::new(canvas.finish())));
        if masked {
            let boundary = tree.push_child(
                root_id,
                LayerNode::new(Layer::from(OffsetLayer::new(Offset::new(20.0, 20.0))))
                    .with_boundary(id(2), card.clone()),
            );
            let mask = tree.push_child(
                boundary,
                Layer::from(ShaderMaskLayer::new(
                    Shader::solid(Color::WHITE),
                    BlendMode::Modulate,
                    Rect::from_xywh(0.0, 0.0, 60.0, 60.0),
                )),
            );
            let mut canvas = Canvas::new();
            canvas.draw_rect(
                Rect::from_xywh(0.0, 0.0, 16.0, 16.0),
                &Paint::fill(Color::RED),
            );
            tree.push_child(mask, Layer::from(PictureLayer::new(canvas.finish())));
        }
        Authored::new(tree)
    };
    let before = build(true);
    let after = build(false);

    let drawn = full_frame_pixels(&renderer, &before);
    assert_eq!(
        (px(&drawn, 24, 24), px(&drawn, 45, 45)),
        (RED, GREEN),
        "precondition: the mask composited its child over the backdrop"
    );

    let (partial, full) = partial_and_full(&renderer, &before, &after);
    let stale = mismatches(&partial, &full, 0);
    assert!(stale.is_empty(), "stale pixels at {stale:?}");
}

/// Removing an effect that draws through an offscreen (a shader mask, a
/// backdrop filter) under an ancestor clip smaller than its bounds leaves
/// nothing behind, wherever the offscreen composite lands.
#[test]
fn a_removed_offscreen_effect_under_a_clip_leaves_nothing_behind() {
    use flui_layer::{ClipRectLayer, ShaderMaskLayer};
    use flui_painting::paint::Shader;

    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let (root, background, card) = (
        ContentToken::mint(),
        ContentToken::mint(),
        ContentToken::mint(),
    );
    let clip = Rect::from_xywh(30.0, 30.0, 20.0, 20.0);
    for backdrop_filter in [false, true] {
        let build = |present: bool| {
            backdrop_scene(&root, &background, &striped_backdrop, &|tree, root_id| {
                if !present {
                    return;
                }
                let boundary = tree.push_child(
                    root_id,
                    LayerNode::new(Layer::from(OffsetLayer::new(Offset::ZERO)))
                        .with_boundary(id(2), card.clone()),
                );
                let clipped =
                    tree.push_child(boundary, Layer::from(ClipRectLayer::hard_edge(clip)));
                let effect_bounds = Rect::from_xywh(10.0, 10.0, 80.0, 80.0);
                if backdrop_filter {
                    tree.push_child(
                        clipped,
                        Layer::from(BackdropFilterLayer::new(
                            ImageFilter::blur(FilterLength::new(4.0)),
                            BlendMode::SrcOver,
                            effect_bounds,
                        )),
                    );
                } else {
                    let mask = tree.push_child(
                        clipped,
                        Layer::from(ShaderMaskLayer::new(
                            Shader::solid(Color::WHITE),
                            BlendMode::SrcOver,
                            effect_bounds,
                        )),
                    );
                    tree.push_child(mask, rect_picture(effect_bounds, Color::RED));
                }
            })
        };
        let (before, after) = (build(true), build(false));
        let (partial, full) = partial_and_full(&renderer, &before, &after);
        let stale = mismatches(&partial, &full, 0);
        assert!(
            stale.is_empty(),
            "backdrop filter {backdrop_filter}: stale pixels at {stale:?}"
        );
    }
}

/// Removing an opacity layer with a destination-replacing blend, or a colour
/// filter that paints transparent pixels, leaves nothing behind wherever
/// their composite reached, not only under their child.
#[test]
fn a_removed_destination_affecting_layer_leaves_nothing_behind() {
    use flui_layer::{ColorFilterLayer, GroupComposite, OpacityLayer};
    use flui_painting::paint::ColorFilter;

    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let (root, background, card) = (
        ContentToken::mint(),
        ContentToken::mint(),
        ContentToken::mint(),
    );
    // The third field is what the drawn frame holds at (100, 100), far from
    // the child, when the composite is known to reach it: an unbounded
    // destination-replacing opacity layer replaces the whole viewport.
    let effects = [
        (
            "opacity Src",
            Layer::from(OpacityLayer::group(
                GroupComposite::new(1.0, BlendMode::Src),
                Offset::ZERO,
            )),
            Some([0, 0, 0, 0]),
        ),
        (
            "opacity Clear",
            Layer::from(OpacityLayer::group(
                GroupComposite::new(1.0, BlendMode::Clear),
                Offset::ZERO,
            )),
            Some([0, 0, 0, 0]),
        ),
        (
            "color filter Src",
            Layer::from(ColorFilterLayer::new(ColorFilter::Mode {
                color: Color::rgba(255, 0, 255, 255),
                blend_mode: BlendMode::Src,
            })),
            None,
        ),
    ];
    for (name, effect, far_from_the_child) in effects {
        let build = |present: bool| {
            backdrop_scene(&root, &background, &green_background, &|tree, root_id| {
                if !present {
                    return;
                }
                let boundary = tree.push_child(
                    root_id,
                    LayerNode::new(Layer::from(OffsetLayer::new(Offset::new(40.0, 40.0))))
                        .with_boundary(id(2), card.clone()),
                );
                let layer = tree.push_child(boundary, effect.clone());
                tree.push_child(
                    layer,
                    rect_picture(Rect::from_xywh(0.0, 0.0, 16.0, 16.0), Color::RED),
                );
            })
        };
        let (before, after) = (build(true), build(false));
        let drawn = full_frame_pixels(&renderer, &before);
        if let Some(expected) = far_from_the_child {
            assert_eq!(
                px(&drawn, 100, 100),
                expected,
                "{name}: precondition: the composite replaced the viewport"
            );
        }
        let (partial, full) =
            damaged_and_full(&renderer, &before, &after, |plan| plan != FramePlan::Skip);
        let stale = mismatches(&partial, &full, 0);
        assert!(
            stale.is_empty(),
            "{name}: stale pixels at {stale:?}; the frame drawn had {:?} at (10, 10), \
             {:?} at (44, 44), {:?} at (100, 100)",
            px(&drawn, 10, 10),
            px(&drawn, 44, 44),
            px(&drawn, 100, 100)
        );
    }
}
