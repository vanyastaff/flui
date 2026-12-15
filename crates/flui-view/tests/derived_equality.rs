//! A derived view compares itself with the view its element holds: by its `PartialEq` where it
//! has one (ADR-0412), and else field by field, through each field's `ViewValue` (ADR-0448). A
//! field that differs decides; else a field nothing can compare leaves the view uncompared, named
//! by that field, and the view takes every view it is offered (ADR-0454).

use std::cell::RefCell;
use std::rc::Rc;

use flui_view::ErrorView;
use flui_view::ViewComparison::{Differs, Same, Uncompared};
use flui_view::prelude::*;

fn leaf() -> ErrorView {
    ErrorView::new("a compared view's subtree")
}

/// A constant named as the field of the derive's answer: the expansion binds no such name, so
/// the views of this file compare as written. A pattern binding it, at any span, would read it
/// as a constant pattern, and the expansion would not compile.
#[expect(
    non_upper_case_globals,
    reason = "named as the derive's field, which its expansion must not capture"
)]
const field: &str = "a constant of the caller's";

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
    assert_eq!(a.compare(&Compared { label: "a" }), Same);
    assert_eq!(a.compare(&Compared { label: "b" }), Differs);

    assert_eq!(
        Bounded { value: 1_u8 }.compare(&Bounded { value: 1_u8 }),
        Same
    );
    assert_eq!(
        Bounded { value: 1_u8 }.compare(&Bounded { value: 2_u8 }),
        Differs
    );
    assert_eq!(
        Unbounded { value: 1_u8 }.compare(&Unbounded { value: 1_u8 }),
        Uncompared {
            field: Some("value")
        },
        "a view whose bounds make neither it nor its field comparable is taken each time"
    );
    assert_eq!(
        Valued { value: 1_u8 }.compare(&Valued { value: 1_u8 }),
        Same
    );
    assert_eq!(
        Valued { value: 1_u8 }.compare(&Valued { value: 2_u8 }),
        Differs
    );

    let counter = Counter { start: 1 };
    assert_eq!(counter.compare(&Counter { start: 1 }), Same);
    assert_eq!(counter.compare(&Counter { start: 2 }), Differs);
}

/// Each row: a view whose type states no comparison, the same view built again from equal
/// values, and what the comparison decides.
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
    assert_eq!(
        fielded("a", 1, &shared).compare(&held),
        Same,
        "a str, a u32, a Vec of String, one Rc handed on and a derived ViewValue"
    );
    assert_eq!(fielded("b", 1, &shared).compare(&held), Differs);
    assert_eq!(fielded("a", 2, &shared).compare(&held), Differs);
    assert_eq!(
        fielded("a", 1, &Rc::from([1, 2])).compare(&held),
        Differs,
        "an Rc compares by pointer: another allocation of equal values is another value"
    );
    let mut moved = fielded("a", 1, &shared);
    moved.point = Point { x: 2.0 };
    assert_eq!(moved.compare(&held), Differs);
    let mut grown = fielded("a", 1, &shared);
    grown.rows.push(String::from("c"));
    assert_eq!(grown.compare(&held), Differs);

    let orders = |customer: &str, filter| Orders {
        orders: vec![Order {
            number: 1,
            customer: customer.to_owned(),
        }],
        filter,
    };
    let named = |name: &str| Filter::Named {
        name: name.to_owned(),
    };
    let held = orders("Ada", named("x"));
    assert_eq!(
        orders("Ada", named("x")).compare(&held),
        Same,
        "a Vec of a record and an enum, both deriving ViewValue"
    );
    assert_eq!(orders("Grace", named("x")).compare(&held), Differs);
    assert_eq!(orders("Ada", named("y")).compare(&held), Differs);
    assert_eq!(orders("Ada", Filter::Status(1)).compare(&held), Differs);
    assert_eq!(
        orders("Ada", Filter::All).compare(&orders("Ada", Filter::All)),
        Same
    );
    assert_eq!(
        orders("Ada", Filter::Status(2)).compare(&orders("Ada", Filter::Status(2))),
        Same
    );

    assert_eq!(Tally { start: 1 }.compare(&Tally { start: 1 }), Same);
    assert_eq!(Tally { start: 1 }.compare(&Tally { start: 2 }), Differs);
    assert_eq!(Unit.compare(&Unit), Same, "a view with no fields");
}

