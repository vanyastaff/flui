//! Integration tests for [`MaterialApp`] — theme selection ([`ThemeMode`] ×
//! ambient platform brightness), publication through [`Theme`], and the
//! shell's composition bands, all through mounted trees.
//!
//! The live-republish tests drive brightness and contrast through the
//! window's `MediaQuery`, which the UI runtime publishes in production
//! (`flui-app`'s `media_query_root.rs`); the UI runtime half (platform
//! appearance event → source update) is pinned in `flui-app`, and these tests
//! pin the widget half (ambient republish → `ThemeMode::System`
//! re-resolution). The scenario tester's window reports no platform
//! brightness and does not resize, so the two tests that vary them stay on the
//! widget harness under a `MediaQuery` of their own, each doc naming it.

use crate::common;

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use common::{LaidOut, lay_out, loose};
use flui_material::{MaterialApp, Theme, ThemeData, ThemeMode};
use flui_sdk::painting::styling::Color;
use flui_sdk::platform::Brightness;
use flui_sdk::view::environment::{MediaQuery, MediaQueryData};
use flui_sdk::view::prelude::*;
use flui_sdk::widgets::SizedBox;
use flui_testing::scenario::Tester;

/// A light theme with a sentinel primary color no preset uses, so an
/// assertion can tell "my theme arrived" from "some default arrived".
fn light_sentinel() -> ThemeData {
    let mut theme = ThemeData::light();
    theme.color_scheme.primary = Color::from_argb(0xFF10_2030);
    theme
}

/// A dark theme with a different sentinel primary color.
fn dark_sentinel() -> ThemeData {
    let mut theme = ThemeData::dark();
    theme.color_scheme.primary = Color::from_argb(0xFF40_5060);
    theme
}

fn media(brightness: Brightness) -> MediaQueryData {
    MediaQueryData {
        platform_brightness: brightness,
        ..MediaQueryData::default()
    }
}

/// Captures [`Theme::of`] during `build()`. Stays `None` when the probe
/// never builds (a silently-childless seam), which the `.expect` in each
/// test turns into a loud failure.
#[derive(Clone, Debug, StatelessView)]
struct ThemeCapture {
    captured: Rc<RefCell<Option<ThemeData>>>,
    builds: std::rc::Rc<std::cell::Cell<usize>>,
}

impl StatelessView for ThemeCapture {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        self.builds.set(self.builds.get() + 1);
        *self.captured.borrow_mut() = Some(ThemeData::clone(&Theme::of(ctx)));
        SizedBox::shrink()
    }
}

fn theme_capture() -> (ThemeCapture, Rc<RefCell<Option<ThemeData>>>) {
    let captured = Rc::new(RefCell::new(None));
    (
        ThemeCapture {
            captured: Rc::clone(&captured),
            builds: std::rc::Rc::default(),
        },
        captured,
    )
}

/// Runs a theme change's animation to its end on the widget harness:
/// `MaterialApp` animates themes over the default 200 ms.
fn settle_theme(tree: &mut LaidOut) {
    tree.pump_for(Duration::ZERO);
    tree.pump_for(Duration::from_millis(250));
}

fn captured_theme(cell: &Rc<RefCell<Option<ThemeData>>>) -> ThemeData {
    cell.borrow()
        .clone()
        .expect("the probe below MaterialApp must have built")
}

// ============================================================================
// Live brightness republish — the ui_runtime-source pattern
// ============================================================================

/// Stays on the widget harness: the scenario tester's window reports no
/// platform brightness, so a test cannot open one of its two windows dark.
pub fn two_presentations_resolve_different_themes_simultaneously() {
    // The issue's per-presentation criterion: appearance is scoped to one
    // window's tree (ADR-0027, ADR-0042 §1). Two presentations — two
    // headless bindings in one process, the same isolation boundary two
    // ui_runtime-backed windows have — mount the SAME app configuration under
    // different ambient brightness and must hold different resolved themes
    // AT THE SAME TIME, with nothing process-global to fight over.
    let app_under = |ambient: Brightness| {
        let (probe, captured) = theme_capture();
        let app = MaterialApp::new(probe)
            .theme(light_sentinel())
            .dark_theme(dark_sentinel())
            .theme_mode(ThemeMode::System);
        (
            lay_out(MediaQuery::new(media(ambient), app), loose(800.0)),
            captured,
        )
    };

    let (_tree_light, captured_light) = app_under(Brightness::Light);
    let (_tree_dark, captured_dark) = app_under(Brightness::Dark);

    // Both trees are alive here; read both while mounted.
    assert_eq!(captured_theme(&captured_light), light_sentinel());
    assert_eq!(captured_theme(&captured_dark), dark_sentinel());
}

