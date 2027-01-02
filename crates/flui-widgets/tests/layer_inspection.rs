//! What a widget composites, read off the layers of the frame: the clip, the filter, its lens and its
//! group, and the picture a magnifier casts its shadow with.

use crate::common::{in_window, loosely};
use flui_layer::Layer;
use flui_painting::styling::Color;
use flui_testing::fixture::Constrain;
use flui_testing::scenario::Tester;
use flui_widgets::ColoredBox;

/// `ClipRSuperellipse` composites a superellipse clip of its laid-out box,
/// and a new border radius reaches that layer on update.
#[test]
pub(crate) fn a_superellipse_clip_composites_and_updates_its_radius() {
    use flui_foundation::geometry::{RSuperellipse, Radius, Rect};
    use flui_painting::styling::BorderRadius;
    use flui_widgets::ClipRSuperellipse;

    let clip = |radius: f64| {
        let corner = Radius::circular(radius);
        ClipRSuperellipse::new()
            .border_radius(BorderRadius {
                top_left: corner,
                top_right: corner,
                bottom_right: corner,
                bottom_left: corner,
            })
            .child(ColoredBox::new(Color::rgb(10, 20, 30)))
    };
    let shapes = |t: &mut Tester| {
        t.frame().read_layers(|layer| match layer {
            Layer::ClipSuperellipse(layer) => Some(layer.clip_superellipse()),
            _ => None,
        })
    };
    let bounds = Rect::from_xywh(0.0, 0.0, 60.0, 40.0);
    let mut t = in_window(clip(12.0), 60, 40);
    t.pump();
    assert_eq!(
        shapes(&mut t),
        [RSuperellipse::from_rect_circular(bounds, 12.0)]
    );

    t.replace_root(clip(4.0));
    assert_eq!(
        shapes(&mut t),
        [RSuperellipse::from_rect_circular(bounds, 4.0)]
    );
    t.finish();
}

/// The lens of a `BackdropFilter` is that of its layer, and goes where the widget lets go of it.
#[test]
pub(crate) fn a_backdrop_filter_hands_its_lens_to_its_layer() {
    use flui_painting::paint::{FilterLength, GlassLens, ImageFilter};
    use flui_widgets::{BackdropFilter, SizedBox};

    let glass = |lens: Option<GlassLens>| {
        let filter = BackdropFilter::new(ImageFilter::blur(FilterLength::new(4.0)));
        lens.map_or(filter.clone(), |lens| filter.lens(lens))
            .child(SizedBox::new(60.0, 10.0))
    };
    let lens_of = |t: &mut Tester| {
        t.frame().read_layers(|layer| match layer {
            Layer::BackdropFilter(layer) => Some(layer.lens().cloned()),
            _ => None,
        })
    };
    let lens = GlassLens::new(5.0).depth(FilterLength::new(9.0));
    let mut t = in_window(glass(Some(lens)), 60, 10);
    t.pump();
    assert_eq!(lens_of(&mut t), [Some(lens.into())]);
    t.replace_root(glass(None));
    assert_eq!(lens_of(&mut t), [None]);
    t.finish();
}

