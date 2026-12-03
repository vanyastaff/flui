//! Rows of the decorated sliver (`sliver/sliver_decorated.rs`): `RenderDecoratedSliver`, which
//! paints a box decoration over its sliver child's maximum paint rectangle, behind the child or
//! in front of it.
//!
//! Every row runs in the four axis directions of the viewport of the sliver clips' rows
//! (`harness/sliver_clip.rs`), whose helpers place a main and a cross range in the root's
//! coordinates. What the decoration covers is read from the draw commands the decorated sliver
//! records, each placed in the root's coordinates: the decoration paints in blue and the content
//! in red, so the two are told apart by colour.

use std::cell::RefCell;
use std::rc::Rc;

use flui_foundation::Leaf;
use flui_foundation::geometry::{Axis, Offset, RRect, Radius, Rect};
use flui_foundation::inspect::{Fields, Inspect};
use flui_objects::{
    DecorationPosition, HeaderFrameRecord, RenderColoredBox, RenderDecoratedBox,
    RenderDecoratedSliver, RenderPinnedHeaderSliver, RenderSizedBox,
    RenderSliverConstrainedCrossAxis, RenderSliverMainAxisGroup,
    RenderSliverPinnedPersistentHeader, RenderSliverToBoxAdapter, RenderViewport,
};
use flui_painting::paint::{Image, Shader, TileMode};
use flui_painting::styling::{
    Border, BorderRadius, BorderSide, BorderStyle, BoxDecoration, BoxShadow, Color,
    DecorationImage, Gradient, LinearGradient,
};
use flui_painting::{Alignment, BoxFit, DrawOp};
use flui_rendering::constraints::{AxisDirection, SliverGeometry};
use flui_rendering::context::{PaintContext, SliverLayoutContext};
use flui_rendering::parent_data::SliverPhysicalParentData;
use flui_rendering::testing::{
    DrawList, FrameRun, Probe, RenderTester, TreeNode, box_node, seam, sliver_node,
};
use flui_rendering::traits::RenderSliver;
use flui_rendering::view::{OffsetWriteCause, ScrollPosition};
use flui_rendering::{RenderResult, RenderUpdateImpact};

use super::sliver_clip::{
    AXES, CROSS, EndlessSliver, MAIN, UnboundedCrossAxisSliver, at, filler, fixed, frame, hits,
    physical, sized, viewport,
};

/// The decoration's colour; the content paints in red.
const BLUE: Color = Color::BLUE;
/// The extent of the decorated content.
const CONTENT: f64 = 200.0;

/// A decorated sliver labelled `decorated` painting `decoration` at `position`.
fn decorated(decoration: BoxDecoration, position: DecorationPosition) -> TreeNode {
    sliver_node(RenderDecoratedSliver::new(decoration).with_position(position)).label("decorated")
}

/// A plain blue decoration.
fn blue() -> BoxDecoration {
    BoxDecoration::with_color(BLUE)
}

/// A sliver adapting a red box `main` long and `cross` across, labelled `content`.
fn content(axis: AxisDirection, main: f64, cross: f64) -> TreeNode {
    let size = sized(axis, main, cross);
    sliver_node(RenderSliverToBoxAdapter::new())
        .child(box_node(RenderColoredBox::red(size.width, size.height)).label("content"))
}

/// The draw commands the decorated sliver and its subtree recorded.
fn drawn(run: &FrameRun) -> DrawList {
    run.draw_commands(run.id("decorated"))
}

/// The rectangles the decoration's fill covers: every blue rectangle drawn.
fn blue_rects(list: &DrawList) -> Vec<Rect> {
    list.rects()
        .into_iter()
        .filter(|(_, color)| *color == BLUE)
        .map(|(rect, _)| rect)
        .collect()
}

/// The rectangle of each command the frame drew in blue, or with a shader, anywhere: what a
/// decoration that should paint nothing would leave.
fn decoration_commands(run: &FrameRun) -> usize {
    run.draw_list().count(|op| match op {
        DrawOp::Rect { paint, .. } | DrawOp::RRect { paint, .. } => {
            paint.color == BLUE || paint.shader.is_some()
        }
        DrawOp::Shadow { .. } | DrawOp::ImageRegion { .. } | DrawOp::DRRect { .. } => true,
        _ => false,
    })
}

