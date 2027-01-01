//! The menu a secondary click opens over a selection under a `CupertinoApp`: on
//! a desktop a frosted panel 222 px wide with corners of radius 8 whose item
//! under the mouse takes the theme's colour, on a phone the plain menu.

use flui_cupertino::{CupertinoApp, CupertinoTheme, CupertinoThemeData};
use flui_objects::{RenderBackdropFilter, RenderDecoratedBox};
use flui_protocol::locator::Locator;
use flui_protocol::wire::Role;
use flui_rendering::layout::Mounted;
use flui_sdk::painting::DrawOp;
use flui_sdk::painting::styling::Color;
use flui_sdk::platform::{Brightness, TargetPlatform};
use flui_sdk::view::prelude::*;
use flui_sdk::widgets::{GestureCommand, Intent, SelectionArea, Text};
use flui_testing::scenario::{Find, HeldPointer, TestWindow, Tester, WindowSpec, find};
use flui_testing::widgets::SharedSignal;

const TEXT: &str = "alpha beta";
const THEME: Color = Color::rgb(0x12, 0x34, 0x56);
const CONTRAST: Color = Color::rgb(0xFE, 0xDC, 0xBA);

/// A command of the page's own.
#[derive(Clone, Copy, Debug)]
struct Look;
impl Intent for Look {}

/// The menu item `label` names.
fn item(label: &str) -> Find {
    Find::from_locator(Locator::role(Role::MenuItem).name(label))
}

/// The colours of the tests, in `brightness`.
fn theme(brightness: Brightness) -> CupertinoThemeData {
    let mut theme = CupertinoThemeData::default();
    theme.brightness = Some(brightness);
    theme.primary_color = Some(THEME.into());
    theme.primary_contrasting_color = Some(CONTRAST.into());
    theme
}

/// A selectable text under a theme whose brightness a test changes.
#[derive(Clone, StatefulView)]
struct ThemedText(SharedSignal<Brightness>);

struct ThemedTextState(Signal<Brightness>);

impl StatefulView for ThemedText {
    type State = ThemedTextState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        ThemedTextState(self.0.bind(ctx))
    }
}

impl ViewState<ThemedText> for ThemedTextState {
    fn build(&self, _view: &ThemedText, ctx: &dyn BuildContext) -> impl IntoView {
        CupertinoTheme::new(
            theme(self.0.get(ctx)),
            SelectionArea::new(Text::new(TEXT)).menu_command(GestureCommand::new("Look", Look)),
        )
    }
}

/// An app on `platform` whose text was clicked with the secondary button.
fn clicked(brightness: &SharedSignal<Brightness>, platform: TargetPlatform) -> Tester {
    let mut t = Tester::mount_in(
        CupertinoApp::new(ThemedText(brightness.clone())).theme(theme(Brightness::Light)),
        TestWindow::new(WindowSpec::new(500, 400).platform(platform)),
    );
    t.secondary_tap(&find::text(TEXT));
    t.settle();
    t
}

/// The fills of the menu's boxes and the colours of its labels, in painting order.
fn looks(t: &mut Tester) -> (Vec<Color>, Vec<Color>) {
    let menu = t.rect(&find::role(Role::Menu));
    let mut frame = t.frame();
    let fills = frame
        .read_all::<Mounted<RenderDecoratedBox>, Option<Color>>(|decorated| {
            decorated.configuration().decoration().color
        })
        .into_iter()
        .filter(|(at, _)| {
            at.rect()
                .is_some_and(|at| at.left() >= menu.x && at.top() >= menu.y)
        })
        .filter_map(|(_, color)| color)
        .collect();
    let labels = frame
        .draw_commands(&find::role(Role::Menu))
        .expect("the menu is drawn")
        .iter()
        .filter_map(|command| match &command.op {
            DrawOp::Paragraph { fill, .. } => fill.color(),
            _ => None,
        })
        .collect();
    (fills, labels)
}

