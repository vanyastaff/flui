//! `InkWell` state transitions in a mounted window.
//!
//! Input goes through the window's own input path, the same presentation-local
//! `GestureBinding` and `MouseTracker` as production, and keys through its focus manager. These
//! tests therefore cover structural enter/exit, tap, disabled behavior, focus, press timing,
//! and overlay resolution without a second headless-only input protocol. Each well holds a
//! label, as an application's well shows content a reader can speak, so it is a named button.
//!
//! A gesture plays one input a frame on the window's clock, so a tap's release comes a frame
//! after its press; the press timings below are read from the release on. One test stays on the
//! widget harness: it reads the build counts of the frame that delivers an input, which the
//! scenario tester's `Frame::report` does not cover (it reports the frames of the tester's last
//! move of its clock).

use crate::common;

use std::rc::Rc;
use std::time::Duration;

use common::{lay_out, tight};
use flui_material::{Checkbox, InkWell, Theme, ThemeData};
use flui_painting::DrawOp;
use flui_painting::styling::Color;
use flui_platform::capability::ProviderContext;
use flui_platform::sound::{SoundCapability, SystemSound, SystemSounds};
use flui_platform::testing::RecordedSounds;
use flui_platform::{TargetPlatform, Unsupported};
use flui_protocol::geometry::LogicalPoint;
use flui_protocol::tree::{ElementId, Node, Preorder, WindowId};
use flui_protocol::wire::{ActionName, Role};
use flui_sdk::interaction::FocusNode;
use flui_sdk::rendering::objects::FocusRingStyle;
use flui_sdk::view::SignalWriteExt;
use flui_sdk::view::prelude::*;
use flui_sdk::widgets::{
    Center, GestureDetector, PressFeedbackMode, Semantics, SizedBox, Text, WidgetState,
    WidgetStates, WidgetStatesController,
};
use flui_testing::scenario::gesture::{Gesture, Pointer, tap_at};
use flui_testing::scenario::tree::nodes_below_window;
use flui_testing::scenario::{HeldPointer, TestWindow, Tester, WindowSpec, find};

/// A `width` by `height` box labelled "Well": the content that names the well around it.
fn labelled(width: f64, height: f64) -> SizedBox {
    SizedBox::new(width, height).child(Text::new("Well"))
}

/// A window `width` by `height`.
fn window(width: u32, height: u32) -> TestWindow {
    TestWindow::new(WindowSpec::new(width, height))
}

/// A mouse moves to `(x, y)` with no button down.
fn hover(t: &mut Tester, x: f64, y: f64) {
    t.perform(
        &Gesture::new()
            .pointer(Pointer::mouse(LogicalPoint::new(x, y)))
            .build(),
    );
}

/// The click a node offers: the one of `Invoke`, `Toggle` and `Select` it lists.
fn click_of(node: &Node) -> Option<ActionName> {
    [ActionName::Invoke, ActionName::Toggle, ActionName::Select]
        .into_iter()
        .find(|action| node.actions.contains(action))
}

/// Whether any node of the window holds the focus.
fn something_focused(t: &mut Tester) -> bool {
    nodes_below_window(&t.snapshot())
        .iter()
        .any(|node| node.focused)
}

pub fn press_highlight_lasts_its_delay_under_reduced_motion() {
    use flui_sdk::animation::MotionOverride;
    let states = WidgetStatesController::default();
    let mut t = Tester::mount_in(
        InkWell::new()
            .child(labelled(80.0, 40.0))
            .states_controller(states.clone())
            .on_tap(|_| {}),
        window(80, 40),
    );
    t.platform().set_motion(MotionOverride::Reduce);
    t.pump_for(Duration::from_millis(16));
    t.perform(&tap_at(LogicalPoint::new(40.0, 20.0)));
    assert!(states.value().contains_state(WidgetState::Pressed));
    t.pump_for(Duration::from_millis(16));
    t.pump_for(Duration::from_millis(50));
    assert!(
        states.value().contains_state(WidgetState::Pressed),
        "Reduce must not consume the authored press delay"
    );
    t.pump_for(Duration::from_millis(64));
    assert!(
        !states.value().contains_state(WidgetState::Pressed),
        "the delay still expires under Reduce"
    );
    t.finish();
}

/// A tap, then Enter on the focused well, each write the probe's signal at dispatch; the frames
/// the tap plays rebuild the reader with the first value before the key comes.
pub fn pointer_and_keyboard_activation_write_the_owning_signal() {
    let node = FocusNode::with_debug_label("writer-activation");
    let child_node = Rc::clone(&node);
    let probe = common::SignalProbe::new(move |signals| {
        InkWell::new()
            .child(labelled(80.0, 40.0))
            .focus_node(Rc::clone(&child_node))
            .on_tap(move |ctx| signals.count.update(ctx, |count| *count += 1))
    });
    let mut t = Tester::mount_in(probe.view(), window(80, 40));
    t.perform(&tap_at(LogicalPoint::new(40.0, 20.0)));
    assert_eq!(probe.value(), Ok(1));
    let _ = node.request_focus();
    t.pump();
    t.press_keys(&["Enter"]);
    assert_eq!(probe.value(), Ok(2));
    t.pump();
    assert_eq!(probe.reads(), [0, 1, 2]);
    t.finish();
}

pub fn disabled_ink_well_does_not_fire_a_tap_callback() {
    // Mutation-honest companion to the enabled case above: this test only
    // proves something if a *would-be* tap on a disabled InkWell is
    // observably inert. It mounts with no `on_tap` at all (there is nothing
    // to fire), which is the only way to construct a disabled `InkWell` —
    // `is_interactive()` is derived from whether a press has a handler, not a separate
    // flag (see the `InkWell` docs).
    let states = WidgetStatesController::default();
    let mut t = Tester::mount_in(
        InkWell::new()
            .child(labelled(60.0, 40.0))
            .states_controller(states.clone()),
        window(60, 40),
    );

    t.perform(&tap_at(LogicalPoint::new(30.0, 20.0)));

    assert!(
        !states.value().contains_state(WidgetState::Pressed),
        "a disabled InkWell mounts no tap, so no tap can ever be recognized",
    );
    t.finish();
}

/// Enter on a focused `ElevatedButton` reaches its `InkWell`'s activation
/// action, which runs inside the key event's own dispatch and hands its `ctx`
/// to `on_pressed` — no separate writer bridge. The write lands at dispatch
/// and the signal's reader rebuilds on the next frame. That the key was handled is read as the
/// write it made.
pub fn enter_on_a_focused_elevated_button_writes_a_signal_and_rebuilds_its_reader() {
    use flui_material::ElevatedButton;

    let probe = common::SignalProbe::new(|signals| {
        Theme::new(
            ThemeData::light(),
            ElevatedButton::new(Text::new("Save"))
                .on_pressed(move |ctx| signals.count.update(ctx, |count| *count += 1)),
        )
    });
    let mut t = Tester::mount_in(probe.view(), window(120, 48));

    t.press_keys(&["Tab"]);
    assert!(
        t.read(&find::button("Save")).focused,
        "the first Tab focuses the button"
    );
    t.press_keys(&["Enter"]);
    assert_eq!(probe.value(), Ok(1), "the activation wrote at dispatch");
    t.pump();
    assert_eq!(probe.reads(), [0, 1], "and the reader rebuilt once");
    t.finish();
}

