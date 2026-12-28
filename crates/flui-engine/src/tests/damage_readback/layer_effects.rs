//! A change beside or inside a layer with an effect draws as the full frame does.

use super::*;

/// A small change next to an unchanged foreground blur (an image-filter
/// layer) presents the same pixels as a full frame: the blur reads its input
/// past the damage and writes past it, so damage that meets it takes it in.
#[test]
fn a_change_beside_a_foreground_blur_matches_a_full_frame() {
    use flui_layer::ImageFilterLayer;

    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let (root, background, blurred, moving) = (
        ContentToken::mint(),
        ContentToken::mint(),
        ContentToken::mint(),
        ContentToken::mint(),
    );
    let build = |at: Offset<f64>| {
        backdrop_scene(&root, &background, &green_background, &|tree, root_id| {
            let boundary = tree.push_child(
                root_id,
                LayerNode::new(Layer::from(OffsetLayer::new(Offset::ZERO)))
                    .with_boundary(id(4), blurred.clone()),
            );
            let filter = tree.push_child(
                boundary,
                Layer::from(ImageFilterLayer::new(ImageFilter::blur(FilterLength::new(
                    4.0,
                )))),
            );
            tree.push_child(
                filter,
                rect_picture(Rect::from_xywh(40.0, 40.0, 30.0, 30.0), Color::RED),
            );
            let mover = tree.push_child(
                root_id,
                LayerNode::new(Layer::from(OffsetLayer::new(at)))
                    .with_boundary(id(2), moving.clone()),
            );
            tree.push_child(
                mover,
                rect_picture(Rect::from_xywh(0.0, 0.0, 6.0, 6.0), Color::BLUE),
            );
        })
    };
    let (before, after) = (
        build(Offset::new(66.0, 50.0)),
        build(Offset::new(66.0, 54.0)),
    );
    let (partial, full) = partial_and_full(&renderer, &before, &after);
    let stale = mismatches(&partial, &full, 2);
    assert!(stale.is_empty(), "stale pixels at {stale:?}");
}

