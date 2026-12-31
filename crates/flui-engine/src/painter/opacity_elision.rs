//! Offscreen pass elision for zero-alpha destination-preserving layers and
//! for `SrcOver` layers, plain or tinted in one colour, whose recorded
//! primitives are pairwise-disjoint and whole in the clip the layer is
//! composited under.

use flui_foundation::geometry::Rect;
use flui_layer::GroupComposite;
use flui_painting::paint::BlendMode;
use smallvec::SmallVec;

use crate::record::cache::outside_scissor;
use crate::record::clip_slot::ClipSlot;
use crate::record::command_ir::{
    DrawItem, DrawRun, DrawSegment, GroupClip, LayerFilter, LayerFilterChain, ScissorRect,
    ScissorRegion,
};
use crate::record::glyph_quad::GlyphQuad;
use crate::record::ink::{PixelBox, sdf_box_bounds};

fn items_recording_ok(items: &[DrawItem]) -> bool {
    items.iter().all(|item| match item {
        DrawItem::Segment(seg) => seg.recording_result().is_ok(),
        DrawItem::PathShadow(op) => op.record_error.is_none(),
        DrawItem::OpacityLayer(layer) => {
            layer.final_segment.recording_result().is_ok() && items_recording_ok(&layer.items)
        }
        DrawItem::Filter(op) => {
            op.input.recording_result().is_ok() && items_recording_ok(&op.items)
        }
        DrawItem::Backdrop(_) | DrawItem::Spatial(_) | DrawItem::PicturePart(_) => true,
    })
}

fn clamp_scissors(regions: &mut [ScissorRegion], parent: crate::pixel_space::RootRect) {
    for region in regions {
        region.scissor = Some(match region.scissor {
            Some(existing) => existing.intersection(parent),
            None => parent,
        });
    }
}

/// Composite parameters of an open layer evaluated for opacity elision.
#[derive(Clone, Copy)]
pub(super) struct OpacityGroup<'a> {
    pub(super) composite: GroupComposite,
    pub(super) filters: &'a LayerFilterChain,
    pub(super) composite_clip: Option<&'a GroupClip>,
    pub(super) offscreen_items: &'a [DrawItem],
    pub(super) composite_bounds: Rect<f64>,
    /// What the scissor in force or the edges of the target cut, in whole pixels: they cut the
    /// content spliced into the parent as they cut the layer.
    pub(super) clip_bounds: Rect<f64>,
    pub(super) parent_scissor: ScissorRect,
    /// What of its content can come to the target ([`LayerCompositor::reads`]). A letter outside shows
    /// nowhere: a chunk being captured records some in a margin that its replay leaves out
    /// (ADR-0562), and a group of letters and boxes is drawn by one route in both frames.
    ///
    /// [`LayerCompositor::reads`]: crate::record::compositor::LayerCompositor::reads
    pub(super) reads: ScissorRect,
}

/// The colour that `filters` give all that is drawn in place of its own: the source of one
/// [`BlendMode::SrcIn`], which keeps the alpha it covers.
fn tint_of(filters: &LayerFilterChain) -> Option<[f32; 4]> {
    match filters.as_slice() {
        &[
            LayerFilter::Mode {
                color,
                blend_mode: BlendMode::SrcIn,
            },
        ] => Some(color),
        _ => None,
    }
}

/// Draws the letters of `segment`, and of the segments among `items`, in the colour a tint is to give
/// them. A letter is weighed by the contrast of its own colour, so in a target it has the weight it
/// has without one, and the tint then changes nothing of its colour.
pub(super) fn weigh_letters_by_tint(
    segment: &mut DrawSegment,
    items: &mut [DrawItem],
    filters: &LayerFilterChain,
) {
    let Some([r, g, b, _]) = tint_of(filters) else {
        return;
    };
    segment.colour_letters([r, g, b]);
    colour_letters(items, [r, g, b]);
}

/// Gives the letters among `items` the colour `rgb`, those of a group that gives them none of its
/// own with them.
fn colour_letters(items: &mut [DrawItem], rgb: [f32; 3]) {
    for item in items {
        match item {
            DrawItem::Segment(segment) => segment.colour_letters(rgb),
            DrawItem::OpacityLayer(group) if group.filters.is_empty() => {
                colour_letters(&mut group.items, rgb);
                group.final_segment.colour_letters(rgb);
            }
            _ => {}
        }
    }
}

/// Where the ink of a group may lie for the group to be drawn without a target: all of it is shown
/// there, or cut the same without the group.
struct Room {
    /// The sides ink has to stay within, one at infinity where the frame cuts it anyway.
    sides: Rect<f64>,
    /// The shapes of the group's clip, each of which is to hold every box whole.
    shapes: SmallVec<[ClipSlot; 2]>,
    /// Whether the group has a clip, which cuts the fringe of an edge too.
    is_clipped: bool,
}

