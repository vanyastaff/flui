//! A derived view skips the rebuild of an equal view: by its `PartialEq` where it has one
//! (ADR-0412), and else field by field, through each field's `ViewValue` (ADR-0448). A field
//! nothing can compare makes the view take every view it is offered.

use std::cell::RefCell;
use std::rc::Rc;

use flui_view::ErrorView;
use flui_view::prelude::*;

fn leaf() -> ErrorView {
    ErrorView::new("a compared view's subtree")
}

#[derive(Clone, PartialEq, StatelessView)]
struct Compared {
    label: &'static str,
}

impl StatelessView for Compared {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        leaf()
    }
}

/// A view whose type states no comparison, over fields that compare.
#[derive(Clone, StatelessView)]
struct Fielded {
    label: &'static str,
    count: u32,
    rows: Vec<String>,
    shared: Rc<[u32]>,
    point: Point<f32>,
}

/// An application's value over a parameter, whose derive bounds the parameter by `ViewValue`.
#[derive(Clone, Copy, ViewValue)]
struct Point<T> {
    x: T,
}

impl StatelessView for Fielded {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        ErrorView::new(self.label)
    }
}

/// An application's record that derives `ViewValue`, so a list of it compares.
#[derive(Clone, ViewValue)]
struct Order {
    number: u32,
    customer: String,
}

/// An enum of the application that derives `ViewValue`.
#[derive(Clone, ViewValue)]
enum Filter {
    All,
    Status(u8),
    Named { name: String },
}

#[derive(Clone, StatelessView)]
struct Orders {
    orders: Vec<Order>,
    filter: Filter,
}

impl StatelessView for Orders {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        leaf()
    }
}

/// A view that holds a closure: nothing says two closures build the same.
#[derive(Clone, StatelessView)]
struct WithCallback {
    label: &'static str,
    on_tap: Rc<dyn Fn()>,
}

impl StatelessView for WithCallback {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        ErrorView::new(self.label)
    }
}

/// A view that holds a cell it shares and does not say how it compares.
#[derive(Clone, StatelessView)]
struct WithCell {
    items: Rc<RefCell<Vec<u8>>>,
}

impl StatelessView for WithCell {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        leaf()
    }
}

/// A view with no fields builds from what the framework tracks alone.
#[derive(Clone, StatelessView)]
struct Unit;

impl StatelessView for Unit {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        leaf()
    }
}

/// A view enum without `PartialEq` names no fields to compare.
#[derive(Clone, StatelessView)]
enum Choice {
    One,
}

impl StatelessView for Choice {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        leaf()
    }
}

/// A view over a parameter its own bounds say is `PartialEq`.
#[derive(Clone, PartialEq, StatelessView)]
struct Bounded<T: Clone + PartialEq + 'static> {
    value: T,
}

impl<T: Clone + PartialEq + 'static> StatelessView for Bounded<T> {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        leaf()
    }
}

/// A view over a parameter with no such bound: neither its `PartialEq` nor its field's
/// comparison holds for every `T`, and the derive's impl, written for every `T`, cannot name
/// them.
#[derive(Clone, PartialEq, StatelessView)]
struct Unbounded<T: Clone + 'static> {
    value: T,
}

impl<T: Clone + 'static> StatelessView for Unbounded<T> {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        leaf()
    }
}

/// A view without `PartialEq` over a parameter its own bounds say is `ViewValue`: its field
/// compares through that bound.
#[derive(Clone, StatelessView)]
struct Valued<T: Clone + ViewValue + 'static> {
    value: T,
}

impl<T: Clone + ViewValue + 'static> StatelessView for Valued<T> {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        leaf()
    }
}

#[derive(Clone, PartialEq, StatefulView)]
struct Counter {
    start: u32,
}

struct CounterState;

impl StatefulView for Counter {
    type State = CounterState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        CounterState
    }
}

impl ViewState<Counter> for CounterState {
    fn build(&self, _view: &Counter, _ctx: &dyn BuildContext) -> impl IntoView {
        leaf()
    }
}

/// A stateful view whose type states no comparison, over a field that compares.
#[derive(Clone, StatefulView)]
struct Tally {
    start: u32,
}

impl StatefulView for Tally {
    type State = CounterState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        CounterState
    }
}

impl ViewState<Tally> for CounterState {
    fn build(&self, _view: &Tally, _ctx: &dyn BuildContext) -> impl IntoView {
        leaf()
    }
}

#[test]
fn a_derived_view_skips_an_equal_rebuild_by_its_partial_eq() {
    let a = Compared { label: "a" };
    assert!(a.should_skip_rebuild(&Compared { label: "a" }));
    assert!(!a.should_skip_rebuild(&Compared { label: "b" }));

    assert!(Bounded { value: 1_u8 }.should_skip_rebuild(&Bounded { value: 1_u8 }));
    assert!(!Bounded { value: 1_u8 }.should_skip_rebuild(&Bounded { value: 2_u8 }));
    assert!(
        !Unbounded { value: 1_u8 }.should_skip_rebuild(&Unbounded { value: 1_u8 }),
        "a view whose bounds make neither it nor its field comparable is taken each time"
    );
    assert!(Valued { value: 1_u8 }.should_skip_rebuild(&Valued { value: 1_u8 }));
    assert!(!Valued { value: 1_u8 }.should_skip_rebuild(&Valued { value: 2_u8 }));

    let counter = Counter { start: 1 };
    assert!(counter.should_skip_rebuild(&Counter { start: 1 }));
    assert!(!counter.should_skip_rebuild(&Counter { start: 2 }));
}

