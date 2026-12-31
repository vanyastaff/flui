//! `OpenContainer`: the container transform, read from the committed scene on
//! virtual time.
//!
//! A home page holds a closed container (200 x 100 at 40, 100) above a marker,
//! inside a scroll view, under a `MaterialApp`. Each row taps the container
//! and reads where the open page's rect lands (the page is a coloured box that
//! the morph scales to the surface width, so its painted left, top and scale are
//! the surface's), what the surface paints, and what is announced or hit.

use crate::common;
use crate::page_transitions::{EPS, PX, close, ms, sample_of};

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use flui_material::{CloseAction, ContainerTransition, MaterialApp, OpenAction, OpenContainer};
use flui_protocol::geometry::LogicalPoint;
use flui_sdk::animation::{Curve, MotionOverride, curves};
use flui_sdk::geometry::{EdgeInsets, Point, RRect, Radius};
use flui_sdk::painting::styling::{BorderRadius, Color};
use flui_sdk::painting::{Alignment, DrawOp};
use flui_sdk::rendering::objects::{CrossAxisAlignment, MainAxisSize};
use flui_sdk::view::navigation::{RouteParseError, RoutePath};
use flui_sdk::view::prelude::*;
use flui_sdk::widgets::{
    ActionOutcome, ColoredBox, Column, Padding, PageHandle, Routable, Router, ScrollController,
    ScrollView, Semantics, SingleChildScrollView, SizedBox, Transform,
};
use flui_testing::a11y::{Action, ActionRequest, TreeId};
use flui_testing::scenario::gesture::tap_at;
use flui_testing::scenario::{TestWindow, Tester, WindowSpec, find, matcher};

const WIDTH: f64 = 400.0;
const HEIGHT: f64 = 800.0;
/// Where the closed container sits and how big it is.
const CLOSED_LEFT: f64 = 40.0;
const CLOSED_TOP: f64 = 100.0;
const CLOSED_WIDTH: f64 = 200.0;
const CLOSED_HEIGHT: f64 = 100.0;
/// The closed content, the open page and the marker below the container.
const CLOSED_CONTENT: Color = Color::rgb(10, 100, 200);
const PAGE: Color = Color::rgb(201, 33, 77);
const MARKER: Color = Color::rgb(30, 140, 60);
/// The two surface colours; nothing else paints them.
const CLOSED_SURFACE: Color = Color::rgb(250, 240, 200);
const OPEN_SURFACE: Color = Color::rgb(200, 250, 240);
const CLOSED_ELEVATION: f64 = 8.0;
const CLOSED_RADIUS: f64 = 12.0;
/// What a closed container announces, and what the open page announces.
const CLOSED_LABEL: &str = "Open details";
const PAGE_LABEL: &str = "Details page";

/// What `on_closed` received for one closing.
type Closed = Option<i32>;

struct Rig {
    home: Rc<RefCell<Option<PageHandle>>>,
    /// Space above the app, from [`Setup::inset`].
    inset: f64,
    /// The app's scale, from [`Setup::scale`].
    scale: f64,
    app: Tester,
    scroll: ScrollController,
    results: Rc<RefCell<Vec<Closed>>>,
    close: Rc<RefCell<Option<CloseAction<i32>>>>,
    open: Rc<RefCell<Option<OpenAction>>>,
}

/// How a rig's app is put together.
#[derive(Clone, Copy)]
struct Setup {
    transition: ContainerTransition,
    tappable: bool,
    /// Space above the app, so the navigator does not sit at the window's
    /// origin.
    inset: f64,
    /// Mount the home page under a `Router` (a `WidgetsApp`) instead of a
    /// `MaterialApp` navigator.
    router: bool,
    /// The morph's duration, when not the default.
    duration: Option<Duration>,
    /// A uniform scale on the whole app, about the window's top left.
    scale: f64,
    /// The morph's curve, when not the default.
    curve: Option<fn(f64) -> f64>,
}

impl Setup {
    fn new(transition: ContainerTransition) -> Self {
        Self {
            transition,
            tappable: true,
            inset: 0.0,
            router: false,
            duration: None,
            scale: 1.0,
            curve: None,
        }
    }
}

/// The one location of the `Router` rig.
#[derive(Debug, Clone, PartialEq)]
struct HomeLocation;