impl Room {
    /// `None` where the group shows no pixel, or its clip is more than upright rectangles and shapes
    /// that each have a slot.
    fn of(group: &OpacityGroup<'_>) -> Option<Self> {
        let clip = (group.composite_clip).filter(|clip| !clip.chain.is_unclipped());
        let (allowed, shapes) = match clip {
            None => (group.composite_bounds, SmallVec::new()),
            Some(GroupClip { chain, .. }) => {
                let (interior, shapes) = match chain.axis_aligned_interior() {
                    Some(interior) => (interior, SmallVec::new()),
                    // A scissor holds what the shapes leave of the chain.
                    None => match (chain.shapes(), chain.root_pixels()) {
                        (Some(shapes), Ok(Some(pixels))) => (pixels, shapes),
                        _ => return None,
                    },
                };
                (group.composite_bounds.intersect(&interior)?, shapes)
            }
        };
        if allowed.width() <= 0.0 || allowed.height() <= 0.0 {
            return None;
        }
        // Ink that a partial frame's scissor or the target's edge cuts is cut the same without the
        // layer, so a frame elides the layers that a frame of the whole surface does.
        let open = |side: f64, cut: f64, past: f64| if side == cut { past } else { side };
        let cut = group.clip_bounds;
        Some(Self {
            sides: Rect::from_ltrb(
                open(allowed.left(), cut.left(), f64::NEG_INFINITY),
                open(allowed.top(), cut.top(), f64::NEG_INFINITY),
                open(allowed.right(), cut.right(), f64::INFINITY),
                open(allowed.bottom(), cut.bottom(), f64::INFINITY),
            ),
            shapes,
            is_clipped: clip.is_some(),
        })
    }

    /// Whether what is drawn in `drawn` is whole here.
    fn holds(&self, drawn: DrawnBox) -> bool {
        let [left, top, right, bottom] = if self.is_clipped {
            drawn.ink
        } else {
            drawn.shape
        };
        left >= self.sides.left() as f32
            && top >= self.sides.top() as f32
            && right <= self.sides.right() as f32
            && bottom <= self.sides.bottom() as f32
            && (self.shapes.iter())
                .all(|shape| shape.holds(PixelBox::from([left, top, right, bottom]).rounded_out()))
    }
}

/// The box of a shape or a letter as it is drawn, `[left, top, right, bottom]` in root pixels.
#[derive(Clone, Copy)]
struct DrawnBox {
    shape: [f32; 4],
    /// The shape with the fringe of its edges.
    ink: [f32; 4],
}

impl DrawnBox {
    /// Those of all that `segment` draws but the letters outside `reads`; `None` for one that has no
    /// finite box.
    fn all_in(
        segment: &DrawSegment,
        reads: ScissorRect,
    ) -> impl Iterator<Item = Option<Self>> + '_ {
        let boxes = segment.rect_batch.instances.iter().map(|rect| {
            let (shape, ink) = sdf_box_bounds(
                rect.bounds,
                rect.transform,
                rect.transform_translate,
                rect.stroke_width,
            )?;
            Some(Self { shape, ink })
        });
        let letters = letters_in(&segment.glyph_batch.instances, reads).map(GlyphQuad::drawn_box);
        let placed =
            letters_in(&segment.placed_glyph_batch.instances, reads).map(GlyphQuad::drawn_box);
        boxes.chain(
            letters
                .chain(placed)
                .map(|drawn| drawn.map(Self::of_letter)),
        )
    }

    /// A letter off the pixels is read between its texels, which reaches past its box.
    fn of_letter(shape: [f32; 4]) -> Self {
        let past = if shape.iter().all(|side| side.fract() == 0.0) {
            0.0
        } else {
            0.01
        };
        let [left, top, right, bottom] = shape;
        Self {
            shape,
            ink: [left - past, top - past, right + past, bottom + past],
        }
    }

    /// The pixels it may touch.
    fn touched(self) -> [f32; 4] {
        const FRINGE: f32 = 2.0;
        [
            self.ink[0].min(self.shape[0] - FRINGE),
            self.ink[1].min(self.shape[1] - FRINGE),
            self.ink[2].max(self.shape[2] + FRINGE),
            self.ink[3].max(self.shape[3] + FRINGE),
        ]
    }
}

/// Whether no two of `drawn` touch a pixel in common. Each is compared with all before it, so the
/// caller bounds how many there are.
fn are_apart(drawn: impl Iterator<Item = DrawnBox>) -> bool {
    let mut seen: SmallVec<[[f32; 4]; MAX_APART]> = SmallVec::new();
    for next in drawn.map(DrawnBox::touched) {
        let is_apart = seen.iter().all(|other| {
            next[2] <= other[0] || other[2] <= next[0] || next[3] <= other[1] || other[3] <= next[1]
        });
        if !is_apart {
            return false;
        }
        seen.push(next);
    }
    true
}

/// Whether all that `segment` draws is boxes and letters, whose instances hold their alpha.
fn is_boxes_and_letters(segment: &DrawSegment) -> bool {
    segment.runs.iter().all(|run| {
        matches!(
            run.kind,
            DrawRun::Rect(_)
                | DrawRun::Glyph(_)
                | DrawRun::PlacedGlyph(_)
                | DrawRun::GradientGlyph(_)
        )
    })
}

/// The letters of `letters` that share a pixel with `reads`.
fn letters_in<T: GlyphQuad>(letters: &[T], reads: ScissorRect) -> impl Iterator<Item = &T> {
    (letters.iter()).filter(move |&letter| !outside_scissor(letter, reads))
}

/// Whether every letter of `segment` in `reads` has one colour a tint can stand in place of: a colour
/// image has none in its instance, and a gradient more than one.
fn letters_have_a_colour(segment: &DrawSegment, reads: ScissorRect) -> bool {
    letters_in(&segment.glyph_batch.instances, reads).all(GlyphQuad::is_in_its_own_colour)
        && letters_in(&segment.placed_glyph_batch.instances, reads)
            .all(GlyphQuad::is_in_its_own_colour)
}

