//! A draw whose gradient breaks the rule `Shader::check_stops` states is
//! refused at record by its kind and counted under `RefusedOps::gradients`
//! (ADR-0306 §4); the draws around it record.

use flui_foundation::geometry::{DevicePixelRatio, Offset, Rect};
use flui_painting::DrawOp;
use flui_painting::paint::{GradientColorSpace, GradientStopsError, Paint, Path, Shader, TileMode};
use flui_painting::styling::{
    BoxDecoration, Color, DecorationPaintOptions, Gradient, LinearGradient,
};

fn rect() -> Rect<f64> {
    Rect::from_xywh(0.0, 0.0, 20.0, 10.0)
}

fn linear(colors: Vec<Color>, stops: Option<Vec<f64>>) -> Shader {
    Shader::linear_gradient(
        Offset::ZERO,
        Offset::new(20.0, 0.0),
        colors,
        stops,
        TileMode::Clamp,
    )
}

/// One gradient of each kind and of a colour space, all holding `stops` over
/// two colours.
fn every_kind(colors: &[Color], stops: Option<Vec<f64>>) -> Vec<(&'static str, Shader)> {
    let colors = colors.to_vec();
    vec![
        ("linear", linear(colors.clone(), stops.clone())),
        (
            "radial",
            Shader::radial_gradient(
                Offset::new(10.0, 5.0),
                8.0,
                colors.clone(),
                stops.clone(),
                TileMode::Clamp,
                None,
                None,
            ),
        ),
        (
            "sweep",
            Shader::sweep_gradient(
                Offset::new(10.0, 5.0),
                colors.clone(),
                stops.clone(),
                TileMode::Clamp,
                0.0,
                std::f64::consts::TAU,
            ),
        ),
        (
            "oklab linear",
            linear(colors, stops).with_color_space(GradientColorSpace::Oklab),
        ),
    ]
}

/// The rule, case by case: no colour, a stop count other than the colour
/// count either way, a stop below the one before it; equal, clamped and
/// omitted stops pass, and so does every shader that is not a gradient.
pub(crate) fn check_stops_states_the_gradient_rule() {
    /// The colours and stops of a gradient, and how it breaks the rule.
    struct Refused<'a>(&'a [Color], Option<Vec<f64>>, GradientStopsError);
    let two = [Color::RED, Color::BLUE];
    let refused = [
        Refused(&[], None, GradientStopsError::NoColors),
        Refused(
            &two,
            Some(vec![0.0]),
            GradientStopsError::CountMismatch {
                colors: 2,
                stops: 1,
            },
        ),
        Refused(
            &two,
            Some(vec![0.0, 0.5, 1.0]),
            GradientStopsError::CountMismatch {
                colors: 2,
                stops: 3,
            },
        ),
        Refused(
            &two,
            Some(vec![0.8, 0.2]),
            GradientStopsError::OutOfOrder { index: 1 },
        ),
        Refused(
            &[Color::RED, Color::GREEN, Color::BLUE],
            Some(vec![1.0, f64::NAN, 0.0]),
            GradientStopsError::OutOfOrder { index: 2 },
        ),
    ];
    for Refused(colors, stops, error) in refused {
        for (kind, shader) in every_kind(colors, stops.clone()) {
            assert_eq!(shader.check_stops(), Err(error), "{kind} {stops:?}");
        }
    }
    let admitted: [(&[Color], Option<Vec<f64>>); 4] = [
        (&two, None),
        (&[Color::RED], None),
        (&two, Some(vec![0.5, 0.5])),
        (&[Color::RED; 3], Some(vec![-2.0, -1.0, 2.0])),
    ];
    for (colors, stops) in admitted {
        for (kind, shader) in every_kind(colors, stops.clone()) {
            assert_eq!(shader.check_stops(), Ok(()), "{kind} {stops:?}");
        }
    }
    assert_eq!(Shader::solid(Color::RED).check_stops(), Ok(()));
    assert!(
        flui_painting::paint::ColorSpaceGradient::try_new(Shader::solid(Color::RED)).is_none(),
        "ColorSpaceGradient refuses non-gradient shaders at construction"
    );
    let rewrapped = linear(two.to_vec(), Some(vec![0.0, 1.0]))
        .with_color_space(GradientColorSpace::LinearSrgb)
        .with_color_space(GradientColorSpace::Oklab);
    let (inner, space) = rewrapped.unwrap_color_space();
    assert_eq!(space, GradientColorSpace::Oklab);
    assert!(matches!(inner, Shader::LinearGradient { .. }));
    assert_eq!(rewrapped.color_count(), 2);
    assert_eq!(rewrapped.check_stops(), Ok(()));

    #[cfg(feature = "serde")]
    {
        let encoded = serde_json::to_value(&rewrapped).expect("serializes");
        let decoded: Shader = serde_json::from_value(encoded.clone()).expect("round-trips");
        assert_eq!(decoded, rewrapped);

        let nested = serde_json::json!({
            "InColorSpace": {
                "shader": encoded,
                "color_space": "Oklab"
            }
        });
        assert!(
            serde_json::from_value::<Shader>(nested).is_err(),
            "nested InColorSpace must fail deserialization"
        );

        let solid = serde_json::to_value(Shader::solid(Color::RED)).expect("serializes solid");
        let wrapped_solid = serde_json::json!({
            "InColorSpace": {
                "shader": solid,
                "color_space": "Oklab"
            }
        });
        assert!(
            serde_json::from_value::<Shader>(wrapped_solid).is_err(),
            "InColorSpace over non-gradient must fail deserialization"
        );

        // Thread-local recursion guard resets on error so later deserializations succeed.
        let again: Shader = serde_json::from_value(encoded).expect("guard reset after error");
        assert_eq!(again, rewrapped);
    }
}

