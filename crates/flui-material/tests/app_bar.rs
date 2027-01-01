//! `AppBar` mounted in a window: it composes `Theme::of` (M3 token defaults) and
//! `MediaQuery::of` (the top safe-area inset), ambient reads that only resolve through a real
//! mount, so these tests prove the composition end to end rather than re-checking
//! `app_bar.rs`'s own unit-tested `resolve_style` formula.

use std::cell::RefCell;
use std::rc::Rc;

use flui_material::{AppBar, Drawer, Scaffold, SliverAppBar, Theme, ThemeData};
use flui_objects::RenderPhysicalModel;

use flui_protocol::wire::Role;
use flui_rendering::layout::Mounted;
use flui_sdk::foundation::geometry::Size;
use flui_sdk::geometry::EdgeInsets;
use flui_sdk::platform::SystemPreferences;
use flui_sdk::view::environment::{MediaQuery, MediaQueryData};
use flui_sdk::view::prelude::*;
use flui_sdk::widgets::{
    CustomScrollView, PageHandle, Restore, Routable, Router, RouterHandle, Text,
};
use flui_testing::scenario::{AuditRule, TestWindow, Tester, WindowSpec, find};

// ── Implied leading: a BackButton synthesized when the route can pop ──
//
// Mounted through a real `Router`, not a hand-built `BuildContext`:
// `resolve_leading` asks the `PageHandle` of the route the app bar is on,
// which only a mounted route provides. `app_bar.rs`'s own unit tests cover
// the ctx-independent short-circuits (explicit `leading`,
// `automatically_imply_leading: false`); this one proves the wiring end to
// end: the bottom page's app bar implies no leading even while a page above
// it can pop, the top page's does, and a tap on it pops that page.

#[derive(Routable, Clone, Debug, PartialEq)]
enum Screen {
    #[route("/")]
    Home,
    #[route("/details")]
    Details,
}

/// How many leading `IconButton`s are laid out: an icon button's own `Material`
/// (`RenderPhysicalModel`) is sized exactly 40×40 (its `_IconButtonDefaultsM3.minimumSize`, see
/// `icon_button.rs`), distinct from an `AppBar`'s own full-size `Material`; an offstage covered
/// page has no layout, so it contributes none.
fn leading_icon_buttons(t: &mut Tester) -> usize {
    t.frame()
        .render_all::<Mounted<RenderPhysicalModel>>()
        .iter()
        .filter(|surface| surface.size == Some(Size::new(40.0, 40.0)))
        .count()
}

/// The implied `BackButton` is found by its name, the localized "Back" (Flutter 3.50.1's
/// `MaterialLocalizations.backButtonTooltip`), and the tap pops it off the screen before the
/// end's audit reads the window.
#[test]
fn tapping_the_implied_back_button_pops_the_route() {
    let router: Rc<RefCell<Option<RouterHandle<Screen>>>> = Rc::default();
    let home: Rc<RefCell<Option<PageHandle>>> = Rc::default();
    let pages = {
        let (router, home) = (Rc::clone(&router), Rc::clone(&home));
        move |screen: &Screen, ctx: &dyn BuildContext| {
            let title = match screen {
                Screen::Home => {
                    *router.borrow_mut() = Router::<Screen>::of(ctx).ok();
                    *home.borrow_mut() = PageHandle::of(ctx);
                    "Home"
                }
                Screen::Details => "Details",
            };
            Theme::new(ThemeData::light(), AppBar::new().title(Text::new(title))).boxed()
        }
    };
    let mut t = Tester::mount_in(
        Router::new(Screen::Home, pages).restore(Restore::new(vec![Screen::Home, Screen::Details])),
        TestWindow::new(WindowSpec::new(400, 800)),
    );
    t.settle();
    let router = router.borrow().clone().expect("the home page built");
    let home = home.borrow().clone().expect("the home page is on a route");
    assert!(!home.can_pop(), "nothing is below the bottom page");

    assert_eq!(
        leading_icon_buttons(&mut t),
        1,
        "the top page's app bar implies one back button"
    );

    t.tap(&find::text("Back"));
    t.settle();

    assert_eq!(
        router.stack(),
        vec![Screen::Home],
        "tapping the implied back button pops the page it is on through PageHandle::maybe_pop",
    );
    assert!(home.is_current());
    assert_eq!(
        leading_icon_buttons(&mut t),
        0,
        "the home page alone implies no back button"
    );
    t.finish();
}

