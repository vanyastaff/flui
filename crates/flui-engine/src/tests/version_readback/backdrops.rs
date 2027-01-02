//! Chunks that read what stands under them: backdrop filters and destination-reading modes,
//! alone, grouped and clipped, in whole and partial frames.

use super::*;

/// A version's region of two distant boxes is redrawn box by box, and a
/// filter in the gap between them, which neither box's damage meets and
/// whose backdrop did not change, is left as the last frame drew it: the
/// frame draws as a full one, and its two passes redraw only the boxes. The
/// region's bounding box would redraw the gap, cutting the filter there.
#[test]
fn a_backdrop_effect_in_the_gap_between_a_regions_rects_is_left_alone() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let mut partial = renderer.retained_capture((SIDE, SIDE)).expect("capture");
    partial.pin_region_shape(Some(RegionShape::Rects));
    let mut owner = SceneOwner::new();
    let boxes: [SceneNodeId; 2] = {
        let mut writer = owner.writer();
        let boxes = std::array::from_fn(|_| writer.mint_node());
        gap_reader(&mut writer, boxes, Color::RED, true);
        boxes
    };
    owner.apply(SURFACE).expect("the scene applies");
    apply(
        &mut partial,
        DamageRegion::Full(flui_layer::FullReason::FirstFrame),
    );
    partial
        .render_scene(&Scene::from_version(owner.current().clone()))
        .expect("the first frame renders");
    partial.mark_dirty(Rect::from_ltrb(0.0, 0.0, 1.0, 1.0));
    partial
        .render_scene(&Scene::from_version(owner.current().clone()))
        .expect("the warm-up renders");
    let retained = partial.read_retained_rgba().expect("readback");

    gap_reader(&mut owner.writer(), boxes, Color::WHITE, false);
    owner.apply(SURFACE).expect("a recolour applies");
    let damage = owner.patch_damage();
    let DamageRegion::Region(region) = damage else {
        panic!("a recolour damages a region: {damage:?}");
    };
    assert_eq!(region.rects().len(), 2, "one rect per box: {region:?}");
    apply(&mut partial, damage);
    partial
        .render_scene(&Scene::from_version(owner.current().clone()))
        .expect("the region frame renders");
    assert_eq!(
        partial.last_plan(),
        Some(FramePlan::RetainedPartial(region)),
        "the closure adds nothing, and the region is redrawn rect by rect"
    );
    assert_eq!(partial.counters().region_passes, 2, "one pass per box");
    // The filter's gap, and every other pixel outside the boxes' rects,
    // holds the bytes the frame started from.
    let now = partial.read_retained_rgba().expect("readback");
    let inside = |x: u32, y: u32| {
        region
            .rects()
            .iter()
            .any(|r| (r.left()..r.right()).contains(&x) && (r.top()..r.bottom()).contains(&y))
    };
    let rewritten = (0..SIDE)
        .flat_map(|y| (0..SIDE).map(move |x| (x, y)))
        .filter(|&(x, y)| !inside(x, y) && px(&retained, x, y) != px(&now, x, y))
        .count();
    assert_eq!(rewritten, 0, "pixels outside the rects were rewritten");
    let mut full = renderer.retained_capture((SIDE, SIDE)).expect("capture");
    apply(
        &mut full,
        DamageRegion::Full(flui_layer::FullReason::FirstFrame),
    );
    full.render_scene(&Scene::from_version(owner.current().clone()))
        .expect("the full frame renders");
    let (pixels, oracle) = (
        partial.read_rgba().expect("readback"),
        full.read_rgba().expect("readback"),
    );
    let stale = (0..SIDE)
        .flat_map(|y| (0..SIDE).map(move |x| (x, y)))
        .filter(|&(x, y)| {
            px(&pixels, x, y)
                .iter()
                .zip(px(&oracle, x, y))
                .any(|(&a, b)| a.abs_diff(b) > 2)
        })
        .count();
    assert_eq!(
        stale, 0,
        "pixels the region frame drew unlike the full frame"
    );
}

