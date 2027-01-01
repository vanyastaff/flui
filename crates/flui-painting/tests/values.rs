//! Paint and text value contracts: CSS weight mapping, radial-gradient focal
//! interpolation and how an arc joins a path.

use flui_foundation::geometry::{Offset, Point, RRect, Rect};
use flui_painting::Alignment;
use flui_painting::paint::{Path, PathCommand};
use flui_painting::styling::{
    Border, BorderRadius, BorderRadiusExt, BorderSide, BorderStyle, BoxDecoration, BoxShadow,
    Color, ColorRamp, ColorStop, Gradient, LinearGradient, RadialGradient, SweepGradient,
};
use flui_painting::typography::FontWeight;

#[test]
pub(crate) fn color_matrix_checks_intermediate_overflow() {
    use flui_painting::paint::ColorMatrix;
    for offset in [0.0, 0.25, 1.0] {
        let mut values = *ColorMatrix::identity().values();
        values[..5].copy_from_slice(&[f32::MAX, f32::MAX, -f32::MAX, -f32::MAX, offset]);
        let matrix = ColorMatrix::new(values);
        assert_eq!(
            matrix.apply([1.0; 4]),
            [offset, 1.0, 1.0, 1.0],
            "finite cancelling terms retain the offset"
        );
    }
}

fn gradient_geometry_extrapolates(through_decoration: bool) {
    let colors = [Color::RED, Color::BLUE];
    let pairs = [
        (
            Gradient::Linear(LinearGradient::new(
                Alignment::CENTER,
                Alignment::CENTER_RIGHT,
                colors,
            )),
            Gradient::Linear(LinearGradient::new(
                Alignment::new(1.0, 2.0),
                Alignment::new(2.0, 2.0),
                colors,
            )),
        ),
        (
            Gradient::Radial(RadialGradient::new(Alignment::CENTER, 0.5, colors)),
            Gradient::Radial(RadialGradient::new(Alignment::new(1.0, 2.0), 1.0, colors)),
        ),
        (
            Gradient::Sweep(SweepGradient::new(Alignment::CENTER, colors).angles(0.25, 1.25)),
            Gradient::Sweep(
                SweepGradient::new(Alignment::new(1.0, 2.0), colors).angles(1.25, 2.25),
            ),
        ),
    ];
    for (a, b) in pairs {
        for (t, expected, expected_radius, expected_angles) in [
            (-0.25, Alignment::new(-0.25, -0.5), 0.375, (0.0, 1.0)),
            (1.25, Alignment::new(1.25, 2.5), 1.125, (1.5, 2.5)),
        ] {
            let mixed = if through_decoration {
                *BoxDecoration::<f64>::lerp(
                    &BoxDecoration::with_gradient(a.clone()),
                    &BoxDecoration::with_gradient(b.clone()),
                    t,
                )
                .gradient
                .expect("interpolated decoration gradient")
            } else {
                Gradient::lerp(&a, &b, t).expect("finite gradient geometry")
            };
            match mixed {
                Gradient::Linear(g) => {
                    assert_eq!(g.begin, expected, "linear begin at {t}");
                    assert_eq!(
                        g.end,
                        Alignment::new(expected.x + 1.0, expected.y),
                        "linear end at {t}"
                    );
                }
                Gradient::Radial(g) => {
                    assert_eq!(g.center, expected, "radial center at {t}");
                    assert_eq!(g.radius, expected_radius, "radial radius at {t}");
                }
                Gradient::Sweep(g) => {
                    assert_eq!(g.center, expected, "sweep center at {t}");
                    assert_eq!(
                        (g.start_angle, g.end_angle),
                        expected_angles,
                        "sweep angles at {t}"
                    );
                }
            }
        }
    }
}

#[test]
pub(crate) fn gradient_geometry_preserves_overshoot() {
    gradient_geometry_extrapolates(false);
}

/// The generic `Lerp` a `Tween<BoxDecoration>` samples moves the color, the
/// corner radius and the shadow together, keeps the exact endpoints, and fades
/// a shadow present on one side only.
#[test]
pub(crate) fn decoration_tween_moves_color_radius_and_shadow() {
    use flui_foundation::geometry::Lerp;
    let shadow = |blur: f64, dx: f64| BoxShadow::new(Color::BLACK, Offset::new(dx, 0.0), blur, 0.0);
    let start = BoxDecoration::with_color(Color::WHITE)
        .set_border_radius(Some(BorderRadius::circular(0.0)))
        .set_box_shadow(Some(vec![shadow(0.0, 0.0)]));
    let end = BoxDecoration::with_color(Color::BLACK)
        .set_border_radius(Some(BorderRadius::circular(8.0)))
        .set_box_shadow(Some(vec![shadow(10.0, -4.0)]));
    assert_eq!(start.lerp_to(&end, 0.0), start);
    assert_eq!(start.lerp_to(&end, 1.0), end);

    let mid = start.lerp_to(&end, 0.5);
    let red = mid.color.expect("both ends fill").red_f32();
    assert!(
        red > 0.0 && red < 1.0,
        "color between white and black: {red}"
    );
    let radius = mid.border_radius.expect("both ends round").top_left.x;
    assert!(radius > 0.0 && radius < 8.0, "radius between: {radius}");
    let mid_shadow = mid.box_shadow.expect("both ends cast")[0];
    assert!(
        mid_shadow.blur_radius > 0.0 && mid_shadow.blur_radius < 10.0,
        "blur between: {mid_shadow:?}"
    );
    assert!(
        mid_shadow.offset.dx < 0.0 && mid_shadow.offset.dx > -4.0,
        "offset between: {mid_shadow:?}"
    );

    let lone = BoxDecoration::<f64>::new().lerp_to(&end, 0.5);
    let faded = lone.box_shadow.expect("the lone shadow fades in")[0];
    assert!(
        faded.blur_radius > 0.0 && faded.blur_radius < 10.0,
        "a lone shadow scales in: {faded:?}"
    );
}

#[test]
pub(crate) fn decoration_gradient_geometry_preserves_overshoot() {
    gradient_geometry_extrapolates(true);
    let populated = BoxDecoration::with_color(Color::RED)
        .set_border(Some(Border::all(BorderSide::new(
            Color::BLACK,
            2.0,
            BorderStyle::Solid,
        ))))
        .set_border_radius(Some(BorderRadius::circular(4.0)))
        .set_box_shadow(Some(vec![BoxShadow::new(
            Color::BLACK,
            Offset::new(1.0, 2.0),
            3.0,
            1.0,
        )]));
    let linear = Gradient::Linear(LinearGradient::horizontal([Color::RED, Color::BLUE]));
    let radial = Gradient::Radial(RadialGradient::centered(0.5, [Color::RED, Color::BLUE]));
    for (a, b) in [
        (
            populated.clone().set_gradient(Some(linear.clone())),
            BoxDecoration::with_gradient(radial),
        ),
        (populated.clone(), BoxDecoration::new()),
        (populated.set_gradient(Some(linear)), BoxDecoration::new()),
    ] {
        for (t, expected) in [(-0.25, &a), (1.25, &b)] {
            assert_eq!(
                BoxDecoration::lerp(&a, &b, t),
                *expected,
                "exact bounded representation at {t}"
            );
        }
    }
}

#[test]
pub(crate) fn gradient_geometry_rejects_invalid_inputs_before_equal_shortcuts() {
    let colors = [Color::RED, Color::BLUE];
    let mut linear = LinearGradient::horizontal(colors);
    linear.begin.x = f64::INFINITY;
    let mut radial = RadialGradient::centered(0.5, colors);
    radial.radius = -1.0;
    let mut focal = RadialGradient::centered(0.5, colors);
    focal.focal = Some(Alignment::new(f64::INFINITY, 0.0));
    let mut focal_radius = RadialGradient::centered(0.5, colors);
    focal_radius.focal_radius = Some(f64::INFINITY);
    let mut sweep = SweepGradient::centered(colors);
    sweep.end_angle = f64::INFINITY;
    for bad in [
        Gradient::Linear(linear),
        Gradient::Radial(radial),
        Gradient::Radial(focal),
        Gradient::Radial(focal_radius),
        Gradient::Sweep(sweep),
    ] {
        rejects_invalid_gradient(&bad);
    }
    for healthy in [
        Gradient::Linear(LinearGradient::horizontal([Color::RED, Color::BLUE])),
        Gradient::Radial(RadialGradient::centered(0.5, [Color::RED, Color::BLUE])),
        Gradient::Sweep(SweepGradient::centered([Color::RED, Color::BLUE])),
    ] {
        for t in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert!(
                Gradient::lerp(&healthy, &healthy, t).is_none(),
                "fraction {t}"
            );
        }
        assert!(Gradient::lerp(&healthy, &healthy, 0.5).is_some());
    }
}