/// Each rounded rectangle drawn, placed in the root's coordinates.
fn rrects(list: &DrawList) -> Vec<RRect> {
    list.iter()
        .filter_map(|command| match &command.op {
            DrawOp::RRect { rrect, .. } => {
                let mut placed = *rrect;
                placed.rect = command.transform.transform_rect(&rrect.rect);
                Some(placed)
            }
            _ => None,
        })
        .collect()
}

/// The outer edge of each ring a uniform border is drawn as, placed in the root's coordinates.
fn borders(list: &DrawList) -> Vec<Rect> {
    list.iter()
        .filter_map(|command| match &command.op {
            DrawOp::DRRect { rrects, .. } => Some(
                command
                    .transform
                    .transform_rect(&command.payload(*rrects).outer.rect),
            ),
            _ => None,
        })
        .collect()
}

/// The rectangle each shadow's silhouette covers, placed in the root's coordinates.
fn shadows(list: &DrawList) -> Vec<Rect> {
    list.iter()
        .filter_map(|command| match &command.op {
            DrawOp::Shadow { path, .. } => Some(
                command
                    .transform
                    .transform_rect(&command.payload(*path).rrect_hint()?.rect),
            ),
            _ => None,
        })
        .collect()
}

/// The destination of each image region drawn, placed in the root's coordinates.
fn images(list: &DrawList) -> Vec<Rect> {
    list.iter()
        .filter_map(|command| match &command.op {
            DrawOp::ImageRegion { region, .. } => Some(
                command
                    .transform
                    .transform_rect(&command.payload(*region).dst),
            ),
            _ => None,
        })
        .collect()
}

/// The ends of each linear gradient a rectangle is filled with, in the root's coordinates.
fn gradients(list: &DrawList) -> Vec<(Rect, (f64, f64), (f64, f64))> {
    list.iter()
        .filter_map(|command| match &command.op {
            DrawOp::Rect { rect, paint } => match &paint.shader {
                Some(Shader::LinearGradient { from, to, .. }) => Some((
                    command.transform.transform_rect(rect),
                    command.transform.transform_point(from.dx, from.dy),
                    command.transform.transform_point(to.dx, to.dy),
                )),
                _ => None,
            },
            _ => None,
        })
        .collect()
}

/// The decorated rows' content and the filler after it, the viewport scrolled to `pixels`.
fn scrolled(axis: AxisDirection, pixels: f64, decoration: BoxDecoration) -> FrameRun {
    frame(
        axis,
        viewport(
            axis,
            pixels,
            [
                decorated(decoration, DecorationPosition::Background)
                    .child(content(axis, CONTENT, CROSS)),
                filler(axis, 300.0),
            ],
        ),
    )
}