// ============================================================================
// Composition bands
// ============================================================================

/// Captures the shared [`Theme::of`] answer itself, so a test can tell the
/// theme the app was given from a copy of it.
#[derive(Clone, Debug, StatelessView)]
struct SharedThemeCapture {
    captured: Rc<RefCell<Option<Rc<ThemeData>>>>,
}

impl StatelessView for SharedThemeCapture {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        *self.captured.borrow_mut() = Some(Theme::of(ctx));
        SizedBox::shrink()
    }
}

/// The selected theme reaches descendants as the `Rc` the app was given,
/// for each slot the selection can pick, not as a copy made per build. The
/// dark slot is picked by `ThemeMode::Dark`, since the scenario tester's
/// window reports no platform brightness; which brightness picks it is
/// `contrast_selects_authored_themes_in_a_retained_app`'s claim.
pub fn the_selected_theme_reaches_descendants_without_a_copy() {
    let light = Rc::new(light_sentinel());
    let dark = Rc::new(dark_sentinel());
    for (mode, expected) in [(ThemeMode::Light, &light), (ThemeMode::Dark, &dark)] {
        let captured = Rc::new(RefCell::new(None));
        let app = MaterialApp::new(SharedThemeCapture {
            captured: Rc::clone(&captured),
        })
        .theme(Rc::clone(&light))
        .dark_theme(Rc::clone(&dark))
        .theme_mode(mode);
        let t = Tester::mount(app);
        let shown = captured
            .borrow()
            .clone()
            .expect("the probe below MaterialApp must have built");
        assert!(
            Rc::ptr_eq(&shown, expected),
            "{mode:?}: the theme below MaterialApp must be the one it was given"
        );
        t.finish();
    }
}

pub fn theme_mode_switch_on_a_live_app_updates_descendants() {
    // The issue's acceptance criterion: MaterialApp switches between light
    // and dark when `theme_mode` changes on a rebuild.
    let (probe, captured) = theme_capture();
    let configured = |mode: ThemeMode, probe: ThemeCapture| {
        MaterialApp::new(probe)
            .theme(light_sentinel())
            .dark_theme(dark_sentinel())
            .theme_mode(mode)
    };
    let mut t = Tester::mount(configured(ThemeMode::Light, probe.clone()));
    assert_eq!(captured_theme(&captured), light_sentinel());

    t.replace_root(configured(ThemeMode::Dark, probe));
    t.settle();
    assert_eq!(
        captured_theme(&captured),
        dark_sentinel(),
        "flipping theme_mode on a live app must re-resolve and reach descendants"
    );
    t.finish();
}

/// Stays on the widget harness: the scenario tester's window reports no
/// platform brightness and does not resize, and the size row reads that a
/// width change rebuilds no theme selection.
pub fn contrast_selects_authored_themes_in_a_retained_app() {
    use crate::rebuild_exactness::StaticChild;

    let high_light = {
        let mut theme = light_sentinel();
        theme.color_scheme.primary = Color::rgb(70, 80, 90);
        theme
    };
    let high_dark = {
        let mut theme = dark_sentinel();
        theme.color_scheme.primary = Color::rgb(100, 110, 120);
        theme
    };
    // Each configuration exercises its complete normal -> high -> normal
    // lifetime, including absent slots and explicit brightness overrides.
    for mode in [ThemeMode::System, ThemeMode::Light, ThemeMode::Dark] {
        for brightness in [Brightness::Light, Brightness::Dark] {
            for (has_dark, has_high_light, has_high_dark) in [
                (false, false, false),
                (true, false, false),
                (false, true, false),
                (true, true, false),
                (false, false, true),
                (true, false, true),
                (false, true, true),
                (true, true, true),
            ] {
                let (probe, captured) = theme_capture();
                let builds = std::rc::Rc::clone(&probe.builds);
                let mut app = MaterialApp::new(probe)
                    .theme(light_sentinel())
                    .theme_mode(mode);
                if has_dark {
                    app = app.dark_theme(dark_sentinel());
                }
                if has_high_light {
                    app = app.high_contrast_theme(high_light.clone());
                }
                if has_high_dark {
                    app = app.high_contrast_dark_theme(high_dark.clone());
                }
                let child = StaticChild { inner: app.boxed() };
                let mut data = media(brightness);
                let mut tree = lay_out(MediaQuery::new(data.clone(), child.clone()), loose(800.0));
                let dark = mode == ThemeMode::Dark
                    || (mode == ThemeMode::System && brightness == Brightness::Dark);
                let normal = if dark && has_dark {
                    dark_sentinel()
                } else {
                    light_sentinel()
                };
                assert_eq!(captured_theme(&captured), normal);
                data.high_contrast = true;
                tree.pump_widget(MediaQuery::new(data.clone(), child.clone()));
                settle_theme(&mut tree);
                let expected = match (dark, has_high_light, has_high_dark) {
                    (true, _, true) => &high_dark,
                    (false, true, _) => &high_light,
                    _ => &normal,
                };
                assert_eq!(
                    &captured_theme(&captured),
                    expected,
                    "mode={mode:?}, brightness={brightness:?}, slots={has_dark}/{has_high_light}/{has_high_dark}"
                );
                let count = builds.get();
                data.size.width += 1.0;
                tree.pump_widget(MediaQuery::new(data.clone(), child.clone()));
                assert_eq!(
                    builds.get(),
                    count,
                    "theme selection does not depend on size"
                );
                data.high_contrast = false;
                tree.pump_widget(MediaQuery::new(data, child));
                settle_theme(&mut tree);
                assert_eq!(captured_theme(&captured), normal);
            }
        }
    }
}