/// Grouped filters under one `BackdropGroup` share its identity, which stays
/// the same across a rebuild; an ungrouped filter, or a grouped one with no
/// group above it, samples the live backdrop.
#[test]
pub(crate) fn backdrop_filters_in_one_group_share_a_stable_identity() {
    use flui_painting::paint::{FilterLength, ImageFilter};
    use flui_view::ViewExt;
    use flui_widgets::{BackdropFilter, BackdropGroup, Column, SizedBox};

    let pane = |grouped: bool| {
        let filter = BackdropFilter::new(ImageFilter::blur(FilterLength::new(4.0)));
        let filter = if grouped { filter.grouped() } else { filter };
        filter.child(SizedBox::new(60.0, 10.0))
    };
    let scene = |blur: f64| {
        Column::new(vec![
            BackdropGroup::new(Column::new(vec![
                pane(true).boxed(),
                pane(true).boxed(),
                pane(false).boxed(),
                BackdropFilter::new(ImageFilter::blur(FilterLength::new(blur)))
                    .grouped()
                    .child(SizedBox::new(60.0, 10.0))
                    .boxed(),
            ]))
            .boxed(),
            pane(true).boxed(),
        ])
    };
    let groups = |t: &mut Tester| {
        t.frame().read_layers(|layer| match layer {
            Layer::BackdropFilter(layer) => Some(layer.group().cloned()),
            _ => None,
        })
    };

    let mut t = in_window(scene(4.0), 60, 100);
    t.pump();
    let first = groups(&mut t);
    let shared = first[0].clone().expect("a grouped filter joins its group");
    assert_eq!(
        first,
        [
            Some(shared.clone()),
            Some(shared.clone()),
            None,
            Some(shared),
            None
        ]
    );

    t.replace_root(scene(6.0));
    assert_eq!(
        groups(&mut t),
        first,
        "rebuilding keeps the group's identity"
    );
    t.finish();
}

/// The inverse transform of the one backdrop transform filter in `laid`'s
/// frame, with the filter's bounds, and the bounds of every clip layer.
fn magnifier_layers(
    t: &mut Tester,
) -> (
    [f64; 6],
    flui_foundation::geometry::Rect<f64>,
    Vec<flui_foundation::geometry::Rect<f64>>,
) {
    use flui_painting::paint::ImageFilter;

    let filters = t.frame().read_layers(|layer| match layer {
        Layer::BackdropFilter(layer) => match layer.filter() {
            ImageFilter::Transform { transform, .. } => {
                Some((transform.inverse_coefficients(), layer.bounds()))
            }
            other => panic!("a magnifier filters with a transform, not {other:?}"),
        },
        _ => None,
    });
    let clips = t.frame().read_layers(|layer| match layer {
        Layer::ClipRect(_) | Layer::ClipRRect(_) | Layer::ClipPath(_) => {
            Some(layer.bounds().expect("a clip has bounds"))
        }
        _ => None,
    });
    assert_eq!(filters.len(), 1, "one loupe: {filters:?}");
    let (inverse, bounds) = filters[0];
    (inverse, bounds, clips)
}

/// A magnifier shows the point its focal offset names at its centre,
/// enlarged by its scale, wherever it is drawn; it clips that to its shape.
#[test]
pub(crate) fn a_magnifier_shows_its_focal_point_at_its_centre_enlarged() {
    use flui_foundation::geometry::{EdgeInsets, Offset, Rect, Size};
    use flui_widgets::{Align, MagnifierScale, MagnifierShape, Padding, RawMagnifier};

    let scene = |shape: MagnifierShape| {
        Align::new(flui_painting::Alignment::TOP_LEFT).child(
            Padding::new(EdgeInsets::new(20.0, 0.0, 0.0, 30.0)).child(
                RawMagnifier::new(
                    Size::new(80.0, 40.0),
                    MagnifierScale::try_new(2.0).expect("a valid scale"),
                )
                .focal_offset(Offset::new(0.0, -30.0))
                .shape(shape),
            ),
        )
    };

    let mut t = loosely(scene(MagnifierShape::Capsule), 200.0);
    t.pump();
    let ([xx, yx, xy, yy, x0, y0], bounds, clips) = magnifier_layers(&mut t);
    let shows = |x: f64, y: f64| (xx * x + xy * y + x0, yx * x + yy * y + y0);
    assert_eq!(bounds, Rect::from_xywh(30.0, 20.0, 80.0, 40.0));
    // The centre (70, 40) shows the point 30 above it; 10 to its right
    // shows 5 to the focal point's right.
    assert_eq!(shows(70.0, 40.0), (70.0, 10.0));
    assert_eq!(shows(80.0, 40.0), (75.0, 10.0));
    assert_eq!(clips, [Rect::from_xywh(30.0, 20.0, 80.0, 40.0)]);

    t.replace_root(Constrain::loose(Size::new(200.0, 200.0)).child(scene(MagnifierShape::Circle)));
    let (_, _, clips) = magnifier_layers(&mut t);
    assert_eq!(
        clips,
        [Rect::from_xywh(50.0, 20.0, 40.0, 40.0)],
        "a circle is centred and as wide as the shorter side"
    );

    // A parent that gives it another size moves its centre, and the enlargement with it.
    t.finish();
    let mut t = in_window(
        RawMagnifier::new(
            Size::new(80.0, 40.0),
            MagnifierScale::try_new(2.0).expect("a valid scale"),
        )
        .focal_offset(Offset::new(0.0, -30.0)),
        60,
        40,
    );
    t.pump();
    let ([xx, _, _, yy, x0, y0], bounds, _) = magnifier_layers(&mut t);
    assert_eq!(bounds, Rect::from_xywh(0.0, 0.0, 60.0, 40.0));
    assert_eq!((xx * 30.0 + x0, yy * 20.0 + y0), (30.0, -10.0));
    t.finish();
}

