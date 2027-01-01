//! Integration tests for [`CupertinoNavigationBar`] — the 44pt persistent
//! height contract, the hairline border's alpha, background
//! resolution against the theme, the top safe-area inset, and that
//! leading/middle/trailing all actually reach the mounted render tree.
//!
//! `SafeArea` (`nav_bar.rs`'s own self-padding, as `flui-material`'s `AppBar`)
//! reads `MediaQuery::of` unconditionally. A test reads the `MediaQuery` the
//! runtime publishes for its window, and one that needs another device pixel
//! ratio wraps the bar in its own.

use crate::page_scaffold::sized;
use flui_cupertino::{CupertinoColors, CupertinoNavigationBar};
use flui_objects::{RenderBackdropFilter, RenderClipRect, RenderConstrainedBox, RenderParagraph};
use flui_protocol::wire::Role;
use flui_sdk::geometry::DevicePixelRatio;
use flui_sdk::painting::styling::Color;
use flui_sdk::platform::Brightness;
use flui_sdk::rendering::layout::Mounted;
use flui_sdk::view::environment::{MediaQuery, MediaQueryData};
use flui_sdk::widgets::{SizedBox, Text};
use flui_testing::scenario::{TestWindow, Tester, WindowSpec, find};

/// A window the size of a bar `height` points tall across 400 points.
fn bar_window(height: u32) -> TestWindow {
    TestWindow::new(WindowSpec::new(400, height))
}

/// `leading`/`middle`/`trailing` all reach the mounted render tree, not just
/// the constructor's stored fields — proven by a delta against a bar with
/// none of the three set (whose own outer `SizedBox` already contributes one
/// `RenderConstrainedBox`, so an absolute count would be misleading).
#[test]
fn leading_middle_and_trailing_all_mount() {
    let mut empty = Tester::mount_unobserved(CupertinoNavigationBar::new(), bar_window(44));
    let empty_constrained_box_count = empty
        .frame()
        .render_all::<Mounted<RenderConstrainedBox>>()
        .len();
    empty.finish();

    let mut t = Tester::mount_unobserved(
        CupertinoNavigationBar::new()
            .leading(SizedBox::new(20.0, 20.0))
            .middle(Text::new("Settings"))
            .trailing(SizedBox::new(20.0, 20.0)),
        bar_window(44),
    );
    let mut frame = t.frame();
    frame
        .only::<RenderParagraph>()
        .expect("the middle Text must mount as a RenderParagraph");
    assert_eq!(
        frame.render_all::<Mounted<RenderConstrainedBox>>().len(),
        empty_constrained_box_count + 2,
        "both the leading and trailing SizedBox must mount, on top of the bar's own"
    );
    t.finish();
}

/// The middle is the page title, so a screen reader's heading navigation
/// reaches it as a level-one heading named by its text.
#[test]
fn the_middle_announces_as_a_level_one_heading() {
    let mut t = Tester::mount_in(
        CupertinoNavigationBar::new().middle(Text::new("Settings")),
        bar_window(44),
    );
    let heading = t.read(&find::role(Role::Heading));
    assert_eq!(heading.name.as_deref(), Some("Settings"), "{heading:?}");
    assert_eq!(heading.level, Some(1), "{heading:?}");
    t.finish();
}

/// The default bottom border is one device pixel: `1 / device_pixel_ratio`
/// logical pixels tall, along the bar's bottom edge, in the separator's colour of the theme at every
/// ratio. Flutter spells it as width `0.0`
/// (`flutter/flutter@3.50.1 packages/flutter/lib/src/cupertino/nav_bar.dart:111`).
#[test]
fn the_default_border_is_one_device_pixel() {
    use flui_sdk::painting::DrawOp;

    let separator = CupertinoColors::SEPARATOR;
    let cases = [
        (1.0, Brightness::Light, separator.color),
        (2.0, Brightness::Light, separator.color),
        (3.0, Brightness::Light, separator.color),
        (2.0, Brightness::Dark, separator.dark_color),
    ];
    for (ratio, brightness, line) in cases {
        let media = MediaQueryData {
            device_pixel_ratio: ratio,
            platform_brightness: brightness,
            ..MediaQueryData::default()
        };
        let mut t = Tester::mount_unobserved(
            MediaQuery::new(media, CupertinoNavigationBar::new()),
            TestWindow::new(
                WindowSpec::new(400, 44)
                    .scale(DevicePixelRatio::try_new(ratio).expect("a screen ratio")),
            ),
        );
        // The window opens at `ratio`, so a command's transform maps to device pixels.
        let borders: Vec<_> = t
            .frame()
            .draw_list()
            .into_iter()
            .filter_map(|command| match command.op {
                DrawOp::Rect { rect, paint } if paint.color == line => {
                    Some(command.transform.transform_rect(&rect))
                }
                _ => None,
            })
            .collect();
        let [border] = borders.as_slice() else {
            panic!("at ratio {ratio} the bar paints one border side: {borders:?}");
        };
        assert!(
            (border.height() - 1.0).abs() < 1e-9,
            "at ratio {ratio} the border is one device pixel tall: {border:?}"
        );
        assert!(
            (border.max.y - 44.0 * ratio).abs() < 1e-9
                && (border.width() - 400.0 * ratio).abs() < 1e-9,
            "at ratio {ratio} the border runs along the bar's bottom edge: {border:?}"
        );
        t.finish();
    }
}

