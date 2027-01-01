//! Removing a subtree takes each live node of it once, drops children before their parent, and
//! forgets the owner's records of exactly those nodes, whatever shape the child lists have.

use std::cell::RefCell;
use std::rc::Rc;

use flui_foundation::RenderId;
use flui_foundation::memory::MemoryPressureLevel;
use flui_rendering::pipeline::{PipelineCell, PipelineOwner};
use flui_rendering::storage::RenderTree;
use flui_rendering::testing::raw_tree::{self, RawTree};

use crate::common::BoxedRenderObject;

/// The child lists a removal walks, beside the well-formed tree `root → [a → [a1], b]`.
#[derive(Clone, Copy, Debug)]
enum Shape {
    Whole,
    /// `a1` also lists `root`.
    Cycle,
    /// `root` lists `b` twice.
    DuplicateChild,
    /// `a` still lists a child already removed.
    StaleChild,
}

const SHAPES: [Shape; 4] = [
    Shape::Whole,
    Shape::Cycle,
    Shape::DuplicateChild,
    Shape::StaleChild,
];

type DropLog = Rc<RefCell<Vec<&'static str>>>;

/// Records its label when dropped.
#[derive(Debug)]
struct Dropped {
    label: &'static str,
    log: DropLog,
}

impl Drop for Dropped {
    fn drop(&mut self) {
        self.log.borrow_mut().push(self.label);
        assert!(self.label != "panicking row", "the row's destructor panics");
    }
}

impl flui_foundation::inspect::Inspect for Dropped {
    fn kind(&self) -> &'static str {
        "Dropped"
    }

    fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
}

impl flui_rendering::traits::RenderBox for Dropped {
    type Arity = flui_foundation::Variable;
    type ParentData = flui_rendering::parent_data::BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut flui_rendering::context::BoxLayoutContext<'_, Self::Arity, Self::ParentData>,
    ) -> flui_rendering::RenderResult<flui_foundation::geometry::Size> {
        Ok(ctx.constraints().biggest())
    }
}

fn object(label: &'static str, log: &DropLog) -> BoxedRenderObject {
    Box::new(Dropped {
        label,
        log: Rc::clone(log),
    })
}

/// Where [`build`] inserts: a bare tree, or an owner that marks the parent of each node it inserts.
trait Holds: RawTree {
    fn add(&mut self, parent: Option<RenderId>, object: BoxedRenderObject) -> RenderId;
}

impl Holds for RenderTree {
    fn add(&mut self, parent: Option<RenderId>, object: BoxedRenderObject) -> RenderId {
        match parent {
            Some(parent) => raw_tree::insert_box_child(self, parent, object).expect("live parent"),
            None => raw_tree::insert_box(self, object),
        }
    }
}

impl Holds for PipelineOwner {
    fn add(&mut self, parent: Option<RenderId>, object: BoxedRenderObject) -> RenderId {
        match parent {
            Some(parent) => self
                .insert_child_render_object(parent, object)
                .expect("live parent"),
            None => self.insert(object),
        }
    }
}

/// Builds `root → [a → [a1], b]` under `parent` (or as a root), then bends its lists as `shape`
/// says. Returns `root`.
fn build(host: &mut impl Holds, parent: Option<RenderId>, shape: Shape, log: &DropLog) -> RenderId {
    let root = host.add(parent, object("root", log));
    let a = host.add(Some(root), object("a", log));
    let a1 = host.add(Some(a), object("a1", log));
    let b = host.add(Some(root), object("b", log));
    match shape {
        Shape::Whole => {}
        Shape::Cycle => raw_tree::append_unlinked_child(host, a1, root),
        Shape::DuplicateChild => raw_tree::append_unlinked_child(host, root, b),
        Shape::StaleChild => {
            let gone =
                raw_tree::insert_box_child(host, a, object("gone", log)).expect("live parent");
            assert_eq!(raw_tree::remove_subtree(host, gone), 1);
            assert_eq!(*log.borrow(), ["gone"]);
            log.borrow_mut().clear();
            raw_tree::append_unlinked_child(host, a, gone);
        }
    }
    root
}