/// On a desktop the menu is the macOS panel in the light and in the dark, and
/// the item under the mouse takes the theme's primary colour with the contrasting
/// label.
///
/// Red-check: keep the plain popup; leave the label its colour under the mouse.
/// ```diff
/// src/selection_popup.rs
/// -        self.menu.styled_presenter(ctx, origin, self.style(ctx))
/// +        self.menu.presenter(ctx, origin)
/// ```
/// ```diff
/// src/selection_popup.rs
/// -            .hover_label(self.hover_label)
/// +
/// ```
#[test]
fn a_secondary_click_opens_the_macos_menu_on_a_desktop() {
    for platform in [
        TargetPlatform::MacOS,
        TargetPlatform::Linux,
        TargetPlatform::Windows,
    ] {
        for (brightness, background, label) in [
            (
                Brightness::Light,
                Color::rgba(0xFF, 0xFF, 0xFF, 0xB2),
                Color::BLACK,
            ),
            (
                Brightness::Dark,
                Color::rgba(0x30, 0x30, 0x30, 0xB2),
                Color::WHITE,
            ),
        ] {
            let case = format!("{platform:?} {brightness:?}");
            let mut t = clicked(&SharedSignal::new(brightness), platform);
            let menu = t.rect(&find::role(Role::Menu));
            assert!((menu.width - 222.0).abs() < 1e-6, "{case}: {menu:?}");
            assert!(
                t.frame().only::<Mounted<RenderBackdropFilter>>().is_ok(),
                "{case}: the panel is frosted"
            );
            let look = t.rect(&item("Look"));
            assert!(
                (look.x - menu.x - 6.0).abs() < 1.5 && (21.0..=26.0).contains(&look.height),
                "{case}: a row fills the panel but for its padding: {look:?} in {menu:?}"
            );
            let (fills, labels) = looks(&mut t);
            assert!(fills.contains(&background), "{case}: {fills:?}");
            assert!(
                !fills.contains(&THEME),
                "{case}: nothing is under the mouse"
            );
            assert!(labels.contains(&label), "{case}: {labels:?}");
            assert!(!labels.contains(&CONTRAST), "{case}: {labels:?}");
            HeldPointer::mouse().move_to(&mut t, look.center());
            t.settle();
            let (fills, labels) = looks(&mut t);
            assert!(fills.contains(&THEME), "{case}: the item is lit: {fills:?}");
            assert_eq!(
                labels.iter().filter(|color| **color == CONTRAST).count(),
                1,
                "{case}: its label alone contrasts: {labels:?}"
            );
            // A menu closes when its commands are built again, as `FLUI_TEST_RECOMPUTE` has them be.
            t.press_keys(&["Escape"]);
            t.finish();
        }
    }
}

/// A phone's menu, which a mouse beside it opens, keeps the plain look with
/// rows a finger can hit.
///
/// Red-check: give iOS the desktop's menu.
/// ```diff
/// src/selection_popup.rs
/// -            TargetPlatform::iOS | TargetPlatform::Android | TargetPlatform::Fuchsia
/// +            TargetPlatform::Android | TargetPlatform::Fuchsia
/// ```
#[test]
fn a_phone_keeps_the_plain_menu() {
    for platform in [TargetPlatform::iOS, TargetPlatform::Android] {
        let mut t = clicked(&SharedSignal::new(Brightness::Light), platform);
        assert!(
            t.frame().only::<Mounted<RenderBackdropFilter>>().is_err(),
            "{platform:?}: the menu is not frosted"
        );
        let look = t.rect(&item("Look"));
        assert!(look.height >= 44.0, "{platform:?}: {look:?}");
        // A menu closes when its commands are built again, as `FLUI_TEST_RECOMPUTE` has them be.
        t.press_keys(&["Escape"]);
        t.finish();
    }
}

/// The menu of an app whose theme turned dark since it last opened is dark.
///
/// Red-check: keep the first style whatever the colours became.
/// ```diff
/// src/selection_popup.rs
/// -            Some((of, style)) if *of == colors => Rc::clone(style),
/// +            Some((_, style)) => Rc::clone(style),
/// ```
#[test]
fn the_menu_follows_a_theme_that_changed_between_openings() {
    let brightness = SharedSignal::new(Brightness::Light);
    let mut t = clicked(&brightness, TargetPlatform::MacOS);
    let dark = Color::rgba(0x30, 0x30, 0x30, 0xB2);
    assert!(!looks(&mut t).0.contains(&dark), "the light menu");
    brightness.set(Brightness::Dark);
    t.settle();
    assert!(
        !looks(&mut t).0.contains(&dark),
        "an open menu keeps its theme"
    );
    t.press_keys(&["Escape"]);
    t.settle();
    t.secondary_tap(&find::text(TEXT));
    t.settle();
    let (fills, _) = looks(&mut t);
    assert!(fills.contains(&dark), "the dark menu: {fills:?}");
    // A menu closes when its commands are built again, as `FLUI_TEST_RECOMPUTE` has them be.
    t.press_keys(&["Escape"]);
    t.finish();
}