/// Where `grouped_readers` puts the group's first member.
#[derive(Clone, Copy, PartialEq, Eq)]
enum FirstMember {
    /// An effect of the root.
    InRoot,
    /// The effect of its own child node.
    Alone,
    /// Its own child, under a clip that leaves it nothing to write.
    Clipped,
    /// Its own child, and the second member, in a save layer under a clip
    /// that leaves the first nothing to show.
    ClippedThroughLayer,
}

/// A retained root holding a box (`nodes[0]`), then a backdrop group's two
/// members with a white square painted between them. The first member is an
/// effect of the root or, as `placed` says, of its own child `nodes[1]`,
/// there under a clip that hides it, or with the second member in a save
/// layer whose clip hides the first. Without `root_too` only the box's content is published, in `color`.
fn grouped_readers(
    writer: &mut SceneWriter<'_>,
    nodes: [SceneNodeId; 2],
    color: Color,
    group: &flui_layer::BackdropGroupKey,
    placed: FirstMember,
    root_too: bool,
) {
    use flui_layer::{BackdropFilterLayer, EffectLayer};
    use flui_painting::paint::{BlendMode, FilterLength, ImageFilter};

    let picture = |writer: &mut SceneWriter<'_>, id: usize, paint: &dyn Fn(&mut Canvas)| {
        let mut canvas = Canvas::new();
        paint(&mut canvas);
        Arc::new(Chunk::new(
            RenderId::new(id),
            0,
            writer.next_content_version().expect("a content version"),
            canvas.finish(),
        ))
    };
    let mut boxed = BoundaryContent::builder();
    boxed.chunk(picture(writer, 2, &|canvas| {
        canvas.draw_rect(Rect::from_xywh(0.0, 0.0, 24.0, 24.0), &Paint::fill(color));
    }));
    writer.push(SceneOp::Publish {
        node: nodes[0],
        content: Arc::new(boxed.finish()),
    });
    if !root_too {
        return;
    }
    writer.push(SceneOp::Place {
        node: nodes[0],
        placement: Placement::try_new(Offset::new(100.0, 4.0)).expect("a finite offset"),
    });
    let member = |bounds: Rect<f64>| {
        EffectLayer::from(
            BackdropFilterLayer::new(
                ImageFilter::blur(FilterLength::new(3.0)),
                BlendMode::SrcOver,
                bounds,
            )
            .with_group(Some(group.clone())),
        )
    };
    let first = member(Rect::from_ltrb(8.0, 8.0, 24.0, 24.0));
    let mut content = BoundaryContent::builder();
    content.chunk(picture(writer, 20, &|canvas| {
        canvas.draw_rect(
            Rect::from_xywh(0.0, 0.0, f64::from(SIDE), f64::from(SIDE)),
            &Paint::fill(Color::GREEN),
        );
        for x in (0..SIDE).step_by(8) {
            canvas.draw_rect(
                Rect::from_xywh(f64::from(x), 0.0, 4.0, f64::from(SIDE)),
                &Paint::fill(Color::BLUE),
            );
        }
    }));
    content.slot(nodes[0]);
    if placed == FirstMember::ClippedThroughLayer {
        // A save layer under a clip that shows the second member alone: the
        // first draws into the layer, whose composite the clip cuts.
        content.push_effect(
            EffectLayer::from(flui_layer::ClipRectLayer::new(
                Rect::from_ltrb(90.0, 0.0, 128.0, 40.0),
                flui_painting::paint::Clip::AntiAliasWithSaveLayer,
            )),
            RenderId::new(5),
            0,
        );
    }
    if placed == FirstMember::InRoot {
        content.push_effect(first, RenderId::new(21), 0);
        content.pop_effect();
    } else {
        let mut alone = BoundaryContent::builder();
        alone.push_effect(first, RenderId::new(3), 0);
        alone.pop_effect();
        writer.push(SceneOp::Publish {
            node: nodes[1],
            content: Arc::new(alone.finish()),
        });
        writer.push(SceneOp::Place {
            node: nodes[1],
            placement: Placement::try_new(Offset::ZERO).expect("a finite offset"),
        });
        if placed == FirstMember::Clipped {
            // Over none of the member's pixels.
            content.push_effect(
                EffectLayer::from(flui_layer::ClipRectLayer::new(
                    Rect::from_ltrb(60.0, 8.0, 70.0, 24.0),
                    flui_painting::paint::Clip::HardEdge,
                )),
                RenderId::new(4),
                0,
            );
            content.slot(nodes[1]);
            content.pop_effect();
        } else {
            content.slot(nodes[1]);
        }
    }
    // Painted after the group's capture: the second member must not see it.
    content.chunk(picture(writer, 22, &|canvas| {
        canvas.draw_rect(
            Rect::from_xywh(106.0, 10.0, 12.0, 12.0),
            &Paint::fill(Color::WHITE),
        );
    }));
    content.push_effect(
        member(Rect::from_ltrb(104.0, 8.0, 120.0, 24.0)),
        RenderId::new(23),
        0,
    );
    content.pop_effect();
    if placed == FirstMember::ClippedThroughLayer {
        content.pop_effect();
    }
    writer.push(SceneOp::Publish {
        node: writer.current().root(),
        content: Arc::new(content.finish()),
    });
}