/// A view whose field nothing can compare comes before one that compares, under a raw name.
#[derive(Clone, StatelessView)]
struct CallbackFirst {
    r#type: Rc<dyn Fn()>,
    label: &'static str,
}

impl StatelessView for CallbackFirst {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        leaf()
    }
}

/// A tuple view whose second field nothing can compare.
#[derive(Clone, StatelessView)]
struct Tupled(u8, Rc<dyn Fn()>);

impl StatelessView for Tupled {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        leaf()
    }
}

#[test]
fn a_field_nothing_can_compare_takes_the_rebuild() {
    let on_tap: Rc<dyn Fn()> = Rc::new(|| {});
    let with_callback = WithCallback {
        label: "a",
        on_tap: Rc::clone(&on_tap),
    };
    assert_eq!(
        with_callback.compare(&with_callback.clone()),
        Uncompared {
            field: Some("on_tap")
        },
        "a closure, even the same one"
    );
    let relabelled = WithCallback {
        label: "b",
        on_tap: Rc::clone(&on_tap),
    };
    assert_eq!(
        relabelled.compare(&with_callback),
        Differs,
        "a field that differs decides over one nothing compares after it"
    );
    let first = CallbackFirst {
        r#type: Rc::clone(&on_tap),
        label: "a",
    };
    assert_eq!(
        first.compare(&first.clone()),
        Uncompared {
            field: Some("type")
        },
        "a raw field name without its `r#`"
    );
    assert_eq!(
        CallbackFirst {
            r#type: Rc::clone(&on_tap),
            label: "b",
        }
        .compare(&first),
        Differs,
        "a field that differs after one nothing compares still decides"
    );
    let tupled = Tupled(1, Rc::clone(&on_tap));
    assert_eq!(
        tupled.compare(&tupled.clone()),
        Uncompared { field: Some("1") },
        "a tuple view's field is named by its index"
    );
    assert_eq!(Tupled(2, on_tap).compare(&tupled), Differs);

    let cell = WithCell {
        items: Rc::default(),
    };
    let offered = cell.clone();
    offered.items.borrow_mut().push(1);
    assert_eq!(
        offered.compare(&cell),
        Uncompared {
            field: Some("items")
        },
        "a shared cell, written between the two views"
    );
    assert_eq!(
        Choice::One.compare(&Choice::One),
        Uncompared { field: None },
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
    assert_eq!(offered.compare(&shared), Uncompared { field: None });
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

/// A layout builder handed on is the same view; a new closure is one nothing can compare, named
/// by its field, so its rebuild is counted.
#[test]
fn a_layout_builder_compares_its_builder_by_identity() {
    let builder = flui_view::element::LayoutBuilder::new(|_ctx, _constraints| leaf());
    assert_eq!(builder.compare(&builder.clone()), Same);
    let another = flui_view::element::LayoutBuilder::new(|_ctx, _constraints| leaf());
    assert_eq!(
        another.compare(&builder),
        Uncompared {
            field: Some("builder")
        }
    );
}

/// As for a layout builder: the same sliver builder handed on is the same view, and a new
/// closure is one nothing can compare.
#[test]
fn a_sliver_layout_builder_compares_its_builder_by_identity() {
    let builder = flui_view::element::SliverLayoutBuilder::new(|_ctx, _dimensions| leaf());
    assert_eq!(builder.compare(&builder.clone()), Same);
    let another = flui_view::element::SliverLayoutBuilder::new(|_ctx, _dimensions| leaf());
    assert_eq!(
        another.compare(&builder),
        Uncompared {
            field: Some("builder")
        }
    );
    assert_eq!(field, "a constant of the caller's");
}