/// Each row: a view whose type states no comparison, the same view built again from equal
/// values, and whether the element skips it.
#[test]
fn a_derived_view_without_partial_eq_compares_field_by_field() {
    let shared: Rc<[u32]> = Rc::from([1, 2]);
    let fielded = |label, count, shared: &Rc<[u32]>| Fielded {
        label,
        count,
        rows: vec![String::from("a"), String::from("b")],
        shared: Rc::clone(shared),
        point: Point { x: 1.0 },
    };
    let held = fielded("a", 1, &shared);
    assert!(
        fielded("a", 1, &shared).should_skip_rebuild(&held),
        "a str, a u32, a Vec of String, one Rc handed on and a derived ViewValue"
    );
    assert!(!fielded("b", 1, &shared).should_skip_rebuild(&held));
    assert!(!fielded("a", 2, &shared).should_skip_rebuild(&held));
    assert!(
        !fielded("a", 1, &Rc::from([1, 2])).should_skip_rebuild(&held),
        "an Rc compares by pointer: another allocation of equal values is another value"
    );
    let mut moved = fielded("a", 1, &shared);
    moved.point = Point { x: 2.0 };
    assert!(!moved.should_skip_rebuild(&held));
    let mut grown = fielded("a", 1, &shared);
    grown.rows.push(String::from("c"));
    assert!(!grown.should_skip_rebuild(&held));

    let orders = |customer: &str, filter| Orders {
        orders: vec![Order {
            number: 1,
            customer: customer.to_owned(),
        }],
        filter,
    };
    let held = orders(
        "Ada",
        Filter::Named {
            name: String::from("x"),
        },
    );
    assert!(
        orders(
            "Ada",
            Filter::Named {
                name: String::from("x")
            }
        )
        .should_skip_rebuild(&held),
        "a Vec of a record and an enum, both deriving ViewValue"
    );
    assert!(
        !orders(
            "Grace",
            Filter::Named {
                name: String::from("x")
            }
        )
        .should_skip_rebuild(&held)
    );
    assert!(
        !orders(
            "Ada",
            Filter::Named {
                name: String::from("y")
            }
        )
        .should_skip_rebuild(&held)
    );
    assert!(!orders("Ada", Filter::Status(1)).should_skip_rebuild(&held));
    assert!(orders("Ada", Filter::All).should_skip_rebuild(&orders("Ada", Filter::All)));
    assert!(
        orders("Ada", Filter::Status(2)).should_skip_rebuild(&orders("Ada", Filter::Status(2)))
    );

    assert!(Tally { start: 1 }.should_skip_rebuild(&Tally { start: 1 }));
    assert!(!Tally { start: 1 }.should_skip_rebuild(&Tally { start: 2 }));
    assert!(Unit.should_skip_rebuild(&Unit), "a view with no fields");
}

#[test]
fn a_field_nothing_can_compare_takes_the_rebuild() {
    let on_tap: Rc<dyn Fn()> = Rc::new(|| {});
    let with_callback = WithCallback {
        label: "a",
        on_tap: Rc::clone(&on_tap),
    };
    assert!(
        !with_callback.should_skip_rebuild(&with_callback.clone()),
        "a closure, even the same one"
    );

    let cell = WithCell {
        items: Rc::default(),
    };
    let offered = cell.clone();
    offered.items.borrow_mut().push(1);
    assert!(
        !offered.should_skip_rebuild(&cell),
        "a shared cell, written between the two views"
    );
    assert!(
        !Choice::One.should_skip_rebuild(&Choice::One),
        "a view enum compares only by its PartialEq"
    );
}

/// A view that is `PartialEq` and reads a cell it shares: a write to the cell leaves two of
/// its values equal, so it declines the comparison.
#[derive(Clone, PartialEq, StatelessView)]
#[view(always_rebuild)]
struct Shared {
    items: std::rc::Rc<std::cell::RefCell<Vec<u8>>>,
}

impl StatelessView for Shared {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        leaf()
    }
}

#[test]
fn a_view_marked_always_rebuild_is_taken_though_it_compares_equal() {
    let shared = Shared {
        items: std::rc::Rc::default(),
    };
    let offered = shared.clone();
    offered.items.borrow_mut().push(1);
    assert!(shared == offered, "both hold the one cell");
    assert!(!offered.should_skip_rebuild(&shared));
}

