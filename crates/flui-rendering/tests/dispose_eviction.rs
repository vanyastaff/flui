//! Removal is the dispose site — dirty entries die WITH the subtree.
//!
//! A `Drop` impl has no `&PipelineOwner`, so it cannot evict
//! dirty-queue entries; `PipelineOwner::remove_render_object` is the
//! one place removal and owner-side disposal stay in lockstep.
//! Without it, every removal left stale queue entries for the next
//! phase to warn about — and any future retained state would have
//! dangled outright.

use flui_objects::RenderColoredBox;
use flui_rendering::layout::Mounted;
use flui_rendering::pipeline::PipelineOwner;
use flui_rendering::testing::{SceneHost, raw_tree};

use crate::common::BoxedRenderObject;

pub(crate) fn removing_a_subtree_evicts_its_dirty_entries() {
    use flui_foundation::geometry::Size;
    use flui_objects::{RenderPadding, RenderRepaintBoundary};
    use flui_rendering::constraints::BoxConstraints;

    let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
    let parent = owner.set_root_render_object(Box::new(Mounted::new(RenderPadding::all(1.0))));
    let child = owner
        .insert_child_render_object(
            parent,
            Box::new(Mounted::new(RenderRepaintBoundary)) as BoxedRenderObject,
        )
        .expect("child insert");
    owner.set_root_constraints(Some(BoxConstraints::tight(Size::new(10.0, 10.0))));
    SceneHost::new()
        .run_frame(&mut owner)
        .expect("the first frame");
    // The child is queued itself, so an eviction of the removed root's entries
    // alone would leave one behind.
    owner.mark_needs_layout(parent);
    owner.mark_needs_paint(child);
    assert_eq!(owner.queued_for_layout(), [parent]);
    assert_eq!(owner.queued_for_paint(), [child]);

    let removed = owner.remove_render_object(parent);
    assert_eq!(removed, 2, "parent + child must both be removed");
    assert!(
        !owner.has_dirty_nodes(),
        "every dirty entry of the removed subtree must be evicted — a \
         freed slot's queue entry would otherwise reach the next phase",
    );
    assert!(
        owner.root_id().is_none(),
        "removing the root clears root_id",
    );
    assert!(
        owner.render_tree().get(parent).is_none(),
        "stale parent id must not resolve (generation bumped)",
    );
}

#[derive(Clone, Debug)]
struct RetirementProbe {
    label: &'static str,
    fail: bool,
    log: std::rc::Rc<std::cell::RefCell<Vec<&'static str>>>,
}

impl Drop for RetirementProbe {
    fn drop(&mut self) {
        self.log.borrow_mut().push(self.label);
        if self.fail {
            std::panic::panic_any(self.label);
        }
    }
}

impl flui_foundation::inspect::Inspect for RetirementProbe {
    fn kind(&self) -> &'static str {
        "RetirementProbe"
    }

    fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
}
impl flui_rendering::traits::RenderBox for RetirementProbe {
    type Arity = flui_foundation::Leaf;
    type ParentData = flui_rendering::parent_data::BoxParentData;

    fn perform_layout(
        &mut self,
        _ctx: &mut flui_rendering::context::BoxLayoutContext<'_, Self::Arity, Self::ParentData>,
    ) -> flui_rendering::RenderResult<flui_foundation::geometry::Size> {
        Ok(flui_foundation::geometry::Size::new(10.0, 10.0))
    }
}
impl flui_rendering::parent_data::ParentData for RetirementProbe {}