/// A ring style no Material colour role produces, so its bands are found by
/// colour alone.
pub const RING: FocusRingStyle = FocusRingStyle {
    outer: Color::rgb(200, 0, 0),
    inner: Color::rgb(0, 200, 0),
    outer_width: 2.0,
    inner_width: 1.0,
};

/// `child` under the light theme with [`RING`] as its focus ring.
pub fn themed(child: impl IntoView) -> Theme {
    let mut data = ThemeData::light();
    data.focus_ring = RING;
    Theme::new(data, child)
}

/// Whether the last frame painted both bands of [`RING`].
pub fn ring_painted(t: &mut Tester) -> bool {
    let colors: Vec<Color> = t
        .frame()
        .draw_list()
        .iter()
        .filter_map(|command| match &command.op {
            DrawOp::Rect { paint, .. }
            | DrawOp::RRect { paint, .. }
            | DrawOp::DRRect { paint, .. }
            | DrawOp::Path { paint, .. }
            | DrawOp::Line { paint, .. } => Some(paint.color),
            _ => None,
        })
        .collect();
    let outer = colors.contains(&RING.outer);
    let inner = colors.contains(&RING.inner);
    assert_eq!(outer, inner, "the ring paints both of its bands or neither");
    outer
}

/// A mouse click at `(x, y)` through the window's input path, so the presentation sees pointer
/// input.
fn click(t: &mut Tester, x: f64, y: f64) {
    t.perform(
        &Gesture::new()
            .pointer(
                Pointer::mouse(LogicalPoint::new(x, y))
                    .down()
                    .hold(Duration::from_millis(16))
                    .up(),
            )
            .build(),
    );
    t.pump();
}

/// `Focused` is the focus the well holds and `FocusVisible` the focus a user
/// can see: focus taken after a click is held and not shown, neither as the
/// state nor as a ring, and the next key shows both, in the theme's ring style.
pub fn a_well_shows_focus_only_when_the_keyboard_is_in_use() {
    let node = FocusNode::with_debug_label("visible-focus");
    let states = WidgetStatesController::default();
    let mut t = Tester::mount_in(
        themed(
            InkWell::new()
                .child(labelled(80.0, 40.0))
                .focus_node(Rc::clone(&node))
                .states_controller(states.clone())
                .on_tap(|_| {}),
        ),
        window(80, 40),
    );
    click(&mut t, 40.0, 20.0);
    let _ = node.request_focus();
    t.pump_for(Duration::from_millis(200));
    assert!(node.has_primary_focus(), "the well took the focus");
    assert!(
        states.value().contains_state(WidgetState::Focused),
        "the well holds the focus, whatever gave it"
    );
    assert!(
        !states.value().contains_state(WidgetState::FocusVisible),
        "focus after a click is not shown"
    );
    assert!(!ring_painted(&mut t), "and draws no ring");
    t.press_keys(&["Tab"]);
    t.pump_for(Duration::from_millis(200));
    assert!(
        states.value().contains_state(WidgetState::FocusVisible),
        "a key shows the focus"
    );
    assert!(ring_painted(&mut t), "as the theme's ring");
    t.finish();
}

/// A checkbox shows its focus with the M3 halo, so it draws no ring.
pub fn a_checkbox_shows_focus_with_its_halo_not_a_ring() {
    let mut t = Tester::mount_in(
        themed(
            Semantics::new()
                .label("Accept")
                .child(Checkbox::new(false).on_changed(|_ctx, _value| {})),
        ),
        window(48, 48),
    );
    t.press_keys(&["Tab"]);
    t.pump_for(Duration::from_millis(200));
    assert!(
        t.read(&find::role(Role::CheckBox)).focused,
        "Tab focused the checkbox"
    );
    assert!(!ring_painted(&mut t), "the halo is its indicator");
    t.finish();
}

/// How a test's well is made.
#[derive(Clone, Copy, Debug)]
enum Made {
    /// [`InkWell`].
    Well,
    /// The public wrappers a well was composed from before it mounted one
    /// node for its behaviours (ADR-0322): what it must stay
    /// indistinguishable from to assistive technology and to the gesture
    /// arena.
    Wrappers,
}

type OnTap = Rc<dyn Fn(&mut flui_sdk::view::EventContext<'_>)>;

/// The pre-node `InkWell` without its ink: a `GestureDetector` with the tap
/// family over a contact `Listener`, a `MouseRegion`, `Actions`, a `Focus`
/// that takes focus while enabled, and a `FocusRing`.
#[derive(Clone, StatelessView)]
struct WrapperWell {
    on_tap: Option<OnTap>,
    child: BoxedView,
}

impl StatelessView for WrapperWell {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        use flui_sdk::widgets::{
            Actions, ButtonActivateIntent, CallbackAction, Focus, FocusRing, GestureDetector,
            Listener, MouseRegion,
        };
        let enabled = self.on_tap.is_some();
        let mut actions =
            Actions::new(Focus::new(FocusRing::new(self.child.clone())).can_request_focus(enabled));
        let mut detector = GestureDetector::new();
        if let Some(on_tap) = &self.on_tap {
            let (activate, button_activate, tap) =
                (Rc::clone(on_tap), Rc::clone(on_tap), Rc::clone(on_tap));
            actions = actions
                .action(CallbackAction::new(
                    move |ctx, _: &flui_sdk::widgets::ActivateIntent| activate(ctx),
                ))
                .action(CallbackAction::new(move |ctx, _: &ButtonActivateIntent| {
                    button_activate(ctx);
                }));
            detector = detector
                .on_tap_down(|_ctx, _details| {})
                .on_tap_up(|_ctx, _details| {})
                .on_tap(move |ctx| tap(ctx))
                .on_tap_cancel(|_ctx, _details| {});
        }
        let surface = MouseRegion::new().child(actions);
        if enabled {
            detector
                .child(
                    Listener::new()
                        .on_pointer_up(|_ctx, _dispatch| {})
                        .child(surface),
                )
                .boxed()
        } else {
            detector.child(surface).boxed()
        }
    }
}

fn well(made: Made, on_tap: Option<OnTap>, child: impl IntoView) -> BoxedView {
    match made {
        Made::Well => {
            let mut well = InkWell::new().child(child);
            if let Some(on_tap) = on_tap {
                well = well.on_tap(move |ctx| on_tap(ctx));
            }
            well.boxed()
        }
        Made::Wrappers => WrapperWell {
            on_tap,
            child: child.into_view().boxed(),
        }
        .boxed(),
    }
}