/// One layout of the toolbar: the slot widths, the direction, and where each
/// slot's box must land.
struct ToolbarCase {
    name: &'static str,
    direction: flui_sdk::foundation::TextDirection,
    leading_width: f64,
    middle_width: f64,
    trailing_width: f64,
    /// The left edges of the leading, middle and trailing boxes, and the
    /// middle box's laid-out width.
    expected_left: (f64, f64, f64),
    expected_middle_width: f64,
}

/// `middle` is centred on the bar's full width while it keeps 6 points from
/// `leading` and `trailing` (each 16 points in from its edge), moves toward
/// the side with room when centring would reach a side, and is limited to
/// the space between them when wider than that; in a right-to-left context
/// `leading` is on the right. The laid-out boxes never overlap. Flutter:
/// `NavigationToolbar` with `middleSpacing: 6.0`
/// (`flutter/flutter@3.50.1 packages/flutter/lib/src/cupertino/nav_bar.dart:1845`).
#[test]
fn the_middle_is_centred_until_it_would_reach_a_side() {
    use flui_sdk::foundation::TextDirection;
    use flui_sdk::widgets::Directionality;

    // Heights tell the three boxes apart from each other and from the bar's
    // own 400x44 box: leading 10, middle 14, trailing 12.
    let cases = [
        ToolbarCase {
            name: "a short middle is centred on the full width",
            direction: TextDirection::Ltr,
            leading_width: 100.0,
            middle_width: 60.0,
            trailing_width: 20.0,
            // Centred: (400 - 60) / 2.
            expected_left: (16.0, 170.0, 364.0),
            expected_middle_width: 60.0,
        },
        ToolbarCase {
            name: "a middle that would reach leading starts after it",
            direction: TextDirection::Ltr,
            leading_width: 100.0,
            middle_width: 200.0,
            trailing_width: 20.0,
            // Leading's slot is 16 + 100, plus the 6-point spacing.
            expected_left: (16.0, 122.0, 364.0),
            expected_middle_width: 200.0,
        },
        ToolbarCase {
            name: "a middle that would reach trailing ends before it",
            direction: TextDirection::Ltr,
            leading_width: 20.0,
            middle_width: 200.0,
            trailing_width: 100.0,
            // Trailing's slot starts at 400 - 116; 6 points before it.
            expected_left: (16.0, 78.0, 284.0),
            expected_middle_width: 200.0,
        },
        ToolbarCase {
            name: "a middle wider than the gap is limited to it",
            direction: TextDirection::Ltr,
            leading_width: 100.0,
            middle_width: 300.0,
            trailing_width: 20.0,
            // 400 - 116 - 36 - 2 * 6.
            expected_left: (16.0, 122.0, 364.0),
            expected_middle_width: 236.0,
        },
        ToolbarCase {
            name: "right to left puts leading on the right",
            direction: TextDirection::Rtl,
            leading_width: 100.0,
            middle_width: 200.0,
            trailing_width: 20.0,
            // The left-to-right layout mirrored: 400 - 122 - 200 for middle.
            expected_left: (284.0, 78.0, 16.0),
            expected_middle_width: 200.0,
        },
    ];

    for case in cases {
        let name = case.name;
        let mut t = Tester::mount_unobserved(
            Directionality::new(
                case.direction,
                CupertinoNavigationBar::new()
                    .leading(SizedBox::new(case.leading_width, 10.0))
                    .middle(SizedBox::new(case.middle_width, 14.0))
                    .trailing(SizedBox::new(case.trailing_width, 12.0)),
            ),
            bar_window(44),
        );
        let boxes = t.frame().render_all::<Mounted<RenderConstrainedBox>>();
        let rect = |width, height| {
            let placed = sized(&boxes, width, height)
                .rect()
                .unwrap_or_else(|| panic!("{name}: a {width}x{height} box is laid out"));
            (placed.min.x, placed.min.y, placed.max.x)
        };
        let (leading_left, leading_top, leading_right) = rect(case.leading_width, 10.0);
        let (middle_left, middle_top, middle_right) = rect(case.expected_middle_width, 14.0);
        let (trailing_left, trailing_top, trailing_right) = rect(case.trailing_width, 12.0);

        let (expected_leading, expected_middle, expected_trailing) = case.expected_left;
        for (slot, left, expected) in [
            ("leading", leading_left, expected_leading),
            ("middle", middle_left, expected_middle),
            ("trailing", trailing_left, expected_trailing),
        ] {
            assert!(
                (left - expected).abs() < 0.01,
                "{name}: {slot} starts at x={left}, expected {expected}"
            );
        }
        for (slot, top, height) in [
            ("leading", leading_top, 10.0),
            ("middle", middle_top, 14.0),
            ("trailing", trailing_top, 12.0),
        ] {
            assert!(
                (top - (44.0 - height) / 2.0).abs() < 0.01,
                "{name}: {slot} is centred vertically, at y={top}"
            );
        }
        let (left_side, right_side) = match case.direction {
            TextDirection::Ltr => (leading_right, trailing_left),
            TextDirection::Rtl => (trailing_right, leading_left),
        };
        assert!(
            middle_left >= left_side && middle_right <= right_side,
            "{name}: middle [{middle_left}, {middle_right}] overlaps a side \
             (sides end at {left_side} and start at {right_side})"
        );
        t.finish();
    }
}