fn retirement_child(mode: &str) {
    use flui_rendering::{pipeline::PipelineCell, storage::RenderTree};
    let log = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let mut tree = RenderTree::new();
    let vacant = (mode == "sparse").then(|| {
        raw_tree::insert_box(
            &mut tree,
            Box::new(RenderColoredBox::red(1.0, 1.0)) as BoxedRenderObject,
        )
    });
    for (object, data, index) in [("object-a", "data-a", 0), ("object-b", "data-b", 1)] {
        let object_fails = matches!(mode, "object" | "pipeline") && index == 0
            || mode == "second-object" && index == 1;
        let data_fails = mode == "data" && index == 0 || mode == "second-data" && index == 1;
        let id = raw_tree::insert_box(
            &mut tree,
            Box::new(RetirementProbe {
                label: object,
                fail: object_fails,
                log: log.clone(),
            }),
        );
        raw_tree::set_parent_data(
            &mut tree,
            id,
            Box::new(RetirementProbe {
                label: data,
                fail: data_fails,
                log: log.clone(),
            }),
        );
    }
    if let Some(vacant) = vacant {
        drop(raw_tree::remove_shallow(&mut tree, vacant).expect("remove initial slot"));
    }
    // A destructor that panics leaves the rest of the tree to drop during the
    // unwind, as std drops a `Vec` (ADR-0281): every value is destroyed.
    let all = vec!["object-a", "data-a", "object-b", "data-b"];
    let expected = match mode {
        "object" | "pipeline" => (Some("object-a"), all),
        "data" => (Some("data-a"), all),
        "second-object" => (Some("object-b"), all),
        "second-data" => (Some("data-b"), all),
        "healthy" | "shared" | "sparse" => (None, all),
        _ => panic!("unknown retirement mode {mode}"),
    };
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        if matches!(mode, "pipeline" | "shared") {
            let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
            drop(raw_tree::replace_tree(&mut owner, tree));
            let cell = PipelineCell::new(owner);
            if mode == "shared" {
                let alias = cell.clone();
                drop(cell);
                assert!(log.borrow().is_empty(), "alias keeps physical owner");
                assert_eq!(alias.with(|owner| owner.render_tree().len()), 2);
                drop(alias);
            } else {
                drop(cell);
            }
        } else {
            drop(tree);
        }
    }));
    match (outcome, expected.0) {
        (Ok(()), None) => {}
        (Err(payload), Some(text)) => {
            assert_eq!(
                payload.downcast_ref::<&'static str>(),
                Some(&text),
                "first failure remains authoritative"
            );
        }
        _ => panic!("unexpected retirement outcome for {mode}"),
    }
    assert_eq!(
        *log.borrow(),
        expected.1,
        "healthy order and untouched tail custody"
    );
    // A subsequent real owner still accepts nodes and computes layout.
    let mut next = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
    let root = next.insert(Box::new(RenderColoredBox::red(10.0, 10.0)) as BoxedRenderObject);
    next.set_root_id(Some(root));
    next.set_root_constraints(Some(flui_rendering::constraints::BoxConstraints::tight(
        flui_foundation::geometry::Size::new(10.0, 10.0),
    )));

    next.layout_pass().run_layout().expect("next owner layouts");
    assert_eq!(
        next.render_tree()
            .get(root)
            .expect("live root")
            .as_box()
            .expect("box root")
            .state()
            .geometry(),
        Some(flui_foundation::geometry::Size::new(10.0, 10.0))
    );
}

const RETIREMENT_CASE: &str = "FLUI_RENDER_TREE_RETIREMENT_CASE";

/// Child-process entry for one row of
/// [`render_tree_retirement_preserves_independent_envelopes`]; a no-op
/// unless the parent names the row.
#[test]
#[ignore = "runs only as a child of render_tree_retirement_preserves_independent_envelopes"]
fn render_tree_retirement_case() {
    if let Ok(mode) = std::env::var(RETIREMENT_CASE) {
        retirement_child(&mode);
        crate::common::isolated_case_passed();
    }
}

/// Each row runs in a bounded child process, so a panicking probe never
/// shares a process with another row. One failing destructor leaves the rest
/// to drop during the unwind, as std does (ADR-0281).
pub(crate) fn render_tree_retirement_preserves_independent_envelopes() {
    let failures: Vec<String> = [
        "healthy",
        "object",
        "data",
        "second-object",
        "second-data",
        "pipeline",
        "shared",
        "sparse",
    ]
    .into_iter()
    .filter_map(|mode| {
        crate::common::run_isolated(
            "dispose_eviction::render_tree_retirement_case",
            RETIREMENT_CASE,
            mode,
        )
        .err()
    })
    .collect();
    assert!(
        failures.is_empty(),
        "retirement children failed:\n{}",
        failures.join("\n")
    );
}

/// A leaf whose destructor panics with `label`, for the removal rows below.
fn panics_when_dropped(label: &'static str) -> BoxedRenderObject {
    Box::new(RetirementProbe {
        label,
        fail: true,
        log: std::rc::Rc::default(),
    })
}

