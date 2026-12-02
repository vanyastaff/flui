//! `SliverFractionalPadding`: the inset it lays its sliver out after, a
//! rebuild with another fraction, and the fractions it refuses.

use flui_foundation::geometry::Size;
use flui_testing::fixture::Constrain;
use flui_testing::scenario::{Tester, find};
use flui_view::prelude::*;
use flui_widgets::{CustomScrollView, SizedBox, SliverFractionalPadding, SliverToBoxAdapter, Text};

/// The window the scroll view fills.
const WINDOW: Size = Size::new(300.0, 400.0);

/// A scroll view of a 50-pixel sliver of the text `Inside`, padded by
/// `fraction` of the window's height at each end.
fn padded(fraction: f64) -> impl IntoView {
    Constrain::tight(WINDOW).child(CustomScrollView::new((SliverFractionalPadding::try_new(
        fraction,
    )
    .expect("a finite nonnegative fraction")
    .child(
        SliverToBoxAdapter::new()
            .child(SizedBox::new(WINDOW.width, 50.0).child(Text::new("Inside"))),
    ),)))
}

/// The padded sliver starts after its fraction of the viewport, and a parent
/// that rebuilds the padding with another fraction moves it there with no
/// remount. A negative fraction and one that is not finite are refused.
#[test]
fn a_sliver_fractional_padding_pads_by_its_current_fraction() {
    let mut t = Tester::mount(padded(0.1));
    assert_eq!(t.rect(&find::text("Inside")).y, 0.1 * WINDOW.height);

    t.replace_root(padded(0.25));
    assert_eq!(
        t.rect(&find::text("Inside")).y,
        0.25 * WINDOW.height,
        "the rebuilt padding takes its new fraction"
    );
    t.finish();

    for refused in [-0.1, f64::NAN, f64::INFINITY] {
        assert!(
            SliverFractionalPadding::try_new(refused).is_err(),
            "{refused}"
        );
    }
}
