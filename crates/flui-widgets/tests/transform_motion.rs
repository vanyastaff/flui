//! The motion a transform states (ADR-0425 §2), read through `Tester::frame`: each driver
//! states `Moving` while its run or gesture holds the transform and comes to rest with it, and
//! the framework's owners dispose a source in the unmount that takes its readers away.

use std::rc::Rc;
use std::time::Duration;

use flui_animation::{Animation, AnimationController, DrivenController, curves};
use flui_foundation::geometry::{EdgeInsets, Matrix4, Size};
use flui_objects::{
    RenderAnimatedMatrix, RenderAnimatedTransform, RenderContainer, RenderTransform, Scaling,
    Shifting, Sliding, Turning,
};
use flui_painting::styling::Color;
use flui_rendering::RenderObject;
use flui_rendering::layout::Mounted;
use flui_rendering::protocol::BoxProtocol;
use flui_rendering::traits::TransformMotion;
use flui_testing::scenario::{HeldPointer, Tester};
use flui_view::environment::AnimationRegistryScope;
use flui_view::navigation::RouteParseError;
use flui_view::prelude::{BuildContext, LifecycleContext, StatefulView};
use flui_view::{BoxedView, IntoView, ViewExt, ViewState};
use flui_widgets::prelude::{Routable, RoutePath};
use flui_widgets::{
    AnimatedContainer, AnimatedScale, ColoredBox, InteractiveViewer, MotionBuilder, Router,
    RouterHandle, Row, ScaleTransition, Semantics, SizedBox, TransformationController,
};

use crate::common::viewer_alternatives;
use crate::nested_scroll::{Device, at, framed, line, seq, show};

/// The size each transform's `paint_effects` is asked at: the motion a node states does not
/// depend on it.
const ASKED_AT: Size = Size::new(300.0, 300.0);
const FRAME: Duration = Duration::from_millis(20);
const RUN: Duration = Duration::from_millis(100);
/// The viewer's square.
const PAGE: f64 = 300.0;

/// The motion each transform of the last frame states with its layer, one type of render object
/// after another. A transform painted as an offset states none.
pub(crate) fn stated_motions(t: &mut Tester) -> Vec<TransformMotion> {
    fn of<R: RenderObject<BoxProtocol>>(t: &mut Tester) -> Vec<TransformMotion> {
        t.frame()
            .read_all::<R, Option<TransformMotion>>(|node| {
                let effects = RenderObject::<BoxProtocol>::paint_effects(node, ASKED_AT)?;
                // A stated track moves until the raster side reports it settled.
                match effects.track {
                    Some(_) => Some(TransformMotion::Moving),
                    None => effects.transform.map(|transform| transform.motion()),
                }
            })
            .into_iter()
            .filter_map(|(_, motion)| motion)
            .collect()
    }
    [
        of::<Mounted<RenderTransform>>(t),
        of::<Mounted<RenderContainer>>(t),
        of::<Mounted<RenderAnimatedMatrix>>(t),
        of::<Mounted<RenderAnimatedTransform<Sliding>>>(t),
        of::<Mounted<RenderAnimatedTransform<Scaling>>>(t),
        of::<Mounted<RenderAnimatedTransform<Turning>>>(t),
        of::<Mounted<RenderAnimatedTransform<Shifting>>>(t),
    ]
    .concat()
}

/// A linear container translated by `dx`, run over [`RUN`].
fn slid(dx: f64) -> AnimatedContainer {
    AnimatedContainer::new()
        .child(SizedBox::new(10.0, 10.0))
        .transform(Matrix4::translation(dx, 0.0, 0.0))
        .color(Color::BLACK)
        .duration(RUN)
        .curve(curves::LINEAR)
}

/// A named viewer over a square whose margin lets the square pan.
fn viewer(controller: &TransformationController) -> Semantics {
    Semantics::new().label("Scene").child(
        InteractiveViewer::new(
            viewer_alternatives(),
            ColoredBox::new(Color::rgb(20, 40, 60)),
        )
        .controller(controller.clone())
        .double_tap_zoom(false)
        .boundary_margin(EdgeInsets::all(200.0)),
    )
}