/// A magnifier's scale is finite and above zero.
#[test]
pub(crate) fn a_magnifier_scale_is_finite_and_above_zero() {
    use flui_widgets::MagnifierScale;

    for scale in [0.0, -1.5, f64::NAN, f64::INFINITY] {
        assert!(
            MagnifierScale::try_new(scale).is_err(),
            "{scale} is no scale"
        );
    }
    assert_eq!(
        MagnifierScale::try_new(1.25).map(MagnifierScale::get),
        Ok(1.25)
    );
}

/// A magnifier's shadow falls around it and never on the glass, whatever its
/// shape and whatever size its parent gives it: every outer shadow is drawn
/// with the outline of the laid-out glass cut out, then the border and an inset
/// shadow over the enlarged backdrop.
///
/// Red-check: paint the shadows with the border's decoration and no clip cuts
/// the outline out; clip the glass at the requested size and it and the cut
/// differ in the rows laid out at 60 by 40.
/// ```diff
/// src/magnifier.rs
/// +        canvas.restore();
/// +        canvas.save();
///          self.decoration.paint(
/// ```
/// ```diff
/// src/magnifier.rs
/// -        let mut layers = vec![self.clip(size, content)];
/// +        let mut layers = vec![self.clip(self.size, content)];
/// ```
#[test]
pub(crate) fn a_magnifier_casts_its_shadow_around_its_glass() {
    use flui_foundation::geometry::{Offset, RRect, Rect, Size};
    use flui_objects::{RenderClipOval, RenderClipRRect};
    use flui_painting::paint::ClipOp;
    use flui_painting::styling::{BorderSide, BorderStyle, BoxShadow};
    use flui_painting::{BoxShadowSide, DrawOp};
    use flui_rendering::constraints::BoxConstraints;
    use flui_rendering::layout::Mounted;
    use flui_widgets::{MagnifierDecoration, MagnifierScale, MagnifierShape, RawMagnifier};

    let free = BoxConstraints::loose(Size::new(200.0, 200.0));
    let narrow = BoxConstraints::tight(Size::new(60.0, 40.0));
    let tall = BoxConstraints::tight(Size::new(60.0, 100.0));
    let sized = |width: f64, height: f64| Rect::from_xywh(0.0, 0.0, width, height);
    let circle = |x: f64, y: f64, side: f64| {
        RRect::from_rect_circular(Rect::from_xywh(x, y, side, side), side / 2.0)
    };
    let rounded = MagnifierShape::RoundedRect { radius: 6.0 };
    for (constraints, shape, outline) in [
        (free, MagnifierShape::Circle, circle(20.0, 0.0, 40.0)),
        (narrow, MagnifierShape::Circle, circle(10.0, 0.0, 40.0)),
        (tall, MagnifierShape::Circle, circle(0.0, 20.0, 60.0)),
        (
            free,
            rounded,
            RRect::from_rect_circular(sized(80.0, 40.0), 6.0),
        ),
        (
            narrow,
            rounded,
            RRect::from_rect_circular(sized(60.0, 40.0), 6.0),
        ),
        (
            free,
            MagnifierShape::Capsule,
            RRect::from_rect_circular(sized(80.0, 40.0), 20.0),
        ),
        (
            tall,
            MagnifierShape::Capsule,
            RRect::from_rect_circular(sized(60.0, 100.0), 30.0),
        ),
    ] {
        let magnifier = RawMagnifier::new(
            Size::new(80.0, 40.0),
            MagnifierScale::try_new(2.0).expect("a valid scale"),
        )
        .shape(shape)
        .decoration(
            MagnifierDecoration::new()
                .border(BorderSide::new(Color::RED, 1.0, BorderStyle::Solid))
                .shadow(BoxShadow::new(
                    Color::BLACK,
                    Offset::new(0.0, 2.0),
                    6.0,
                    0.0,
                ))
                .shadow(BoxShadow::inner(Color::BLUE, Offset::ZERO, 4.0, 0.0)),
        );
        let mut t = Tester::mount(Constrain::new(constraints).child(magnifier));
        t.pump();
        let glass = if shape == MagnifierShape::Circle {
            let ovals = t
                .frame()
                .read_all::<Mounted<RenderClipOval>, _>(|clip| clip.configuration().shape().0);
            assert_eq!(ovals.len(), 1, "one glass");
            ovals[0].1
        } else {
            let glass = t
                .frame()
                .only::<Mounted<RenderClipRRect>>()
                .expect("one glass");
            glass.size.map(|size| sized(size.width, size.height))
        };
        let what = format!("{shape:?} under {constraints:?}");
        assert_eq!(glass, Some(outline.rect), "{what}: the glass");
        let list = t.frame().draw_list();
        let mut cut = None;
        let mut drawn = Vec::new();
        for command in &list {
            match &command.op {
                DrawOp::ClipRRect {
                    rrect,
                    clip_op: ClipOp::Difference,
                    ..
                } => cut = Some(*command.payload(*rrect)),
                DrawOp::ClipPath {
                    path,
                    clip_op: ClipOp::Difference,
                    ..
                } => {
                    cut = command
                        .payload(*path)
                        .oval_hint()
                        .map(|bounds| circle(bounds.left(), bounds.top(), bounds.width()));
                }
                DrawOp::Restore => cut = None,
                DrawOp::BoxShadow { side, color, .. } => {
                    let outer = *side == BoxShadowSide::Outer;
                    drawn.push((outer, *color, cut));
                }
                _ => {}
            }
        }
        assert_eq!(
            drawn,
            [
                (true, Color::BLACK, Some(outline)),
                (false, Color::BLUE, None)
            ],
            "{what}"
        );
        t.finish();
    }
}

