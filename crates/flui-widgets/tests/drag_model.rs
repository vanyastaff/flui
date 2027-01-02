//! Drags of two cards over three targets, held to who takes what.
//!
//! Three fingers, one of them a mouse, take cards, carry them over the targets and let go, while
//! cards and targets leave the tree and come back, a card is built for another item and a target
//! changes what it takes; a cut or a copy waits for a paste beside them, and Escape ends it all.
//! After each step the model says what was told (a start, a drop, an end), what each target shows,
//! and which cards show that they are lifted.
//!
//! A target answers a drag as it moves: one changed or put back under a drag that rests answers at
//! its next move, or as it is let go. Not here: a drag that leaves the window or comes from
//! outside, spring loading, scrolling under a drag, a long press that starts one, callbacks that
//! panic or change the drag they hear of.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use flui_foundation::testing::goals::{Goal, Goals, cases};
use flui_interaction::drag::{DragItem, DragOutcome};
use flui_platform::transfer::TransferActions;
use flui_protocol::geometry::LogicalPoint;
use flui_protocol::input::PointerDevice;
use flui_testing::fixture::SharedSignal;
use flui_testing::scenario::{HeldPointer, TestWindow, Tester, WindowSpec, find};
use flui_view::prelude::*;
use flui_view::{BoxedView, ViewExt};
use flui_widgets::prelude::*;
use flui_widgets::{
    AlternativeKind, CommandAppearance, DragCommands, Draggable, DropCommands, DropHover,
    DropTarget, InsertPosition, Overlay, OverlayEntry, OverlayHandle,
};
use proptest::collection::vec;
use proptest::prelude::*;
use proptest::sample::select;

const FINGERS: usize = 3;
/// The finger that is a mouse.
const MOUSE: usize = 2;
const CARDS: usize = 2;
const TARGETS: usize = 3;

/// Where in a card it is pressed.
const GRAB: (f64, f64) = (40.0, 30.0);

/// Left, top, width, height.
type Place = (f64, f64, f64, f64);
const CARD: [Place; CARDS] = [(0.0, 0.0, 120.0, 60.0), (200.0, 0.0, 120.0, 60.0)];
/// The last stands inside the one before it, and leaves with it.
const TARGET: [Place; TARGETS] = [
    (0.0, 100.0, 150.0, 200.0),
    (180.0, 100.0, 200.0, 200.0),
    (240.0, 160.0, 80.0, 80.0),
];

fn holds(place: Place, (x, y): (f64, f64)) -> bool {
    let (left, top, width, height) = place;
    (left..left + width).contains(&x) && (top..top + height).contains(&y)
}

/// A card and the item it is built for.
type Item = (usize, u32);

#[derive(Clone, Debug, PartialEq)]
struct Desk {
    /// The item each card is built for, while it is in the tree.
    cards: [Option<u32>; CARDS],
    /// What each target takes, none of it to decline, while it is in the tree.
    targets: [Option<TransferActions>; TARGETS],
    /// Whether a card that was moved leaves the tree.
    moves: bool,
}

impl Desk {
    /// What the target takes, if it is in the tree.
    fn target(&self, at: usize) -> Option<TransferActions> {
        self.targets[at].filter(|_| at != 2 || self.targets[1].is_some())
    }