/// A slot whose generation is exhausted leaves circulation: removing its last
/// id commits like any other removal, the id never resolves again, and no
/// later insert, `clear` included, hands the slot out under an id it could
/// alias.
pub(crate) fn an_exhausted_render_slot_retires_and_its_last_id_never_resolves_again() {
    use flui_rendering::storage::RenderTree;

    let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
    let first = owner.set_root_render_object(Box::new(RenderColoredBox::red(10.0, 10.0)));
    assert_eq!(owner.remove_render_object(first), 1);
    assert!(
        raw_tree::age_next_free_slot(&mut owner),
        "the removal freed a slot"
    );
    let last = owner.set_root_render_object(Box::new(RenderColoredBox::blue(10.0, 10.0)));
    assert_eq!(last.index(), first.index(), "the freed slot is taken again");

    let removal = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        owner.remove_render_object(last)
    }));
    assert!(
        matches!(removal, Ok(1)),
        "removing a slot's last generation commits like any removal"
    );
    assert_eq!(owner.root_id(), None, "the removed root is cleared");
    assert!(owner.render_tree().get(last).is_none());

    let next = owner.insert(Box::new(RenderColoredBox::red(10.0, 10.0)) as BoxedRenderObject);
    assert_ne!(
        next.index(),
        last.index(),
        "a retired slot is never handed out again"
    );
    assert!(
        owner.render_tree().get(last).is_none(),
        "the last id stays stale after the next insert"
    );
    assert_eq!(owner.remove_render_object(last), 0);

    let mut tree = RenderTree::new();
    let first = raw_tree::insert_box(&mut tree, Box::new(RenderColoredBox::red(1.0, 1.0)));
    drop(raw_tree::remove_shallow(&mut tree, first).expect("the first node is removed"));
    assert!(
        raw_tree::age_next_free_slot(&mut tree),
        "the removal freed a slot"
    );
    let last = raw_tree::insert_box(&mut tree, Box::new(RenderColoredBox::red(1.0, 1.0)));
    let removal = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        raw_tree::remove_shallow(&mut tree, last).is_some()
    }));
    assert!(matches!(removal, Ok(true)), "the last id is removed");
    let cleared =
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| raw_tree::clear(&mut tree)));
    assert!(
        cleared.is_ok(),
        "clear keeps a retired slot without panicking"
    );
    let again = raw_tree::insert_box(&mut tree, Box::new(RenderColoredBox::red(1.0, 1.0)));
    assert_ne!(again.index(), last.index(), "a retired slot survives clear");
}

/// `RenderTree::clear` commits before any destructor runs: when one panics,
/// the tree is already empty and no id minted before the clear resolves to a
/// node inserted after it.
pub(crate) fn a_clear_whose_destructor_panics_leaves_every_old_id_stale() {
    use flui_objects::RenderPadding;
    use flui_rendering::storage::RenderTree;

    let mut tree = RenderTree::new();
    let root = raw_tree::insert_box(&mut tree, Box::new(Mounted::new(RenderPadding::all(1.0))));
    let child =
        raw_tree::insert_box_child(&mut tree, root, panics_when_dropped("child destructor"))
            .expect("the child attaches");

    let payload =
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| raw_tree::clear(&mut tree)))
            .expect_err("the destructor's panic reaches the caller");
    assert_eq!(
        flui_foundation::panic::payload_text(payload.as_ref()),
        Some("child destructor")
    );
    flui_foundation::panic::discard_payload(payload);

    assert!(tree.is_empty(), "every node left the tree before the drop");
    let fresh = raw_tree::insert_box(&mut tree, Box::new(RenderColoredBox::red(1.0, 1.0)));
    assert_ne!(fresh, root, "a fresh node never takes an old id");
    assert_ne!(fresh, child, "a fresh node never takes an old id");
    assert!(tree.get(root).is_none(), "the old root id stays stale");
    assert!(tree.get(child).is_none(), "the old child id stays stale");
}

