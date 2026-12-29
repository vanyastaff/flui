//! `Scene3dView`: a tap on a mesh reports that mesh, a tap on the empty background reaches what
//! lies behind the view (ADR-0436 §2), and a tap on a button drawn on a mesh as its live surface
//! reaches the button (ADR-0438).

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use flui_foundation::ValueKey;
use flui_foundation::geometry::{Matrix4, Offset, Point, Rect, Size};
use flui_interaction::events::PointerEvent;
use flui_interaction::pointer::HitTestBehavior;
use flui_painting::paint::Image;
use flui_painting::scene3d::{
    AlphaMode, Camera3d, LayerSurface, Mesh3d, MeshInstance3d, MeshSurfaceId, PbrMaterial,
    PointLight3d, Scene3d, SceneHit,
};
use flui_painting::styling::Color;
use flui_protocol::geometry::LogicalPoint;
use flui_semantics::SemanticsRole;
use flui_testing::fixture::Constrain;
use flui_testing::scenario::gesture::{Gesture, Pointer};
use flui_testing::scenario::{Tester, find, matcher};
use flui_view::prelude::*;
use flui_widgets::{
    ColoredBox, GestureDetector, LayoutBuilder, Listener, Positioned, Scene3dView, Semantics,
    SizedBox, Stack,
};

/// A sphere to the left (instance 0) and a unit cube in the middle (instance 1), seen from four
/// units in front, lit by a point light: the corners of a square viewport show neither.
fn scene() -> Scene3d {
    Scene3d::new(Camera3d::perspective(
        [0.0, 0.0, 4.0],
        [0.0, 0.0, 0.0],
        std::f64::consts::FRAC_PI_4,
    ))
    .with_instance(MeshInstance3d::new(
        Mesh3d::uv_sphere(0.3, 16, 8),
        PbrMaterial::from_color(Color::RED, 0.4),
        Matrix4::translation(-1.2, 0.0, 0.0),
    ))
    .with_instance(MeshInstance3d::new(
        Mesh3d::cube(1.0),
        PbrMaterial::from_color(Color::BLUE, 0.5),
        Matrix4::rotation_y(0.4),
    ))
    .punctual_light(PointLight3d::new([2.0, 2.0, 3.0], [1.0, 1.0, 1.0], 20.0))
}

fn click(t: &mut Tester, x: f64, y: f64) {
    t.perform(
        &Gesture::new()
            .pointer(Pointer::mouse(LogicalPoint::new(x, y)).down().up())
            .build(),
    );
}

/// In a 400 × 400 window, a click on the middle reports the cube, instance 1, and does not reach
/// the detector behind the view; a click on the empty corner reports nothing and reaches it.
#[test]
fn a_tap_on_a_mesh_picks_it_and_a_tap_beside_it_reaches_behind() {
    let picks: Rc<RefCell<Vec<SceneHit>>> = Rc::new(RefCell::new(Vec::new()));
    let behind = Rc::new(Cell::new(0_u32));
    let picked = Rc::clone(&picks);
    let tapped = Rc::clone(&behind);
    let mut t = Tester::mount(
        Constrain::tight(Size::new(400.0, 400.0)).child(Stack::new((
            GestureDetector::new()
                .behavior(HitTestBehavior::Opaque)
                .on_tap(move |_ctx| tapped.set(tapped.get() + 1))
                .child(SizedBox::expand()),
            Scene3dView::new(scene()).on_pick(move |_ctx, hit| picked.borrow_mut().push(hit)),
        ))),
    );

    click(&mut t, 200.0, 200.0);
    {
        let picks = picks.borrow();
        assert_eq!(picks.len(), 1, "a click on the cube picks once: {picks:?}");
        assert_eq!(
            picks[0].instance_index, 1,
            "the middle of the view is the cube"
        );
    }
    assert_eq!(
        behind.get(),
        0,
        "the cube takes the tap from what lies behind"
    );

    click(&mut t, 8.0, 8.0);
    assert_eq!(picks.borrow().len(), 1, "the empty corner picks nothing");
    assert_eq!(
        behind.get(),
        1,
        "the empty corner reaches the detector behind the view"
    );
    t.finish();
}