type TapLog = Rc<std::cell::RefCell<Vec<&'static str>>>;

fn logging(log: &TapLog, entry: &'static str) -> OnTap {
    let log = Rc::clone(log);
    Rc::new(move |_ctx| log.borrow_mut().push(entry))
}

/// A well's accessibility tree is the wrappers' tree, enabled and disabled,
/// focused and not: the window's nodes are compared whole, their ids put in the order they
/// first appear.
///
/// Red-check: drop the node's focus annotation (the focused well loses
/// `focusable`/`focused`) or its click (the enabled well offers none).
/// ```diff
/// /crates/flui-widgets/src/interaction/node.rs
/// -        if let Some(focus) = focus {
/// +        if let Some(focus) = focus.filter(|_| false) {
/// ```
/// ```diff
/// /crates/flui-widgets/src/interaction/node.rs
/// -                actions = actions.on_click_with(self.tap.click_arguments(), self.tap.click());
/// ```
pub fn ink_well_a11y_tree_matches_wrappers() {
    use flui_sdk::widgets::Column;

    for enabled in [true, false] {
        for focused in [false, true] {
            let tree = |made: Made| {
                let log = TapLog::default();
                let on_tap = enabled.then(|| logging(&log, "tap"));
                let mut t = Tester::mount_in(
                    Column::new((Text::new("Above"), well(made, on_tap, Text::new("Press")))),
                    window(400, 400),
                );
                if focused {
                    t.press_keys(&["Tab"]);
                    t.pump();
                    assert_eq!(
                        something_focused(&mut t),
                        enabled,
                        "{made:?}: Tab reaches an enabled well only"
                    );
                }
                let pressed = t.read(&find::text("Press"));
                assert_eq!(
                    click_of(&pressed).is_some(),
                    enabled,
                    "{made:?}: only an enabled well offers a click"
                );
                let mut shown = t.snapshot().nodes;
                canonical_ids(&mut shown);
                t.finish();
                shown
            };
            assert_eq!(
                tree(Made::Well),
                tree(Made::Wrappers),
                "enabled={enabled} focused={focused}: the well's tree is the wrappers' tree"
            );
        }
    }
}

/// One contact with a scene.
#[derive(Clone, Copy, Debug)]
enum Contact {
    Tap,
    DragPastSlop,
    LongPress,
    Cancel,
}

/// Makes `contact` starting at `(x, y)` and settles.
fn make_contact(t: &mut Tester, contact: Contact, x: f64, y: f64) {
    let start = Pointer::touch(LogicalPoint::new(x, y)).down();
    let pointer = match contact {
        Contact::Tap => start.up(),
        Contact::DragPastSlop => {
            let mut dragged = start;
            for step in 1..=6 {
                let moved = y - 10.0 * f64::from(step);
                dragged = dragged.move_to(LogicalPoint::new(x, moved), Duration::from_millis(16));
            }
            dragged.up()
        }
        Contact::LongPress => start.hold(Duration::from_millis(800)).up(),
        Contact::Cancel => start.cancel(),
    };
    t.perform(&Gesture::new().pointer(pointer).build());
    t.pump_for(Duration::from_millis(400));
}

/// A well in a scrollable and a well inside a well enter the arena as the
/// wrappers do: a tap taps, a drag past the slop scrolls and taps nothing,
/// a long press and a cancel end as they do for the wrappers, and the inner
/// well wins a contact over it while the outer one wins a contact beside it.
///
/// Red-check: leave the tap's recognizers off the node's listener (a tap on
/// the well taps nothing).
/// ```diff
/// /crates/flui-widgets/src/interaction/node.rs
///              .contact_recognizers()
/// -            .recognizers(self.recognizers.recognizer_set(None));
/// +            ;
/// ```
pub fn ink_well_contests_like_gesture_detector() {
    use flui_sdk::widgets::{Column, SingleChildScrollView};

    for made_contact in [
        Contact::Tap,
        Contact::DragPastSlop,
        Contact::LongPress,
        Contact::Cancel,
    ] {
        let scrolled = |made: Made| {
            let log = TapLog::default();
            let scene = SizedBox::new(300.0, 200.0).child(SingleChildScrollView::new().child(
                Column::new((
                    well(
                        made,
                        Some(logging(&log, "tap")),
                        SizedBox::new(300.0, 60.0).child(Text::new("Press")),
                    ),
                    SizedBox::new(300.0, 2_000.0),
                )),
            ));
            let mut t = Tester::mount_in(
                flui_testing::fixture::Constrain::loose(flui_sdk::geometry::Size::new(
                    400.0, 400.0,
                ))
                .child(scene),
                window(400, 400),
            );
            let before = t.rect(&find::text("Press"));
            make_contact(&mut t, made_contact, 150.0, 30.0);
            let moved = before != t.rect(&find::text("Press"));
            let taps = log.borrow().clone();
            t.finish();
            (taps, moved)
        };
        let (on_node, wrapped) = (scrolled(Made::Well), scrolled(Made::Wrappers));
        assert_eq!(on_node, wrapped, "{made_contact:?} in a scrollable");
        match made_contact {
            Contact::Tap => assert_eq!(on_node, (vec!["tap"], false)),
            Contact::DragPastSlop => assert_eq!(on_node, (vec![], true), "the drag scrolls"),
            Contact::Cancel => assert_eq!(on_node, (vec![], false)),
            Contact::LongPress => {}
        }
        for (place, y) in [("inner", 60.0), ("outer", 20.0)] {
            let nested = |made: Made| {
                let log = TapLog::default();
                let inner = well(
                    made,
                    Some(logging(&log, "inner")),
                    SizedBox::new(200.0, 40.0).child(Text::new("Inner")),
                );
                let outer = well(
                    made,
                    Some(logging(&log, "outer")),
                    Column::new((SizedBox::new(200.0, 40.0).child(Text::new("Outer")), inner)),
                );
                let mut t = Tester::mount_in(
                    flui_testing::fixture::Constrain::loose(flui_sdk::geometry::Size::new(
                        400.0, 400.0,
                    ))
                    .child(outer),
                    window(400, 400),
                );
                make_contact(&mut t, made_contact, 100.0, y);
                let taps = log.borrow().clone();
                t.finish();
                taps
            };
            let on_node = nested(Made::Well);
            assert_eq!(
                on_node,
                nested(Made::Wrappers),
                "{made_contact:?} over the {place} well"
            );
            if matches!(made_contact, Contact::Tap) {
                assert_eq!(on_node, [place], "a tap taps the well under it");
            }
        }
    }
}