/// The ids in pre-order, children in their stored order.
fn walk_order(tree: &RenderTree, root: RenderId) -> Vec<RenderId> {
    let a = tree.children(root)[0];
    vec![root, a, tree.children(a)[0], tree.children(root)[1]]
}

/// Removing a bare tree's subtree (`raw_tree::remove_subtree`, `RenderTree::remove_recursive`)
/// lists each live node once in pre-order and drops them in reverse.
#[test]
fn a_subtree_leaves_the_tree_once_children_first() {
    for shape in SHAPES {
        let log = DropLog::default();
        let mut tree = RenderTree::new();
        let root = build(&mut tree, None, shape, &log);

        assert_eq!(
            tree.collect_subtree_ids(root),
            walk_order(&tree, root),
            "{shape:?}: each live id once, in pre-order",
        );
        assert_eq!(
            raw_tree::remove_subtree(&mut tree, root),
            4,
            "{shape:?}: every live node"
        );
        assert_eq!(
            *log.borrow(),
            ["b", "a1", "a", "root"],
            "{shape:?}: children drop before their parent",
        );
        assert!(tree.is_empty(), "{shape:?}: nothing left in the tree");
    }
}

/// `PipelineOwner::remove_render_object` drops the same nodes in the same order and forgets the
/// dirty records of exactly them: a sibling outside the subtree keeps its own. Semantics is the
/// phase whose mark queues the marked node itself, so each node of the subtree is queued.
#[test]
fn removing_a_subtree_forgets_the_records_of_exactly_its_nodes() {
    let owner_of_a_queued_child = |log: &DropLog| {
        let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
        owner.set_semantics_enabled(true);
        let top = owner.insert(object("top", log));
        let kept = owner
            .insert_child_render_object(top, object("kept", log))
            .expect("live parent");
        owner.set_root_id(Some(top));
        owner.mark_needs_semantics(kept);
        (owner, top, kept)
    };
    let reference = owner_of_a_queued_child(&DropLog::default())
        .0
        .dirty_node_count();

    for shape in SHAPES {
        let log = DropLog::default();
        let (mut owner, top, kept) = owner_of_a_queued_child(&log);
        let root = build(&mut owner, Some(top), shape, &log);
        for id in owner.render_tree().collect_subtree_ids(root) {
            owner.mark_needs_semantics(id);
        }
        assert_eq!(
            owner.dirty_node_count(),
            reference + 4,
            "{shape:?}: each node of the subtree is queued"
        );

        assert_eq!(owner.remove_render_object(root), 4, "{shape:?}");
        assert_eq!(
            *log.borrow(),
            ["b", "a1", "a", "root"],
            "{shape:?}: children drop before their parent",
        );
        assert_eq!(
            owner.dirty_node_count(),
            reference,
            "{shape:?}: the subtree's records are gone and the sibling's remain",
        );
        assert!(owner.render_tree().contains(kept), "{shape:?}");
        assert_eq!(owner.render_tree().children(top), [kept], "{shape:?}");
    }
}

/// A parent of `count` children labelled `row`, under a cell; returns the cell, the parent and
/// its children in order.
fn parent_of_rows(count: usize, log: &DropLog) -> (PipelineCell, RenderId, Vec<RenderId>) {
    let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
    let top = owner.insert(object("top", log));
    owner.set_root_id(Some(top));
    let rows = (0..count)
        .map(|_| {
            owner
                .insert_child_render_object(top, object("row", log))
                .expect("live parent")
        })
        .collect::<Vec<RenderId>>();
    (PipelineCell::new(owner), top, rows)
}