/// Draws all of `segment`, boxes and letters, at `opacity`, in the colour of `tint` where there is one.
fn fade(segment: &mut DrawSegment, tint: Option<[f32; 4]>, opacity: f32) {
    let shown = |[r, g, b, a]: [f32; 4]| match tint {
        Some([r, g, b, tint]) => [r, g, b, a * tint * opacity],
        None => [r, g, b, a * opacity],
    };
    for rect in &mut segment.rect_batch.instances {
        rect.color = shown(rect.color);
    }
    for glyph in &mut segment.glyph_batch.instances {
        glyph.recolor(shown);
    }
    for glyph in &mut segment.placed_glyph_batch.instances {
        glyph.recolor(shown);
    }
}

/// How many boxes and letters may be shown apart: each is compared with all before it.
const MAX_APART: usize = 64;

/// Attempts to elide an opacity offscreen layer.
///
/// Zero-alpha layers whose blend mode preserves the destination under a
/// transparent source composite an identity regardless of filters, clips or
/// child items, and drop on the first check without splicing.
///
/// Non-zero `SrcOver` layers without nested items, and without filters or with
/// one that gives a colour ([`tint_of`]), elide by multiplying the alpha
/// directly into every instance's alpha, in that colour, when the layer draws
/// boxes and letters alone, at most [`MAX_APART`] that touch no pixel in common or any
/// number where all are given one opaque colour, and its [`Room`] holds them all.
pub(super) fn try_elide_opacity_segment(
    segment: &mut DrawSegment,
    group: OpacityGroup<'_>,
) -> bool {
    let composite = group.composite;
    if segment.recording_result().is_err() || !items_recording_ok(group.offscreen_items) {
        return false;
    }
    if composite.alpha() <= 0.0 {
        return composite.is_hidden();
    }

    let tint = tint_of(group.filters);
    // An isolated group has a target of its own because something in it reads that target.
    if composite.is_isolated()
        || composite.blend() != BlendMode::SrcOver
        || !(group.filters.is_empty() || tint.is_some())
        || !group.offscreen_items.is_empty()
        || !is_boxes_and_letters(segment)
        || (tint.is_some() && !letters_have_a_colour(segment, group.reads))
    {
        return false;
    }

    let opacity = composite.alpha() as f32;
    // Source-over is associative, so ink of one opaque colour may lie on itself: a word whose
    // letters touch is the same drawn letter by letter. Through a colour that lets anything
    // through, the overlap would show twice.
    let may_overlap = tint.is_some_and(|[.., alpha]| alpha * opacity >= 1.0);
    let drawn = || DrawnBox::all_in(segment, group.reads);
    if !may_overlap && drawn().nth(MAX_APART).is_some() {
        return false;
    }
    let Some(room) = Room::of(&group) else {
        return false;
    };
    if !drawn().all(|drawn| drawn.is_some_and(|drawn| room.holds(drawn)))
        || !(may_overlap || are_apart(drawn().flatten()))
    {
        return false;
    }

    fade(segment, tint, opacity);
    if let Some(parent) = group.parent_scissor {
        clamp_scissors(&mut segment.rect_scissors, parent);
        clamp_scissors(&mut segment.glyph_scissors, parent);
        clamp_scissors(&mut segment.placed_glyph_scissors, parent);
    }
    true
}

#[cfg(all(test, feature = "testing"))]
mod tests {
    use flui_foundation::geometry::{Point, Rect};
    use flui_painting::{
        paint::{BlendMode, Paint},
        styling::Color,
    };

    use crate::{painter::FramePainter, record::command_ir::DrawItem};

    fn noop_painter() -> FramePainter {
        let (device, queue) = crate::tests::support::noop_device_and_queue();
        FramePainter::with_shared_device(
            device,
            queue,
            wgpu::TextureFormat::Bgra8UnormSrgb,
            (256, 256),
        )
    }

    #[test]
    fn disjoint_opacity_layer_elides_offscreen_and_scales_alpha() {
        let mut painter = noop_painter();
        painter.begin_frame().expect("begin_frame");
        painter.save_layer(None, &Paint::fill(Color::BLACK).with_opacity(0.5));
        painter.draw_rect(
            Rect::from_xywh(10.0, 10.0, 40.0, 40.0),
            &Paint::fill(Color::rgba(200, 100, 50, 255)),
        );
        painter.draw_circle(
            Point::new(120.0, 120.0),
            20.0,
            &Paint::fill(Color::rgba(50, 100, 200, 200)),
        );
        let _ = painter.current_segment.placed_glyph_batch.add_budgeted(
            &mut painter.current_segment.budget,
            crate::record::instancing::PlacedGlyphInstance::with_rgba(
                [180.0, 180.0, 20.0, 24.0],
                [0, 0],
                crate::record::instancing::GlyphPage::new(
                    crate::record::instancing::GlyphPageKind::Mask,
                ),
                [1.0, 1.0, 1.0, 0.8],
            ),
        );
        painter.current_segment.record_run(
            crate::record::command_ir::DrawRun::PlacedGlyph(0..1),
            painter.state.clip_chain_ref(),
        );
        painter.restore_layer();

        assert!(
            !painter
                .draw_order
                .iter()
                .any(|item| matches!(item, DrawItem::OpacityLayer(_))),
            "disjoint SrcOver opacity layer must elide DrawItem::OpacityLayer"
        );
        let segment = painter
            .draw_order
            .iter()
            .find_map(|item| match item {
                DrawItem::Segment(seg) => Some(seg),
                _ => None,
            })
            .expect("reintegrated segment must be present");
        assert_eq!(segment.rect_batch.len(), 2);
        assert_eq!(segment.placed_glyph_batch.len(), 1);
        assert!((segment.rect_batch.instances[0].color[3] - 0.5).abs() < 1e-5);
        assert!((segment.rect_batch.instances[1].color[3] - (200.0 / 255.0) * 0.5).abs() < 1e-4);
        assert!((segment.placed_glyph_batch.instances[0].color[3] - 0.4).abs() < 1e-5);
    }