/// A disabled well is disabled in every part (ADR-0322 §2): no tap, no
/// focus, `Disabled` and no `Hovered`, still hit where it is, and an Enter
/// that reaches it from a focused descendant stops at it instead of
/// activating an enclosing binding.
///
/// Red-check: the node of a disabled well declares no bindings, and the
/// descendant's Enter reaches the enclosing one.
/// ```diff
/// /crates/flui-widgets/src/interaction/node.rs
/// -        let actions = self.actions.as_ref()?;
/// +        let actions = self.actions.as_ref().filter(|_| self.operable())?;
/// ```
pub fn a_disabled_ink_well_is_disabled_in_every_part() {
    use flui_sdk::widgets::{
        Action as IntentAction, ActionOutcome, Actions, ActivateIntent, Focus, GestureDetector,
        Stack,
    };

    struct Outer(TapLog);
    impl IntentAction<ActivateIntent> for Outer {
        fn invoke(
            &self,
            _ctx: &mut flui_sdk::view::EventContext<'_>,
            _intent: &ActivateIntent,
        ) -> ActionOutcome {
            self.0.borrow_mut().push("outer");
            ActionOutcome::Performed
        }
    }

    let log = TapLog::default();
    let states = WidgetStatesController::default();
    let inner = FocusNode::with_debug_label("inside-a-disabled-well");
    let beneath = logging(&log, "beneath");
    let mut t = Tester::mount_in(
        Actions::new(Stack::new((
            GestureDetector::new()
                .on_tap(move |ctx| beneath(ctx))
                .child(SizedBox::new(80.0, 40.0).child(Text::new("Beneath"))),
            InkWell::new()
                .child(
                    Focus::new(SizedBox::new(80.0, 40.0).child(Text::new("Inside")))
                        .focus_node(Rc::clone(&inner)),
                )
                .states_controller(states.clone()),
        )))
        .action::<ActivateIntent>(Outer(Rc::clone(&log))),
        window(80, 40),
    );
    assert!(states.value().contains_state(WidgetState::Disabled));

    hover(&mut t, 40.0, 20.0);
    t.pump();
    assert!(
        !states.value().contains_state(WidgetState::Hovered),
        "a disabled well tracks no hover"
    );
    click(&mut t, 40.0, 20.0);
    t.pump();
    assert!(
        log.borrow().is_empty(),
        "a disabled well covers the well beneath it and taps nothing: {:?}",
        log.borrow()
    );
    assert!(!states.value().contains_state(WidgetState::Pressed));

    t.press_keys(&["Tab"]);
    t.pump();
    assert!(
        inner.has_primary_focus(),
        "Tab skips the disabled well and reaches the focusable inside it"
    );
    t.press_keys(&["Enter"]);
    t.pump();
    assert!(
        log.borrow().is_empty(),
        "the Enter stops at the disabled well: {:?}",
        log.borrow()
    );
    t.expect_finding(
        flui_protocol::audit::AuditRule::NoKeyboard,
        "the detector behind the well has no focus",
    );
    t.finish();
}

/// Replaces the id of each of `nodes` by the order it appears in, each node before its
/// children, and each window handle by the first. An id is the handle the semantics arena gave
/// the node, which follows the order the nodes were assembled in, not anything a platform reads
/// of them: the node and the wrappers assemble one tree in a different order, and each test
/// mounts its own window.
fn canonical_ids(nodes: &mut Preorder<Node>) {
    for (place, node) in (1..).zip(nodes.iter_mut()) {
        node.id = ElementId::nth(place).expect("the count starts at one");
        node.window = node
            .window
            .map(|_| WindowId::nth(1).expect("one is a handle"));
    }
}

/// A well whose test turns it off and on, rebuilds it with a new tap closure
/// on every change of `generation`, and hands it the first or the second of
/// `states`.
#[derive(Clone, StatefulView)]
struct ToggledWell {
    enabled: flui_testing::widgets::SharedSignal<bool>,
    generation: flui_testing::widgets::SharedSignal<u32>,
    first: flui_testing::widgets::SharedSignal<bool>,
    states: [WidgetStatesController; 2],
}

struct ToggledWellState {
    enabled: Signal<bool>,
    generation: Signal<u32>,
    first: Signal<bool>,
}

impl StatefulView for ToggledWell {
    type State = ToggledWellState;
    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        ToggledWellState {
            enabled: self.enabled.bind(ctx),
            generation: self.generation.bind(ctx),
            first: self.first.bind(ctx),
        }
    }
}

impl ViewState<ToggledWell> for ToggledWellState {
    fn build(&self, view: &ToggledWell, ctx: &dyn BuildContext) -> impl IntoView {
        let generation = self.generation.get(ctx);
        let [first, second] = &view.states;
        let states = if self.first.get(ctx) { first } else { second };
        let well = InkWell::new()
            .child(labelled(80.0, 40.0))
            .states_controller(states.clone());
        if self.enabled.get(ctx) {
            well.on_tap(move |_ctx| {
                let _ = generation;
            })
        } else {
            well
        }
    }
}
/// A controller the well stops writing to keeps none of its states:
/// handed a second controller while disabled, the well leaves `Disabled` on
/// the second alone, and enabled again on the first, it leaves nothing on
/// the second.
///
/// Red-check: skip clearing the replaced controller in the node's
/// `did_update_view`, and the first keeps `Disabled`.
/// ```diff
/// /crates/flui-widgets/src/interaction/node.rs
/// -            failure.contain(|| replaced.write(WRITTEN, WidgetStates::NONE));
/// +            let _ = replaced;
/// ```
pub fn a_replaced_controller_keeps_no_disabled() {
    let enabled = flui_testing::widgets::SharedSignal::new(false);
    let generation = flui_testing::widgets::SharedSignal::new(0_u32);
    let first = flui_testing::widgets::SharedSignal::new(true);
    let [states, second] = [
        WidgetStatesController::default(),
        WidgetStatesController::default(),
    ];
    let mut t = Tester::mount_in(
        ToggledWell {
            enabled: enabled.clone(),
            generation,
            first: first.clone(),
            states: [states.clone(), second.clone()],
        },
        window(80, 40),
    );
    assert_eq!(states.value(), WidgetStates::DISABLED);
    first.set(false);
    t.pump();
    assert_eq!(
        (states.value(), second.value()),
        (WidgetStates::NONE, WidgetStates::DISABLED),
        "the replaced controller is cleared, the new one disabled"
    );
    enabled.set(true);
    first.set(true);
    t.pump();
    assert_eq!(
        (states.value(), second.value()),
        (WidgetStates::NONE, WidgetStates::NONE),
        "enabled on the first, nothing is left on the second"
    );
    t.finish();
}

