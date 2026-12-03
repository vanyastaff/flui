//! A derived view that is `PartialEq` skips the rebuild of an equal view (ADR-0412); one
//! that is not takes every view it is offered.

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

#[derive(Clone, StatelessView)]
struct Opaque {
    label: &'static str,
}

impl StatelessView for Opaque {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        ErrorView::new(self.label)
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

/// A view over a parameter with no such bound: its `PartialEq` holds for some `T` only, and
/// the derive's impl, written for every `T`, cannot name it.
#[derive(Clone, PartialEq, StatelessView)]
struct Unbounded<T: Clone + 'static> {
    value: T,
}

impl<T: Clone + 'static> StatelessView for Unbounded<T> {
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

#[test]
fn a_derived_view_skips_an_equal_rebuild_only_where_its_type_is_partial_eq() {
    let a = Compared { label: "a" };
    assert!(a.should_skip_rebuild(&Compared { label: "a" }));
    assert!(!a.should_skip_rebuild(&Compared { label: "b" }));

    let opaque = Opaque { label: "a" };
    assert!(
        !opaque.should_skip_rebuild(&Opaque { label: "a" }),
        "nothing compares a view without `PartialEq`"
    );

    assert!(Bounded { value: 1_u8 }.should_skip_rebuild(&Bounded { value: 1_u8 }));
    assert!(!Bounded { value: 1_u8 }.should_skip_rebuild(&Bounded { value: 2_u8 }));
    assert!(
        !Unbounded { value: 1_u8 }.should_skip_rebuild(&Unbounded { value: 1_u8 }),
        "a view whose bounds do not make it `PartialEq` is taken each time"
    );

    let counter = Counter { start: 1 };
    assert!(counter.should_skip_rebuild(&Counter { start: 1 }));
    assert!(!counter.should_skip_rebuild(&Counter { start: 2 }));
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
