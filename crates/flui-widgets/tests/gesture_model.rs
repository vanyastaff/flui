//! Nested gesture detectors under random fingers, held to what their callbacks promise.
//!
//! Three [`GestureDetector`]s stand one in another, each with slots of its own that a step may
//! change while fingers are down. Whatever the fingers do, every gesture that was told to have
//! begun is told to have ended before the screen is still again (a second down of a double tap
//! apart, which has no callback for that), nothing is told out of its order, and a cleared slot is
//! told nothing more. A plain gesture made on the still screen
//! (one contact, two quick ones, a hold, a stroke along an axis) is known in advance: the model
//! says which detector takes it, and that no other does.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use flui_foundation::testing::goals::{Goal, Goals, cases};
use flui_interaction::gesture::{
    DragPointerStrategy, GestureEndReason, MultiTapCount, TapDownDetails, TapUpDetails,
};
use flui_interaction::ids::PointerId;
use flui_interaction::pointer::HitTestBehavior;
use flui_painting::styling::Color;
use flui_protocol::geometry::LogicalPoint;
use flui_protocol::input::PointerDevice;
use flui_testing::fixture::SharedSignal;
use flui_testing::scenario::{FRAME, HeldPointer, TestWindow, Tester, WindowSpec};
use flui_view::prelude::*;
use flui_view::{BoxedView, ViewExt};
use flui_widgets::prelude::*;
use flui_widgets::{ColoredBox, DragSlot, ExcludeSemantics, TransformSlot};
use proptest::collection::vec;
use proptest::prelude::*;

/// How many detectors stand one in another. The first is the outermost.
const DEEP: usize = 3;
/// The side of the outermost detector.
const SIDE: f64 = 300.0;
/// How far each side of a detector stands inside the one around it.
const INSET: f64 = 40.0;
/// How many fingers a step may name.
const FINGERS: usize = 3;
/// The one of them that is a mouse.
const MOUSE: usize = 2;
/// Longer than any deadline a recognizer waits for: nothing is pending after it.
const REST: Duration = Duration::from_millis(1200);

/// The way a drag slot goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Way {
    Free,
    Across,
    Down,
}

/// The slots of one detector.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Slots {
    tap: bool,
    long_press: bool,
    double_tap: bool,
    drag: Option<Way>,
    scale: bool,
    /// A tap of two fingers.
    pair: bool,
    /// A drag goes on with a finger that stays when the one that made it lifts.
    carries: bool,
}

/// What a detector told.
#[derive(Clone, Copy, Debug, PartialEq)]
enum DetectorEvent {
    /// The detector was built with these slots, or its tree was taken away.
    Built(Option<Slots>),
    TapDown(PointerId),
    TapUp(PointerId),
    TapCancel(PointerId),
    Tap,
    LongPress,
    DoubleTapDown,
    DoubleTap,
    DragDown,
    DragStart,
    DragUpdate,
    DragEnd(GestureEndReason),
    DragCancel,
    ScaleStart,
    ScaleUpdate,
    ScaleEnd,
    ScaleCancel,
    Pair,
}

/// The gesture a detector took.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GestureKind {
    Tap,
    LongPress,
    DoubleTap,
    Drag,
    Scale,
    Pair,
}

impl DetectorEvent {
    /// The gesture this says the detector took, if it does.
    fn kind(self) -> Option<GestureKind> {
        Some(match self {
            Self::Tap => GestureKind::Tap,
            Self::LongPress => GestureKind::LongPress,
            Self::DoubleTap => GestureKind::DoubleTap,
            Self::DragStart => GestureKind::Drag,
            Self::ScaleStart => GestureKind::Scale,
            Self::Pair => GestureKind::Pair,
            _ => return None,
        })
    }
}

/// Everything told, with the detector that told it.
type Log = Rc<RefCell<Vec<(usize, DetectorEvent)>>>;

/// The slots of the detectors, or none while the tree is without them.
type Given = Option<[Slots; DEEP]>;

#[derive(Clone, StatefulView)]
struct Nest {
    given: SharedSignal<Given>,
    log: Log,
}

struct NestState {
    given: Signal<Given>,
}

impl StatefulView for Nest {
    type State = NestState;
    fn create_state(&self, ctx: &dyn LifecycleContext) -> NestState {
        NestState {
            given: self.given.bind(ctx),
        }
    }
}

