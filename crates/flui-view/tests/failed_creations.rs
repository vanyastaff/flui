//! What a render element leaves when its render object does not come to stand in the tree, or an
//! update of it fails: none of the targets the view registered in the interaction lane, however
//! often the element is built.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use flui_foundation::Leaf;
use flui_foundation::geometry::Size;
use flui_foundation::inspect::{Fields, Inspect};
use flui_foundation::panic::payload_text;
use flui_interaction::pointer::{InteractionLane, PointerTarget};
use flui_rendering::RenderUpdateImpact;
use flui_rendering::context::BoxLayoutContext;
use flui_rendering::layout::{Render, RenderConfig, Through};
use flui_rendering::parent_data::BoxParentData;
use flui_rendering::pipeline::LocalRenderInvalidationHandle;
use flui_rendering::protocol::BoxProtocol;
use flui_rendering::traits::RenderBox;
use flui_view::__runtime::LifecycleHook;
use flui_view::{ConfiguredView, ErrorView, RenderObjectContext, RenderView, View, ViewExt};

use crate::first_build::Trees;
use crate::panicking_subscriber::with_a_subscriber_that_fails_at;

/// Where the creation of a [`Listens`]' render object fails.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FailsIn {
    /// `create_render_object`, once it has registered its target.
    Create,
    /// The `attach` of the render object, which refuses its insertion.
    Attach,
    /// The wake of the host the insertion sends.
    Wake,
    /// That wake, and then a subscriber told of the created render object.
    WakeAndSubscriber,
    /// The subscriber alone: the render object stands in the tree, and the release hook of the view
    /// takes back what it registered.
    Subscriber,
    Nothing,
}

/// The render object of a [`Listens`], which holds the target the view registered.
#[derive(Debug)]
struct ListensBox {
    target: PointerTarget,
    attach_fails: bool,
}

impl Inspect for ListensBox {
    fn kind(&self) -> &'static str {
        "ListensBox"
    }

    fn inspect(&self, _: &mut Fields<'_>) {}
}

impl RenderBox for ListensBox {
    type Arity = Leaf;
    type ParentData = BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Leaf, BoxParentData>,
    ) -> flui_rendering::RenderResult<Size> {
        Ok(ctx.constraints().smallest())
    }

    fn attach(&mut self, _handle: LocalRenderInvalidationHandle) {
        assert!(!self.attach_fails, "the render object cannot attach");
    }
}

/// What a pointer handler holds: one of `handlers` while it lives.
struct Handler {
    handlers: Rc<Cell<usize>>,
}

impl Handler {
    fn new(handlers: &Rc<Cell<usize>>) -> Self {
        handlers.set(handlers.get() + 1);
        Self {
            handlers: Rc::clone(handlers),
        }
    }
}

impl Drop for Handler {
    fn drop(&mut self) {
        self.handlers.set(self.handlers.get() - 1);
    }
}

/// A view with a pointer handler.
#[derive(Clone)]
struct Listens {
    fails: Rc<Cell<FailsIn>>,
    /// How many handlers of the view the lane holds.
    handlers: Rc<Cell<usize>>,
    /// Whether the release hook met a target the lane does not know.
    target_was_gone: Rc<Cell<bool>>,
}

impl RenderView for Listens {
    type Protocol = BoxProtocol;
    type RenderObject = ListensBox;

    fn create_render_object(&self, ctx: &RenderObjectContext<'_>) -> ListensBox {
        let handler = Handler::new(&self.handlers);
        let target = ctx
            .register_pointer(move |_| {
                let _ = &handler;
            })
            .expect("the lane is entered");
        assert!(
            self.fails.get() != FailsIn::Create,
            "the render object cannot be created"
        );
        ListensBox {
            target,
            attach_fails: self.fails.get() == FailsIn::Attach,
        }
    }

    fn update_render_object(
        &self,
        _ctx: &RenderObjectContext<'_>,
        _render_object: &mut ListensBox,
    ) -> RenderUpdateImpact {
        RenderUpdateImpact::NONE
    }

    fn did_unmount_render_object(
        &self,
        ctx: &RenderObjectContext<'_>,
        render_object: &mut ListensBox,
    ) {
        let released = ctx.unregister_pointer(render_object.target.clone());
        self.target_was_gone
            .set(self.target_was_gone.get() || released.is_err());
    }
}

impl View for Listens {
    fn create_element(self: Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::render_variable(self)
    }
}

