//! `RawButton`: a press opens an `EventContext` through the button's
//! `WriterSource` and writes a signal (ADR-0086). Pointer and assistive
//! technology both reach it; without a callback it is disabled.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use flui_interaction::events::{PointerEvent, make_move_event_for_id};
use flui_interaction::pointer::HitTestBehavior;
use flui_platform::input::pointer::{PenTool, PointerButtons, PointerId, PointerKind};
use flui_protocol::audit::AuditRule;
use flui_protocol::geometry::LogicalPoint;
use flui_semantics::SemanticsRole;
use flui_testing::a11y::{Action, ActionRequest, NodeId, TreeId};
use flui_view::prelude::*;
use flui_view::{SignalError, WriterSource};
use flui_widgets::{
    Action as IntentAction, ActionOutcome, Actions, ActivateIntent, ActivationPressIntent,
    ButtonActivateIntent, Focus, FocusRing, GestureDetector,
};
use flui_widgets::{
    Column, RawButton, Semantics, Text, WidgetState, WidgetStates, WidgetStatesController,
};

use flui_testing::scenario::{HeldPointer, Tester, find};

use crate::common::{in_window, loosely, texts_at};
use crate::keyboard_focus::{press, tab};

/// Why a mounted subject of this file breaks a rule of the screen: it stands alone, and what
/// answers for it (its name, its keys, the action beside the gesture) is the application's.
const BARE: &str = "the subject stands alone, without what an application puts around it";

/// What a press does, chosen by the test.
#[derive(Clone, Copy)]
enum Press {
    /// `count += step`.
    Add(u32),
    /// Write a released signal, then nothing else.
    Released,
}

/// The count signal and its writer source, handed out by `init_state` so the test can
/// read the value without a frame.
type Seen = Rc<RefCell<Option<(Signal<u32>, WriterSource)>>>;

/// A counter: the count as text, and a button labelled `Press` whose press
/// the test chooses.
#[derive(Clone, StatefulView)]
struct Counter {
    press: Press,
    seen: Seen,
}

struct CounterState {
    count: Signal<u32>,
    released: Signal<u32>,
    writer: WriterSource,
}

impl StatefulView for Counter {
    type State = CounterState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        // A handle kept past its slot: released on a graph no presentation owns.
        let gone = flui_view::Reactive::new();
        let released = gone.signal(0);
        gone.release(released.slot());
        CounterState {
            count: ctx.signal(0),
            released,
            writer: ctx.writer_source(),
        }
    }
}

impl ViewState<Counter> for CounterState {
    fn build(&self, view: &Counter, ctx: &dyn BuildContext) -> impl IntoView {
        view.seen
            .borrow_mut()
            .get_or_insert_with(|| (self.count, self.writer.clone()));
        let count = self.count;
        let released = self.released;
        let button = RawButton::new(Text::new("Press"));
        let button = match view.press {
            Press::Add(step) => button.on_pressed(move |ctx| count.update(ctx, |n| *n += step)),
            Press::Released => button.on_pressed(move |ctx| released.set(ctx, 1)),
        };
        Column::new((Text::new(count.get(ctx).to_string()), button))
    }
}

fn counter(press: Press) -> (Counter, Seen) {
    let seen: Seen = Rc::new(RefCell::new(None));
    (
        Counter {
            press,
            seen: Rc::clone(&seen),
        },
        seen,
    )
}

fn value(seen: &Seen) -> Result<u32, SignalError> {
    let seen = seen.borrow();
    let (sig, writer) = seen.as_ref().expect("the counter built");
    writer.write(|ctx| sig.peek(ctx, |v| *v))
}

/// The node of the button: the one labelled with the button's text.
fn button_node(app: &mut Tester) -> (flui_testing::a11y::A11yTree, NodeId) {
    app.pump();
    let tree = app.platform().accessibility_tree();
    let id = tree
        .find_by_label("Press")
        .unwrap_or_else(|error| panic!("one node labelled \"Press\": {error}\n{}", tree.describe()))
        .id();
    (tree, id)
}

#[test]
pub(crate) fn raw_button_press_is_reachable_through_a_platform_click() {
    let (root, seen) = counter(Press::Add(1));
    let mut app = loosely(root, 400.0);
    let (tree, id) = button_node(&mut app);
    let node = tree.find_by_label("Press").expect("located a moment ago");
    assert!(
        node.supports_action(Action::Click),
        "an enabled button advertises a click. Tree was:\n{}",
        tree.describe()
    );
    assert_eq!(
        format!("{:?}", node.role()),
        "Button",
        "{}",
        tree.describe()
    );
    assert!(!node.is_disabled());

    app.platform()
        .accessibility_action(ActionRequest {
            action: Action::Click,
            target_tree: TreeId::ROOT,
            target_node: id,
            data: None,
        })
        .expect("a click on a node advertising one resolves");
    assert_eq!(
        value(&seen),
        Ok(1),
        "the press runs inside the platform request's dispatch, as Enter does, \
         and its signal write is accepted there"
    );

    app.pump();
    assert_eq!(value(&seen), Ok(1), "no later frame replays the press");
    assert!(
        !texts_at(&mut app, "1").is_empty(),
        "the count's reader rebuilt"
    );
    app.finish();
}

#[test]
pub(crate) fn a_refused_write_in_a_press_is_reported_not_panicked() {
    let (root, seen) = counter(Press::Released);
    let mut app = loosely(root, 400.0);

    let ((), log) = flui_testing::log_capture::capture(|| app.tap(&find::text("Press")));

    assert!(
        log.contains("an event callback's signal write was refused"),
        "the refusal is logged at the dispatch boundary: {log}"
    );
    assert_eq!(value(&seen), Ok(0), "other state is intact");
    assert!(
        !texts_at(&mut app, "0").is_empty(),
        "and the tree still lays out"
    );
    app.finish();
}