/// A transform states `Moving` while its run or gesture holds it and comes to rest
/// with it: `AnimatedContainer`'s run, the interactive viewer's contact released at no speed
/// and its fling, and the reorderable list's lift. A translation at rest is an offset and
/// states no motion.
#[test]
pub(crate) fn a_rebuilt_transform_comes_to_rest_with_its_run() {
    // AnimatedContainer: the run states the transform it animates.
    let mut t = Tester::mount(framed(200.0, 200.0, slid(0.0)));
    t.replace_root(framed(200.0, 200.0, slid(40.0)));
    t.pump_for(FRAME);
    t.pump_for(FRAME);
    assert!(
        stated_motions(&mut t).contains(&TransformMotion::Moving),
        "the container's run states its translation moving: {:?}",
        stated_motions(&mut t)
    );
    t.pump_for(RUN);
    t.settle();
    assert_eq!(
        stated_motions(&mut t),
        [],
        "the translation the run ends on is at rest, an offset"
    );
    t.finish();

    // The viewer: a held contact states the pan, and a release at no speed rests it.
    let controller = TransformationController::new();
    let mut t = show(PAGE, PAGE, viewer(&controller));
    let finger = HeldPointer::touch();
    finger.press(&mut t, seq::point(at(250.0, 150.0)));
    for point in line(at(250.0, 150.0), at(150.0, 150.0), 10)
        .into_iter()
        .skip(1)
    {
        finger.move_to(&mut t, seq::point(point));
    }
    assert!(
        stated_motions(&mut t).contains(&TransformMotion::Moving),
        "the held contact states the pan moving: {:?}",
        stated_motions(&mut t)
    );
    t.pump_for(Duration::from_millis(300));
    let held = controller.value();
    finger.release(&mut t);
    t.pump();
    assert_eq!(
        controller.value(),
        held,
        "a release at no speed writes nothing"
    );
    assert_eq!(
        stated_motions(&mut t),
        [],
        "the release rests the pan, an offset"
    );
    t.settle();
    t.finish();

    // The viewer's fling: the run states the pan until it ends.
    let controller = TransformationController::new();
    let mut t = show(PAGE, PAGE, viewer(&controller));
    t.perform(&seq::fling(
        Device::Touch,
        at(250.0, 150.0),
        at(130.0, 150.0),
    ));
    t.pump_for(FRAME);
    let released = controller.value();
    assert!(
        stated_motions(&mut t).contains(&TransformMotion::Moving),
        "the fling states the pan moving: {:?}",
        stated_motions(&mut t)
    );
    t.settle();
    assert_ne!(controller.value(), released, "the fling coasted");
    assert_eq!(
        stated_motions(&mut t),
        [],
        "the end of the fling rests the pan, an offset"
    );
    t.finish();

    // The reorderable list's lift.
    let (lifting, lifted) = crate::reorderable::lift_motions();
    assert!(
        lifting.contains(&TransformMotion::Moving),
        "the lift states its scale moving: {lifting:?}"
    );
    assert!(
        !lifted.contains(&TransformMotion::Moving) && lifted.contains(&TransformMotion::AtRest),
        "the lifted scale is at rest: {lifted:?}"
    );
}

/// Two viewers of one controller show one place, so while a finger pans one of them both state
/// that it moves, and both rest when it lets go.
///
/// Red-check: count only the first of what moves a scene.
/// ```diff
/// src/scroll/scene_gestures/controller.rs
/// -        self.movers.get() > 0
/// +        self.movers.get() > 1
/// ```
///
/// Red-check: let go of a scene without a word to whoever draws it.
/// ```diff
/// src/scroll/scene_gestures/controller.rs
/// -        if movers == 0 || self.leads {
/// +        if self.leads {
/// ```
#[test]
pub(crate) fn two_viewers_of_one_controller_move_and_rest_together() {
    let controller = TransformationController::new();
    let half = |name: &str| SizedBox::new(PAGE, PAGE).child(viewer(&controller).label(name));
    let mut t = show(2.0 * PAGE, PAGE, Row::new((half("Left"), half("Right"))));
    let finger = HeldPointer::touch();
    finger.press(&mut t, seq::point(at(250.0, 150.0)));
    for x in [230.0, 200.0, 170.0, 150.0] {
        finger.move_to(&mut t, seq::point(at(x, 150.0)));
    }
    assert_eq!(
        stated_motions(&mut t),
        [TransformMotion::Moving, TransformMotion::Moving]
    );
    t.pump_for(Duration::from_millis(300));
    finger.release(&mut t);
    t.pump();
    assert_eq!(stated_motions(&mut t), [], "both translations are offsets");
    t.settle();
    t.finish();
}