#[test]
pub(crate) fn gradient_geometry_checks_intermediate_and_output_overflow() {
    let mut zero_a = SweepGradient::centered([Color::RED, Color::BLUE]);
    zero_a.start_angle = 0.0;
    zero_a.end_angle = 0.5;
    let mut zero_b = zero_a.clone();
    zero_b.start_angle = 4_503_599_627_370_496.0;
    zero_b.end_angle = zero_b.start_angle + 1.0;
    assert!(SweepGradient::lerp(&zero_a, &zero_b, -1.0).is_none());
    let start = BoxDecoration::<f64>::with_gradient(Gradient::Sweep(zero_a));
    let end = BoxDecoration::with_gradient(Gradient::Sweep(zero_b));
    assert_eq!(BoxDecoration::lerp(&start, &end, -1.0), start);
    let large_a = LinearGradient::new(
        Alignment::CENTER,
        Alignment::CENTER_RIGHT,
        [Color::RED, Color::BLUE],
    );
    let mut large_b = large_a.clone();
    large_b.end.x = 2.0;
    assert!(LinearGradient::lerp(&large_a, &large_b, 1e100).is_some());
    let start = BoxDecoration::<f64>::with_gradient(Gradient::Linear(large_a));
    let end = BoxDecoration::with_gradient(Gradient::Linear(large_b));
    let mut canvas = flui_painting::Canvas::new();
    (BoxDecoration::lerp(&start, &end, 1e100)).paint(
        &mut canvas,
        Rect::from_xywh(0.0, 0.0, 100.0, 100.0),
        flui_foundation::geometry::DevicePixelRatio::ONE,
        flui_painting::styling::DecorationPaintOptions::default(),
    );
    let list = canvas.finish();
    let flui_painting::DrawOp::Rect { paint, .. } =
        &list.iter().next().expect("bounded linear fill").op
    else {
        panic!("rect fill");
    };
    let Some(flui_painting::paint::Shader::LinearGradient { to, .. }) = &paint.shader else {
        panic!("linear fill");
    };
    assert_eq!(to.dx, 150.0);
    let linear_a = LinearGradient::new(
        Alignment::CENTER,
        Alignment::CENTER_RIGHT,
        [Color::RED, Color::BLUE],
    );
    let mut linear_b = linear_a.clone();
    linear_b.begin.x = 1.0;
    linear_b.end.x = 2.0;
    let sweep_a = SweepGradient::centered([Color::RED, Color::BLUE]).angles(0.0, 1.0);
    let mut sweep_b = sweep_a.clone();
    sweep_b.start_angle = 1.0;
    sweep_b.end_angle = 2.0;
    for (a, b) in [
        (Gradient::Linear(linear_a), Gradient::Linear(linear_b)),
        (Gradient::Sweep(sweep_a), Gradient::Sweep(sweep_b)),
    ] {
        for t in [1e16, 9_007_199_254_740_994.0] {
            assert!(
                Gradient::lerp(&a, &b, t).is_none(),
                "a unit span distorted by translation must be refused: {b:?}"
            );
            let mixed = BoxDecoration::<f64>::lerp(
                &BoxDecoration::with_gradient(a.clone()),
                &BoxDecoration::with_gradient(b.clone()),
                t,
            );
            assert_eq!(mixed.gradient.as_deref(), Some(&b));
        }
        assert!(Gradient::lerp(&a, &b, 0.3).is_some());
        let mut reversed = b;
        match &mut reversed {
            Gradient::Linear(g) => g.end.x = 0.0,
            Gradient::Sweep(g) => g.end_angle = 0.0,
            Gradient::Radial(_) => unreachable!(),
        }
        assert!(
            Gradient::lerp(&a, &reversed, 0.5).is_some(),
            "an intended zero span remains valid"
        );
    }
    let mut sweep_from = SweepGradient::centered([Color::RED, Color::BLUE]);
    sweep_from.end_angle = 0.0;
    let mut sweep_to = sweep_from.clone();
    sweep_to.end_angle = 1.0;
    for t in [1e100, -1e100] {
        assert!(SweepGradient::lerp(&sweep_from, &sweep_to, t).is_none());
        let from = Gradient::Sweep(sweep_from.clone());
        let to = Gradient::Sweep(sweep_to.clone());
        assert!(Gradient::lerp(&from, &to, t).is_none());
        let mixed = BoxDecoration::<f64>::lerp(
            &BoxDecoration::with_gradient(from),
            &BoxDecoration::with_gradient(to),
            t,
        );
        let Some(Gradient::Sweep(bounded)) = mixed.gradient.map(|gradient| *gradient) else {
            panic!("an unrepresentable sweep must retain its bounded gradient");
        };
        assert_eq!(bounded.start_angle, 0.0);
        assert_eq!(bounded.end_angle, if t > 0.0 { 1.0 } else { 0.0 });
    }
    for span in [f64::from(f32::MAX), -f64::from(f32::MAX)] {
        assert!(SweepGradient::lerp(&sweep_from, &sweep_to, span).is_some());
    }
    let mut large_phase = sweep_from.clone();
    large_phase.start_angle = 1e100;
    large_phase.end_angle = 1e100;
    assert!(SweepGradient::lerp(&large_phase, &large_phase, 0.5).is_some());
    for span in [1e100, -1e100, 1e-100] {
        let mut invalid = sweep_from.clone();
        invalid.end_angle = span;
        assert!(SweepGradient::lerp(&invalid, &invalid, 0.5).is_none());
    }
    let mut linear_a = LinearGradient::horizontal([Color::RED, Color::BLUE]);
    linear_a.begin = Alignment::CENTER;
    linear_a.end = Alignment::CENTER;
    let mut linear_b = linear_a.clone();
    linear_b.begin.x = 1.0;
    linear_b.end.x = -1.0;
    let mut sweep_a = SweepGradient::centered([Color::RED, Color::BLUE]);
    sweep_a.start_angle = 0.0;
    sweep_a.end_angle = 0.0;
    let mut sweep_b = sweep_a.clone();
    sweep_b.start_angle = 1.0;
    sweep_b.end_angle = -1.0;
    for (a, b) in [
        (Gradient::Linear(linear_a), Gradient::Linear(linear_b)),
        (Gradient::Sweep(sweep_a), Gradient::Sweep(sweep_b)),
    ] {
        assert!(
            Gradient::lerp(&a, &b, f64::MAX).is_none(),
            "finite components must not publish an infinite direction or span: {b:?}"
        );
        let mixed = BoxDecoration::<f64>::lerp(
            &BoxDecoration::with_gradient(a),
            &BoxDecoration::with_gradient(b.clone()),
            f64::MAX,
        );
        assert_eq!(mixed.gradient.as_deref(), Some(&b));
        let mut invalid = b;
        match &mut invalid {
            Gradient::Linear(g) => {
                g.begin.x = f64::MAX;
                g.end.x = -f64::MAX;
            }
            Gradient::Sweep(g) => {
                g.start_angle = f64::MAX;
                g.end_angle = -f64::MAX;
            }
            Gradient::Radial(_) => unreachable!(),
        }
        assert!(Gradient::lerp(&invalid, &invalid, 0.5).is_none());
    }
    let colors = [Color::RED, Color::BLUE];
    let mut a = LinearGradient::horizontal(colors);
    let mut b = a.clone();
    a.begin.x = -f64::MAX;
    b.begin.x = f64::MAX;
    let Gradient::Linear(midpoint) = Gradient::lerp(
        &Gradient::Linear(a.clone()),
        &Gradient::Linear(b.clone()),
        0.5,
    )
    .expect("opposite finite extremes have a finite midpoint") else {
        panic!("linear interpolation must remain linear");
    };
    assert_eq!(midpoint.begin.x, 0.0);
    assert!(
        Gradient::lerp(
            &Gradient::Linear(a.clone()),
            &Gradient::Linear(b.clone()),
            2.0
        )
        .is_none()
    );
    let mixed = BoxDecoration::<f64>::lerp(
        &BoxDecoration::with_gradient(Gradient::Linear(a)),
        &BoxDecoration::with_gradient(Gradient::Linear(b.clone())),
        2.0,
    );
    assert_eq!(mixed.gradient.as_deref(), Some(&Gradient::Linear(b)));
    let healthy = Gradient::Linear(LinearGradient::horizontal([Color::RED, Color::BLUE]));
    assert!(Gradient::lerp(&healthy, &healthy, 0.5).is_some());
}

#[test]
pub(crate) fn gradient_domains_keep_zero_radii_and_signed_angles() {
    let mut a = RadialGradient::centered(0.5, [Color::RED, Color::BLUE]);
    a.radius = 1.0;
    a.focal_radius = Some(1.0);
    let mut b = a.clone();
    b.radius = 0.0;
    b.focal_radius = Some(0.0);
    let mixed = RadialGradient::lerp(&a, &b, 2.0).expect("finite extrapolated radius");
    assert_eq!(mixed.radius, 0.0);
    assert_eq!(mixed.focal_radius, Some(0.0));
    a.radius = 2.0;
    a.focal_radius = Some(2.0);
    let mixed = RadialGradient::lerp(&a, &b, f64::MAX)
        .expect("negative radius overflow has the finite zero lower bound");
    assert_eq!(mixed.radius, 0.0);
    assert_eq!(mixed.focal_radius, Some(0.0));

    let mut a = SweepGradient::centered([Color::RED, Color::BLUE]);
    a.start_angle = 0.25;
    a.end_angle = 1.25;
    let mut b = a.clone();
    b.start_angle = 1.25;
    b.end_angle = 2.25;
    let mixed = SweepGradient::lerp(&a, &b, -0.5).expect("finite signed angles");
    assert_eq!((mixed.start_angle, mixed.end_angle), (-0.25, 0.75));
}

#[test]
pub(crate) fn radial_overshoot_refuses_coincident_nonzero_circles() {
    for focal_only in [false, true] {
        let mut a = RadialGradient::centered(0.5, [Color::RED, Color::BLUE]);
        let mut b = a.clone();
        if focal_only {
            a.focal = Some(Alignment::CENTER);
            b.focal = Some(Alignment::CENTER_RIGHT);
        } else {
            b.center = Alignment::CENTER_RIGHT;
        }
        assert!(RadialGradient::lerp(&a, &b, 1e100).is_none());
        let start = BoxDecoration::<f64>::with_gradient(Gradient::Radial(a));
        let end = BoxDecoration::with_gradient(Gradient::Radial(b));
        assert_eq!(BoxDecoration::lerp(&start, &end, 1e100), end);
    }
    let mut a = RadialGradient::centered(0.5, [Color::RED, Color::BLUE]);
    a.radius = 1.0;
    a.focal_radius = Some(0.0);
    let mut b = a.clone();
    b.radius = 2.0;
    b.focal_radius = Some(1.0);
    assert!(RadialGradient::lerp(&a, &b, 9_007_199_254_740_994.0).is_none());
    let start = BoxDecoration::<f64>::with_gradient(Gradient::Radial(a));
    let end = BoxDecoration::with_gradient(Gradient::Radial(b));
    assert_eq!(
        BoxDecoration::lerp(&start, &end, 9_007_199_254_740_994.0),
        end
    );
    let mut infinite_offset = RadialGradient::centered(0.5, [Color::RED, Color::BLUE]);
    infinite_offset.center.x = -f64::MAX;
    infinite_offset.focal = Some(Alignment::new(f64::MAX, 0.0));
    assert!(RadialGradient::lerp(&infinite_offset, &infinite_offset, 0.5).is_none());
    for axis in [true, false] {
        let mut a = RadialGradient::centered(0.5, [Color::RED, Color::BLUE]);
        a.focal = Some(if axis {
            Alignment::CENTER_RIGHT
        } else {
            Alignment::BOTTOM_CENTER
        });
        let mut b = a.clone();
        b.center = a.focal.expect("configured focal");
        b.focal = Some(if axis {
            Alignment::new(2.0, 0.0)
        } else {
            Alignment::new(0.0, 2.0)
        });
        assert!(RadialGradient::lerp(&a, &b, 9_007_199_254_740_992.0).is_none());
        let start = BoxDecoration::<f64>::with_gradient(Gradient::Radial(a));
        let end = BoxDecoration::with_gradient(Gradient::Radial(b));
        assert_eq!(
            BoxDecoration::lerp(&start, &end, 9_007_199_254_740_992.0),
            end
        );
    }
    for focal_radius in [false, true] {
        let mut a = RadialGradient::centered(0.5, [Color::RED, Color::BLUE]);
        let mut b = a.clone();
        if focal_radius {
            a.focal_radius = Some(1.0);
            b.focal_radius = Some(2.0);
        } else {
            a.radius = 1.0;
            b.radius = 2.0;
        }
        for (start, end, t) in [(&a, &b, 1e100), (&b, &a, -1e100)] {
            assert!(RadialGradient::lerp(start, end, t).is_none());
            let start = BoxDecoration::<f64>::with_gradient(Gradient::Radial(start.clone()));
            let end = BoxDecoration::with_gradient(Gradient::Radial(end.clone()));
            let mixed = BoxDecoration::lerp(&start, &end, t);
            assert_eq!(&mixed, if t < 0.0 { &start } else { &end });
            let mut canvas = flui_painting::Canvas::new();
            mixed.paint(
                &mut canvas,
                Rect::from_ltrb(0.0, 0.0, 100.0, 100.0),
                flui_foundation::geometry::DevicePixelRatio::ONE,
                flui_painting::styling::DecorationPaintOptions::default(),
            );
            let list = canvas.finish();
            let flui_painting::DrawOp::Rect { paint, .. } =
                &list.iter().next().expect("painted bounded gradient").op
            else {
                panic!("rectangular decoration must paint a rect");
            };
            let Some(flui_painting::paint::Shader::RadialGradient {
                radius,
                focal_radius: resolved_focal_radius,
                ..
            }) = &paint.shader
            else {
                panic!("radial decoration must record a radial shader");
            };
            assert_eq!(*radius, if focal_radius { 50.0 } else { 200.0 });
            assert_eq!(*resolved_focal_radius, focal_radius.then_some(200.0));
        }
    }
    let mut oversized = RadialGradient::centered(0.5, [Color::RED, Color::BLUE]);
    oversized.radius = 1e100;
    assert!(RadialGradient::lerp(&oversized, &oversized, 0.5).is_none());
    oversized.radius = f64::from(f32::MAX);
    assert!(RadialGradient::lerp(&oversized, &oversized, 0.5).is_some());
    oversized.radius = 1e40;
    assert_eq!(
        RadialGradient::lerp(&oversized, &oversized, 0.5),
        Some(oversized.clone())
    );
    let decoration = BoxDecoration::<f64>::with_gradient(Gradient::Radial(oversized));
    assert_eq!(
        BoxDecoration::lerp(&decoration, &decoration, 0.5),
        decoration
    );

    for focal in [None, Some(Alignment::CENTER)] {
        let mut coincident = RadialGradient::centered(0.5, [Color::RED, Color::BLUE]);
        coincident.radius = 1.0;
        coincident.focal_radius = Some(1.0);
        coincident.focal = focal;
        assert!(RadialGradient::lerp(&coincident, &coincident, 0.5).is_none());
        let gradient = Gradient::Radial(coincident);
        assert!(Gradient::lerp(&gradient, &gradient, 0.5).is_none());
    }
    let mut a = RadialGradient::centered(0.5, [Color::RED, Color::BLUE]);
    a.radius = 1.0;
    a.focal_radius = Some(0.0);
    let mut b = a.clone();
    b.radius = 2.0;
    b.focal_radius = Some(1.5);
    assert!(RadialGradient::lerp(&a, &b, 2.0).is_none());
    let mixed = BoxDecoration::<f64>::lerp(
        &BoxDecoration::with_gradient(Gradient::Radial(a)),
        &BoxDecoration::with_gradient(Gradient::Radial(b.clone())),
        2.0,
    );
    assert_eq!(mixed.gradient.as_deref(), Some(&Gradient::Radial(b)));
}