/// A leaf on the left half of a quad that fills the window: a click on it picks it, and one on the
/// empty half, which shows what lies behind the view, reaches that.
#[test]
fn a_tap_through_the_hole_of_a_cut_out_reaches_what_shows_in_it() {
    let texels = (0..16).flat_map(|at| [40, 160, 40, if at % 4 < 2 { 255 } else { 0 }]);
    let leaf = PbrMaterial::default()
        .base_color_image(Image::from_rgba8(4, 4, texels.collect()))
        .alpha_mode(AlphaMode::Cutout { cutoff: 0.5 });
    let camera = Camera3d::orthographic([0.0, 0.0, 4.0], [0.0, 0.0, 0.0], 1.0);
    let quad = MeshInstance3d::new(Mesh3d::quad(2.0, 2.0), leaf, Matrix4::IDENTITY);
    let [picks, behind] = [(); 2].map(|()| Rc::new(Cell::new(0_u32)));
    let [picked, tapped] = [&picks, &behind].map(Rc::clone);
    let mut t = Tester::mount(
        Constrain::tight(Size::new(400.0, 400.0)).child(Stack::new((
            GestureDetector::new()
                .behavior(HitTestBehavior::Opaque)
                .on_tap(move |_ctx| tapped.set(tapped.get() + 1))
                .child(SizedBox::expand()),
            Scene3dView::new(Scene3d::new(camera).with_instance(quad))
                .on_pick(move |_ctx, _hit| picked.set(picked.get() + 1)),
        ))),
    );
    let mut counts_after = |x| {
        click(&mut t, x, 200.0);
        (picks.get(), behind.get())
    };
    assert_eq!(counts_after(100.0), (1, 0), "on the leaf");
    assert_eq!(counts_after(300.0), (1, 1), "through the hole");
    t.finish();
}

/// The surface child's size, and its button: an 80 × 40 detector at (20, 20), off the face's
/// centre so that a mapping that ignores the hit's UV misses it.
const SURFACE: Size = Size::new(200.0, 200.0);
const BUTTON_CENTRE: (f64, f64) = (60.0, 40.0);
const BUTTON_ORIGIN: (f64, f64) = (20.0, 20.0);

/// A white cube, turned so that its front face is not square to the window, seen from four units
/// in front: instance 0, whose base colour is the live surface.
fn surface_scene() -> Scene3d {
    Scene3d::new(Camera3d::perspective(
        [0.0, 0.0, 4.0],
        [0.0, 0.0, 0.0],
        std::f64::consts::FRAC_PI_4,
    ))
    .with_instance(MeshInstance3d::new(
        Mesh3d::cube(1.6),
        PbrMaterial::from_color(Color::WHITE, 0.5),
        Matrix4::rotation_y(0.3),
    ))
}

/// The window point whose ray lands on the cube's surface nearest `target`, searched on a
/// half-pixel grid with the scene's own raycast, and the surface point that ray lands on: the
/// test aims where the mesh shows the button without repeating the projection the view computes.
fn window_point_of(scene: &Scene3d, window: Size, target: (f64, f64)) -> ((f64, f64), Point) {
    let bound = scene
        .clone()
        .with_layer_surface(0, LayerSurface::new(MeshSurfaceId::mint(), SURFACE));
    let viewport = Rect::from_origin_size(Point::ZERO, window);
    let mut best: Option<((f64, f64), Point, f64)> = None;
    for row in 0..800_u32 {
        for column in 0..800_u32 {
            let (x, y) = (f64::from(column) * 0.5, f64::from(row) * 0.5);
            let Some(at) = bound
                .raycast(Point::new(x, y), viewport)
                .and_then(|hit| hit.surface_2d_point)
            else {
                continue;
            };
            let distance = (at.x - target.0).hypot(at.y - target.1);
            if best.is_none_or(|(_, _, nearest)| distance < nearest) {
                best = Some(((x, y), at, distance));
            }
        }
    }
    let (point, at, distance) = best.expect("the cube is in view");
    assert!(
        distance < 1.0,
        "the button's centre shows on the cube: {distance}"
    );
    (point, at)
}