/// The keyboard reaches an enabled button the way a tap does: Tab focuses it,
/// Enter and Space activate it, and so does a shortcut bound to
/// `ButtonActivateIntent`. A button without `on_pressed` takes no focus.
#[test]
pub(crate) fn raw_button_activates_from_the_keyboard() {
    use std::cell::Cell;

    use flui_platform::input::keyboard::{Key, NamedKey};
    use flui_widgets::{ButtonActivateIntent, Shortcuts, SingleActivator};
    use flui_widgets::{Row, SizedBox};

    let presses = Rc::new(Cell::new(0));
    let counted = Rc::clone(&presses);
    let mut app = in_window(
        Shortcuts::new(Row::new((
            RawButton::new(SizedBox::new(40.0, 40.0)),
            RawButton::new(SizedBox::new(40.0, 40.0))
                .on_pressed(move |_ctx| counted.set(counted.get() + 1)),
        )))
        .shortcut(SingleActivator::character("b"), ButtonActivateIntent),
        800,
        600,
    );
    let manager = app.platform().focus_manager();

    assert!(tab(&mut app), "Tab finds the enabled button");
    let focused = manager.primary_focus().expect("a button has the focus");
    assert!(press(&mut app, &Key::Named(NamedKey::Enter)));
    assert_eq!(presses.get(), 1, "Enter presses it");
    let _ = press(&mut app, &Key::character(" "));
    assert_eq!(presses.get(), 2, "Space presses it");
    assert!(press(&mut app, &Key::character("b")));
    assert_eq!(
        presses.get(),
        3,
        "a ButtonActivateIntent shortcut presses it"
    );

    let _ = tab(&mut app);
    assert!(
        manager
            .primary_focus()
            .is_some_and(|node| Rc::ptr_eq(&node, &focused)),
        "Tab stays on the enabled button: the disabled one is not a Tab stop"
    );
    app.expect_finding(AuditRule::Unnamed, BARE);
    app.finish();
}

/// The same button made two ways, so one test body compares them.
#[derive(Clone, Copy, Debug, PartialEq)]
enum ButtonKind {
    /// [`RawButton`].
    Raw,
    /// The public wrappers a button is composed from by hand.
    Wrappers,
}

type OnPress = Rc<dyn Fn(&mut EventContext<'_>)>;

/// A button composed from the public wrappers: what `RawButton` must stay
/// indistinguishable from to assistive technology and to the gesture arena
/// (ADR-0322 §6).
#[derive(Clone, StatelessView)]
struct WrapperButton {
    on_pressed: Option<OnPress>,
    child: BoxedView,
}

#[derive(Clone)]
struct WrapperPress(Option<OnPress>);

impl WrapperPress {
    fn run(&self, ctx: &mut EventContext<'_>) -> ActionOutcome {
        match &self.0 {
            Some(on_pressed) => {
                on_pressed(ctx);
                ActionOutcome::Performed
            }
            None => ActionOutcome::NotPerformed,
        }
    }
}

impl IntentAction<ActivateIntent> for WrapperPress {
    fn is_enabled(&self, _intent: &ActivateIntent) -> bool {
        self.0.is_some()
    }

    fn invoke(&self, ctx: &mut EventContext<'_>, _intent: &ActivateIntent) -> ActionOutcome {
        self.run(ctx)
    }
}

impl IntentAction<ButtonActivateIntent> for WrapperPress {
    fn is_enabled(&self, _intent: &ButtonActivateIntent) -> bool {
        self.0.is_some()
    }

    fn invoke(&self, ctx: &mut EventContext<'_>, _intent: &ButtonActivateIntent) -> ActionOutcome {
        self.run(ctx)
    }
}

impl IntentAction<ActivationPressIntent> for WrapperPress {
    fn is_enabled(&self, _intent: &ActivationPressIntent) -> bool {
        self.0.is_some()
    }

    fn invoke(
        &self,
        _ctx: &mut EventContext<'_>,
        _intent: &ActivationPressIntent,
    ) -> ActionOutcome {
        ActionOutcome::Performed
    }
}

impl StatelessView for WrapperButton {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        let enabled = self.on_pressed.is_some();
        let press = WrapperPress(self.on_pressed.clone());
        let actions = Actions::new(
            Focus::new(FocusRing::new(self.child.clone()))
                .can_request_focus(enabled)
                .debug_label("RawButton"),
        )
        .action::<ActivateIntent>(press.clone())
        .action::<ButtonActivateIntent>(press.clone())
        .action::<ActivationPressIntent>(press);
        let mut detector = GestureDetector::new()
            .behavior(HitTestBehavior::Opaque)
            .child(actions);
        if let Some(handler) = self.on_pressed.clone() {
            detector = detector.on_tap(move |ctx| handler(ctx));
        }
        Semantics::new()
            .container(true)
            .role(SemanticsRole::Button)
            .enabled(enabled)
            .child(detector)
    }
}

/// A button over `child`, made as `made` says; `on_pressed` absent disables it.
fn button(kind: ButtonKind, on_pressed: Option<OnPress>, child: impl IntoView) -> BoxedView {
    match kind {
        ButtonKind::Raw => {
            let button = RawButton::new(child);
            match on_pressed {
                Some(on_pressed) => button.on_pressed(move |ctx| on_pressed(ctx)).boxed(),
                None => button.boxed(),
            }
        }
        ButtonKind::Wrappers => WrapperButton {
            on_pressed,
            child: child.into_view().boxed(),
        }
        .boxed(),
    }
}

/// What a scene's presses recorded, in order.
type PressLog = Rc<RefCell<Vec<&'static str>>>;

fn logging(log: &PressLog, name: &'static str) -> OnPress {
    let log = Rc::clone(log);
    Rc::new(move |_ctx: &mut EventContext<'_>| {
        log.borrow_mut().push(name);
    })
}