fn healthy_gradient_like(gradient: &Gradient) -> Gradient {
    let colors = [Color::RED, Color::BLUE];
    match gradient {
        Gradient::Linear(_) => Gradient::Linear(LinearGradient::horizontal(colors)),
        Gradient::Radial(_) => Gradient::Radial(RadialGradient::centered(0.5, colors)),
        Gradient::Sweep(_) => Gradient::Sweep(SweepGradient::centered(colors)),
    }
}

#[test]
pub(crate) fn gradient_packing_preserves_extrapolated_geometry() {
    let mut sweep = SweepGradient::centered([Color::RED, Color::BLUE]);
    sweep.start_angle = 0.0;
    sweep.end_angle = 1.0;
    let mut moved = sweep.clone();
    moved.center.x = 1.0;
    assert!(
        SweepGradient::lerp(&sweep, &moved, 1e100).is_none(),
        "sweep center packing"
    );
    let mut distant = sweep.clone();
    distant.center.x = 1e40;
    assert_eq!(
        SweepGradient::lerp(&distant, &distant, 0.5),
        Some(distant.clone()),
        "large center can resolve in a small representable box"
    );
    let mut canvas = flui_painting::Canvas::new();
    (BoxDecoration::<f64>::lerp(
        &BoxDecoration::with_gradient(Gradient::Sweep(distant.clone())),
        &BoxDecoration::with_gradient(Gradient::Sweep(distant)),
        0.5,
    ))
    .paint(
        &mut canvas,
        Rect::from_xywh(0.0, 0.0, 1e-20, 1e-20),
        flui_foundation::geometry::DevicePixelRatio::ONE,
        flui_painting::styling::DecorationPaintOptions::default(),
    );
    let list = canvas.finish();
    let flui_painting::DrawOp::Rect { paint, .. } =
        &list.iter().next().expect("small-box sweep fill").op
    else {
        panic!("expected rect fill");
    };
    let Some(flui_painting::paint::Shader::SweepGradient { center, .. }) = &paint.shader else {
        panic!("expected sweep gradient");
    };
    assert_eq!(center.dx, 5e19);
    let linear = LinearGradient::new(
        Alignment::CENTER_LEFT,
        Alignment::new(1e50, 0.0),
        [Color::RED, Color::BLUE],
    );
    assert_eq!(
        LinearGradient::lerp(&linear, &linear, 0.5),
        Some(linear.clone()),
        "large direction can resolve in a small representable box"
    );
    let mut canvas = flui_painting::Canvas::new();
    let endpoint = BoxDecoration::<f64>::with_gradient(Gradient::Linear(linear));
    (BoxDecoration::lerp(&endpoint, &endpoint, 0.5)).paint(
        &mut canvas,
        Rect::from_xywh(0.0, 0.0, 1e-30, 1e-30),
        flui_foundation::geometry::DevicePixelRatio::ONE,
        flui_painting::styling::DecorationPaintOptions::default(),
    );
    let list = canvas.finish();
    let flui_painting::DrawOp::Rect { paint, .. } =
        &list.iter().next().expect("small-box linear fill").op
    else {
        panic!("expected rect fill");
    };
    let Some(flui_painting::paint::Shader::LinearGradient { from, to, .. }) = &paint.shader else {
        panic!("expected linear gradient");
    };
    assert_eq!(from.dx, 0.0);
    assert_eq!(to.dx, 5.000_000_000_000_001e19);

    sweep.start_angle = 6.0;
    sweep.end_angle = 6.1;
    moved = sweep.clone();
    moved.end_angle = 6.05;
    assert!(
        SweepGradient::lerp(&sweep, &moved, 1.999_994).is_none(),
        "sweep packed span distortion"
    );
    assert!(
        SweepGradient::lerp(&sweep, &moved, 0.5).is_some(),
        "bounded small spans remain supported"
    );
    assert_eq!(
        SweepGradient::lerp(&sweep, &sweep, 2.0),
        Some(sweep.clone())
    );
    let mut recolored = sweep.clone();
    recolored.ramp = ColorRamp::from([Color::GREEN, Color::BLACK]);
    assert!(
        SweepGradient::lerp(&sweep, &recolored, 2.0).is_some(),
        "unchanged angles with changed colors"
    );

    let mut radial = RadialGradient::centered(0.5, [Color::RED, Color::BLUE]);
    radial.center = Alignment::CENTER_RIGHT;
    radial.focal = Some(Alignment::CENTER_LEFT);
    radial.focal_radius = Some(0.0);
    radial.radius = 0.5;
    let mut other = radial.clone();
    other.radius = 0.75;
    assert!(
        RadialGradient::lerp(&radial, &other, 1.999_999_96).is_none(),
        "radial quadratic packing"
    );
    radial = RadialGradient::centered(0.5, [Color::RED, Color::BLUE]);
    other = radial.clone();
    other.center.x = 1.0;
    assert!(
        RadialGradient::lerp(&radial, &other, 1e10).is_none(),
        "radial fragment precision"
    );
}

#[test]
pub(crate) fn decoration_gradient_falls_back_after_bounds_scaling() {
    let mut a = LinearGradient::horizontal([Color::RED, Color::BLUE]);
    a.begin = Alignment::CENTER;
    a.end = Alignment::new(0.0, 1.0);
    let mut b = a.clone();
    b.end.y = 2.0;
    let mixed = BoxDecoration::<f64>::lerp(
        &BoxDecoration::with_gradient(Gradient::Linear(a)),
        &BoxDecoration::with_gradient(Gradient::Linear(b)),
        1e10,
    );
    for (height, expected_y) in [(100.0, 5e11 + 100.0), (1e38, 1.5e38)] {
        let mut canvas = flui_painting::Canvas::new();
        mixed.paint(
            &mut canvas,
            Rect::from_xywh(0.0, 0.0, 100.0, height),
            flui_foundation::geometry::DevicePixelRatio::ONE,
            flui_painting::styling::DecorationPaintOptions::default(),
        );
        let list = canvas.finish();
        let flui_painting::DrawOp::Rect { paint, .. } =
            &list.iter().next().expect("gradient fill").op
        else {
            panic!("expected rect fill");
        };
        let Some(flui_painting::paint::Shader::LinearGradient { to, .. }) = &paint.shader else {
            panic!("expected linear gradient");
        };
        assert_eq!(to.dy, expected_y, "resolved gradient at height {height}");
    }
    let mut replacement = LinearGradient::horizontal([Color::RED, Color::BLUE]);
    replacement.begin = Alignment::CENTER;
    replacement.end = Alignment::new(0.0, 3.0);
    let mut direct = mixed.clone();
    direct.gradient = Some(Box::new(Gradient::Linear(replacement.clone())));
    #[cfg(feature = "serde")]
    let restored =
        serde_json::from_value(serde_json::to_value(&mixed).expect("serialize fallback"))
            .expect("restore fallback");
    let setter = mixed.set_gradient(Some(Gradient::Linear(replacement)));
    let mut cases = vec![(direct, 2e38), (setter, 2e38)];
    #[cfg(feature = "serde")]
    cases.push((restored, 1.5e38));
    for (decoration, expected_y) in cases.drain(..) {
        let mut canvas = flui_painting::Canvas::new();
        decoration.paint(
            &mut canvas,
            Rect::from_xywh(0.0, 0.0, 100.0, 1e38),
            flui_foundation::geometry::DevicePixelRatio::ONE,
            flui_painting::styling::DecorationPaintOptions::default(),
        );
        let list = canvas.finish();
        let flui_painting::DrawOp::Rect { paint, .. } =
            &list.iter().next().expect("replacement fill").op
        else {
            panic!("expected rect fill");
        };
        let Some(flui_painting::paint::Shader::LinearGradient { to, .. }) = &paint.shader else {
            panic!("expected linear gradient");
        };
        assert_eq!(to.dy, expected_y, "replacement or serialized fallback");
    }
}

fn rejects_invalid_gradient(bad: &Gradient) {
    let healthy = healthy_gradient_like(bad);
    assert!(Gradient::lerp(bad, &healthy, 0.5).is_none());
    assert!(Gradient::lerp(&healthy, bad, 0.5).is_none());
    assert!(
        Gradient::lerp(bad, bad, 0.5).is_none(),
        "equal invalid inputs"
    );
    let next =
        Gradient::lerp(&healthy, &healthy, 0.5).expect("valid interpolation after rejection");
    assert_eq!(next.ramp(), healthy.ramp());
}

#[test]
pub(crate) fn decoration_gradient_centers_fall_back_after_bounds_scaling() {
    let sweep = SweepGradient::centered([Color::RED, Color::BLUE]);
    let mut moved_sweep = sweep.clone();
    moved_sweep.center.y = 1.0;
    let radial = RadialGradient::centered(0.5, [Color::RED, Color::BLUE]);
    let mut moved_radial = radial.clone();
    moved_radial.center.y = 1.0;
    for (a, b, t, height) in [
        (
            Gradient::Sweep(sweep),
            Gradient::Sweep(moved_sweep),
            1e10,
            1e38,
        ),
        (
            Gradient::Radial(radial),
            Gradient::Radial(moved_radial),
            1e5,
            1e20,
        ),
    ] {
        assert!(
            Gradient::lerp(&a, &b, t).is_some(),
            "unit box remains representable"
        );
        let mixed = BoxDecoration::<f64>::lerp(
            &BoxDecoration::with_gradient(a),
            &BoxDecoration::with_gradient(b),
            t,
        );
        let mut canvas = flui_painting::Canvas::new();
        mixed.paint(
            &mut canvas,
            Rect::from_xywh(0.0, 0.0, 100.0, height),
            flui_foundation::geometry::DevicePixelRatio::ONE,
            flui_painting::styling::DecorationPaintOptions::default(),
        );
        let list = canvas.finish();
        let flui_painting::DrawOp::Rect { paint, .. } =
            &list.iter().next().expect("gradient fill").op
        else {
            panic!("expected rect fill");
        };
        let Some(
            flui_painting::paint::Shader::SweepGradient { center, .. }
            | flui_painting::paint::Shader::RadialGradient { center, .. },
        ) = &paint.shader
        else {
            panic!("expected centered gradient");
        };
        assert_eq!(center.dy, height, "bounded center in actual paint box");
    }
}

#[test]
pub(crate) fn decoration_silhouette_and_terminal_fallback() {
    decoration_interior_fallbacks();
    let a = BoxDecoration::<f64>::with_gradient(Gradient::Sweep(SweepGradient::centered([
        Color::RED,
        Color::BLUE,
    ])));
    let mut b = a.clone();
    let Some(Gradient::Sweep(sweep)) = b.gradient.as_deref_mut() else {
        panic!("sweep endpoint");
    };
    sweep.center.y = -1.0;
    for (circle, chained) in [(true, false), (false, true)] {
        let mut mixed = if chained {
            BoxDecoration::lerp(&a, &BoxDecoration::lerp(&a, &b, 5.0), 2.0)
        } else {
            BoxDecoration::lerp(&a, &b, 3.0)
        };
        if circle {
            mixed.shape = flui_painting::BoxShape::Circle;
        }
        let mut canvas = flui_painting::Canvas::new();
        mixed.paint(
            &mut canvas,
            Rect::from_xywh(0.0, 0.0, 2e38, if circle { 3e38 } else { 2e38 }),
            flui_foundation::geometry::DevicePixelRatio::ONE,
            flui_painting::styling::DecorationPaintOptions::default(),
        );
        let list = canvas.finish();
        let (flui_painting::DrawOp::Circle { paint, .. }
        | flui_painting::DrawOp::Rect { paint, .. }) =
            &list.iter().next().expect("gradient fill").op
        else {
            panic!("expected background fill");
        };
        let Some(flui_painting::paint::Shader::SweepGradient { center, .. }) = &paint.shader else {
            panic!("sweep fill");
        };
        assert_eq!(center.dy, 0.0, "circle={circle}, chained={chained}");
    }
}