/// The well's activation holds `Pressed` for its delay past the contact
/// (ADR-0322 §3): through a rebuild of the well with a new view, and to the
/// controller handed to it under the hold, where it ends with its delay;
/// disabling the well under the hold ends the press at once, and the hold's
/// late end breaks nothing.
///
/// Red-check: leave the hold on the first controller in `did_update_view`
/// (the second stays pressed after the delay).
/// ```diff
/// src/ink_well.rs
/// -            if self.core.activation.borrow().hold.is_some() {
/// -                let moved = self.states.hold_pressed();
/// -                let outgoing = self.core.activation.borrow_mut().hold.replace(moved);
/// -                drop(outgoing);
/// -            }
/// ```
pub fn the_press_hold_survives_a_rebuild_and_a_disable_ends_it() {
    let enabled = flui_testing::widgets::SharedSignal::new(true);
    let generation = flui_testing::widgets::SharedSignal::new(0_u32);
    let first = flui_testing::widgets::SharedSignal::new(true);
    let [states, second] = [
        WidgetStatesController::default(),
        WidgetStatesController::default(),
    ];
    let mut t = Tester::mount_in(
        ToggledWell {
            enabled: enabled.clone(),
            generation: generation.clone(),
            first: first.clone(),
            states: [states.clone(), second.clone()],
        },
        window(80, 40),
    );
    let pressed =
        |states: &WidgetStatesController| states.value().contains_state(WidgetState::Pressed);

    t.pump_for(Duration::from_millis(16));
    t.perform(&tap_at(LogicalPoint::new(40.0, 20.0)));
    assert!(pressed(&states), "the tap's activation holds the press");
    generation.set(1);
    t.pump_for(Duration::from_millis(40));
    assert!(pressed(&states), "a rebuild with a new view keeps the hold");
    t.pump_for(Duration::from_millis(100));
    assert!(!pressed(&states), "the hold ends with its delay");

    t.perform(&tap_at(LogicalPoint::new(40.0, 20.0)));
    t.pump_for(Duration::from_millis(40));
    let finger = HeldPointer::touch();
    finger.press(&mut t, LogicalPoint::new(40.0, 20.0));
    t.pump_for(Duration::from_millis(100));
    assert!(
        pressed(&states),
        "the first tap's delay ending leaves the next contact's press"
    );
    finger.release(&mut t);
    t.pump_for(Duration::from_millis(40));
    assert!(pressed(&states), "the second tap holds the press");
    t.pump_for(Duration::from_millis(100));
    assert!(
        !pressed(&states),
        "the second tap's hold ends with its delay"
    );

    t.perform(&tap_at(LogicalPoint::new(40.0, 20.0)));
    first.set(false);
    t.pump_for(Duration::from_millis(40));
    assert!(
        pressed(&second) && !pressed(&states),
        "the hold follows the activation to the controller handed over under it"
    );
    t.pump_for(Duration::from_millis(100));
    assert!(!pressed(&second), "and ends there with its delay");
    first.set(true);
    t.pump();

    t.perform(&tap_at(LogicalPoint::new(40.0, 20.0)));
    assert!(pressed(&states));
    enabled.set(false);
    t.pump();
    assert!(
        !pressed(&states),
        "a well disabled under its hold is not pressed"
    );
    t.pump_for(Duration::from_millis(200));
    assert_eq!(
        states.value(),
        WidgetStates::DISABLED,
        "and the hold's end changes nothing"
    );

    enabled.set(true);
    t.pump();
    t.perform(&tap_at(LogicalPoint::new(40.0, 20.0)));
    enabled.set(false);
    t.pump();
    enabled.set(true);
    t.pump();
    assert!(
        !pressed(&states),
        "a disable inside the delay ends the hold, so enabling again shows no press"
    );
    t.finish();
}

/// The well makes its tap once and reads the handler at event time: a
/// rebuild with a new handler is what the next tap calls, and the handlers
/// it held are released when the well unmounts, so nothing the tap shares
/// with the well keeps the well alive.
///
/// Red-check: drop the handler refresh from the well's `build` (the second
/// tap calls the first handler), or leak the core that holds the handlers
/// (the guard outlives the unmount).
/// ```diff
/// src/ink_well.rs
/// -        let replaced = self.core.handlers.replace(Handlers {
/// -            press: view.press.clone(),
/// -            seldom: view.seldom.clone(),
/// -        });
/// -        drop(replaced);
/// ```
/// ```diff
/// src/ink_well.rs
/// +        std::mem::forget(Rc::clone(&core));
///          let tap = Rc::new(press_feedback(&core, self.presses()));
/// ```
pub fn a_rebuilt_well_calls_its_new_handler_and_releases_it_when_unmounted() {
    let generation = flui_testing::widgets::SharedSignal::new(0_u32);
    let shown = flui_testing::widgets::SharedSignal::new(true);
    let calls = Rc::new(std::cell::RefCell::new(Vec::<u32>::new()));
    let guard = Rc::new(());
    let mut t = Tester::mount_in(
        RebuiltWell {
            generation: generation.clone(),
            shown: shown.clone(),
            calls: Rc::clone(&calls),
            guard: Rc::clone(&guard),
        },
        window(80, 40),
    );

    t.perform(&tap_at(LogicalPoint::new(40.0, 20.0)));
    generation.set(1);
    t.pump();
    t.perform(&tap_at(LogicalPoint::new(40.0, 20.0)));
    assert_eq!(
        *calls.borrow(),
        [0, 1],
        "the tap after a rebuild calls the rebuilt handler"
    );

    shown.set(false);
    t.pump_for(Duration::from_millis(200));
    assert_eq!(
        Rc::strong_count(&guard),
        2,
        "only the test and the view that holds the guard keep it once the well is gone"
    );
    t.finish();
}

/// A well whose handler records `generation`, removed while `shown` is
/// `false`. Each handler holds a clone of `guard`.
#[derive(Clone, StatefulView)]
struct RebuiltWell {
    generation: flui_testing::widgets::SharedSignal<u32>,
    shown: flui_testing::widgets::SharedSignal<bool>,
    calls: Rc<std::cell::RefCell<Vec<u32>>>,
    guard: Rc<()>,
}

struct RebuiltWellState {
    generation: Signal<u32>,
    shown: Signal<bool>,
}

impl StatefulView for RebuiltWell {
    type State = RebuiltWellState;
    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        RebuiltWellState {
            generation: self.generation.bind(ctx),
            shown: self.shown.bind(ctx),
        }
    }
}

impl ViewState<RebuiltWell> for RebuiltWellState {
    fn build(&self, view: &RebuiltWell, ctx: &dyn BuildContext) -> impl IntoView {
        let generation = self.generation.get(ctx);
        if !self.shown.get(ctx) {
            return SizedBox::new(80.0, 40.0).into_view().boxed();
        }
        let calls = Rc::clone(&view.calls);
        let guard = Rc::clone(&view.guard);
        InkWell::new()
            .child(labelled(80.0, 40.0))
            .on_tap(move |_ctx| {
                let _ = &guard;
                calls.borrow_mut().push(generation);
            })
            .into_view()
            .boxed()
    }
}