impl Routable for HomeLocation {
    fn to_path(&self) -> RoutePath {
        RoutePath::root()
    }

    fn from_path(path: &RoutePath) -> Result<Self, RouteParseError> {
        if path.segments().next().is_none() {
            Ok(Self)
        } else {
            Err(RouteParseError::NoMatch { path: path.clone() })
        }
    }
}

/// A curve given as a plain function.
#[derive(Clone, Copy)]
struct FnCurve(fn(f64) -> f64);

impl Curve for FnCurve {
    fn transform(&self, t: f64) -> f64 {
        (self.0)(t)
    }
}

fn rig(transition: ContainerTransition) -> Rig {
    rig_with(Setup::new(transition))
}

fn rig_with(setup: Setup) -> Rig {
    let Setup {
        transition,
        tappable,
        inset,
        router,
        duration,
        scale,
        curve,
    } = setup;
    let scroll = ScrollController::new();
    let results = Rc::new(RefCell::new(Vec::new()));
    let close_slot = Rc::new(RefCell::new(None));
    let open_slot = Rc::new(RefCell::new(None));
    let home_slot = Rc::new(RefCell::new(None));

    let container = OpenContainer::<i32>::new(
        {
            let open_slot = Rc::clone(&open_slot);
            let home_slot = Rc::clone(&home_slot);
            move |ctx, open| {
                *open_slot.borrow_mut() = Some(open.clone());
                // The morph builds the closed content again, on the open
                // page: the home page is the route it first built on.
                let mut home = home_slot.borrow_mut();
                if home.is_none() {
                    *home = PageHandle::of(ctx);
                }
                ColoredBox::new(CLOSED_CONTENT).child(SizedBox::expand())
            }
        },
        {
            let close_slot = Rc::clone(&close_slot);
            move |_ctx, close| {
                *close_slot.borrow_mut() = Some(close.clone());
                Semantics::new()
                    .container(true)
                    .label(PAGE_LABEL)
                    .child(ColoredBox::new(PAGE).child(SizedBox::expand()))
            }
        },
    )
    .closed_color(CLOSED_SURFACE)
    .open_color(OPEN_SURFACE)
    .closed_elevation(CLOSED_ELEVATION)
    .open_elevation(0.0)
    .closed_radius(BorderRadius::all(Radius::circular(CLOSED_RADIUS)))
    .open_radius(BorderRadius::all(Radius::ZERO))
    .transition(transition)
    .semantic_label(CLOSED_LABEL)
    .tappable(tappable)
    .on_closed({
        let results = Rc::clone(&results);
        move |value| results.borrow_mut().push(value)
    });

    let container = match duration {
        Some(duration) => container.duration(duration),
        None => container,
    };
    let container = match curve {
        Some(curve) => container.curve(FnCurve(curve)),
        None => container,
    };

    let home = SingleChildScrollView::new()
        .controller(scroll.clone())
        .child(
            Column::new(vec![
                Padding::new(EdgeInsets::new(CLOSED_TOP, 0.0, 0.0, CLOSED_LEFT))
                    .child(SizedBox::new(CLOSED_WIDTH, CLOSED_HEIGHT).child(container))
                    .into_view()
                    .boxed(),
                ColoredBox::new(MARKER)
                    .child(SizedBox::new(WIDTH, 50.0))
                    .into_view()
                    .boxed(),
                SizedBox::new(WIDTH, 2000.0).into_view().boxed(),
            ])
            .main_axis_size(MainAxisSize::Min)
            .cross_axis_alignment(CrossAxisAlignment::Start),
        );

    let home: BoxedView = home.into_view().boxed();
    let app: BoxedView = if router {
        let router = Router::from_location("/", move |_route: &HomeLocation, _ctx| home.clone())
            .expect("the root location parses");
        MaterialApp::router(router).into_view().boxed()
    } else {
        // The home page stays mounted under the open page, so its scroll
        // position and its containers survive.
        MaterialApp::new(home).into_view().boxed()
    };
    let app = Tester::mount_in(
        Transform::scale(scale, scale)
            .alignment(Alignment::TOP_LEFT)
            .child(Padding::new(EdgeInsets::new(inset, 0.0, 0.0, 0.0)).child(app)),
        TestWindow::new(WindowSpec::new(WIDTH as u32, HEIGHT as u32)),
    );
    Rig {
        home: home_slot,
        inset,
        scale,
        app,
        scroll,
        results,
        close: close_slot,
        open: open_slot,
    }
}