/// A version's backdrop group reads the backdrop as it stood at its first
/// member, in a partial frame as in a full one: damage that meets only the
/// second member still replays the first, which captures, so the second
/// does not blur the square painted between them. Each row puts the first
/// member somewhere the damage does not reach; the last plans one pass per
/// rect, with a second rect far from the group.
#[test]
fn a_backdrop_group_outside_the_damage_still_captures_at_its_first_member() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    // (case, where the first member is, a second rect far from the group)
    for (case, placed, far_rect) in [
        ("first member in the root", FirstMember::InRoot, false),
        ("first member in its own node", FirstMember::Alone, false),
        ("one pass per rect", FirstMember::Alone, true),
        // It writes nothing, in a full frame as in a partial one.
        ("first member hidden by a clip", FirstMember::Clipped, false),
        (
            "first member hidden by a clip over a save layer",
            FirstMember::ClippedThroughLayer,
            false,
        ),
    ] {
        let group = flui_layer::BackdropGroupKey::new();
        let mut partial = renderer.retained_capture((SIDE, SIDE)).expect("capture");
        partial.pin_region_shape(Some(RegionShape::Rects));
        let mut owner = SceneOwner::new();
        let nodes: [SceneNodeId; 2] = {
            let mut writer = owner.writer();
            let nodes = std::array::from_fn(|_| writer.mint_node());
            grouped_readers(&mut writer, nodes, Color::RED, &group, placed, true);
            nodes
        };
        owner.apply(SURFACE).expect("the scene applies");
        apply(
            &mut partial,
            DamageRegion::Full(flui_layer::FullReason::FirstFrame),
        );
        partial
            .render_scene(&Scene::from_version(owner.current().clone()))
            .expect("the first frame renders");
        partial.mark_dirty(Rect::from_ltrb(0.0, 0.0, 1.0, 1.0));
        partial
            .render_scene(&Scene::from_version(owner.current().clone()))
            .expect("the warm-up renders");

        grouped_readers(
            &mut owner.writer(),
            nodes,
            Color::BLUE,
            &group,
            placed,
            false,
        );
        owner.apply(SURFACE).expect("a recolour applies");
        apply(&mut partial, owner.patch_damage());
        if far_rect {
            // A second rect far from the group.
            partial.mark_dirty(Rect::from_xywh(50.0, 100.0, 10.0, 10.0));
        }
        partial
            .render_scene(&Scene::from_version(owner.current().clone()))
            .expect("the partial frame renders");
        assert!(
            matches!(partial.last_plan(), Some(FramePlan::RetainedPartial(_))),
            "{case}: the frame is partial: {:?}",
            partial.last_plan()
        );
        if far_rect {
            // The group's members share one rect, the far one has its own.
            assert_eq!(partial.counters().region_passes, 2, "{case}: two passes");
        }
        let mut full = renderer.retained_capture((SIDE, SIDE)).expect("capture");
        apply(
            &mut full,
            DamageRegion::Full(flui_layer::FullReason::FirstFrame),
        );
        full.render_scene(&Scene::from_version(owner.current().clone()))
            .expect("the full frame renders");
        let (pixels, oracle) = (
            partial.read_rgba().expect("readback"),
            full.read_rgba().expect("readback"),
        );
        // Hidden, the first member does not capture: the second reads the square.
        assert_eq!(
            px(&oracle, 112, 16)[0] < 200,
            !matches!(
                placed,
                FirstMember::Clipped | FirstMember::ClippedThroughLayer
            ),
            "{case}: precondition: the second member blurs the backdrop as it stood at the capture"
        );
        let stale = (0..SIDE)
            .flat_map(|y| (0..SIDE).map(move |x| (x, y)))
            .filter(|&(x, y)| {
                px(&pixels, x, y)
                    .iter()
                    .zip(px(&oracle, x, y))
                    .any(|(&a, b)| a.abs_diff(b) > 2)
            })
            .count();
        assert_eq!(
            stale, 0,
            "{case}: pixels the partial frame drew unlike the full frame"
        );
    }
}