/// A child laid on the cube's face as its surface takes a tap where the mesh shows its button:
/// the button fires once, sees the pointer at the point of the child the mesh shows there, and
/// the pick does not fire; a tap elsewhere on the cube picks it and leaves the button alone; a
/// tap on the empty background reaches neither (ADR-0438).
#[test]
fn a_tap_on_a_button_drawn_on_a_mesh_reaches_the_button() {
    let window = Size::new(400.0, 400.0);
    let presses = Rc::new(Cell::new(0_u32));
    let pressed_at: Rc<Cell<Option<Offset<f64>>>> = Rc::new(Cell::new(None));
    let picks: Rc<RefCell<Vec<SceneHit>>> = Rc::new(RefCell::new(Vec::new()));
    let pressed = Rc::clone(&presses);
    let down = Rc::clone(&pressed_at);
    let picked = Rc::clone(&picks);
    let mut t = Tester::mount(
        Constrain::tight(window).child(
            Scene3dView::new(surface_scene())
                .surface(
                    0,
                    SURFACE,
                    Stack::new((
                        ColoredBox::new(Color::rgb(30, 60, 120)).child(SizedBox::expand()),
                        Positioned::new(
                            GestureDetector::new()
                                .behavior(HitTestBehavior::Opaque)
                                .on_tap_down(move |_ctx, details| {
                                    down.set(Some(details.local_position));
                                })
                                .on_tap(move |_ctx| pressed.set(pressed.get() + 1))
                                .child(SizedBox::new(80.0, 40.0)),
                        )
                        .left(BUTTON_ORIGIN.0)
                        .top(BUTTON_ORIGIN.1),
                    )),
                )
                .on_pick(move |_ctx, hit| picked.borrow_mut().push(hit)),
        ),
    );

    let ((x, y), at) = window_point_of(&surface_scene(), window, BUTTON_CENTRE);
    click(&mut t, x, y);
    assert_eq!(presses.get(), 1, "the button drawn on the face fires once");
    let local = pressed_at.get().expect("the button saw the press");
    assert!(
        (local.dx - (at.x - BUTTON_ORIGIN.0)).abs() < 1e-3
            && (local.dy - (at.y - BUTTON_ORIGIN.1)).abs() < 1e-3,
        "the button sees the pointer where the mesh shows it: {local:?} for {at:?}"
    );
    assert!(
        picks.borrow().is_empty(),
        "the button takes the tap from the pick: {:?}",
        picks.borrow()
    );

    let ((x, y), at) = window_point_of(&surface_scene(), window, (150.0, 150.0));
    click(&mut t, x, y);
    assert_eq!(
        picks.borrow().len(),
        1,
        "a tap on the cube away from the button picks it"
    );
    let reported = picks.borrow()[0]
        .surface_2d_point
        .expect("a pick on the bound instance reports its surface point");
    assert!(
        (reported.x - at.x).abs() < 1e-3 && (reported.y - at.y).abs() < 1e-3,
        "the pick reports where the tap lands on the child: {reported:?} for {at:?}"
    );
    assert_eq!(presses.get(), 1, "the button does not fire for it");

    click(&mut t, 8.0, 8.0);
    assert_eq!(picks.borrow().len(), 1, "the background picks nothing");
    assert_eq!(presses.get(), 1, "the background reaches no button");
    t.finish();
}