    /// A fade in a fade takes no target: the inner group's draws are the outer one's own. A sibling
    /// beside the inner group, which the outer one's alpha would have to reach too, keeps the target.
    #[test]
    fn a_fade_in_a_fade_multiplies_both_alphas_without_a_target() {
        for (beside, targets) in [(false, 0), (true, 1)] {
            let mut painter = noop_painter();
            painter.begin_frame().expect("begin_frame");
            let half = Paint::fill(Color::BLACK).with_opacity(0.5);
            painter.save_layer(None, &half);
            painter.save_layer(None, &half);
            painter.draw_circle(
                Point::new(120.0, 120.0),
                20.0,
                &Paint::fill(Color::rgba(50, 100, 200, 255)),
            );
            painter.restore_layer();
            if beside {
                painter.draw_rect(Rect::from_xywh(10.0, 10.0, 40.0, 40.0), &half);
            }
            painter.restore_layer();
            assert_eq!(painter.queued_opacity_layer_count(), targets, "{beside}");
            if !beside {
                let [DrawItem::Segment(only)] = painter.draw_order.as_slice() else {
                    panic!("one segment holds the circle");
                };
                assert!((only.rect_batch.instances[0].color[3] - 0.25).abs() < 1e-5);
            }
        }
    }

    /// Boxes and glyphs take the colour of a tint with no target of its own, and keep their own
    /// alpha; what has no one colour to replace, a colour image or a gradient, and ink that touches
    /// are filtered in one, as is a filter of another mode. Ink of one opaque colour may touch.
    #[test]
    fn a_tint_colours_boxes_and_glyphs_without_a_target() {
        use crate::record::command_ir::{DrawRun, LayerFilter};
        use crate::record::glyph_quad::GlyphInstance;
        use crate::record::instancing::{GlyphPage, GlyphPageKind};

        // A letter rounds a channel to 16 bits.
        let near = |drawn: [f32; 4], wanted: [f32; 4]| {
            drawn.iter().zip(wanted).all(|(a, b)| (a - b).abs() < 1e-5)
        };
        // The colours drawn, or `None` where the layer took a target.
        let drawn = |mode, page: GlyphPageKind, second: f64, [red, alpha]: [f32; 2]| {
            let mut painter = noop_painter();
            painter.begin_frame().expect("begin_frame");
            let color = [red, 0.5, 0.75, alpha];
            painter.save_layer_with_filter(
                None,
                LayerFilter::Mode {
                    color,
                    blend_mode: mode,
                },
            );
            for (x, alpha) in [(10.0, 255), (second, 51)] {
                painter.draw_rect(
                    Rect::from_xywh(x, 10.0, 40.0, 40.0),
                    &Paint::fill(Color::rgba(255, 255, 255, alpha)),
                );
            }
            let _ = painter.current_segment.glyph_batch.add_budgeted(
                &mut painter.current_segment.budget,
                GlyphInstance::new(
                    [180.0, 180.0],
                    [20, 24],
                    [0, 0],
                    GlyphPage::new(page),
                    [1.0, 1.0, 1.0, 0.8],
                )
                .expect("it fits"),
            );
            painter
                .current_segment
                .record_run(DrawRun::Glyph(0..1), painter.state.clip_chain_ref());
            painter.restore_layer();
            let layered =
                (painter.draw_order.iter()).any(|item| matches!(item, DrawItem::OpacityLayer(_)));
            for item in &painter.draw_order {
                if let DrawItem::OpacityLayer(layer) = item
                    && (mode, page) == (BlendMode::SrcIn, GlyphPageKind::Mask)
                {
                    let letter = layer.final_segment.glyph_batch.instances[0].color();
                    assert!(
                        near(letter, [red, 0.5, 0.75, 0.8]),
                        "weighed as drawn: {letter:?}"
                    );
                }
            }
            (!layered).then(|| {
                let segment = (painter.draw_order.iter())
                    .find_map(|item| match item {
                        DrawItem::Segment(segment) => Some(segment),
                        _ => None,
                    })
                    .expect("the content went into the parent");
                let boxes = segment.rect_batch.instances.iter().map(|inst| inst.color);
                let glyphs = (segment.glyph_batch.instances.iter()).map(GlyphInstance::color);
                boxes.chain(glyphs).collect::<Vec<_>>()
            })
        };
        let tinted =
            drawn(BlendMode::SrcIn, GlyphPageKind::Mask, 60.0, [0.25, 0.5]).expect("no target");
        assert_eq!(tinted.len(), 3);
        for (color, alpha) in tinted.iter().zip([0.5, 0.1, 0.4]) {
            assert!(near(*color, [0.25, 0.5, 0.75, alpha]), "{color:?}");
        }
        for (mode, page, second) in [
            (BlendMode::SrcIn, GlyphPageKind::Color, 60.0),
            (BlendMode::SrcIn, GlyphPageKind::Mask, 30.0),
            (BlendMode::SrcAtop, GlyphPageKind::Mask, 60.0),
        ] {
            assert_eq!(
                drawn(mode, page, second, [0.25, 0.5]),
                None,
                "{mode:?} at {second}"
            );
        }
        let opaque =
            drawn(BlendMode::SrcIn, GlyphPageKind::Mask, 30.0, [0.25, 1.0]).expect("no target");
        assert!((opaque[1][3] - 0.2).abs() < 1e-5, "{opaque:?}");
        let wide =
            drawn(BlendMode::SrcIn, GlyphPageKind::Mask, 60.0, [1.25, 0.5]).expect("no target");
        assert_eq!(wide[2][0], 1.25, "a letter keeps a colour of a wide gamut");
    }