/// A removal batch removes each subtree at once and leaves its parent's list alone until it
/// ends: no removal scans or shifts the list. Its end compacts the list in one pass, keeping the
/// other children in their order, and marks the parent: the odd half of 3000 rows, one of them,
/// removed last, with a child of its own removed before it, as a filtering list unmounts them.
/// That child's removal writes its own parent's list at once: the batch is for `top`.
#[test]
fn a_removal_batch_compacts_the_parent_once_and_keeps_the_order_of_the_rest() {
    const ROWS: usize = 3_000;
    let log = DropLog::default();
    let (cell, top, rows) = parent_of_rows(ROWS, &log);
    let nested = cell.with_mut(|owner| {
        owner
            .insert_child_render_object(rows[1], object("nested", &log))
            .expect("live parent")
    });
    let kept = rows.iter().copied().step_by(2).collect::<Vec<RenderId>>();
    let dropped = rows
        .iter()
        .copied()
        .skip(1)
        .step_by(2)
        .collect::<Vec<RenderId>>();
    cell.with_mut(|owner| owner.layout_pass().run_layout().expect("layout"));
    let clean = cell.with(PipelineOwner::dirty_node_count);

    cell.with_batched_removals(top, || {
        for &id in dropped.iter().filter(|&&id| id != rows[1]) {
            cell.with_mut(|owner| assert_eq!(owner.remove_render_object(id), 1));
        }
        cell.with(|owner| {
            let tree = owner.render_tree();
            assert!(
                dropped.iter().skip(1).all(|&id| !tree.contains(id)),
                "removed at once"
            );
            assert_eq!(
                tree.children(top),
                rows,
                "the list is left to the batch's end"
            );
            assert_eq!(
                owner.dirty_node_count(),
                clean,
                "and so is the parent's mark"
            );
        });
        // A row's own child goes first, as its element unmounts before the row.
        cell.with_mut(|owner| assert_eq!(owner.remove_render_object(nested), 1));
        cell.with(|owner| {
            assert!(
                owner.render_tree().children(rows[1]).is_empty(),
                "a list under another parent is written at once"
            );
        });
        cell.with_mut(|owner| assert_eq!(owner.remove_render_object(rows[1]), 1));
        cell.with(|owner| {
            assert!(!owner.render_tree().contains(rows[1]));
            assert_eq!(owner.render_tree().children(top), rows);
        });
        assert_eq!(
            log.borrow().len(),
            dropped.len() + 1,
            "each node dropped at its removal"
        );
    });

    cell.with(|owner| {
        let tree = owner.render_tree();
        assert_eq!(
            tree.children(top),
            kept,
            "the rows that stay, in their order"
        );
        assert_eq!(tree.len(), 1 + kept.len());
        assert!(
            owner.dirty_node_count() > clean,
            "the parent that lost children is marked"
        );
    });
}

/// A batch inside a batch closes nothing: one for the same parent leaves the list to the
/// outermost, and one for another parent runs unbatched, its removals written at once.
#[test]
fn a_batch_inside_a_batch_leaves_the_list_to_the_outermost() {
    let log = DropLog::default();
    let (cell, top, rows) = parent_of_rows(4, &log);
    let nested = cell
        .with_mut(|owner| owner.insert_child_render_object(rows[3], object("nested", &log)))
        .expect("live parent");
    let assert_uncompacted = |when: &str| {
        cell.with(|owner| {
            assert_eq!(owner.render_tree().children(top), rows, "{when}");
        });
    };

    cell.with_batched_removals(top, || {
        cell.with_batched_removals(top, || {
            assert_eq!(cell.remove_render_object(rows[0]), 1);
        });
        assert_uncompacted("a batch for the same parent ended");
        cell.with_batched_removals(rows[3], || {
            assert_eq!(cell.remove_render_object(nested), 1);
            cell.with(|owner| assert_eq!(owner.render_tree().children(rows[3]), []));
        });
        assert_uncompacted("a batch for another parent ended");
        assert_eq!(cell.remove_render_object(rows[1]), 1);
        assert_uncompacted("the outer batch is still open");
    });
    cell.with(|owner| {
        assert_eq!(owner.render_tree().children(top), &rows[2..]);
    });
}