/// A `BackButton` is named in the ambient language by `WidgetsMessages::BACK`,
/// as Flutter 3.50.1 names it by `MaterialLocalizations.backButtonTooltip`: "Back" with no
/// `Localizations` above it, "Zurück" under a German one. The other language's name finds no
/// button.
#[test]
fn a_back_button_is_named_in_the_ambient_language() {
    use flui_material::BackButton;

    let button = || Theme::new(ThemeData::light(), BackButton::new().on_pressed(|_ctx| {}));
    for (language, view, name, other) in [
        ("English", button().boxed(), "Back", "Zurück"),
        (
            "German",
            crate::common::in_german(button()),
            "Zurück",
            "Back",
        ),
    ] {
        let mut t = Tester::mount_in(view, TestWindow::new(WindowSpec::new(100, 100)));
        assert_eq!(
            t.read(&find::role(Role::Button)).name.as_deref(),
            Some(name),
            "{language}: the button's name"
        );
        assert!(
            t.try_read(&find::button(other)).is_err(),
            "{language}: no button is named {other:?}"
        );
        t.finish();
    }
}

/// Under a right-to-left `Directionality` the toolbar runs from the right: the
/// leading slot takes the right edge, the title starts 16 from it, and the
/// actions sit at the left edge. The action is a 40-wide box whose label fills it.
#[test]
fn a_right_to_left_app_bar_starts_its_toolbar_at_the_right() {
    use flui_sdk::foundation::TextDirection;
    use flui_sdk::widgets::{Directionality, SizedBox};

    let mut t = Tester::mount_in(
        Directionality::new(
            TextDirection::Rtl,
            Theme::new(
                ThemeData::light(),
                AppBar::new()
                    .leading(Text::new("Lead"))
                    .title(Text::new("Inbox"))
                    .actions(vec![
                        SizedBox::new(40.0, 40.0).child(Text::new("Act")).boxed(),
                    ]),
            ),
        ),
        TestWindow::new(WindowSpec::new(400, 64)),
    );
    let leading = t.rect(&find::text("Lead"));
    let title = t.rect(&find::text("Inbox"));
    let action = t.rect(&find::text("Act"));

    assert!(
        leading.x > 344.0,
        "the 56-wide leading slot is at the right edge"
    );
    assert_eq!(
        title.x + title.width,
        344.0 - 16.0,
        "the title starts 16 from the leading slot"
    );
    assert_eq!(
        (action.x, action.width),
        (0.0, 40.0),
        "the action is at the left edge"
    );
    t.finish();
}