impl Rig {
    /// Tap the closed container: the frame that delivers the lift anchors the route.s clock.
    fn open(&mut self) {
        let (x, y) = (
            self.scale * (CLOSED_LEFT + CLOSED_WIDTH / 2.0),
            self.scale * (self.inset + CLOSED_TOP + CLOSED_HEIGHT / 2.0),
        );
        self.app.perform(&tap_at(LogicalPoint::new(x, y)));
    }

    /// Run the entrance to its end.
    fn settle(&mut self) {
        self.app.pump_for(ms(300));
        self.app.pump();
    }

    /// Run the exit to its end, then the frames the route's removal and the
    /// delivery of its result take.
    fn finish_exit(&mut self) {
        self.app.pump_for(ms(300));
        for _ in 0..3 {
            self.app.pump();
        }
    }

    /// Close the page with no value and anchor the exit's clock.
    fn dismiss(&mut self) {
        let close = self.close.borrow().clone().expect("the page was built");
        assert!(close.close(), "the page is the current route");
        self.app.pump();
    }

    /// How many routes are up: the home page alone, or the open page over it.
    fn routes(&self) -> usize {
        let home_is_current = self
            .home
            .borrow()
            .as_ref()
            .expect("the closed content is on its page")
            .is_current();
        if home_is_current { 1 } else { 2 }
    }
}

fn assert_page_settled(rig: &mut Rig) {
    let page = sample_of(&mut rig.app, PAGE).expect("the page is painted");
    close(page.left, 0.0, PX, "settled left");
    close(page.top, 0.0, PX, "settled top");
    close(page.scale, 1.0, EPS, "settled scale");
    close(page.alpha, 1.0, EPS, "settled alpha");
    assert!(
        !rig.app.freeze_at(Duration::ZERO).ticking(),
        "the transition has finished"
    );
}

/// The closed content is back where it was, fully opaque, and the page is gone.
fn assert_closed_again(rig: &mut Rig) {
    let content = sample_of(&mut rig.app, CLOSED_CONTENT).expect("the closed content is painted");
    close(content.left, CLOSED_LEFT, PX, "closed left");
    close(content.top, CLOSED_TOP, PX, "closed top");
    close(content.alpha, 1.0, EPS, "closed alpha");
    assert!(sample_of(&mut rig.app, PAGE).is_none(), "the page is gone");
}

/// The outline the morph's surface paints in `color`, in its own coordinates.
fn surface_outline(app: &mut Tester, color: Color) -> Option<RRect> {
    app.frame()
        .draw_list()
        .into_iter()
        .find_map(|command| match &command.op {
            DrawOp::RRect { rrect, paint } if paint.color == color => {
                Some(*command.payload(*rrect))
            }
            _ => None,
        })
}

/// The elevation of the first shadow in the scene.
fn shadow_elevation(app: &mut Tester) -> Option<f64> {
    app.frame()
        .draw_list()
        .into_iter()
        .find_map(|command| match command.op {
            DrawOp::Shadow { elevation, .. } => Some(elevation),
            _ => None,
        })
}

fn eased(raw: f64) -> f64 {
    curves::FAST_OUT_SLOW_IN.transform(raw)
}