fn decoration_interior_fallbacks() {
    let start = BoxDecoration::<f64>::with_gradient(Gradient::Sweep(SweepGradient::centered([
        Color::RED,
        Color::BLUE,
    ])));
    let mut end = start.clone();
    let Some(Gradient::Sweep(sweep)) = end.gradient.as_deref_mut() else {
        panic!("sweep endpoint");
    };
    sweep.center.y = -1.0;
    let overshot = BoxDecoration::lerp(&start, &end, 10.0);
    let empty = BoxDecoration::new();
    let mut replaced = overshot.clone();
    replaced.gradient.clone_from(&start.gradient);
    let record = |decoration: &BoxDecoration, height| {
        let mut canvas = flui_painting::Canvas::new();
        decoration.paint(
            &mut canvas,
            Rect::from_xywh(0.0, 0.0, 100.0, height),
            flui_foundation::geometry::DevicePixelRatio::ONE,
            flui_painting::styling::DecorationPaintOptions::default(),
        );
        let list = canvas.finish();
        let flui_painting::DrawOp::Rect { paint, .. } =
            &list.iter().next().expect("gradient fill").op
        else {
            panic!("rect fill");
        };
        paint.shader.clone().expect("gradient shader")
    };
    for (name, a, b, bounded_a, bounded_b) in [
        ("equal", &overshot, &overshot, &end, &end),
        ("left", &overshot, &start, &end, &start),
        ("right", &start, &overshot, &start, &end),
        ("fade out", &overshot, &empty, &end, &empty),
        ("fade in", &empty, &overshot, &empty, &end),
        ("replaced", &replaced, &overshot, &start, &end),
    ] {
        let mixed = BoxDecoration::lerp(a, b, 0.5);
        let bounded = BoxDecoration::lerp(bounded_a, bounded_b, 0.5);
        assert_eq!(record(&mixed, 2e38), record(&bounded, 2e38), "{name}");
        let raw = BoxDecoration::with_gradient(*mixed.gradient.clone().expect("raw gradient"));
        assert_eq!(
            record(&mixed, 100.0),
            record(&raw, 100.0),
            "{name}: retain representable raw geometry"
        );
    }
    let radial = |center, focal, focal_radius| {
        let mut gradient = RadialGradient::centered(0.5, [Color::RED, Color::BLUE]);
        gradient.center = Alignment::new(center, center);
        gradient.focal = Some(Alignment::new(focal, focal));
        gradient.radius = 1.0;
        gradient.focal_radius = Some(focal_radius);
        BoxDecoration::<f64>::with_gradient(Gradient::Radial(gradient))
    };
    let terminal = radial(0.5, 1.5, 0.0);
    let overshot = BoxDecoration::lerp(&radial(1.0, 1.0, 0.0), &terminal, 2.0);
    let other = radial(2.0, 0.0, 2.0);
    let expected = radial(1.25, 0.75, 1.0);
    for (a, b) in [(&overshot, &other), (&other, &overshot)] {
        let mixed = BoxDecoration::lerp(a, b, 0.5);
        let flui_painting::paint::Shader::RadialGradient {
            center,
            focal,
            radius,
            focal_radius,
            ..
        } = record(&mixed, 100.0)
        else {
            panic!("radial fallback fill");
        };
        let flui_painting::paint::Shader::RadialGradient {
            center: expected_center,
            focal: expected_focal,
            radius: expected_radius,
            focal_radius: expected_focal_radius,
            ..
        } = record(&expected, 100.0)
        else {
            panic!("expected radial fill");
        };
        assert_eq!(
            (center, focal, radius, focal_radius),
            (
                expected_center,
                expected_focal,
                expected_radius,
                expected_focal_radius
            )
        );
    }
}

#[test]
pub(crate) fn decoration_endpoint_ramp_preserves_stop_limit() {
    let ramp = |color: Color, inset: f64| {
        ColorRamp::try_new((0..256).map(|stop| ColorStop {
            at: (f64::from(stop) + inset) / 256.0,
            color,
        }))
        .expect("256 stops")
    };
    let a = LinearGradient::horizontal(ramp(Color::RED, 0.25));
    let mut b = a.clone();
    b.end.x = 2.0;
    b.ramp = ramp(Color::BLUE, 0.75);
    let mixed = BoxDecoration::<f64>::lerp(
        &BoxDecoration::with_gradient(Gradient::Linear(a)),
        &BoxDecoration::with_gradient(Gradient::Linear(b.clone())),
        2.0,
    );
    let mut canvas = flui_painting::Canvas::new();
    mixed.paint(
        &mut canvas,
        Rect::from_xywh(0.0, 0.0, 100.0, 100.0),
        flui_foundation::geometry::DevicePixelRatio::ONE,
        flui_painting::styling::DecorationPaintOptions::default(),
    );
    let list = canvas.finish();
    let flui_painting::DrawOp::Rect { paint, .. } = &list.iter().next().expect("linear fill").op
    else {
        panic!("rect fill");
    };
    let Some(flui_painting::paint::Shader::LinearGradient { to, ramp, .. }) = &paint.shader else {
        panic!("linear fill");
    };
    assert_eq!(ramp, &b.ramp);
    assert_eq!(to.dx, 200.0, "geometry still extrapolates");
}

#[test]
pub(crate) fn decoration_linear_overshoot_resolves_in_small_box() {
    let a = LinearGradient::new(
        Alignment::CENTER_LEFT,
        Alignment::CENTER,
        [Color::RED, Color::BLUE],
    );
    let mut b = a.clone();
    b.end.x = 1.0;
    let mixed = BoxDecoration::<f64>::lerp(
        &BoxDecoration::with_gradient(Gradient::Linear(a)),
        &BoxDecoration::with_gradient(Gradient::Linear(b)),
        1e50,
    );
    let mut canvas = flui_painting::Canvas::new();
    mixed.paint(
        &mut canvas,
        Rect::from_xywh(0.0, 0.0, 1e-20, 1e-20),
        flui_foundation::geometry::DevicePixelRatio::ONE,
        flui_painting::styling::DecorationPaintOptions::default(),
    );
    let list = canvas.finish();
    let flui_painting::DrawOp::Rect { paint, .. } = &list.iter().next().expect("linear fill").op
    else {
        panic!("rect fill");
    };
    let Some(flui_painting::paint::Shader::LinearGradient { from, to, .. }) = &paint.shader else {
        panic!("linear fill");
    };
    assert_eq!(from.dx, 0.0);
    assert_eq!(to.dx, 1e50 * (1e-20 / 2.0) + 1e-20 / 2.0);
}

#[test]
pub(crate) fn nan_gradient_interpolation_is_rejected() {
    let gradient = SweepGradient::centered([Color::RED, Color::BLUE]);
    assert!(SweepGradient::lerp(&gradient, &gradient, f64::NAN).is_none());
    assert_eq!(
        SweepGradient::lerp(&gradient, &gradient, 0.5)
            .expect("valid interpolation after rejection")
            .ramp,
        gradient.ramp
    );
}

/// Two gradients of one kind blend into one with a stop wherever either has one, and a hard edge
/// of either stays one.
#[test]
pub(crate) fn an_interpolated_gradient_keeps_its_hard_edges() {
    let (red, blue, black) = (Color::RED, Color::BLUE, Color::BLACK);
    let edge = || ColorRamp::from([(0.0, red), (0.5, red), (0.5, blue), (1.0, blue)]);
    let mixed: [Gradient; 3] = [
        LinearGradient::lerp(
            &LinearGradient::horizontal(edge()),
            &LinearGradient::horizontal([black, black]),
            0.5,
        )
        .map(Gradient::from),
        RadialGradient::lerp(
            &RadialGradient::centered(0.5, edge()),
            &RadialGradient::centered(0.5, [black, black]),
            0.5,
        )
        .map(Gradient::from),
        SweepGradient::lerp(
            &SweepGradient::centered(edge()),
            &SweepGradient::centered([black, black]),
            0.5,
        )
        .map(Gradient::from),
    ]
    .map(|mixed| mixed.expect("gradients of one geometry interpolate"));
    // Half way to black in Oklab halves L, a and b, which scales linear light by
    // 1/8: a full channel becomes 0.125 linear. Check continuous sRGB,
    // independently of the conversion implementation or byte exports.
    let encoded = 1.055 * 0.125_f64.powf(1.0 / 2.4) - 0.055;
    let expected = [
        (0.0, [encoded, 0.0, 0.0, 1.0]),
        (0.5, [encoded, 0.0, 0.0, 1.0]),
        (0.5, [0.0, 0.0, encoded, 1.0]),
        (1.0, [0.0, 0.0, encoded, 1.0]),
    ];
    for gradient in mixed {
        let stops = gradient.ramp().stops();
        assert_eq!(stops.len(), expected.len(), "{stops:?}");
        for (stop, (at, color)) in stops.iter().zip(expected) {
            assert_eq!(stop.at, at);
            for (actual, expected) in stop.color.to_rgba_f32_array().into_iter().zip(color) {
                assert!(
                    (f64::from(actual) - expected).abs() < 2e-6,
                    "{gradient:?}: {actual} vs {expected}"
                );
            }
        }
    }
}

/// A weight is any CSS weight from 1 to 1000, and an animated weight passes
/// through the weights between its ends instead of snapping to hundreds, so a
/// variable font draws each frame's own weight.
#[test]
pub(crate) fn a_font_weight_is_any_css_weight() {
    use flui_foundation::geometry::Lerp;
    use flui_painting::typography::TextStyle;

    for refused in [0, 1001] {
        let named = FontWeight::try_new(refused).map_err(|error| error.0);
        assert_eq!(named, Err(refused));
    }
    for weight in [1, 350, 550, 1000] {
        let parsed = FontWeight::try_new(weight).expect("a CSS weight");
        assert_eq!(parsed.value(), weight);
    }
    let weighted = |weight: FontWeight| TextStyle::new().with_font_weight(weight);
    let (normal, black) = (weighted(FontWeight::NORMAL), weighted(FontWeight::W900));
    for (t, expected) in [
        (0.3, 550),
        (0.5, 650),
        (2.0, 1000),
        (-1.0, 1),
        (f64::NAN, 900),
    ] {
        let weight = normal
            .lerp_to(&black, t)
            .font_weight()
            .expect("both ends weigh");
        assert_eq!(weight.value(), expected, "weight at t = {t}");
    }
}

fn radial(center: Alignment, focal: Option<Alignment>) -> RadialGradient {
    let mut gradient =
        RadialGradient::new(center, 0.5, [Color::rgb(255, 0, 0), Color::rgb(0, 0, 255)]);
    gradient.focal = focal;
    gradient
}

/// A gradient without a focal point is focused on its center, so a focal
/// point set on one side only moves to or from the other side's center and
/// `t = 1` paints exactly like the other gradient, with no jump at the end.
#[test]
pub(crate) fn a_one_sided_focal_point_lerps_to_the_other_center() {
    let focused = radial(Alignment::CENTER, Some(Alignment::TOP_LEFT));
    let unfocused = radial(Alignment::CENTER_RIGHT, None);
    let focal = |a: &RadialGradient, b: &RadialGradient, t: f64| {
        RadialGradient::lerp(a, b, t)
            .expect("BUG: gradients with two colours each always lerp")
            .focal
    };

    assert_eq!(
        focal(&focused, &unfocused, 0.5),
        Some(Alignment::new(0.0, -0.5))
    );
    assert_eq!(
        focal(&focused, &unfocused, 1.0),
        Some(Alignment::CENTER_RIGHT)
    );
    assert_eq!(
        focal(&unfocused, &focused, 0.0),
        Some(Alignment::CENTER_RIGHT)
    );
}

fn move_tos(path: &Path) -> usize {
    path.commands()
        .filter(|command| matches!(command, PathCommand::MoveTo(_)))
        .count()
}

/// An arc joins an open contour with a line from the pen to its start, and
/// starts a contour of its own only when none is open; a rounded rectangle is
/// therefore one contour.
#[test]
pub(crate) fn an_arc_joins_an_open_contour_and_starts_a_closed_one_fresh() {
    let oval = Rect::from_ltrb(10.0, 0.0, 30.0, 20.0);

    let mut open = Path::new();
    open.move_to(Point::new(0.0, 0.0));
    open.line_to(Point::new(10.0, 0.0));
    open.add_arc(oval, 0.0, std::f64::consts::FRAC_PI_2);
    assert_eq!(move_tos(&open), 1);
    assert_eq!(
        open.commands().nth(2),
        Some(PathCommand::LineTo(Point::new(30.0, 10.0)))
    );

    let mut closed = Path::new();
    closed.move_to(Point::new(0.0, 0.0));
    closed.line_to(Point::new(10.0, 0.0));
    closed.close();
    closed.add_arc(oval, 0.0, std::f64::consts::FRAC_PI_2);
    assert_eq!(move_tos(&closed), 2);

    let rrect = Path::from_rrect(RRect::from_rect_xy(
        Rect::from_ltrb(0.0, 0.0, 40.0, 20.0),
        4.0,
        4.0,
    ));
    assert_eq!(move_tos(&rrect), 1);
}