/// The accessibility tree of a button is the tree of the wrappers it
/// replaces: every node, property, action and bound, enabled and disabled,
/// with and without the keyboard focus.
///
/// Red-check: drop the `on_click` the node takes from its tap slot (the
/// enabled rows lose the click action).
/// ```diff
/// src/interaction/node.rs
/// -                actions = actions.on_click_with(self.tap.click_arguments(), self.tap.click());
/// +                let _ = &mut actions;
/// ```
#[test]
pub(crate) fn raw_button_a11y_tree_matches_wrappers() {
    for enabled in [true, false] {
        for focused in [false, true] {
            let tree = |kind: ButtonKind| {
                let log = PressLog::default();
                let on_pressed = enabled.then(|| logging(&log, "press"));
                let mut app = loosely(
                    Column::new((
                        Text::new("Above"),
                        button(kind, on_pressed, Text::new("Press")),
                    )),
                    400.0,
                );
                if focused {
                    let moved = tab(&mut app);
                    assert_eq!(moved, enabled, "Tab reaches an enabled button only");
                    app.pump();
                }
                app.pump();
                let tree = app.platform().accessibility_tree();
                let clicks = tree
                    .find_by_label("Press")
                    .expect("the button is one node named by its label")
                    .supports_action(Action::Click);
                assert_eq!(
                    clicks, enabled,
                    "{kind:?}: only an enabled button offers a click"
                );
                let outcome = format!("{:#?}", tree.raw());
                app.finish();
                outcome
            };
            let (raw, wrappers) = (tree(ButtonKind::Raw), tree(ButtonKind::Wrappers));
            assert!(
                raw.contains("Button"),
                "the tree describes a button:\n{raw}"
            );
            assert_eq!(
                raw, wrappers,
                "enabled={enabled} focused={focused}: the button's tree is the wrappers' tree"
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

const CONTACTS: [Contact; 4] = [
    Contact::Tap,
    Contact::DragPastSlop,
    Contact::LongPress,
    Contact::Cancel,
];

/// Makes `contact` starting at `(x, y)` and settles.
fn contact(app: &mut Tester, contact: Contact, x: f64, y: f64) {
    use std::time::Duration;

    HeldPointer::touch().press(app, LogicalPoint::new(x, y));
    match contact {
        Contact::Tap => HeldPointer::touch().release(app),
        Contact::DragPastSlop => {
            let points =
                [10.0, 20.0, 30.0, 40.0, 50.0, 60.0].map(|moved| LogicalPoint::new(x, y - moved));
            HeldPointer::touch().sweep(app, &points);
            HeldPointer::touch().release(app);
        }
        Contact::LongPress => {
            app.pump_for(Duration::from_millis(800));
            HeldPointer::touch().release(app);
        }
        Contact::Cancel => HeldPointer::touch().cancel(app),
    }
    app.pump_for(Duration::from_millis(400));
}

/// A button at the top of a vertical scrollable, over content taller than
/// the viewport.
fn scrollable_scene(kind: ButtonKind, log: &PressLog) -> flui_widgets::SizedBox {
    use flui_widgets::{SingleChildScrollView, SizedBox};

    SizedBox::new(300.0, 200.0).child(SingleChildScrollView::new().child(Column::new((
        button(
            kind,
            Some(logging(log, "press")),
            SizedBox::new(300.0, 60.0).child(Text::new("Press")),
        ),
        SizedBox::new(300.0, 2_000.0),
    ))))
}

/// What a contact left behind: the presses, and where the label ended up.
fn outcome(app: &mut Tester, log: &PressLog) -> (Vec<&'static str>, String) {
    let label = texts_at(app, "Press");
    (log.borrow().clone(), format!("{label:?}"))
}

/// A button in a scrollable enters the arena as a `GestureDetector` does: a
/// tap presses it, a drag past the slop scrolls and presses nothing, and a
/// long press and a cancel end as they do for the wrappers.
///
/// Red-check: give the node's listener no recognizers (a tap presses
/// nothing).
/// ```diff
/// src/interaction/node.rs
/// -            .recognizers(self.recognizers.recognizer_set(None));
/// +            ;
/// ```
#[test]
pub(crate) fn raw_button_in_scrollable_contests_like_gesture_detector() {
    for made_contact in CONTACTS {
        let run = |kind: ButtonKind| {
            let log = PressLog::default();
            let mut app = loosely(scrollable_scene(kind, &log), 400.0);
            let before = outcome(&mut app, &log).1;
            contact(&mut app, made_contact, 150.0, 30.0);
            let (presses, after) = outcome(&mut app, &log);
            let outcome = (presses, before != after);
            app.finish();
            outcome
        };
        let (raw, wrappers) = (run(ButtonKind::Raw), run(ButtonKind::Wrappers));
        assert_eq!(raw, wrappers, "{made_contact:?}");
        match made_contact {
            Contact::Tap => assert_eq!(raw, (vec!["press"], false)),
            Contact::DragPastSlop => assert_eq!(raw, (vec![], true), "the drag scrolls"),
            Contact::Cancel => assert_eq!(raw, (vec![], false)),
            Contact::LongPress => {}
        }
    }
}

/// A button inside a button: the inner one wins a contact over it, the outer
/// one a contact beside it, as nested `GestureDetector`s do.
///
/// Red-check: make the node's hit test skip its child (the outer button
/// takes the inner one's taps).
/// ```diff
/// /crates/flui-objects/src/interaction/interactive.rs
/// -        .hit(|node| Hit::behind_child(node.pointer.behavior()))
/// +        .hit(|_| Hit::ABSORB)
/// ```
#[test]
pub(crate) fn nested_raw_button_contests_like_gesture_detector() {
    use flui_widgets::SizedBox;

    for made_contact in CONTACTS {
        for (place, y) in [("inner", 60.0), ("outer", 20.0)] {
            let run = |kind: ButtonKind| {
                let log = PressLog::default();
                let inner = button(
                    kind,
                    Some(logging(&log, "inner")),
                    SizedBox::new(200.0, 40.0),
                );
                let outer = button(
                    kind,
                    Some(logging(&log, "outer")),
                    Column::new((SizedBox::new(200.0, 40.0), inner)),
                );
                let mut app = loosely(outer, 400.0);
                contact(&mut app, made_contact, 100.0, y);
                let outcome = log.borrow().clone();
                app.expect_finding(AuditRule::Unnamed, BARE);
                app.finish();
                outcome
            };
            let (raw, wrappers) = (run(ButtonKind::Raw), run(ButtonKind::Wrappers));
            assert_eq!(raw, wrappers, "{made_contact:?} over the {place} button");
            if matches!(made_contact, Contact::Tap) {
                assert_eq!(raw, [place], "a tap presses the button under it");
            }
        }
    }
}

/// A button whose test turns it off and on: enabled, it presses into `log`;
/// disabled, it has no callback. An enclosing binding for the keyboard
/// activation logs `"outer"`.
#[derive(Clone, StatefulView)]
struct Switched {
    enabled: flui_testing::fixture::SharedSignal<bool>,
    log: PressLog,
}

struct SwitchedState {
    enabled: Signal<bool>,
}

struct Outer(PressLog);

impl IntentAction<ActivateIntent> for Outer {
    fn invoke(&self, _ctx: &mut EventContext<'_>, _intent: &ActivateIntent) -> ActionOutcome {
        self.0.borrow_mut().push("outer");
        ActionOutcome::Performed
    }
}

impl StatefulView for Switched {
    type State = SwitchedState;
    fn create_state(&self, ctx: &dyn flui_view::LifecycleContext) -> Self::State {
        SwitchedState {
            enabled: self.enabled.bind(ctx),
        }
    }
}

impl ViewState<Switched> for SwitchedState {
    fn build(&self, view: &Switched, ctx: &dyn BuildContext) -> impl IntoView {
        let on_pressed = self.enabled.get(ctx).then(|| logging(&view.log, "press"));
        Actions::new(button(
            ButtonKind::Raw,
            on_pressed,
            flui_widgets::SizedBox::new(120.0, 60.0).child(Text::new("Press")),
        ))
        .action::<ActivateIntent>(Outer(Rc::clone(&view.log)))
    }
}

/// One switch turns a button off in every part (ADR-0322 §2): its semantics
/// say disabled and offer no click, a tap presses nothing, it is not a Tab
/// stop and gives up the focus it holds, and the keyboard activation stops
/// at it instead of reaching a binding above. A contact in flight when the
/// button is disabled presses nothing when it lifts. Turned on again, every
/// part works.
///
/// Red-check: drop the switch from the node's focus configuration (the
/// disabled button stays a Tab stop), or from its semantics (the node does
/// not read as disabled). A button without a callback has no tap and no
/// press to run, so the pointer and action rows of the switch are checked
/// on the node itself (`switch_tests` beside it).
/// ```diff
/// src/interaction/node.rs
/// -                Some(config.can_request_focus.unwrap_or(true) && self.operable());
/// +                Some(config.can_request_focus.unwrap_or(true));
/// ```
/// ```diff
/// src/interaction/node.rs
/// -            .map(|described| described.build().enabled(view.enabled));
/// +            .map(|described| described.build());
/// ```
#[test]
pub(crate) fn disabled_raw_button_is_disabled_in_every_part() {
    use flui_platform::input::keyboard::{Key, NamedKey};

    let enabled = flui_testing::fixture::SharedSignal::new(true);
    let log = PressLog::default();
    let mut app = loosely(
        Switched {
            enabled: enabled.clone(),
            log: Rc::clone(&log),
        },
        400.0,
    );
    let manager = app.platform().focus_manager();
    let offers_click = |app: &mut Tester| {
        let (tree, _id) = button_node(app);
        let node = tree.find_by_label("Press").expect("the button's node");
        (node.supports_action(Action::Click), node.is_disabled())
    };
    let enter = |app: &mut Tester| press(app, &Key::Named(NamedKey::Enter));

    // Enabled: every part works.
    assert_eq!(offers_click(&mut app), (true, false));
    contact(&mut app, Contact::Tap, 20.0, 20.0);
    assert!(tab(&mut app), "an enabled button is a Tab stop");
    let _ = enter(&mut app);
    assert_eq!(*log.borrow(), ["press", "press"]);

    // A contact goes down, and the button is disabled under it.
    HeldPointer::touch().press(&mut app, LogicalPoint::new(20.0, 20.0));
    enabled.set(false);
    app.pump();
    HeldPointer::touch().release(&mut app);
    app.pump_for(std::time::Duration::from_millis(400));
    assert_eq!(
        *log.borrow(),
        ["press", "press"],
        "a contact in flight when the button is disabled presses nothing"
    );

    // Disabled: each part is off.
    assert_eq!(
        offers_click(&mut app),
        (false, true),
        "semantics say disabled and offer no click"
    );
    assert!(
        manager.primary_focus().is_none(),
        "a disabled button gives up the focus it holds"
    );
    contact(&mut app, Contact::Tap, 20.0, 20.0);
    assert!(!tab(&mut app), "a disabled button is not a Tab stop");
    assert_eq!(
        *log.borrow(),
        ["press", "press"],
        "a tap on a disabled button presses nothing"
    );

    // Enabled again.
    enabled.set(true);
    app.pump();
    assert_eq!(offers_click(&mut app), (true, false));
    contact(&mut app, Contact::Tap, 20.0, 20.0);
    assert!(tab(&mut app));
    let _ = enter(&mut app);
    assert_eq!(*log.borrow(), ["press", "press", "press", "press"]);

    // Disabled while it holds the focus: the key activates nothing, here
    // or above.
    enabled.set(false);
    app.pump();
    let _ = enter(&mut app);
    assert_eq!(
        *log.borrow(),
        ["press", "press", "press", "press"],
        "the activation key reaches neither the disabled button nor the action above it"
    );
    app.finish();
}

/// A button under a gesture scope whose settings the test switches.
#[derive(Clone, StatefulView)]
struct UnderPolicy {
    slow: flui_testing::fixture::SharedSignal<bool>,
    log: PressLog,
}

struct UnderPolicyState {
    slow: Signal<bool>,
}

impl StatefulView for UnderPolicy {
    type State = UnderPolicyState;
    fn create_state(&self, ctx: &dyn flui_view::LifecycleContext) -> Self::State {
        UnderPolicyState {
            slow: self.slow.bind(ctx),
        }
    }
}

impl ViewState<UnderPolicy> for UnderPolicyState {
    fn build(&self, view: &UnderPolicy, ctx: &dyn BuildContext) -> impl IntoView {
        let timeout = if self.slow.get(ctx) { 400 } else { 300 };
        let settings = flui_interaction::gesture::GestureSettings::default()
            .with_double_tap_timeout(std::time::Duration::from_millis(timeout));
        crate::gesture_settings::SettingsScope::new(
            settings,
            button(
                ButtonKind::Raw,
                Some(logging(&view.log, "press")),
                flui_widgets::SizedBox::new(120.0, 60.0).child(Text::new("Press")),
            ),
        )
    }
}

/// A changed gesture policy rebuilds a button's recognizers from the press
/// it holds, and the scope's rebuild updates the button: the button
/// presses before the change, after it, and after it is changed back.
///
/// Red-check: rebuild the node's recognizers from an empty factory list on
/// a dependency change, and the tap after the policy change presses
/// nothing.
/// ```diff
/// src/interaction/node.rs
/// -            tap.factory()
/// -                .into_iter()
/// -                .collect::<SmallVec<[FactoryEntry; 1]>>()
/// +            SmallVec::<[FactoryEntry; 1]>::new()
/// ```
#[test]
pub(crate) fn a_raw_button_presses_after_its_gesture_policy_changes() {
    let slow = flui_testing::fixture::SharedSignal::new(false);
    let log = PressLog::default();
    let mut app = loosely(
        UnderPolicy {
            slow: slow.clone(),
            log: Rc::clone(&log),
        },
        400.0,
    );
    contact(&mut app, Contact::Tap, 20.0, 20.0);
    assert_eq!(*log.borrow(), ["press"], "the button presses");

    slow.set(true);
    app.pump();
    contact(&mut app, Contact::Tap, 20.0, 20.0);
    assert_eq!(
        *log.borrow(),
        ["press", "press"],
        "the button presses under the changed policy"
    );

    slow.set(false);
    app.pump();
    contact(&mut app, Contact::Tap, 20.0, 20.0);
    assert_eq!(
        *log.borrow(),
        ["press", "press", "press"],
        "the button presses under the policy it started with"
    );
    app.finish();
}

/// An intent no button binds, which a binding above the button answers.
#[derive(Clone, Copy, Debug)]
struct Archive;
impl flui_widgets::Intent for Archive {}

/// Logs `name` when it answers `Archive`.
struct Archiving {
    log: PressLog,
    name: &'static str,
}

impl IntentAction<Archive> for Archiving {
    fn invoke(&self, _ctx: &mut EventContext<'_>, _intent: &Archive) -> ActionOutcome {
        self.log.borrow_mut().push(self.name);
        ActionOutcome::Performed
    }
}

/// A button under an `Actions` whose binding for `Archive` the test
/// switches, under a shortcut that sends `Archive` from the focus.
#[derive(Clone, StatefulView)]
struct UnderSwitchedBinding {
    second: flui_testing::fixture::SharedSignal<bool>,
    log: PressLog,
}

struct UnderSwitchedBindingState {
    second: Signal<bool>,
}

impl StatefulView for UnderSwitchedBinding {
    type State = UnderSwitchedBindingState;
    fn create_state(&self, ctx: &dyn flui_view::LifecycleContext) -> Self::State {
        UnderSwitchedBindingState {
            second: self.second.bind(ctx),
        }
    }
}

impl ViewState<UnderSwitchedBinding> for UnderSwitchedBindingState {
    fn build(&self, view: &UnderSwitchedBinding, ctx: &dyn BuildContext) -> impl IntoView {
        use flui_widgets::{Shortcuts, SingleActivator};

        let name = if self.second.get(ctx) {
            "second"
        } else {
            "first"
        };
        Shortcuts::new(
            Actions::new(button(
                ButtonKind::Raw,
                Some(logging(&view.log, "press")),
                flui_widgets::SizedBox::new(120.0, 60.0).child(Text::new("Press")),
            ))
            .action::<Archive>(Archiving {
                log: Rc::clone(&view.log),
                name,
            }),
        )
        .shortcut(SingleActivator::character("a"), Archive)
    }
}

/// A focused button that binds its own intents hangs them under the chain
/// above it, and follows that chain when it changes: an intent the button
/// does not bind, sent from its focus, reaches the binding above as it is
/// now, not the one the button mounted under.
///
/// Red-check: keep the old enclosing chain when the button's shared link
/// is rehung (`ActionChain::rehang`), and the shortcut after the switch
/// reaches the first binding.
/// ```diff
/// src/interaction/actions.rs
/// -            std::mem::replace(&mut link.enclosing, enclosing)
/// +            enclosing
/// @@
/// -            Some(std::mem::replace(self, layered_chain(enclosing, own)))
/// +            let _ = own;
/// +            enclosing
/// ```
#[test]
pub(crate) fn a_focused_raw_button_follows_the_bindings_above_it() {
    use flui_platform::input::keyboard::Key;

    let second = flui_testing::fixture::SharedSignal::new(false);
    let log = PressLog::default();
    let mut app = loosely(
        UnderSwitchedBinding {
            second: second.clone(),
            log: Rc::clone(&log),
        },
        400.0,
    );
    assert!(tab(&mut app), "the button is a Tab stop");
    let archive = |app: &mut Tester| press(app, &Key::character("a"));
    assert!(archive(&mut app), "the shortcut is handled");
    assert_eq!(*log.borrow(), ["first"]);

    second.set(true);
    app.pump();
    assert!(
        archive(&mut app),
        "the shortcut is handled after the switch"
    );
    assert_eq!(
        *log.borrow(),
        ["first", "second"],
        "the intent reaches the binding above the button as it is now"
    );
    app.finish();
}

/// A button given a states controller, with the switches the test turns.
#[derive(Clone, StatefulView)]
struct Stated {
    enabled: flui_testing::fixture::SharedSignal<bool>,
    shown: flui_testing::fixture::SharedSignal<bool>,
    first: flui_testing::fixture::SharedSignal<bool>,
    controllers: [WidgetStatesController; 2],
}

struct StatedState {
    enabled: Signal<bool>,
    shown: Signal<bool>,
    first: Signal<bool>,
}

impl StatefulView for Stated {
    type State = StatedState;
    fn create_state(&self, ctx: &dyn flui_view::LifecycleContext) -> Self::State {
        StatedState {
            enabled: self.enabled.bind(ctx),
            shown: self.shown.bind(ctx),
            first: self.first.bind(ctx),
        }
    }
}

impl ViewState<Stated> for StatedState {
    fn build(&self, view: &Stated, ctx: &dyn BuildContext) -> impl IntoView {
        if !self.shown.get(ctx) {
            return flui_widgets::SizedBox::new(120.0, 60.0).boxed();
        }
        let controller = &view.controllers[usize::from(!self.first.get(ctx))];
        let mut button =
            RawButton::new(flui_widgets::SizedBox::new(120.0, 60.0).child(Text::new("Press")))
                .states_controller(controller.clone());
        if self.enabled.get(ctx) {
            button = button.on_pressed(|_ctx: &mut EventContext<'_>| {});
        }
        button.boxed()
    }
}

/// The pointer `id` of `kind` hovers `(x, y)` with no button held; no frame runs.
fn hover_raw(app: &mut Tester, id: u64, kind: PointerKind, x: f64, y: f64) {
    let mut event = make_move_event_for_id(
        PointerId::try_from(id).expect("nonzero"),
        flui_foundation::geometry::Offset::new(x, y),
        kind,
    )
    .expect("finite");
    let PointerEvent::Move(update) = &mut event else {
        unreachable!("a move event");
    };
    update.buttons = PointerButtons::NONE;
    app.platform().pointer(event);
}

/// The button writes its interaction states to the controller it is given
/// (ADR-0322 §3): `Hovered` for a pointer inside it, `Pressed` for a contact
/// that is down, `Focused` and
/// `FocusVisible` for the focus a key gave it, `Disabled` for the switch;
/// disabling under a contact leaves `Disabled` alone, and a controller the
/// button stops writing to, by a swap or by unmounting, keeps nothing, and a
/// press under way follows its contact across the swap.
///
/// Red-check: drop the `states` the button hands its node (every row but
/// the first fails), or the clearing in the node's `dispose` (the last row).
/// ```diff
/// src/interaction/raw_button.rs
/// -            node = node.states(states);
/// +            let _ = states;
/// ```
/// ```diff
/// src/interaction/node.rs
/// -            failure.contain(|| states.write(WRITTEN, WidgetStates::NONE));
/// +            drop(states);
/// ```
#[test]
pub(crate) fn raw_button_writes_its_states_to_the_controller() {
    use std::time::Duration;

    let enabled = flui_testing::fixture::SharedSignal::new(true);
    let shown = flui_testing::fixture::SharedSignal::new(true);
    let first = flui_testing::fixture::SharedSignal::new(true);
    // The second arrives holding states of some other control.
    let controllers = [
        WidgetStatesController::default(),
        WidgetStatesController::new(WidgetStates::PRESSED | WidgetStates::HOVERED),
    ];
    let [one, other] = controllers.clone();
    let mut app = loosely(
        Stated {
            enabled: enabled.clone(),
            shown: shown.clone(),
            first: first.clone(),
            controllers,
        },
        400.0,
    );
    let focus_states = WidgetStates::FOCUSED | WidgetStates::FOCUS_VISIBLE;
    assert_eq!(one.value(), WidgetStates::NONE, "an idle button");

    HeldPointer::mouse().move_to(&mut app, LogicalPoint::new(20.0, 20.0));
    app.pump();
    assert_eq!(
        one.value(),
        WidgetStates::HOVERED,
        "a pointer inside the button hovers it"
    );
    HeldPointer::mouse().move_to(&mut app, LogicalPoint::new(300.0, 300.0));
    app.pump();
    assert_eq!(
        one.value(),
        WidgetStates::NONE,
        "and leaving ends the hover"
    );
    HeldPointer::mouse().move_to(&mut app, LogicalPoint::new(20.0, 20.0));
    // A pen is a second pointer: it hovers beside the mouse.
    hover_raw(
        &mut app,
        2,
        PointerKind::Pen { tool: PenTool::Tip },
        30.0,
        30.0,
    );
    app.pump();
    HeldPointer::mouse().move_to(&mut app, LogicalPoint::new(300.0, 300.0));
    app.pump();
    assert_eq!(
        one.value(),
        WidgetStates::HOVERED,
        "a pen still over the button keeps it hovered when the mouse leaves"
    );
    hover_raw(
        &mut app,
        2,
        PointerKind::Pen { tool: PenTool::Tip },
        300.0,
        300.0,
    );
    app.pump();
    assert_eq!(
        one.value(),
        WidgetStates::NONE,
        "the last pointer out ends it"
    );
    HeldPointer::mouse().move_to(&mut app, LogicalPoint::new(20.0, 20.0));
    app.pump();
    enabled.set(false);
    app.pump();
    assert_eq!(
        one.value(),
        WidgetStates::DISABLED,
        "a disabled button tracks no pointer"
    );
    HeldPointer::mouse().move_to(&mut app, LogicalPoint::new(300.0, 300.0));
    enabled.set(true);
    app.pump();
    assert_eq!(one.value(), WidgetStates::NONE);
    HeldPointer::mouse().move_to(&mut app, LogicalPoint::new(20.0, 20.0));
    app.pump();
    assert_eq!(
        one.value(),
        WidgetStates::HOVERED,
        "a button enabled again with the same controller tracks the pointer again"
    );
    HeldPointer::mouse().move_to(&mut app, LogicalPoint::new(300.0, 300.0));
    app.pump();
    assert_eq!(one.value(), WidgetStates::NONE);

    HeldPointer::touch().press(&mut app, LogicalPoint::new(20.0, 20.0));
    app.pump_for(Duration::from_millis(200));
    assert!(
        one.value().contains_state(WidgetState::Pressed),
        "a contact that is down presses the button"
    );
    HeldPointer::touch().release(&mut app);
    app.pump_for(Duration::from_millis(400));
    assert!(
        !one.value().contains_state(WidgetState::Pressed),
        "and its release ends the press"
    );

    assert!(tab(&mut app));
    app.pump();
    assert_eq!(
        one.value().intersection(focus_states),
        focus_states,
        "focus a key gave is held and shown"
    );

    HeldPointer::touch().press(&mut app, LogicalPoint::new(20.0, 20.0));
    app.pump_for(Duration::from_millis(200));
    assert!(one.value().contains_state(WidgetState::Pressed));
    enabled.set(false);
    app.pump();
    assert_eq!(
        one.value(),
        WidgetStates::DISABLED,
        "a button disabled under a contact, with the focus, is disabled and nothing else"
    );
    HeldPointer::touch().release(&mut app);
    app.pump_for(Duration::from_millis(400));
    assert_eq!(one.value(), WidgetStates::DISABLED);

    enabled.set(true);
    app.pump();
    assert!(tab(&mut app));
    app.pump();
    assert_eq!(one.value(), focus_states);
    first.set(false);
    app.pump();
    assert_eq!(
        one.value(),
        WidgetStates::NONE,
        "a controller the button stops writing to keeps none of its states"
    );
    assert_eq!(
        other.value(),
        focus_states,
        "and the one it is given starts at what the button is, whatever it held"
    );
    HeldPointer::mouse().move_to(&mut app, LogicalPoint::new(20.0, 20.0));
    app.pump();
    assert_eq!(
        (one.value(), other.value()),
        (WidgetStates::NONE, focus_states | WidgetStates::HOVERED),
        "a hover after the swap reaches the controller the button is given"
    );
    HeldPointer::mouse().move_to(&mut app, LogicalPoint::new(300.0, 300.0));
    app.pump();
    assert_eq!(other.value(), focus_states, "and so does its end");

    HeldPointer::touch().press(&mut app, LogicalPoint::new(20.0, 20.0));
    app.pump_for(Duration::from_millis(200));
    assert!(other.value().contains_state(WidgetState::Pressed));
    first.set(true);
    app.pump();
    assert_eq!(other.value(), WidgetStates::NONE);
    assert_eq!(
        one.value(),
        WidgetStates::FOCUSED | WidgetStates::PRESSED,
        "a press follows its contact to the controller given under it, and a pointer press ends the shown focus"
    );
    HeldPointer::touch().release(&mut app);
    app.pump_for(Duration::from_millis(400));
    assert_eq!(one.value(), WidgetStates::FOCUSED, "and ends there");

    shown.set(false);
    app.pump();
    assert_eq!(
        one.value(),
        WidgetStates::NONE,
        "a controller keeps no state of a button that is gone"
    );
    app.finish();
}

/// Paints from the states a control writes, and repaints when they change.
#[derive(Debug)]
struct StateReader {
    states: WidgetStatesController,
    painted: Rc<RefCell<Vec<WidgetStates>>>,
}

impl flui_rendering::delegates::CustomPainter for StateReader {
    fn paint(&self, _ctx: &mut flui_rendering::delegates::CustomPaintContext<'_>) {
        self.painted.borrow_mut().push(self.states.value());
    }

    fn should_repaint(&self, _old: &dyn flui_rendering::delegates::CustomPainter) -> bool {
        false
    }

    fn repaint(&self) -> Option<Rc<dyn flui_foundation::Listenable>> {
        Some(Rc::new(self.states.clone()))
    }
}

/// A reader that takes a control's states at paint follows a hover with no
/// build (ADR-0322 §3): the hover rebuilds no element, lays out no node and
/// paints the reader's repaint boundary alone, where the reader sees `Hovered`.
///
/// Red-check: have the custom paint leave the painter's `repaint`
/// unsubscribed (nothing paints).
/// ```diff
/// /crates/flui-objects/src/painter_part.rs
/// -                || part.painter.repaint(),
/// +                || None,
/// ```
#[test]
pub(crate) fn hover_repaints_without_rebuilding() {
    use std::time::Duration;

    let states = WidgetStatesController::default();
    let painted = Rc::new(RefCell::new(Vec::<WidgetStates>::new()));
    let reader = StateReader {
        states: states.clone(),
        painted: Rc::clone(&painted),
    };
    let mut app = loosely(
        Column::new((
            RawButton::new(
                flui_widgets::RepaintBoundary::new().child(
                    flui_widgets::CustomPaint::new()
                        .size(flui_foundation::geometry::Size::new(120.0, 60.0))
                        .painter(reader),
                ),
            )
            .states_controller(states.clone())
            .on_pressed(|_ctx: &mut EventContext<'_>| {}),
            Text::new("A neighbour"),
        )),
        400.0,
    );
    app.pump();
    painted.borrow_mut().clear();

    hover_raw(&mut app, 1, PointerKind::Mouse, 20.0, 20.0);
    app.pump_for(Duration::from_millis(16));

    let report = app.frame().report().clone();
    let (built, work) = (report.build, report.pipeline);
    assert_eq!(states.value(), WidgetStates::HOVERED);
    assert_eq!(
        *painted.borrow(),
        [WidgetStates::HOVERED],
        "the reader paints once, from the state the hover wrote"
    );
    assert_eq!(
        built.elements_built, 0,
        "a hover builds nothing: {built:#?}"
    );
    assert_eq!(work.nodes_laid_out, 0, "{work:#?}");
    assert_eq!(
        work.nodes_painted, 2,
        "the reader and its repaint boundary paint, the button and its neighbour do not: {work:#?}"
    );
    app.expect_finding(AuditRule::Unnamed, BARE);
    app.finish();
}

/// A focus edge handler that panics does not cost the other edge
/// (ADR-0281): `on_visible_focus_change` still reports the shown focus, and
/// the first failure is the one that surfaces.
///
/// Red-check: call the handlers in `FocusHost::add_focus_listener` bare.
/// ```diff
/// src/interaction/focus_host.rs
///  let handler = cloned(&shared.on_focus_change);
///  let states = cloned(&shared.states);
/// -failure.contain(|| {
/// +Some(()).map(|()| {
/// ```
#[test]
pub(crate) fn a_panicking_focus_edge_still_reports_the_shown_focus() {
    let shown = Rc::new(RefCell::new(Vec::<bool>::new()));
    let seen = Rc::clone(&shown);
    let mut app = loosely(
        Focus::new(flui_widgets::SizedBox::new(120.0, 60.0))
            .on_focus_change(move |_ctx, held| {
                // Only the edge in: the tree's teardown runs the edge out.
                assert!(!held, "focus edge handler");
            })
            .on_visible_focus_change(move |_ctx, now| seen.borrow_mut().push(now)),
        400.0,
    );

    let failure = flui_foundation::panic::catch(|| {
        let _moved: bool = tab(&mut app);
        app.pump();
    });

    assert_eq!(*shown.borrow(), [true], "the shown focus is reported");
    let payload = failure.expect_err("the handler's panic surfaces");
    assert_eq!(payload.text(), Some("focus edge handler"));
    app.finish_unchecked("the contained panic poisoned the tester");
}

/// `Pressed` has two sources, the contact the button's recognizer tracks and
/// the activation holds a control takes (ADR-0322 §3), and the controller
/// counts them: a contact inside a hold, and a hold inside a contact, each
/// give one edge down and one edge up. A hold taken or dropped while the
/// button is disabled presses nothing.
///
/// Red-check: write `Pressed` from the contact alone (the contact's up ends
/// the press the hold still keeps).
/// ```diff
/// src/widget_state.rs
/// -        self.shared.contact.get() || self.shared.holds.get() > 0
/// +        self.shared.contact.get()
/// ```
#[test]
pub(crate) fn a_press_hold_and_a_contact_give_one_pressed_edge() {
    use std::cell::RefCell;

    use flui_foundation::Listenable as _;
    use std::time::Duration;

    let states = WidgetStatesController::default();
    let edges = Rc::new(RefCell::new(Vec::<bool>::new()));
    let _listening = {
        let (states, edges) = (states.clone(), Rc::clone(&edges));
        let last = std::cell::Cell::new(false);
        states.clone().listen(Rc::new(move || {
            let pressed = states.value().contains_state(WidgetState::Pressed);
            if pressed != last.replace(pressed) {
                edges.borrow_mut().push(pressed);
            }
        }))
    };
    let enabled = flui_testing::fixture::SharedSignal::new(true);
    let mut app = loosely(
        Toggled {
            enabled: enabled.clone(),
            states: states.clone(),
        },
        400.0,
    );
    let press = |app: &mut Tester| {
        HeldPointer::touch().press(app, LogicalPoint::new(20.0, 20.0));
        app.pump_for(Duration::from_millis(200));
    };
    let release = |app: &mut Tester| {
        HeldPointer::touch().release(app);
        app.pump_for(Duration::from_millis(400));
    };

    // A contact inside a hold.
    let hold = states.hold_pressed();
    press(&mut app);
    release(&mut app);
    assert!(
        states.value().contains_state(WidgetState::Pressed),
        "the hold outlives the contact"
    );
    drop(hold);
    assert_eq!(*edges.borrow(), [true, false], "one press, start to end");

    // A hold inside a contact.
    edges.borrow_mut().clear();
    press(&mut app);
    let hold = states.hold_pressed();
    app.pump();
    drop(hold);
    assert!(
        states.value().contains_state(WidgetState::Pressed),
        "the contact outlives the hold"
    );
    release(&mut app);
    assert_eq!(*edges.borrow(), [true, false], "one press, start to end");

    // Disabled under a hold: the press ends, and the late drop breaks nothing.
    edges.borrow_mut().clear();
    let hold = states.hold_pressed();
    enabled.set(false);
    app.pump();
    assert_eq!(states.value(), WidgetStates::DISABLED);
    drop(hold);
    let hold = states.hold_pressed();
    assert_eq!(
        states.value(),
        WidgetStates::DISABLED,
        "a hold on a disabled control presses nothing"
    );
    drop(hold);
    enabled.set(true);
    app.pump();
    assert_eq!(states.value(), WidgetStates::NONE);
    assert_eq!(*edges.borrow(), [true, false]);
    app.expect_finding(AuditRule::Unnamed, BARE);
    app.finish();
}

/// A button that its test turns off and on, writing to `states`.
#[derive(Clone, StatefulView)]
struct Toggled {
    enabled: flui_testing::fixture::SharedSignal<bool>,
    states: WidgetStatesController,
}

struct ToggledState {
    enabled: Signal<bool>,
}

impl StatefulView for Toggled {
    type State = ToggledState;
    fn create_state(&self, ctx: &dyn flui_view::LifecycleContext) -> Self::State {
        ToggledState {
            enabled: self.enabled.bind(ctx),
        }
    }
}

impl ViewState<Toggled> for ToggledState {
    fn build(&self, view: &Toggled, ctx: &dyn BuildContext) -> impl IntoView {
        let button = RawButton::new(flui_widgets::SizedBox::new(120.0, 60.0))
            .states_controller(view.states.clone());
        if self.enabled.get(ctx) {
            button.on_pressed(|_ctx| {}).boxed()
        } else {
            button.boxed()
        }
    }
}

/// A listener that panics when a hold first sets `Pressed` unwinds through
/// the hold, which gives its count back: `Pressed` is clear after the
/// containment and the next hold presses and releases as before.
///
/// Red-check: build the `PressHold` after the listeners run (the count stays
/// taken by a token that never existed, and `Pressed` never clears).
/// ```diff
/// src/widget_state.rs
/// +self.publish_pressed();
///  let hold = PressHold {
///      states: self.clone(),
///  };
/// -self.publish_pressed();
/// ```
#[test]
pub(crate) fn a_listener_panic_under_a_new_hold_leaves_no_hold_behind() {
    use flui_foundation::Listenable as _;
    use flui_foundation::panic::FirstPanic;

    let states = WidgetStatesController::default();
    let armed = Rc::new(std::cell::Cell::new(true));
    let _listening = {
        let armed = Rc::clone(&armed);
        states.listen(Rc::new(move || {
            assert!(!armed.replace(false), "the listener's first call panics");
        }))
    };
    let pressed =
        |states: &WidgetStatesController| states.value().contains_state(WidgetState::Pressed);

    let mut failure = FirstPanic::new();
    let hold = failure.contain(|| states.hold_pressed());
    assert!(
        hold.is_none() && failure.held().is_some(),
        "the listener panicked"
    );
    flui_foundation::panic::discard_payload(
        failure
            .into_payload()
            .expect("BUG: the panic was just held"),
    );
    assert!(!pressed(&states), "the unwound hold released Pressed");

    let hold = states.hold_pressed();
    assert!(pressed(&states), "the next hold presses");
    drop(hold);
    assert!(!pressed(&states), "and its drop releases");
}

/// `RawButton` is a container, as `RawMaterialButton` is in Flutter 3.50.1
/// (`packages/flutter/lib/src/material/button.dart:433`), so a `Semantics`
/// label around it does not join it: the button's node takes the label whose
/// only content it is, read before the name its child gives (ADR-0407 §2).
/// A label around the button and something else stays a node above them.
#[test]
fn a_label_around_a_raw_button_names_the_buttons_node() {
    use flui_testing::scenario::{Tester, find};
    use flui_widgets::{Column, Semantics};

    let mut t = Tester::mount(Column::new((Semantics::new()
        .label("Send")
        .child(RawButton::new(Text::new("Go")).on_pressed(|_ctx| {})),)));
    let button = t.read(&find::button("Send Go"));
    assert_eq!(
        t.read(&find::text_containing("Send")).id,
        button.id,
        "no node above the button"
    );
    t.finish();

    let mut t = Tester::mount(Column::new((Semantics::new().label("Send").child(
        Column::new((
            Text::new("Draft"),
            RawButton::new(Text::new("Go")).on_pressed(|_ctx| {}),
        )),
    ),)));
    let button = t.read(&find::button("Go"));
    let label = t.read(&find::text_containing("Send"));
    assert_ne!(
        label.id, button.id,
        "a label over more than the button stays above it"
    );
    t.finish();
}

/// A control that keeps its [`ActionBindings`] in its state, as an `InkWell`
/// does, and is given a press only while `armed`.
#[derive(Clone, StatefulView)]
struct KeptBindings {
    armed: bool,
    activated: Rc<Cell<u32>>,
}

/// Counts the activations it performs.
struct Activations(Rc<Cell<u32>>);

impl IntentAction<ActivateIntent> for Activations {
    fn invoke(&self, _ctx: &mut EventContext<'_>, _intent: &ActivateIntent) -> ActionOutcome {
        self.0.set(self.0.get() + 1);
        ActionOutcome::Performed
    }
}

struct KeptBindingsState {
    bindings: flui_widgets::__private::node::ActionBindings,
}

impl StatefulView for KeptBindings {
    type State = KeptBindingsState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        use flui_widgets::__private::node::{ActionBinding, ActionBindings};
        KeptBindingsState {
            bindings: ActionBindings::new([ActionBinding::shared::<ActivateIntent, Activations>(
                &Rc::new(Activations(Rc::clone(&self.activated))),
            )]),
        }
    }
}

impl ViewState<KeptBindings> for KeptBindingsState {
    fn build(&self, view: &KeptBindings, _ctx: &dyn BuildContext) -> impl IntoView {
        use flui_widgets::__private::node::{ControlTap, Description, InteractiveNode};
        let node = InteractiveNode::new(flui_widgets::SizedBox::new(40.0, 40.0))
            .focusable("kept bindings")
            .semantics(Description::new(SemanticsRole::Button))
            .bindings(&self.bindings);
        let node = if view.armed {
            node.tap(ControlTap::new().on_tap(|_ctx| {}))
        } else {
            node
        };
        Semantics::new().label("Activate").child(node)
    }
}

/// A control rebuilt with the bindings it kept, which a press makes
/// operable, declares them live: Tab reaches it and Enter activates it. The
/// node keeps the chain it layered only while the view declares the same
/// list switched the same way.
///
/// Red-check: let `InteractiveNode::declares_as` compare the lists alone, and
/// the armed control keeps the switched-off chain it was mounted with, so
/// Enter activates nothing.
/// ```diff
/// src/interaction/node.rs
/// -        same_list && self.operable() == other.operable()
/// +        same_list
/// ```
#[test]
pub(crate) fn a_control_armed_with_its_kept_bindings_declares_them_live() {
    use flui_testing::scenario::Tester;

    let activated = Rc::new(Cell::new(0));
    let view = |armed| KeptBindings {
        armed,
        activated: Rc::clone(&activated),
    };
    let mut t = Tester::mount(view(false));
    t.press_keys(&["Tab", "Enter"]);
    assert_eq!(
        activated.get(),
        0,
        "a control with no press takes no focus and binds nothing live"
    );

    t.replace_root(view(true));
    t.press_keys(&["Tab", "Enter"]);
    assert_eq!(
        activated.get(),
        1,
        "armed, the same bindings answer the activation key"
    );
    t.finish();
}
