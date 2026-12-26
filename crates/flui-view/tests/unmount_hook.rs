//! `LifecycleContext::on_unmount`: hooks run once, right after `dispose`, in
//! registration order, each contained, at every unmount and never at a move.

use std::cell::RefCell;
use std::rc::Rc;

use flui_foundation::observe::{ElementUnmounted, TreeObserver};
use flui_objects::RenderSizedBox;
use flui_rendering::protocol::BoxProtocol;
use flui_testing::widgets::{lay_out, tight};
use flui_view::__runtime::{BuildOwner, ElementTree, LifecycleHook};
use flui_view::{
    BuildContext, IntoView, LifecycleContext, Provided, ProvidedValue, RenderView, StatefulView,
    StatelessView, UnmountHook, View, ViewExt, ViewState,
};

type Log = Rc<RefCell<Vec<&'static str>>>;

#[derive(Clone)]
struct Leaf;

impl RenderView for Leaf {
    type Protocol = BoxProtocol;
    type RenderObject = RenderSizedBox;

    fn create_render_object(
        &self,
        _ctx: &flui_view::RenderObjectContext<'_>,
    ) -> Self::RenderObject {
        RenderSizedBox::shrink()
    }

    fn update_render_object(
        &self,
        _ctx: &flui_view::RenderObjectContext<'_>,
        _render_object: &mut Self::RenderObject,
    ) -> flui_rendering::RenderUpdateImpact {
        flui_rendering::RenderUpdateImpact::NONE
    }
}

impl View for Leaf {
    fn create_element(self: std::rc::Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::render_variable(self)
    }
}

/// What the hooked state registers in `init_state`.
#[derive(Clone, Copy)]
enum Hooks {
    /// Two hooks, kept.
    Two,
    /// Two hooks, the first of which panics.
    FirstPanics,
    /// One hook whose token is dropped at once, one forgotten.
    DroppedAndForgotten,
    /// Two hooks, the first of which drops the second's token.
    FirstDropsSecond,
}

#[derive(Clone)]
struct Hooked {
    log: Log,
    hooks: Hooks,
}

struct HookedState {
    log: Log,
    hooks: Hooks,
    /// The tokens of the hooks it keeps.
    kept: Vec<UnmountHook>,
}

impl StatefulView for Hooked {
    type State = HookedState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        HookedState {
            log: Rc::clone(&self.log),
            hooks: self.hooks,
            kept: Vec::new(),
        }
    }
}

fn logging(log: &Log, entry: &'static str) -> Box<dyn FnOnce()> {
    let log = Rc::clone(log);
    Box::new(move || log.borrow_mut().push(entry))
}

impl ViewState<Hooked> for HookedState {
    fn init_state(&mut self, ctx: &dyn LifecycleContext) {
        match self.hooks {
            Hooks::Two => {
                self.kept = vec![
                    ctx.on_unmount(logging(&self.log, "first")),
                    ctx.on_unmount(logging(&self.log, "second")),
                ];
            }
            Hooks::FirstPanics => {
                let log = Rc::clone(&self.log);
                self.kept = vec![
                    ctx.on_unmount(Box::new(move || {
                        log.borrow_mut().push("first");
                        panic!("unmount hook failure");
                    })),
                    ctx.on_unmount(logging(&self.log, "second")),
                ];
            }
            Hooks::DroppedAndForgotten => {
                drop(ctx.on_unmount(logging(&self.log, "dropped")));
                ctx.on_unmount(logging(&self.log, "forgotten")).forget();
            }
            Hooks::FirstDropsSecond => {
                let second = Rc::new(RefCell::new(None::<UnmountHook>));
                let log = Rc::clone(&self.log);
                let slot = Rc::clone(&second);
                ctx.on_unmount(Box::new(move || {
                    log.borrow_mut().push("first");
                    drop(slot.borrow_mut().take());
                }))
                .forget();
                *second.borrow_mut() = Some(ctx.on_unmount(logging(&self.log, "second")));
            }
        }
    }

    fn build(&self, _view: &Hooked, _ctx: &dyn BuildContext) -> impl IntoView {
        Leaf.boxed()
    }

    fn dispose(&mut self) {
        self.log.borrow_mut().push("dispose");
    }
}

impl Drop for HookedState {
    fn drop(&mut self) {
        self.log.borrow_mut().push("state");
    }
}

impl View for Hooked {
    fn create_element(self: std::rc::Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::stateful(self)
    }
}

/// Mount `hooks` as a root and run its `init_state`.
fn mounted(hooks: Hooks) -> (ElementTree, BuildOwner, flui_foundation::ElementId, Log) {
    let log = Log::default();
    let view = Hooked {
        log: Rc::clone(&log),
        hooks,
    };
    let mut tree = ElementTree::new();
    let mut owner = BuildOwner::new();
    let root = tree.mount_root(&view.boxed(), &mut owner.element_owner_mut());
    owner.schedule_build_for(root, 0, flui_view::RebuildReason::InitialMount);
    owner.build_scope(&mut tree);
    (tree, owner, root, log)
}