#[cfg(feature = "serde")]
#[test]
pub(crate) fn deserialized_paths_keep_geometry_authoritative() {
    let rounded = Path::from_rrect(RRect::from_rect_xy(
        Rect::from_ltrb(0.0, 0.0, 40.0, 20.0),
        4.0,
        4.0,
    ));
    let triangle = Path::polygon(&[
        Point::new(0.0, 0.0),
        Point::new(40.0, 0.0),
        Point::new(0.0, 20.0),
    ]);
    let mut submitted = serde_json::to_value(&triangle).expect("a path serializes");
    let rounded_wire = serde_json::to_value(&rounded).expect("a rounded path serializes");
    submitted["hint"] = rounded_wire["hint"].clone();
    let restored: Path = serde_json::from_value(submitted).expect("path commands deserialize");
    assert!(restored.rrect_hint().is_none());
    assert_eq!(
        restored.commands().collect::<Vec<_>>(),
        triangle.commands().collect::<Vec<_>>()
    );
    assert!(restored.contains(Point::new(5.0, 5.0)));
    assert!(!restored.contains(Point::new(30.0, 15.0)));
}

#[cfg(feature = "serde")]
#[test]
pub(crate) fn serialized_factory_paths_preserve_their_shapes() {
    let rect = Rect::from_ltrb(2.0, 3.0, 42.0, 23.0);
    // A move already applied to built curves rounds them in other steps than the replayed
    // hint, so its hint may be dropped; the submitted geometry is kept exactly.
    let read = Path::from_rrect(RRect::from_rect_circular(rect, 4.0));
    let _ = read.commands().count();
    let moved = read.translate(Offset::new(0.1, 0.2));
    let wire = serde_json::to_value(&moved).expect("a moved path serializes");
    let restored: Path = serde_json::from_value(wire).expect("a moved path deserializes");
    assert_eq!(
        restored.commands().collect::<Vec<_>>(),
        moved.commands().collect::<Vec<_>>()
    );
    for original in [
        Path::rectangle(rect),
        Path::oval(rect),
        Path::from_rrect(RRect::from_rect_xy(rect, 4.0, 4.0)),
        // Moved before its curves were built, by an offset whose sums round.
        Path::from_rrect(RRect::from_rect_xy(rect, 4.0, 4.0)).translate(Offset::new(0.1, 0.2)),
        Path::from_rsuperellipse(
            flui_foundation::geometry::RSuperellipse::from_rect_and_radius(
                rect,
                flui_foundation::geometry::Radius::circular(4.0),
            ),
        ),
        Path::from_rsuperellipse(
            flui_foundation::geometry::RSuperellipse::from_rect_and_radius(
                rect,
                flui_foundation::geometry::Radius::circular(4.0),
            ),
        )
        .translate(Offset::new(0.1, 0.2)),
    ] {
        let lossless_wire = serde_json::to_value(&original).expect("a factory path serializes");
        let lossless: Path =
            serde_json::from_value(lossless_wire).expect("factory path values deserialize");
        assert_eq!(lossless.rrect_hint(), original.rrect_hint());
        assert_eq!(lossless.rsuperellipse_hint(), original.rsuperellipse_hint());
        assert_eq!(lossless, original);
        assert_eq!(
            lossless.commands().collect::<Vec<_>>(),
            original.commands().collect::<Vec<_>>()
        );
        let wire = serde_json::to_string(&original).expect("a factory path serializes");
        let restored: Path = serde_json::from_str(&wire).expect("a factory path deserializes");
        assert_eq!(restored.fill_type(), original.fill_type());
        assert_eq!(restored.commands().count(), original.commands().count());
        // JSON float parsing can move the curve coordinates a few ULPs.
        // These fixtures occupy at most 42 logical pixels; 1e-12 remains
        // far below the path constructor's geometric tolerance.
        let point_eq = |actual: Point<f64>, expected: Point<f64>| {
            assert!((actual.x - expected.x).abs() <= 1e-12);
            assert!((actual.y - expected.y).abs() <= 1e-12);
        };
        for (actual, expected) in restored.commands().zip(original.commands()) {
            match (actual, expected) {
                (PathCommand::MoveTo(a), PathCommand::MoveTo(b))
                | (PathCommand::LineTo(a), PathCommand::LineTo(b)) => point_eq(a, b),
                (PathCommand::QuadraticTo(a, b), PathCommand::QuadraticTo(c, d)) => {
                    point_eq(a, c);
                    point_eq(b, d);
                }
                (
                    PathCommand::CubicTo(actual_first, actual_second, actual_end),
                    PathCommand::CubicTo(expected_first, expected_second, expected_end),
                ) => {
                    point_eq(actual_first, expected_first);
                    point_eq(actual_second, expected_second);
                    point_eq(actual_end, expected_end);
                }
                (PathCommand::Close, PathCommand::Close) => {}
                _ => panic!("path round trip changed contour commands: {actual:?}, {expected:?}"),
            }
        }
        assert!(restored.contains(Point::new(22.0, 13.0)));
        assert!(!restored.contains(Point::new(43.0, 13.0)));
    }
}

#[cfg(feature = "serde")]
#[test]
pub(crate) fn deserialized_images_validate_rgba_dimensions_and_data() {
    use flui_painting::paint::Image;

    for rejected in [
        serde_json::json!({"width": 1, "height": 1, "data": []}),
        serde_json::json!({"width": 1, "height": 1, "data": [255, 0, 0, 255, 0]}),
        serde_json::json!({"width": u32::MAX, "height": u32::MAX, "data": []}),
    ] {
        assert!(serde_json::from_value::<Image>(rejected).is_err());
    }
    let original = Image::from_rgba8(1, 1, vec![255, 0, 0, 255]);
    let wire = serde_json::to_value(&original).expect("an image serializes");
    let restored: Image = serde_json::from_value(wire).expect("a valid image deserializes");
    assert_eq!(restored.size(), original.size());
    assert_eq!(
        restored.content().pixel_bytes(),
        original.content().pixel_bytes()
    );
    let empty: Image = serde_json::from_value(
        serde_json::to_value(Image::default()).expect("an empty image serializes"),
    )
    .expect("a zero-sized image remains valid");
    assert_eq!(empty.content().pixel_bytes(), Some(&[0_u8; 0][..]));
}

/// A `KTX 2.0` image serializes as its container and comes back as the same
/// blocks, not as pixels, through JSON and through CBOR, whose maps carry the
/// field count the image declares; a payload naming both forms, neither,
/// `pixels` beside `ktx2`, or a size its container does not have is refused.
///
/// Red-check: declare two fields for a `KTX2` image and its CBOR map is cut short.
/// ```diff
/// src/paint/image.rs
/// -            ImageInner::Ktx2(_) => 3,
/// +            ImageInner::Ktx2(_) => 2,
/// ```
///
/// Red-check: accept any `pixels` beside `ktx2` and that payload deserializes.
/// ```diff
/// src/paint/image.rs
/// -            (None, Some(container), None, None) => {
/// +            (None, Some(container), _, None) => {
/// ```
#[cfg(feature = "serde")]
#[test]
pub(crate) fn a_ktx2_image_round_trips_through_serde() {
    use flui_painting::paint::{Image, ImageContent, ImagePixels, Ktx2Format, Ktx2Image};

    let red = [255_u8, 0, 0, 255].repeat(8 * 8);
    let level_zero = Ktx2Image::compress_rgba8_to_bc1(8, 8, &red);
    let level_one = Ktx2Image::compress_rgba8_to_bc1(4, 4, &red[..4 * 4 * 4]);
    let container = Ktx2Image::encode(Ktx2Format::Bc1RgbaSrgb, 8, 8, &[level_zero, level_one])
        .expect("two BC1 levels encode");
    let original = Image::from_ktx2_bytes(&container).expect("the container parses");

    let wire = serde_json::to_value(&original).expect("a KTX2 image serializes");
    assert!(wire.get("data").is_none(), "no pixels are written: {wire}");
    let restored: Image = serde_json::from_value(wire.clone()).expect("a KTX2 image deserializes");
    let (ImageContent::Ktx2(restored), ImageContent::Ktx2(blocks)) =
        (restored.content(), original.content())
    else {
        panic!("a KTX2 image comes back as blocks");
    };
    assert_eq!(restored, blocks);

    let pixels = Image::try_from_pixels(1, 1, vec![0; 8], ImagePixels::Rgba16Float)
        .expect("one float pixel");
    for image in [&original, &pixels] {
        let mut cbor = Vec::new();
        ciborium::into_writer(image, &mut cbor).expect("an image writes as CBOR");
        let read: Image = ciborium::from_reader(cbor.as_slice()).expect("an image reads from CBOR");
        assert_eq!(
            (read.width(), read.height(), read.pixels()),
            (image.width(), image.height(), image.pixels())
        );
        match (read.content(), image.content()) {
            (ImageContent::Ktx2(read), ImageContent::Ktx2(written)) => assert_eq!(read, written),
            (read, written) => {
                assert!(written.pixel_bytes().is_some(), "the image holds pixels");
                assert_eq!(read.pixel_bytes(), written.pixel_bytes());
            }
        }
    }

    let mut both = wire.clone();
    both["data"] = serde_json::json!([0, 0, 0, 0]);
    let mut neither = wire.clone();
    neither
        .as_object_mut()
        .expect("an image serializes as a map")
        .remove("ktx2");
    let mut with_pixels = wire.clone();
    with_pixels["pixels"] = serde_json::to_value(ImagePixels::Rgba8).expect("a format serializes");
    let mut wider = wire.clone();
    wider["width"] = serde_json::json!(16);
    let mut taller = wire;
    taller["height"] = serde_json::json!(16);
    for (case, rejected) in [
        ("both", both),
        ("neither", neither),
        ("pixels beside ktx2", with_pixels),
        ("wider", wider),
        ("taller", taller),
    ] {
        assert!(
            serde_json::from_value::<Image>(rejected).is_err(),
            "{case} is refused"
        );
    }
}