/// `remove_render_object` commits the tree and the owner before a removed
/// render object's destructor runs: when one panics, the whole subtree is
/// gone, the removed root is cleared and the surviving parent is invalidated.
pub(crate) fn a_destructor_that_panics_during_removal_still_commits_the_owner() {
    use flui_foundation::geometry::Size;
    use flui_objects::RenderPadding;
    use flui_rendering::constraints::BoxConstraints;

    let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
    let root = owner.set_root_render_object(Box::new(Mounted::new(RenderPadding::all(1.0))));
    let child = owner
        .insert_child_render_object(root, panics_when_dropped("child destructor"))
        .expect("the child attaches");
    let payload = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        owner.remove_render_object(root)
    }))
    .expect_err("the destructor's panic reaches the caller");
    assert_eq!(
        flui_foundation::panic::payload_text(payload.as_ref()),
        Some("child destructor")
    );
    flui_foundation::panic::discard_payload(payload);
    assert_eq!(owner.root_id(), None, "the removed root is cleared");
    assert!(
        owner.render_tree().get(root).is_none(),
        "the root left the tree with its child"
    );
    assert!(owner.render_tree().get(child).is_none());
    assert!(owner.render_tree().is_empty());

    let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
    let parent = owner.set_root_render_object(Box::new(Mounted::new(RenderPadding::all(1.0))));
    let child = owner
        .insert_child_render_object(parent, panics_when_dropped("child destructor"))
        .expect("the child attaches");
    owner.set_root_constraints(Some(BoxConstraints::tight(Size::new(40.0, 40.0))));
    let mut scene = SceneHost::new();
    let frame = scene.run_frame(&mut owner);
    frame.expect("the first frame runs");
    assert!(
        !owner.has_dirty_nodes(),
        "the first frame left nothing dirty"
    );

    let payload = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        owner.remove_render_object(child)
    }))
    .expect_err("the destructor's panic reaches the caller");
    flui_foundation::panic::discard_payload(payload);
    let parent_node = owner.render_tree().get(parent).expect("the parent stays");
    assert!(
        parent_node.children().is_empty(),
        "the child left its parent"
    );
    assert!(
        parent_node.needs_layout(),
        "the parent lays out again without its child"
    );
    assert!(
        owner.queued_for_layout().contains(&parent),
        "the parent's relayout is queued"
    );
}

/// One point of a removal at which code the owner does not own runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Hook {
    ParentData,
    Detach,
    Wake,
    Event,
    Destructor,
}

/// Which hooks of a removal ran, in order, and which of them panic.
#[derive(Debug)]
struct HookLog {
    failing: Vec<Hook>,
    ran: std::cell::RefCell<Vec<(Hook, &'static str)>>,
}

impl HookLog {
    fn run(&self, hook: Hook, node: &'static str) {
        self.ran.borrow_mut().push((hook, node));
        if self.failing.contains(&hook) {
            std::panic::panic_any(hook);
        }
    }
}

/// A box that lays its children out loose and reports its lifecycle hooks to
/// a [`HookLog`].
#[derive(Debug)]
struct HookedBox {
    name: &'static str,
    hooks: std::rc::Rc<HookLog>,
}

impl flui_foundation::inspect::Inspect for HookedBox {
    fn kind(&self) -> &'static str {
        "HookedBox"
    }

    fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
}

impl flui_rendering::traits::RenderBox for HookedBox {
    type Arity = flui_foundation::Variable;
    type ParentData = flui_rendering::parent_data::BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut flui_rendering::context::BoxLayoutContext<'_, Self::Arity, Self::ParentData>,
    ) -> flui_rendering::RenderResult<flui_foundation::geometry::Size> {
        let loose = ctx.constraints().loosen();
        for index in 0..ctx.child_count() {
            let _ = ctx.layout_child(index, loose)?;
        }
        Ok(ctx.constraints().biggest())
    }

    fn detach(&mut self) {
        self.hooks.run(Hook::Detach, self.name);
    }

    fn is_repaint_boundary(&self) -> bool {
        true
    }
}

impl Drop for HookedBox {
    fn drop(&mut self) {
        self.hooks.run(Hook::Destructor, self.name);
    }
}

#[derive(Clone, Debug)]
struct HookedParentData(std::rc::Rc<HookLog>);

impl flui_rendering::parent_data::ParentData for HookedParentData {
    fn detach(&mut self) {
        self.0.run(Hook::ParentData, "outer");
    }
}

/// A subscriber that panics at the event a removal reports itself with.
struct FailsOnEvent;

impl tracing::Subscriber for FailsOnEvent {
    fn enabled(&self, metadata: &tracing::Metadata<'_>) -> bool {
        metadata.target().ends_with("tree_edit")
    }
    fn max_level_hint(&self) -> Option<tracing::level_filters::LevelFilter> {
        Some(tracing::level_filters::LevelFilter::DEBUG)
    }
    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }
    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
    fn event(&self, _: &tracing::Event<'_>) {
        std::panic::panic_any(Hook::Event);
    }
    fn enter(&self, _: &tracing::span::Id) {}
    fn exit(&self, _: &tracing::span::Id) {}
}