/// A viewer that is given another controller under a finger moves that one from then on, and the
/// one it had rests, for whoever else shows it; a viewer that is taken away leaves its own at rest.
///
/// Red-check: let the hold stay with the controller it was taken on.
/// ```diff
/// src/scroll/scene_gestures/state.rs
/// -            if let Some(hold) = core.hold.take() {
/// +            if let Some(hold) = None::<super::controller::SceneMove<R::Place>> {
/// ```
#[test]
pub(crate) fn a_viewer_given_another_controller_leaves_the_first_at_rest() {
    // A scale is stated at rest too, where a translation is an offset then: the two controllers
    // are told apart.
    let (first, second) = (
        TransformationController::with_value(Matrix4::scaling(2.0, 2.0, 1.0)),
        TransformationController::new(),
    );
    let half =
        |controller: &TransformationController| SizedBox::new(PAGE, PAGE).child(viewer(controller));
    let page = |held: &TransformationController| {
        framed(2.0 * PAGE, PAGE, Row::new((half(held), half(&first))))
    };
    let mut t = Tester::mount(page(&first));
    let finger = HeldPointer::touch();
    finger.press(&mut t, seq::point(at(250.0, 150.0)));
    for x in [230.0, 200.0, 170.0, 150.0] {
        finger.move_to(&mut t, seq::point(at(x, 150.0)));
    }
    assert_eq!(
        stated_motions(&mut t),
        [TransformMotion::Moving, TransformMotion::Moving]
    );
    let left = first.value();

    t.replace_root(page(&second));
    finger.move_to(&mut t, seq::point(at(120.0, 150.0)));
    assert_eq!(first.value(), left);
    assert_ne!(second.value(), Matrix4::IDENTITY);
    assert_eq!(
        stated_motions(&mut t),
        [TransformMotion::Moving, TransformMotion::AtRest],
        "the second moves and the first is at rest"
    );

    // The viewer under the finger goes away; the other shows its controller.
    t.replace_root(framed(PAGE, PAGE, half(&second)));
    t.pump();
    assert_eq!(stated_motions(&mut t), []);
    finger.release(&mut t);
    t.settle();
    t.finish();
}

// ---------------------------------------------------------------------------
// Disposal
// ---------------------------------------------------------------------------

/// A state that owns a controller, runs it from its creation, and scales its square by it.
#[derive(Clone, flui_view::StatefulView)]
struct Spinner;

struct SpinnerState {
    owner: DrivenController,
}

impl StatefulView for Spinner {
    type State = SpinnerState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> SpinnerState {
        let owner = AnimationController::builder(Duration::from_secs(1))
            .build_on(AnimationRegistryScope::maybe_of(ctx).as_ref());
        owner
            .controller()
            .forward()
            .expect("a fresh controller forwards");
        SpinnerState { owner }
    }
}

impl ViewState<Spinner> for SpinnerState {
    fn build(&self, _view: &Spinner, _ctx: &dyn BuildContext) -> impl IntoView {
        let scale: Rc<dyn Animation<f64>> = Rc::new(self.owner.controller().clone());
        ScaleTransition::new(scale).child(SizedBox::new(40.0, 40.0))
    }
}

/// The two screens of the route owner's app.
#[derive(Clone, Debug, PartialEq)]
enum Screen {
    Home,
    Page,
}

impl Routable for Screen {
    fn to_path(&self) -> RoutePath {
        match self {
            Self::Home => RoutePath::root(),
            Self::Page => RoutePath::root().join("page"),
        }
    }