/// The layers that `clipped_reader` puts around its content.
#[derive(Clone, Copy, Debug)]
enum LayerClip {
    /// A clip that opens its own layer and cuts that layer's composite.
    SaveLayer,
    /// A hard clip over an opacity layer, which takes the clip to its
    /// composite.
    HardOverOpacity,
    /// A save-layer clip over an image filter's layer: the clip shows what
    /// the filter draws from the input it requires, a little past the clip.
    SaveLayerOverImageFilter,
    /// No clip: a layer that changes nothing, an image filter composing no
    /// filter, which isolates nothing in any frame.
    Unchanging,
}

/// A retained root over stripes, then, under `clip` (x `left`..128), a red
/// box (x 70..`right`) left of the clip (`nodes[0]`), a box at (100, 4) in `color`
/// (`nodes[1]`) and a blur reading the clip's left edge. Without
/// `root_too` only the second box's content is published.
fn clipped_reader(
    writer: &mut SceneWriter<'_>,
    nodes: [SceneNodeId; 2],
    color: Color,
    clip: LayerClip,
    [left, right]: [f64; 2],
    root_too: bool,
) {
    use flui_layer::{
        BackdropFilterLayer, ClipRectLayer, EffectLayer, ImageFilterLayer, OpacityLayer,
    };
    use flui_painting::paint::{BlendMode, Clip, FilterLength, ImageFilter};

    let picture = |writer: &mut SceneWriter<'_>, id: usize, paint: &dyn Fn(&mut Canvas)| {
        let mut canvas = Canvas::new();
        paint(&mut canvas);
        Arc::new(Chunk::new(
            RenderId::new(id),
            0,
            writer.next_content_version().expect("a content version"),
            canvas.finish(),
        ))
    };
    let mut boxed = BoundaryContent::builder();
    boxed.chunk(picture(writer, 2, &|canvas| {
        canvas.draw_rect(Rect::from_xywh(0.0, 0.0, 24.0, 24.0), &Paint::fill(color));
    }));
    writer.push(SceneOp::Publish {
        node: nodes[1],
        content: Arc::new(boxed.finish()),
    });
    if !root_too {
        return;
    }
    let mut boxed_left = BoundaryContent::builder();
    boxed_left.chunk(picture(writer, 3, &|canvas| {
        canvas.draw_rect(
            Rect::from_ltrb(70.0, 4.0, right, 28.0),
            &Paint::fill(Color::RED),
        );
    }));
    writer.push(SceneOp::Publish {
        node: nodes[0],
        content: Arc::new(boxed_left.finish()),
    });
    for (node, at) in [
        (nodes[0], Offset::ZERO),
        (nodes[1], Offset::new(100.0, 4.0)),
    ] {
        writer.push(SceneOp::Place {
            node,
            placement: Placement::try_new(at).expect("a finite offset"),
        });
    }
    let mut content = BoundaryContent::builder();
    content.chunk(picture(writer, 20, &|canvas| {
        canvas.draw_rect(
            Rect::from_xywh(0.0, 0.0, f64::from(SIDE), f64::from(SIDE)),
            &Paint::fill(Color::GREEN),
        );
        for x in (0..SIDE).step_by(8) {
            canvas.draw_rect(
                Rect::from_xywh(f64::from(x), 0.0, 4.0, f64::from(SIDE)),
                &Paint::fill(Color::BLUE),
            );
        }
    }));
    let window = Rect::from_ltrb(left, 0.0, 128.0, 40.0);
    let layers = match clip {
        LayerClip::SaveLayer => vec![EffectLayer::from(ClipRectLayer::new(
            window,
            Clip::AntiAliasWithSaveLayer,
        ))],
        LayerClip::HardOverOpacity => vec![
            EffectLayer::from(ClipRectLayer::new(window, Clip::HardEdge)),
            EffectLayer::from(OpacityLayer::new(0.5)),
        ],
        LayerClip::Unchanging => vec![EffectLayer::from(ImageFilterLayer::new(
            ImageFilter::Compose(Vec::new()),
        ))],
        LayerClip::SaveLayerOverImageFilter => vec![
            EffectLayer::from(ClipRectLayer::new(window, Clip::AntiAliasWithSaveLayer)),
            EffectLayer::from(ImageFilterLayer::new(ImageFilter::blur(FilterLength::new(
                1.0,
            )))),
        ],
    };
    let depth = layers.len();
    for (index, layer) in layers.into_iter().enumerate() {
        content.push_effect(layer, RenderId::new(4 + index), 0);
    }
    content.slot(nodes[0]);
    content.slot(nodes[1]);
    content.push_effect(
        EffectLayer::from(BackdropFilterLayer::new(
            ImageFilter::blur(FilterLength::new(3.0)),
            BlendMode::SrcOver,
            Rect::from_ltrb(90.0, 8.0, 110.0, 24.0),
        )),
        RenderId::new(23),
        0,
    );
    content.pop_effect();
    for _ in 0..depth {
        content.pop_effect();
    }
    writer.push(SceneOp::Publish {
        node: writer.current().root(),
        content: Arc::new(content.finish()),
    });
}