/// Half time: the page's rect is strictly between the closed rect and the
/// navigator's, the surface has morphed its colour, elevation and corners by
/// the same progress, and the closed container still holds its place, so what
/// sits below it does not move.
fn half_time_rect_is_between_and_the_placeholder_keeps_size() {
    let mut rig = rig(ContainerTransition::Fade);
    let marker = sample_of(&mut rig.app, MARKER).expect("the marker is painted");
    close(marker.top, CLOSED_TOP + CLOSED_HEIGHT, PX, "marker below");

    rig.open();
    rig.app.pump_for(ms(150));
    let t = eased(0.5);
    assert!(0.3 < t && t < 0.9, "the curve is not linear here: {t}");

    let page = sample_of(&mut rig.app, PAGE).expect("the page is painted mid-flight");
    assert!(
        0.0 < page.left && page.left < CLOSED_LEFT,
        "left is between: {}",
        page.left
    );
    assert!(
        0.0 < page.top && page.top < CLOSED_TOP,
        "top is between: {}",
        page.top
    );
    let closed_scale = CLOSED_WIDTH / WIDTH;
    assert!(
        closed_scale < page.scale && page.scale < 1.0,
        "width is between: {}",
        page.scale
    );
    close(
        page.left,
        CLOSED_LEFT * (1.0 - t),
        PX,
        "left follows the curve",
    );
    close(
        page.top,
        CLOSED_TOP * (1.0 - t),
        PX,
        "top follows the curve",
    );
    close(
        page.scale,
        closed_scale + (1.0 - closed_scale) * t,
        EPS,
        "width follows the curve",
    );

    let marker = sample_of(&mut rig.app, MARKER).expect("the marker is painted");
    close(
        marker.top,
        CLOSED_TOP + CLOSED_HEIGHT,
        PX,
        "the placeholder keeps the closed size, so the marker stays",
    );
    close(marker.left, 0.0, PX, "the marker's left");

    let color = Color::lerp(CLOSED_SURFACE, OPEN_SURFACE, t);
    let outline =
        surface_outline(&mut rig.app, color).expect("the surface paints its morphed colour");
    assert!(
        surface_outline(&mut rig.app, CLOSED_SURFACE).is_none(),
        "the closed surface is not drawn beside the morph"
    );
    let elevation = shadow_elevation(&mut rig.app).expect("the surface casts a shadow");
    close(
        elevation,
        CLOSED_ELEVATION * (1.0 - t),
        EPS,
        "elevation follows the curve",
    );
    let corner = Point::new(0.3, 0.3);
    assert!(
        !outline.contains(corner),
        "the corners are still rounded at half time: radius {}",
        CLOSED_RADIUS * (1.0 - t)
    );
    let bounds = outline.rect;
    assert!(
        bounds.width() > CLOSED_WIDTH && bounds.width() < WIDTH,
        "the surface is between the closed and the open width: {}",
        bounds.width()
    );

    rig.app.pump_for(ms(150));
    rig.app.pump();
    assert_page_settled(&mut rig);
    rig.app.finish();
}

/// The fade schedules: the closed copy and the open page trade places on the
/// eased progress, with the dissolve overlapping and the fade through not.
fn the_transitions_fade_content_on_their_own_schedules() {
    for (transition, closed_end, open_start) in [
        (ContainerTransition::Fade, 0.4, 0.2),
        (ContainerTransition::FadeThrough, 0.3, 0.3),
    ] {
        let mut rig = rig(transition);
        rig.open();
        rig.app.pump_for(ms(30));
        let early = eased(0.1);
        let closed = sample_of(&mut rig.app, CLOSED_CONTENT).expect("the closed copy is painted");
        close(
            closed.alpha,
            1.0 - early / closed_end,
            EPS,
            &format!("{transition:?}: the closed copy fades out"),
        );
        assert!(
            early < open_start,
            "the open page has not started at 10 %: {early}"
        );

        rig.app.pump_for(ms(120));
        let late = eased(0.5);
        let page = sample_of(&mut rig.app, PAGE).expect("the page is painted");
        close(
            page.alpha,
            (late - open_start) / (1.0 - open_start),
            EPS,
            &format!("{transition:?}: the open page fades in"),
        );
        assert!(
            sample_of(&mut rig.app, CLOSED_CONTENT).is_none(),
            "{transition:?}: the closed copy is gone by half time"
        );
        rig.app.finish();
    }
}