    /// A letter in a group that keeps a target of its own is weighed by the tint around the group.
    ///
    /// Red-check: colour the segments of the tinted layer alone, and the letter stays white.
    ///
    /// ```diff
    /// src/painter/opacity_elision.rs
    /// -colour_letters(items, [r, g, b]);
    /// ```
    #[test]
    fn a_tint_weighs_the_letters_of_a_group_in_it() {
        use crate::record::command_ir::{DrawRun, LayerFilter};
        use crate::record::instancing::{GlyphPage, GlyphPageKind, PlacedGlyphInstance};

        let mut painter = noop_painter();
        painter.begin_frame().expect("begin_frame");
        painter.save_layer_with_filter(
            None,
            LayerFilter::Mode {
                color: [0.25, 0.5, 0.75, 0.5],
                blend_mode: BlendMode::SrcIn,
            },
        );
        painter.save_layer(None, &Paint::fill(Color::rgba(255, 255, 255, 128)));
        for x in [10.0, 30.0] {
            painter.draw_rect(
                Rect::from_xywh(x, 10.0, 40.0, 40.0),
                &Paint::fill(Color::WHITE),
            );
        }
        let _ = painter.current_segment.placed_glyph_batch.add_budgeted(
            &mut painter.current_segment.budget,
            PlacedGlyphInstance::with_rgba(
                [180.0, 180.0, 20.0, 24.0],
                [0, 0],
                GlyphPage::new(GlyphPageKind::Mask),
                [1.0, 1.0, 1.0, 0.8],
            ),
        );
        painter
            .current_segment
            .record_run(DrawRun::PlacedGlyph(0..1), painter.state.clip_chain_ref());
        painter.restore_layer();
        painter.restore_layer();

        let group = |items: &[DrawItem]| {
            items
                .iter()
                .position(|item| matches!(item, DrawItem::OpacityLayer(_)))
        };
        let outer = group(&painter.draw_order).expect("the tint takes a target");
        let DrawItem::OpacityLayer(outer) = &painter.draw_order[outer] else {
            unreachable!()
        };
        let inner = group(&outer.items).expect("ink that touches keeps the group's target");
        let DrawItem::OpacityLayer(inner) = &outer.items[inner] else {
            unreachable!()
        };
        let letter = &inner.final_segment.placed_glyph_batch.instances[0];
        assert_eq!(letter.color, [0.25, 0.5, 0.75, 0.8]);
    }

    /// Red-check: ask the innermost shape alone, and the layer the outer one cuts is elided.
    ///
    /// ```diff
    /// src/painter/opacity_elision.rs
    /// -&& (self.shapes.iter())
    /// +&& (self.shapes.iter().take(1))
    /// ```
    #[test]
    fn a_layer_under_two_rounded_clips_elides_where_both_hold_its_draws() {
        let elides = |area: Rect<f64>| {
            let mut painter = noop_painter();
            painter.begin_frame().expect("begin_frame");
            for shape in [
                Rect::from_ltrb(10.0, 10.0, 130.0, 130.0),
                Rect::from_ltrb(30.0, 10.0, 200.0, 130.0),
            ] {
                painter.clip_rrect(
                    flui_foundation::geometry::RRect::from_rect_circular(shape, 20.0),
                    flui_painting::paint::Clip::AntiAlias,
                );
            }
            painter.save_layer(None, &Paint::fill(Color::BLACK).with_opacity(0.5));
            painter.draw_rect(area, &Paint::fill(Color::RED));
            painter.restore_layer();
            !painter
                .draw_order
                .iter()
                .any(|item| matches!(item, DrawItem::OpacityLayer(_)))
        };
        assert!(
            elides(Rect::from_ltrb(60.0, 40.0, 90.0, 90.0)),
            "both hold it"
        );
        let of_the_outer = Rect::from_ltrb(100.0, 10.0, 130.0, 40.0);
        assert!(!elides(of_the_outer), "the outer clip cuts a corner of it");
        let of_the_inner = Rect::from_ltrb(30.0, 10.0, 60.0, 40.0);
        assert!(!elides(of_the_inner), "the inner clip cuts a corner of it");
    }

