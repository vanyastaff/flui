//! The warning a decoration gives once in a process, in a process of its own: a test beside
//! this one could have had it said already.

#![allow(
    clippy::disallowed_methods,
    reason = "tests of this crate that ask for what production may not are not moved yet (ADR-0634 §3)"
)]

use flui_foundation::geometry::{DevicePixelRatio, Offset, Rect};
use flui_painting::styling::{
    BorderRadius, BorderRadiusExt, BoxDecoration, Color, DecorationPaintOptions,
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
/// Red-check: raise the warning inside a `std::sync::Once` and every later call panics on the
/// poisoned gate.
/// ```diff
/// src/styling/box_decoration_paint.rs
/// -        if decoration.border_radius.is_some() && first_to_warn(&WARNED_CIRCLE_BORDER_RADIUS) {
/// -            tracing::warn!(
/// +        static GIVEN: std::sync::Once = std::sync::Once::new();
/// +        if decoration.border_radius.is_some() {
/// +            GIVEN.call_once(|| tracing::warn!(
/// @@
/// -                 per process)"
/// -            );
/// +                 per process)"
/// +            ));
/// ```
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
    let radius = BoxDecoration::with_color(Color::RED)
        .set_shape(BoxShape::Circle)
        .set_border_radius(Some(BorderRadius::circular(4.0)));
    let hit_and_painted = || {
        assert!(radius.hit_test(rect, Offset::new(50.0, 50.0)));
        assert_eq!(painted(rect, &radius), 1);
    };
    let heard = || {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            tracing::subscriber::with_default(PanicsOnWarnings, hit_and_painted);
        }))
    };
    assert!(heard().is_err(), "the subscriber heard the warning");
    for _ in 0..2 {
        assert!(
            heard().is_ok(),
            "the call after the failed one works and warns no more"
        );
    }
}