/// A batch ends whether its scope returns or unwinds, by a panic of the scope itself or of a
/// removed node: the parent's list is compacted, the parent queued and the host woken, and a
/// removal after it writes the list at once again.
#[test]
fn a_removal_batch_whose_scope_unwinds_still_marks_the_parent() {
    for removed_node_panics in [false, true] {
        let log = DropLog::default();
        let (cell, top, rows) = parent_of_rows(3, &log);
        let row = if removed_node_panics {
            cell.with_mut(|owner| owner.insert_child_render_object(top, panicking_row(&log)))
                .expect("live parent")
        } else {
            rows[1]
        };
        let wakes = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let woken = std::sync::Arc::clone(&wakes);
        cell.with_mut(|owner| {
            owner.set_root_constraints(Some(flui_rendering::constraints::BoxConstraints::tight(
                flui_foundation::geometry::Size::new(10.0, 10.0),
            )));
            flui_rendering::testing::SceneHost::new()
                .run_frame(owner)
                .expect("the frame before the batch");
            owner.set_on_need_visual_update(move || {
                woken.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            });
        });

        let unwound = flui_foundation::panic::catch(|| {
            cell.with_batched_removals(top, || {
                if removed_node_panics {
                    // Its destructor runs in a removal through the owner, not through the cell.
                    cell.with_mut(|owner| owner.remove_render_object(row));
                } else {
                    assert_eq!(cell.remove_render_object(row), 1);
                }
                panic!("a hook of the batch panics");
            })
        })
        .expect_err("the panic goes on");
        assert_eq!(
            unwound.text(),
            Some(if removed_node_panics {
                "the row's destructor panics"
            } else {
                "a hook of the batch panics"
            })
        );

        let left: Vec<RenderId> = if removed_node_panics {
            rows.clone()
        } else {
            vec![rows[0], rows[2]]
        };
        cell.with_mut(|owner| {
            assert!(!owner.render_tree().contains(row));
            assert_eq!(owner.render_tree().children(top), left, "compacted");
            assert_eq!(owner.queued_for_layout(), [top]);
            assert_eq!(wakes.load(std::sync::atomic::Ordering::Relaxed), 1);
            assert_eq!(owner.remove_render_object(rows[2]), 1);
            assert_eq!(
                owner.render_tree().children(top),
                &left[..left.len() - 1],
                "the batch is closed: the next removal writes the list at once"
            );
        });
    }
}

/// A row whose destructor panics.
fn panicking_row(log: &DropLog) -> BoxedRenderObject {
    object("panicking row", log)
}

/// A row of `top` with a child, each with a grandchild: `row → cell → leaf`. Returns the row,
/// the cell and the leaf.
fn row_of_three(cell: &PipelineCell, top: RenderId, log: &DropLog) -> [RenderId; 3] {
    cell.with_mut(|owner| {
        let row = owner
            .insert_child_render_object(top, object("row", log))
            .expect("live parent");
        let inner = owner
            .insert_child_render_object(row, object("cell", log))
            .expect("live parent");
        let leaf = owner
            .insert_child_render_object(inner, object("leaf", log))
            .expect("live parent");
        [row, inner, leaf]
    })
}

