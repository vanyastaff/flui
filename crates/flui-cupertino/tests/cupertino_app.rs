//! Integration tests for [`CupertinoApp`] — theme publication and Apple's
//! brightness model (an optional theme override, ambient `MediaQuery`
//! otherwise; deliberately **no** `ThemeMode` — ADR-0042 §2), through
//! mounted trees.
//!
//! The live-republish test drives brightness through the same mechanism the
//! UI runtime's root `MediaQuery` uses in production (`flui-app`'s
//! `media_query_root.rs`): an owner-local shared cell re-published by a
//! stateful wrapper through the `RebuildHandle` it captured at mount
//! (ADR-0018).

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use flui_cupertino::{
    CupertinoApp, CupertinoColor, CupertinoColors, CupertinoTheme, CupertinoThemeData,
};
use flui_sdk::painting::styling::Color;
use flui_sdk::painting::styling::HslColor;
use flui_sdk::painting::typography::TextFill;
use flui_sdk::platform::Brightness;
use flui_sdk::rendering::objects::FocusRingStyle;
use flui_sdk::view::environment::{MediaQuery, MediaQueryData};
use flui_sdk::view::prelude::*;
use flui_sdk::view::{BoxedView, RebuildHandle};
use flui_sdk::widgets::{DefaultFocusRingStyle, DefaultSelectionStyle, SelectionStyle, SizedBox};
use flui_testing::scenario::{TestWindow, Tester};

/// What a descendant of the shell observes: the effective brightness, the
/// resolved theme's primary color and text roles, and a dynamic color
/// resolved at the DESCENDANT's own altitude — the observation points
/// Apple's model distinguishes.
#[derive(Clone, Debug, PartialEq)]
struct Observed {
    brightness: Brightness,
    published_primary: Color,
    label_resolved_here: Color,
    text_color: Option<Color>,
    action_color: Option<Color>,
    selection: Option<SelectionStyle>,
    focus_ring: FocusRingStyle,
}

#[derive(Clone, Debug, StatelessView)]
struct Probe {
    captured: Rc<RefCell<Option<Observed>>>,
}

impl StatelessView for Probe {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        let theme = CupertinoTheme::of(ctx);
        *self.captured.borrow_mut() = Some(Observed {
            brightness: CupertinoTheme::brightness_of(ctx),
            published_primary: theme.primary_color,
            label_resolved_here: CupertinoColor::Dynamic(CupertinoColors::LABEL).resolve(ctx),
            text_color: theme.text_theme.text_style.fill().map(TextFill::flat),
            action_color: theme
                .text_theme
                .action_text_style
                .fill()
                .map(TextFill::flat),
            selection: DefaultSelectionStyle::maybe_of(ctx),
            focus_ring: DefaultFocusRingStyle::of(ctx),
        });
        SizedBox::shrink()
    }
}

fn probe() -> (Probe, Rc<RefCell<Option<Observed>>>) {
    let captured = Rc::new(RefCell::new(None));
    (
        Probe {
            captured: Rc::clone(&captured),
        },
        captured,
    )
}

fn observed(cell: &Rc<RefCell<Option<Observed>>>) -> Observed {
    cell.borrow()
        .clone()
        .expect("the probe below CupertinoApp must have built")
}

/// systemBlue light variant — tag-verified in `tests/colors.rs`.
const SYSTEM_BLUE_LIGHT: Color = Color::rgb(0, 122, 255);
/// systemBlue dark variant.
const SYSTEM_BLUE_DARK: Color = Color::rgb(10, 132, 255);
/// systemRed light variant.
const SYSTEM_RED_LIGHT: Color = Color::rgb(255, 59, 48);

/// Flutter's Cupertino focus colour for a control of `color`: `color` at
/// 80 % opacity with lightness 0.69 and saturation 0.835
/// (`flutter/flutter@3.50.2 packages/flutter/lib/src/cupertino/constants.dart:40-42`),
/// as one 3.5 px band.
fn cupertino_focus_ring(color: Color) -> FocusRingStyle {
    let hue = HslColor::from(color).hue;
    FocusRingStyle {
        outer: Color::from(HslColor::new(hue, 0.835, 0.69, 0.8)),
        inner: Color::TRANSPARENT,
        outer_width: 3.5,
        inner_width: 0.0,
    }
}

/// `ring`'s band colour as bytes, each channel within one of `expected`: the
/// focus colour worked out by hand from Flutter's formula, independent of
/// `HslColor`.
fn assert_focus_bytes(ring: FocusRingStyle, expected: [u8; 4]) {
    let actual = ring.outer.to_rgba8();
    assert!(
        actual
            .iter()
            .zip(expected)
            .all(|(&a, e)| a.abs_diff(e) <= 1),
        "focus colour {actual:?}, expected {expected:?}"
    );
}