/// A pointer dragged over a turned face is, at the end, where the mesh shows it on the child and
/// not as far as it went over the window (ADR-0438 §4).
#[test]
fn a_drag_over_a_turned_face_follows_the_pointer_on_the_child() {
    let window = Size::new(400.0, 400.0);
    let last: Rc<Cell<Option<Offset<f64>>>> = Rc::default();
    let moved = Rc::clone(&last);
    let child = Listener::new()
        .behavior(HitTestBehavior::Opaque)
        .on_pointer_move(move |_ctx, event| {
            if let PointerEvent::Move(event) = event.local {
                let at = event.current().position.get();
                moved.set(Some(Offset::new(at.x, at.y)));
            }
        })
        .child(SizedBox::expand());
    let scene = surface_scene();
    let mut t = Tester::mount(
        Constrain::tight(window).child(Scene3dView::new(scene.clone()).surface(0, SURFACE, child)),
    );
    let ((x, y), from) = window_point_of(&scene, window, (20.0, 30.0));
    let ((to_x, to_y), to) = window_point_of(&scene, window, (180.0, 170.0));
    t.perform(
        &Gesture::new()
            .pointer(
                Pointer::mouse(LogicalPoint::new(x, y))
                    .down()
                    .move_to(LogicalPoint::new(to_x, to_y), Duration::ZERO)
                    .up(),
            )
            .build(),
    );
    let last = last.get().expect("the child sees the drag");
    assert!(
        (last.dx - to.x).abs() < 1e-2 && (last.dy - to.y).abs() < 1e-2,
        "the drag from {from:?} ends at {to:?} of the child and not at {last:?}"
    );
    let as_far = (from.x + to_x - x, from.y + to_y - y);
    assert!(
        (as_far.0 - to.x).abs() > 5.0,
        "the window's distance ends elsewhere: {as_far:?}"
    );
    t.finish();
}

/// Two cards that cross at the middle of the view, turned either way about its upright axis:
/// each is the nearer one on its own side.
fn crossed_cards() -> Scene3d {
    let card = |turn: f64| {
        MeshInstance3d::new(
            Mesh3d::quad(2.0, 1.0),
            PbrMaterial::from_color(Color::WHITE, 0.5),
            Matrix4::rotation_y(turn),
        )
    };
    Scene3d::new(Camera3d::perspective(
        [0.0, 0.0, 4.0],
        [0.0, 0.0, 0.0],
        std::f64::consts::FRAC_PI_4,
    ))
    .with_instance(card(0.6))
    .with_instance(card(-0.6))
}

/// A card that counts its own taps in its state and reports the count.
#[derive(Clone, StatefulView)]
struct Counter {
    report: Rc<Cell<u32>>,
}

struct CounterState {
    taps: Rc<Cell<u32>>,
}

impl StatefulView for Counter {
    type State = CounterState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> CounterState {
        CounterState {
            taps: Rc::default(),
        }
    }
}

impl ViewState<Counter> for CounterState {
    fn build(&self, view: &Counter, _ctx: &dyn BuildContext) -> impl IntoView {
        let (taps, report) = (Rc::clone(&self.taps), Rc::clone(&view.report));
        GestureDetector::new()
            .behavior(HitTestBehavior::Opaque)
            .on_tap(move |_ctx| {
                taps.set(taps.get() + 1);
                report.set(taps.get());
            })
            .child(SizedBox::expand())
    }
}

/// The crossed cards, each with a [`Counter`]. A tap beside them takes the counter of the first
/// card away.
#[derive(Clone, StatefulView)]
struct Cards {
    reports: [Rc<Cell<u32>>; 2],
}

struct CardsState {
    first: Signal<bool>,
}

impl StatefulView for Cards {
    type State = CardsState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> CardsState {
        CardsState {
            first: ctx.signal(true),
        }
    }
}

impl ViewState<Cards> for CardsState {
    fn build(&self, view: &Cards, ctx: &dyn BuildContext) -> impl IntoView {
        let first = self.first;
        let card = |instance: usize| Counter {
            report: Rc::clone(&view.reports[instance]),
        };
        let mut scene = Scene3dView::new(crossed_cards());
        if first.get(ctx) {
            scene = scene.surface(0, SURFACE, card(0));
        }
        Stack::new((
            GestureDetector::new()
                .behavior(HitTestBehavior::Opaque)
                .on_tap(move |ctx| first.set(ctx, false))
                .child(SizedBox::expand()),
            scene.surface(1, SURFACE, card(1)),
        ))
    }
}