/// The title stands 16 from the bar's edge, from the leading slot and from the
/// actions, in both directions, or as far as `title_spacing` says.
///
/// Red-check: leave the title no room; keep the default whatever the bar says.
/// ```diff
/// src/app_bar.rs
/// -                    Padding::new(EdgeInsets::symmetric(0.0, self.title_spacing)).child(
/// +                    Padding::new(EdgeInsets::symmetric(0.0, 0.0)).child(
/// ```
/// ```diff
/// src/app_bar.rs
/// -                    Padding::new(EdgeInsets::symmetric(0.0, self.title_spacing)).child(
/// +                    Padding::new(EdgeInsets::symmetric(0.0, TITLE_SPACING)).child(
/// ```
#[test]
fn a_title_stands_clear_of_the_edge_and_its_neighbours() {
    use flui_sdk::foundation::TextDirection;
    use flui_sdk::widgets::{Directionality, SizedBox};

    for direction in [TextDirection::Ltr, TextDirection::Rtl] {
        for leading in [false, true] {
            for (spacing, room) in [
                (None, 16.0),
                (Some(0.0), 0.0),
                (Some(24.0), 24.0),
                (Some(-1.0), 16.0),
                (Some(f64::NAN), 16.0),
            ] {
                // The title is wider than its room, so it fills it.
                let mut bar = AppBar::new()
                    .title(SizedBox::new(900.0, 40.0).child(Text::new("Inbox")))
                    .actions(vec![
                        SizedBox::new(40.0, 40.0).child(Text::new("Act")).boxed(),
                    ]);
                if leading {
                    bar = bar.leading(Text::new("Lead"));
                }
                if let Some(spacing) = spacing {
                    bar = bar.title_spacing(spacing);
                }
                let mut t = Tester::mount_in(
                    Directionality::new(direction, Theme::new(ThemeData::light(), bar)),
                    TestWindow::new(WindowSpec::new(400, 64)),
                );
                let title = t.rect(&find::role(Role::Heading));
                let start = if leading { 56.0 } else { 0.0 } + room;
                let end = 400.0 - 40.0 - room;
                let expected = match direction {
                    TextDirection::Ltr => (start, end),
                    TextDirection::Rtl => (400.0 - end, 400.0 - start),
                };
                assert_eq!(
                    (title.x, title.x + title.width),
                    expected,
                    "{direction:?}, leading: {leading}, spacing: {spacing:?}"
                );
                t.finish();
            }
        }
    }
}

/// With no title the actions still stand at the end edge, in both directions and with or
/// without a leading slot.
#[test]
fn actions_without_a_title_stay_at_the_end_edge() {
    use flui_sdk::foundation::TextDirection;
    use flui_sdk::widgets::{Directionality, SizedBox};

    for (direction, end) in [(TextDirection::Ltr, 360.0), (TextDirection::Rtl, 0.0)] {
        for leading in [false, true] {
            let bar = AppBar::new().actions(vec![
                SizedBox::new(40.0, 40.0).child(Text::new("Act")).boxed(),
            ]);
            let bar = if leading {
                bar.leading(Text::new("Lead"))
            } else {
                bar
            };
            let mut t = Tester::mount_in(
                Directionality::new(direction, Theme::new(ThemeData::light(), bar)),
                TestWindow::new(WindowSpec::new(400, 64)),
            );
            let action = t.rect(&find::text("Act"));
            assert_eq!(
                (action.x, action.width),
                (end, 40.0),
                "{direction:?}, leading: {leading}"
            );
            t.finish();
        }
    }
}

/// The title is the screen's top-level heading: a screen reader announces it
/// as "heading level 1" and its heading navigation lands on it.
#[test]
fn the_title_announces_as_a_level_one_heading() {
    let mut t = Tester::mount_in(
        Theme::new(ThemeData::light(), AppBar::new().title(Text::new("Inbox"))),
        TestWindow::new(WindowSpec::new(400, 64)),
    );

    let heading = t.read(&find::role(Role::Heading));
    assert_eq!(heading.name.as_deref(), Some("Inbox"), "{heading:?}");
    assert_eq!(heading.level, Some(1), "{heading:?}");
    t.finish();
}