/// A backdrop filter inside a layer whose composite a clip cuts reads only
/// what the clip shows. The layer's children draw into it unclipped, but a
/// partial frame skips a node the clip hides, so a filter that read past
/// the clip would blur the hidden box in a full frame and not in a partial
/// one. At a fractional edge the box ends where the clip starts, inside the
/// pixel the clip's edge covers in part, which shows it. A layer that
/// changes nothing isolates no backdrop, in a partial frame as in a full one:
/// its children keep the damage scissor rather than give it to a composite.
#[test]
fn a_backdrop_filter_in_a_clipped_layer_reads_only_inside_the_clip() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    // (clip, [clip's left edge, the hidden box's right edge])
    for (clip, edges) in [
        (LayerClip::SaveLayer, [90.0, 86.0]),
        (LayerClip::HardOverOpacity, [90.0, 86.0]),
        (LayerClip::SaveLayerOverImageFilter, [90.0, 86.0]),
        (LayerClip::SaveLayer, [89.6, 89.6]),
        (LayerClip::HardOverOpacity, [89.4, 89.4]),
        (LayerClip::Unchanging, [90.0, 86.0]),
    ] {
        let mut partial = renderer.retained_capture((SIDE, SIDE)).expect("capture");
        let mut owner = SceneOwner::new();
        let nodes: [SceneNodeId; 2] = {
            let mut writer = owner.writer();
            let nodes = std::array::from_fn(|_| writer.mint_node());
            clipped_reader(&mut writer, nodes, Color::WHITE, clip, edges, true);
            nodes
        };
        owner.apply(SURFACE).expect("the scene applies");
        apply(
            &mut partial,
            DamageRegion::Full(flui_layer::FullReason::FirstFrame),
        );
        partial
            .render_scene(&Scene::from_version(owner.current().clone()))
            .expect("the first frame renders");
        partial.mark_dirty(Rect::from_ltrb(0.0, 0.0, 1.0, 1.0));
        partial
            .render_scene(&Scene::from_version(owner.current().clone()))
            .expect("the warm-up renders");

        clipped_reader(&mut owner.writer(), nodes, Color::BLUE, clip, edges, false);
        owner.apply(SURFACE).expect("a recolour applies");
        apply(&mut partial, owner.patch_damage());
        partial
            .render_scene(&Scene::from_version(owner.current().clone()))
            .expect("the partial frame renders");
        assert!(
            matches!(partial.last_plan(), Some(FramePlan::RetainedPartial(_))),
            "{clip:?} at {edges:?}: the frame is partial: {:?}",
            partial.last_plan()
        );
        let mut full = renderer.retained_capture((SIDE, SIDE)).expect("capture");
        apply(
            &mut full,
            DamageRegion::Full(flui_layer::FullReason::FirstFrame),
        );
        full.render_scene(&Scene::from_version(owner.current().clone()))
            .expect("the full frame renders");
        let (pixels, oracle) = (
            partial.read_rgba().expect("readback"),
            full.read_rgba().expect("readback"),
        );
        let stale = (0..SIDE)
            .flat_map(|y| (0..SIDE).map(move |x| (x, y)))
            .filter(|&(x, y)| {
                px(&pixels, x, y)
                    .iter()
                    .zip(px(&oracle, x, y))
                    .any(|(&a, b)| a.abs_diff(b) > 2)
            })
            .count();
        assert_eq!(
            stale, 0,
            "{clip:?} at {edges:?}: pixels the partial frame drew unlike the full frame"
        );
    }
}