/// Closing with a value resolves `on_closed` with it, closing with none
/// resolves to `None`, and the source comes back each time.
fn pop_with_a_result_resolves_on_closed() {
    let mut rig = rig(ContainerTransition::Fade);
    rig.open();
    rig.settle();
    assert_page_settled(&mut rig);

    let close_action = rig.close.borrow().clone().expect("the page was built");
    assert!(close_action.close_with(7));
    rig.app.pump();
    // The route has resolved its result, but the exit morph is still on
    // screen: the result waits until the source is back.
    rig.app.pump_for(ms(150));
    assert!(
        sample_of(&mut rig.app, CLOSED_CONTENT).is_some(),
        "the exit is still running"
    );
    assert!(
        rig.results.borrow().is_empty(),
        "no result under the closing transform"
    );
    rig.app.pump_for(ms(150));
    rig.finish_exit();
    assert_eq!(*rig.results.borrow(), vec![Some(7)], "the result arrives");
    assert_closed_again(&mut rig);
    assert_eq!(rig.routes(), 1, "the page left the navigator");

    rig.open();
    rig.settle();
    rig.dismiss();
    rig.finish_exit();
    assert_eq!(*rig.results.borrow(), vec![Some(7), None]);
    assert_closed_again(&mut rig);
    rig.app.finish();
}

/// The exit runs the same curve flipped: halfway back the rect is near the
/// closed rect, where the entrance was near the open one.
fn the_exit_runs_the_curve_flipped() {
    let mut rig = rig(ContainerTransition::Fade);
    rig.open();
    rig.settle();
    rig.dismiss();
    rig.app.pump_for(ms(150));
    let t = 1.0 - eased(0.5);
    let page = sample_of(&mut rig.app, PAGE).expect("the page is painted on the way back");
    close(
        page.left,
        CLOSED_LEFT * (1.0 - t),
        PX,
        "left on the way back",
    );
    close(page.top, CLOSED_TOP * (1.0 - t), PX, "top on the way back");
    assert!(
        page.left > CLOSED_LEFT / 2.0,
        "more than halfway back at half time: {}",
        page.left
    );
    rig.app.finish();
}

/// Scrolling the source while the page covers it moves where the exit lands:
/// the reverse run ends at the new rect, not the one measured at the push.
fn scrolling_between_push_and_pop_moves_the_reverse_end() {
    let shift = 30.0;
    let mut rig = rig(ContainerTransition::Fade);
    rig.open();
    rig.settle();
    rig.scroll.jump_to(shift).expect("no build is running");
    rig.app.pump_for(ms(16));
    rig.dismiss();
    rig.app.pump_for(ms(285));

    // The page has faded out by now; the closed copy the morph draws marks the
    // surface's top.
    let t = 1.0 - eased(0.95);
    let copy =
        sample_of(&mut rig.app, CLOSED_CONTENT).expect("the closed copy is painted near the end");
    close(
        copy.top,
        (CLOSED_TOP - shift) * (1.0 - t),
        0.5,
        "the exit heads for the scrolled rect",
    );
    assert!(
        copy.top < CLOSED_TOP - shift / 2.0,
        "not the rect measured at the push: {}",
        copy.top
    );

    rig.app.pump_for(ms(15));
    rig.app.pump();
    let content = sample_of(&mut rig.app, CLOSED_CONTENT).expect("the closed content is back");
    close(
        content.top,
        CLOSED_TOP - shift,
        PX,
        "it lands where it scrolled to",
    );
    rig.app.finish();
}

/// Under reduced motion both directions settle on their first frame.
fn reduced_motion_settles_on_the_first_frame() {
    let mut rig = rig(ContainerTransition::Fade);
    rig.app.platform().set_motion(MotionOverride::Reduce);
    rig.open();
    rig.app.pump();
    assert_page_settled(&mut rig);

    // The exit settles on its first frame too: the route has left by the next
    // one, with no time elapsed. (The tap's 100 ms pressed-state delay, paused
    // while the source was offstage, is a timer, not motion, so it keeps running.)
    rig.dismiss();
    rig.app.pump();
    assert_eq!(rig.routes(), 1, "the exit settled on its first frame");
    assert!(sample_of(&mut rig.app, PAGE).is_none(), "the page is gone");
    rig.finish_exit();
    assert_closed_again(&mut rig);
    assert_eq!(*rig.results.borrow(), vec![None]);
    rig.app.finish();
}