/// The title takes one line, whose height grows with the user's text scale and never past the
/// toolbar, which stands as high at every scale: 28 of a 56 px bar at the authored size, 56 at
/// twice and still at three times. It stays the same element as the scale passes the limit, and one
/// longer than its room ends at an ellipsis on that line.
#[test]
fn a_title_grows_with_the_text_and_stays_on_one_line_in_the_bar() {
    use flui_sdk::widgets::Column;

    let long = "Invoices of every customer since the beginning of the year";
    for title in ["Inbox", long] {
        for (toolbar_height, lines) in [
            (56.0, [(1.0, 28.0), (1.5, 42.0), (2.0, 56.0), (3.0, 56.0)]),
            (70.0, [(1.0, 28.0), (1.5, 42.0), (2.0, 56.0), (3.0, 70.0)]),
        ] {
            let bar = AppBar::new()
                .toolbar_height(toolbar_height)
                .title(Text::new(title));
            let mut t = Tester::mount_in(
                Theme::new(ThemeData::light(), Column::new((bar,))),
                TestWindow::new(WindowSpec::new(400, 120)),
            );
            let mounted = t.read(&find::text(title)).id;
            for (scale, line) in lines {
                let preferences = SystemPreferences::default().with_text_scale(scale);
                t.platform()
                    .set_system_preferences(preferences.expect("a scale a system offers"));
                t.settle();
                // An ellipsis says that the long title goes on: a clipped one would be a finding.
                t.audit(&[AuditRule::TextCut, AuditRule::ContentOverflow]);
                let shown = t.rect(&find::text(title));
                let case = format!("{title:?} at {scale} in {toolbar_height}: {shown:?}");
                // A line is a whole number of the device's pixels at most away from its own height.
                assert!((shown.height - line).abs() < 1.0, "{case}");
                assert!(shown.height <= toolbar_height, "{case}");
                assert!(shown.x + shown.width <= 400.0 - 16.0, "{case}");
                assert_eq!(t.read(&find::text(title)).id, mounted, "{case}");
            }
            t.finish();
        }
    }
}

/// The title at three times the text in `media`, under a bar `toolbar_height` high in a 400 px window.
fn a_title_at(media: MediaQueryData, toolbar_height: f64, title: impl IntoView) -> Tester {
    let bar = AppBar::new().toolbar_height(toolbar_height).title(title);
    Tester::mount_in(
        MediaQuery::new(
            media,
            Theme::new(ThemeData::light(), flui_sdk::widgets::Column::new((bar,))),
        ),
        TestWindow::new(WindowSpec::new(400, 200)),
    )
}

/// A phone's system answers each size by itself, where no one factor says how large the text is: the
/// title stops at the toolbar's height all the same. A bar lower than a line of the title as authored
/// shows it as authored, whichever way the text is sized.
#[test]
fn a_title_stops_at_the_toolbar_however_the_text_is_sized() {
    use flui_sdk::foundation::{TextScaleProfile, TextSize, TextSizeRequest};
    use flui_sdk::painting::TextSizing;

    let size = |size| TextSize::try_new(size).expect("a size");
    let answers = |factor: f64| {
        let request = TextSizeRequest {
            size: size(22.0),
            profile: TextScaleProfile::Title3,
        };
        TextSizing::exact([(request, size(22.0 * factor))]).expect("one answer")
    };
    let linear = |factor| TextSizing::linear(factor).expect("a factor");
    let width = |sizing: TextSizing, toolbar_height| {
        let media = MediaQueryData {
            text_sizing: sizing,
            ..MediaQueryData::default()
        };
        let mut t = a_title_at(media, toolbar_height, Text::new("Inbox"));
        let shown = t.rect(&find::text("Inbox"));
        t.finish_unchecked("a bar lower than its title is what the test asks for");
        shown.width
    };
    let authored = width(TextSizing::fixed(), 56.0);
    for (sizing, toolbar_height, larger) in [
        (answers(1.5), 56.0, 1.5),
        (answers(3.0), 56.0, 2.0),
        (answers(3.0), 20.0, 1.0),
        (linear(3.0), 56.0, 2.0),
        (linear(3.0), 20.0, 1.0),
    ] {
        let case = format!("{sizing:?} in {toolbar_height}");
        let shown = width(sizing, toolbar_height);
        assert!((shown - authored * larger).abs() < 1.0, "{case}: {shown}");
    }
}