/// An effect layer in the layer tree composites its whole region with the
/// mode it records, cut by its ancestors' clips.
///
/// - A half-opaque `Src` opacity layer replaces the viewport with half its
///   content: half-opaque red under the child, transparent elsewhere.
/// - An opaque `DstOver` opacity layer keeps the backdrop on top of its
///   child; an opacity layer that skipped the group would paint red.
/// - A shader mask in its default `Modulate` mode under a rect clip
///   composites its masked child `SrcOver`: the child shows unmultiplied by
///   the backdrop, the backdrop stays where the child left the mask's bounds
///   transparent, and nothing changes outside the clip. The mask's mode
///   belongs between its shader and its child; applied again at the
///   composite it would multiply the child by the backdrop and erase the
///   backdrop around it.
/// - A shader mask inside a translucent opacity layer composites under the
///   clip it was queued with, not over the opacity layer's whole region.
#[test]
fn an_effect_layer_composites_its_whole_region_with_its_mode() {
    use flui_layer::{ClipRectLayer, GroupComposite, OpacityLayer, ShaderMaskLayer};
    use flui_painting::paint::Shader;

    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let (root, background, card) = (
        ContentToken::mint(),
        ContentToken::mint(),
        ContentToken::mint(),
    );
    let red_child = || rect_picture(Rect::from_xywh(0.0, 0.0, 16.0, 16.0), Color::RED);
    let boundary = |tree: &mut StampedTree, root_id, at: Offset<f64>| {
        tree.push_child(
            root_id,
            LayerNode::new(Layer::from(OffsetLayer::new(at))).with_boundary(id(2), card.clone()),
        )
    };
    let opacity = |alpha: f64, blend: BlendMode| {
        move |tree: &mut StampedTree, root_id| {
            let card = boundary(tree, root_id, Offset::new(40.0, 40.0));
            let layer = tree.push_child(
                card,
                Layer::from(OpacityLayer::group(
                    GroupComposite::new(alpha, blend),
                    Offset::ZERO,
                )),
            );
            tree.push_child(layer, red_child());
        }
    };
    let src_opacity = opacity(0.5, BlendMode::Src);
    let dst_over_opacity = opacity(1.0, BlendMode::DstOver);
    // Device: the clip is (20, 20)-(50, 50), the mask (20, 20)-(80, 80), the
    // child (20, 20)-(36, 36).
    let clipped_mask = |tree: &mut StampedTree, root_id| {
        let card = boundary(tree, root_id, Offset::new(20.0, 20.0));
        let clipped = tree.push_child(
            card,
            Layer::from(ClipRectLayer::hard_edge(Rect::from_xywh(
                0.0, 0.0, 30.0, 30.0,
            ))),
        );
        let mask = tree.push_child(
            clipped,
            Layer::from(ShaderMaskLayer::new(
                Shader::solid(Color::WHITE),
                BlendMode::Modulate,
                Rect::from_xywh(0.0, 0.0, 60.0, 60.0),
            )),
        );
        tree.push_child(mask, red_child());
    };
    // Device: the opacity layer holds a clip of (20, 20)-(50, 50) and a mask
    // of (20, 20)-(80, 80) whose child fills it.
    let mask_in_opacity = |tree: &mut StampedTree, root_id| {
        let card = boundary(tree, root_id, Offset::new(20.0, 20.0));
        let faded = tree.push_child(card, Layer::from(OpacityLayer::new(0.5)));
        let clipped = tree.push_child(
            faded,
            Layer::from(ClipRectLayer::hard_edge(Rect::from_xywh(
                0.0, 0.0, 30.0, 30.0,
            ))),
        );
        let mask = tree.push_child(
            clipped,
            Layer::from(ShaderMaskLayer::new(
                Shader::solid(Color::WHITE),
                BlendMode::SrcOver,
                Rect::from_xywh(0.0, 0.0, 60.0, 60.0),
            )),
        );
        tree.push_child(
            mask,
            rect_picture(Rect::from_xywh(0.0, 0.0, 60.0, 60.0), Color::RED),
        );
    };
    // Name, the layers the row adds under the root, the samples it must read.
    type Row<'a> = (
        &'static str,
        &'a dyn Fn(&mut StampedTree, flui_layer::LayerId),
        &'static [((u32, u32), [u8; 4])],
    );
    let rows: [Row<'_>; 4] = [
        (
            "half-opaque Src opacity layer",
            &src_opacity,
            &[((44, 44), [128, 0, 0, 128]), ((100, 100), [0, 0, 0, 0])],
        ),
        (
            "opaque DstOver opacity layer",
            &dst_over_opacity,
            &[((44, 44), GREEN), ((100, 100), GREEN)],
        ),
        (
            "Modulate shader mask under a clip",
            &clipped_mask,
            &[
                ((24, 24), RED),
                ((45, 45), GREEN),
                ((70, 70), GREEN),
                ((10, 10), GREEN),
            ],
        ),
        (
            "shader mask under a clip inside an opacity layer",
            &mask_in_opacity,
            // Opaque white shader SrcOver replaces the red child, then the
            // enclosing group's 0.5 opacity blends white over green once.
            &[((30, 30), [128, 255, 128, 255]), ((70, 70), GREEN)],
        ),
    ];
    let mut failed = Vec::new();
    for (name, extra, samples) in rows {
        let drawn = full_frame_pixels(
            &renderer,
            &backdrop_scene(&root, &background, &green_background, extra),
        );
        for &((x, y), expected) in samples {
            let got = px(&drawn, x, y);
            if !near(got, expected, 2) {
                failed.push(format!(
                    "{name}: ({x}, {y}) is {got:?}, expected {expected:?}"
                ));
            }
        }
    }
    assert!(failed.is_empty(), "{failed:#?}");
}