/// A decorated sliver's decoration covers the child's whole scroll extent, from where its
/// leading edge is now, scrolled off or not, across the viewport, in every axis direction: the
/// fill, a gradient whose ends lie at the content's real ends, a box shadow cast by that
/// rectangle, and an image fitted into it. A child that claims a narrower cross axis takes the
/// narrow extent, and a group of slivers is covered as one.
pub(super) fn harness_decorated_sliver_covers_its_whole_scroll_extent() {
    for axis in AXES {
        for pixels in [0.0, 30.0, 150.0] {
            let case = format!("{axis:?} at {pixels}");
            let whole = physical(axis, (-pixels, CONTENT - pixels), (0.0, CROSS));
            let run = scrolled(axis, pixels, blue());
            assert_eq!(blue_rects(&drawn(&run)), vec![whole], "{case}: the fill");
            assert_eq!(
                seam::layout(run.owner())
                    .lines()
                    .filter(|line| line.contains("RenderDecoratedSliver"))
                    .count(),
                1,
                "{case}: premise: one decorated sliver"
            );

            // A vertical gradient along the main axis from its leading end to its trailing one.
            let (begin, end) = match axis {
                AxisDirection::TopToBottom => (Alignment::TOP_CENTER, Alignment::BOTTOM_CENTER),
                AxisDirection::BottomToTop => (Alignment::BOTTOM_CENTER, Alignment::TOP_CENTER),
                AxisDirection::LeftToRight => (Alignment::CENTER_LEFT, Alignment::CENTER_RIGHT),
                AxisDirection::RightToLeft => (Alignment::CENTER_RIGHT, Alignment::CENTER_LEFT),
            };
            let gradient = BoxDecoration::with_gradient(Gradient::Linear(LinearGradient::new(
                begin,
                end,
                vec![Color::WHITE, BLUE],
                None,
                TileMode::Clamp,
            )));
            let run = scrolled(axis, pixels, gradient);
            let leading = at(axis, -pixels, CROSS / 2.0);
            let trailing = at(axis, CONTENT - pixels, CROSS / 2.0);
            assert_eq!(
                gradients(&drawn(&run)),
                vec![(whole, (leading.x, leading.y), (trailing.x, trailing.y))],
                "{case}: the gradient runs from the content's start to its end"
            );

            let shadow = blue().set_box_shadow(Some(vec![BoxShadow::new(
                Color::BLACK,
                Offset::ZERO,
                4.0,
                2.0,
            )]));
            let run = scrolled(axis, pixels, shadow);
            assert_eq!(
                shadows(&drawn(&run)),
                vec![whole.inflate(2.0, 2.0)],
                "{case}: the shadow is cast by the whole rectangle"
            );

            let image = BoxDecoration::with_image(
                DecorationImage::new(Image::from_rgba8(2, 2, [0, 0, 255, 255].repeat(4)))
                    .with_fit(BoxFit::Fill),
            );
            let run = scrolled(axis, pixels, image);
            assert_eq!(
                images(&drawn(&run)),
                vec![whole],
                "{case}: the image is fitted into the whole rectangle"
            );
        }

        // A child that claims a narrower cross axis than the viewport's.
        let run = frame(
            axis,
            viewport(
                axis,
                0.0,
                [decorated(blue(), DecorationPosition::Background).child(
                    sliver_node(
                        RenderSliverConstrainedCrossAxis::try_new(40.0)
                            .expect("a finite nonnegative limit"),
                    )
                    .child(content(axis, 60.0, 40.0)),
                )],
            ),
        );
        assert_eq!(
            blue_rects(&drawn(&run)),
            vec![physical(axis, (0.0, 60.0), (0.0, 40.0))],
            "{axis:?}: a narrowed cross axis"
        );

        // A group of two slivers, scrolled into the first.
        let run = frame(
            axis,
            viewport(
                axis,
                20.0,
                [
                    decorated(blue(), DecorationPosition::Background).child(
                        sliver_node(RenderSliverMainAxisGroup::new())
                            .child(filler(axis, 50.0))
                            .child(filler(axis, 70.0)),
                    ),
                    filler(axis, 300.0),
                ],
            ),
        );
        assert_eq!(
            blue_rects(&drawn(&run)),
            vec![physical(axis, (-20.0, 100.0), (0.0, CROSS))],
            "{axis:?}: a group is covered as one"
        );
    }
}

/// A leaf sliver that reports `geometry` and paints a red rectangle over its paint extent.
#[derive(Debug)]
struct PaintingSliver {
    geometry: SliverGeometry,
}

impl Inspect for PaintingSliver {
    fn kind(&self) -> &'static str {
        "PaintingSliver"
    }

    fn inspect(&self, _out: &mut Fields<'_>) {}
}

impl RenderSliver for PaintingSliver {
    type Arity = Leaf;
    type ParentData = SliverPhysicalParentData;

    fn perform_layout(
        &mut self,
        _ctx: &mut SliverLayoutContext<'_, Leaf, SliverPhysicalParentData>,
    ) -> RenderResult<SliverGeometry> {
        Ok(self.geometry)
    }

    fn paint(&self, ctx: &mut PaintContext<'_, Leaf>) {
        let paint = flui_painting::paint::Paint::fill(Color::RED);
        ctx.canvas()
            .draw_rect(Rect::from_ltwh(0.0, 0.0, 10.0, 10.0), &paint);
    }
}