impl ViewState<Nest> for NestState {
    fn build(&self, view: &Nest, ctx: &dyn BuildContext) -> impl IntoView {
        let mut child: BoxedView = ColoredBox::new(Color::RED).boxed();
        let Some(given) = self.given.get(ctx) else {
            let mut log = view.log.borrow_mut();
            log.extend((0..DEEP).map(|at| (at, DetectorEvent::Built(None))));
            return child;
        };
        for (at, slots) in given.into_iter().enumerate().rev() {
            view.log
                .borrow_mut()
                .push((at, DetectorEvent::Built(Some(slots))));
            child = detector(at, slots, &view.log, child).boxed();
            if at > 0 {
                child = Padding::all(INSET).child(child).boxed();
            }
        }
        child
    }
}

fn detector(at: usize, slots: Slots, log: &Log, child: BoxedView) -> GestureDetector {
    let tell = |detector_event: DetectorEvent| {
        let log = Rc::clone(log);
        move |_: &mut EventContext<'_>| log.borrow_mut().push((at, detector_event))
    };
    macro_rules! tell {
        ($told:expr) => {{
            let log = Rc::clone(log);
            move |_: &mut EventContext<'_>, details| {
                #[allow(
                    clippy::redundant_closure_call,
                    reason = "one shape for every callback"
                )]
                let told = ($told)(details);
                log.borrow_mut().push((at, told));
            }
        }};
    }
    let mut detector = GestureDetector::new()
        .behavior(HitTestBehavior::Opaque)
        .essential_gestures("the gestures are what the test is about");
    if slots.tap {
        detector = detector
            .on_tap(tell(DetectorEvent::Tap))
            .on_tap_down(tell!(|it: TapDownDetails| DetectorEvent::TapDown(
                it.pointer
            )))
            .on_tap_up(tell!(|it: TapUpDetails| DetectorEvent::TapUp(it.pointer)))
            .on_tap_cancel(tell!(|it: TapDetails| DetectorEvent::TapCancel(it.pointer)));
    }
    if slots.long_press {
        detector = detector.on_long_press(tell(DetectorEvent::LongPress));
    }
    if slots.double_tap {
        detector = detector
            .on_double_tap(tell(DetectorEvent::DoubleTap))
            .on_double_tap_down(tell!(|_| DetectorEvent::DoubleTapDown));
    }
    if let Some(way) = slots.drag {
        let strategy = if slots.carries {
            DragPointerStrategy::ContinueWithRemaining
        } else {
            DragPointerStrategy::PrimaryOnly
        };
        let slot = match way {
            Way::Free => DragSlot::pan(),
            Way::Across => DragSlot::horizontal(),
            Way::Down => DragSlot::vertical(),
        };
        detector = detector.drag(
            slot.pointer_strategy(strategy)
                .on_down(tell!(|_| DetectorEvent::DragDown))
                .on_start(tell!(|_| DetectorEvent::DragStart))
                .on_update(tell!(|_| DetectorEvent::DragUpdate))
                .on_end(tell!(|it: DragEndDetails| DetectorEvent::DragEnd(
                    it.reason
                )))
                .on_cancel(tell(DetectorEvent::DragCancel)),
        );
    }
    if slots.scale {
        detector = detector.transform(
            TransformSlot::new()
                .on_start(tell!(|_| DetectorEvent::ScaleStart))
                .on_update(tell!(|_| DetectorEvent::ScaleUpdate))
                .on_end(tell!(|_| DetectorEvent::ScaleEnd))
                .on_cancel(tell(DetectorEvent::ScaleCancel)),
        );
    }
    if slots.pair {
        detector = detector.on_multi_tap(MultiTapCount::TWO, tell!(|_| DetectorEvent::Pair));
    }
    detector.child(child)
}