/// A change in the halo of a subtree's blur under a shrinking transform
/// presents the same pixels as a full frame. The transform shrinks the
/// stated sigma with the content (ADR-0447 §5): the change lies past the
/// content's own edge, where the damage has to take in what the halo covers.
#[test]
fn a_change_in_a_shrunk_blurs_halo_matches_a_full_frame() {
    use flui_layer::ImageFilterLayer;

    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let (root, background, blurred, moving) = (
        ContentToken::mint(),
        ContentToken::mint(),
        ContentToken::mint(),
        ContentToken::mint(),
    );
    let build = |at: Offset<f64>| {
        backdrop_scene(&root, &background, &green_background, &|tree, root_id| {
            let boundary = tree.push_child(
                root_id,
                LayerNode::new(Layer::from(TransformLayer::at_rest(Matrix4::scaling(
                    0.25, 0.25, 1.0,
                ))))
                .with_boundary(id(4), blurred.clone()),
            );
            let filter = tree.push_child(
                boundary,
                Layer::from(ImageFilterLayer::new(ImageFilter::blur(FilterLength::new(
                    32.0,
                )))),
            );
            // Device rect (54, 48)-(70, 64).
            tree.push_child(
                filter,
                rect_picture(Rect::from_xywh(216.0, 192.0, 64.0, 64.0), Color::RED),
            );
            let mover = tree.push_child(
                root_id,
                LayerNode::new(Layer::from(OffsetLayer::new(at)))
                    .with_boundary(id(2), moving.clone()),
            );
            tree.push_child(
                mover,
                rect_picture(Rect::from_xywh(0.0, 0.0, 4.0, 4.0), Color::BLUE),
            );
        })
    };
    // Beside the blur, 8 to 12 px past its edge: inside the 33 px a kernel of
    // sigma 8 reaches on the device, where the filter states 32.
    let (before, after) = (
        build(Offset::new(78.0, 50.0)),
        build(Offset::new(78.0, 56.0)),
    );
    let full_before = full_frame_pixels(&renderer, &before);
    assert_ne!(
        px(&full_before, 77, 62),
        GREEN,
        "precondition: the halo reaches the change"
    );
    let (partial, full) = partial_and_full(&renderer, &before, &after);
    let stale = mismatches(&partial, &full, 2);
    assert!(stale.is_empty(), "stale pixels at {stale:?}");
}

