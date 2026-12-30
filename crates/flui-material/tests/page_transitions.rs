//! Material page transitions through the ambient hook (ADR-0221): a
//! [`MaterialApp`] installs the transition its theme names for its platform,
//! and every route pushed with no transitions of its own runs it.
//!
//! Each row reads the pushed page out of the committed scene: where its rect
//! lands and at what alpha, through every compositor ancestor. A row pins the
//! duration (the page is still moving past 300 ms where the transition is
//! longer), the curve (an intermediate value the named curve predicts, which
//! a linear run would miss) and the settled frame.

use crate::common;

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use common::{LaidOut, lay_out_animated, tight};
use flui_material::{
    MaterialApp, PageTransition, PageTransitionsTheme, SharedAxis, ThemeData, show_dialog,
};
use flui_platform::{BackGestureEdge, BackGestureEvent};
use flui_sdk::animation::{Cubic, Curve, MotionOverride, Vsync, curves};
use flui_sdk::geometry::Point;
use flui_sdk::painting::DrawOp;
use flui_sdk::painting::styling::Color;
use flui_sdk::platform::TargetPlatform;
use flui_sdk::rendering::layout::Mounted;
use flui_sdk::view::BuildContext;
use flui_sdk::view::environment::{PlatformConvention, VsyncScope};
use flui_sdk::view::prelude::*;
use flui_sdk::widgets::{
    ColoredBox, FadeTransition, PageHandle, PageTransitionBuilder, Routable, RouteAnimation,
    Router, RouterHandle, SizedBox,
};

use flui_testing::host::{HeadlessHost, HeadlessWindow};

/// The pushed page's colour; nothing else in these apps paints it.
const PAGE: Color = Color::rgb(201, 33, 77);
/// The screen.
const WIDTH: f64 = 400.0;
const HEIGHT: f64 = 800.0;
/// Geometry tolerance, in logical pixels.
pub(crate) const PX: f64 = 0.01;
/// Alpha and scale tolerance.
pub(crate) const EPS: f64 = 1e-6;

/// Where the page's rect lands in the committed scene, and at what alpha.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Sample {
    pub(crate) left: f64,
    pub(crate) top: f64,
    pub(crate) scale: f64,
    pub(crate) alpha: f64,
}

fn sample(app: &LaidOut) -> Option<Sample> {
    sample_of(app, PAGE)
}

/// Where whatever paints `color` lands, and at what alpha.
pub(crate) fn sample_of(app: &LaidOut, color: Color) -> Option<Sample> {
    sample_in(app.layer_tree().expect("a committed scene"), color)
}

/// [`sample_of`] in the scene `tree` holds.
fn sample_in(tree: &flui_layer::LayerTree, color: Color) -> Option<Sample> {
    use flui_layer::Layer;
    for (_, node) in tree.iter() {
        let Layer::Picture(picture) = node.layer() else {
            continue;
        };
        for command in picture.picture() {
            let DrawOp::Rect { rect, paint } = &command.op else {
                continue;
            };
            if paint.color != color {
                continue;
            }
            let corner = |x: f64, y: f64| {
                let (x, y) = command.transform.transform_point(x, y);
                Point::new(x, y)
            };
            let mut start = corner(rect.left(), rect.top());
            let mut end = corner(rect.right(), rect.top());
            let mut alpha = 1.0;
            let mut parent = node.parent();
            while let Some(id) = parent {
                let ancestor = tree.get(id).expect("scene parent exists");
                match ancestor.layer() {
                    Layer::Transform(layer) => {
                        start = layer.transform_point(start);
                        end = layer.transform_point(end);
                    }
                    Layer::Offset(layer) => {
                        start += layer.offset();
                        end += layer.offset();
                    }
                    Layer::Opacity(layer) => {
                        start += layer.offset();
                        end += layer.offset();
                        alpha *= layer.alpha();
                    }
                    _ => {}
                }
                parent = ancestor.parent();
            }
            return Some(Sample {
                left: start.x,
                top: start.y,
                scale: (end.x - start.x) / rect.width(),
                alpha,
            });
        }
    }
    None
}

fn painted(app: &LaidOut) -> Sample {
    sample(app).expect("the pushed page is painted")
}

pub(crate) fn close(actual: f64, expected: f64, tolerance: f64, what: &str) {
    assert!(
        (actual - expected).abs() < tolerance,
        "{what}: {actual}, expected {expected}"
    );
}