/// What is under way in one detector, by what it told.
#[derive(Clone, Debug, Default)]
struct UnderWay {
    slots: Slots,
    /// The contact of each press shown and not ended yet. A contact that lifted under a tap still
    /// waiting for a double tap to fail may press again, so it can stand here twice.
    pressed: Vec<PointerId>,
    /// The contact that lifted as a tap, whose tap comes next.
    lifted: bool,
    /// The second contact of a double tap went down. It may end with nothing told: the detector
    /// offers no callback for that.
    second_down: bool,
    drag: Drag,
    scale: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Drag {
    #[default]
    Idle,
    Down,
    Started,
}

impl UnderWay {
    /// Take what the detector told next, or say what is wrong with it.
    fn take(&mut self, detector_event: DetectorEvent) -> Result<(), &'static str> {
        let holds = |held: bool, wrong: &'static str| if held { Ok(()) } else { Err(wrong) };
        let lifted = std::mem::take(&mut self.lifted);
        holds(
            !lifted || detector_event == DetectorEvent::Tap,
            "a tap up came without its tap",
        )?;
        match detector_event {
            // The tree without the detectors: what is under way ends in the callbacks it began in,
            // and nothing new begins.
            DetectorEvent::Built(None) => {
                self.slots = Slots::default();
                Ok(())
            }
            DetectorEvent::Built(Some(slots)) => {
                if !slots.tap {
                    self.pressed.clear();
                }
                if slots.drag.is_none() {
                    self.drag = Drag::Idle;
                }
                self.scale &= slots.scale;
                self.second_down &= slots.double_tap;
                self.slots = slots;
                Ok(())
            }
            DetectorEvent::TapDown(pointer) => {
                self.pressed.push(pointer);
                holds(self.slots.tap, "a cleared tap was told a down")
            }
            DetectorEvent::TapUp(pointer) => {
                self.lifted = true;
                holds(self.slots.tap, "a cleared tap was told an up")?;
                holds(self.end(pointer), "a contact that was not pressed went up")
            }
            DetectorEvent::TapCancel(pointer) => holds(
                self.end(pointer),
                "a contact that was not pressed was cancelled",
            ),
            DetectorEvent::Tap => holds(lifted, "a tap came without its up"),
            DetectorEvent::LongPress => {
                holds(self.slots.long_press, "a cleared long press was told")
            }
            DetectorEvent::DoubleTapDown => {
                self.second_down = true;
                holds(self.slots.double_tap, "a cleared double tap was told")
            }
            DetectorEvent::DoubleTap => {
                let down = std::mem::take(&mut self.second_down) && self.slots.double_tap;
                holds(down, "a double tap came without its down, or its slot")
            }
            DetectorEvent::DragDown => {
                // A drag that may go on with another finger is told of each, and ends once.
                let joins = self.slots.carries && self.drag != Drag::Idle;
                let may = self.slots.drag.is_some() && (joins || self.drag == Drag::Idle);
                if self.drag == Drag::Idle {
                    self.drag = Drag::Down;
                }
                holds(may, "a drag went down in a drag, or without its slot")
            }
            DetectorEvent::DragStart => {
                let down = self.drag == Drag::Down;
                self.drag = Drag::Started;
                holds(down, "a drag started without its down")
            }
            DetectorEvent::DragUpdate => {
                holds(self.drag == Drag::Started, "a drag not started moved")
            }
            DetectorEvent::DragEnd(_) => {
                let started = self.drag == Drag::Started;
                self.drag = Drag::Idle;
                holds(started, "a drag not started ended")
            }
            DetectorEvent::DragCancel => {
                let down = self.drag == Drag::Down;
                self.drag = Drag::Idle;
                holds(down, "a drag was cancelled that was not only down")
            }
            DetectorEvent::ScaleStart => {
                let idle = !self.scale && self.slots.scale;
                self.scale = true;
                holds(idle, "a scale started in a scale, or without its slot")
            }
            DetectorEvent::ScaleUpdate => holds(self.scale, "a scale not started moved"),
            DetectorEvent::ScaleEnd => {
                holds(std::mem::take(&mut self.scale), "a scale not started ended")
            }
            DetectorEvent::Pair => holds(self.slots.pair, "a cleared tap of two was told"),
            DetectorEvent::ScaleCancel => holds(
                std::mem::take(&mut self.scale),
                "a scale not started was cancelled",
            ),
        }
    }

    /// End a press of `pointer`, if one is shown.
    fn end(&mut self, pointer: PointerId) -> bool {
        let at = self.pressed.iter().position(|&it| it == pointer);
        at.map(|at| self.pressed.remove(at)).is_some()
    }

    fn at_rest(&self) -> bool {
        self.pressed.is_empty() && !self.lifted && self.drag == Drag::Idle && !self.scale
    }
}