/// Builds a control, enabled or not.
type SwitchedBuild = fn(bool) -> BoxedView;

/// A control a test turns off and on, rebuilt from `build`.
#[derive(Clone, StatefulView)]
struct SwitchedControl {
    enabled: flui_testing::widgets::SharedSignal<bool>,
    build: SwitchedBuild,
}

struct SwitchedControlState {
    enabled: Signal<bool>,
}

impl StatefulView for SwitchedControl {
    type State = SwitchedControlState;
    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        SwitchedControlState {
            enabled: self.enabled.bind(ctx),
        }
    }
}

impl ViewState<SwitchedControl> for SwitchedControlState {
    fn build(&self, view: &SwitchedControl, ctx: &dyn BuildContext) -> impl IntoView {
        (view.build)(self.enabled.get(ctx))
    }
}

/// A control that resolves its colors from its well's controller above the
/// well seeds `Disabled` before it builds, from the switch it gives the well:
/// the frame that turns it off or on builds no element twice, so the control
/// is drawn in its new state from that frame's one build. A `Chip` reads no
/// controller, so its rows hold the well's own seed of the switch it is given.
///
/// Red-check: drop the `Disabled` seed of a control's `did_update_view` (the button's),
/// and its frame runs one build more than the elements it builds.
/// ```diff
/// src/button_style_button.rs
/// -        if new_view.is_interactive() != old_view.is_interactive() {
/// -            self.states
/// -                .update(WidgetState::Disabled, !new_view.is_interactive());
/// -        }
/// ```
///
/// Each control carries the name an application gives it, so the end of the test finds every
/// control named.
pub fn a_control_turned_off_or_on_builds_each_element_once() {
    use flui_material::{Chip, ElevatedButton, FloatingActionButton, Radio, Switch};

    let cases: [(&str, SwitchedBuild); 7] = [
        ("Checkbox", |on| {
            let control = Checkbox::new(false);
            let control = if on {
                control.on_changed(|_ctx, _| {})
            } else {
                control
            };
            Semantics::new().label("Accept").child(control).boxed()
        }),
        ("Radio", |on| {
            let control = Radio::new(1, Some(1));
            let control = if on {
                control.on_changed(|_ctx, _| {})
            } else {
                control
            };
            Semantics::new().label("Season").child(control).boxed()
        }),
        ("Switch", |on| {
            let control = Switch::new(false);
            let control = if on {
                control.on_changed(|_ctx, _| {})
            } else {
                control
            };
            Semantics::new().label("Wi-Fi").child(control).boxed()
        }),
        ("ElevatedButton", |on| {
            let control = ElevatedButton::new(Text::new("Go"));
            if on {
                control.on_pressed(|_ctx| {}).boxed()
            } else {
                control.boxed()
            }
        }),
        ("FloatingActionButton", |on| {
            let control = FloatingActionButton::new().child(Text::new("Add"));
            if on {
                control.on_pressed(|_ctx| {}).boxed()
            } else {
                control.boxed()
            }
        }),
        ("Chip", |on| {
            Chip::new(Text::new("Tag"))
                .on_pressed(|_ctx| {})
                .enabled(on)
                .boxed()
        }),
        ("Chip without a handler", |on| {
            Chip::new(Text::new("Tag")).enabled(on).boxed()
        }),
    ];
    for (name, build) in cases {
        let enabled = flui_testing::widgets::SharedSignal::new(true);
        let mut t = Tester::mount_in(
            Theme::new(
                ThemeData::light(),
                SwitchedControl {
                    enabled: enabled.clone(),
                    build,
                },
            ),
            window(200, 100),
        );
        t.pump();
        for on in [false, true] {
            enabled.set(on);
            t.pump();
            let report = t.frame().report().build.clone();
            assert_eq!(
                report.builds_run, report.elements_built,
                "{name}, on: {on}: no element builds twice in the frame that turns it: {report:?}"
            );
        }
        t.finish();
    }
}

/// A well rebuilds to attach its painter and to let it go, and for nothing
/// in between: while the painter is attached, hover, press, release and the
/// press-deactivation timer move the state layer and the wave at paint
/// (ADR-0322 §3). A well back at rest attaches it again at the next hover.
///
/// Red-check: rebuild the well from its states listener on every change, and the press
/// builds.
/// ```diff
/// src/ripple.rs
/// -        if !self.painted.get() && self.is_active() {
/// +        if true {
/// ```
///
/// Stays on the widget harness: it reads the builds of the frame that delivers each hover, press
/// and release (`LaidOut::pump_report` after `dispatch_pointer_*`), and the scenario tester's
/// `Frame::report` reports only the frames of its last move of the clock, not those an input
/// act plays.
#[expect(
    deprecated,
    reason = "ADR-0400: reads the build report of the frame that delivers a pointer event"
)]
pub fn a_well_with_its_painter_attached_follows_its_states_without_rebuilding() {
    let states = WidgetStatesController::default();
    let mut laid = lay_out(
        themed(
            Center::new().child(
                InkWell::new()
                    .on_tap(|_ctx| {})
                    .states_controller(states.clone())
                    .child(SizedBox::new(80.0, 40.0)),
            ),
        ),
        tight(200.0, 100.0),
    );
    laid.pump();
    let frame = Duration::from_millis(16);

    laid.dispatch_pointer_hover(100.0, 50.0);
    let hovered = laid.pump_report(frame).build;
    assert!(states.value().contains_state(WidgetState::Hovered));
    assert!(
        hovered.builds_run >= 1,
        "the first hover attaches the painter: {hovered:?}"
    );

    let mut builds = Vec::new();
    laid.dispatch_pointer_down(100.0, 50.0);
    builds.push(("press", laid.pump_report(frame).build.builds_run));
    laid.dispatch_pointer_up(100.0, 50.0);
    builds.push(("release", laid.pump_report(frame).build.builds_run));
    laid.dispatch_pointer_hover(5.0, 5.0);
    builds.push(("leave", laid.pump_report(frame).build.builds_run));
    assert!(!states.value().contains_state(WidgetState::Hovered));
    assert_eq!(
        builds,
        [("press", 0), ("release", 0), ("leave", 0)],
        "a state change under an attached painter repaints without a build"
    );

    // The wave, the press hold and the state layer come to rest, and the
    // well rebuilds without its painter.
    let mut rebuilding_frames = 0;
    for _ in 0..120 {
        if laid.pump_report(frame).build.builds_run > 0 {
            rebuilding_frames += 1;
        }
    }
    assert!(!states.value().contains_state(WidgetState::Pressed));
    assert_eq!(
        rebuilding_frames, 1,
        "coming to rest rebuilds the well once, to detach the painter"
    );

    laid.dispatch_pointer_hover(100.0, 50.0);
    let again = laid.pump_report(frame).build;
    assert!(
        again.builds_run >= 1,
        "a well at rest attaches its painter again: {again:?}"
    );
}