/// In a teardown each member whose parent is a member stays in place when its element lets it
/// go, deepest first, and the topmost member's removal takes the whole subtree out once,
/// children dropped first: no parent list under the row is written and no member below it is
/// marked, as Flutter detaches only the topmost render object.
#[test]
fn a_teardown_takes_each_member_out_with_its_topmost_member() {
    let log = DropLog::default();
    let (cell, top, _) = parent_of_rows(0, &log);
    let [row, inner, leaf] = row_of_three(&cell, top, &log);
    cell.with_mut(|owner| owner.layout_pass().run_layout().expect("layout"));
    let clean = cell.with(PipelineOwner::dirty_node_count);

    cell.with_teardown(&[row, inner, leaf], || {
        for id in [leaf, inner] {
            assert_eq!(cell.with_mut(|owner| owner.remove_render_object(id)), 0);
        }
        cell.with(|owner| {
            let tree = owner.render_tree();
            assert_eq!(tree.children(inner), [leaf], "the leaf stays in place");
            assert_eq!(tree.children(row), [inner], "and so does its parent");
            assert_eq!(owner.dirty_node_count(), clean, "nothing is marked");
        });
        assert!(log.borrow().is_empty(), "nothing is dropped yet");
        assert_eq!(cell.with_mut(|owner| owner.remove_render_object(row)), 3);
        assert_eq!(*log.borrow(), ["leaf", "cell", "row"]);
    });
    cell.with(|owner| {
        let tree = owner.render_tree();
        assert!(![row, inner, leaf].iter().any(|&id| tree.contains(id)));
        assert_eq!(tree.children(top), []);
    });
}

/// A memory notice that arrives while a teardown is open leaves it its members.
#[test]
fn a_memory_notice_leaves_an_open_teardown_its_members() {
    let log = DropLog::default();
    let (cell, top, _) = parent_of_rows(0, &log);
    let [row, inner, leaf] = row_of_three(&cell, top, &log);

    cell.with_teardown(&[row, inner, leaf], || {
        assert!(cell.reclaim(MemoryPressureLevel::Critical));
        for id in [leaf, inner] {
            assert_eq!(cell.with_mut(|owner| owner.remove_render_object(id)), 0);
        }
        assert_eq!(cell.with_mut(|owner| owner.remove_render_object(row)), 3);
    });
}

/// A member whose topmost member stays (its element kept it) is removed when the teardown
/// ends, and a node that is not a member, or a member under a parent that is not, leaves at
/// once.
#[test]
fn a_teardown_removes_at_its_end_the_members_still_in_the_tree() {
    let log = DropLog::default();
    let (cell, top, _) = parent_of_rows(0, &log);
    let [row, inner, leaf] = row_of_three(&cell, top, &log);
    let [other, other_inner, _] = row_of_three(&cell, top, &log);

    cell.with_teardown(&[inner, leaf, other], || {
        assert_eq!(cell.with_mut(|owner| owner.remove_render_object(leaf)), 0);
        assert_eq!(
            cell.with_mut(|owner| owner.remove_render_object(other_inner)),
            2,
            "not a member: removed at once"
        );
        assert_eq!(
            cell.with_mut(|owner| owner.remove_render_object(other)),
            1,
            "a member under a parent that is not one: removed at once"
        );
    });
    cell.with(|owner| {
        let tree = owner.render_tree();
        assert!(
            !tree.contains(inner) && !tree.contains(leaf),
            "swept at the end"
        );
        assert!(tree.contains(row), "not a member");
        assert_eq!(tree.children(row), []);
    });
}

/// The sweep at a teardown's end takes out every member still in the tree, and freeing them
/// destroys each, the one that left last first, past two whose destructors panic; each panic is
/// told of with the kind of its render object, and none is raised.
#[test]
fn the_end_of_a_teardown_removes_every_member_and_freeing_goes_past_the_panicking_ones() {
    let log = DropLog::default();
    let (cell, top, rows) = parent_of_rows(2, &log);
    let failing = cell
        .with_mut(|owner| owner.insert_child_render_object(rows[0], panicking_row(&log)))
        .expect("live parent");
    let failing_too = cell
        .with_mut(|owner| owner.insert_child_render_object(rows[1], panicking_row(&log)))
        .expect("live parent");
    let after = cell
        .with_mut(|owner| owner.insert_child_render_object(rows[1], object("after", &log)))
        .expect("live parent");

    cell.with_teardown(&[failing, failing_too, after], || {});
    assert!(log.borrow().is_empty(), "nothing is destroyed yet");

    let mut told = Vec::new();
    let mut free = |count| {
        cell.free_retired(
            std::num::NonZeroUsize::new(count).expect("at least one"),
            &mut |kind, panic| {
                let text = panic.text().map(str::to_owned);
                told.push((kind, text));
            },
        )
    };
    assert_eq!(free(2), 2);
    assert_eq!(*log.borrow(), ["after", "panicking row"]);
    assert_eq!(free(2), 1);
    assert_eq!(*log.borrow(), ["after", "panicking row", "panicking row"]);
    let panic = ("Dropped", Some("the row's destructor panics".to_owned()));
    assert_eq!(told, [panic.clone(), panic]);
    cell.with(|owner| {
        assert_eq!(owner.render_tree().len(), 3);
        assert_eq!(owner.render_tree().children(top), rows);
    });
}