/// Publishes `holder`, whose own content clips a box ending at `right` with
/// an anti-aliased clip from 89.4, filled with `color`, and slots it in the
/// root at the origin when `root_too`.
fn content_clipped_box(
    writer: &mut SceneWriter<'_>,
    holder: SceneNodeId,
    color: Color,
    right: f64,
    root_too: bool,
) {
    use flui_layer::{ClipRectLayer, EffectLayer};
    use flui_painting::paint::Clip;

    let mut canvas = Canvas::new();
    canvas.draw_rect(Rect::from_ltrb(70.0, 4.0, right, 28.0), &Paint::fill(color));
    let mut content = BoundaryContent::builder();
    content.push_effect(
        EffectLayer::from(ClipRectLayer::new(
            Rect::from_ltrb(89.4, 0.0, 128.0, 40.0),
            Clip::AntiAlias,
        )),
        RenderId::new(1),
        0,
    );
    content.chunk(Arc::new(Chunk::new(
        RenderId::new(2),
        0,
        writer.next_content_version().expect("a content version"),
        canvas.finish(),
    )));
    content.pop_effect();
    writer.push(SceneOp::Publish {
        node: holder,
        content: Arc::new(content.finish()),
    });
    if !root_too {
        return;
    }
    writer.push(SceneOp::Place {
        node: holder,
        placement: Placement::try_new(Offset::ZERO).expect("a finite offset"),
    });
    let mut top = BoundaryContent::builder();
    top.slot(holder);
    let root = writer.current().root();
    writer.push(SceneOp::Publish {
        node: root,
        content: Arc::new(top.finish()),
    });
}