/// The settled page: in place, full size, opaque, and nothing left running.
fn assert_settled(app: &LaidOut, registry: &Vsync) {
    let page = painted(app);
    close(page.left, 0.0, PX, "settled left");
    close(page.top, 0.0, PX, "settled top");
    close(page.scale, 1.0, EPS, "settled scale");
    close(page.alpha, 1.0, EPS, "settled alpha");
    assert!(!registry.has_running(), "the transition has finished");
}

pub(crate) fn ms(millis: u64) -> Duration {
    Duration::from_millis(millis)
}

/// A light theme with `transitions`, mounted under `platform`'s conventions.
type Themed = (TargetPlatform, ThemeData);

fn themed(platform: TargetPlatform, transitions: PageTransitionsTheme) -> Themed {
    let mut theme = ThemeData::light();
    theme.page_transitions_theme = transitions;
    (platform, theme)
}

/// A theme whose platform runs `transition`.
fn running(transition: PageTransition) -> Themed {
    let platform = TargetPlatform::Linux;
    themed(
        platform,
        PageTransitionsTheme::default().transition(platform, transition),
    )
}

/// The screens these apps show: an empty home, the page a push covers, and
/// the pushed page.
#[derive(Routable, Clone, Debug, PartialEq)]
enum Screen {
    #[route("/")]
    Home,
    #[route("/covered")]
    Covered,
    #[route("/page")]
    Page,
}

/// The app's router and home page, as the home page's builder resolved them.
#[derive(Clone, Default)]
struct Nav {
    router: Rc<RefCell<Option<RouterHandle<Screen>>>>,
    home: Rc<RefCell<Option<PageHandle>>>,
}

impl Nav {
    fn router(&self) -> RouterHandle<Screen> {
        self.router.borrow().clone().expect("the home page built")
    }

    fn push(&self, screen: Screen) {
        self.router().push(screen).expect("the router is mounted");
    }

    fn pop(&self) -> bool {
        self.router().pop().expect("the router is mounted")
    }

    fn home(&self) -> PageHandle {
        self.home.borrow().clone().expect("the home page built")
    }
}

fn mount(themed: Themed) -> (Nav, LaidOut, Vsync) {
    mount_with(themed, false)
}

/// The app under `theme`, its pages told to `nav`; with `jump_cut`, every page
/// carries a jump cut of its own.
fn app_with(nav: &Nav, (platform, theme): Themed, jump_cut: bool) -> impl View + Clone {
    let pages = {
        let nav = nav.clone();
        move |screen: &Screen, ctx: &dyn BuildContext| {
            let color = match screen {
                Screen::Home => {
                    *nav.router.borrow_mut() = Router::<Screen>::of(ctx).ok();
                    *nav.home.borrow_mut() = PageHandle::of(ctx);
                    return SizedBox::shrink().into_view().boxed();
                }
                Screen::Covered => COVERED,
                Screen::Page => PAGE,
            };
            ColoredBox::new(color)
                .child(SizedBox::expand())
                .into_view()
                .boxed()
        }
    };
    let router = Router::new(Screen::Home, pages);
    let router = if jump_cut {
        router.transitions(|_ctx, _primary, _secondary, child| child)
    } else {
        router
    };
    PlatformConvention::new(platform, MaterialApp::router(router).theme(theme))
}

/// Mount under `theme`; with `jump_cut`, every page carries a jump cut of its
/// own.
fn mount_with(themed: Themed, jump_cut: bool) -> (Nav, LaidOut, Vsync) {
    let registry = Vsync::new();
    let nav = Nav::default();
    let app = lay_out_animated(
        VsyncScope::new(registry.clone(), app_with(&nav, themed, jump_cut)),
        tight(WIDTH, HEIGHT),
        registry.clone(),
    );
    (nav, app, registry)
}

/// Mount under `theme`, push a page with no transitions of its own and
/// anchor its clock.
fn pushed(theme: Themed) -> (Nav, LaidOut, Vsync) {
    let (navigator, mut app, registry) = mount(theme);
    navigator.push(Screen::Page);
    app.pump_for(Duration::ZERO);
    (navigator, app, registry)
}