/// The ring a sharp shadow leaves around a round magnifier has one centre: the
/// shadow is the circle and the glass is cut out of it as the circle's own
/// path, which a renderer both draws and clips where they stand (ADR-0425 §4).
///
/// Red-check: cut the glass out with `clip_rrect_with`, which a renderer fits
/// to the device grid, and no path cuts the shadow.
/// ```diff
/// src/magnifier.rs
/// -            (BoxShape::Circle, _) => canvas.clip_path_with(
/// -                &Path::circle(rect.center(), size.width.min(size.height) / 2.0),
/// +            (BoxShape::Circle, _) => canvas.clip_rrect_with(
/// +                {
/// +                    let r = Radius::circular(size.width.min(size.height) / 2.0);
/// +                    RRect::from_rect_and_corners(rect, r, r, r, r)
/// +                },
/// ```
#[test]
pub(crate) fn a_round_magnifier_and_its_sharp_shadow_share_a_centre() {
    use flui_foundation::geometry::{Offset, Point, Rect, Size};
    use flui_painting::DrawOp;
    use flui_painting::paint::ClipOp;
    use flui_painting::styling::BoxShadow;
    use flui_widgets::{MagnifierDecoration, MagnifierScale, RawMagnifier};

    let ring = BoxShadow::new(Color::BLACK, Offset::ZERO, 0.0, 2.0);
    let magnifier = RawMagnifier::new(
        Size::new(41.0, 40.0),
        MagnifierScale::try_new(2.0).expect("a valid scale"),
    )
    .decoration(MagnifierDecoration::new().shadow(ring));
    let mut t = Tester::mount(Constrain::loose(Size::new(200.0, 200.0)).child(magnifier));
    t.pump();
    let list = t.frame().draw_list();
    let cuts: Vec<_> = list
        .iter()
        .filter_map(|command| match &command.op {
            DrawOp::ClipPath {
                path,
                clip_op: ClipOp::Difference,
                ..
            } => Some(command.payload(*path).oval_hint()),
            DrawOp::ClipRRect {
                clip_op: ClipOp::Difference,
                ..
            } => Some(None),
            _ => None,
        })
        .collect();
    let shadows: Vec<_> = list
        .iter()
        .filter_map(|command| match &command.op {
            DrawOp::Circle { center, radius, .. } => Some((*center, *radius)),
            _ => None,
        })
        .collect();
    assert_eq!(cuts, [Some(Rect::from_xywh(0.5, 0.0, 40.0, 40.0))]);
    assert_eq!(shadows, [(Point::new(20.5, 20.0), 22.0)]);
    t.finish();
}