/// A well is hit over its whole box, on its content or beside it: a tap on a part of the well
/// its label does not cover taps the well once and reaches nothing behind it, as Flutter's
/// `InkWell` does over the opaque region it hit-tests. Behind the well, an opaque `Listener`
/// counts the contacts that reach it and an opaque `GestureDetector` the taps.
///
/// Red-check: let the well's node defer to its content (`HitTestBehavior::Translucent`), and
/// the contact beside the label also reaches the listener behind. The detector behind still
/// loses the tap to the well in the gesture arena, so its count alone cannot see the break.
/// ```diff
/// src/ink_well.rs
/// -            .behavior(HitTestBehavior::Opaque)
/// +            .behavior(HitTestBehavior::Translucent)
/// ```
pub fn a_well_is_hit_over_its_whole_box_and_hides_what_is_behind() {
    use flui_sdk::painting::Alignment;
    use flui_sdk::rendering::HitTestBehavior;
    use flui_sdk::widgets::{Align, GestureDetector, Listener, Stack};

    let log = TapLog::default();
    let (behind, on_well) = (logging(&log, "tap behind"), logging(&log, "tap well"));
    let contact = Rc::clone(&log);
    let mut t = Tester::mount_in(
        Stack::new((
            Listener::new()
                .behavior(HitTestBehavior::Opaque)
                .on_pointer_down(move |_ctx, _dispatch| contact.borrow_mut().push("down behind"))
                .child(
                    GestureDetector::new()
                        .behavior(HitTestBehavior::Opaque)
                        .on_tap(move |ctx| behind(ctx))
                        .child(
                            SizedBox::new(200.0, 100.0).child(
                                Align::new(Alignment::BOTTOM_LEFT).child(Text::new("Behind")),
                            ),
                        ),
                ),
            InkWell::new().on_tap(move |ctx| on_well(ctx)).child(
                SizedBox::new(200.0, 100.0)
                    .child(Align::new(Alignment::TOP_LEFT).child(Text::new("Well"))),
            ),
        )),
        window(200, 100),
    );
    t.perform(&tap_at(LogicalPoint::new(150.0, 70.0)));
    t.pump();
    assert_eq!(
        *log.borrow(),
        ["tap well"],
        "the tap beside the label taps the well once and reaches nothing behind it"
    );
    t.expect_finding(
        flui_protocol::audit::AuditRule::NoKeyboard,
        "the detector behind the well has no focus",
    );
    t.finish();
}

/// Each press a well takes reaches its own handler and no other: a double tap does not also
/// fire the tap, a long press does not fire it either, and the secondary button fires only
/// its own. Flutter 3.50.1's `InkWell` gives the same answers (`ink_well.dart`'s
/// `handleTap`, `handleDoubleTap`, `handleLongPress`, `handleSecondaryTap`).
pub fn each_press_of_a_well_reaches_its_own_handler() {
    type Act = fn(&mut Tester);
    let cases: [(&str, Act, &[&str]); 4] = [
        ("tap", |t| t.tap(&find::text("Well")), &["tap"]),
        ("double tap", double_tap, &["double"]),
        (
            "long press",
            |t| t.long_press(&find::text("Well")),
            &["long"],
        ),
        (
            "secondary tap",
            |t| t.secondary_tap(&find::text("Well")),
            &["secondary"],
        ),
    ];
    for (name, act, expected) in cases {
        let log: TapLog = Rc::default();
        let (tap, double, long, secondary) = (log.clone(), log.clone(), log.clone(), log.clone());
        let mut t = Tester::mount_in(
            InkWell::new()
                .child(labelled(60.0, 40.0))
                .on_tap(move |_| tap.borrow_mut().push("tap"))
                .on_double_tap(move |_| double.borrow_mut().push("double"))
                .on_long_press(move |_| long.borrow_mut().push("long"))
                .on_secondary_tap(move |_| secondary.borrow_mut().push("secondary")),
            window(60, 40),
        );
        act(&mut t);
        if name == "tap" {
            assert!(
                log.borrow().is_empty(),
                "a lone tap waits for the double-tap timeout"
            );
        }
        t.pump_for(Duration::from_millis(400));
        assert_eq!(log.borrow().as_slice(), expected, "{name}");
        t.expect_finding(
            flui_protocol::audit::AuditRule::NoAlternative,
            "the well alone hears the double tap",
        );
        t.finish();
    }
}

/// A well whose only handler is a press other than the tap is enabled and answers that press:
/// Flutter's `isWidgetEnabled` counts every press callback, not only `onTap`.
pub fn a_well_with_only_another_press_is_enabled() {
    type Mount = fn(InkWell, TapLog) -> InkWell;
    type Act = fn(&mut Tester);
    let cases: [(&str, Mount, Act); 3] = [
        (
            "double tap",
            |well, log| well.on_double_tap(move |_| log.borrow_mut().push("double tap")),
            double_tap,
        ),
        (
            "long press",
            |well, log| well.on_long_press(move |_| log.borrow_mut().push("long press")),
            |t| t.long_press(&find::text("Well")),
        ),
        (
            "secondary tap",
            |well, log| well.on_secondary_tap(move |_| log.borrow_mut().push("secondary tap")),
            |t| t.secondary_tap(&find::text("Well")),
        ),
    ];
    for (name, mount, act) in cases {
        let log: TapLog = Rc::default();
        let states = WidgetStatesController::default();
        let well = InkWell::new()
            .child(labelled(60.0, 40.0))
            .states_controller(states.clone());
        let mut t = Tester::mount_in(mount(well, log.clone()), window(60, 40));
        assert!(
            !states.value().contains_state(WidgetState::Disabled),
            "a {name} handler enables the well"
        );
        act(&mut t);
        t.pump_for(Duration::from_millis(400));
        assert_eq!(log.borrow().as_slice(), [name]);
        assert_eq!(
            click_of(&t.read(&find::text("Well"))),
            None,
            "a well without a tap handler offers no click"
        );
        if name != "long press" {
            t.expect_finding(
                flui_protocol::audit::AuditRule::NoAlternative,
                "the press is the well's one way",
            );
        }
        t.finish();
    }
}

