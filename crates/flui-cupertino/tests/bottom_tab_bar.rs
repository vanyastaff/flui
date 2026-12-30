//! Integration tests for [`CupertinoTabBar`]: that every item mounts, its items' semantics
//! as tabs in a tab list and their activation, and the hairline top border.

use flui_cupertino::{CupertinoTabBar, CupertinoTabBarItem};
use flui_sdk::geometry::DevicePixelRatio;
use flui_sdk::painting::DrawOp;
use flui_sdk::view::environment::{MediaQuery, MediaQueryData};
use flui_sdk::widgets::{Icon, IconData};
use flui_testing::scenario::tree::children_of;
use flui_testing::scenario::{TestWindow, Tester, WindowSpec, find};

fn two_items() -> Vec<CupertinoTabBarItem> {
    vec![
        CupertinoTabBarItem::new(Icon::new(IconData::new(0xF3A1))).label("Home"),
        CupertinoTabBarItem::new(Icon::new(IconData::new(0xF3A2))).label("Settings"),
    ]
}

/// The window a bar fills: 400 points across, its default 50 tall.
fn bar_window() -> TestWindow {
    TestWindow::new(WindowSpec::new(400, 50))
}

/// Every item's icon and label reach the submitted paint commands, independently
/// of the render objects used to compose them. This is not a rasterization test.
pub fn every_item_mounts_its_icon_and_label() {
    let mut t = Tester::mount_unobserved(CupertinoTabBar::new(two_items()), bar_window());

    let mut painted = Vec::new();
    for command in t.frame().draw_list() {
        if let DrawOp::Paragraph { paragraph, .. } = command.op {
            assert!(paragraph.line_count() > 0, "item text must be laid out");
            painted.push(paragraph.text().to_owned());
        }
    }
    painted.sort();
    let mut expected = ["\u{f3a1}", "\u{f3a2}", "Home", "Settings"];
    expected.sort_unstable();
    assert_eq!(
        painted, expected,
        "the bar paints, and each icon and label paints once"
    );
    t.finish();
}

/// The item row is a tab list and each item one tab that holds its label and says whether it is
/// the current tab; with `on_tap` a screen reader's activation of a tab (`select`, AccessKit's
/// click) taps its item, and without one the activation is refused as an action the item does not
/// take, though its tab lists `select` as UI Automation offers it by role; the item is not
/// disabled, as a `GestureDetector` without a handler is not.
///
/// Red-check: give the item description the `Button` role (no node of role
/// tab), or drop its `selected` (no item reports its selection).
/// ```diff
/// src/bottom_tab_bar.rs
/// -                    .semantics(Description::new(SemanticsRole::Tab).selected(is_active));
/// +                    .semantics(Description::new(SemanticsRole::Button).selected(is_active));
/// ```
/// ```diff
/// src/bottom_tab_bar.rs
/// -                    .semantics(Description::new(SemanticsRole::Tab).selected(is_active));
/// +                    .semantics(Description::new(SemanticsRole::Tab));
/// ```
pub fn each_item_is_one_node_its_click_reaches_on_tap() {
    use std::cell::Cell;
    use std::rc::Rc;

    use flui_protocol::error::ErrorCode;
    use flui_protocol::tree::outline;
    use flui_protocol::wire::{ActionName, Role};
    use flui_testing::scenario::TestError;

    for tappable in [true, false] {
        let name = if tappable {
            "with on_tap"
        } else {
            "without on_tap"
        };
        let tapped = Rc::new(Cell::new(None));
        let mut bar = CupertinoTabBar::new(two_items()).current_index(1);
        if tappable {
            let tapped = Rc::clone(&tapped);
            bar = bar.on_tap(move |_ctx, index| tapped.set(Some(index)));
        }
        let mut t = Tester::mount_in(bar, bar_window());
        let tree = t.snapshot();
        let shown = outline(&tree.nodes);
        for (label, selected) in [("Home", false), ("Settings", true)] {
            let node = t.read(&find::text(label).within(find::role(Role::TabList)));
            assert_eq!(node.role, Role::Tab, "{name}: {label}\n{shown}");
            assert!(
                children_of(&tree, node.id).is_some_and(|below| below.is_empty()),
                "{name}: {label} holds its label alone\n{shown}"
            );
            assert_eq!(node.selected, Some(selected), "{name}: {label}\n{shown}");
            assert!(!node.disabled, "{name}: {label}\n{shown}");
            assert!(
                node.actions.contains(&ActionName::Select),
                "{name}: {label} offers a screen reader's activation\n{shown}"
            );
        }
        for (index, label) in ["Home", "Settings"].into_iter().enumerate() {
            tapped.set(None);
            let activated = t.try_semantics_action(&find::text(label), ActionName::Select);
            if tappable {
                activated.unwrap_or_else(|error| panic!("{name}: {label} takes a click: {error}"));
                t.pump();
                assert_eq!(
                    tapped.get(),
                    Some(index),
                    "a click on {label} taps its item"
                );
            } else {
                assert!(
                    matches!(
                        &activated,
                        Err(TestError::Agent { error, .. }) if error.code == ErrorCode::ActionUnsupported
                    ),
                    "{name}: {label} without a tap refuses the click: {activated:?}"
                );
                assert_eq!(tapped.get(), None, "{name}: {label}");
            }
        }
        t.finish();
    }
}