#[test]
pub(crate) fn cubic_resampler_validates_bounds_and_canonicalizes_negative_zero() {
    use flui_painting::paint::{CubicResampler, ImageSampling, InvalidCubicResampler};
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};

    assert_eq!(
        CubicResampler::try_new(-0.1, 0.5),
        Err(InvalidCubicResampler::OutOfRangeB { value: -0.1 })
    );
    assert_eq!(
        CubicResampler::try_new(0.5, 1.1),
        Err(InvalidCubicResampler::OutOfRangeC { value: 1.1 })
    );
    assert!(matches!(
        CubicResampler::try_new(f32::NAN, 0.5),
        Err(InvalidCubicResampler::OutOfRangeB { .. })
    ));
    assert!(matches!(
        CubicResampler::try_new(0.5, f32::INFINITY),
        Err(InvalidCubicResampler::OutOfRangeC { .. })
    ));

    let neg_zero = CubicResampler::try_new(-0.0, 0.5).expect("valid -0.0");
    assert_eq!(neg_zero, CubicResampler::CATMULL_ROM);
    let hash_of = |r: CubicResampler| {
        let mut h = DefaultHasher::new();
        r.hash(&mut h);
        h.finish()
    };
    assert_eq!(hash_of(neg_zero), hash_of(CubicResampler::CATMULL_ROM));
    assert_eq!(ImageSampling::B_SPLINE.reach(), 2.0);

    #[cfg(feature = "serde")]
    {
        let from_neg_zero: CubicResampler =
            serde_json::from_str(r#"{"b": -0.0, "c": 0.5}"#).expect("deserialize -0.0");
        assert_eq!(from_neg_zero, CubicResampler::CATMULL_ROM);
        assert_eq!(hash_of(from_neg_zero), hash_of(CubicResampler::CATMULL_ROM));
        assert!(serde_json::from_str::<CubicResampler>(r#"{"b": -1.0, "c": 0.5}"#).is_err());
        assert!(serde_json::from_str::<CubicResampler>(r#"{"b": 0.5, "c": 2.0}"#).is_err());
    }
}

#[test]
pub(crate) fn rsuperellipse_paths_preserve_split_bounds_and_degenerate_corners() {
    use flui_foundation::geometry::{RSuperellipse, Radius};

    // 1. Deferred bounds must hold built curves (`before.contains_rect(after)`) even at large R,
    //    and the `2^(-1/4)` quadrant midpoint must lie within `< 1e-3 * R` of `X^4 + Y^4 = 1`.
    let big = RSuperellipse::from_rect_and_radius(
        Rect::from_xywh(0.0, 0.0, 600.0, 600.0),
        Radius::circular(300.0),
    );
    let path = Path::from_rsuperellipse(big);
    let before = path.compute_bounds();
    let mid = 0.5_f64.powf(0.25);
    let split_knot = Point::new(300.0 + 300.0 * mid, 300.0 - 300.0 * mid);
    assert!(
        path.commands().any(|cmd| {
            matches!(
                cmd,
                PathCommand::CubicTo(_, _, end)
                    if (end.x - split_knot.x).abs() <= 1e-9
                        && (end.y - split_knot.y).abs() <= 1e-9
            )
        }),
        "Hermite contour must place a quadrant midpoint knot at 2^(-1/4)"
    );
    let shoulder = 300.0 - 300.0 * mid;
    assert!(path.contains(Point::new(shoulder + 0.5, shoulder + 0.5)));
    assert!(!path.contains(Point::new(shoulder - 0.5, shoulder - 0.5)));
    let after = path.compute_bounds();
    assert!(
        after.left() >= before.left()
            && after.top() >= before.top()
            && after.right() <= before.right()
            && after.bottom() <= before.bottom(),
        "built curves must stay inside deferred bounds: before={before:?}, after={after:?}"
    );

    // 2. Single-axis-zero corner (`Radius::new(30.0, 0.0)`) is a sharp corner, matching `contains`.
    let sharp_axis = RSuperellipse::from_rect_and_radius(
        Rect::from_xywh(0.0, 0.0, 100.0, 100.0),
        Radius::new(30.0, 0.0),
    );
    let sharp_path = Path::from_rsuperellipse(sharp_axis);
    assert!(sharp_axis.contains(Point::new(95.0, 5.0)));
    assert!(sharp_path.contains(Point::new(95.0, 5.0)));

    // 3. Deflated negative corner radii (`-4.0`) clamp to sharp corners without spiking outside `outer_rect`.
    let deflated = RSuperellipse::from_rect_and_radius(
        Rect::from_xywh(10.0, 10.0, 80.0, 80.0),
        Radius::circular(6.0),
    )
    .deflate(10.0);
    let deflated_path = Path::from_rsuperellipse(deflated);
    let bounds = deflated_path.compute_bounds();
    assert!(
        bounds.left() >= 19.999
            && bounds.top() >= 19.999
            && bounds.right() <= 80.001
            && bounds.bottom() <= 80.001,
        "negative deflated radii must not spike outside outer_rect: {bounds:?}"
    );
    assert!(
        Path::from_rsuperellipse(RSuperellipse::from_rect_and_radius(
            Rect::from_xywh(0.0, 0.0, 40.0, 40.0),
            Radius::ZERO,
        ))
        .rect_hint()
        .is_some()
    );
}

/// Half way between two text styles, magnitudes interpolate and everything
/// else switches; a style set on one end only switches at `t = 0.5`.
#[test]
pub(crate) fn text_styles_interpolate_magnitudes_and_switch_the_rest() {
    use flui_foundation::geometry::Lerp;
    use flui_painting::typography::{FontFamilyName, TextStyle};
    let start = TextStyle::new()
        .with_font_size(10.0)
        .with_font_weight(FontWeight::W400)
        .with_letter_spacing(0.0)
        .with_font_family("Start")
        .with_color(Color::rgb(0, 0, 0));
    let end = TextStyle::new()
        .with_font_size(20.0)
        .with_font_weight(FontWeight::W700)
        .with_letter_spacing(2.0)
        .with_height(1.5)
        .with_font_family("End")
        .with_color(Color::rgb(0, 0, 0));
    let half = start.lerp_to(&end, 0.5);
    assert_eq!(half.font_size(), Some(15.0));
    assert_eq!(half.letter_spacing(), Some(1.0));
    // The weight between the ends, not the nearest hundred.
    assert_eq!(half.font_weight().map(FontWeight::value), Some(550));
    assert_eq!(half.font_family().map(FontFamilyName::as_str), Some("End"));
    assert_eq!(half.height(), Some(1.5), "one-sided switches at 0.5");
    let early = start.lerp_to(&end, 0.25);
    assert_eq!(
        early.font_family().map(FontFamilyName::as_str),
        Some("Start")
    );
    assert_eq!(early.height(), None);
    assert_eq!(early.font_weight().map(FontWeight::value), Some(475));
    let overshoot = start.lerp_to(&end, -2.0);
    let large = |size: f64| TextStyle::new().with_font_size(size);
    let max = f64::from(f32::MAX);
    let beyond = large(max / 2.0)
        .lerp_to(&large(max), 1.5)
        .font_size()
        .expect("a size");
    assert!(
        (beyond as f32).is_finite(),
        "an overshoot stays inside the shaper's f32 range, got {beyond}"
    );
    let size = overshoot.font_size().expect("a size");
    assert!(
        size > 0.0 && (size as f32) > 0.0,
        "a font size stays positive for the shaper, got {size}"
    );
    let wide = |spacing: f64| TextStyle::new().with_letter_spacing(spacing);
    assert_eq!(
        wide(f64::MAX)
            .lerp_to(&wide(-f64::MAX), 0.5)
            .letter_spacing(),
        Some(0.0),
        "finite magnitudes keep a finite midpoint"
    );
}

#[test]
pub(crate) fn image_transforms_refuse_what_they_cannot_invert() {
    use flui_painting::paint::{ImageFilter, ImageSampling, ImageTransform, InvalidImageTransform};
    let focal = Point::new(10.0, 20.0);
    for (scale, refusal) in [
        (0.0, InvalidImageTransform::Singular),
        (-2.0, InvalidImageTransform::Singular),
        (f64::NAN, InvalidImageTransform::NonFinite),
        (f64::INFINITY, InvalidImageTransform::NonFinite),
    ] {
        assert_eq!(
            ImageFilter::try_magnify(focal, scale),
            Err(refusal),
            "scale {scale}"
        );
    }
    assert_eq!(
        ImageFilter::try_magnify(Point::new(f64::NAN, 0.0), 2.0),
        Err(InvalidImageTransform::NonFinite)
    );
    // A collapsed axis, a determinant that underflows to zero, and one
    // that overflows.
    assert_eq!(
        ImageTransform::try_new(1.0, 2.0, 2.0, 4.0, 0.0, 0.0),
        Err(InvalidImageTransform::Singular)
    );
    assert_eq!(
        ImageTransform::try_new(1e-300, 0.0, 0.0, 1e-300, 1.0, 0.0),
        Err(InvalidImageTransform::Singular)
    );
    assert_eq!(
        ImageTransform::try_new(1e200, 0.0, 0.0, 1e200, 0.0, 0.0),
        Err(InvalidImageTransform::Singular)
    );

    // A magnifier keeps its focal point and spreads the rest about it; the
    // inverse maps a shown point back to the source point it shows.
    let Ok(ImageFilter::Transform {
        transform,
        sampling,
    }) = ImageFilter::try_magnify(focal, 2.0)
    else {
        panic!("a valid magnifier");
    };
    assert_eq!(sampling, ImageSampling::Linear);
    assert_eq!(
        Ok(transform),
        ImageTransform::try_new(2.0, 0.0, 0.0, 2.0, -10.0, -20.0)
    );
    assert_eq!(
        transform.inverse_coefficients(),
        [0.5, 0.0, 0.0, 0.5, 5.0, 10.0]
    );

    #[cfg(feature = "serde")]
    {
        use serde::Deserialize;
        use serde::de::value::{Error, MapDeserializer, SeqDeserializer};

        let fields = ["xx", "yx", "xy", "yy", "x0", "y0"];
        let rejected = [
            ("singular", [1.0, 2.0, 2.0, 4.0, 0.0, 0.0]),
            (
                "determinant underflow",
                [1e-300, 0.0, 0.0, 1e-300, 1.0, 0.0],
            ),
            ("determinant overflow", [1e200, 0.0, 0.0, 1e200, 0.0, 0.0]),
            ("inverse overflow", [1e-308, 0.0, 0.0, 1.0, f64::MAX, 0.0]),
            ("NaN", [1.0, 0.0, 0.0, 1.0, f64::NAN, 0.0]),
            ("infinity", [1.0, 0.0, 0.0, f64::INFINITY, 0.0, 0.0]),
        ];
        let mut admitted = Vec::new();
        for (name, coefficients) in rejected {
            // Value deserializers deliver actual NaN/infinity, unlike JSON.
            let map = MapDeserializer::<_, Error>::new(fields.into_iter().zip(coefficients));
            if ImageTransform::deserialize(map).is_ok() {
                admitted.push((name, "map"));
            }
            let sequence = SeqDeserializer::<_, Error>::new(coefficients.into_iter());
            if ImageTransform::deserialize(sequence).is_ok() {
                admitted.push((name, "sequence"));
            }
            if coefficients
                .iter()
                .all(|coefficient| coefficient.is_finite())
            {
                let wire = serde_json::json!({
                    "Transform": {
                        "transform": {
                            "xx": coefficients[0], "yx": coefficients[1],
                            "xy": coefficients[2], "yy": coefficients[3],
                            "x0": coefficients[4], "y0": coefficients[5]
                        },
                        "sampling": "Linear"
                    }
                });
                if serde_json::from_value::<ImageFilter>(wire).is_ok() {
                    admitted.push((name, "filter"));
                }
            }
        }
        assert!(
            admitted.is_empty(),
            "invalid transforms admitted: {admitted:?}"
        );

        for coefficients in [
            [2.0, 1.0, 0.5, 3.0, 7.0, -4.0],
            [-2.0, 0.0, 0.0, 3.0, 7.0, -4.0],
        ] {
            let [xx, yx, xy, yy, x0, y0] = coefficients;
            let original = ImageTransform::try_new(xx, yx, xy, yy, x0, y0)
                .expect("an invertible affine transform, including reflection");
            let wire = serde_json::to_value(original).expect("a transform serializes");
            assert_eq!(
                wire,
                serde_json::json!({
                    "xx": xx, "yx": yx, "xy": xy, "yy": yy, "x0": x0, "y0": y0
                })
            );
            let restored: ImageTransform =
                serde_json::from_value(wire).expect("a valid transform deserializes");
            assert_eq!(restored, original);
            let sequence = SeqDeserializer::<_, Error>::new(coefficients.into_iter());
            assert_eq!(
                ImageTransform::deserialize(sequence).expect("field order preserved"),
                original
            );
            let filter = ImageFilter::Transform {
                transform: original,
                sampling: ImageSampling::Linear,
            };
            let wire = serde_json::to_value(&filter).expect("a filter serializes");
            let restored: ImageFilter =
                serde_json::from_value(wire).expect("a valid nested transform deserializes");
            assert_eq!(restored, filter);
        }
    }
}

/// A lerp's retained state serializes its gradient fallback but never its image
/// blend, decoration images being skipped: a decoration that retains only a
/// blend writes no retained state and reads back as the plain decoration, and
/// one that retains both writes the gradient alone.
#[cfg(feature = "serde")]
#[test]
pub(crate) fn a_lerp_serializes_its_gradient_fallback_but_not_its_image_blend() {
    use flui_painting::paint::Image;
    use flui_painting::styling::DecorationImage;

    let with = |color: Color| {
        BoxDecoration::<f64>::with_image(DecorationImage::new(Image::solid_color(4, 4, color)))
    };
    let blend_only = BoxDecoration::lerp(&with(Color::RED), &with(Color::BLUE), 0.25);
    let written = serde_json::to_value(&blend_only).expect("a decoration serializes");
    assert!(
        written.get("lerp_retained").is_none(),
        "a blend without a gradient fallback writes no retained state: {written}"
    );
    let restored: BoxDecoration =
        serde_json::from_value(written).expect("a decoration deserializes");
    let image = restored
        .image
        .clone()
        .expect("the published image round-trips");
    assert_eq!(
        restored,
        BoxDecoration::with_image(*image),
        "a restored blend is the plain decoration it paints like"
    );

    // An extrapolated gradient keeps a bounded fallback; images on both
    // endpoints add a blend beside it.
    let mut begin = LinearGradient::horizontal([Color::RED, Color::BLUE]);
    begin.begin = Alignment::CENTER;
    begin.end = Alignment::new(0.0, 1.0);
    let mut end = begin.clone();
    end.end.y = 2.0;
    let extrapolated = |color: Color| {
        let mut decoration = BoxDecoration::<f64>::lerp(
            &BoxDecoration::with_gradient(Gradient::Linear(begin.clone())),
            &BoxDecoration::with_gradient(Gradient::Linear(end.clone())),
            1e10,
        );
        decoration.image = with(color).image;
        decoration
    };
    let both = BoxDecoration::lerp(&extrapolated(Color::RED), &extrapolated(Color::BLUE), 0.5);
    let written = serde_json::to_value(&both).expect("a decoration serializes");
    let retained = written
        .get("lerp_retained")
        .expect("a gradient fallback is written");
    assert!(
        retained
            .get("gradient")
            .is_some_and(|gradient| !gradient.is_null())
            && retained.get("image").is_none(),
        "the gradient fallback is written and the blend is not: {retained}"
    );
}

/// A lerp endpoint keeps what its decoration retains: the exact endpoints keep
/// a bounded gradient fallback, and an extrapolated endpoint that rebuilds the
/// gradient fallback keeps the image blend beside it.
#[test]
pub(crate) fn lerp_endpoints_keep_a_gradient_fallback_and_an_image_blend() {
    use flui_painting::paint::Image;
    use flui_painting::styling::DecorationImage;

    let mut begin = LinearGradient::horizontal([Color::RED, Color::BLUE]);
    begin.begin = Alignment::CENTER;
    begin.end = Alignment::new(0.0, 1.0);
    let mut end = begin.clone();
    end.end.y = 2.0;
    let extrapolated = |image: Option<Color>| {
        let mut decoration = BoxDecoration::<f64>::lerp(
            &BoxDecoration::with_gradient(Gradient::Linear(begin.clone())),
            &BoxDecoration::with_gradient(Gradient::Linear(end.clone())),
            1e10,
        );
        decoration.image =
            image.map(|color| Box::new(DecorationImage::new(Image::solid_color(4, 4, color))));
        decoration
    };

    let fallback = extrapolated(None);
    let plain = BoxDecoration::<f64>::new();
    assert_eq!(
        BoxDecoration::lerp(&fallback, &plain, 0.0),
        fallback,
        "t = 0 keeps a's gradient fallback"
    );
    assert_eq!(
        BoxDecoration::lerp(&plain, &fallback, 1.0),
        fallback,
        "t = 1 keeps b's gradient fallback"
    );

    let blended = BoxDecoration::lerp(
        &extrapolated(Some(Color::RED)),
        &extrapolated(Some(Color::BLUE)),
        0.5,
    );
    // A different gradient on the other side, so the overshoot rebuilds the
    // fallback.
    let other = BoxDecoration::<f64>::with_gradient(Gradient::Linear(begin.clone()));
    let overshoot = BoxDecoration::lerp(&other, &blended, 2.0);
    assert!(
        overshoot != blended,
        "premise: the overshoot rebuilds the gradient fallback"
    );
    let mut canvas = flui_painting::Canvas::new();
    overshoot.paint(
        &mut canvas,
        Rect::from_xywh(0.0, 0.0, 100.0, 100.0),
        flui_foundation::geometry::DevicePixelRatio::ONE,
        flui_painting::styling::DecorationPaintOptions::default(),
    );
    let images = canvas
        .finish()
        .iter()
        .filter(|command| {
            matches!(
                command.op,
                flui_painting::DrawOp::Image { .. }
                    | flui_painting::DrawOp::ImageRegion { .. }
                    | flui_painting::DrawOp::ImageRepeat { .. }
            )
        })
        .count();
    assert_eq!(images, 2, "an overshooting endpoint keeps its image blend");
}

/// A copy of a style, and a merge that takes a side's names, share the names instead of copying
/// them: the same family and the same fallback list, not equal ones at another address, and the
/// same font settings and shadows.
#[test]
pub(crate) fn a_style_copy_and_merge_share_its_font_lists() {
    use flui_painting::styling::{Color, Shadow};
    use flui_painting::typography::{FontFeature, FontVariation, OpenTypeTag, TextStyle};
    let named = TextStyle::new()
        .with_font_family("Roboto")
        .with_font_family_fallback(["Noto Sans", "sans-serif"]);
    let family =
        |style: &TextStyle| std::sync::Arc::as_ptr(style.font_family().expect("a family").as_arc());
    let fallback = |style: &TextStyle| style.font_family_fallback().as_slice().as_ptr();

    let copy = named.clone();
    assert_eq!(family(&copy), family(&named), "a copy shares the family");
    assert_eq!(
        fallback(&copy),
        fallback(&named),
        "a copy shares the fallback list"
    );

    let inherited = named.merge(&TextStyle::default().with_font_size(12.0));
    assert_eq!(
        family(&inherited),
        family(&named),
        "a merge inheriting the family shares it"
    );
    assert_eq!(fallback(&inherited), fallback(&named));
    assert_eq!(inherited.font_size(), Some(12.0));

    assert!(
        TextStyle::default().font_family_fallback().is_empty(),
        "no fallback is the empty list"
    );

    // A style's font settings and shadows are shared the same way: an icon's style, copied
    // through a theme and a painter, copies none of them.
    let set = TextStyle::default()
        .with_font_variation(FontVariation::new(OpenTypeTag::new(*b"wght"), 500.0))
        .with_font_feature(FontFeature::enable(OpenTypeTag::new(*b"smcp")))
        .with_shadow(Shadow::new(Color::BLACK, Offset::new(1.0, 1.0), 2.0));
    let (allocations, copy) = crate::foreign_image::allocations_during(|| {
        set.clone()
            .merge(&TextStyle::default().with_font_size(12.0))
    });
    assert_eq!(
        allocations, 0,
        "copying and merging a style copied its lists"
    );
    assert_eq!(copy.font_variations(), set.font_variations());
    assert_eq!(copy.font_features().as_ptr(), set.font_features().as_ptr());
    assert_eq!(copy.shadows(), set.shadows());
    assert_eq!(
        copy.font_variations().as_slice(),
        [FontVariation::new(OpenTypeTag::new(*b"wght"), 500.0)]
    );
}

/// Every property of a style: what its accessor reads once it is set, and that setting it moves
/// no other; what a later value makes of it, over the first and in a merge; and that it is
/// inherited again once cleared.
#[test]
pub(crate) fn a_style_property_is_set_replaced_inherited_and_cleared() {
    use flui_foundation::{TextScaleProfile, TextSizingIntent};
    use flui_painting::styling::{Color, Shadow};
    use flui_painting::typography::{
        FontFamilyName, FontFeature, FontStyle, FontVariation, OpenTypeTag, SharedSlice,
        TextDecoration, TextFill, TextStyle,
    };

    struct Property {
        name: &'static str,
        read: fn(&TextStyle) -> String,
        set: fn(TextStyle) -> TextStyle,
        reads: String,
        replace: fn(TextStyle) -> TextStyle,
        clear: fn(TextStyle) -> TextStyle,
    }
    fn property<V: std::fmt::Debug>(
        name: &'static str,
        read: fn(&TextStyle) -> String,
        (set, value): (fn(TextStyle) -> TextStyle, V),
        replace: fn(TextStyle) -> TextStyle,
        clear: fn(TextStyle) -> TextStyle,
    ) -> Property {
        Property {
            name,
            read,
            set,
            reads: format!("{value:?}"),
            replace,
            clear,
        }
    }
    let shadow = Shadow::new(Color::BLACK, Offset::new(1.0, 1.0), 2.0);
    let small_caps = FontFeature::enable(OpenTypeTag::new(*b"smcp"));
    let weight = FontVariation::new(OpenTypeTag::new(*b"wght"), 500.0);
    let properties = [
        property(
            "fill",
            |style| format!("{:?}", style.fill()),
            (
                |style| style.with_color(Color::RED),
                Some(TextFill::Color(Color::RED)),
            ),
            |style| style.with_color(Color::BLUE),
            |style| style.with_fill(None),
        ),
        property(
            "background_color",
            |style| format!("{:?}", style.background_color()),
            (
                |style| style.with_background_color(Color::GREEN),
                Some(Color::GREEN),
            ),
            |style| style.with_background_color(Color::BLUE),
            |style| style.with_background_color(None),
        ),
        property(
            "font_size",
            |style| format!("{:?}", style.font_size()),
            (|style| style.with_font_size(12.0), Some(12.0)),
            // A size a shaper refuses is still a set one, whatever its bits.
            |style| style.with_font_size(f64::from_bits(0xFFFE_696E_6865_7269)),
            |style| style.with_font_size(None),
        ),
        property(
            "sizing",
            |style| format!("{:?}", style.sizing()),
            (
                |style| style.with_sizing(TextSizingIntent::Fixed),
                Some(TextSizingIntent::Fixed),
            ),
            |style| style.with_sizing(TextSizingIntent::Profile(TextScaleProfile::Body)),
            |style| style.with_sizing(None),
        ),
        property(
            "font_weight",
            |style| format!("{:?}", style.font_weight()),
            (
                |style| style.with_font_weight(FontWeight::BOLD),
                Some(FontWeight::BOLD),
            ),
            |style| style.with_font_weight(FontWeight::NORMAL),
            |style| style.with_font_weight(None),
        ),
        property(
            "font_style",
            |style| format!("{:?}", style.font_style()),
            (
                |style| style.with_font_style(FontStyle::Italic),
                Some(FontStyle::Italic),
            ),
            |style| style.with_font_style(FontStyle::Normal),
            |style| style.with_font_style(None),
        ),
        property(
            "letter_spacing",
            |style| format!("{:?}", style.letter_spacing()),
            (|style| style.with_letter_spacing(1.0), Some(1.0)),
            |style| style.with_letter_spacing(-0.0),
            |style| style.with_letter_spacing(None),
        ),
        property(
            "word_spacing",
            |style| format!("{:?}", style.word_spacing()),
            (|style| style.with_word_spacing(3.0), Some(3.0)),
            |style| style.with_word_spacing(0.0),
            |style| style.with_word_spacing(None),
        ),
        property(
            "height",
            |style| format!("{:?}", style.height()),
            (|style| style.with_height(1.5), Some(1.5)),
            |style| style.with_height(f64::INFINITY),
            |style| style.with_height(None),
        ),
        property(
            "font_family",
            |style| format!("{:?}", style.font_family().map(|family| &**family)),
            (|style| style.with_font_family("Roboto"), Some("Roboto")),
            |style| style.with_font_family("Inter"),
            |style| style.with_font_family_or_inherit(None),
        ),
        property(
            "font_family_fallback",
            |style| {
                let families = style.font_family_fallback().iter();
                format!(
                    "{:?}",
                    families.map(FontFamilyName::as_str).collect::<Vec<_>>()
                )
            },
            (
                |style| style.with_font_family_fallback(["Noto Sans"]),
                ["Noto Sans"],
            ),
            |style| style.with_font_family_fallback(["sans-serif"]),
            |style| style.with_font_family_fallback(SharedSlice::new()),
        ),
        property(
            "font_features",
            |style| format!("{:?}", style.font_features().as_slice()),
            (
                |style| style.with_font_features([FontFeature::enable(OpenTypeTag::new(*b"smcp"))]),
                [small_caps],
            ),
            |style| style.with_font_features([FontFeature::enable(OpenTypeTag::new(*b"tnum"))]),
            |style| style.with_font_features(SharedSlice::new()),
        ),
        property(
            "font_variations",
            |style| format!("{:?}", style.font_variations().as_slice()),
            (
                |style| {
                    style.with_font_variations([FontVariation::new(
                        OpenTypeTag::new(*b"wght"),
                        500.0,
                    )])
                },
                [weight],
            ),
            |style| {
                style.with_font_variations([FontVariation::new(OpenTypeTag::new(*b"wght"), 600.0)])
            },
            |style| style.with_font_variations(SharedSlice::new()),
        ),
        property(
            "shadows",
            |style| format!("{:?}", style.shadows()),
            (
                |style| style.with_shadow(Shadow::new(Color::BLACK, Offset::new(1.0, 1.0), 2.0)),
                Some([shadow]),
            ),
            |style| style.with_shadows(std::sync::Arc::from([])),
            |style| style.with_shadows(None),
        ),
        property(
            "decoration",
            |style| format!("{:?}", style.decoration()),
            (
                |style| style.with_decoration(TextDecoration::UNDERLINE),
                Some(TextDecoration::UNDERLINE),
            ),
            |style| style.with_decoration(TextDecoration::NONE),
            |style| style.with_decoration(None),
        ),
    ];

    // A NaN is unequal to itself, so the styles are compared as they read.
    let read = |style: &TextStyle| -> Vec<(&str, String)> {
        let read = |property: &Property| (property.name, (property.read)(style));
        properties.iter().map(read).collect()
    };
    let bare = TextStyle::new();
    // A parent that sets every property, no two of them to one value, so a swap shows.
    let full = properties
        .iter()
        .fold(bare.clone(), |style, property| (property.set)(style));
    for (at, property) in properties.iter().enumerate() {
        let name = property.name;
        let first = (property.set)(bare.clone());
        let mut expected = read(&bare);
        expected[at].1.clone_from(&property.reads);
        assert_eq!(read(&first), expected, "{name} is set, and nothing else");

        let second = (property.replace)(bare.clone());
        let replaced = (property.read)(&second);
        assert_ne!(replaced, (property.read)(&bare), "{name} is set to another");
        assert_ne!(replaced, property.reads, "{name} is set to another");
        let mut expected = read(&full);
        expected[at].1 = replaced;
        assert_eq!(
            read(&(property.replace)(full.clone())),
            expected,
            "{name} replaced"
        );
        assert_eq!(read(&full.merge(&second)), expected, "{name} of the child");
        assert_eq!(full.merge(&bare), full, "{name} inherited");
        assert_eq!(bare.merge(&first), first, "{name} over nothing");
        assert_eq!((property.clear)(first), bare, "{name} cleared is inherited");
        expected[at] = read(&bare).swap_remove(at);
        assert_eq!(
            read(&(property.clear)(full.clone())),
            expected,
            "{name} alone is cleared"
        );
    }
}

/// The styles most text has are values: setting, clearing, copying and merging them asks nothing
/// of the heap.
#[test]
pub(crate) fn a_common_style_allocates_nothing() {
    use flui_painting::styling::Color;
    use flui_painting::typography::{FontStyle, TextDecoration, TextStyle};
    let (allocations, style) = crate::foreign_image::allocations_during(|| {
        let base = TextStyle::new()
            .with_color(Color::RED)
            .with_font_size(14.0)
            .with_font_weight(FontWeight::BOLD)
            .with_font_style(FontStyle::Italic)
            .with_letter_spacing(0.5)
            .with_height(1.4)
            .with_word_spacing(None)
            .with_background_color(None)
            .with_shadows(None)
            .with_decoration(None);
        base.merge(&TextStyle::new().with_font_size(16.0))
    });
    assert_eq!(allocations, 0);
    assert_eq!(style.font_size(), Some(16.0));

    // Two styles that each set what few do share a block where one of them has all of it.
    let role = TextStyle::new()
        .with_font_family_fallback(["Noto Sans"])
        .with_decoration(TextDecoration::NONE);
    let link = TextStyle::new().with_decoration(TextDecoration::NONE);
    let mark = TextStyle::new().with_word_spacing(2.0);
    let underlined = TextStyle::new().with_decoration(TextDecoration::UNDERLINE);
    for (parent, child, merges, why) in [
        (&role, &link, 0, "the parent sets the same and more"),
        (&link, &role, 0, "the child sets the same and more"),
        (&role, &role, 0, "they are one"),
        (&role, &mark, 1, "each sets what the other does not"),
        (
            &role,
            &underlined,
            1,
            "the child overrides what the parent sets",
        ),
    ] {
        let (allocations, merged) =
            crate::foreign_image::allocations_during(|| parent.merge(child));
        assert_eq!(allocations, merges, "{why}");
        assert_eq!(merged.font_family_fallback(), role.font_family_fallback());
    }
    // As does a style given what it has.
    let (allocations, same) = crate::foreign_image::allocations_during(|| {
        role.clone()
            .with_decoration(TextDecoration::NONE)
            .with_background_color(None)
    });
    assert_eq!(allocations, 0);
    assert_eq!(same, role);

    // The block is one for all of them, and goes with the last.
    let (allocations, marked) = crate::foreign_image::allocations_during(|| {
        TextStyle::new()
            .with_word_spacing(2.0)
            .with_background_color(Color::RED)
            .with_decoration(TextDecoration::UNDERLINE)
    });
    assert_eq!(allocations, 1, "one block");
    drop(marked);
    let (allocations, cleared) =
        crate::foreign_image::allocations_during(|| mark.clone().with_word_spacing(None));
    assert_eq!(allocations, 0, "a copy that clears its last makes no block");
    assert_eq!(cleared, TextStyle::new());
    let cleared = TextStyle::new()
        .with_word_spacing(2.0)
        .with_word_spacing(None);
    let (allocations, _) =
        crate::foreign_image::allocations_during(|| cleared.with_word_spacing(2.0));
    assert_eq!(
        allocations, 1,
        "a style that cleared its last kept no block"
    );
}

/// A style is compared by what it sets, whether or not a copy shares it: one that holds a NaN
/// equals neither its copy nor another made alike.
#[test]
pub(crate) fn a_shared_style_compares_as_one_made_alike() {
    use flui_painting::typography::TextStyle;
    let make = || TextStyle::new().with_word_spacing(f64::NAN);
    let style = make();
    for other in [style.clone(), make()] {
        assert_ne!(style, other);
        assert!(!style.layout_affecting_eq(&other));
    }
}

/// A style serializes as the record of its properties, whichever block keeps them.
#[cfg(feature = "serde")]
#[test]
pub(crate) fn a_style_serializes_as_its_properties() {
    use flui_painting::styling::Color;
    use flui_painting::typography::{BaselineShift, TextDecoration, TextStyle};
    let style = TextStyle::new()
        .with_color(Color::RED)
        .with_font_size(14.0)
        .with_word_spacing(2.0)
        .with_font_family("Roboto")
        .with_decoration(TextDecoration::UNDERLINE)
        .with_baseline_shift(BaselineShift::Em(0.25));
    let value = serde_json::to_value(&style).expect("a style serializes");
    let names: Vec<&str> = value
        .as_object()
        .expect("a record")
        .keys()
        .map(String::as_str)
        .collect();
    let mut expected = [
        "fill",
        "background_color",
        "font_size",
        "sizing",
        "font_weight",
        "font_style",
        "letter_spacing",
        "word_spacing",
        "height",
        "font_family",
        "font_family_fallback",
        "font_features",
        "font_variations",
        "shadows",
        "decoration",
        "language",
        "baseline_shift",
    ];
    expected.sort_unstable();
    let mut names = names;
    names.sort_unstable();
    assert_eq!(names, expected);
    assert_eq!(value["font_size"], 14.0);
    assert_eq!(value["word_spacing"], 2.0);
    assert!(value["height"].is_null());
    let read: TextStyle = serde_json::from_value(value).expect("the style is read back");
    assert_eq!(read, style);
}

/// A paragraph compares its old and new spoken text, and asks whether it has any, without
/// building either: the answers match `to_semantics_text` for labels that replace their
/// span's text, children in order, a split that moves a boundary, and a placeholder.
#[test]
pub(crate) fn spoken_text_compares_without_being_built() {
    use flui_painting::typography::{InlineSpan, PlaceholderAlignment, PlaceholderSpan, TextSpan};

    let span = |children: Vec<TextSpan>| InlineSpan::from(TextSpan::with_children(children));
    let labelled = span(vec![
        TextSpan::new("Sign"),
        TextSpan::new("→").with_semantics_label(" in"),
    ]);
    let cases = [
        (labelled.clone(), span(vec![TextSpan::new("Sign in")])),
        (
            labelled.clone(),
            span(vec![TextSpan::new("Sig"), TextSpan::new("n in")]),
        ),
        (labelled.clone(), span(vec![TextSpan::new("Sign →")])),
        (labelled.clone(), span(vec![TextSpan::new("Sign in!")])),
        (labelled.clone(), span(vec![TextSpan::new("Sign")])),
        (span(vec![]), InlineSpan::from(TextSpan::new(""))),
        (
            InlineSpan::from(PlaceholderSpan::fixed(
                4.0,
                4.0,
                PlaceholderAlignment::Middle,
            )),
            InlineSpan::from(TextSpan::new("\u{FFFC}")),
        ),
        (
            span(vec![TextSpan::with_children(vec![
                TextSpan::new("a"),
                TextSpan::new("b"),
            ])]),
            span(vec![
                TextSpan::new("a"),
                TextSpan::with_children(vec![TextSpan::new("b")]),
            ]),
        ),
    ];
    for (a, b) in &cases {
        let (spoken_a, spoken_b) = (a.to_semantics_text(), b.to_semantics_text());
        assert_eq!(
            a.semantics_text_eq(b),
            spoken_a == spoken_b,
            "{spoken_a:?} vs {spoken_b:?}"
        );
        assert_eq!(
            b.semantics_text_eq(a),
            spoken_a == spoken_b,
            "{spoken_b:?} vs {spoken_a:?}"
        );
        assert_eq!(
            a.semantics_text_is_empty(),
            spoken_a.is_empty(),
            "{spoken_a:?}"
        );
        assert!(a.semantics_text_eq(&a.clone()), "{spoken_a:?} vs itself");
    }
    assert_eq!(labelled.to_semantics_text(), "Sign in");
    let (placeholder, character) = &cases[6];
    assert_eq!(
        (
            placeholder.to_semantics_text().as_str(),
            character.to_semantics_text().as_str(),
        ),
        ("", "\u{FFFC}"),
        "a placeholder speaks nothing, and the same character of a text is text"
    );

    let (allocations, equal) = crate::foreign_image::allocations_during(|| {
        labelled.semantics_text_eq(&cases[1].1) && !labelled.semantics_text_is_empty()
    });
    assert!(equal);
    assert_eq!(allocations, 0, "comparing spoken text built it");
}

#[test]
pub(crate) fn dash_pattern_is_valid_checks_odd_cycle_overflow_and_zero_dashes() {
    use flui_painting::paint::DashPattern;

    assert!(DashPattern::new(vec![10.0, 5.0], 0.0).is_valid());
    assert!(DashPattern::new(vec![0.0, 10.0], 0.0).is_valid());
    assert!(DashPattern::new(vec![5.0, 0.0], 0.0).is_valid());
    assert_eq!(
        DashPattern::new(vec![5.0, 3.0, 2.0], 0.0).cycle_length(),
        20.0
    );

    for invalid in [
        vec![],
        vec![0.0, 0.0],
        vec![-5.0, 10.0],
        vec![f64::NAN, 10.0],
        vec![f64::INFINITY, 10.0],
        vec![f64::MAX, f64::MAX],
        // Sum is finite (1.2e308), doubled odd cycle overflows f64.
        vec![6e307, 3e307, 3e307],
    ] {
        assert!(
            !DashPattern::new(invalid.clone(), 0.0).is_valid(),
            "{invalid:?} must not be valid"
        );
    }
}

/// A span keeps its rare parts out of line, and shows them, printed or serialized, as its own.
#[cfg(feature = "serde")]
#[test]
pub(crate) fn a_spans_rare_parts_are_serialized_and_printed_as_its_own() {
    use cursor_icon::CursorIcon;
    use flui_painting::typography::{TextLink, TextSpan};

    let plain = TextSpan::new("a");
    let link = TextLink::new("https://example.com");
    let label = plain.clone().with_semantics_label("b");
    let cursor = plain.clone().with_mouse_cursor(CursorIcon::Pointer);
    let linked = plain.clone().with_link(link.clone());
    for (span, set) in [
        (&plain, None),
        (&label, Some("semantics_label")),
        (&cursor, Some("mouse_cursor")),
        (&linked, Some("link")),
    ] {
        let value = serde_json::to_value(span).expect("a span serializes");
        let printed = format!("{span:?}");
        assert!(printed.starts_with("TextSpan {"), "{printed}");
        assert_eq!(span.has_semantics(), set == Some("semantics_label"));
        for part in ["semantics_label", "mouse_cursor", "link"] {
            assert_eq!(!value[part].is_null(), set == Some(part), "{value}");
            assert_eq!(
                !printed.contains(&format!("{part}: None")),
                set == Some(part),
                "{printed}"
            );
        }
        let back: TextSpan = serde_json::from_value(value).expect("a span deserializes");
        assert_eq!(&back, span);
        assert_eq!(back.semantics_label(), span.semantics_label());
        assert_eq!(back.mouse_cursor(), span.mouse_cursor());
        assert_eq!(back.link(), span.link());
    }
    assert_eq!(label.semantics_label(), Some("b"));
    assert_eq!(cursor.mouse_cursor(), Some(CursorIcon::Pointer));
    assert_eq!(linked.link(), Some(&link));
}