/// A removal runs every hook it owes whichever of them panics, takes the whole
/// subtree out of the tree and the queues, marks the parent it left, and
/// raises the first of the panics once that is done.
#[test]
fn a_removal_finishes_past_every_hook_that_panics() {
    use flui_foundation::geometry::Size;
    use flui_rendering::constraints::BoxConstraints;
    use flui_rendering::pipeline::PipelineCell;

    let every = vec![
        Hook::ParentData,
        Hook::Detach,
        Hook::Wake,
        Hook::Event,
        Hook::Destructor,
    ];
    let mut rows: Vec<(Vec<Hook>, Hook)> = every.iter().map(|&hook| (vec![hook], hook)).collect();
    rows.push((vec![Hook::Detach, Hook::Wake], Hook::Detach));
    rows.push((every, Hook::ParentData));

    for (failing, first) in rows {
        for through_cell in [false, true] {
            let row = format!("{failing:?}, through a cell: {through_cell}");
            let hooks = std::rc::Rc::new(HookLog {
                failing: failing.clone(),
                ran: std::cell::RefCell::default(),
            });
            let hooked = |name| -> BoxedRenderObject {
                Box::new(HookedBox {
                    name,
                    hooks: std::rc::Rc::clone(&hooks),
                })
            };
            let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
            let root = owner.set_root_render_object(Box::new(Mounted::new(
                flui_objects::RenderPadding::all(1.0),
            )));
            let outer = owner
                .insert_child_render_object(root, hooked("outer"))
                .expect("a child of the root");
            let inner = owner
                .insert_child_render_object(outer, hooked("inner"))
                .expect("a child of the outer box");
            owner.set_root_constraints(Some(BoxConstraints::tight(Size::new(40.0, 40.0))));
            SceneHost::new()
                .run_frame(&mut owner)
                .expect("the frame before the removal");
            let installed = owner.update_parent_data(outer, |data| {
                data.set(Box::new(HookedParentData(std::rc::Rc::clone(&hooks))));
                flui_rendering::RenderUpdateImpact::NONE
            });
            assert!(installed.is_some(), "{row}: the outer box is live");
            owner.mark_needs_paint(inner);
            assert_eq!(owner.queued_for_paint(), [inner], "{row}");
            let wake_fails = failing.contains(&Hook::Wake);
            owner.set_on_need_visual_update(move || {
                if wake_fails {
                    std::panic::panic_any(Hook::Wake);
                }
            });

            let cell = PipelineCell::new(owner);
            let remove = || {
                if through_cell {
                    cell.remove_render_object(outer)
                } else {
                    cell.with_mut(|owner| owner.remove_render_object(outer))
                }
            };
            let removed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                if !failing.contains(&Hook::Event) {
                    return remove();
                }
                // A second dispatcher keeps the event's interest from being cached against
                // another thread's empty default.
                let _second = tracing::Dispatch::new(tracing::subscriber::NoSubscriber::default());
                tracing::subscriber::with_default(FailsOnEvent, || {
                    tracing::callsite::rebuild_interest_cache();
                    remove()
                })
            }));

            // Through a cell the destructors run when the nodes are freed, after the removal.
            let mut late = Vec::new();
            cell.free_retired(std::num::NonZeroUsize::MAX, &mut |_, panic| {
                late.push(panic.payload().downcast_ref::<Hook>().copied());
            });
            let raised = match removed {
                Ok(_) => late.first().copied().flatten(),
                Err(payload) => payload.downcast_ref::<Hook>().copied(),
            };
            assert_eq!(
                raised,
                Some(first),
                "{row}: the first panic is the one raised"
            );
            let destroyed = if through_cell {
                if failing.contains(&Hook::Destructor) {
                    assert_eq!(late, [Some(Hook::Destructor); 2], "{row}: each is told of");
                }
                ["outer", "inner"]
            } else {
                assert!(late.is_empty(), "{row}: the owner destroyed them itself");
                ["inner", "outer"]
            };
            assert_eq!(
                *hooks.ran.borrow(),
                [
                    (Hook::ParentData, "outer"),
                    (Hook::Detach, "outer"),
                    (Hook::Detach, "inner"),
                    (Hook::Destructor, destroyed[0]),
                    (Hook::Destructor, destroyed[1]),
                ],
                "{row}: every hook ran once"
            );
            cell.with_mut(|owner| {
                owner.set_on_need_visual_update(|| {});
                assert_eq!(owner.render_tree().len(), 1, "{row}: only the root is left");
                assert!(owner.render_tree().children(root).is_empty(), "{row}");
                assert_eq!(owner.queued_for_layout(), [root], "{row}");
                assert_eq!(
                    owner.queued_for_paint(),
                    [],
                    "{row}: no entry of a removed node"
                );
                SceneHost::new()
                    .run_frame(owner)
                    .unwrap_or_else(|error| panic!("{row}: the next frame runs: {error}"));
            });
        }
    }
}