/// The closed container is one button; while the page flies neither the frozen
/// source nor the morph's closed copy is announced, and assistive technology
/// opens the page with a click.
fn the_closed_container_is_a_button_and_one_surface_is_announced() {
    let mut rig = rig(ContainerTransition::Fade);
    rig.app.pump();

    let tree = rig.app.platform().accessibility_tree();
    let buttons = tree.find_all_by_label(CLOSED_LABEL);
    assert_eq!(buttons.len(), 1, "{}", tree.describe());
    assert_eq!(buttons[0].role(), flui_testing::a11y::Role::Button);
    assert!(buttons[0].supports_action(Action::Click));
    let id = buttons[0].id();
    // The second is asked for before a frame shows what the first did.
    for expected in [ActionOutcome::Performed, ActionOutcome::NotPerformed] {
        let did = rig.app.platform().accessibility_action(ActionRequest {
            action: Action::Click,
            target_tree: TreeId::ROOT,
            target_node: id,
            data: None,
        });
        assert_eq!(did.expect("the button accepts a click"), expected);
    }
    rig.app.pump();
    rig.app.pump_for(ms(150));
    assert_eq!(rig.routes(), 2, "the click opened the page");

    let tree = rig.app.platform().accessibility_tree();
    assert!(
        tree.find_all_by_label(CLOSED_LABEL).is_empty(),
        "neither the frozen source nor the closed copy is announced: {}",
        tree.describe()
    );
    assert_eq!(
        tree.find_all_by_label(PAGE_LABEL).len(),
        1,
        "the page is: {}",
        tree.describe()
    );

    rig.app.pump_for(ms(150));
    rig.app.pump();
    rig.dismiss();
    rig.finish_exit();
    let tree = rig.app.platform().accessibility_tree();
    assert_eq!(
        tree.find_all_by_label(CLOSED_LABEL).len(),
        1,
        "the button is back: {}",
        tree.describe()
    );
    rig.app.finish();
}

/// With the navigator below the window's origin, the frame the page is pushed
/// shows the closed content exactly where it sat, never shifted by the
/// navigator's offset, and the morph then runs from that rect.
fn the_first_frame_keeps_the_source_in_place_under_an_offset_navigator() {
    let inset = 60.0;
    let mut rig = rig_with(Setup {
        inset,
        ..Setup::new(ContainerTransition::Fade)
    });
    let content = sample_of(&mut rig.app, CLOSED_CONTENT).expect("the closed content is painted");
    close(
        content.top,
        inset + CLOSED_TOP,
        PX,
        "closed top before the tap",
    );

    rig.open();
    let content = sample_of(&mut rig.app, CLOSED_CONTENT).expect("the closed content is painted");
    close(
        content.top,
        inset + CLOSED_TOP,
        PX,
        "the push frame shows the closed content in place",
    );
    close(content.left, CLOSED_LEFT, PX, "and at its left");

    rig.app.pump_for(ms(150));
    let t = eased(0.5);
    let page = sample_of(&mut rig.app, PAGE).expect("the page is painted mid-flight");
    close(
        page.top,
        inset + CLOSED_TOP * (1.0 - t),
        PX,
        "the morph runs from the source's rect inside the navigator",
    );
    rig.app.finish();
}

/// Under a scale above the navigator, the morph runs from where the source
/// appears: the scale is applied once, not to the source's on-screen rect a
/// second time.
fn a_scaled_navigator_morphs_from_the_source_as_it_appears() {
    let scale = 0.5;
    let mut rig = rig_with(Setup {
        scale,
        ..Setup::new(ContainerTransition::Fade)
    });
    let content = sample_of(&mut rig.app, CLOSED_CONTENT).expect("the closed content is painted");
    close(
        content.left,
        scale * CLOSED_LEFT,
        PX,
        "closed left on screen",
    );
    close(content.top, scale * CLOSED_TOP, PX, "closed top on screen");

    rig.open();
    rig.app.pump_for(ms(150));
    let t = eased(0.5);
    let page = sample_of(&mut rig.app, PAGE).expect("the page is painted mid-flight");
    close(
        page.left,
        scale * CLOSED_LEFT * (1.0 - t),
        PX,
        "left from the source as it appears",
    );
    close(
        page.top,
        scale * CLOSED_TOP * (1.0 - t),
        PX,
        "top from the source as it appears",
    );
    let closed_scale = CLOSED_WIDTH / WIDTH;
    close(
        page.scale,
        scale * (closed_scale + (1.0 - closed_scale) * t),
        EPS,
        "width from the source as it appears",
    );
    rig.app.finish();
}