    /// The targets under a point, the innermost first.
    fn under(&self, point: (f64, f64)) -> impl Iterator<Item = usize> {
        (0..TARGETS)
            .rev()
            .filter(move |&at| self.target(at).is_some() && holds(TARGET[at], point))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum DragEvent {
    Started(Item),
    /// The target, the item, and the action it was dropped with.
    Dropped(usize, Item, u8),
    /// The item, and the action it was dropped with; none where it was cancelled.
    Ended(Item, Option<u8>),
}

#[derive(Default)]
struct DragLog {
    drag_events: RefCell<Vec<DragEvent>>,
    /// What each target last showed.
    shown: RefCell<[DropHover; TARGETS]>,
}

#[derive(Clone, StatefulView)]
struct Table {
    desk: SharedSignal<Desk>,
    drag_log: Rc<DragLog>,
}

struct TableState {
    overlay: OverlayHandle,
    _content: OverlayEntry,
}

impl StatefulView for Table {
    type State = TableState;
    fn create_state(&self, _: &dyn LifecycleContext) -> TableState {
        let overlay = OverlayHandle::new();
        let view = Content {
            desk: self.desk.clone(),
            drag_log: Rc::clone(&self.drag_log),
        };
        let content = OverlayEntry::new(move |_| view.clone().into_view().boxed());
        overlay.insert(&content, &InsertPosition::Top);
        TableState {
            overlay,
            _content: content,
        }
    }
}

impl ViewState<Table> for TableState {
    fn build(&self, _: &Table, _: &dyn BuildContext) -> impl IntoView {
        Overlay::new(self.overlay.clone())
    }
}

#[derive(Clone, StatefulView)]
struct Content {
    desk: SharedSignal<Desk>,
    drag_log: Rc<DragLog>,
}

struct ContentState {
    desk: Signal<Desk>,
}

impl StatefulView for Content {
    type State = ContentState;
    fn create_state(&self, ctx: &dyn LifecycleContext) -> ContentState {
        ContentState {
            desk: self.desk.bind(ctx),
        }
    }
}

impl ViewState<Content> for ContentState {
    fn build(&self, view: &Content, ctx: &dyn BuildContext) -> impl IntoView {
        let desk = self.desk.get(ctx);
        // One that is gone leaves another view in its place.
        let gone = || SizedBox::shrink().boxed();
        let target = |at: usize, inner: Option<BoxedView>| {
            desk.target(at).map_or_else(gone, |takes| {
                target(at, takes, &view.drag_log, inner).boxed()
            })
        };
        let (left, top, width, height) = TARGET[2];
        let inside = (left - TARGET[1].0, top - TARGET[1].1, width, height);
        let inner = placed(inside, target(2, None));
        let card = |at: usize| {
            desk.cards[at].map_or_else(gone, |item| {
                card((at, item), self.desk, &view.drag_log).boxed()
            })
        };
        Stack::new(vec![
            placed(CARD[0], card(0)),
            placed(CARD[1], card(1)),
            placed(TARGET[0], target(0, None)),
            placed(TARGET[1], target(1, Some(inner))),
        ])
    }
}

fn placed((left, top, width, height): Place, child: impl IntoView) -> BoxedView {
    Positioned::new(child)
        .left(left)
        .top(top)
        .width(width)
        .height(height)
        .into_view()
        .boxed()
}

fn quiet() -> AlternativeKind {
    AlternativeKind::context_menu(|_, _| {})
}

fn card(item: Item, desk: Signal<Desk>, drag_log: &Rc<DragLog>) -> Draggable {
    let (at, _) = item;
    let (started, ended) = (Rc::clone(drag_log), Rc::clone(drag_log));
    let label = |what: &str| CommandAppearance::new(format!("{what} {at}"), SizedBox::shrink());
    let commands = DragCommands::new(label("Cut"))
        .copy(label("Copy"))
        .alternative(quiet());
    Draggable::try_new(
        commands,
        move || vec![DragItem::new().with_value(item)],
        SizedBox::expand().child(Text::new(format!("card {at}"))),
    )
    .expect("the labels differ")
    .feedback(move || Text::new("feedback").into_view().boxed())
    .child_when_dragging(move || Text::new(format!("lifted {at}")).into_view().boxed())
    .on_drag_started(move |_| {
        started
            .drag_events
            .borrow_mut()
            .push(DragEvent::Started(item));
    })
    .on_drag_end(move |ctx, outcome: DragOutcome| {
        let action = match outcome {
            DragOutcome::Dropped { action } => Some(action.bits()),
            DragOutcome::Cancelled => None,
        };
        ended
            .drag_events
            .borrow_mut()
            .push(DragEvent::Ended(item, action));
        // A card that was moved is gone from here, as an application would have it.
        if action == Some(TransferActions::MOVE.bits()) {
            let moved = desk.update(ctx, |desk| {
                if desk.moves && desk.cards[item.0] == Some(item.1) {
                    desk.cards[item.0] = None;
                }
            });
            moved.expect("the desk is there while its cards are");
        }
    })
}

fn target(
    at: usize,
    takes: TransferActions,
    drag_log: &Rc<DragLog>,
    inner: Option<BoxedView>,
) -> DropTarget {
    let (shown, dropped) = (Rc::clone(drag_log), Rc::clone(drag_log));
    let paste = CommandAppearance::new(format!("Paste {at}"), SizedBox::shrink());
    DropTarget::try_new(
        DropCommands::new(paste).alternative(quiet()),
        move |drag| drag.value::<Item>().map(|_| takes),
        move |hover| {
            shown.shown.borrow_mut()[at] = hover;
            let mut inside = vec![Text::new(format!("target {at}")).boxed()];
            inside.extend(inner.clone());
            Stack::new(inside).boxed()
        },
    )
    .expect("the label says what it is")
    .on_drop(move |_, drag, _, action| {
        let item = *drag.value::<Item>().expect("a card carries its item");
        let drag_event = DragEvent::Dropped(at, item, action.bits());
        dropped.drag_events.borrow_mut().push(drag_event);
    })
}

#[derive(Clone, Debug)]
enum Step {
    /// The finger goes down on the card.
    Press(usize, usize),
    /// The finger goes to a point.
    Go(usize, (f64, f64)),
    /// It goes there and is lifted.
    Release(usize, (f64, f64)),
    Lift(usize),
    Cancel(usize),
    Escape,
    /// The card is built for another item, or comes back for one.
    Card(usize),
    CardGone(usize),
    /// The target takes this from now on, or comes back taking it.
    Target(usize, TransferActions),
    TargetGone(usize),
    /// The card is cut, or copied.
    Hold(usize, bool),
    Paste(usize),
}

fn takes() -> impl Strategy<Value = TransferActions> {
    select(vec![
        // Twice, so that one declines often enough.
        TransferActions::empty(),
        TransferActions::empty(),
        TransferActions::MOVE,
        TransferActions::COPY,
        TransferActions::MOVE | TransferActions::COPY,
    ])
}

fn step() -> impl Strategy<Value = Step> {
    let finger = || 0..FINGERS;
    // Mostly over the targets.
    let point = || {
        let in_one = select(vec![TARGET[0], TARGET[1], TARGET[2], TARGET[2]]).prop_flat_map(
            |(left, top, width, height)| {
                (0.05..0.95, 0.05..0.95).prop_map(move |(x, y): (f64, f64)| {
                    ((left + x * width).round(), (top + y * height).round())
                })
            },
        );
        let anywhere = (1_u16..399, 70_u16..319).prop_map(|(x, y)| (f64::from(x), f64::from(y)));
        prop_oneof![4 => in_one, 1 => anywhere]
    };
    prop_oneof![
        5 => (finger(), 0..CARDS).prop_map(|(it, card)| Step::Press(it, card)),
        8 => (finger(), point()).prop_map(|(it, to)| Step::Go(it, to)),
        4 => (finger(), point()).prop_map(|(it, to)| Step::Release(it, to)),
        2 => finger().prop_map(Step::Lift),
        1 => finger().prop_map(Step::Cancel),
        1 => Just(Step::Escape),
        2 => (0..CARDS).prop_map(Step::Card),
        1 => (0..CARDS).prop_map(Step::CardGone),
        3 => (0..TARGETS, takes()).prop_map(|(at, takes)| Step::Target(at, takes)),
        2 => (0..TARGETS).prop_map(Step::TargetGone),
        2 => (0..CARDS, any::<bool>()).prop_map(|(card, copy)| Step::Hold(card, copy)),
        2 => (0..TARGETS).prop_map(Step::Paste),
    ]
}

/// A drag under way.
#[derive(Clone, Debug)]
struct Drag {
    item: Item,
    /// The targets it is over, the innermost first, with what each answered its last move.
    over: Vec<(usize, TransferActions)>,
}

#[derive(Clone, Copy, Debug)]
enum Holds {
    /// It is down on a card and has not moved.
    Card(usize),
    Drag(u64),
    /// What it took is gone.
    Nothing,
}

struct Reached {
    dropped: Goal,
    inner: Goal,
    outer: Goal,
    crowded: Goal,
    twice: Goal,
    another: Goal,
    source_left: Goal,
    target_left: Goal,
    escaped: Goal,
    pasted: Goal,
    declined: Goal,
}

struct Run<'a> {
    tester: Tester,
    signal: SharedSignal<Desk>,
    drag_log: Rc<DragLog>,
    read: usize,
    desk: Desk,
    /// What each finger that is down holds, and where it is.
    fingers: [Option<(Holds, (f64, f64))>; FINGERS],
    /// By a number that grows with each start.
    drags: BTreeMap<u64, Drag>,
    next: u64,
    /// The cut or copy that waits for a paste.
    held: Option<(u64, TransferActions)>,
    /// The drags over each target in the order they came, with what each was answered.
    hovers: [Vec<(u64, TransferActions)>; TARGETS],
    /// How many steps each finger has waited on its card.
    waited: [u32; FINGERS],
    items: u32,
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

/// The one action a drop takes of those a target answered: a copy before a move.
fn one_of(takes: TransferActions) -> Option<TransferActions> {
    [TransferActions::COPY, TransferActions::MOVE]
        .into_iter()
        .find(|&action| takes.contains(action))
}

impl<'a> Run<'a> {
    fn open(targets: [TransferActions; TARGETS], moves: bool, reached: &'a Reached) -> Self {
        let desk = Desk {
            cards: [Some(0); CARDS],
            targets: targets.map(Some),
            moves,
        };
        let signal = SharedSignal::new(desk.clone());
        let drag_log = Rc::<DragLog>::default();
        let view = Table {
            desk: signal.clone(),
            drag_log: Rc::clone(&drag_log),
        };
        let window = TestWindow::new(WindowSpec::new(400, 320));
        let mut tester = Tester::mount_in(view, window);
        tester.pump();
        Self {
            tester,
            signal,
            drag_log,
            read: 0,
            desk,
            fingers: [None; FINGERS],
            drags: BTreeMap::new(),
            next: 0,
            held: None,
            hovers: Default::default(),
            waited: [0; FINGERS],
            items: 0,
            reached,
        }
    }

    fn start(&mut self, card: usize) -> (u64, DragEvent) {
        let item = (card, self.desk.cards[card].expect("the card is there"));
        self.next += 1;
        self.drags.insert(
            self.next,
            Drag {
                item,
                over: Vec::new(),
            },
        );
        let lifted = self.drags.values().filter(|drag| drag.item.0 == card);
        self.reached.twice.reach_if(lifted.count() > 1);
        (self.next, DragEvent::Started(item))
    }

    /// The drag is over `under` now, and each answers.
    fn over(&mut self, id: u64, under: Vec<usize>) {
        let answer = |at| (at, self.desk.target(at).expect("it is in the tree"));
        let over: Vec<_> = under.into_iter().map(answer).collect();
        for (at, hovers) in self.hovers.iter_mut().enumerate() {
            let answer = over.iter().find(|(it, _)| *it == at);
            let known = hovers.iter().position(|&(it, _)| it == id);
            match (answer, known) {
                (Some(&(_, takes)), Some(known)) => hovers[known].1 = takes,
                (Some(&(_, takes)), None) => hovers.push((id, takes)),
                (None, Some(known)) => drop(hovers.remove(known)),
                (None, None) => {}
            }
            self.reached.crowded.reach_if(hovers.len() > 1);
        }
        self.drags.get_mut(&id).expect("it is under way").over = over;
    }

    /// The drag ends: dropped with the action on the target, or cancelled.
    fn end(&mut self, id: u64, dropped: Option<(usize, TransferActions)>) -> Vec<DragEvent> {
        self.over(id, Vec::new());
        let item = self.drags.remove(&id).expect("it is under way").item;
        if self.held.is_some_and(|(held, _)| held == id) {
            self.held = None;
        }
        for (holds, _) in self.fingers.iter_mut().flatten() {
            if matches!(*holds, Holds::Drag(it) if it == id) {
                *holds = Holds::Nothing;
            }
        }
        let action = dropped.map(|(_, action)| action.bits());
        let drop = dropped.map(|(at, action)| DragEvent::Dropped(at, item, action.bits()));
        self.reached
            .another
            .reach_if(self.desk.cards[item.0].is_some_and(|now| now != item.1));
        let mut drag_events = Vec::from_iter(drop);
        drag_events.push(DragEvent::Ended(item, action));
        let moved = dropped.is_some_and(|(_, action)| action == TransferActions::MOVE);
        if moved && self.desk.moves && self.desk.cards[item.0] == Some(item.1) {
            self.desk.cards[item.0] = None;
            drag_events.extend(self.card_left(item.0));
        }
        drag_events
    }

    /// The card is out of the tree, and with it every drag of it.
    fn card_left(&mut self, at: usize) -> Vec<DragEvent> {
        for (holds, _) in self.fingers.iter_mut().flatten() {
            if matches!(*holds, Holds::Card(card) if card == at) {
                *holds = Holds::Nothing;
            }
        }
        let of = |(&id, drag): (&u64, &Drag)| (drag.item.0 == at).then_some(id);
        let drags: Vec<_> = self.drags.iter().filter_map(of).collect();
        self.reached.source_left.reach_if(!drags.is_empty());
        drags
            .into_iter()
            .flat_map(|id| self.end(id, None))
            .collect()
    }

    fn go(&mut self, it: usize, to: (f64, f64)) -> Vec<DragEvent> {
        let Some((holds, at)) = self.fingers[it].as_mut() else {
            return Vec::new();
        };
        *at = to;
        let mut drag_events = Vec::new();
        if let Holds::Card(card) = *holds {
            let (id, started) = self.start(card);
            self.fingers[it] = Some((Holds::Drag(id), to));
            drag_events.push(started);
        }
        if let Some((Holds::Drag(id), _)) = self.fingers[it] {
            self.over(id, self.desk.under(to).collect());
        }
        finger(it).move_to(&mut self.tester, LogicalPoint::new(to.0, to.1));
        drag_events
    }

    fn lift(&mut self, it: usize) -> Vec<DragEvent> {
        let Some((holds, at)) = self.fingers[it].take() else {
            return Vec::new();
        };
        finger(it).release(&mut self.tester);
        let Holds::Drag(id) = holds else {
            return Vec::new();
        };
        // The targets are asked once more as it is let go.
        self.over(id, self.desk.under(at).collect());
        let over = &self.drags[&id].over;
        let taken = over
            .iter()
            .find_map(|&(at, takes)| Some((at, one_of(takes)?)));
        self.reached.dropped.reach_if(taken.is_some());
        let in_two = over.len() == 2;
        self.reached
            .inner
            .reach_if(in_two && taken.is_some_and(|(at, _)| at == 2));
        self.reached
            .outer
            .reach_if(in_two && taken.is_some_and(|(at, _)| at == 1));
        self.end(id, taken)
    }

    fn give(&mut self) {
        self.signal.set(self.desk.clone());
        self.tester.pump();
    }

    /// Asks for a command as a screen reader does; whether it was done.
    fn command(&mut self, what: String, on: String) -> bool {
        let done = self.tester.try_command(&find::text(on), what.as_str());
        done.is_ok()
    }

    /// The first finger from `it` on that is down, or up; `it` where there is none.
    fn next(&self, it: usize, down: bool) -> usize {
        let mut fingers = (it..FINGERS).chain(0..it);
        let found = fingers.find(|&it| self.fingers[it].is_some() == down);
        found.unwrap_or(it)
    }

    fn follow(&mut self, step: &Step) -> Vec<DragEvent> {
        match *step {
            Step::Press(it, card) => {
                let it = self.next(it, false);
                if self.fingers[it].is_some() || self.desk.cards[card].is_none() {
                    return Vec::new();
                }
                let (left, top, ..) = CARD[card];
                let at = (left + GRAB.0, top + GRAB.1);
                self.fingers[it] = Some((Holds::Card(card), at));
                finger(it).press(&mut self.tester, LogicalPoint::new(at.0, at.1));
                self.waited[it] = 0;
                // The menu's long press waits for the first finger on the card; a press it does
                // not wait for, another finger's or a mouse's, is the drag at once.
                let waits = |(other, held): (usize, &Option<(Holds, _)>)| {
                    other != it && matches!(held, Some((Holds::Card(on), _)) if *on == card)
                };
                let beside = self.fingers.iter().enumerate().any(waits);
                if it != MOUSE && !beside {
                    return Vec::new();
                }
                let (id, started) = self.start(card);
                self.fingers[it] = Some((Holds::Drag(id), at));
                vec![started]
            }
            Step::Go(it, to) => self.go(self.next(it, true), to),
            Step::Release(it, to) => {
                let it = self.next(it, true);
                let mut drag_events = self.go(it, to);
                drag_events.extend(self.lift(it));
                drag_events
            }
            Step::Lift(it) => self.lift(self.next(it, true)),
            Step::Cancel(it) => {
                let it = self.next(it, true);
                let Some((holds, _)) = self.fingers[it].take() else {
                    return Vec::new();
                };
                finger(it).cancel(&mut self.tester);
                match holds {
                    Holds::Drag(id) => self.end(id, None),
                    _ => Vec::new(),
                }
            }
            Step::Escape => {
                self.tester.press_keys(&["Escape"]);
                self.reached.escaped.reach_if(!self.drags.is_empty());
                let mut drag_events = Vec::new();
                while let Some(&id) = self.drags.keys().next() {
                    drag_events.extend(self.end(id, None));
                }
                drag_events
            }
            Step::Card(at) => {
                self.items += 1;
                self.desk.cards[at] = Some(self.items);
                self.give();
                Vec::new()
            }
            Step::CardGone(at) => {
                if self.desk.cards[at].take().is_none() {
                    return Vec::new();
                }
                self.give();
                self.card_left(at)
            }
            Step::Target(at, takes) => {
                self.desk.targets[at] = Some(takes);
                self.give();
                Vec::new()
            }
            Step::TargetGone(at) => {
                self.desk.targets[at] = None;
                for gone in 0..TARGETS {
                    if self.desk.target(gone).is_none() {
                        self.reached
                            .target_left
                            .reach_if(!self.hovers[gone].is_empty());
                        self.hovers[gone].clear();
                        for drag in self.drags.values_mut() {
                            drag.over.retain(|&(it, _)| it != gone);
                        }
                    }
                }
                self.give();
                Vec::new()
            }
            Step::Hold(card, copy) => {
                if self.desk.cards[card].is_none() {
                    return Vec::new();
                }
                let (what, action) = if copy {
                    ("Copy", TransferActions::COPY)
                } else {
                    ("Cut", TransferActions::MOVE)
                };
                let lifted = self.drags.values().any(|drag| drag.item.0 == card);
                let shown = if lifted { "lifted" } else { "card" };
                let done = self.command(format!("{what} {card}"), format!("{shown} {card}"));
                assert!(done, "a card is {what}");
                let (id, started) = self.start(card);
                // The one that waited is told first.
                let mut drag_events = Vec::new();
                if let Some((before, _)) = self.held {
                    drag_events.extend(self.end(before, None));
                }
                self.held = Some((id, action));
                drag_events.push(started);
                drag_events
            }
            Step::Paste(at) => {
                let Some(takes) = self.desk.target(at) else {
                    return Vec::new();
                };
                let done = self.command(format!("Paste {at}"), format!("target {at}"));
                let waits = self.held.filter(|_| done);
                let known = self.held.is_some_and(|(_, action)| takes.contains(action));
                assert_eq!(done, known, "whether the paste into {at} was done");
                self.reached.declined.reach_if(self.held.is_some() && !done);
                self.reached.pasted.reach_if(done);
                waits.map_or_default(|(id, action)| self.end(id, Some((at, action))))
            }
        }
    }

    fn step(&mut self, step: &Step) {
        for it in 0..FINGERS {
            self.waited[it] += 1;
            // Longer, and it is a long press.
            if self.waited[it] > 6 && matches!(self.fingers[it], Some((Holds::Card(_), _))) {
                self.take(&Step::Cancel(it));
            }
        }
        self.take(step);
    }

    fn take(&mut self, step: &Step) {
        let mut expected = self.follow(step);
        self.tester.pump();
        let mut drag_events = self.drag_log.drag_events.borrow()[self.read..].to_vec();
        self.read += drag_events.len();
        // Several end together, in no order that is promised; a drop comes before all the ends.
        let dropped = |drag_events: &[DragEvent]| {
            drag_events
                .iter()
                .position(|it| matches!(it, DragEvent::Dropped(..)))
        };
        let from = match step {
            Step::Escape | Step::CardGone(_) => Some(0),
            _ => dropped(&expected).map(|at| at + 2),
        };
        for drag_events in [&mut drag_events, &mut expected] {
            if let Some(last) = from.and_then(|from| drag_events.get_mut(from..)) {
                last.sort_unstable();
            }
        }
        assert_eq!(drag_events, expected, "what was told at {step:?}");
        let shown = *self.drag_log.shown.borrow();
        for (at, shown) in shown.into_iter().enumerate() {
            if self.desk.target(at).is_none() {
                continue;
            }
            let hovers = &self.hovers[at];
            let accepted = hovers.iter().find(|(_, takes)| !takes.is_empty());
            let expected = match accepted {
                Some(&(_, takes)) => DropHover::Accepting(takes),
                None if hovers.is_empty() => DropHover::Idle,
                None => DropHover::Declined,
            };
            assert_eq!(shown, expected, "what target {at} shows at {step:?}");
        }
        for card in 0..CARDS {
            let lifted = self.drags.values().any(|drag| drag.item.0 == card);
            let shown = find::text(format!("lifted {card}")).all();
            let shown = self.tester.find_all(&shown).len();
            assert_eq!(shown, usize::from(lifted), "card {card} lifted at {step:?}");
        }
        // The feedback keeps the place in the card it was grabbed at; the window cuts it at
        // its side.
        let mut expected: Vec<_> = (self.fingers.iter().flatten())
            .filter(|(holds, _)| matches!(holds, Holds::Drag(_)))
            .map(|(_, at)| ((at.0 - GRAB.0).max(0.0), at.1 - GRAB.1))
            .collect();
        let feedback = find::text("feedback").all();
        let shown = self.tester.find_all(&feedback).into_iter();
        let mut shown: Vec<_> = shown
            .map(|it| it.node.surface_rect.expect("it is laid out"))
            .map(|rect| (rect.x, rect.y))
            .collect();
        expected.sort_by(|a, b| a.partial_cmp(b).expect("finite"));
        shown.sort_unstable();
        let near = |(a, b): (&(i32, i32), &(f64, f64))| {
            let a = (f64::from(a.0), f64::from(a.1));
            (a.0 - b.0).abs() < 1.0 && (a.1 - b.1).abs() < 1.0
        };
        assert!(
            shown.len() == expected.len() && shown.iter().zip(&expected).all(near),
            "feedbacks at {shown:?}, not {expected:?}, at {step:?}"
        );
    }
}

#[test]
fn drags_do_what_the_model_of_them_says() {
    let goals = Goals::new();
    let reached = Reached {
        dropped: goals.must("a target took a drop"),
        inner: goals.must("the inner of two targets took it"),
        outer: goals.must("the outer took what the inner declined"),
        crowded: goals.must("two drags were over one target"),
        twice: goals.must("one card was dragged twice at once"),
        another: goals.must("a drag ended after its card was built for another item"),
        source_left: goals.must("a card left the tree while it was dragged"),
        target_left: goals.must("a target left the tree under a drag"),
        escaped: goals.must("Escape ended a drag"),
        pasted: goals.must("a paste took what waited"),
        declined: goals.must("a paste was declined"),
    };
    proptest!(ProptestConfig::with_cases(cases(256)), |(
        targets in [takes(), takes(), takes()],
        moves in any::<bool>(),
        steps in vec(step(), 1..40),
    )| {
        let mut run = Run::open(targets, moves, &reached);
        for step in &steps {
            run.step(step);
        }
        for it in 0..FINGERS {
            run.take(&Step::Cancel(it));
        }
        run.take(&Step::Escape);
        assert!(run.drags.is_empty(), "nothing is under way");
        run.tester.finish();
    });
}