/// Half way through the default 200 ms, descendants see a theme between
/// the two: the primary is neither the light nor the dark sentinel, and
/// the brightness has switched at the midpoint. The run, started by the
/// root's replacement, is anchored on the frame after it.
pub fn theme_mode_switch_animates_through_a_blended_theme() {
    let (probe, captured) = theme_capture();
    let configured = |mode: ThemeMode, probe: ThemeCapture| {
        MaterialApp::new(probe)
            .theme(light_sentinel())
            .dark_theme(dark_sentinel())
            .theme_mode(mode)
    };
    let mut t = Tester::mount(configured(ThemeMode::Light, probe.clone()));
    t.replace_root(configured(ThemeMode::Dark, probe));
    t.pump();
    t.pump_for(Duration::from_millis(100));
    let blended = captured_theme(&captured).color_scheme;
    let (light, dark) = (
        light_sentinel().color_scheme.primary,
        dark_sentinel().color_scheme.primary,
    );
    assert!(
        blended.primary != light && blended.primary != dark,
        "half way the primary is between the themes, got {:?}",
        blended.primary
    );
    assert_eq!(
        blended.brightness,
        Brightness::Dark,
        "brightness switches at the midpoint"
    );
    t.settle();
    assert_eq!(captured_theme(&captured), dark_sentinel());
    t.finish();
}

/// A `MaterialApp` is moved by value through each builder call and into its
/// element: its four theme slots hold an `Rc` each, so a move copies a few
/// hundred bytes, not four themes of several kilobytes.
pub fn a_material_app_holds_its_themes_by_reference() {
    let size = std::mem::size_of::<MaterialApp>();
    assert!(
        size <= 512,
        "MaterialApp is {size} bytes; a theme slot held by value makes it ~53 KB"
    );
}

/// The window a `MaterialApp` is presented in clears to its theme's surface,
/// the colour a `Scaffold` paints by default, so a dark theme shows no white
/// frame; a translucent surface leaves the window's own colour (ADR-0469 §1).
///
/// Red-check: hand `WindowBackground` no colour in `MaterialApp::build` and
/// the dark row's frame clears to white.
pub fn the_window_clears_to_the_theme_surface() {
    use flui_layer::SceneBackground;
    use flui_sdk::painting::styling::OpaqueColor;
    use flui_testing::host::{HeadlessHost, HeadlessWindow};

    let cleared_to = |theme: ThemeData| {
        let app = MaterialApp::new(SizedBox::shrink()).theme(theme);
        let mut host = HeadlessHost::new(HeadlessWindow::new(64, 64));
        host.attach(&app).expect("a fresh window");
        let _ = host.pump(Duration::from_millis(16));
        host.sink()
            .version()
            .expect("the first frame published a version")
            .background()
    };

    let dark = ThemeData::dark();
    let surface = OpaqueColor::try_new(dark.color_scheme.surface).expect("an opaque surface");
    assert_eq!(cleared_to(dark), SceneBackground::Opaque(surface));

    let mut translucent = ThemeData::dark();
    translucent.color_scheme.surface = Color::from_argb(0x8010_2030);
    assert_eq!(
        cleared_to(translucent),
        SceneBackground::default(),
        "a translucent surface leaves the window's colour"
    );
}