/// A creation that fails takes back every target it registered, whether the view fails, its render
/// object, the host or a subscriber told of it. All but the host's are failures of the view, whose
/// place the error view takes. The host's is not: its panic goes on, whatever panics after it, and the element waits for the
/// build that creates the render object.
#[test]
fn a_creation_that_fails_leaves_no_target() {
    for fails_in in [
        FailsIn::Create,
        FailsIn::Attach,
        FailsIn::Wake,
        FailsIn::WakeAndSubscriber,
        FailsIn::Subscriber,
    ] {
        let host_fails = matches!(fails_in, FailsIn::Wake | FailsIn::WakeAndSubscriber);
        let lane = InteractionLane::try_new().expect("a lane");
        let mut trees = Trees::new();
        trees
            .owner
            .set_interaction_dispatch_handle(lane.dispatch_handle());
        let wake_panics = Arc::new(AtomicBool::new(false));
        let listens = Listens {
            fails: Rc::new(Cell::new(fails_in)),
            handlers: Rc::default(),
            target_was_gone: Rc::default(),
        };

        lane.enter(|| {
            for build in 1..=2 {
                trees.declare(Vec::new());
                trees.build();
                // The host is woken by the first mark after a layout.
                trees.lay_out_for_a_host_that_fails(&wake_panics);
                trees.declare(vec![listens.clone().boxed()]);
                wake_panics.store(host_fails, Ordering::Relaxed);
                let told = Arc::new(AtomicBool::new(false));
                let told_of_it = {
                    let told = Arc::clone(&told);
                    move |message: &str| {
                        let of_it = message == "render element created its render object";
                        told.fetch_or(of_it, Ordering::Relaxed);
                        let fails = [FailsIn::WakeAndSubscriber, FailsIn::Subscriber];
                        of_it && fails.contains(&fails_in)
                    }
                };
                let mut built = Ok(());
                with_a_subscriber_that_fails_at(told_of_it, || {
                    built =
                        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| trees.build()));
                });
                wake_panics.store(false, Ordering::Relaxed);

                assert_eq!(
                    listens.handlers.get(),
                    0,
                    "build {build}, fails in {fails_in:?}"
                );
                let records = trees.owner.take_recovered_panics();
                let children = trees.children(trees.root);
                if host_fails {
                    assert!(told.load(Ordering::Relaxed), "the object was created");
                    let payload = built.expect_err("the panic of the host goes on");
                    assert_eq!(payload_text(payload.as_ref()), Some("the host cannot wake"));
                    assert!(records.is_empty(), "the view did not fail: {records:?}");
                    continue;
                }
                built.expect("the error view stands in for the view");
                let [record] = &records[..] else {
                    panic!("one failed view, one record: {records:?}");
                };
                assert_eq!(record.hook, LifecycleHook::Mount);
                let [child] = children[..] else {
                    panic!("one child: {children:?}");
                };
                let child = trees.tree.get(child).expect("the child is live");
                assert_eq!(
                    child.element().view_type_id(),
                    std::any::TypeId::of::<ErrorView>()
                );
            }

            listens.fails.set(FailsIn::Nothing);
            trees.declare(vec![listens.clone().boxed()]);
            trees.build();
            assert_eq!(listens.handlers.get(), 1, "after {fails_in:?}");
            trees.assert_render_children_follow_slots(trees.root);
            trees.declare(Vec::new());
            trees.build();
            assert_eq!(listens.handlers.get(), 0, "the view left");
            assert!(!listens.target_was_gone.get(), "{fails_in:?}");
        });
    }
}

/// The configuration of a [`Claims`]: the targets it registered, by the build that did.
#[derive(RenderConfig)]
struct ClaimsBox {
    #[affects(none)]
    targets: Vec<PointerTarget>,
}

impl Inspect for ClaimsBox {
    fn kind(&self) -> &'static str {
        "ClaimsBox"
    }

    fn inspect(&self, _: &mut Fields<'_>) {}
}

impl Render for ClaimsBox {
    type Children = Through;
}

/// A configured view that registers one more target at each build.
#[derive(Clone)]
struct Claims {
    fails: bool,
    handlers: Rc<Cell<usize>>,
}

impl ConfiguredView for Claims {
    type Protocol = BoxProtocol;
    type Render = ClaimsBox;

    fn configure(&self, ctx: &RenderObjectContext<'_>, shown: Option<&ClaimsBox>) -> ClaimsBox {
        let mut targets = shown.map_or_else(Vec::new, |shown| shown.targets.clone());
        let handler = Handler::new(&self.handlers);
        targets.push(
            ctx.register_pointer(move |_| {
                let _ = &handler;
            })
            .expect("the lane is entered"),
        );
        assert!(!self.fails, "the view cannot be configured");
        ClaimsBox { targets }
    }

    fn unmounted(&self, ctx: &RenderObjectContext<'_>, last: &ClaimsBox) {
        for target in &last.targets {
            ctx.unregister_pointer(target.clone())
                .expect("the lane knows what the last configuration holds");
        }
    }
}

impl View for Claims {
    fn create_element(self: Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::render_variable(self)
    }
}

/// A configured view releases the targets of its last configuration when it leaves, and an update
/// that fails takes back what it registered, which no configuration holds.
#[test]
fn a_configured_view_leaves_no_target_whether_its_update_fails_or_not() {
    for fails in [false, true] {
        let lane = InteractionLane::try_new().expect("a lane");
        let mut trees = Trees::new();
        trees
            .owner
            .set_interaction_dispatch_handle(lane.dispatch_handle());
        let mut claims = Claims {
            fails: false,
            handlers: Rc::default(),
        };
        lane.enter(|| {
            trees.declare(vec![claims.clone().boxed()]);
            trees.build();
            assert_eq!(claims.handlers.get(), 1, "the first build");
            claims.fails = fails;
            trees.declare(vec![claims.clone().boxed()]);
            trees.build();
            let records = trees.owner.take_recovered_panics();
            assert_eq!(records.len(), usize::from(fails), "{records:?}");
            assert_eq!(
                claims.handlers.get(),
                if fails { 0 } else { 2 },
                "the update, fails: {fails}"
            );
            trees.declare(Vec::new());
            trees.build();
            assert_eq!(claims.handlers.get(), 0, "the view left, fails: {fails}");
            let records = trees.owner.take_recovered_panics();
            assert!(records.is_empty(), "every target was known: {records:?}");
        });
    }
}
