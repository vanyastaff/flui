//! Integration tests for [`CupertinoPageScaffold`] — the navigation bar's
//! obstruction answer deciding whether content is padded below the bar or
//! runs under it, and that a navigation bar mounts as an overlay.

use std::cell::Cell;
use std::rc::Rc;

use flui_cupertino::{CupertinoNavigationBar, CupertinoPageScaffold};
use flui_objects::RenderConstrainedBox;
use flui_sdk::painting::styling::Color;
use flui_sdk::rendering::layout::Mounted;
use flui_sdk::view::environment::{MediaQuery, MediaQueryData};
use flui_sdk::view::prelude::*;
use flui_sdk::widgets::prelude::EdgeInsets;
use flui_sdk::widgets::{RawButton, SizedBox, Text};
use flui_testing::frame::RenderGeometry;
use flui_testing::scenario::tree::nodes_below_window;
use flui_testing::scenario::{TestWindow, Tester, WindowSpec};

/// The one `RenderConstrainedBox` of `boxes` sized exactly `width x height`:
/// the content marker, told apart by its size from the navigation bar's own
/// `SizedBox`.
pub(crate) fn sized(boxes: &[RenderGeometry], width: f64, height: f64) -> RenderGeometry {
    let found: Vec<&RenderGeometry> = boxes
        .iter()
        .filter(|geometry| {
            geometry.size.is_some_and(|size| {
                (size.width - width).abs() < 0.01 && (size.height - height).abs() < 0.01
            })
        })
        .collect();
    let [one] = found[..] else {
        panic!(
            "one RenderConstrainedBox sized {width}x{height}, found {}",
            found.len()
        );
    };
    *one
}

/// A content leaf that reports the `MediaQuery` top padding it builds under.
#[derive(Clone, StatelessView)]
struct TopPaddingReader(Rc<Cell<Option<f64>>>);

impl StatelessView for TopPaddingReader {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        self.0
            .set(MediaQuery::padding_of(ctx).map(|padding| padding.top));
        SizedBox::new(60.0, 30.0)
    }
}

/// The scaffold asks the bar whether it fully obstructs the content
/// (`flutter/flutter@3.50.1 packages/flutter/lib/src/cupertino/page_scaffold.dart:164`).
/// Under the default, translucent bar the content starts at the top, behind
/// the bar, and reads the obstructed height (44 + the 20-point top inset) as
/// its `MediaQuery` top padding; under an opaque bar the content is pushed
/// down by that height and its top padding is consumed.
#[test]
fn content_runs_under_a_translucent_bar_and_below_an_opaque_one() {
    let opaque = Color::from_argb(0xFFF9_F9F9);
    for (name, bar, expected_top, expected_padding_top) in [
        ("translucent", CupertinoNavigationBar::new(), 0.0, 64.0),
        (
            "opaque",
            CupertinoNavigationBar::new().background_color(opaque),
            64.0,
            0.0,
        ),
    ] {
        let media = MediaQueryData {
            view_padding: EdgeInsets::new(20.0, 0.0, 0.0, 0.0),
            ..MediaQueryData::default()
        };
        let padding_top = Rc::new(Cell::new(None));
        let mut t = Tester::mount_unobserved(
            MediaQuery::new(
                media,
                CupertinoPageScaffold::new(TopPaddingReader(Rc::clone(&padding_top)))
                    .navigation_bar(bar),
            ),
            TestWindow::new(WindowSpec::new(400, 600)),
        );

        let boxes = t.frame().render_all::<Mounted<RenderConstrainedBox>>();
        let content = sized(&boxes, 60.0, 30.0)
            .rect()
            .unwrap_or_else(|| panic!("{name}: the content is laid out"));
        assert!(
            (content.min.y - expected_top).abs() < 0.01,
            "{name}: the content starts at y={expected_top}: {content:?}"
        );
        let read = padding_top
            .get()
            .unwrap_or_else(|| panic!("{name}: the content built under a MediaQuery"));
        assert!(
            (read - expected_padding_top).abs() < 0.01,
            "{name}: the content reads a top padding of {expected_padding_top}, read {read}"
        );
        t.finish();
    }
}

/// The content is declared before the navigation bar, which is drawn over it, and visited after.
#[test]
fn tab_comes_to_the_bar_before_the_content() {
    let button = |name: &'static str| RawButton::new(Text::new(name)).on_pressed(|_ctx| {});
    let mut t = Tester::mount(
        CupertinoPageScaffold::new(button("Content"))
            .navigation_bar(CupertinoNavigationBar::new().trailing(button("Edit"))),
    );
    for name in ["Edit", "Content"] {
        t.press_keys(&["Tab"]);
        let tree = t.snapshot();
        let focused = nodes_below_window(&tree)
            .into_iter()
            .find(|node| node.focused)
            .and_then(|node| node.name.as_deref());
        assert_eq!(focused, Some(name));
    }
    t.finish();
}
