//! `FlexibleSpaceBar` mounted in a collapsing `SliverAppBar`: the two observables Flutter's
//! formulas produce, a background that fades as the bar collapses and parallaxes upward at a
//! quarter of the collapse distance.
//!
//! The formulas themselves (`t`, the fade window) are unit-tested value-exact in
//! `flexible_space_bar.rs`; what only a mount can prove is the plumbing: the delegate
//! republishes `FlexibleSpaceBarSettings` on every seam rebuild, and the widget
//! re-interpolates from it.

use flui_material::{FlexibleSpaceBar, SliverAppBar, Theme, ThemeData};
use flui_objects::RenderOpacity;
use flui_rendering::layout::Mounted;
use flui_sdk::painting::styling::Color;
use flui_sdk::view::{BoxedView, IntoView, ViewExt};
use flui_sdk::widgets::{
    ColoredBox, CustomScrollView, ScrollController, ScrollView, SizedBox, SliverToBoxAdapter, Text,
};
use flui_testing::scenario::{TestWindow, Tester, WindowSpec};

fn trailing_content() -> BoxedView {
    SliverToBoxAdapter::new()
        .child(SizedBox::new(400.0, 800.0))
        .into_view()
        .boxed()
}

fn bar_at(offset: f64) -> Theme {
    let bar = SliverAppBar::new()
        .title(Text::new("FLUI"))
        .expanded_height(200.0)
        .pinned(true)
        .flexible_space(
            FlexibleSpaceBar::new().background(ColoredBox::new(Color::rgb(10, 20, 30))),
        );
    Theme::new(
        ThemeData::light(),
        CustomScrollView::new((bar, trailing_content()))
            .controller(ScrollController::with_initial_scroll_offset(offset)),
    )
}

/// Collapsed under a deep pinned scroll (`t = 1`): the background has faded out entirely and
/// drifted up by a quarter of the collapse distance: `delta = 200 − 56 = 144`, so `top = −36`.
/// The window has no safe area, so the collapsed extent is the bare toolbar height.
#[test]
fn collapsed_background_fades_out_and_parallaxes_up() {
    let mut t = Tester::mount_in(bar_at(0.0), TestWindow::new(WindowSpec::new(400, 600)));
    t.replace_root(bar_at(500.0));

    let faded = t
        .frame()
        .read_all::<Mounted<RenderOpacity>, f64>(|node| node.configuration().opacity());
    let [(fade, opacity)] = faded.as_slice() else {
        panic!("one fade wrapper in the tree, found {}", faded.len());
    };
    assert_eq!(
        *opacity, 0.0,
        "fully collapsed, the background must have faded to 0"
    );
    assert_eq!(
        fade.offset.dy, -36.0,
        "CollapseMode::parallax drifts the background up by delta/4 (144/4 = 36) at t = 1"
    );
    t.finish();
}