    #[test]
    fn tight_bounded_stroked_rect_opacity_layer_elides_without_double_stroke_expansion() {
        let (device, queue) = crate::tests::support::noop_device_and_queue();
        // Viewport `(120, 54)` tightly bounds the vertical outer band `[0, 54]`
        // of `RRect(4, 4, 46, 46)` stroked with `stroke_width = 8.0`, and places
        // a second stroked `RRect(63, 4, 46, 46)` whose outer band `[59, 113]`
        // sits `5 px` (> `2 * AA_FRINGE_PX = 4 px`) to the right of `[0, 54]`.
        let mut painter = FramePainter::with_shared_device(
            device,
            queue,
            wgpu::TextureFormat::Bgra8UnormSrgb,
            (120, 54),
        );
        painter.begin_frame().expect("begin_frame");
        painter.save_layer(None, &Paint::fill(Color::BLACK).with_opacity(0.5));
        let stroke = Paint::stroke(Color::rgba(255, 255, 255, 255), 8.0);
        painter.draw_rrect(
            flui_foundation::geometry::RRect::from_rect_circular(
                Rect::from_xywh(4.0, 4.0, 46.0, 46.0),
                6.0,
            ),
            &stroke,
        );
        painter.draw_rrect(
            flui_foundation::geometry::RRect::from_rect_circular(
                Rect::from_xywh(63.0, 4.0, 46.0, 46.0),
                6.0,
            ),
            &stroke,
        );
        painter.restore_layer();

        assert!(
            !painter
                .draw_order
                .iter()
                .any(|item| matches!(item, DrawItem::OpacityLayer(_))),
            "disjoint stroked RRect concentric bands fitting the viewport must elide DrawItem::OpacityLayer"
        );
        let segment = painter
            .draw_order
            .iter()
            .find_map(|item| match item {
                DrawItem::Segment(seg) => Some(seg),
                _ => None,
            })
            .expect("reintegrated segment must be present");
        assert_eq!(segment.rect_batch.len(), 2);
        assert_eq!(segment.rect_batch.instances[0].stroke_width, 8.0);
        assert!((segment.rect_batch.instances[0].color[3] - 0.5).abs() < 1e-5);
    }

    #[test]
    fn overlapping_and_cropping_opacity_layers_preserve_offscreen() {
        let mut painter = noop_painter();
        painter.begin_frame().expect("begin_frame");
        painter.save_layer(None, &Paint::fill(Color::BLACK).with_opacity(0.5));
        painter.draw_rect(
            Rect::from_xywh(10.0, 10.0, 50.0, 50.0),
            &Paint::fill(Color::rgba(255, 0, 0, 255)),
        );
        painter.draw_rect(
            Rect::from_xywh(30.0, 30.0, 50.0, 50.0),
            &Paint::fill(Color::rgba(0, 0, 255, 255)),
        );
        painter.restore_layer();
        assert!(
            painter
                .draw_order
                .iter()
                .any(|item| matches!(item, DrawItem::OpacityLayer(_))),
            "overlapping primitives must preserve DrawItem::OpacityLayer"
        );

        let mut painter = noop_painter();
        painter.begin_frame().expect("begin_frame");
        painter.save_layer(
            Some(Rect::from_xywh(10.0, 10.0, 30.0, 30.0)),
            &Paint::fill(Color::BLACK).with_opacity(0.5),
        );
        painter.draw_rect(
            Rect::from_xywh(10.0, 10.0, 80.0, 80.0),
            &Paint::fill(Color::rgba(0, 255, 0, 255)),
        );
        painter.restore_layer();
        assert!(
            painter
                .draw_order
                .iter()
                .any(|item| matches!(item, DrawItem::OpacityLayer(_))),
            "bounds-cropping save_layer must preserve DrawItem::OpacityLayer"
        );
    }

    /// The edge of the target cuts a draw as it cuts its layer, so ink past it takes no target. The
    /// ticks of `track_damage_readback` hold the same of a partial frame's scissor.
    #[test]
    fn ink_past_the_edge_of_the_target_takes_no_target() {
        let mut painter = noop_painter();
        painter.begin_frame().expect("begin_frame");
        painter.save_layer(None, &Paint::fill(Color::BLACK).with_opacity(0.5));
        painter.draw_rect(
            Rect::from_xywh(220.0, 10.0, 60.0, 40.0),
            &Paint::fill(Color::rgba(0, 255, 0, 255)),
        );
        painter.restore_layer();
        assert!(
            painter
                .draw_order
                .iter()
                .all(|item| matches!(item, DrawItem::Segment(_))),
            "ink past the target's edge is cut there with no layer"
        );
    }

    pub(crate) const SUB_EPSILON_BELOW_ONE: f32 = 1.0_f32 - f32::EPSILON / 2.0;

    fn lower_scene_in_4k(
        scene: &flui_layer::Scene,
        partial: Option<Rect<f64>>,
    ) -> (FramePainter, Vec<DrawItem>, (u64, u64)) {
        let (device, queue) = crate::tests::support::noop_device_and_queue();
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let size = (3840, 2160);
        let mut painter = FramePainter::with_shared_device(device, queue, format, size);
        painter.begin_frame().expect("begin_frame");
        let region = partial.map(|r| {
            let rect = flui_layer::DamageRect::try_covering(r, size)
                .expect("finite damage")
                .expect("damage inside surface");
            flui_layer::Region::new(rect)
        });
        crate::frame::protocol::record_frame_content(
            &mut painter,
            scene,
            region.as_ref(),
            crate::record::cache::CachePolicy::Enabled,
            crate::device::clear::ClearColor::default(),
        )
        .expect("record_frame_content");
        painter.finish_current_segment();
        let mut items = std::mem::take(&mut painter.draw_order);
        painter
            .lower_frame_for_test(
                &mut items,
                crate::graph::frame::FrameAttachment {
                    origin: crate::pixel_space::AttachmentOrigin::ROOT,
                    size,
                    backing: Some(size),
                },
                format,
                8192,
            )
            .expect("lower_frame");
        let bytes =
            crate::graph::frame::transient_bytes(painter.replay_resources.frame_graph().graph());
        painter.release_frame_graph_for_test();
        (painter, items, bytes)
    }