/// A gesture made on the still screen, whose end the model knows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Plain {
    Tap,
    TwoTaps,
    Hold,
    Across,
    Down,
    /// Two fingers tap together.
    Pair,
    /// Two fingers move apart.
    Pinch,
}

/// What a step does. A finger is taken modulo [`FINGERS`], and lifts only when it is down.
#[derive(Clone, Debug)]
enum Step {
    /// The finger goes down at a point, or moves there when it is down.
    To(u8, u8, u8),
    /// The finger goes this far from where it is.
    By(u8, i8, i8),
    Lift(u8),
    Cancel(u8),
    Wait(u16),
    Slots(u8, Slots),
    /// The detectors leave the tree, or come back to it.
    Away,
    /// The fingers lift, and the screen is still.
    Rest,
    /// A plain gesture in the detector of this depth, on the still screen. The mouse makes it, or a finger.
    Plain(u8, Plain, bool),
}

fn slots() -> impl Strategy<Value = Slots> {
    let drag = prop_oneof![
        3 => Just(None),
        1 => Just(Some(Way::Free)),
        1 => Just(Some(Way::Across)),
        1 => Just(Some(Way::Down)),
    ];
    let one_in = |of: u32| prop_oneof![1 => Just(true), of - 1 => Just(false)];
    (
        one_in(2),
        one_in(3),
        one_in(3),
        drag,
        one_in(4),
        one_in(5),
        any::<bool>(),
    )
        .prop_map(
            |(tap, long_press, double_tap, drag, scale, pair, carries)| Slots {
                tap,
                long_press,
                double_tap,
                drag,
                scale,
                pair,
                carries,
            },
        )
}

fn step() -> impl Strategy<Value = Step> {
    let finger = any::<u8>();
    let near = -60_i8..60;
    let plain = prop_oneof![
        1 => Just(Plain::Tap),
        1 => Just(Plain::TwoTaps),
        1 => Just(Plain::Hold),
        1 => Just(Plain::Across),
        1 => Just(Plain::Down),
        3 => Just(Plain::Pair),
        3 => Just(Plain::Pinch),
    ];
    prop_oneof![
        5 => (finger, any::<u8>(), any::<u8>()).prop_map(|(it, x, y)| Step::To(it, x, y)),
        5 => (finger, near.clone(), near).prop_map(|(it, dx, dy)| Step::By(it, dx, dy)),
        4 => finger.prop_map(Step::Lift),
        1 => finger.prop_map(Step::Cancel),
        3 => (0_u16..700).prop_map(Step::Wait),
        2 => (any::<u8>(), slots()).prop_map(|(at, slots)| Step::Slots(at, slots)),
        1 => Just(Step::Away),
        1 => Just(Step::Rest),
        6 => (any::<u8>(), plain, any::<bool>())
            .prop_map(|(at, plain, mouse)| Step::Plain(at, plain, mouse)),
    ]
}

struct Reached {
    tapped: Goal,
    pressed: Goal,
    doubled: Goal,
    dragged: Goal,
    scaled: Goal,
    pinched: Goal,
    paired: Goal,
    lost: Goal,
    changed: Goal,
    left: Goal,
}

impl Reached {
    fn at_least(times: u64, goals: &Goals) -> Self {
        let goal = |what: &'static str| goals.must_times(times, what);
        Self {
            tapped: goal("a plain tap was taken"),
            pressed: goal("a plain hold was a long press"),
            doubled: goal("two plain taps were a double tap"),
            dragged: goal("a plain stroke was a drag"),
            scaled: goal("two fingers scaled in no plain pinch"),
            pinched: goal("a plain pinch was a scale"),
            paired: goal("two fingers together were one tap of two"),
            lost: goal("a press shown was cancelled"),
            changed: goal("slots changed under a finger"),
            left: goal("the detectors left under a finger"),
        }
    }
}

struct Run<'a> {
    tester: Tester,
    fingers: [Option<(f64, f64)>; FINGERS],
    given: SharedSignal<Given>,
    slots: [Slots; DEEP],
    away: bool,
    log: Log,
    /// How much of the log was held to the callbacks' promises.
    read: usize,
    under_way: [UnderWay; DEEP],
    reached: &'a Reached,
}