#[test]
fn hooks_run_once_after_dispose_in_registration_order() {
    let (mut tree, mut owner, root, log) = mounted(Hooks::Two);
    assert!(log.borrow().is_empty(), "nothing runs while mounted");
    let _removed = tree.remove(root, &mut owner.element_owner_mut());
    assert_eq!(*log.borrow(), ["dispose", "first", "second", "state"]);
    assert!(owner.take_recovered_panics().is_empty());
}

#[test]
fn a_panicking_hook_leaves_the_next_one_running_and_is_the_dispose_failure() {
    let (mut tree, mut owner, root, log) = mounted(Hooks::FirstPanics);
    let _removed = tree.remove(root, &mut owner.element_owner_mut());
    assert_eq!(
        *log.borrow(),
        ["dispose", "first", "second", "state"],
        "the second hook runs although the first panicked"
    );
    let recovered = owner.take_recovered_panics();
    assert_eq!(recovered.len(), 1, "one failure is recorded: {recovered:?}");
    assert_eq!(recovered[0].element(), Some(root));
    assert_eq!(recovered[0].hook, LifecycleHook::Dispose);
    assert_eq!(
        recovered[0].payload_text.as_deref(),
        Some("unmount hook failure")
    );
}

#[test]
fn a_dropped_token_unregisters_and_a_forgotten_one_runs() {
    let (mut tree, mut owner, root, log) = mounted(Hooks::DroppedAndForgotten);
    let _removed = tree.remove(root, &mut owner.element_owner_mut());
    assert_eq!(*log.borrow(), ["dispose", "forgotten", "state"]);
}

#[test]
fn a_token_dropped_by_an_earlier_hook_keeps_its_hook_from_running() {
    let (mut tree, mut owner, root, log) = mounted(Hooks::FirstDropsSecond);
    let _removed = tree.remove(root, &mut owner.element_owner_mut());
    assert_eq!(
        *log.borrow(),
        ["dispose", "first", "state"],
        "the second hook was unregistered before its turn"
    );
}

#[test]
fn a_move_is_not_an_unmount() {
    let (mut tree, mut owner, root, log) = mounted(Hooks::Two);
    tree.deactivate(root, &mut owner.element_owner_mut());
    tree.activate(root, &mut owner.element_owner_mut());
    assert!(
        log.borrow().is_empty(),
        "deactivating and reactivating runs no hook"
    );
    let _removed = tree.remove(root, &mut owner.element_owner_mut());
    assert_eq!(*log.borrow(), ["dispose", "first", "second", "state"]);
}

#[test]
fn a_tree_torn_down_runs_its_hooks() {
    let log = Log::default();
    let laid = lay_out(
        Hooked {
            log: Rc::clone(&log),
            hooks: Hooks::Two,
        },
        tight(10.0, 10.0),
    );
    assert!(log.borrow().is_empty());
    drop(laid);
    assert_eq!(*log.borrow(), ["dispose", "first", "second", "state"]);
}

/// Tells the log of each removal.
struct Told(Log);

impl TreeObserver for Told {
    fn element_unmounted(&self, _event: &ElementUnmounted) {
        self.0.borrow_mut().push("unmounted");
    }
}

/// Pushes its entry when it drops.
struct Dropped(Log, &'static str);

impl Drop for Dropped {
    fn drop(&mut self) {
        self.0.borrow_mut().push(self.1);
    }
}

impl ProvidedValue for Dropped {
    fn update_should_notify(&self, _old: &Self) -> bool {
        false
    }
}

/// A view that provides a value.
#[derive(Clone, StatelessView)]
struct Provider {
    log: Log,
    _held: Rc<Dropped>,
}

impl StatelessView for Provider {
    fn provide(&self, _ctx: &dyn BuildContext, values: &mut Provided<'_>) {
        values.value(Dropped(Rc::clone(&self.log), "provided"));
    }

    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        Leaf.boxed()
    }
}

/// What a state releases through its `Drop` goes with the removal, once the element has left the
/// tree and its hooks have run, and so does a value that the element provided. The view goes with
/// the element.
#[test]
fn a_state_and_a_provided_value_drop_with_the_removal_and_the_view_after_it() {
    let (mut tree, mut owner, root, log) = mounted(Hooks::Two);
    owner.set_tree_observer(Rc::new(Told(Rc::clone(&log))));
    let removed = tree.remove(root, &mut owner.element_owner_mut());
    assert!(removed.is_some());
    let entries = ["dispose", "first", "second", "unmounted", "state"];
    assert_eq!(*log.borrow(), entries);

    let log = Log::default();
    let view = Provider {
        log: Rc::clone(&log),
        _held: Rc::new(Dropped(Rc::clone(&log), "view")),
    };
    let mut tree = ElementTree::new();
    let mut owner = BuildOwner::new();
    let root = tree.mount_root(&view.boxed(), &mut owner.element_owner_mut());
    owner.schedule_build_for(root, 0, flui_view::RebuildReason::InitialMount);
    owner.build_scope(&mut tree);
    let removed = tree.remove(root, &mut owner.element_owner_mut());
    assert_eq!(*log.borrow(), ["provided"]);
    drop(removed);
    assert_eq!(*log.borrow(), ["provided", "view"]);
}