/// A teardown whose scope unwinds closes without removing anything, so the next removal of a
/// former member leaves at once and the next teardown takes out its own members alone; one opened
/// inside another runs without one, and leaves the members of the open one to its end.
#[test]
fn a_teardown_that_unwinds_closes_and_one_inside_another_does_not_open() {
    let log = DropLog::default();
    let (cell, top, _) = parent_of_rows(0, &log);
    let [row, inner, leaf] = row_of_three(&cell, top, &log);

    let unwound = flui_foundation::panic::catch(|| {
        cell.with_teardown(&[row, inner, leaf], || {
            assert_eq!(cell.with_mut(|owner| owner.remove_render_object(leaf)), 0);
            panic!("an unmount hook of the teardown panics");
        })
    });
    assert!(unwound.is_err());
    cell.with(|owner| assert!(owner.render_tree().contains(leaf), "nothing removed"));
    assert_eq!(cell.with_mut(|owner| owner.remove_render_object(leaf)), 1);
    let [other, other_inner, _] = row_of_three(&cell, top, &log);
    cell.with_teardown(&[other_inner], || {
        assert_eq!(
            cell.with_mut(|owner| owner.remove_render_object(inner)),
            1,
            "a member of the first is none of the second, and nor is its parent"
        );
    });
    cell.with(|owner| {
        let tree = owner.render_tree();
        assert_eq!(tree.children(top), [row, other]);
        assert_eq!(tree.children(row), [], "a member of the first");
        assert_eq!(tree.children(other), [], "the member of the second");
    });

    let [row, inner, _] = row_of_three(&cell, top, &log);
    cell.with_teardown(&[row, inner], || {
        cell.with_teardown(&[inner], || {
            assert_eq!(
                cell.with_mut(|owner| owner.remove_render_object(inner)),
                0,
                "the outer teardown is the open one"
            );
        });
        cell.with(|owner| assert!(owner.render_tree().contains(inner), "it is still open"));
    });
    cell.with(|owner| assert!(!owner.render_tree().contains(inner)));
}

/// Asks its cell for the owner, to write, when it drops.
#[derive(Debug)]
struct ComesBack {
    pipeline: std::rc::Weak<RefCell<Option<PipelineCell>>>,
    left: Rc<std::cell::Cell<Option<usize>>>,
}

impl Drop for ComesBack {
    fn drop(&mut self) {
        let Some(slot) = self.pipeline.upgrade() else {
            return;
        };
        let pipeline = slot.borrow().clone().expect("the test filled it");
        let nodes = pipeline.with_mut(|owner| owner.render_tree().len());
        self.left.set(Some(nodes));
    }
}

impl flui_foundation::inspect::Inspect for ComesBack {
    fn kind(&self) -> &'static str {
        "ComesBack"
    }

    fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
}

impl flui_rendering::traits::RenderBox for ComesBack {
    type Arity = flui_foundation::Leaf;
    type ParentData = flui_rendering::parent_data::BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut flui_rendering::context::BoxLayoutContext<'_, Self::Arity, Self::ParentData>,
    ) -> flui_rendering::RenderResult<flui_foundation::geometry::Size> {
        Ok(ctx.constraints().biggest())
    }
}