    #[test]
    fn disjoint_rects_under_scroll_clip_and_damage_scissor_allocate_zero_offscreens() {
        use flui_layer::{ClipRectLayer, Layer, LayerTree, OpacityLayer, PictureLayer, Scene};
        use flui_painting::{Canvas, paint::Clip};

        let scroll_rect = Rect::from_xywh(40.0, 60.0, 300.0, 400.0);
        for clip_behavior in [Clip::HardEdge, Clip::AntiAlias] {
            let mut canvas = Canvas::new();
            for (index, color) in [
                Color::rgba(220, 40, 40, 255),
                Color::rgba(40, 180, 60, 255),
                Color::rgba(40, 80, 220, 255),
            ]
            .into_iter()
            .enumerate()
            {
                canvas.draw_rect(
                    Rect::from_xywh(60.0, 80.0 + (index as f64) * 70.0, 160.0, 48.0),
                    &Paint::fill(color),
                );
            }
            let mut tree =
                LayerTree::new(Layer::from(ClipRectLayer::new(scroll_rect, clip_behavior)));
            let opacity_id = tree.push_child(tree.root(), Layer::from(OpacityLayer::new(0.5)));
            tree.push_child(opacity_id, Layer::from(PictureLayer::new(canvas.finish())));
            let scene = Scene::new(tree);

            for partial in [None, Some(Rect::from_xywh(40.0, 60.0, 260.0, 320.0))] {
                let (_painter, items, (declared, bound)) = lower_scene_in_4k(&scene, partial);
                let opacity_layers = items
                    .iter()
                    .filter(|item| matches!(item, DrawItem::OpacityLayer(_)))
                    .count();
                assert_eq!(
                    opacity_layers, 0,
                    "3 disjoint rects under {clip_behavior:?} scroll clip (partial={partial:?}) must allocate 0 offscreens"
                );
                assert_eq!((declared, bound), (0, 0));
                let rects: usize = items
                    .iter()
                    .filter_map(|item| match item {
                        DrawItem::Segment(seg) => Some(seg),
                        _ => None,
                    })
                    .map(|seg| {
                        for inst in &seg.rect_batch.instances {
                            assert!((inst.color[3] - 0.5).abs() < 1e-5);
                        }
                        if partial.is_some() {
                            for region in &seg.rect_scissors {
                                assert!(
                                    region.scissor.is_some(),
                                    "spliced draws in a partial frame must carry the damage scissor"
                                );
                            }
                        }
                        seg.rect_batch.len()
                    })
                    .sum();
                assert_eq!(rects, 3);
            }
        }

        // The clip stands on whole pixels, so its scissor cuts a draw across its edge as it cuts the
        // layer.
        let mut straddling = Canvas::new();
        straddling.draw_rect(
            Rect::from_xywh(60.0, 48.0, 120.0, 40.0),
            &Paint::fill(Color::RED),
        );
        let mut tree = LayerTree::new(Layer::from(ClipRectLayer::new(scroll_rect, Clip::HardEdge)));
        let opacity_id = tree.push_child(tree.root(), Layer::from(OpacityLayer::new(0.5)));
        tree.push_child(
            opacity_id,
            Layer::from(PictureLayer::new(straddling.finish())),
        );
        let (_painter, items, (declared, _)) = lower_scene_in_4k(&Scene::new(tree), None);
        let [DrawItem::Segment(segment)] = &items[..] else {
            panic!("one segment and no layer: {} items", items.len());
        };
        assert_eq!(declared, 0);
        for region in &segment.rect_scissors {
            assert_eq!(
                region.scissor.map(crate::pixel_space::RootRect::bounds),
                Some(scroll_rect)
            );
        }
    }

    /// A layer in a rounded clip is drawn without a target where the clip holds its draw, and
    /// keeps one where a corner cuts it.
    ///
    /// Red-check: leave `ClipSlot::holds` out of the box check, and the draw at the corner loses
    /// its target and shows the corner.
    ///
    /// ```diff
    /// src/painter/opacity_elision.rs
    /// -.all(|shape| shape.holds(PixelBox::from([left, top, right, bottom]).rounded_out()))
    /// +.all(|_| true)
    /// ```
    #[test]
    fn a_layer_in_a_rounded_clip_takes_a_target_where_the_clip_cuts_it() {
        use flui_foundation::geometry::RRect;
        use flui_layer::{ClipRRectLayer, Layer, LayerTree, OpacityLayer, PictureLayer, Scene};
        use flui_painting::{Canvas, paint::Clip};

        let card = RRect::from_rect_circular(Rect::from_xywh(40.0, 60.0, 300.0, 400.0), 16.0);
        let within = Rect::from_xywh(80.0, 100.0, 60.0, 40.0);
        let at_a_corner = Rect::from_xywh(42.0, 62.0, 60.0, 40.0);
        for clip in [Clip::HardEdge, Clip::AntiAlias] {
            for (drawn, targets) in [(within, 0), (at_a_corner, 1)] {
                let mut canvas = Canvas::new();
                canvas.draw_rect(drawn, &Paint::fill(Color::BLUE));
                let mut tree = LayerTree::new(Layer::from(ClipRRectLayer::new(card, clip)));
                let opacity = tree.push_child(tree.root(), Layer::from(OpacityLayer::new(0.5)));
                tree.push_child(opacity, Layer::from(PictureLayer::new(canvas.finish())));
                let (_, items, (declared, _)) = lower_scene_in_4k(&Scene::new(tree), None);
                let layers = items
                    .iter()
                    .filter(|item| matches!(item, DrawItem::OpacityLayer(_)))
                    .count();
                assert_eq!(layers, targets, "{drawn:?} under {clip:?}");
                assert_eq!(declared > 0, targets > 0, "{drawn:?} under {clip:?}");
            }
        }
    }