/// The decoration of a child whose maximum paint extent is infinite is bounded by the cache the
/// child reports: it starts at minus the scroll offset and runs `scroll_offset + cache_extent +
/// cache_origin`. Under a parent that hands on an infinite cross axis the rectangle is not
/// finite, so the child is painted without its decoration.
pub(super) fn harness_decorated_sliver_over_an_unbounded_list_is_finite() {
    for axis in AXES {
        let seen = Rc::new(RefCell::new(None));
        let run = frame(
            axis,
            viewport(
                axis,
                50.0,
                [sliver_node(RenderDecoratedSliver::new(blue()))
                    .label("decorated")
                    .child(
                        sliver_node(EndlessSliver {
                            constraints: seen.clone(),
                        })
                        .label("endless"),
                    )],
            ),
        );
        let constraints = seen.borrow().expect("the child was laid out");
        let geometry = run.sliver_geometry(run.id("endless"));
        let length = constraints.scroll_offset + geometry.cache_extent + constraints.cache_origin;
        assert!(
            length.is_finite() && length > MAIN,
            "{axis:?}: premise: {length}"
        );
        assert_eq!(
            blue_rects(&drawn(&run)),
            vec![physical(axis, (-50.0, length - 50.0), (0.0, CROSS))],
            "{axis:?}: the decoration ends where the cache does"
        );

        let run = frame(
            axis,
            viewport(
                axis,
                0.0,
                [sliver_node(UnboundedCrossAxisSliver).child(
                    sliver_node(RenderDecoratedSliver::new(blue()))
                        .label("decorated")
                        .child(
                            sliver_node(PaintingSliver {
                                geometry: SliverGeometry::new(60.0, 60.0, 0.0),
                            })
                            .label("painting"),
                        ),
                )],
            ),
        );
        assert!(
            seam::layout(run.owner()).contains("decoration_rect=none"),
            "{axis:?}: no rectangle is kept:\n{}",
            seam::layout(run.owner())
        );
        let list = drawn(&run);
        assert!(blue_rects(&list).is_empty(), "{axis:?}: no decoration");
        assert_eq!(
            list.rects().len(),
            1,
            "{axis:?}: the child is painted without it"
        );
    }
}

/// A decorated sliver whose child is not visible paints no decoration: a child scrolled past,
/// one after the viewport that the cache reaches, one of zero extent and no child at all.
pub(super) fn harness_decorated_sliver_paints_nothing_when_its_child_is_invisible() {
    for axis in AXES {
        let cases: [(&str, f64, Vec<TreeNode>); 4] = [
            (
                "scrolled past",
                250.0,
                vec![
                    decorated(blue(), DecorationPosition::Background)
                        .child(content(axis, CONTENT, CROSS)),
                    filler(axis, 400.0),
                ],
            ),
            (
                "after the viewport, in the cache",
                0.0,
                vec![
                    filler(axis, 150.0),
                    decorated(blue(), DecorationPosition::Foreground)
                        .child(content(axis, 50.0, CROSS)),
                ],
            ),
            (
                "of zero extent",
                0.0,
                vec![
                    sliver_node(RenderDecoratedSliver::new(blue()))
                        .label("decorated")
                        .child(content(axis, 0.0, CROSS)),
                    filler(axis, 400.0),
                ],
            ),
            (
                "without a child",
                0.0,
                vec![
                    decorated(blue(), DecorationPosition::Background),
                    filler(axis, 400.0),
                ],
            ),
        ];
        for (case, pixels, slivers) in cases {
            let run = frame(axis, viewport(axis, pixels, slivers));
            let geometry = run.sliver_geometry(run.id("decorated"));
            assert!(!geometry.visible, "{axis:?} {case}: premise");
            assert_eq!(decoration_commands(&run), 0, "{axis:?} {case}: painted");
        }
    }
}

/// Every corner `radius` long.
fn rounded(radius: f64) -> BoxDecoration {
    blue().set_border_radius(Some(BorderRadius::all(Radius::circular(radius))))
}

/// A rounded decoration's corners and a border's edges lie at the sliver's real start and end,
/// not at the edge of the visible slice, in every axis direction (flutter/flutter#107498): the
/// rounded rectangle drawn is the whole content, partly scrolled off.
pub(super) fn harness_decorated_sliver_rounds_its_real_ends_not_the_visible_slice() {
    for axis in AXES {
        for pixels in [0.0, 50.0, 150.0] {
            let case = format!("{axis:?} at {pixels}");
            let whole = physical(axis, (-pixels, CONTENT - pixels), (0.0, CROSS));
            let run = frame(
                axis,
                viewport(
                    axis,
                    pixels,
                    [
                        sliver_node(RenderDecoratedSliver::new(rounded(10.0)))
                            .label("decorated")
                            .child(content(axis, CONTENT, CROSS)),
                        filler(axis, 300.0),
                    ],
                ),
            );
            let expected = RRect::from_rect_circular(whole, 10.0);
            assert_eq!(rrects(&drawn(&run)), vec![expected], "{case}: the corners");

            let border = blue().set_border(Some(Border::all(BorderSide::new(
                Color::BLACK,
                2.0,
                BorderStyle::Solid,
            ))));
            let run = scrolled(axis, pixels, border);
            assert_eq!(
                borders(&drawn(&run)),
                vec![whole],
                "{case}: the border's outer edge is the whole content"
            );
        }
    }
}