/// The destructor of a render object that is freed may take the owner to write, so none is freed
/// while it is borrowed further up the stack.
#[test]
fn a_freed_render_object_finds_its_pipeline_not_borrowed() {
    let (cell, top, _) = parent_of_rows(1, &DropLog::default());
    let slot = Rc::new(RefCell::new(Some(cell.clone())));
    let left = Rc::new(std::cell::Cell::new(None));
    let object: BoxedRenderObject = Box::new(ComesBack {
        pipeline: Rc::downgrade(&slot),
        left: Rc::clone(&left),
    });
    let id = cell
        .with_mut(|owner| owner.insert_child_render_object(top, object))
        .expect("live parent");

    assert_eq!(cell.remove_render_object(id), 1);
    let free = || {
        cell.free_retired(std::num::NonZeroUsize::MAX, &mut |kind, _| {
            panic!("the destructor of {kind} fails");
        })
    };
    let refused = cell.with(|_| free());
    assert_eq!((refused, left.get()), (0, None), "it waits");
    assert_eq!(cell.retired_count(), 1);
    assert_eq!((free(), left.get()), (1, Some(2)));
}

/// Panics when it is asked what kind it is, and when it drops.
#[derive(Debug)]
struct Unnamed {
    log: DropLog,
}

impl Drop for Unnamed {
    fn drop(&mut self) {
        self.log.borrow_mut().push("unnamed");
        panic!("its destructor fails");
    }
}

impl flui_foundation::inspect::Inspect for Unnamed {
    fn kind(&self) -> &'static str {
        panic!("it has no kind")
    }

    fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
}

impl flui_rendering::traits::RenderBox for Unnamed {
    type Arity = flui_foundation::Leaf;
    type ParentData = flui_rendering::parent_data::BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut flui_rendering::context::BoxLayoutContext<'_, Self::Arity, Self::ParentData>,
    ) -> flui_rendering::RenderResult<flui_foundation::geometry::Size> {
        Ok(ctx.constraints().biggest())
    }
}

/// A render object that panics as it is asked its kind, which naming a failure needs, is told of by
/// the panic of its destructor alone, and stops none
/// of the rest from being freed.
#[test]
fn a_render_object_whose_kind_panics_is_freed_with_the_rest() {
    let log = DropLog::default();
    let (cell, top, _) = parent_of_rows(1, &log);
    let unnamed: BoxedRenderObject = Box::new(Unnamed {
        log: Rc::clone(&log),
    });
    let ids = cell.with_mut(|owner| {
        [object("before", &log), unnamed].map(|object| {
            owner
                .insert_child_render_object(top, object)
                .expect("live parent")
        })
    });
    for id in ids {
        assert_eq!(cell.remove_render_object(id), 1);
    }

    let mut told = Vec::new();
    let freed = cell.free_retired(std::num::NonZeroUsize::MAX, &mut |kind, panic| {
        let text = panic.text().map(str::to_owned);
        told.push((kind, text));
    });
    assert_eq!((freed, cell.retired_count()), (2, 0));
    assert_eq!(*log.borrow(), ["unnamed", "before"]);
    assert_eq!(
        told,
        [("render object", Some("its destructor fails".to_owned()))]
    );
}

/// `top → [row → [cell]]` in a cell, with what each destructor logs.
fn cell_with_a_row() -> (PipelineCell, RenderId, RenderId, DropLog) {
    let log = DropLog::default();
    let cell = PipelineCell::new(PipelineOwner::new(
        flui_rendering::TextContextHandle::standalone(),
    ));
    let (top, row) = cell.with_mut(|owner| {
        let top = owner.insert(object("top", &log));
        owner.set_root_id(Some(top));
        let row = owner
            .insert_child_render_object(top, object("row", &log))
            .expect("live parent");
        owner
            .insert_child_render_object(row, object("cell", &log))
            .expect("live parent");
        (top, row)
    });
    (cell, top, row, log)
}