/// The bar keeps the title clear of the top inset, so the title is told of none: a `SafeArea` in it
/// takes no more of the toolbar, whether the text has passed the limit or not.
#[test]
fn a_title_is_told_of_no_inset_the_bar_took() {
    use flui_sdk::painting::TextSizing;
    use flui_sdk::widgets::SafeArea;

    for factor in [1.0, 3.0] {
        let media = MediaQueryData {
            view_padding: EdgeInsets::new(24.0, 0.0, 0.0, 0.0),
            text_sizing: TextSizing::linear(factor).expect("a factor"),
            ..MediaQueryData::default()
        };
        let mut plain = a_title_at(media.clone(), 56.0, Text::new("Inbox"));
        let expected = plain.rect(&find::text("Inbox"));
        plain.finish();
        let mut t = a_title_at(media, 56.0, SafeArea::new(Text::new("Inbox")));
        assert_eq!(t.rect(&find::text("Inbox")), expected, "at {factor}");
        t.finish();
    }
}

/// The clock over an app bar is seen on the bar's own background, whatever the theme: the bar
/// names dark icons or light ones, and a background one sees through is that of the theme's surface.
#[test]
fn the_bar_names_the_icons_seen_on_its_background() {
    use flui_objects::RenderAnnotatedRegion;
    use flui_sdk::painting::styling::Color;
    use flui_sdk::platform::SystemUiOverlayStyle::{self, Dark, Light};
    use flui_sdk::rendering::layout::Mounted;

    let deep = Color::rgb(0x31, 0x1b, 0x92);
    for (theme, background, icons) in [
        (ThemeData::light as fn() -> ThemeData, None, Dark),
        (ThemeData::dark, None, Light),
        (ThemeData::light, Some(deep), Light),
        (ThemeData::dark, Some(Color::WHITE), Dark),
        (ThemeData::light, Some(Color::TRANSPARENT), Dark),
        (ThemeData::dark, Some(Color::TRANSPARENT), Light),
    ] {
        let mut bar = AppBar::new().title(Text::new("Inbox"));
        if let Some(background) = background {
            bar = bar.background_color(background);
        }
        let mut t = Tester::mount_in(
            Theme::new(theme(), bar),
            TestWindow::new(WindowSpec::new(400, 64)),
        );
        let named = t
            .frame()
            .read_all(|region: &Mounted<RenderAnnotatedRegion>| {
                region
                    .configuration()
                    .value()
                    .downcast_ref::<SystemUiOverlayStyle>()
                    .copied()
            });
        let named: Vec<_> = named
            .into_iter()
            .map(|(at, style)| (at.size, style))
            .collect();
        assert_eq!(
            named,
            [(Some(Size::new(400.0, 64.0)), Some(icons))],
            "over {background:?}"
        );
        t.finish();
    }
}

/// A page that has a picture under the bar names the icons itself, on a sliver bar too.
#[test]
fn a_page_names_the_icons_over_its_picture() {
    use flui_material::SliverAppBar;
    use flui_objects::RenderAnnotatedRegion;
    use flui_sdk::platform::SystemUiOverlayStyle;
    use flui_sdk::rendering::layout::Mounted;
    use flui_sdk::widgets::CustomScrollView;

    let light = SystemUiOverlayStyle::Light;
    let bars = [
        AppBar::new().system_overlay_style(light).boxed(),
        CustomScrollView::new(vec![
            SliverAppBar::new().system_overlay_style(light).boxed(),
        ])
        .boxed(),
    ];
    for bar in bars {
        let mut t = Tester::mount_in(
            Theme::new(ThemeData::light(), bar),
            TestWindow::new(WindowSpec::new(400, 200)),
        );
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
        assert_eq!(named, [Some(light)]);
        t.finish();
    }
}

/// A page whose scaffold has the drawers named, each with a line of text, under `bar`.
#[derive(Clone, StatelessView)]
struct Drawers {
    start: bool,
    end: bool,
    bar: AppBar,
}

impl StatelessView for Drawers {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        let mut scaffold = Scaffold::new().app_bar(self.bar.clone());
        if self.start {
            scaffold = scaffold.drawer(Drawer::new().child(Text::new("Start")));
        }
        if self.end {
            scaffold = scaffold.end_drawer(Drawer::new().child(Text::new("End")));
        }
        Theme::new(ThemeData::light(), scaffold)
    }
}