/// A box that a clip in its node's own content cuts away but for the pixel
/// the clip's fitted edge at 89 keeps (ADR-0425 §1): a partial frame repaints
/// that pixel as a full frame does.
#[test]
fn a_box_a_content_clip_shows_in_one_pixel_repaints_in_a_partial_frame() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    for right in [89.5, 89.9] {
        let mut partial = renderer.retained_capture((SIDE, SIDE)).expect("capture");
        let mut owner = SceneOwner::new();
        let holder = {
            let mut writer = owner.writer();
            let holder = writer.mint_node();
            content_clipped_box(&mut writer, holder, Color::RED, right, true);
            holder
        };
        owner.apply(SURFACE).expect("the scene applies");
        apply(
            &mut partial,
            DamageRegion::Full(flui_layer::FullReason::FirstFrame),
        );
        partial
            .render_scene(&Scene::from_version(owner.current().clone()))
            .expect("the first frame renders");
        partial.mark_dirty(Rect::from_ltrb(0.0, 0.0, 1.0, 1.0));
        partial
            .render_scene(&Scene::from_version(owner.current().clone()))
            .expect("the warm-up renders");

        content_clipped_box(&mut owner.writer(), holder, Color::BLUE, right, false);
        owner.apply(SURFACE).expect("a recolour applies");
        apply(&mut partial, owner.patch_damage());
        partial
            .render_scene(&Scene::from_version(owner.current().clone()))
            .expect("the partial frame renders");
        assert!(
            matches!(partial.last_plan(), Some(FramePlan::RetainedPartial(_))),
            "box to {right}: the frame is partial: {:?}",
            partial.last_plan()
        );
        let mut full = renderer.retained_capture((SIDE, SIDE)).expect("capture");
        apply(
            &mut full,
            DamageRegion::Full(flui_layer::FullReason::FirstFrame),
        );
        full.render_scene(&Scene::from_version(owner.current().clone()))
            .expect("the full frame renders");
        let (pixels, oracle) = (
            partial.read_rgba().expect("readback"),
            full.read_rgba().expect("readback"),
        );
        assert_ne!(
            px(&oracle, 89, 16),
            px(&oracle, 120, 16),
            "box to {right}: the clip's edge pixel shows the box"
        );
        let stale = (0..SIDE)
            .flat_map(|y| (0..SIDE).map(move |x| (x, y)))
            .filter(|&(x, y)| {
                px(&pixels, x, y)
                    .iter()
                    .zip(px(&oracle, x, y))
                    .any(|(&a, b)| a.abs_diff(b) > 2)
            })
            .count();
        assert_eq!(
            stale, 0,
            "box to {right}: pixels the partial frame drew unlike the full frame"
        );
    }
}

/// One full frame of stripes and bars in save layers nested under `clips` (each an
/// x range), under an image filter's blur of `spread` when there is one,
/// with a blur backdrop over `backdrop` after them.
fn clipped_stripes(
    renderer: &crate::headless::HeadlessRenderer,
    clips: &[(f64, f64)],
    spread: Option<f64>,
    backdrop: Option<Rect<f64>>,
) -> Vec<u8> {
    use flui_layer::{BackdropFilterLayer, ClipRectLayer, EffectLayer, ImageFilterLayer};
    use flui_painting::paint::{BlendMode, Clip, FilterLength, ImageFilter};

    let mut owner = SceneOwner::new();
    {
        let mut writer = owner.writer();
        let mut canvas = Canvas::new();
        for x in (60..SIDE).step_by(4) {
            let color = if x % 8 == 0 {
                Color::BLUE
            } else {
                Color::GREEN
            };
            canvas.draw_rect(
                Rect::from_xywh(f64::from(x), 0.0, 4.0, 40.0),
                &Paint::fill(color),
            );
        }
        // Black bars across, one over row 16, so a column also blurs along
        // its length.
        for y in [7.0, 15.0, 23.0, 31.0] {
            canvas.draw_rect(
                Rect::from_xywh(60.0, y, f64::from(SIDE) - 60.0, 2.0),
                &Paint::fill(Color::BLACK),
            );
        }
        let stripes = Arc::new(Chunk::new(
            RenderId::new(2),
            0,
            writer.next_content_version().expect("a content version"),
            canvas.finish(),
        ));
        let mut content = BoundaryContent::builder();
        for (index, &(left, right)) in clips.iter().enumerate() {
            content.push_effect(
                EffectLayer::from(ClipRectLayer::new(
                    Rect::from_ltrb(left, 0.0, right, 40.0),
                    Clip::AntiAliasWithSaveLayer,
                )),
                RenderId::new(10 + index),
                0,
            );
        }
        if let Some(sigma) = spread {
            content.push_effect(
                EffectLayer::from(ImageFilterLayer::new(ImageFilter::blur(FilterLength::new(
                    sigma,
                )))),
                RenderId::new(4),
                0,
            );
        }
        content.chunk(stripes);
        if let Some(bounds) = backdrop {
            content.push_effect(
                EffectLayer::from(BackdropFilterLayer::new(
                    ImageFilter::blur(FilterLength::new(3.0)),
                    BlendMode::SrcOver,
                    bounds,
                )),
                RenderId::new(5),
                0,
            );
            content.pop_effect();
        }
        if spread.is_some() {
            content.pop_effect();
        }
        for _ in clips {
            content.pop_effect();
        }
        writer.push(SceneOp::Publish {
            node: writer.current().root(),
            content: Arc::new(content.finish()),
        });
    }
    owner.apply(SURFACE).expect("the scene applies");
    let mut full = renderer.retained_capture((SIDE, SIDE)).expect("capture");
    apply(
        &mut full,
        DamageRegion::Full(flui_layer::FullReason::FirstFrame),
    );
    full.render_scene(&Scene::from_version(owner.current().clone()))
        .expect("the frame renders");
    full.read_rgba().expect("readback")
}