/// An unchanged layer that composites over the whole viewport (an opacity
/// layer whose blend changes what a transparent source covers, a colour
/// filter or an image filter that paints transparent pixels, alone or inside
/// a composition) matches a full frame when an
/// unrelated boundary elsewhere changes. A partial frame cuts the layer's
/// composite by the damage and draws its child in full inside it, so the
/// retained pixels outside, which already hold its result, are not written
/// again, nor is a later sibling there wiped.
///
/// A shader mask, which composites an offscreen of its own, keeps its
/// composite inside the damage scissor the same way: a translucent one
/// composited past it blends a second time over retained pixels that
/// already hold its result.
#[test]
fn a_change_beside_a_viewport_compositing_layer_matches_a_full_frame() {
    use flui_layer::{
        ClipRectLayer, ColorFilterLayer, GroupComposite, ImageFilterLayer, OpacityLayer,
        ShaderMaskLayer,
    };
    use flui_painting::paint::{ColorAdjustment, ColorMatrix};
    use flui_painting::paint::{ColorFilter, Shader};

    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    // Identity plus an offset that turns transparent black into half-opaque
    // red.
    let mut offset = *ColorMatrix::identity().values();
    offset[4] = 1.0;
    offset[19] = 0.5;
    let offset = ColorMatrix::new(offset);
    let (root, background, card, later, moving) = (
        ContentToken::mint(),
        ContentToken::mint(),
        ContentToken::mint(),
        ContentToken::mint(),
        ContentToken::mint(),
    );
    let effects = [
        (
            "opacity Src",
            vec![Layer::from(OpacityLayer::group(
                GroupComposite::new(0.5, BlendMode::Src),
                Offset::ZERO,
            ))],
        ),
        (
            "opacity Clear",
            vec![Layer::from(OpacityLayer::group(
                GroupComposite::new(1.0, BlendMode::Clear),
                Offset::ZERO,
            ))],
        ),
        (
            "color filter SrcOver",
            vec![Layer::from(ColorFilterLayer::new(ColorFilter::Mode {
                color: Color::rgba(255, 0, 255, 128),
                blend_mode: BlendMode::SrcOver,
            }))],
        ),
        (
            "color filter Src",
            vec![Layer::from(ColorFilterLayer::new(ColorFilter::Mode {
                color: Color::rgba(255, 0, 255, 128),
                blend_mode: BlendMode::Src,
            }))],
        ),
        (
            "image filter matrix",
            vec![Layer::from(ImageFilterLayer::new(ImageFilter::matrix(
                offset,
            )))],
        ),
        (
            "image filter colour adjustment",
            vec![Layer::from(ImageFilterLayer::new(
                ImageFilter::ColorAdjust(ColorAdjustment::Matrix(offset)),
            ))],
        ),
        (
            "image filter composing a matrix",
            vec![Layer::from(ImageFilterLayer::new(ImageFilter::Compose(
                vec![
                    ImageFilter::blur(FilterLength::new(1.0)),
                    ImageFilter::Matrix(offset),
                ],
            )))],
        ),
        (
            "Modulate shader mask under a clip",
            vec![
                Layer::from(ClipRectLayer::hard_edge(Rect::from_xywh(
                    0.0, 0.0, 30.0, 30.0,
                ))),
                Layer::from(ShaderMaskLayer::new(
                    Shader::solid(Color::WHITE),
                    BlendMode::Modulate,
                    Rect::from_xywh(-20.0, -20.0, 60.0, 60.0),
                )),
            ],
        ),
        (
            "translucent SrcOver shader mask",
            vec![Layer::from(ShaderMaskLayer::new(
                Shader::solid(Color::rgba(255, 255, 255, 128)),
                BlendMode::SrcOver,
                Rect::from_xywh(0.0, 0.0, 30.0, 30.0),
            ))],
        ),
    ];
    let mut failed = Vec::new();
    for (name, chain) in effects {
        let build = |at: Offset<f64>| {
            backdrop_scene(&root, &background, &green_background, &|tree, root_id| {
                let boundary = tree.push_child(
                    root_id,
                    LayerNode::new(Layer::from(OffsetLayer::new(Offset::new(40.0, 40.0))))
                        .with_boundary(id(2), card.clone()),
                );
                let layer = chain.iter().fold(boundary, |parent, effect| {
                    tree.push_child(parent, effect.clone())
                });
                tree.push_child(
                    layer,
                    rect_picture(Rect::from_xywh(0.0, 0.0, 16.0, 16.0), Color::RED),
                );
                let after = tree.push_child(
                    root_id,
                    LayerNode::new(Layer::from(OffsetLayer::new(Offset::new(90.0, 90.0))))
                        .with_boundary(id(5), later.clone()),
                );
                tree.push_child(
                    after,
                    rect_picture(Rect::from_xywh(0.0, 0.0, 16.0, 16.0), Color::BLUE),
                );
                let mover = tree.push_child(
                    root_id,
                    LayerNode::new(Layer::from(OffsetLayer::new(at)))
                        .with_boundary(id(4), moving.clone()),
                );
                tree.push_child(
                    mover,
                    rect_picture(Rect::from_xywh(0.0, 0.0, 4.0, 4.0), Color::BLUE),
                );
            })
        };
        let (before, after) = (
            build(Offset::new(10.0, 100.0)),
            build(Offset::new(10.0, 104.0)),
        );
        let (partial, full) =
            damaged_and_full(&renderer, &before, &after, |plan| plan != FramePlan::Skip);
        let stale = mismatches(&partial, &full, 0);
        if !stale.is_empty() {
            failed.push(format!("{name}: stale pixels at {stale:?}"));
        }
    }
    // Force a genuine partial replay of unchanged translucent filtered content.
    // A full-frame fallback would hide loss of the damage prefix at save-layer.
    for (name, effect) in [
        (
            "partial standalone colour matrix",
            Layer::from(ColorFilterLayer::new(ColorFilter::Matrix(
                ColorMatrix::identity(),
            ))),
        ),
        (
            "partial standalone blur",
            Layer::from(ImageFilterLayer::new(ImageFilter::blur(FilterLength::new(
                1.0,
            )))),
        ),
    ] {
        let mut tree = LayerTree::new(Layer::from(TransformLayer::at_rest(Matrix4::IDENTITY)));
        let root_id = tree.root();
        let filtered = tree.push_child(root_id, effect);
        tree.push_child(
            filtered,
            rect_picture(
                Rect::from_xywh(0.0, 0.0, f64::from(SIDE), f64::from(SIDE)),
                Color::rgba(255, 0, 0, 128),
            ),
        );
        let scene = Scene::new(tree);
        let mut capture = renderer
            .retained_capture((SIDE, SIDE))
            .expect("capture target");
        capture.mark_full_repaint();
        capture
            .render_scene(&scene)
            .expect("initial filtered frame");
        // A direct first frame has not seeded the retained target yet.
        warm(&mut capture, &scene);
        let before = capture.read_rgba().expect("initial readback");
        capture.mark_dirty(Rect::from_xywh(8.0, 8.0, 8.0, 8.0));
        capture
            .render_scene(&scene)
            .expect("partial filtered frame");
        let plan = capture.last_plan();
        let partial = capture.read_rgba().expect("partial readback");
        let full = full_frame_pixels(&renderer, &scene);
        let stale = mismatches(&partial, &full, 2);
        // This interior sample is far from blur and damage edges. Reapplying
        // half-opaque red outside damage changes pink to approximately (255,63,63).
        if !matches!(plan, Some(FramePlan::RetainedPartial(_)))
            || !near(px(&before, 80, 80), [255, 127, 127, 255], 2)
            || !near(px(&partial, 80, 80), px(&before, 80, 80), 2)
            || !stale.is_empty()
        {
            failed.push(format!(
                "{name}: plan {plan:?}, outside before {:?}, after {:?}, stale {stale:?}",
                px(&before, 80, 80),
                px(&partial, 80, 80),
            ));
        }
    }
    assert!(failed.is_empty(), "{failed:#?}");
}