#[test]
fn publishes_the_resolved_theme_to_descendants() {
    let (probe, captured) = probe();
    let mut theme = CupertinoThemeData::default();
    theme.primary_color = Some(CupertinoColors::SYSTEM_RED.into());
    let t = Tester::mount_unobserved(CupertinoApp::new(probe).theme(theme), TestWindow::default());
    let seen = observed(&captured);
    assert_eq!(
        seen.published_primary, SYSTEM_RED_LIGHT,
        "the caller's theme — not a default — must reach descendants, already resolved"
    );
    let highlight = SYSTEM_RED_LIGHT.with_opacity(0.2);
    assert_eq!(
        seen.selection,
        Some(SelectionStyle::new(highlight, highlight)),
        "a selection below is highlighted with the primary colour at 20 %, focused or not, \
         as Flutter's CupertinoApp installs it"
    );
    assert_eq!(
        seen.focus_ring,
        cupertino_focus_ring(SYSTEM_RED_LIGHT),
        "a focused control below draws Flutter's Cupertino focus colour, derived from the primary"
    );
    // systemRed: hue 3.19°, so (c + m, x + m, m) with c = 0.5177, m = 0.43115.
    assert_focus_bytes(seen.focus_ring, [242, 117, 110, 204]);
    t.finish();
}

// ============================================================================
// Live brightness republish — the ui_runtime-source pattern
// ============================================================================

/// Test-side replica of the UI runtime's `MediaQuerySource` (`flui-app`'s
/// `media_query_root.rs`) — see `flui-material`'s `material_app.rs` tests
/// for the same pattern on the Material side.
#[derive(Default)]
struct BrightnessSource {
    data: RefCell<MediaQueryData>,
    rebuild: Cell<Option<RebuildHandle>>,
}

impl BrightnessSource {
    fn set_brightness(&self, brightness: Brightness) {
        self.data.borrow_mut().platform_brightness = brightness;
        if let Some(handle) = self.rebuild.take() {
            handle.schedule(flui_sdk::view::RebuildReason::StateChange);
            self.rebuild.set(Some(handle));
        }
    }
}

#[derive(Clone)]
struct BrightnessRoot {
    source: Rc<BrightnessSource>,
    child: BoxedView,
}

impl std::fmt::Debug for BrightnessRoot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BrightnessRoot").finish_non_exhaustive()
    }
}

impl View for BrightnessRoot {
    fn create_element(self: std::rc::Rc<Self>) -> flui_sdk::view::element::ElementKind {
        flui_sdk::view::element::ElementKind::stateful(self)
    }
}

struct BrightnessRootState {
    source: Rc<BrightnessSource>,
}

impl flui_sdk::view::StatefulView for BrightnessRoot {
    type State = BrightnessRootState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        BrightnessRootState {
            source: Rc::clone(&self.source),
        }
    }
}

impl flui_sdk::view::ViewState<BrightnessRoot> for BrightnessRootState {
    fn init_state(&mut self, ctx: &dyn LifecycleContext) {
        self.source.rebuild.set(Some(ctx.rebuild_handle()));
    }

    fn build(&self, view: &BrightnessRoot, _ctx: &dyn BuildContext) -> impl IntoView {
        MediaQuery::new(self.source.data.borrow().clone(), view.child.clone())
    }
}

#[test]
fn a_live_brightness_republish_re_resolves_the_theme() {
    let source = Rc::new(BrightnessSource::default());
    source.data.borrow_mut().platform_brightness = Brightness::Light;
    let (probe, captured) = probe();
    let mut t = Tester::mount_unobserved(
        BrightnessRoot {
            source: Rc::clone(&source),
            child: CupertinoApp::new(probe).into_view().boxed(),
        },
        TestWindow::default(),
    );
    assert_eq!(observed(&captured).published_primary, SYSTEM_BLUE_LIGHT);

    // The appearance flip: mutate the source, let the scheduled republish
    // rebuild — no root-dirtying pump.
    source.set_brightness(Brightness::Dark);
    t.pump();
    let seen = observed(&captured);
    assert_eq!(seen.brightness, Brightness::Dark);
    assert_eq!(
        seen.published_primary, SYSTEM_BLUE_DARK,
        "a live platform-brightness change must re-materialize the published theme"
    );
    let highlight = SYSTEM_BLUE_DARK.with_opacity(0.2);
    assert_eq!(
        seen.selection,
        Some(SelectionStyle::new(highlight, highlight)),
        "the selection highlight follows the live brightness"
    );
    assert_eq!(
        seen.focus_ring,
        cupertino_focus_ring(SYSTEM_BLUE_DARK),
        "the focus ring follows the live brightness"
    );
    // systemBlue dark: hue 210.1°, so (m, x + m, c + m).
    assert_focus_bytes(seen.focus_ring, [110, 176, 242, 204]);
    t.finish();
}