/// The default top border is one device pixel tall at the bar's top edge,
/// `0x4D000000` in light and `0x29000000` in dark
/// (`flutter/flutter@3.50.1 packages/flutter/lib/src/cupertino/bottom_tab_bar.dart:75`);
/// `border(None)` removes it and a custom border replaces it.
pub fn the_default_border_is_a_hairline_and_border_replaces_it() {
    use flui_sdk::painting::styling::{Border, BorderSide, BorderStyle, Color};
    use flui_sdk::platform::Brightness;

    let light = Color::from_argb(0x4D00_0000);
    let dark = Color::from_argb(0x2900_0000);
    let custom = Color::from_argb(0xFFFF_0000);
    let custom_border = Border::new(
        Some(BorderSide::new(custom, 2.0, BorderStyle::Solid)),
        None,
        None,
        None,
    );
    let cases = [
        ("light default", Brightness::Light, None, Some((light, 0.5))),
        ("dark default", Brightness::Dark, None, Some((dark, 0.5))),
        ("removed", Brightness::Light, Some(None), None),
        (
            "custom",
            Brightness::Light,
            Some(Some(custom_border)),
            Some((custom, 2.0)),
        ),
    ];
    for (name, brightness, border, expected) in cases {
        let media = MediaQueryData {
            device_pixel_ratio: 2.0,
            platform_brightness: brightness,
            ..MediaQueryData::default()
        };
        let mut bar = CupertinoTabBar::new(two_items());
        if let Some(border) = border {
            bar = bar.border(border);
        }
        let mut t = Tester::mount_unobserved(
            MediaQuery::new(media, bar),
            TestWindow::new(
                WindowSpec::new(400, 50)
                    .scale(DevicePixelRatio::try_new(2.0).expect("a screen ratio")),
            ),
        );
        // The window opens at ratio 2, so a command's transform maps to device pixels.
        let sides: Vec<_> = t
            .frame()
            .draw_list()
            .into_iter()
            .filter_map(|command| match command.op {
                DrawOp::Rect { rect, paint } if [light, dark, custom].contains(&paint.color) => {
                    Some((paint.color, command.transform.transform_rect(&rect)))
                }
                _ => None,
            })
            .collect();
        t.finish();
        match expected {
            None => assert!(sides.is_empty(), "{name}: no border: {sides:?}"),
            Some((color, height)) => {
                let [(painted, rect)] = sides.as_slice() else {
                    panic!("{name}: one border side: {sides:?}");
                };
                assert_eq!(*painted, color, "{name}: the border's colour");
                assert!(
                    (rect.height() - height * 2.0).abs() < 1e-9 && rect.min.y.abs() < 1e-9,
                    "{name}: a {height}-point side along the top edge: {rect:?}"
                );
            }
        }
    }
}

/// Each item says its place among the tabs as its hint, "Tab 2 of 2" in English, as Flutter
/// 3.50.1's `tabSemanticsLabel` does.
pub fn a_tab_says_its_place_among_the_tabs() {
    use flui_protocol::wire::Role;

    let mut t = Tester::mount_in(CupertinoTabBar::new(two_items()), bar_window());
    let hints: Vec<Option<String>> = ["Home", "Settings"]
        .into_iter()
        .map(|label| {
            t.read(&find::text(label).within(find::role(Role::TabList)))
                .description
        })
        .collect();
    t.finish();
    assert_eq!(
        hints,
        [Some("Tab 1 of 2".to_owned()), Some("Tab 2 of 2".to_owned())]
    );
}