/// A partial frame resolves a clip's coverage only over the pixels its draws
/// can write, which its damage bounds. The clip is a full-window rounded
/// rectangle under 15 wider ones, which cut nothing of it: over the whole
/// 1024² window its mask is 1024² × 64 samples × 16 leaves, over the frame's
/// work limit, while over a 44 px corner of damage it is a few million.
///
/// Each row is one kind of draw that reads the mask. It repaints the damaged
/// corner of a green frame under the clip, and the corner must equal a full
/// frame of the same draw under one wider leaf in place of 15, whose coverage
/// is the same (ADR-0102 §3), while the pixels outside the damage keep the
/// green. A footprint cut short reads no coverage inside the damage, a
/// footprint left at the whole window is refused, and a draw that ignores its
/// scissor paints outside the damage. Under the one leaf alone a draw is cut
/// by its slot (ADR-0489), in a partial frame as in a full one.
#[test]
fn a_partial_frame_resolves_clip_coverage_only_inside_its_damage() {
    use flui_foundation::geometry::{Point, RRect};
    use flui_painting::paint::{Clip, ClipOp, FilterQuality, Image, Shader, TextureId, TileMode};

    const WIDE: u32 = 1024;
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let window = Rect::from_xywh(0.0, 0.0, f64::from(WIDE), f64::from(WIDE));
    let damage = Rect::from_ltrb(980.0, 980.0, 1024.0, 1024.0);
    let at = |pixels: &[u8], x: u32, y: u32| {
        let i = ((y * WIDE + x) * 4) as usize;
        [pixels[i], pixels[i + 1], pixels[i + 2], pixels[i + 3]]
    };
    let texture = TextureId::new(77);
    let corner = Rect::from_xywh(960.0, 960.0, 64.0, 64.0);
    let card = || {
        Path::from_rrect(RRect::from_rect_circular(
            Rect::from_xywh(940.0, 940.0, 60.0, 60.0),
            8.0,
        ))
    };
    let triangle = || {
        let mut triangle = Path::new();
        triangle.move_to(Point::new(950.0, 1024.0));
        triangle.line_to(Point::new(1024.0, 950.0));
        triangle.line_to(Point::new(1024.0, 1024.0));
        triangle.close();
        triangle
    };
    let gradient = |shader: Shader| Paint::fill(Color::WHITE).with_shader(shader);
    let linear = || {
        Shader::linear_gradient(
            Offset::new(960.0, 960.0),
            Offset::new(1024.0, 1024.0),
            [Color::RED, Color::BLUE],
            TileMode::Clamp,
        )
    };

    type Draw = Box<dyn Fn(&mut Canvas)>;
    let rows: Vec<(&str, Draw)> = vec![
        (
            "rect",
            Box::new(move |canvas: &mut Canvas| {
                canvas.draw_rect(window, &Paint::fill(Color::BLUE));
            }),
        ),
        (
            "circle",
            Box::new(|canvas: &mut Canvas| {
                canvas.draw_circle(Point::new(1000.0, 1000.0), 40.0, &Paint::fill(Color::BLUE));
            }),
        ),
        (
            "arc",
            Box::new(move |canvas: &mut Canvas| {
                canvas.draw_arc(corner, 0.0, 1.5, true, &Paint::fill(Color::BLUE));
            }),
        ),
        (
            "stroked path (tessellated in the segment)",
            Box::new(move |canvas: &mut Canvas| {
                canvas.draw_path(&triangle(), &Paint::stroke(Color::BLUE, 6.0));
            }),
        ),
        (
            "filled path (tessellated in the segment)",
            Box::new(move |canvas: &mut Canvas| {
                canvas.draw_path(&triangle(), &Paint::fill(Color::BLUE));
            }),
        ),
        (
            "linear gradient",
            Box::new(move |canvas: &mut Canvas| canvas.draw_rect(window, &gradient(linear()))),
        ),
        (
            "radial gradient",
            Box::new(move |canvas: &mut Canvas| {
                let shader = Shader::radial_gradient(
                    Offset::new(1000.0, 1000.0),
                    40.0,
                    [Color::RED, Color::BLUE],
                    TileMode::Clamp,
                    None,
                    None,
                );
                canvas.draw_rect(window, &gradient(shader));
            }),
        ),
        (
            "sweep gradient",
            Box::new(move |canvas: &mut Canvas| {
                let shader = Shader::sweep_gradient(
                    Offset::new(1000.0, 1000.0),
                    [Color::RED, Color::BLUE],
                    TileMode::Clamp,
                    0.0,
                    std::f64::consts::TAU,
                );
                canvas.draw_rect(window, &gradient(shader));
            }),
        ),
        (
            "linear gradient added (the portable coverage route)",
            Box::new(move |canvas: &mut Canvas| {
                // Added onto the white clear it would saturate to white.
                canvas.draw_rect(window, &Paint::fill(Color::BLACK));
                canvas.draw_rect(window, &gradient(linear()).with_blend_mode(BlendMode::Plus));
            }),
        ),
        (
            "text",
            Box::new(|canvas: &mut Canvas| {
                let mut painter = TextPainter::new()
                    .with_text(
                        TextSpan::new("Wg").with_style(
                            TextStyle::new()
                                .with_font_size(24.0)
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
                painter.paint(canvas, Offset::new(978.0, 984.0));
            }),
        ),
        (
            "decoded image",
            Box::new(move |canvas: &mut Canvas| {
                let image = Image::from_rgba8(2, 2, [RED, BLUE, BLUE, RED].concat());
                canvas.draw_image(image, corner, None);
            }),
        ),
        (
            "external image",
            Box::new(move |canvas: &mut Canvas| {
                canvas.draw_texture(texture, corner, None, FilterQuality::None, 1.0);
            }),
        ),
        (
            "analytic shadow",
            Box::new(move |canvas: &mut Canvas| {
                let shape = card();
                assert!(shape.rrect_hint().is_some(), "precondition: analytic path");
                canvas.draw_shadow(&shape, Color::BLACK, 8.0);
            }),
        ),
        (
            "one clip read from two segments",
            Box::new(move |canvas: &mut Canvas| {
                canvas.draw_shadow(&card(), Color::BLACK, 8.0);
                let group = Rect::from_xywh(990.0, 990.0, 20.0, 20.0);
                canvas.save_layer_alpha(Some(group), 128);
                canvas.draw_rect(group, &Paint::fill(Color::RED));
                canvas.restore();
                canvas.draw_rect(window, &Paint::fill(Color::rgba(0, 0, 255, 100)));
            }),
        ),
    ];

    let root = ContentToken::mint();
    let clipped = |leaves: usize, draw: &Draw| {
        let paint = |canvas: &mut Canvas| {
            let rounded = |canvas: &mut Canvas, past: f64| {
                let rrect = RRect::from_rect_circular(window.inflate(past, past), 32.0);
                canvas.clip_rrect_with(rrect, ClipOp::Intersect, Clip::AntiAlias);
            };
            for wider in 1..leaves {
                rounded(canvas, 40.0 + wider as f64);
            }
            rounded(canvas, 0.0);
            draw(canvas);
        };
        scene(
            &root,
            &[Boundary {
                id: 2,
                token: &ContentToken::mint(),
                at: Offset::ZERO,
                paint: &paint,
            }],
            None,
        )
    };
    let background = |canvas: &mut Canvas| {
        canvas.draw_rect(window, &Paint::fill(Color::GREEN));
    };
    let green = scene(
        &root,
        &[Boundary {
            id: 2,
            token: &ContentToken::mint(),
            at: Offset::ZERO,
            paint: &background,
        }],
        None,
    );
    let covered = flui_foundation::geometry::cover(damage);
    let inside = |x: u32, y: u32| {
        f64::from(x) >= covered.left()
            && f64::from(x) < covered.right()
            && f64::from(y) >= covered.top()
            && f64::from(y) < covered.bottom()
    };

    let mut failures = Vec::new();
    for (row, draw) in &rows {
        for (leaves, reference_leaves) in [(16, 2), (1, 1)] {
            let row = format!("{row}, {leaves} leaves");
            let mut partial = renderer
                .retained_capture((WIDE, WIDE))
                .expect("capture target");
            partial.set_solid_texture(texture, RED);
            partial.mark_full_repaint();
            partial.render_scene(&green).expect("the green frame");
            warm(&mut partial, &green);
            partial.mark_dirty(damage);
            if let Err(error) = partial.render_scene(&clipped(leaves, draw)) {
                failures.push(format!("{row}: the partial frame is refused: {error}"));
                continue;
            }
            if !matches!(partial.last_plan(), Some(FramePlan::RetainedPartial(_))) {
                failures.push(format!("{row}: plan {:?}", partial.last_plan()));
                continue;
            }
            let pixels = partial.read_rgba().expect("readback");

            let mut full = renderer
                .retained_capture((WIDE, WIDE))
                .expect("capture target");
            full.set_solid_texture(texture, RED);
            full.mark_full_repaint();
            full.render_scene(&clipped(reference_leaves, draw))
                .expect("two leaves over the whole window are admitted");
            let reference = full.read_rgba().expect("readback");

            let differing: Vec<_> = (0..WIDE)
                .flat_map(|y| (0..WIDE).map(move |x| (x, y)))
                .filter(|&(x, y)| inside(x, y))
                .filter_map(|(x, y)| {
                    let (p, f) = (at(&pixels, x, y), at(&reference, x, y));
                    (!near(p, f, 2)).then_some((x, y, p, f))
                })
                .take(4)
                .collect();
            if !differing.is_empty() {
                failures.push(format!(
                    "{row}: inside the damage (x, y, partial, full): {differing:?}"
                ));
            }
            // The window's corner pixel lies outside the rounded clip: the clear.
            let painted = (0..WIDE)
                .flat_map(|y| (0..WIDE).map(move |x| (x, y)))
                .filter(|&(x, y)| inside(x, y))
                .any(|(x, y)| at(&reference, x, y) != at(&reference, 1023, 1023));
            if !painted {
                failures.push(format!("{row}: precondition: the draw reaches the damage"));
            }
            for (x, y) in [(979, 1000), (1000, 979), (512, 512)] {
                if at(&pixels, x, y) != GREEN {
                    failures.push(format!(
                        "{row}: ({x}, {y}) outside the damage is {:?}",
                        at(&pixels, x, y)
                    ));
                }
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