/// Behind a translucent background (the theme's default) each bar blurs its
/// backdrop with a sigma-10 Gaussian blur; behind an opaque one the same
/// filter stays mounted, switched off, and pushes no backdrop-filter layer.
/// No bar adds a clip. Flutter:
/// `flutter/flutter@3.50.1 packages/flutter/lib/src/cupertino/nav_bar.dart:252`.
#[test]
fn a_translucent_bar_blurs_its_backdrop_and_an_opaque_one_does_not() {
    use flui_cupertino::{CupertinoTabBar, CupertinoTabBarItem};
    use flui_painting::paint::ImageFilter;
    use flui_sdk::view::BoxedView;
    use flui_sdk::view::prelude::*;
    use flui_sdk::widgets::{Icon, IconData};

    let opaque = Color::from_argb(0xFF20_2020);
    let tab_bar = || {
        CupertinoTabBar::new(vec![
            CupertinoTabBarItem::new(Icon::new(IconData::new(0xF3A1))).label("Home"),
            CupertinoTabBarItem::new(Icon::new(IconData::new(0xF3A2))).label("Settings"),
        ])
    };
    let cases: [(&str, BoxedView, bool, u32); 4] = [
        (
            "translucent navigation bar",
            CupertinoNavigationBar::new().boxed(),
            true,
            44,
        ),
        (
            "opaque navigation bar",
            CupertinoNavigationBar::new()
                .background_color(opaque)
                .boxed(),
            false,
            44,
        ),
        ("translucent tab bar", tab_bar().boxed(), true, 50),
        (
            "opaque tab bar",
            tab_bar().background_color(opaque).boxed(),
            false,
            50,
        ),
    ];
    for (name, bar, blurs, height) in cases {
        let mut t = Tester::mount_in(bar, bar_window(height));
        let mut frame = t.frame();
        let filter = frame
            .only::<Mounted<RenderBackdropFilter>>()
            .unwrap_or_else(|error| panic!("{name}: one backdrop filter: {error}"));
        let size = filter
            .size
            .unwrap_or_else(|| panic!("{name}: the filter is laid out"));
        assert!(
            (size.width - 400.0).abs() < 0.01 && (size.height - f64::from(height)).abs() < 0.01,
            "{name}: the filter covers the bar: {size:?}"
        );
        let blur = frame
            .read::<Mounted<RenderBackdropFilter>, ImageFilter>(&find::root(), |filter| {
                filter.configuration().filter().clone()
            })
            .unwrap_or_else(|error| panic!("{name}: the filter's image filter: {error}"));
        assert!(
            matches!(
                blur,
                ImageFilter::Blur {
                    sigma_x, sigma_y, ..
                } if sigma_x.get() == 10.0 && sigma_y.get() == 10.0
            ),
            "{name}: a sigma-10 blur: {blur:?}"
        );
        let layers = frame.layers();
        let filter_layers = layers
            .kinds()
            .filter(|&kind| kind == "BackdropFilter")
            .count();
        assert_eq!(
            filter_layers,
            usize::from(blurs),
            "{name}: the filter is switched {}:\n{layers}",
            if blurs { "on" } else { "off" }
        );
        assert!(
            frame.render_all::<Mounted<RenderClipRect>>().is_empty(),
            "{name}: the filter already covers only the bar; no clip"
        );
        t.finish();
    }
}