/// Android: fade-forwards, 450 ms along `EASE_IN_OUT_CUBIC_EMPHASIZED`.
fn android_fades_forwards_over_450_ms() {
    let (_navigator, mut app, registry) = pushed(themed(
        TargetPlatform::Android,
        PageTransitionsTheme::default(),
    ));
    app.pump_for(ms(225));
    let progress = curves::EASE_IN_OUT_CUBIC_EMPHASIZED.transform(0.5);
    let page = painted(&app);
    close(page.alpha, progress, EPS, "half-way alpha");
    close(
        page.left,
        0.25 * WIDTH * (1.0 - progress),
        PX,
        "half-way slide",
    );
    assert!(
        (progress - 0.5).abs() > 0.05,
        "the curve is not linear here"
    );
    app.pump_for(ms(100));
    assert!(painted(&app).alpha < 1.0 - 1e-3, "still entering at 325 ms");
    app.pump_for(ms(125));
    assert_settled(&app, &registry);
}

/// A back swipe in progress moves the page with the finger: each report of the
/// system shows in the next frame, and a swipe turned back leaves the page
/// where it was.
fn a_back_swipe_moves_the_page_with_the_finger() {
    let nav = Nav::default();
    let mut host = HeadlessHost::new(HeadlessWindow::new(WIDTH as u32, HEIGHT as u32));
    let window = host.primary_window();
    let app = app_with(
        &nav,
        themed(TargetPlatform::Android, PageTransitionsTheme::default()),
        false,
    );
    host.attach(&app).expect("a fresh window");
    let settle = |host: &mut HeadlessHost| {
        for _ in 0..40 {
            let _ = host.pump(ms(16));
        }
    };
    let page = |host: &HeadlessHost| {
        sample_in(host.sink().layer_tree().expect("a committed scene"), PAGE)
            .expect("the page is painted")
    };
    settle(&mut host);
    nav.push(Screen::Page);
    settle(&mut host);
    let rest = page(&host);
    close(rest.left, 0.0, PX, "at rest");
    close(rest.alpha, 1.0, EPS, "at rest");

    let edge = BackGestureEdge::Left;
    let swipe = |host: &mut HeadlessHost, event| {
        assert!(host.simulate_back_gesture(window, event), "{event:?}");
        let _ = host.pump(ms(16));
    };
    swipe(
        &mut host,
        BackGestureEvent::Started {
            edge,
            touch_x: 0.0,
            touch_y: 400.0,
        },
    );
    for progress in [0.2, 0.5, 0.75, 0.4] {
        swipe(
            &mut host,
            BackGestureEvent::Progressed {
                progress,
                edge,
                touch_x: 100.0,
                touch_y: 400.0,
            },
        );
        let shown = curves::EASE_IN_OUT_CUBIC_EMPHASIZED.transform(1.0 - f64::from(progress));
        let now = page(&host);
        close(now.left, 0.25 * WIDTH * (1.0 - shown), PX, "slide");
        close(now.alpha, shown, EPS, "alpha");
    }
    swipe(&mut host, BackGestureEvent::Cancelled);
    settle(&mut host);
    close(page(&host).left, 0.0, PX, "after a swipe turned back");
}

/// iOS and macOS: the shared parallax slide, 500 ms along
/// `FAST_EASE_IN_TO_SLOW_EASE_OUT`.
fn apple_platforms_slide_over_500_ms() {
    for platform in [TargetPlatform::iOS, TargetPlatform::MacOS] {
        let (_navigator, mut app, registry) =
            pushed(themed(platform, PageTransitionsTheme::default()));
        app.pump_for(ms(250));
        let progress = curves::FAST_EASE_IN_TO_SLOW_EASE_OUT.transform(0.5);
        let page = painted(&app);
        close(page.left, WIDTH * (1.0 - progress), PX, "half-way slide");
        close(page.alpha, 1.0, EPS, "the slide does not fade");
        app.pump_for(ms(100));
        assert!(
            painted(&app).left > 1.0,
            "{platform}: still sliding at 350 ms"
        );
        app.pump_for(ms(150));
        assert_settled(&app, &registry);
    }
}