    #[test]
    fn zero_alpha_under_clip_records_nothing_and_sub_epsilon_below_one_takes_a_layer() {
        use flui_foundation::geometry::Offset;
        use flui_layer::{
            ClipRectLayer, GroupComposite, Layer, LayerTree, OpacityLayer, PictureLayer, Scene,
        };
        use flui_painting::{Canvas, paint::BlendMode, paint::Clip};

        let clip_rect = Rect::from_xywh(20.0, 30.0, 80.0, 60.0);
        let overlapping_picture = || {
            let mut canvas = Canvas::new();
            canvas.draw_rect(
                Rect::from_xywh(24.0, 34.0, 40.0, 40.0),
                &Paint::fill(Color::RED),
            );
            canvas.draw_rect(
                Rect::from_xywh(40.0, 44.0, 40.0, 40.0),
                &Paint::fill(Color::BLUE),
            );
            canvas.finish()
        };

        // Alpha 0 in SrcOver under a clip records zero items and zero transients.
        let mut zero_tree =
            LayerTree::new(Layer::from(ClipRectLayer::new(clip_rect, Clip::HardEdge)));
        let zero_opacity =
            zero_tree.push_child(zero_tree.root(), Layer::from(OpacityLayer::new(0.0)));
        zero_tree.push_child(
            zero_opacity,
            Layer::from(PictureLayer::new(overlapping_picture())),
        );
        let (_, zero_items, zero_bytes) = lower_scene_in_4k(&Scene::new(zero_tree), None);
        assert!(
            zero_items.is_empty(),
            "alpha 0 SrcOver layer under clip must record nothing, got {} items",
            zero_items.len()
        );
        assert_eq!(zero_bytes, (0, 0));

        // Alpha 0 in BlendMode::Src replaces destination pixels inside its clip,
        // so it keeps its offscreen sized to the full 80x60 clipped region.
        let mut src_zero_tree =
            LayerTree::new(Layer::from(ClipRectLayer::new(clip_rect, Clip::HardEdge)));
        let src_zero = src_zero_tree.push_child(
            src_zero_tree.root(),
            Layer::from(OpacityLayer::group(
                GroupComposite::new(0.0, BlendMode::Src),
                Offset::ZERO,
            )),
        );
        src_zero_tree.push_child(
            src_zero,
            Layer::from(PictureLayer::new(overlapping_picture())),
        );
        let (_, src_items, (src_declared, _)) = lower_scene_in_4k(&Scene::new(src_zero_tree), None);
        let [DrawItem::OpacityLayer(src_layer)] = src_items.as_slice() else {
            panic!("alpha 0 BlendMode::Src under clip must retain its OpacityLayer");
        };
        assert_eq!(src_layer.bounds, clip_rect);
        assert_eq!(src_declared, 80 * 60 * 4);

        // `1.0 - f32::EPSILON / 2.0` (`0.99999994_f32`) is strictly less than
        // `1.0_f32` and must take a compositing layer rather than reintegrating.
        const { assert!(SUB_EPSILON_BELOW_ONE < 1.0_f32) };
        let mut near_one_tree = LayerTree::new(Layer::from(OpacityLayer::new(f64::from(
            SUB_EPSILON_BELOW_ONE,
        ))));
        near_one_tree.push_child(
            near_one_tree.root(),
            Layer::from(PictureLayer::new(overlapping_picture())),
        );
        let (_, near_one_items, (near_one_declared, _)) =
            lower_scene_in_4k(&Scene::new(near_one_tree), None);
        assert_eq!(
            near_one_items
                .iter()
                .filter(|item| matches!(item, DrawItem::OpacityLayer(_)))
                .count(),
            1,
            "alpha = 1.0 - f32::EPSILON / 2.0 must take an OpacityLayer"
        );
        assert!(near_one_declared > 0);

        // Exact `1.0` reintegrates with zero offscreens.
        let mut exact_one_tree = LayerTree::new(Layer::from(OpacityLayer::new(1.0)));
        exact_one_tree.push_child(
            exact_one_tree.root(),
            Layer::from(PictureLayer::new(overlapping_picture())),
        );
        let (_, exact_one_items, exact_one_bytes) =
            lower_scene_in_4k(&Scene::new(exact_one_tree), None);
        assert_eq!(
            exact_one_items
                .iter()
                .filter(|item| matches!(item, DrawItem::OpacityLayer(_)))
                .count(),
            0
        );
        assert_eq!(exact_one_bytes, (0, 0));
    }
}