/// A custom curve may return any finite value. One that spikes to the edge of
/// `f64` mid-run must not carry the surface to infinity: it is drawn at the
/// bounded overshoot, with finite geometry.
fn a_spiking_curve_keeps_the_geometry_finite() {
    fn spike(t: f64) -> f64 {
        if t > 0.0 && t < 1.0 { 1e308 } else { t }
    }
    let mut rig = rig_with(Setup {
        curve: Some(spike),
        ..Setup::new(ContainerTransition::Fade)
    });
    rig.open();
    rig.app.pump_for(ms(150));
    let page = sample_of(&mut rig.app, PAGE).expect("the page is painted at the bounded overshoot");
    for (value, what) in [
        (page.left, "left"),
        (page.top, "top"),
        (page.scale, "scale"),
    ] {
        assert!(value.is_finite(), "{what} is finite: {value}");
    }
    assert!(page.scale > 1.0, "drawn past the open rect: {}", page.scale);

    rig.app.pump_for(ms(150));
    rig.app.pump();
    assert_page_settled(&mut rig);
    rig.app.finish();
}

/// A zero duration settles the route before the morph mounts, so no animation
/// tick ever measures its frame: the page must still appear, and be the thing a
/// tap reaches, instead of staying offstage over a frozen source.
fn a_zero_duration_opens_at_once() {
    let mut rig = rig_with(Setup {
        duration: Some(Duration::ZERO),
        ..Setup::new(ContainerTransition::Fade)
    });
    rig.open();
    rig.app.pump();
    rig.app.pump();
    assert_page_settled(&mut rig);
    assert!(
        sample_of(&mut rig.app, CLOSED_CONTENT).is_none(),
        "the source is frozen under the page"
    );

    rig.dismiss();
    rig.finish_exit();
    assert_closed_again(&mut rig);
    assert_eq!(*rig.results.borrow(), vec![None]);
    rig.app.finish();
}

/// Under a `Router`, the container opens its page as a popup over the
/// Router's page, morphs it, and delivers the result.
fn it_opens_under_a_router() {
    let mut rig = rig_with(Setup {
        router: true,
        ..Setup::new(ContainerTransition::Fade)
    });
    // The Router mounts its first page over a few frames.
    for _ in 0..10 {
        rig.app.pump_for(ms(50));
    }
    rig.open();
    assert_eq!(rig.routes(), 2, "the page was pushed");
    rig.app.pump_for(ms(150));
    let page = sample_of(&mut rig.app, PAGE).expect("the page is painted mid-flight");
    assert!(
        0.0 < page.top && page.top < CLOSED_TOP,
        "the page morphs: {}",
        page.top
    );

    rig.settle();
    let close_action = rig.close.borrow().clone().expect("the page was built");
    assert!(close_action.close_with(3));
    rig.app.pump();
    rig.finish_exit();
    assert_eq!(*rig.results.borrow(), vec![Some(3)]);
    assert_closed_again(&mut rig);
    rig.app.finish();
}

/// The closed container takes the keyboard focus, and Enter opens its page.
fn a_key_opens_the_closed_container() {
    let mut rig = rig(ContainerTransition::Fade);
    rig.app.press_keys(&["Tab"]);
    rig.app
        .expect(&find::button(CLOSED_LABEL), matcher::focused());
    rig.app.press_keys(&["Enter"]);
    rig.settle();
    assert_eq!(rig.routes(), 2, "Enter opened the page");
    rig.app.finish();
}

/// A container that is not tappable is announced by its label but is no
/// button: it offers no click, and a tap does not open the page. Its closed
/// content still opens it through the `OpenAction` it was handed.
fn an_untappable_container_is_no_button() {
    let mut rig = rig_with(Setup {
        tappable: false,
        ..Setup::new(ContainerTransition::Fade)
    });
    rig.app.pump();

    let tree = rig.app.platform().accessibility_tree();
    let nodes = tree.find_all_by_label(CLOSED_LABEL);
    assert_eq!(nodes.len(), 1, "{}", tree.describe());
    assert_ne!(nodes[0].role(), flui_testing::a11y::Role::Button);
    assert!(!nodes[0].supports_action(Action::Click));

    rig.open();
    rig.app.pump_for(ms(16));
    assert_eq!(rig.routes(), 1, "a tap does not open it");

    let action = rig.open.borrow().clone().expect("the closed content built");
    action.open();
    rig.app.pump();
    assert_eq!(rig.routes(), 2, "its OpenAction does");
    rig.app.finish();
}