/// A rect, a path and a paint fill whose gradient's stops are out of order,
/// or whose stops do not match its colours, are each refused as one command
/// and counted under `gradients`; the fills before and after record, and
/// nothing counts as non-finite.
///
/// Red-check: drop the `every_paint` branch from `DisplayList::record_parts`
/// and every refused draw is recorded.
pub(crate) fn a_draw_whose_gradient_breaks_the_rule_is_refused_and_counted() {
    let shaders = [
        linear(vec![Color::RED, Color::BLUE], Some(vec![1.0, 0.0])),
        linear(vec![Color::RED, Color::BLUE], Some(vec![0.0])),
        linear(Vec::new(), None),
        linear(vec![Color::RED, Color::BLUE], Some(vec![0.6, 0.4]))
            .with_color_space(GradientColorSpace::Oklab),
    ];
    let mut path = Path::new();
    path.add_rect(rect());
    for shader in shaders {
        let broken = Paint::fill(Color::WHITE).with_shader(shader.clone());
        let list = flui_painting::testing::record(|canvas| {
            canvas.draw_rect(rect(), &Paint::fill(Color::GREEN));
            canvas.draw_rect(rect(), &broken);
            canvas.draw_path(&path, &broken);
            canvas.draw_paint(&broken);
            canvas.draw_rect(rect(), &Paint::fill(Color::GREEN));
        });
        let ops: Vec<&DrawOp> = list.iter().map(|command| command.op).collect();
        assert_eq!(ops.len(), 2, "{shader:?}: only the solid fills record");
        assert!(
            ops.iter()
                .all(|op| matches!(op, DrawOp::Rect { paint, .. } if paint.shader.is_none())),
            "{shader:?}: {ops:?}"
        );
        let refused = list.refused();
        assert_eq!(refused.gradients, 3, "{shader:?}");
        assert_eq!(refused.non_finite(), 0, "{shader:?}");
        assert_eq!(refused.perspective, 0, "{shader:?}");
    }
}

/// A non-finite stop is a geometry refusal, not a gradient one: the
/// finiteness check answers first.
pub(crate) fn a_non_finite_stop_counts_under_geometry() {
    let shader = linear(vec![Color::RED, Color::BLUE], Some(vec![f64::NAN, 0.0]));
    let list = flui_painting::testing::record(|canvas| {
        canvas.draw_rect(rect(), &Paint::fill(Color::WHITE).with_shader(shader));
    });
    assert!(list.is_empty());
    assert_eq!(list.refused().geometry, 1);
    assert_eq!(list.refused().gradients, 0);
}

/// A save layer whose paint's gradient breaks the rule still opens, so its
/// restore stays paired, and counts one refusal.
pub(crate) fn a_save_layer_whose_gradient_breaks_the_rule_still_opens() {
    let broken = Paint::fill(Color::WHITE)
        .with_shader(linear(vec![Color::RED, Color::BLUE], Some(vec![1.0, 0.0])));
    let list = flui_painting::testing::record(|canvas| {
        canvas.save_layer(Some(rect()), &broken);
        canvas.draw_rect(rect(), &Paint::fill(Color::GREEN));
        canvas.restore();
    });
    let ops: Vec<&DrawOp> = list.iter().map(|command| command.op).collect();
    assert!(
        matches!(
            ops.as_slice(),
            [
                DrawOp::SaveLayer { bounds, paint },
                DrawOp::Rect { .. },
                DrawOp::RestoreLayer
            ] if *bounds == Some(rect()) && paint.shader.is_none()
        ),
        "{ops:?}"
    );
    assert_eq!(list.refused().gradients, 1);
}

/// A decoration's gradient paints over an opaque paint, so the paint's alpha
/// leaves the gradient's colours as they are.
pub(crate) fn a_decorations_gradient_paints_over_an_opaque_paint() {
    let decoration = BoxDecoration::new().set_gradient(Some(Gradient::Linear(
        LinearGradient::horizontal(vec![Color::RED, Color::BLUE]),
    )));
    let list = flui_painting::testing::record(|canvas| {
        decoration.paint(
            canvas,
            rect(),
            DevicePixelRatio::ONE,
            DecorationPaintOptions::default(),
        );
    });
    let shaded: Vec<&DrawOp> = list
        .iter()
        .map(|command| command.op)
        .filter(|op| matches!(op, DrawOp::Rect { paint, .. } if paint.shader.is_some()))
        .collect();
    assert!(
        matches!(
            shaded.as_slice(),
            [DrawOp::Rect { paint, .. }] if paint.color.alpha_f32() == 1.0
        ),
        "{shaded:?}"
    );
}