fn finger(at: usize) -> HeldPointer {
    let device = if at == MOUSE {
        PointerDevice::Mouse
    } else {
        PointerDevice::Touch
    };
    HeldPointer::named(format!("finger-{at}"), device)
}

impl<'a> Run<'a> {
    fn open(slots: [Slots; DEEP], reached: &'a Reached) -> Self {
        let given = SharedSignal::new(Some(slots));
        let log = Log::default();
        let view = Nest {
            given: given.clone(),
            log: Rc::clone(&log),
        };
        let window = TestWindow::new(WindowSpec::new(300, 300));
        Self {
            // A bare detector has no name and takes no focus, which the end of a test would report.
            tester: Tester::mount_in(ExcludeSemantics::new().child(view), window),
            fingers: [None; FINGERS],
            given,
            slots,
            away: false,
            log,
            read: 0,
            under_way: Default::default(),
            reached,
        }
    }

    /// Hold what was told since the last call to what the callbacks promise.
    fn read(&mut self, step: &Step) -> Vec<(usize, DetectorEvent)> {
        let log = self.log.borrow();
        let new = log[self.read..].to_vec();
        for (offset, &(at, detector_event)) in new.iter().enumerate() {
            let taken = self.under_way[at].take(detector_event);
            self.reached.scaled.reach_if(
                detector_event == DetectorEvent::ScaleStart && !matches!(step, Step::Plain(..)),
            );
            self.reached
                .lost
                .reach_if(matches!(detector_event, DetectorEvent::TapCancel(_)));
            if let Err(wrong) = taken {
                panic!(
                    "{wrong}: detector {at} at {step:?}, told {:?}, after {:?}, slots {:?}",
                    &new[..=offset],
                    &log[self.read.saturating_sub(12)..self.read],
                    self.slots
                );
            }
        }
        self.read = log.len();
        new
    }

    fn follow(&mut self, step: &Step) {
        match *step {
            Step::To(it, x, y) => {
                let it = usize::from(it) % FINGERS;
                let to = |part: u8| SIDE * (f64::from(part) + 0.5) / 256.0;
                self.go(it, (to(x), to(y)));
            }
            Step::By(it, dx, dy) => {
                let it = usize::from(it) % FINGERS;
                if let Some((x, y)) = self.fingers[it] {
                    self.go(it, (x + f64::from(dx), y + f64::from(dy)));
                }
            }
            Step::Lift(it) => self.lift(usize::from(it) % FINGERS),
            Step::Cancel(it) => {
                let it = usize::from(it) % FINGERS;
                if self.fingers[it].take().is_some() {
                    finger(it).cancel(&mut self.tester);
                }
            }
            Step::Wait(ms) => self.tester.pump_for(Duration::from_millis(u64::from(ms))),
            Step::Slots(at, slots) => {
                self.slots[usize::from(at) % DEEP] = slots;
                self.give();
                self.reached
                    .changed
                    .reach_if(!self.away && self.fingers.iter().any(Option::is_some));
            }
            Step::Away => {
                self.away = !self.away;
                self.give();
                self.reached
                    .left
                    .reach_if(self.away && self.fingers.iter().any(Option::is_some));
            }
            Step::Rest => self.rest(step),
            Step::Plain(at, plain, mouse) => {
                self.rest(step);
                self.plain(usize::from(at) % DEEP, plain, mouse, step);
            }
        }
        self.read(step);
    }

    fn give(&mut self) {
        self.given.set((!self.away).then_some(self.slots));
        self.tester.pump();
    }

    fn go(&mut self, it: usize, (x, y): (f64, f64)) {
        let to = (x.clamp(1.0, SIDE - 1.0), y.clamp(1.0, SIDE - 1.0));
        let point = LogicalPoint::new(to.0, to.1);
        if self.fingers[it].replace(to).is_some() {
            finger(it).move_to(&mut self.tester, point);
        } else {
            finger(it).press(&mut self.tester, point);
        }
    }

    fn lift(&mut self, it: usize) {
        if self.fingers[it].take().is_some() {
            finger(it).release(&mut self.tester);
        }
    }

    /// Lift every finger and wait until nothing can be pending: all that began has ended.
    fn rest(&mut self, step: &Step) {
        for it in 0..FINGERS {
            self.lift(it);
        }
        self.tester.pump_for(REST);
        self.read(step);
        for (at, under_way) in self.under_way.iter().enumerate() {
            assert!(
                under_way.at_rest(),
                "detector {at} is not at rest at {step:?}: {under_way:?}, told {:?}",
                self.log.borrow()
            );
        }
    }

