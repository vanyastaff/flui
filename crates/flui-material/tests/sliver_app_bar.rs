//! `SliverAppBar` mounted in a window: a real collapsing app bar through the full render
//! pipeline.
//!
//! The extent arithmetic is unit-tested in `sliver_app_bar.rs` itself; what only a mount can
//! prove is the composition: the delegate builds the real `AppBar` through the
//! build-during-layout seam, the header tracks the computed extents as the scroll offset
//! changes, and `pinned` actually holds the collapsed bar on screen.

use flui_material::{SliverAppBar, Theme, ThemeData};
use flui_objects::RenderSliverPinnedPersistentHeader;
use flui_sdk::view::{BoxedView, IntoView, ViewExt};
use flui_sdk::widgets::{
    CustomScrollView, ScrollController, ScrollView, SizedBox, SliverToBoxAdapter, Text,
};
use flui_testing::scenario::{TestWindow, Tester, WindowSpec};

fn trailing_content() -> BoxedView {
    SliverToBoxAdapter::new()
        .child(SizedBox::new(400.0, 800.0))
        .into_view()
        .boxed()
}

/// `bar` above content taller than the window, scrolled to `offset`. The window has no safe
/// area, so the extents stay the bare formulas.
fn scroll_view_at(offset: f64, bar: SliverAppBar) -> Theme {
    Theme::new(
        ThemeData::light(),
        CustomScrollView::new((bar, trailing_content()))
            .controller(ScrollController::with_initial_scroll_offset(offset)),
    )
}

/// Scrolled deep, a pinned bar collapses to, and holds, its collapsed extent (the toolbar
/// height, with no bottom and no inset). The header lays its child out to that extent and
/// paints all of it, as the window leaves it the room: the header's paint extent is the
/// child's box.
#[test]
fn a_pinned_bar_holds_its_collapsed_height_at_deep_scroll() {
    let bar = SliverAppBar::new()
        .title(Text::new("FLUI"))
        .expanded_height(200.0)
        .pinned(true);

    let mut t = Tester::mount_in(
        scroll_view_at(0.0, bar.clone()),
        TestWindow::new(WindowSpec::new(400, 600)),
    );
    t.replace_root(scroll_view_at(500.0, bar));

    let header = t
        .frame()
        .only::<RenderSliverPinnedPersistentHeader>()
        .expect("a pinned header in the tree")
        .sliver
        .expect("the header is laid out");
    assert_eq!(
        header.paint_extent, 56.0,
        "a pinned bar's box collapses to the toolbar height and stays"
    );
    t.finish();
}