/// Desktop and web: zoom, 300 ms, scaling along
/// `EASE_IN_OUT_CUBIC_EMPHASIZED` and fading in over 12.5–25 %.
fn desktop_platforms_zoom_over_300_ms() {
    for platform in [
        TargetPlatform::Windows,
        TargetPlatform::Linux,
        TargetPlatform::Unknown,
    ] {
        let (_navigator, mut app, registry) =
            pushed(themed(platform, PageTransitionsTheme::default()));
        app.pump_for(ms(60));
        close(painted(&app).alpha, 0.6, EPS, "alpha at 20 %");
        app.pump_for(ms(90));
        let progress = curves::EASE_IN_OUT_CUBIC_EMPHASIZED.transform(0.5);
        let page = painted(&app);
        close(page.scale, 0.85 + 0.15 * progress, EPS, "half-way scale");
        close(page.alpha, 1.0, EPS, "faded in by 25 %");
        app.pump_for(ms(150));
        assert_settled(&app, &registry);
    }
}

/// The incoming shared-axis and fade-through alpha at half time: the fade
/// starts at 30 %.
const LATE_FADE: f64 = (0.5 - 0.3) / 0.7;

fn shared_axis_moves_30_px_and_fades_in_late() {
    let travel = 30.0 * (1.0 - curves::FAST_OUT_SLOW_IN.transform(0.5));
    for (axis, left, top) in [
        (SharedAxis::Horizontal, travel, 0.0),
        (SharedAxis::Vertical, 0.0, travel),
    ] {
        let (_navigator, mut app, registry) = pushed(running(PageTransition::SharedAxis(axis)));
        app.pump_for(ms(150));
        let page = painted(&app);
        close(page.alpha, LATE_FADE, EPS, "half-way alpha");
        close(page.left, left, PX, "half-way left");
        close(page.top, top, PX, "half-way top");
        app.pump_for(ms(150));
        assert_settled(&app, &registry);
    }
}

fn scaled_shared_axis_grows_from_80_percent() {
    let (_navigator, mut app, registry) =
        pushed(running(PageTransition::SharedAxis(SharedAxis::Scaled)));
    app.pump_for(ms(150));
    let page = painted(&app);
    close(
        page.scale,
        0.8 + 0.2 * curves::FAST_OUT_SLOW_IN.transform(0.5),
        EPS,
        "half-way scale",
    );
    close(page.alpha, LATE_FADE, EPS, "half-way alpha");
    app.pump_for(ms(150));
    assert_settled(&app, &registry);
}

fn fade_through_fades_and_scales_in_over_the_last_14_20() {
    let (_navigator, mut app, registry) = pushed(running(PageTransition::FadeThrough));
    app.pump_for(ms(150));
    let progress = Cubic::new(0.0, 0.0, 0.2, 1.0).transform(LATE_FADE);
    let page = painted(&app);
    close(page.alpha, progress, EPS, "half-way alpha");
    close(page.scale, 0.92 + 0.08 * progress, EPS, "half-way scale");
    app.pump_for(ms(150));
    assert_settled(&app, &registry);
}

fn none_cuts_at_once() {
    let (_navigator, mut app, registry) = pushed(running(PageTransition::None));
    app.tick();
    assert_settled(&app, &registry);
}

/// A linear fade over 1000 ms that counts its builds.
struct CountingFade(Rc<Cell<usize>>);

impl PageTransitionBuilder for CountingFade {
    fn duration(&self) -> Duration {
        ms(1000)
    }

    fn build(
        &self,
        _ctx: &dyn BuildContext,
        primary: &RouteAnimation,
        _secondary: &RouteAnimation,
        child: BoxedView,
    ) -> BoxedView {
        self.0.set(self.0.get() + 1);
        FadeTransition::new(Rc::clone(primary)).child(child).boxed()
    }
}

fn a_custom_builder_runs_with_its_own_duration() {
    let builds = Rc::new(Cell::new(0));
    let custom = PageTransition::Custom(Rc::new(CountingFade(Rc::clone(&builds))));
    let (_navigator, mut app, registry) = pushed(running(custom));
    app.pump_for(ms(500));
    assert!(builds.get() > 0, "the custom builder wraps the page");
    close(painted(&app).alpha, 0.5, EPS, "half of its 1000 ms");
    app.pump_for(ms(500));
    assert_settled(&app, &registry);
}

/// A route's own transitions win over the theme's.
fn an_explicit_route_transition_wins_over_the_theme() {
    let (navigator, mut app, _registry) = mount_with(running(PageTransition::FadeThrough), true);
    navigator.push(Screen::Page);
    app.pump_for(Duration::ZERO);
    app.pump_for(ms(100));
    let page = painted(&app);
    close(page.alpha, 1.0, EPS, "the route's own jump cut");
    close(page.scale, 1.0, EPS, "no theme scale");
}