/// A `leading` whose `create_state` is counted.
#[derive(Clone)]
struct CountedLeading(std::rc::Rc<std::cell::Cell<u32>>);

impl flui_sdk::view::View for CountedLeading {
    fn create_element(self: std::rc::Rc<Self>) -> flui_sdk::view::element::ElementKind {
        flui_sdk::view::element::ElementKind::stateful(self)
    }
}

impl flui_sdk::view::prelude::StatefulView for CountedLeading {
    type State = CountedLeadingState;

    fn create_state(&self, _ctx: &dyn flui_sdk::view::prelude::LifecycleContext) -> Self::State {
        self.0.set(self.0.get() + 1);
        CountedLeadingState
    }
}

struct CountedLeadingState;

impl flui_sdk::view::prelude::ViewState<CountedLeading> for CountedLeadingState {
    fn build(
        &self,
        _view: &CountedLeading,
        _ctx: &dyn flui_sdk::view::prelude::BuildContext,
    ) -> impl flui_sdk::view::prelude::IntoView {
        SizedBox::new(20.0, 20.0)
    }
}

/// A bar whose background crosses full opacity, either way, keeps its
/// slots' elements: the leading slot's state is created once, and the filter
/// is switched rather than mounted or removed.
#[test]
fn a_bar_whose_background_crosses_full_opacity_keeps_its_slots_state() {
    let created = std::rc::Rc::new(std::cell::Cell::new(0));
    let bar = |background: Color| {
        CupertinoNavigationBar::new()
            .leading(CountedLeading(std::rc::Rc::clone(&created)))
            .background_color(background)
    };
    let translucent = Color::from_argb(0xF0F9_F9F9);
    let opaque = Color::from_argb(0xFFF9_F9F9);
    let mut t = Tester::mount_unobserved(bar(translucent), bar_window(44));
    for (step, background) in [("opaque", opaque), ("translucent again", translucent)] {
        t.replace_root(bar(background));
        assert_eq!(
            created.get(),
            1,
            "{step}: the leading slot keeps the state it was created with"
        );
    }
    t.finish();
}

/// The clock over the bar is seen on the bar's own background, and through a clear one on the page's.
#[test]
fn the_bar_names_the_icons_seen_on_its_background() {
    use flui_objects::RenderAnnotatedRegion;
    use flui_sdk::platform::SystemUiOverlayStyle::{self, Dark, Light};

    for (background, named_by_page, icons) in [
        (None, None, Dark),
        (Some(Color::rgb(0x31, 0x1b, 0x92)), None, Light),
        (Some(Color::TRANSPARENT), None, Dark),
        (None, Some(Light), Light),
    ] {
        let mut bar = CupertinoNavigationBar::new();
        if let Some(background) = background {
            bar = bar.background_color(background);
        }
        if let Some(style) = named_by_page {
            bar = bar.system_overlay_style(style);
        }
        let mut t = Tester::mount_unobserved(bar, bar_window(44));
        let named = t
            .frame()
            .read_all(|region: &Mounted<RenderAnnotatedRegion>| {
                region
                    .configuration()
                    .value()
                    .downcast_ref::<SystemUiOverlayStyle>()
                    .copied()
            });
        let named: Vec<_> = named.into_iter().map(|(_, style)| style).collect();
        assert_eq!(named, [Some(icons)], "over {background:?}");
        t.finish();
    }
}