/// Whether any pixel of row 16 between `columns` differs in the two frames.
fn row_differs(a: &[u8], b: &[u8], columns: std::ops::Range<u32>) -> bool {
    columns.into_iter().any(|x| {
        px(a, x, 16)
            .iter()
            .zip(px(b, x, 16))
            .any(|(&a, b)| a.abs_diff(b) > 2)
    })
}

/// A backdrop filter under an image filter's layer draws what the image
/// filter spreads into a clip over that layer, though the filter's own
/// output lies past the clip: the clip bounds the filter by the input the
/// image filter requires to draw what the clip shows, not by the clip.
#[test]
fn a_backdrop_filter_under_an_image_filter_draws_what_the_filter_spreads_into_the_clip() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    // Wholly left of the clip, inside what the blur draws it from.
    let backdrop = Rect::from_ltrb(84.0, 8.0, 90.0, 24.0);
    let with = clipped_stripes(&renderer, &[(90.0, 128.0)], Some(2.0), Some(backdrop));
    let without = clipped_stripes(&renderer, &[(90.0, 128.0)], Some(2.0), None);
    assert!(
        row_differs(&with, &without, 90..96),
        "the image filter spreads the backdrop filter's output into the clip"
    );
}

/// A backdrop filter in a clipped layer filters the pixel a clip's fitted
/// edge keeps (ADR-0425 §1), as it does the pixels the clip covers, and the
/// pixel two nested clips' fitted edges keep where their exact intersection
/// is a tenth of a pixel wide.
#[test]
fn a_backdrop_filter_filters_the_pixel_a_clip_edge_shows_in_part() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let backdrop = Some(Rect::from_ltrb(80.0, 8.0, 110.0, 24.0));
    // (case, the nested clips, the pixel their fitted edges keep)
    for (case, clips, edge) in [
        ("one clip", &[(90.4, 128.0)][..], 90),
        (
            "two clips sharing a pixel",
            &[(89.45, 128.0), (0.0, 89.55)][..],
            89,
        ),
    ] {
        let with = clipped_stripes(&renderer, clips, None, backdrop);
        let without = clipped_stripes(&renderer, clips, None, None);
        assert_ne!(
            px(&without, edge, 16),
            px(&without, 0, 16),
            "{case}: precondition: the clips show the pixel their fitted edges keep"
        );
        if clips.len() == 1 {
            assert!(
                row_differs(&with, &without, edge + 1..edge + 2),
                "{case}: precondition: the filter blurs the stripes the clip covers"
            );
        }
        assert!(
            row_differs(&with, &without, edge..edge + 1),
            "{case}: the filter blurs the pixel the clip's fitted edge keeps: {:?} {:?}",
            px(&with, edge, 16),
            px(&without, edge, 16)
        );
    }
}