/// Under reduced motion the theme's transition settles on the first frame,
/// and it is the theme's builder that paints that frame.
fn reduced_motion_settles_on_the_first_frame() {
    for platform in [
        TargetPlatform::Android,
        TargetPlatform::iOS,
        TargetPlatform::Windows,
    ] {
        let (navigator, mut app, registry) =
            mount(themed(platform, PageTransitionsTheme::default()));
        app.set_motion_override(MotionOverride::Reduce);
        navigator.push(Screen::Page);
        app.pump_for(Duration::ZERO);
        app.tick();
        assert_settled(&app, &registry);
    }

    let builds = Rc::new(Cell::new(0));
    let custom = PageTransition::Custom(Rc::new(CountingFade(Rc::clone(&builds))));
    let (navigator, mut app, registry) = mount(running(custom));
    app.set_motion_override(MotionOverride::Reduce);
    navigator.push(Screen::Page);
    app.pump_for(Duration::ZERO);
    app.tick();
    assert!(
        builds.get() > 0,
        "the theme's builder wraps the reduced-motion page"
    );
    assert_settled(&app, &registry);
}

/// The page a push covers; nothing else in these apps paints it.
const COVERED: Color = Color::rgb(30, 140, 60);

/// Push a page over a settled `COVERED` page under `transition`, sample the
/// covered page `at` into the push, then pop and sample it again at the same
/// progress on the way back: the covered page runs its secondary animation
/// forward, then in reverse.
fn covered_page(
    transition: PageTransition,
    duration: Duration,
    at: Duration,
    expect: impl Fn(Sample, &str),
) {
    let rest = duration.saturating_sub(at);
    let (navigator, mut app, registry) = mount(running(transition));
    navigator.push(Screen::Covered);
    app.pump_for(Duration::ZERO);
    app.pump_for(duration);
    app.tick();
    assert!(!registry.has_running(), "the covered page settled");

    navigator.push(Screen::Page);
    app.pump_for(Duration::ZERO);
    app.pump_for(at);
    expect(
        sample_of(&app, COVERED).expect("the covered page is painted during the push"),
        "push",
    );
    app.pump_for(rest);
    app.tick();

    assert!(navigator.pop());
    app.pump_for(Duration::ZERO);
    app.pump_for(rest);
    expect(
        sample_of(&app, COVERED).expect("the covered page is painted during the pop"),
        "pop",
    );
    app.pump_for(at);
    app.tick();
    let settled = sample_of(&app, COVERED).expect("the uncovered page is painted");
    close(settled.left, 0.0, PX, "uncovered left");
    close(settled.scale, 1.0, EPS, "uncovered scale");
    close(settled.alpha, 1.0, EPS, "uncovered alpha");
}

/// Fade-forwards slides the covered page a quarter width back and fades it
/// out along the same curve as the entering page.
fn fade_forwards_moves_and_fades_the_covered_page() {
    let progress = curves::EASE_IN_OUT_CUBIC_EMPHASIZED.transform(0.5);
    covered_page(
        PageTransition::FadeForwards,
        ms(450),
        ms(225),
        |page, when| {
            close(page.left, -0.25 * WIDTH * progress, PX, when);
            close(page.alpha, 1.0 - progress, EPS, when);
        },
    );
}

/// Zoom grows the covered page toward 105 %.
fn zoom_grows_the_covered_page() {
    let progress = curves::EASE_IN_OUT_CUBIC_EMPHASIZED.transform(0.5);
    covered_page(PageTransition::Zoom, ms(300), ms(150), |page, when| {
        close(page.scale, 1.0 + 0.05 * progress, EPS, when);
        close(page.alpha, 1.0, EPS, when);
    });
}

/// Shared axis moves the covered page 30 px back (or grows it toward 110 %)
/// and fades it out over the first 30 %: at 15 % it is half faded.
fn shared_axis_moves_and_fades_the_covered_page() {
    let leaving = curves::FAST_OUT_SLOW_IN.transform(0.15);
    covered_page(
        PageTransition::SharedAxis(SharedAxis::Horizontal),
        ms(300),
        ms(45),
        |page, when| {
            close(page.left, -30.0 * leaving, PX, when);
            close(page.alpha, 0.5, EPS, when);
        },
    );
    covered_page(
        PageTransition::SharedAxis(SharedAxis::Scaled),
        ms(300),
        ms(45),
        |page, when| {
            close(page.scale, 1.0 + 0.1 * leaving, EPS, when);
            close(page.alpha, 0.5, EPS, when);
        },
    );
}