/// A mounted magnifier rebuilt with other shadows draws them: the same size
/// and shape with another colour, then another offset, then no shadow.
///
/// Red-check: answer `false` from the shadow painter's `should_repaint`, and
/// the first shadow stays in the draw list.
/// ```diff
/// src/magnifier.rs
/// -        (old as &dyn Any).downcast_ref::<Self>() != Some(self)
/// +        false
/// ```
#[test]
pub(crate) fn a_rebuilt_magnifier_casts_its_new_shadow() {
    use flui_foundation::geometry::{Offset, Size};
    use flui_painting::DrawOp;
    use flui_painting::styling::BoxShadow;
    use flui_widgets::{Center, MagnifierDecoration, MagnifierScale, RawMagnifier};

    let casting = |shadow: Option<BoxShadow>| {
        let decoration = MagnifierDecoration::new();
        Center::new().child(
            RawMagnifier::new(
                Size::new(80.0, 40.0),
                MagnifierScale::try_new(2.0).expect("a valid scale"),
            )
            .decoration(match shadow {
                Some(shadow) => decoration.shadow(shadow),
                None => decoration,
            }),
        )
    };
    let shadow = |color, down| BoxShadow::new(color, Offset::new(0.0, down), 6.0, 0.0);
    let first = shadow(Color::BLACK, 2.0);
    let mut t = Tester::mount(casting(Some(first)));
    for next in [
        Some(first),
        Some(shadow(Color::BLUE, 2.0)),
        Some(shadow(Color::BLUE, 5.0)),
        None,
    ] {
        t.replace_root(casting(next));
        t.pump();
        let drawn: Vec<_> = t
            .frame()
            .draw_list()
            .iter()
            .filter_map(|command| match command.op {
                DrawOp::BoxShadow { offset, color, .. } => Some((offset, color)),
                _ => None,
            })
            .collect();
        let expected: Vec<_> = next.iter().map(|cast| (cast.offset, cast.color)).collect();
        assert_eq!(drawn, expected);
    }
    t.finish();
}
