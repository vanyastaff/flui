//! Integration tests for [`MaterialApp`] — theme selection ([`ThemeMode`] ×
//! ambient platform brightness), publication through [`Theme`], and the
//! shell's composition bands, all through mounted trees.
//!
//! Brightness and contrast are the user's preferences, set for the window under test
//! ([`Tester::emulate`]); the widget half is pinned here (a changed `MediaQuery` is a
//! `ThemeMode::System` resolved again), and in `flui-app` the runtime half (a platform appearance
//! event is a changed `MediaQuery`).

use std::cell::RefCell;
use std::num::NonZeroU32;
use std::rc::Rc;
use std::time::Duration;

use flui_material::{MaterialApp, Theme, ThemeData, ThemeMode};
use flui_sdk::painting::styling::Color;
use flui_sdk::platform::Brightness;
use flui_sdk::view::prelude::*;
use flui_sdk::widgets::SizedBox;
use flui_testing::scenario::{EmulatedSettings, Tester};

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

fn captured_theme(cell: &Rc<RefCell<Option<ThemeData>>>) -> ThemeData {
    cell.borrow()
        .clone()
        .expect("the probe below MaterialApp must have built")
}

// ============================================================================
// Live brightness republish — the ui_runtime-source pattern
// ============================================================================

#[test]
fn two_presentations_resolve_different_themes_simultaneously() {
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
        let mut t = Tester::mount(app);
        t.emulate(EmulatedSettings::new().brightness(ambient));
        t.settle();
        (t, captured)
    };

    let (light, captured_light) = app_under(Brightness::Light);
    let (dark, captured_dark) = app_under(Brightness::Dark);

    // Both trees are alive here; read both while mounted.
    assert_eq!(captured_theme(&captured_light), light_sentinel());
    assert_eq!(captured_theme(&captured_dark), dark_sentinel());
    light.finish();
    dark.finish();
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
#[test]
fn the_selected_theme_reaches_descendants_without_a_copy() {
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

#[test]
fn theme_mode_switch_on_a_live_app_updates_descendants() {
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

#[test]
fn contrast_selects_authored_themes_in_a_retained_app() {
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
                let mut t = Tester::mount(app);
                let user = EmulatedSettings::new().brightness(brightness);
                t.emulate(user);
                t.settle();
                let dark = mode == ThemeMode::Dark
                    || (mode == ThemeMode::System && brightness == Brightness::Dark);
                let normal = if dark && has_dark {
                    dark_sentinel()
                } else {
                    light_sentinel()
                };
                assert_eq!(captured_theme(&captured), normal);
                t.emulate(user.high_contrast(true));
                t.settle();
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
                t.resize(801, 600, NonZeroU32::MIN);
                assert_eq!(
                    builds.get(),
                    count,
                    "theme selection does not depend on size"
                );
                t.emulate(user);
                t.settle();
                assert_eq!(captured_theme(&captured), normal);
                t.finish();
            }
        }
    }
}

/// Half way through the default 200 ms, descendants see a theme between
/// the two: the primary is neither the light nor the dark sentinel, and
/// the brightness has switched at the midpoint. The run, started by the
/// root's replacement, is anchored on the frame after it.
#[test]
fn theme_mode_switch_animates_through_a_blended_theme() {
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
#[test]
fn a_material_app_holds_its_themes_by_reference() {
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
/// Red-check: hand `WindowBackground` no colour in `MaterialApp::build` (the
/// dark row's frame clears to white).
/// ```diff
/// src/app.rs
/// -            let background = OpaqueColor::try_new(resolved.color_scheme.surface).ok();
/// +            let background: Option<OpaqueColor> = None;
/// ```
#[test]
fn the_window_clears_to_the_theme_surface() {
    use flui_layer::SceneBackground;
    use flui_sdk::painting::styling::OpaqueColor;

    let cleared_to = |theme: ThemeData| {
        let app = MaterialApp::new(SizedBox::shrink()).theme(theme);
        let mut t = Tester::mount(app);
        let background = t.frame().background();
        t.finish();
        background.expect("the mount submits a frame")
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