/// Fade-through fades the covered page out over the first 30 % along
/// `Cubic(0.4, 0, 1, 1)`, in place.
fn fade_through_fades_the_covered_page() {
    let faded = Cubic::new(0.4, 0.0, 1.0, 1.0).transform(0.5);
    covered_page(
        PageTransition::FadeThrough,
        ms(300),
        ms(45),
        |page, when| {
            close(page.alpha, 1.0 - faded, EPS, when);
            close(page.left, 0.0, PX, when);
            close(page.scale, 1.0, EPS, when);
        },
    );
}

/// Each platform default, one row per transition.
///
/// Stays on the widget harness: each row reads the alpha the page is
/// composited at, and the scenario tester's draw list places a command
/// through the layers above it without their opacity.
pub fn page_transitions_by_platform_and_variant() {
    common::run_cases(&[
        ("android fade forwards", android_fades_forwards_over_450_ms),
        (
            "back swipe follows the finger",
            a_back_swipe_moves_the_page_with_the_finger,
        ),
        ("apple parallax slide", apple_platforms_slide_over_500_ms),
        ("desktop zoom", desktop_platforms_zoom_over_300_ms),
        ("shared axis", shared_axis_moves_30_px_and_fades_in_late),
        (
            "scaled shared axis",
            scaled_shared_axis_grows_from_80_percent,
        ),
        (
            "fade through",
            fade_through_fades_and_scales_in_over_the_last_14_20,
        ),
        ("none", none_cuts_at_once),
        ("custom", a_custom_builder_runs_with_its_own_duration),
        (
            "explicit transition",
            an_explicit_route_transition_wins_over_the_theme,
        ),
        ("reduced motion", reduced_motion_settles_on_the_first_frame),
        (
            "fade forwards covered page",
            fade_forwards_moves_and_fades_the_covered_page,
        ),
        ("zoom covered page", zoom_grows_the_covered_page),
        (
            "shared axis covered page",
            shared_axis_moves_and_fades_the_covered_page,
        ),
        (
            "fade through covered page",
            fade_through_fades_the_covered_page,
        ),
    ]);
}

/// `show_dialog` under a `MaterialApp` fades in over 150 ms along
/// `EASE_OUT`: part-way at 75 ms, opaque at 150 ms.
///
/// Stays on the widget harness: it reads the alpha the dialog is
/// composited at, and the scenario tester's draw list places a command
/// through the layers above it without their opacity.
pub fn a_material_dialog_fades_in_over_150_ms() {
    let (navigator, mut app, registry) = mount((TargetPlatform::Unknown, ThemeData::light()));
    let _result = show_dialog::<(), _, _>(&navigator.home(), |_ctx| {
        ColoredBox::new(PAGE).child(SizedBox::new(100.0, 100.0))
    })
    .expect("the home page is on its navigator");
    app.pump_for(Duration::ZERO);
    app.pump_for(ms(75));
    close(
        painted(&app).alpha,
        curves::EASE_OUT.transform(0.5),
        EPS,
        "half-time alpha",
    );
    app.pump_for(ms(75));
    close(painted(&app).alpha, 1.0, EPS, "faded in");
    assert!(!registry.has_running());
}

/// The defaults per platform, and identity equality for custom builders.
pub fn page_transitions_theme_defaults_and_equality() {
    let theme = PageTransitionsTheme::default();
    for (platform, expected) in [
        (TargetPlatform::Android, PageTransition::FadeForwards),
        (TargetPlatform::iOS, PageTransition::Cupertino),
        (TargetPlatform::MacOS, PageTransition::Cupertino),
        (TargetPlatform::Windows, PageTransition::Zoom),
        (TargetPlatform::Linux, PageTransition::Zoom),
        (TargetPlatform::Fuchsia, PageTransition::Zoom),
        (TargetPlatform::Unknown, PageTransition::Zoom),
    ] {
        assert_eq!(theme.transition_for(platform), expected, "{platform}");
    }
    let builder: Rc<dyn PageTransitionBuilder> = Rc::new(CountingFade(Rc::default()));
    let other: Rc<dyn PageTransitionBuilder> = Rc::new(CountingFade(Rc::default()));
    assert_eq!(
        PageTransition::Custom(Rc::clone(&builder)),
        PageTransition::Custom(Rc::clone(&builder))
    );
    assert_ne!(
        PageTransition::Custom(builder),
        PageTransition::Custom(other)
    );
    assert_ne!(
        PageTransition::SharedAxis(SharedAxis::Horizontal),
        PageTransition::SharedAxis(SharedAxis::Vertical)
    );
}