    fn from_path(path: &RoutePath) -> Result<Self, RouteParseError> {
        let segments: Vec<_> = path.segments().collect();
        match segments.as_slice() {
            [] => Ok(Self::Home),
            [page] if page == "page" => Ok(Self::Page),
            _ => Err(RouteParseError::NoMatch { path: path.clone() }),
        }
    }
}

/// A router whose pages scale in with their route's animation; `handle` receives the router
/// when the home page builds.
fn scaled_router(handle: &Rc<std::cell::RefCell<Option<RouterHandle<Screen>>>>) -> BoxedView {
    let handle = Rc::clone(handle);
    Router::new(Screen::Home, move |screen, ctx| match screen {
        Screen::Home => {
            *handle.borrow_mut() = Router::<Screen>::of(ctx).ok();
            SizedBox::shrink().into_view().boxed()
        }
        Screen::Page => ColoredBox::new(Color::rgb(201, 33, 77))
            .child(SizedBox::expand())
            .into_view()
            .boxed(),
    })
    .transitions(|_ctx, primary, _secondary, child| {
        ScaleTransition::new(Rc::clone(primary))
            .child(child)
            .into_view()
            .boxed()
    })
    .into_view()
    .boxed()
}

/// The framework's owners dispose a source in the unmount that detaches its readers: a
/// `State` with the transition below it, a route with its page, and an implicit animation
/// with its transition, each unmounted mid-run, leave no transform stating `Moving` and no
/// reader of the source.
#[test]
pub(crate) fn a_source_disposed_mid_run_leaves_no_moving_layer() {
    let empty = || framed(PAGE, PAGE, SizedBox::shrink());

    // A state with the transition below it.
    let mut t = Tester::mount(framed(PAGE, PAGE, Spinner));
    t.pump_for(FRAME);
    t.pump_for(FRAME);
    assert!(
        stated_motions(&mut t).contains(&TransformMotion::Moving),
        "state: the run states its scale moving"
    );
    t.replace_root(empty());
    t.pump_for(FRAME);
    assert_eq!(stated_motions(&mut t), [], "state: no moving layer is left");
    assert_eq!(
        t.frame()
            .render_all::<Mounted<RenderAnimatedTransform<Scaling>>>()
            .len(),
        0,
        "state: the reader left with its source"
    );
    t.finish();

    // A route with its page.
    let handle = Rc::new(std::cell::RefCell::new(None));
    let mut t = Tester::mount(framed(PAGE, PAGE, scaled_router(&handle)));
    handle
        .borrow()
        .clone()
        .expect("the home page built")
        .push(Screen::Page)
        .expect("the router is mounted");
    t.pump_for(FRAME);
    t.pump_for(FRAME);
    assert!(
        stated_motions(&mut t).contains(&TransformMotion::Moving),
        "route: the push states its page's scale moving"
    );
    t.replace_root(empty());
    t.pump_for(FRAME);
    assert_eq!(stated_motions(&mut t), [], "route: no moving layer is left");
    assert_eq!(
        t.frame()
            .render_all::<Mounted<RenderAnimatedTransform<Scaling>>>()
            .len(),
        0,
        "route: the readers left with their route"
    );
    t.finish();

    // An implicit animation with its transition.
    let scaled = |scale: f64| {
        framed(
            PAGE,
            PAGE,
            AnimatedScale::new(scale)
                .child(SizedBox::new(40.0, 40.0))
                .duration(Duration::from_secs(1)),
        )
    };
    let mut t = Tester::mount(scaled(1.0));
    t.replace_root(scaled(2.0));
    t.pump_for(FRAME);
    t.pump_for(FRAME);
    assert!(
        stated_motions(&mut t).contains(&TransformMotion::Moving),
        "implicit: the run states its scale moving"
    );
    t.replace_root(empty());
    t.pump_for(FRAME);
    assert_eq!(
        stated_motions(&mut t),
        [],
        "implicit: no moving layer is left"
    );
    assert_eq!(
        t.frame()
            .render_all::<Mounted<RenderAnimatedTransform<Scaling>>>()
            .len(),
        0,
        "implicit: the reader left with its source"
    );
    t.finish();
}