/// What the state of a [`Logged`] saw. It compares equal to every other log, so two views
/// differ only by their `config`.
#[derive(Clone, Default)]
struct Log(std::rc::Rc<std::cell::RefCell<Vec<String>>>);

impl PartialEq for Log {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

#[derive(Clone, PartialEq, StatefulView)]
struct Logged {
    config: &'static str,
    log: Log,
}

struct LoggedState(Log);

impl StatefulView for Logged {
    type State = LoggedState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        LoggedState(self.log.clone())
    }
}

impl ViewState<Logged> for LoggedState {
    fn build(&self, _view: &Logged, _ctx: &dyn BuildContext) -> impl IntoView {
        leaf()
    }

    fn did_update_view(&mut self, old_view: &Logged, new_view: &Logged) {
        self.0
            .0
            .borrow_mut()
            .push(format!("update {} -> {}", old_view.config, new_view.config));
    }
}

/// An element offered a view equal to the one it holds takes it without a rebuild, and its
/// state is told, with the view it held before (ADR-0412 §2).
#[test]
fn an_equal_view_offered_reaches_the_state_with_the_view_held_before() {
    use flui_view::__runtime::{BuildOwner, ElementTree};

    let log = Log::default();
    let view = |config| Logged {
        config,
        log: log.clone(),
    };
    let mut tree = ElementTree::new();
    let mut owner = BuildOwner::new();
    let root = tree.mount_root(&view("a").boxed(), &mut owner.element_owner_mut());
    owner.schedule_build_for(root, 0, flui_view::RebuildReason::InitialMount);
    owner.build_scope(&mut tree);

    tree.update(root, &view("a"), &mut owner.element_owner_mut());
    assert_eq!(*log.0.borrow(), ["update a -> a"]);
}

#[derive(Clone)]
struct CountedEq {
    value: &'static str,
    comparisons: std::rc::Rc<std::cell::Cell<u32>>,
}

impl PartialEq for CountedEq {
    fn eq(&self, other: &Self) -> bool {
        self.comparisons.set(self.comparisons.get() + 1);
        self.value == other.value
    }
}

#[derive(Clone, StatelessView)]
struct ComparableBeforeOpaque {
    first: CountedEq,
    second: std::rc::Rc<dyn Fn()>,
}

impl StatelessView for ComparableBeforeOpaque {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        let _ = (&self.first.value, &self.second);
        leaf()
    }
}

/// An opaque field later in the struct declines `should_skip_rebuild` before running `PartialEq`
/// on earlier fields.
#[test]
fn an_opaque_field_after_comparable_fields_skips_earlier_comparisons() {
    let comparisons = std::rc::Rc::new(std::cell::Cell::new(0));
    let action: std::rc::Rc<dyn Fn()> = std::rc::Rc::new(|| {});
    let held = ComparableBeforeOpaque {
        first: CountedEq {
            value: "same",
            comparisons: std::rc::Rc::clone(&comparisons),
        },
        second: std::rc::Rc::clone(&action),
    };
    let offered = held.clone();
    assert!(!offered.should_skip_rebuild(&held));
    assert_eq!(comparisons.get(), 0);
}

struct CountedClone {
    seed: u32,
    clones: std::rc::Rc<std::cell::Cell<u32>>,
}

impl Clone for CountedClone {
    fn clone(&self) -> Self {
        self.clones.set(self.clones.get() + 1);
        Self {
            seed: self.seed,
            clones: std::rc::Rc::clone(&self.clones),
        }
    }
}

#[flui_macros::component]
fn SelectiveMountState(
    initial: CountedClone,
    unused_at_mount: CountedClone,
    #[state(initial.seed)] kept: u32,
) -> impl IntoView {
    let _ = (initial.seed, unused_at_mount.seed, kept);
    leaf()
}

/// Mounting a stateful `#[component]` clones only the parameters read by `#[state(..)]`
/// initializers, leaving build-only parameters untouched in `create_state`.
#[test]
fn a_stateful_component_clones_only_parameters_its_states_read_at_mount() {
    use flui_view::__runtime::{BuildOwner, ElementTree};

    let initial_clones = std::rc::Rc::new(std::cell::Cell::new(0));
    let unused_clones = std::rc::Rc::new(std::cell::Cell::new(0));
    let view = SelectiveMountState {
        initial: CountedClone {
            seed: 7,
            clones: std::rc::Rc::clone(&initial_clones),
        },
        unused_at_mount: CountedClone {
            seed: 9,
            clones: std::rc::Rc::clone(&unused_clones),
        },
    };
    let mut tree = ElementTree::new();
    let mut owner = BuildOwner::new();
    let root = tree.mount_root(&view.boxed(), &mut owner.element_owner_mut());
    owner.schedule_build_for(root, 0, flui_view::RebuildReason::InitialMount);
    owner.build_scope(&mut tree);
    // `initial` is cloned once in `create_state` and once in `build`; `unused_at_mount` is cloned
    // only in `build` (0 times in `create_state`).
    assert_eq!(initial_clones.get(), 2);
    assert_eq!(unused_clones.get(), 1);
}