    /// The detectors that take `plain`, in the order they tell of it: of those under the pointer,
    /// the innermost that has the slot. None where the model does not know.
    fn takers(&self, depth: usize, plain: Plain) -> Option<Vec<(usize, GestureKind)>> {
        let hit = if self.away {
            &[][..]
        } else {
            &self.slots[..=depth]
        };
        let innermost = |has: &dyn Fn(&Slots) -> bool| hit.iter().rposition(has);
        let tap = innermost(&|it| it.tap).map(|at| (at, GestureKind::Tap));
        let double_tap = innermost(&|it| it.double_tap).map(|at| (at, GestureKind::DoubleTap));
        let long_press = innermost(&|it| it.long_press).map(|at| (at, GestureKind::LongPress));
        let pair = innermost(&|it| it.pair).map(|at| (at, GestureKind::Pair));
        // An axis takes a stroke along it from a free pan, whichever is within the other.
        let stroke = |along: Way| {
            innermost(&|it| it.drag == Some(along))
                .or_else(|| innermost(&|it| it.drag == Some(Way::Free)))
                .map(|at| (at, GestureKind::Drag))
        };
        let twice = |one: (usize, GestureKind)| vec![one, one];
        Some(match plain {
            Plain::Tap => Vec::from_iter(tap),
            Plain::TwoTaps => double_tap
                .map(|it| vec![it])
                .or(tap.map(twice))
                .unwrap_or_default(),
            Plain::Hold => Vec::from_iter(long_press.or(tap)),
            Plain::Across => Vec::from_iter(stroke(Way::Across)),
            Plain::Down => Vec::from_iter(stroke(Way::Down)),
            // A double tap follows one of the two fingers, and a scale alone with the second one
            // begins as it rests.
            Plain::Pair if hit.iter().any(|it| it.double_tap || it.scale) => return None,
            // A tap follows the first of the two alone.
            Plain::Pair => Vec::from_iter(pair.or(tap)),
            // Each finger of a pinch may drag by itself.
            Plain::Pinch if hit.iter().any(|it| it.drag.is_some()) => return None,
            Plain::Pinch => {
                Vec::from_iter(innermost(&|it| it.scale).map(|at| (at, GestureKind::Scale)))
            }
        })
    }

    /// Make a plain gesture in the detector at `depth` and hold what is told to the one the model
    /// says takes it.
    fn plain(&mut self, depth: usize, plain: Plain, mouse: bool, step: &Step) {
        let expected = self.takers(depth, plain);
        // The band of the detector outside the one within it.
        let inside = INSET * f64::from(u8::try_from(depth).expect("a shallow nest"));
        let from = (inside + INSET / 2.0, inside + INSET / 2.0);
        let one = if mouse { MOUSE } else { 0 };
        let middle = SIDE / 2.0;
        match plain {
            Plain::Tap => self.go(one, from),
            Plain::TwoTaps => {
                self.go(one, from);
                self.lift(one);
                self.tester.pump_for(FRAME * 4);
                self.go(one, from);
            }
            Plain::Hold => {
                self.go(one, from);
                self.tester.pump_for(Duration::from_millis(700));
            }
            Plain::Across | Plain::Down => {
                self.go(one, from);
                for steps in 1..=8 {
                    let far = 12.0 * f64::from(steps);
                    let (dx, dy) = if plain == Plain::Across {
                        (far, 0.0)
                    } else {
                        (0.0, far)
                    };
                    self.go(one, (from.0 + dx, from.1 + dy));
                }
            }
            Plain::Pair | Plain::Pinch => {
                self.go(0, (from.0, middle - 20.0));
                self.go(1, (from.0, middle + 20.0));
                let steps = if plain == Plain::Pinch { 6 } else { 0 };
                for steps in 1..=steps {
                    let far = 20.0 + 10.0 * f64::from(steps);
                    self.go(0, (from.0, middle - far));
                    self.go(1, (from.0, middle + far));
                }
                self.lift(1);
            }
        }
        self.lift(if matches!(plain, Plain::Pair | Plain::Pinch) {
            0
        } else {
            one
        });
        self.tester.pump_for(REST);
        let detector_events = self.read(step);
        let kinds: Vec<(usize, GestureKind)> = detector_events
            .iter()
            .filter_map(|&(at, detector_event)| Some((at, detector_event.kind()?)))
            .collect();
        if let Some(expected) = expected {
            assert_eq!(
                kinds, expected,
                "{plain:?} in detector {depth} of {:?}, a mouse: {mouse}, told {detector_events:?}",
                self.slots
            );
            for (_, taken) in kinds {
                match taken {
                    GestureKind::Tap => self.reached.tapped.reach(),
                    GestureKind::LongPress => self.reached.pressed.reach(),
                    GestureKind::DoubleTap => self.reached.doubled.reach(),
                    GestureKind::Drag => self.reached.dragged.reach(),
                    GestureKind::Scale => self.reached.pinched.reach(),
                    GestureKind::Pair => self.reached.paired.reach(),
                }
            }
        }
        self.rest(step);
    }
}