#[test]
fn a_theme_keeps_one_transition_per_platform_and_compares_by_content() {
    let horizontal = PageTransition::SharedAxis(SharedAxis::Horizontal);
    let replaced = PageTransitionsTheme::default()
        .transition(TargetPlatform::Android, PageTransition::Zoom)
        .transition(TargetPlatform::Android, horizontal.clone());
    assert_eq!(
        replaced.transition_for(TargetPlatform::Android),
        horizontal,
        "a later override for a platform replaces the earlier one"
    );

    let one_order = PageTransitionsTheme::default()
        .transition(TargetPlatform::Android, horizontal.clone())
        .transition(TargetPlatform::Windows, PageTransition::FadeForwards);
    let other_order = PageTransitionsTheme::default()
        .transition(TargetPlatform::Windows, PageTransition::FadeForwards)
        .transition(TargetPlatform::Android, horizontal.clone());
    assert_eq!(
        one_order, other_order,
        "the order of overrides is not content"
    );
    assert_eq!(
        replaced,
        PageTransitionsTheme::default().transition(TargetPlatform::Android, horizontal)
    );
    assert_ne!(one_order, replaced);
}

/// The motion each transform of the last frame states with its layer. A transform painted as
/// an offset states none.
fn stated_motions(t: &mut flui_testing::scenario::Tester) -> Vec<flui_sdk::rendering::Motion> {
    t.frame()
        .read_all::<Mounted<flui_objects::RenderTransform>, Option<flui_sdk::rendering::Motion>>(|node| {
            flui_rendering::RenderObject::<flui_rendering::protocol::BoxProtocol>::paint_effects(
                node,
                flui_sdk::geometry::Size::new(WIDTH, HEIGHT),
            )
            .and_then(|effects| effects.transform)
            .map(|transform| transform.motion())
        })
        .into_iter()
        .filter_map(|(_, motion)| motion)
        .collect()
}

/// The shared-axis page states its transforms `Moving` while the push runs, the page it covers
/// included, and comes to rest with the run (ADR-0425 §2).
#[test]
fn a_rebuilt_transform_comes_to_rest_with_its_run() {
    use flui_sdk::rendering::Motion;

    for axis in [SharedAxis::Horizontal, SharedAxis::Scaled] {
        let (platform, theme) = running(PageTransition::SharedAxis(axis));
        let nav = Nav::default();
        let pages = {
            let nav = nav.clone();
            move |screen: &Screen, ctx: &dyn BuildContext| {
                let color = match screen {
                    Screen::Home => {
                        *nav.router.borrow_mut() = Router::<Screen>::of(ctx).ok();
                        return SizedBox::shrink().into_view().boxed();
                    }
                    Screen::Covered => COVERED,
                    Screen::Page => PAGE,
                };
                ColoredBox::new(color)
                    .child(SizedBox::expand())
                    .into_view()
                    .boxed()
            }
        };
        let mut t = flui_testing::scenario::Tester::mount(PlatformConvention::new(
            platform,
            MaterialApp::router(Router::new(Screen::Home, pages)).theme(theme),
        ));
        nav.push(Screen::Covered);
        t.settle();
        let moving = |t: &mut flui_testing::scenario::Tester| {
            stated_motions(t)
                .into_iter()
                .filter(|motion| *motion == Motion::Moving)
                .count()
        };
        assert_eq!(
            moving(&mut t),
            0,
            "{axis:?}: premise: the pages are at rest"
        );
        nav.push(Screen::Page);
        t.pump_for(Duration::ZERO);
        t.pump_for(ms(150));
        assert_eq!(
            moving(&mut t),
            2,
            "{axis:?}: the covered page and the entering page each state a transform moving: {:?}",
            stated_motions(&mut t)
        );
        t.pump_for(ms(150));
        t.settle();
        assert_eq!(
            moving(&mut t),
            0,
            "{axis:?}: the run's end rests every transform: {:?}",
            stated_motions(&mut t)
        );
        t.finish();
    }
}