/// `PipelineCell::release_render_object` lends the object with no borrow of the owner held and
/// removes its subtree after, whether the object is of the type asked for or not.
#[test]
fn a_released_render_object_is_lent_once_and_leaves_with_its_subtree() {
    use std::any::TypeId;

    for (asked, wanted) in [
        (TypeId::of::<Dropped>(), vec![Some("row")]),
        (TypeId::of::<u8>(), vec![]),
    ] {
        let (cell, top, row, _log) = cell_with_a_row();
        let mut lent = Vec::new();
        let removed = cell.release_render_object(row, asked, &mut |object| {
            lent.push(object.downcast_ref::<Dropped>().map(|row| row.label));
            assert_eq!(cell.with(|owner| owner.render_tree().len()), 3);
        });
        assert_eq!(lent, wanted);
        assert_eq!(removed, 2);
        cell.with(|owner| {
            assert_eq!(
                owner.render_tree().len(),
                1,
                "the row and its child are gone"
            );
            assert!(owner.render_tree().children(top).is_empty());
        });
    }
}

/// A borrower that panics gives the object back: the row stays, and the next release lends it.
#[test]
fn a_render_object_whose_release_panics_stays_in_the_tree() {
    use std::any::TypeId;

    let (cell, _top, row, log) = cell_with_a_row();
    let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        cell.release_render_object(row, TypeId::of::<Dropped>(), &mut |_| {
            panic!("the release panics")
        })
    }));
    assert!(caught.is_err());
    assert_eq!(cell.with(|owner| owner.render_tree().len()), 3);
    assert!(log.borrow().is_empty(), "nothing was dropped");
    let mut lent = 0;
    assert_eq!(
        cell.release_render_object(row, TypeId::of::<Dropped>(), &mut |_| lent += 1),
        2
    );
    assert_eq!(lent, 1);
}

/// Panics when it is asked whether it bounds repaints, and logs its attach and its detach.
#[derive(Debug)]
struct NoBoundaryAnswer(DropLog);

impl flui_foundation::inspect::Inspect for NoBoundaryAnswer {
    fn kind(&self) -> &'static str {
        "NoBoundaryAnswer"
    }

    fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
}

impl flui_rendering::traits::RenderBox for NoBoundaryAnswer {
    type Arity = flui_foundation::Leaf;
    type ParentData = flui_rendering::parent_data::BoxParentData;

    fn is_repaint_boundary(&self) -> bool {
        panic!("the boundary answer panics")
    }

    fn attach(&mut self, _: flui_rendering::pipeline::LocalRenderInvalidationHandle) {
        self.0.borrow_mut().push("attach");
    }

    fn detach(&mut self) {
        self.0.borrow_mut().push("detach");
    }

    fn perform_layout(
        &mut self,
        ctx: &mut flui_rendering::context::BoxLayoutContext<'_, Self::Arity, Self::ParentData>,
    ) -> flui_rendering::RenderResult<flui_foundation::geometry::Size> {
        Ok(ctx.constraints().biggest())
    }
}

/// A node whose boundary answer panics while it is inserted leaves the tree without having been
/// attached, so it is not detached either.
#[test]
fn a_node_whose_boundary_answer_panics_is_never_attached() {
    let log = DropLog::default();
    let (cell, top, _) = parent_of_rows(0, &log);
    let inserted = flui_foundation::panic::catch(|| {
        cell.with_mut(|owner| {
            owner.insert_child_render_object::<flui_rendering::protocol::BoxProtocol>(
                top,
                Box::new(NoBoundaryAnswer(Rc::clone(&log))),
            )
        })
    });
    assert!(inserted.is_err());
    assert!(log.borrow().is_empty(), "{:?}", log.borrow());
    cell.with(|owner| assert!(owner.render_tree().children(top).is_empty()));
}