/// Each of two crossed cards takes the taps on the side where it is the nearer, and a card's
/// state stays its own when the surface given before it is left out (ADR-0438 §4).
#[test]
fn a_tap_enters_the_nearer_of_two_crossed_cards_and_each_keeps_its_state() {
    let reports: [Rc<Cell<u32>>; 2] = Default::default();
    let counts = || [reports[0].get(), reports[1].get()];
    let mut t = Tester::mount(Constrain::tight(Size::new(400.0, 400.0)).child(Cards {
        reports: reports.clone(),
    }));
    // The card turned by a positive angle has its left side towards the camera.
    click(&mut t, 150.0, 200.0);
    click(&mut t, 150.0, 200.0);
    assert_eq!(counts(), [2, 0], "the first card is nearer on the left");
    click(&mut t, 250.0, 200.0);
    assert_eq!(counts(), [2, 1], "the second is nearer on the right");

    click(&mut t, 8.0, 8.0);
    click(&mut t, 150.0, 200.0);
    assert_eq!(counts(), [2, 1], "the first card shows no child any more");
    click(&mut t, 250.0, 200.0);
    assert_eq!(
        counts(),
        [2, 2],
        "the second card's state is the one it had"
    );
    t.finish();
}

/// A [`Counter`] with a key.
#[derive(Clone, StatelessView)]
struct Keyed {
    #[view(key)]
    key: ValueKey<&'static str>,
    counter: Counter,
}

impl StatelessView for Keyed {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        self.counter.clone()
    }
}

/// Two keyed counters on the crossed cards, which change cards on a tap beside them.
#[derive(Clone, StatefulView)]
struct Exchanged {
    reports: [Rc<Cell<u32>>; 2],
}

struct ExchangedState {
    exchanged: Signal<bool>,
}

impl StatefulView for Exchanged {
    type State = ExchangedState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> ExchangedState {
        ExchangedState {
            exchanged: ctx.signal(false),
        }
    }
}

impl ViewState<Exchanged> for ExchangedState {
    fn build(&self, view: &Exchanged, ctx: &dyn BuildContext) -> impl IntoView {
        let exchanged = self.exchanged;
        let counter = |key: &'static str, index: usize| Keyed {
            key: ValueKey::new(key),
            counter: Counter {
                report: Rc::clone(&view.reports[index]),
            },
        };
        let (a, b) = if exchanged.get(ctx) { (1, 0) } else { (0, 1) };
        Stack::new((
            GestureDetector::new()
                .behavior(HitTestBehavior::Opaque)
                .on_tap(move |ctx| exchanged.set(ctx, true))
                .child(SizedBox::expand()),
            Scene3dView::new(crossed_cards())
                .surface(a, SURFACE, counter("a", 0))
                .surface(b, SURFACE, counter("b", 1)),
        ))
    }
}

/// A child with a key goes to another card with its state, where the children keep
/// their order and their sizes and the cards they are bound to change.
#[test]
fn a_child_with_a_key_takes_its_state_to_another_card() {
    let reports: [Rc<Cell<u32>>; 2] = Default::default();
    let counts = || [reports[0].get(), reports[1].get()];
    let mut t = Tester::mount(Constrain::tight(Size::new(400.0, 400.0)).child(Exchanged {
        reports: reports.clone(),
    }));
    click(&mut t, 150.0, 200.0);
    click(&mut t, 150.0, 200.0);
    click(&mut t, 250.0, 200.0);
    assert_eq!(counts(), [2, 1]);

    click(&mut t, 8.0, 8.0);
    click(&mut t, 250.0, 200.0);
    assert_eq!(
        counts(),
        [3, 1],
        "the first child is on the card at the right"
    );
    click(&mut t, 150.0, 200.0);
    assert_eq!(counts(), [3, 2], "the second is on the card at the left");
    t.finish();
}

