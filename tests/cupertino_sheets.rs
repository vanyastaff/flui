//! The look of the Cupertino catalog, held as [`material_sheets`](crate::material_sheets) holds
//! Material's: a sheet for each family of controls, light and dark. What a control does is held
//! by the suites of `flui-cupertino`.

use flui::cupertino::{
    CupertinoActivityIndicator, CupertinoApp, CupertinoButton, CupertinoButtonSize,
    CupertinoNavigationBar, CupertinoPageControl, CupertinoPageScaffold, CupertinoTabBar,
    CupertinoTabBarItem, CupertinoTabController, CupertinoTabScaffold, CupertinoThemeData,
};
use flui::platform::Brightness;
use flui::prelude::*;
use flui::testing::scenario::{HeldPointer, Tester, find};
use flui::view::BoxedView;

use crate::sheet;

/// Holds `screen` as the sheet `cupertino_<name>` ([`sheet::hold`]).
#[track_caller]
fn hold(name: &str, size: (u32, u32), screen: fn() -> BoxedView, hands: fn(&mut Tester)) {
    let app = |dark| {
        let mut theme = CupertinoThemeData::default();
        theme.brightness = Some(if dark {
            Brightness::Dark
        } else {
            Brightness::Light
        });
        CupertinoApp::new(screen()).theme(theme).boxed()
    };
    sheet::hold(&format!("cupertino_{name}"), size, app, hands);
}

/// An icon of the Material face: the Cupertino one comes with a feature the goldens' step does
/// not turn on.
fn icon(code_point: u32) -> Icon {
    Icon::new(IconData::new(code_point).with_font_family("Material Icons"))
}

const HOME: u32 = 0xE88A;
const PERSON: u32 = 0xE7FD;
const SEARCH: u32 = 0xE8B6;

/// `rows` one under another on a page.
fn page(rows: Vec<BoxedView>) -> BoxedView {
    CupertinoPageScaffold::new(
        Padding::all(16.0).child(
            Column::new(rows)
                .spacing(16.0)
                .main_axis_size(MainAxisSize::Min)
                .cross_axis_alignment(CrossAxisAlignment::Start),
        ),
    )
    .boxed()
}

/// `controls` side by side.
fn row(controls: Vec<BoxedView>) -> BoxedView {
    Row::new(controls)
        .spacing(12.0)
        .main_axis_size(MainAxisSize::Min)
        .boxed()
}

fn buttons() -> BoxedView {
    let styles: [fn(Text) -> CupertinoButton; 3] = [
        |text| CupertinoButton::new(text),
        |text| CupertinoButton::tinted(text),
        |text| CupertinoButton::filled(text),
    ];
    let mut rows: Vec<BoxedView> = styles
        .into_iter()
        .zip(["Focused", "Tinted", "Held"])
        .map(|(style, label)| {
            row(vec![
                style(Text::new(label)).on_pressed(|_ctx| {}).boxed(),
                style(Text::new("Disabled")).boxed(),
            ])
        })
        .collect();
    let sized = |size, label| {
        CupertinoButton::filled(Text::new(label))
            .size_style(size)
            .on_pressed(|_ctx| {})
            .boxed()
    };
    rows.push(row(vec![
        sized(CupertinoButtonSize::Small, "Small"),
        sized(CupertinoButtonSize::Medium, "Medium"),
        sized(CupertinoButtonSize::Large, "Large"),
    ]));
    page(rows)
}

fn indicators() -> BoxedView {
    page(vec![
        row(vec![
            CupertinoActivityIndicator::new().boxed(),
            CupertinoActivityIndicator::new().radius(20.0).boxed(),
            CupertinoActivityIndicator::new().animating(false).boxed(),
            CupertinoActivityIndicator::partially_revealed(0.5).boxed(),
        ]),
        Container::new()
            .color(Color::rgb(90, 90, 100))
            .child(Padding::all(8.0).child(CupertinoPageControl::observed(
                flui::animation::ConstantAnimation::new(1.0),
                4,
            )))
            .boxed(),
    ])
}

fn navigation() -> BoxedView {
    let item = |code, label: &str| CupertinoTabBarItem::new(icon(code)).label(label);
    let bar = CupertinoTabBar::new(vec![
        item(HOME, "Home"),
        item(SEARCH, "Search"),
        item(PERSON, "Profile"),
    ]);
    CupertinoTabScaffold::new(bar, CupertinoTabController::new(1), |_ctx, _index| {
        CupertinoPageScaffold::new(Center::new().child(Text::new("Body")))
            .navigation_bar(
                CupertinoNavigationBar::new()
                    .leading(
                        CupertinoButton::new(Text::new("Edit"))
                            .padding(EdgeInsets::ZERO)
                            .on_pressed(|_ctx| {}),
                    )
                    .middle(Text::new("Search"))
                    .trailing(
                        CupertinoButton::new(Text::new("Done"))
                            .padding(EdgeInsets::ZERO)
                            .on_pressed(|_ctx| {}),
                    ),
            )
            .boxed()
    })
    .boxed()
}

#[test]
fn the_buttons() {
    hold("buttons", (320, 290), buttons, |t| {
        let at = t.rect(&find::button("Held")).center();
        HeldPointer::mouse().press(t, at);
        // After the press, whose pointer would take the ring away.
        t.press_keys(&["Tab"]);
    });
}

#[test]
fn the_indicators() {
    hold("indicators", (260, 130), indicators, |_| {});
}

#[test]
fn the_navigation() {
    hold("navigation", (360, 480), navigation, |_| {});
}