/// A press the well has no handler for reaches the detector around it: the well takes a
/// primary press only while one of its primary presses has a handler and the secondary button
/// only while its secondary tap has one, as Flutter 3.50.1's `InkWell` wires its detector
/// (`_primaryButtonEnabled`, `_secondaryButtonEnabled`).
pub fn a_press_the_well_does_not_take_reaches_the_detector_around_it() {
    type Mount = fn(InkWell) -> InkWell;
    type Act = fn(&mut Tester);
    let cases: [(&str, Mount, Act); 2] = [
        (
            "secondary tap on a tapping well",
            |well| well.on_tap(|_| {}),
            |t| t.secondary_tap(&find::text("Well")),
        ),
        (
            "tap on a well with only a secondary tap",
            |well| well.on_secondary_tap(|_| {}),
            |t| t.tap(&find::text("Well")),
        ),
    ];
    for (name, mount, act) in cases {
        let log: TapLog = Rc::default();
        let (tap, secondary) = (log.clone(), log.clone());
        let mut t = Tester::mount_in(
            GestureDetector::new()
                .on_tap(move |_| tap.borrow_mut().push("outer"))
                .on_secondary_tap(move |_| secondary.borrow_mut().push("outer"))
                .child(mount(InkWell::new().child(labelled(60.0, 40.0)))),
            window(60, 40),
        );
        act(&mut t);
        t.pump_for(Duration::from_millis(400));
        assert_eq!(log.borrow().as_slice(), ["outer"], "{name}");
        t.expect_finding(
            flui_protocol::audit::AuditRule::NoAlternative,
            "only the presses are under test",
        );
        t.finish();
    }
}

/// Two taps on the well's centre, past the double-tap minimum between them (40 ms in Flutter
/// 3.50.1).
fn double_tap(t: &mut Tester) {
    let finger = HeldPointer::touch();
    let at = LogicalPoint::new(30.0, 20.0);
    finger.press(t, at);
    finger.release(t);
    t.pump_for(Duration::from_millis(50));
    finger.press(t, at);
    finger.release(t);
}
/// A rebuild that adds a press the well did not take gives it the recognizer for it, and one
/// that takes the press away removes it, so the press goes to the detector around the well
/// again: the well's presses, the tap among them, follow its view.
pub fn a_rebuild_changes_the_presses_a_well_answers() {
    let log: TapLog = Rc::default();
    let presses = flui_testing::widgets::SharedSignal::new(Presses {
        tap: true,
        secondary_tap: false,
    });
    let mut t = Tester::mount_in(
        PressesProbe {
            presses: presses.clone(),
            log: log.clone(),
        },
        window(60, 40),
    );
    let rebuild = |t: &mut Tester, tap, secondary_tap| {
        presses.set(Presses { tap, secondary_tap });
        t.pump();
    };
    let secondary = |t: &mut Tester| t.secondary_tap(&find::text("Well"));
    let tap = |t: &mut Tester| {
        t.tap(&find::text("Well"));
        t.pump_for(Duration::from_millis(400));
    };
    secondary(&mut t);
    rebuild(&mut t, true, true);
    secondary(&mut t);
    rebuild(&mut t, true, false);
    secondary(&mut t);
    rebuild(&mut t, false, true);
    tap(&mut t);
    rebuild(&mut t, true, true);
    tap(&mut t);
    assert_eq!(
        log.borrow().as_slice(),
        [
            "outer secondary",
            "secondary",
            "outer secondary",
            "outer tap",
            "tap"
        ],
        "each press reaches the well exactly while the view gives it a handler"
    );
    t.expect_finding(
        flui_protocol::audit::AuditRule::NoAlternative,
        "only the presses are under test",
    );
    t.finish();
}

/// The presses [`PressesProbe`] gives its well a handler for.
#[derive(Clone, Copy, PartialEq)]
struct Presses {
    tap: bool,
    secondary_tap: bool,
}

/// A well with the handlers `presses` names, inside a detector that logs the taps and the
/// secondary taps the well leaves to it.
#[derive(Clone, StatefulView)]
struct PressesProbe {
    presses: flui_testing::widgets::SharedSignal<Presses>,
    log: TapLog,
}

struct PressesProbeState {
    presses: Signal<Presses>,
}

impl StatefulView for PressesProbe {
    type State = PressesProbeState;
    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        PressesProbeState {
            presses: self.presses.bind(ctx),
        }
    }
}

impl ViewState<PressesProbe> for PressesProbeState {
    fn build(&self, view: &PressesProbe, ctx: &dyn BuildContext) -> impl IntoView {
        let presses = self.presses.get(ctx);
        let mut well = InkWell::new().child(labelled(60.0, 40.0));
        if presses.tap {
            let log = view.log.clone();
            well = well.on_tap(move |_| log.borrow_mut().push("tap"));
        }
        if presses.secondary_tap {
            let log = view.log.clone();
            well = well.on_secondary_tap(move |_| log.borrow_mut().push("secondary"));
        }
        let (tap, secondary) = (view.log.clone(), view.log.clone());
        GestureDetector::new()
            .on_tap(move |_| tap.borrow_mut().push("outer tap"))
            .on_secondary_tap(move |_| secondary.borrow_mut().push("outer secondary"))
            .child(well)
    }
}

/// What a well plays on `platform` for a tap, for Enter and for a long press.
/// `modes` are the switches around the well, the innermost first.
fn clicks_of(platform: TargetPlatform, modes: &[bool]) -> [Vec<SystemSound>; 3] {
    let system = RecordedSounds::default();
    let provided = system.clone();
    let mut t = Tester::mount_in(
        modes.iter().fold(
            Center::new()
                .child(
                    InkWell::new()
                        .on_tap(|_| ())
                        .on_long_press(|_| ())
                        .child(labelled(60.0, 40.0)),
                )
                .boxed(),
            |inner, enabled| PressFeedbackMode::new(inner).enabled(*enabled).boxed(),
        ),
        TestWindow::new(WindowSpec::new(200, 200).platform(platform))
            .capability::<SoundCapability>(move |_: &ProviderContext<'_>| {
                Ok::<_, Unsupported>(SystemSounds::new(provided.clone()))
            }),
    );
    t.tap(&find::text("Well"));
    let tap = system.take_played();
    t.press_keys_on(&find::text("Well"), &["Enter"]);
    let key = system.take_played();
    t.long_press(&find::text("Well"));
    let long_press = system.take_played();
    t.finish();
    [tap, key, long_press]
}

/// Android clicks for a tap and for the key that stands for one, iOS for a long press, a desktop
/// for neither (Flutter's `Feedback`), and nothing plays under a mode that switches it off,
/// whatever a mode inside says.
#[test]
fn a_well_answers_a_press_with_the_click_of_its_platform() {
    let click = || vec![SystemSound::Click];
    for (platform, expected) in [
        (TargetPlatform::Android, [click(), click(), vec![]]),
        (TargetPlatform::iOS, [vec![], vec![], click()]),
        (TargetPlatform::Windows, [vec![], vec![], vec![]]),
    ] {
        for (modes, enabled) in [
            (&[][..], true),
            (&[true], true),
            (&[false], false),
            (&[true, false], false),
            (&[false, true], false),
        ] {
            assert_eq!(
                clicks_of(platform, modes),
                if enabled {
                    expected.clone()
                } else {
                    [vec![], vec![], vec![]]
                },
                "{platform:?} under the modes {modes:?}, the innermost first"
            );
        }
    }
}