/// A pinned header inside a decorated sliver, then a filler, in a viewport scrolled to
/// `pixels` by a position that may leave its extents; the header's box is labelled `pinned`.
fn pinned_run(axis: AxisDirection, pixels: f64, header: TreeNode) -> FrameRun {
    let cross = if axis.axis() == Axis::Vertical {
        AxisDirection::LeftToRight
    } else {
        AxisDirection::TopToBottom
    };
    let (position, writer) = ScrollPosition::with_writer(0.0);
    let mut run = RenderTester::mount(
        box_node(RenderViewport::with_offset(axis, cross, position))
            .label("viewport")
            .child(decorated(blue(), DecorationPosition::Background).child(header))
            .child(filler(axis, 300.0)),
    )
    .with_size(sized(axis, MAIN, CROSS))
    .run_frame();
    writer.set_pixels(pixels, OffsetWriteCause::UserInput);
    let viewport = run.id("viewport");
    run.update::<RenderViewport<ScrollPosition>>(viewport, |_| {});
    run.pump();
    run
}

/// Where the box labelled `pinned` is painted: its red rectangle.
fn pinned_box(run: &FrameRun) -> Rect {
    let list = run.draw_commands(run.id("pinned"));
    let [(rect, _)] = <[(Rect, Color); 1]>::try_from(list.rects()).unwrap_or_else(|_| {
        panic!(
            "the pinned box paints one rectangle: {:?}\n{}",
            run.draw_list(),
            seam::layout(run.owner())
        )
    });

    rect
}

/// A decoration around a pinned child follows it (flutter/flutter#179801): overscrolled before
/// the start and past the end, at rest and scrolled so the child pins, in every axis direction,
/// the decoration covers what the pinned child paints, a header that stretches into the
/// overscroll included.
pub(super) fn harness_decorated_sliver_around_a_pinned_child_follows_it() {
    const HEADER: f64 = 30.0;
    for axis in AXES {
        let size = sized(axis, HEADER, CROSS);
        // The viewport holds 330 of content in 100, so 230 is its end.
        for pixels in [-20.0, 0.0, 60.0, 250.0] {
            let case = format!("{axis:?} child-sized header at {pixels}");
            let header = sliver_node(RenderPinnedHeaderSliver::new(HeaderFrameRecord::new()))
                .child(box_node(RenderColoredBox::red(size.width, size.height)).label("pinned"));
            let run = pinned_run(axis, pixels, header);
            let painted = pinned_box(&run);
            assert_eq!(
                painted,
                physical(axis, (0.0, HEADER), (0.0, CROSS)),
                "{case}: premise: the header is at the leading edge"
            );
            assert_eq!(
                blue_rects(&drawn(&run)),
                vec![painted],
                "{case}: the decoration covers the header"
            );
            assert!(
                hits(&run, "pinned", at(axis, HEADER / 2.0, CROSS / 2.0)),
                "{case}: the header is hit through the decorated sliver"
            );
        }

        // A persistent header that stretches by the overscroll before its start.
        for pixels in [-20.0, 0.0, 60.0, 250.0] {
            let case = format!("{axis:?} stretching header at {pixels}");
            let header = sliver_node(
                RenderSliverPinnedPersistentHeader::new(HEADER, HEADER).with_stretch_configuration(
                    flui_objects::OverScrollHeaderStretchConfiguration::new(100.0, None),
                ),
            )
            .child(
                // The header lets its child take up to its extent and the stretch: the box takes
                // all of it.
                box_node(RenderDecoratedBox::new(BoxDecoration::with_color(
                    Color::RED,
                )))
                .label("pinned")
                .child(box_node(RenderSizedBox::new(
                    Some(f64::INFINITY),
                    Some(f64::INFINITY),
                ))),
            );
            let run = pinned_run(axis, pixels, header);
            let painted = pinned_box(&run);
            let stretched = HEADER + (-pixels).max(0.0);
            assert_eq!(
                painted,
                physical(axis, (0.0, stretched), (0.0, CROSS)),
                "{case}: premise: the header stretches into the overscroll"
            );
            assert_eq!(
                blue_rects(&drawn(&run)),
                vec![painted],
                "{case}: the decoration covers the stretched header"
            );
        }
    }
}