/// While the page is open the source cannot open a second one, whether the
/// request comes from a tap on the flying surface or from a call that still
/// reaches the hidden source's action.
fn the_page_opens_once() {
    let mut rig = rig(ContainerTransition::Fade);
    let action = rig.open.borrow().clone().expect("the closed content built");
    rig.open();
    rig.app.pump_for(ms(150));
    assert_eq!(rig.routes(), 2);

    action.open();
    action.open();
    rig.app.perform(&tap_at(LogicalPoint::new(150.0, 160.0)));
    rig.app.pump_for(ms(16));
    assert_eq!(rig.routes(), 2, "no second page opened");

    rig.app.pump_for(ms(300));
    rig.app.pump();
    rig.dismiss();
    rig.finish_exit();
    action.open();
    rig.app.pump();
    assert_eq!(rig.routes(), 2, "the page opens again once it has closed");
    rig.app.finish();
}

/// Every `OpenContainer` row.
///
/// Red-check: name a node around the button, not the button.
/// ```diff
/// src/open_container.rs
/// -        let mut semantics = Semantics::new().container(!view.tappable);
/// +        let mut semantics = Semantics::new().container(true);
/// ```
pub fn open_container_morph_by_scenario() {
    common::run_cases(&[
        (
            "half time",
            half_time_rect_is_between_and_the_placeholder_keeps_size,
        ),
        (
            "fade schedules",
            the_transitions_fade_content_on_their_own_schedules,
        ),
        ("pop result", pop_with_a_result_resolves_on_closed),
        ("flipped exit", the_exit_runs_the_curve_flipped),
        (
            "reverse re-measure",
            scrolling_between_push_and_pop_moves_the_reverse_end,
        ),
        ("reduced motion", reduced_motion_settles_on_the_first_frame),
        (
            "semantics",
            the_closed_container_is_a_button_and_one_surface_is_announced,
        ),
        ("opens once", the_page_opens_once),
        ("key", a_key_opens_the_closed_container),
        ("untappable", an_untappable_container_is_no_button),
        (
            "offset navigator",
            the_first_frame_keeps_the_source_in_place_under_an_offset_navigator,
        ),
        ("router", it_opens_under_a_router),
        ("zero duration", a_zero_duration_opens_at_once),
        (
            "scaled navigator",
            a_scaled_navigator_morphs_from_the_source_as_it_appears,
        ),
        ("spiking curve", a_spiking_curve_keeps_the_geometry_finite),
    ]);
}

/// The open page is a popup under the hood, but asks nothing: a tap that falls
/// through an empty part of it is not refused with the system's alert.
#[test]
fn a_tap_on_an_empty_part_of_the_open_page_is_silent() {
    use flui_platform::Unsupported;
    use flui_platform::capability::ProviderContext;
    use flui_platform::sound::{SoundCapability, SystemSounds};
    use flui_platform::testing::RecordedSounds;
    use flui_protocol::geometry::LogicalPoint;
    use flui_sdk::widgets::{Center, Text};
    use flui_testing::scenario::gesture::tap_at;
    use flui_testing::scenario::{TestWindow, Tester, WindowSpec, find, matcher};

    let container = OpenContainer::<i32>::new(
        |_ctx, _open| Text::new("Closed"),
        |_ctx, _close| Center::new().child(Text::new("Details")),
    );
    let sounds = RecordedSounds::default();
    let system = sounds.clone();
    let mut t = Tester::mount_in(
        MaterialApp::new(Center::new().child(container)),
        TestWindow::new(WindowSpec::new(400, 400)).capability::<SoundCapability>(
            move |_: &ProviderContext<'_>| Ok::<_, Unsupported>(SystemSounds::new(system.clone())),
        ),
    );
    t.tap(&find::button("Closed"));
    t.wait_settled();
    t.expect(&find::text("Details"), matcher::exists());
    t.perform(&tap_at(LogicalPoint::new(10.0, 390.0)));
    t.expect(&find::text("Details"), matcher::exists());
    assert_eq!(sounds.take_played(), []);
    t.finish();
}
