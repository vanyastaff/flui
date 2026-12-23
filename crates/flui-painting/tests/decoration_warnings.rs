//! The warnings a decoration gives once in a process, in a process of their own: a test beside
//! this one could have had them said already.

#![allow(
    clippy::disallowed_methods,
    reason = "test code catches a panic to assert on it (ADR-0303 §5)"
)]

use flui_foundation::geometry::{DevicePixelRatio, Offset, Rect};
use flui_painting::styling::{
    Border, BorderRadius, BorderRadiusExt, BorderSide, BorderStyle, BoxDecoration, Color,
    DecorationPaintOptions,
};
use flui_painting::{BoxShape, Canvas};

/// How many commands `decoration` records over `rect`.
fn painted(rect: Rect<f64>, decoration: &BoxDecoration) -> usize {
    let mut canvas = Canvas::new();
    decoration.paint(
        &mut canvas,
        rect,
        DevicePixelRatio::ONE,
        DecorationPaintOptions::default(),
    );
    canvas.finish().iter().count()
}

/// A subscriber that panics on a decoration's one-time warning fails that
/// paint or hit test alone: the next one of the same decoration works, and
/// the warning is not said again.
///
/// Red-check: raise either warning inside a `std::sync::Once` and every later
/// call panics on the poisoned gate.
#[test]
fn a_panicking_subscriber_does_not_end_a_decoration() {
    struct PanicsOnWarnings;
    impl tracing::Subscriber for PanicsOnWarnings {
        fn enabled(&self, metadata: &tracing::Metadata<'_>) -> bool {
            *metadata.level() == tracing::Level::WARN
        }
        fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
            tracing::span::Id::from_u64(1)
        }
        fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
        fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
        fn event(&self, _: &tracing::Event<'_>) {
            panic!("the subscriber fails on this warning");
        }
        fn enter(&self, _: &tracing::span::Id) {}
        fn exit(&self, _: &tracing::span::Id) {}
    }

    let rect = Rect::from_xywh(0.0, 0.0, 100.0, 100.0);
    let circle = || BoxDecoration::with_color(Color::RED).set_shape(BoxShape::Circle);
    let radius = circle().set_border_radius(Some(BorderRadius::circular(4.0)));
    let side = |color| Some(BorderSide::new(color, 2.0, BorderStyle::Solid));
    let colors = circle().set_border(Some(Border {
        top: side(Color::RED),
        right: side(Color::BLUE),
        bottom: side(Color::RED),
        left: side(Color::RED),
    }));
    let hit_and_painted = || {
        assert!(radius.hit_test(rect, Offset::new(50.0, 50.0)));
        assert_eq!(painted(rect, &radius), 1);
    };
    let fill_painted = || assert_eq!(painted(rect, &colors), 1);
    let uses: [(&str, &dyn Fn()); 2] = [
        ("a circle's border radius", &hit_and_painted),
        ("a circle's border of two colours", &fill_painted),
    ];
    for (warning, run) in uses {
        let heard = || {
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                tracing::subscriber::with_default(PanicsOnWarnings, run);
            }))
        };
        assert!(heard().is_err(), "{warning}: the subscriber heard it");
        for _ in 0..2 {
            assert!(
                heard().is_ok(),
                "{warning}: the call after the failed one works and warns no more"
            );
        }
    }
}