/// The second child given for an instance is the one mounted.
#[test]
fn a_second_child_for_an_instance_replaces_the_first() {
    let built = Rc::new(Cell::new([false; 2]));
    let child = |index: usize| {
        let built = Rc::clone(&built);
        LayoutBuilder::new(move |_ctx, _constraints| {
            let mut seen = built.get();
            seen[index] = true;
            built.set(seen);
            SizedBox::expand()
        })
    };
    let t = Tester::mount(
        Constrain::tight(Size::new(400.0, 400.0)).child(
            Scene3dView::new(surface_scene())
                .surface(0, SURFACE, child(0))
                .surface(0, SURFACE, child(1)),
        ),
    );
    assert_eq!(built.get(), [false, true]);
    t.finish();
}

/// A card on a mesh, turned over by a tap beside it, with a button at [`BUTTON_ORIGIN`].
#[derive(Clone, StatefulView)]
struct TurnedCard {
    taps: Rc<Cell<u32>>,
}

struct TurnedCardState {
    turn: Signal<f64>,
}

impl StatefulView for TurnedCard {
    type State = TurnedCardState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> TurnedCardState {
        TurnedCardState {
            turn: ctx.signal(0.9),
        }
    }
}

impl ViewState<TurnedCard> for TurnedCardState {
    fn build(&self, view: &TurnedCard, ctx: &dyn BuildContext) -> impl IntoView {
        let turn = self.turn;
        let taps = Rc::clone(&view.taps);
        let now = turn.get(ctx);
        let scene = Scene3d::new(Camera3d::perspective(
            [0.0, 0.0, 4.0],
            [0.0, 0.0, 0.0],
            std::f64::consts::FRAC_PI_4,
        ))
        .with_instance(MeshInstance3d::new(
            Mesh3d::quad(2.0, 2.0),
            PbrMaterial::from_color(Color::WHITE, 0.5),
            Matrix4::rotation_y(now),
        ));
        let button = Semantics::new()
            .container(true)
            .role(SemanticsRole::Button)
            .label("Buy")
            .child(
                GestureDetector::new()
                    .behavior(HitTestBehavior::Opaque)
                    .on_tap(move |_ctx| taps.set(taps.get() + 1))
                    .child(SizedBox::new(80.0, 40.0)),
            );
        let (left, top) = BUTTON_ORIGIN;
        Stack::new((
            GestureDetector::new()
                .behavior(HitTestBehavior::Opaque)
                .on_tap(move |ctx| turn.set(ctx, now + std::f64::consts::PI))
                .child(SizedBox::expand()),
            Scene3dView::new(scene).surface(
                0,
                SURFACE,
                Stack::new((Positioned::new(button).left(left).top(top),)),
            ),
        ))
    }
}

/// A button on a turned card is found where the card shows it, so a tap at the middle of its
/// bounds reaches it, and a card that is turned away has none for assistive technology.
#[test]
fn a_button_on_a_turned_card_is_found_where_it_is_drawn() {
    let taps: Rc<Cell<u32>> = Rc::default();
    let mut t = Tester::mount(Constrain::tight(Size::new(400.0, 400.0)).child(TurnedCard {
        taps: Rc::clone(&taps),
    }));
    let button = find::button("Buy");
    let shown = t.rect(&button);
    assert!(
        shown.width < 1.3 * shown.height,
        "a card turned by 0.9 shows its button, twice as wide as high, narrower: {shown:?}"
    );
    t.tap(&button);
    assert_eq!(taps.get(), 1, "the tap lands on the button at {shown:?}");

    click(&mut t, 8.0, 8.0);
    t.expect(&button, matcher::gone());
    click(&mut t, 8.0, 8.0);
    assert_eq!(t.rect(&button), shown, "turned back, it is where it was");
    t.expect_finding(
        flui_protocol::audit::AuditRule::NoKeyboard,
        "the button is a bare detector, with no focus of its own",
    );
    t.finish();
}