#[test]
fn explicit_app_brightness_applies_to_live_contrast_colors() {
    let source = Rc::new(BrightnessSource::default());
    let (probe, captured) = probe();
    let mut theme = CupertinoThemeData::default();
    theme.brightness = Some(Brightness::Dark);
    let mut t = Tester::mount_unobserved(
        BrightnessRoot {
            source: Rc::clone(&source),
            child: CupertinoApp::new(probe).theme(theme).boxed(),
        },
        TestWindow::default(),
    );
    assert_eq!(observed(&captured).published_primary, SYSTEM_BLUE_DARK);
    for contrast in [true, false] {
        source.data.borrow_mut().high_contrast = contrast;
        source.set_brightness(Brightness::Light);
        t.pump();
        let seen = observed(&captured);
        assert_eq!(seen.brightness, Brightness::Dark);
        assert_eq!(
            seen.text_color,
            Some(Color::rgb(255, 255, 255)),
            "text roles use explicit dark brightness"
        );
        assert_eq!(
            seen.action_color,
            Some(if contrast {
                Color::rgb(64, 156, 255)
            } else {
                SYSTEM_BLUE_DARK
            })
        );
        assert_eq!(
            seen.published_primary,
            if contrast {
                Color::rgb(64, 156, 255)
            } else {
                SYSTEM_BLUE_DARK
            }
        );
    }
    t.finish();
}

/// The app publishes its authored theme, so a nested `MediaQuery` that turns
/// the platform dark resolves the theme dark below it while the subtree
/// beside it, under the outer light media, stays light. Red-check: publish
/// the theme with the brightness the app resolved in its own context.
/// ```diff
/// src/app.rs
/// -        CupertinoTheme::new(theme, WindowBackground::new(background, app))
/// +        let mut published = theme;
/// +        published.brightness = Some(resolved.brightness);
/// +        CupertinoTheme::new(published, WindowBackground::new(background, app))
/// ```
#[test]
fn a_nested_media_query_resolves_the_app_theme_below_it() {
    use flui_sdk::widgets::Column;

    let (outer, outer_seen) = probe();
    let (inner, inner_seen) = probe();
    let home = Column::new(vec![
        outer.boxed(),
        MediaQuery::new(
            MediaQueryData {
                platform_brightness: Brightness::Dark,
                ..MediaQueryData::default()
            },
            inner,
        )
        .boxed(),
    ]);
    let t = Tester::mount_unobserved(CupertinoApp::new(home), TestWindow::default());
    let outer = observed(&outer_seen);
    assert_eq!(
        (outer.brightness, outer.published_primary, outer.text_color),
        (Brightness::Light, SYSTEM_BLUE_LIGHT, Some(Color::BLACK)),
        "the outer subtree follows the outer light media"
    );
    let inner = observed(&inner_seen);
    assert_eq!(
        (inner.brightness, inner.published_primary, inner.text_color),
        (Brightness::Dark, SYSTEM_BLUE_DARK, Some(Color::WHITE)),
        "the theme resolves for the nested dark media below it"
    );
    t.finish();
}

/// The window a `CupertinoApp` is presented in clears to its theme's resolved
/// scaffold background, so a dark theme shows no white frame (ADR-0469 §1).
///
/// Red-check: hand `WindowBackground` no colour in `CupertinoApp::build` (the
/// frame clears to white).
/// ```diff
/// src/app.rs
/// -        let background = OpaqueColor::try_new(resolved.scaffold_background_color).ok();
/// +        let background: Option<OpaqueColor> = None;
/// ```
#[test]
fn the_window_clears_to_the_scaffold_background() {
    use flui_layer::SceneBackground;
    use flui_sdk::painting::styling::OpaqueColor;

    let mut theme = CupertinoThemeData::default();
    theme.brightness = Some(Brightness::Dark);
    let app = CupertinoApp::new(SizedBox::shrink()).theme(theme);
    let mut t = Tester::mount(app);
    let background = t.frame().background();
    t.finish();
    // The dark system background, `CupertinoColors.systemBackground`'s dark variant.
    let black = OpaqueColor::try_new(Color::rgb(0, 0, 0)).expect("opaque");
    assert_eq!(background, Some(SceneBackground::Opaque(black)));
}