/// A bar shows a menu button at its start for the scaffold's drawer and, with no actions of its
/// own, one at its end for the end drawer. Each opens its drawer, and goes with it.
#[test]
fn a_bar_implies_a_button_for_each_drawer_of_its_scaffold() {
    let page = |start, end, bar| Drawers { start, end, bar };
    let bar = || AppBar::new().title(Text::new("Title"));
    let menus = |t: &mut Tester| -> Vec<flui_protocol::tree::Rect> {
        let found = t.find_all(&find::button("Open navigation menu").all());
        found
            .iter()
            .map(|found| found.node.surface_rect.expect("a button has a place"))
            .collect()
    };
    let mount = |page| Tester::mount_in(page, TestWindow::new(WindowSpec::new(400, 600)));

    // The same bar, so that only the scaffold's news of its drawers can rebuild it.
    let kept = bar();
    let mut t = mount(page(false, false, kept.clone()));
    assert_eq!(menus(&mut t), []);
    t.replace_root(page(true, true, kept.clone()));
    t.pump();
    let shown = menus(&mut t);
    assert_eq!(shown.len(), 2);
    assert!(shown[0].x < 56 && shown[1].x > 340, "{shown:?}");
    t.replace_root(page(false, true, kept));
    t.pump();
    assert_eq!(menus(&mut t), [shown[1]]);
    t.finish();

    for (start, end, opened) in [(true, false, "Start"), (false, true, "End")] {
        let mut t = mount(page(start, end, bar()));
        assert!(
            t.find_all(&find::text(opened).all()).is_empty(),
            "{opened} is closed"
        );
        t.tap(&find::button("Open navigation menu"));
        t.settle();
        let _shown = t.read(&find::text(opened));
        t.finish();
    }

    let quiet = [
        bar()
            .automatically_imply_leading(false)
            .automatically_imply_actions(false),
        bar()
            .leading(Text::new("Leading"))
            .actions(vec![Text::new("Action").boxed()]),
    ];
    for bar in quiet {
        let mut t = mount(page(true, true, bar));
        assert_eq!(menus(&mut t), []);
        t.finish();
    }

    for implied in [true, false] {
        let bar = SliverAppBar::new().automatically_imply_actions(implied);
        let page = Scaffold::new()
            .end_drawer(Drawer::new())
            .body(CustomScrollView::new((bar,)));
        let mut t = Tester::mount_in(
            Theme::new(ThemeData::light(), page),
            TestWindow::new(WindowSpec::new(400, 600)),
        );
        assert_eq!(menus(&mut t).len(), usize::from(implied));
        t.finish();
    }
}

/// On a page that can pop, the drawer's button stands where the way back would; an end drawer's
/// stands at the other end and leaves it.
#[test]
fn a_drawers_button_takes_the_place_of_the_way_back() {
    for (start, end, names) in [
        (false, false, ["Back"].as_slice()),
        (true, false, &["Open navigation menu"]),
        (false, true, &["Back", "Open navigation menu"]),
    ] {
        let page = Drawers {
            start,
            end,
            bar: AppBar::new().title(Text::new("Title")),
        };
        let pages = move |_: &Screen, _: &dyn BuildContext| page.clone().boxed();
        let stack = Restore::new(vec![Screen::Home, Screen::Details]);
        let mut t = Tester::mount_in(
            Router::new(Screen::Home, pages).restore(stack),
            TestWindow::new(WindowSpec::new(400, 600)),
        );
        t.settle();
        let shown: Vec<_> = ["Back", "Open navigation menu"]
            .into_iter()
            .filter(|name| !t.find_all(&find::button(*name).all()).is_empty())
            .collect();
        assert_eq!(shown, names, "start {start}, end {end}");
        t.finish();
    }
}