#[test]
fn nested_detectors_tell_what_the_model_of_their_gestures_says() {
    let goals = Goals::new();
    let reached = Reached::at_least(1, &goals);
    // Two fingers at once over a detector that takes them are rare among the random cases.
    let (pair, scale) = (
        Slots {
            pair: true,
            ..Slots::default()
        },
        Slots {
            scale: true,
            ..Slots::default()
        },
    );
    for (slots, plain) in [(pair, Plain::Pair), (scale, Plain::Pinch)] {
        let mut run = Run::open([Slots::default(), slots, Slots::default()], &reached);
        run.follow(&Step::Plain(1, plain, false));
        run.tester.finish();
    }
    proptest!(ProptestConfig::with_cases(cases(256)), |(
        slots in [slots(), slots(), slots()],
        steps in vec(step(), 1..25),
    )| {
        let mut run = Run::open(slots, &reached);
        for step in &steps {
            run.follow(step);
        }
        run.follow(&Step::Rest);
        run.tester.finish();
    });
}

/// A tap once was lost to the second of two double taps within it: the first to give up let go of
/// the contest both held.
#[test]
fn a_tap_is_taken_around_two_detectors_that_wait_for_a_second() {
    let goals = Goals::new();
    let reached = Reached::at_least(0, &goals);
    let tap = Slots {
        tap: true,
        ..Slots::default()
    };
    let double_tap = Slots {
        double_tap: true,
        ..Slots::default()
    };
    for mouse in [false, true] {
        let mut run = Run::open([tap, double_tap, double_tap], &reached);
        run.follow(&Step::Plain(2, Plain::Tap, mouse));
        run.tester.finish();
    }
}

/// A tap waits for two double taps under it, and nobody has told of it yet.
fn waiting_tap(reached: &Reached) -> Run<'_> {
    let tap = Slots {
        tap: true,
        ..Slots::default()
    };
    let double_tap = Slots {
        double_tap: true,
        ..Slots::default()
    };
    let mut run = Run::open([tap, double_tap, double_tap], reached);
    run.follow(&Step::To(0, 127, 127));
    run.follow(&Step::Lift(0));
    assert!(!told_a_tap(&run), "the tap waits for a second");
    run
}

fn told_a_tap(run: &Run<'_>) -> bool {
    run.log
        .borrow()
        .iter()
        .any(|&(_, detector_event)| detector_event == DetectorEvent::Tap)
}

#[test]
fn a_tap_that_waits_is_not_told_to_a_detector_that_left() {
    let goals = Goals::new();
    let reached = Reached::at_least(0, &goals);
    let mut run = waiting_tap(&reached);
    run.follow(&Step::Away);
    run.follow(&Step::Rest);
    assert!(
        !told_a_tap(&run),
        "the detector left before the tap was its"
    );
    run.tester.finish();
}

#[test]
fn a_tap_that_waits_is_told_once_nobody_waits_for_a_second() {
    let goals = Goals::new();
    let reached = Reached::at_least(0, &goals);
    let mut run = waiting_tap(&reached);
    run.slots[1] = Slots::default();
    run.slots[2] = Slots::default();
    run.give();
    run.tester.settle();
    assert!(told_a_tap(&run), "the double taps are gone");
    run.follow(&Step::Rest);
    run.tester.finish();
}