/// The decoration paints behind the child or in front of it as its position says, and a
/// mounted sliver repaints a new position or decoration: the old decoration's commands are gone,
/// an image decoration that replaces a colour draws its image over the same rectangle, and an
/// unchanged value asks for nothing. The decoration takes no hit of its own.
pub(super) fn harness_decorated_sliver_paints_where_its_position_says() {
    for axis in AXES {
        let run = |position: DecorationPosition| {
            frame(
                axis,
                viewport(
                    axis,
                    0.0,
                    [decorated(blue(), position).child(content(axis, 60.0, CROSS))],
                ),
            )
        };
        let colors = |run: &FrameRun| -> Vec<Color> { drawn(run).colors() };
        assert_eq!(
            colors(&run(DecorationPosition::Background)),
            vec![BLUE, Color::RED],
            "{axis:?}: behind"
        );
        assert_eq!(
            colors(&run(DecorationPosition::Foreground)),
            vec![Color::RED, BLUE],
            "{axis:?}: in front"
        );

        let mut run = run(DecorationPosition::Background);
        let id = run.id("decorated");
        let mut impacts = Vec::new();
        run.update_paint::<RenderDecoratedSliver>(id, |sliver| {
            impacts.push(sliver.set_position(DecorationPosition::Background));
            impacts.push(sliver.set_decoration(blue()));
            impacts.push(sliver.set_position(DecorationPosition::Foreground));
        });
        run.pump();
        assert_eq!(
            impacts,
            vec![
                RenderUpdateImpact::NONE,
                RenderUpdateImpact::NONE,
                RenderUpdateImpact::PAINT
            ],
            "{axis:?}: impacts of a position"
        );
        assert_eq!(
            colors(&run),
            vec![Color::RED, BLUE],
            "{axis:?}: moved in front"
        );

        let image = BoxDecoration::with_image(
            DecorationImage::new(Image::from_rgba8(2, 2, [0, 255, 0, 255].repeat(4)))
                .with_fit(BoxFit::Fill),
        );
        let mut impact = RenderUpdateImpact::NONE;
        run.update_paint::<RenderDecoratedSliver>(id, |sliver| {
            impact = sliver.set_decoration(image.clone());
        });
        run.pump();
        assert_eq!(
            impact,
            RenderUpdateImpact::PAINT,
            "{axis:?}: a new decoration"
        );
        let list = drawn(&run);
        assert!(
            blue_rects(&list).is_empty(),
            "{axis:?}: the old fill is gone"
        );
        assert_eq!(
            images(&list),
            vec![physical(axis, (0.0, 60.0), (0.0, CROSS))],
            "{axis:?}: the new image covers the rectangle"
        );
        let sliver = run
            .owner()
            .render_object::<RenderDecoratedSliver>(id)
            .expect("the decorated sliver");
        assert_eq!(sliver.decoration(), &image, "{axis:?}");
        assert_eq!(
            sliver.position(),
            DecorationPosition::Foreground,
            "{axis:?}"
        );

        // A child that paints but takes no hit, and one that takes every hit: the decoration
        // painted under the point adds no hit of its own.
        for (child, label, hit) in [
            (
                sliver_node(PaintingSliver {
                    geometry: SliverGeometry::new(60.0, 60.0, 0.0),
                })
                .label("painting"),
                "painting",
                false,
            ),
            (fixed(SliverGeometry::new(60.0, 60.0, 0.0)), "fixed", true),
        ] {
            let run = frame(
                axis,
                viewport(
                    axis,
                    0.0,
                    [decorated(blue(), DecorationPosition::Background).child(child)],
                ),
            );
            let point = at(axis, 30.0, CROSS / 2.0);
            assert_eq!(
                blue_rects(&drawn(&run)),
                vec![physical(axis, (0.0, 60.0), (0.0, CROSS))],
                "{axis:?} {label}: premise: the decoration is under the point"
            );
            assert_eq!(
                hits(&run, "decorated", point),
                hit,
                "{axis:?} {label}: the sliver is hit as its child is"
            );
            assert_eq!(hits(&run, label, point), hit, "{axis:?} {label}: premise");
        }
    }
    let line_of = |position: DecorationPosition| {
        let run = frame(
            AxisDirection::TopToBottom,
            viewport(
                AxisDirection::TopToBottom,
                0.0,
                [decorated(blue(), position)],
            ),
        );
        seam::configuration(run.owner())
            .lines()
            .find(|line| line.contains("RenderDecoratedSliver"))
            .expect("the decorated sliver's line")
            .to_owned()
    };
    let background = line_of(DecorationPosition::Background);
    assert!(
        background.contains("position=Background"),
        "the position is printed: {background}"
    );
    let foreground = line_of(DecorationPosition::Foreground);
    assert!(
        foreground.contains("position=Foreground"),
        "a position in front is printed: {foreground}"
    );
}
