//! What takes the place of a child that failed while it rebuilt: an error view, or nothing where
//! the error view failed too.
//!
//! A parent that lists its children gives the place by slot. A lazy host keeps its children in its
//! own map, out of `ElementNode::child_ids`, and its manager answers for the place.

use std::rc::Rc;

use flui_foundation::ElementId;
use flui_foundation::panic::FirstPanic;

use crate::tree::{
    ChildPlace, ElementNode, ElementTree, SeatedReplacement, SubtreeRemoval, contain_cleanup,
};
use crate::view::View;
use crate::{BoxedView, ElementOwner};

/// Replace the failed child `failed` of `parent` with `view`.
///
/// `slot` is the failed child's place under a parent that lists its children, which goes through
/// [`ElementTree::replace_child_with`]. A lazy host is asked for the place of its resident
/// ([`replace_failed_resident`]).
pub(crate) fn replace_failed_child(
    parent: ElementId,
    slot: usize,
    failed: ElementId,
    view: &BoxedView,
    tree: &mut ElementTree,
    owner: &mut ElementOwner<'_>,
) -> SeatedReplacement {
    let lazy_parent = tree
        .get(parent)
        .is_some_and(|node| node.element().hosts_lazy_children());
    if lazy_parent {
        replace_failed_resident(parent, failed, view, tree, owner)
    } else {
        tree.replace_child_with(parent, slot, view, owner)
    }
}

/// Replace the lazy resident `failed`, whose lifecycle hook panicked while it rebuilt, with the
/// keyless `view` at the position the resident sits at now, and record the replacement in the
/// host's map: the counterpart of [`ElementTree::replace_child_with`], whose dense slot a lazy
/// host never has.
///
/// Validation completes before mutation: the host is live with a registered manager, and `failed`
/// is its resident. The position is then vacated, the failed subtree finalized, the replacement
/// mounted, seated at the position and scheduled for its initial build, and the host marked for
/// layout.
///
/// A destructor of the failed subtree that panics is contained, as in the dense primitive. A panic
/// while mounting the replacement propagates with the position vacant, so the layout the host
/// waits for asks for the item again. A panic of the wake the mark sends is in the answer.
///
/// # Panics
///
/// Panics with a `BUG:` invariant failure before mutation if `view` is keyed, the host or its
/// manager is missing, or `failed` is no resident of the host.
fn replace_failed_resident(
    host: ElementId,
    failed: ElementId,
    view: &BoxedView,
    tree: &mut ElementTree,
    owner: &mut ElementOwner<'_>,
) -> SeatedReplacement {
    assert!(
        view.key().is_none(),
        "BUG: a failure replacement must be keyless",
    );
    let (render_id, pipeline, host_depth) = {
        let host_node = tree
            .get(host)
            .expect("BUG: a failure replacement parent must remain live");
        let element = host_node.element();
        let render_id = element
            .render_id()
            .expect("BUG: a lazy host must own its render object");
        let pipeline = element
            .pipeline_owner()
            .expect("BUG: an active lazy host must have a PipelineOwner");
        (render_id, pipeline, host_node.depth())
    };
    let manager = owner
        .child_manager_registry
        .borrow()
        .get(&render_id)
        .map(Rc::clone)
        .expect("BUG: a mounted lazy host must register its ChildManager");
    let slot = manager
        .borrow()
        .resident_slot(failed)
        .expect("BUG: a failed lazy child must be a resident of its host");

    manager.borrow_mut().forget_child(failed);
    contain_cleanup(|| tree.remove_subtree(failed, owner, SubtreeRemoval::Finalize));
    let place = ChildPlace::Lazy(slot);
    let mut failure = FirstPanic::new();
    let replacement = failure.contain(|| tree.insert_at(view, host, place, owner));
    if let Some(replacement) = replacement {
        manager.borrow_mut().seat_resident(slot, replacement);
        owner.schedule_build_for(
            replacement,
            host_depth + 1,
            crate::RebuildReason::InitialMount,
        );
    }
    // Last, since the mark wakes the host of the window.
    failure.contain(|| {
        pipeline.with_mut(|pipeline_owner| pipeline_owner.mark_needs_layout(render_id));
    });
    match replacement {
        Some(element) => SeatedReplacement {
            element,
            place,
            wake: failure,
        },
        None => failure
            .into_caught()
            .expect("BUG: an insert that returned no element holds its panic")
            .raise(),
    }
}

/// Take the error view `child` of `parent` out of the tree, since it failed too, and leave its
/// place empty: `parent` mounts the child it declares there again, a lazy host at the layout it is
/// marked for and every other parent at the build it is queued for.
pub(crate) fn withdraw_failed_child(
    parent: ElementId,
    child: ElementId,
    tree: &mut ElementTree,
    owner: &mut ElementOwner<'_>,
) {
    let lazy_host = tree
        .get(parent)
        .map(ElementNode::element)
        .filter(|element| element.hosts_lazy_children())
        .and_then(|element| Some((element.render_id()?, element.pipeline_owner()?)));
    let mut failure = FirstPanic::new();
    if let Some((render_id, pipeline)) = lazy_host {
        owner.forget_lazy_child(render_id, child);
        // The mark wakes the host of the window, whose panic keeps no element here.
        failure.contain(|| {
            pipeline.with_mut(|pipeline_owner| pipeline_owner.mark_needs_layout(render_id));
        });
    } else {
        tree.vacate_child(parent, child, owner);
    }
    failure.contain(|| tree.remove_subtree(child, owner, SubtreeRemoval::Finalize));
    failure.resume();
}
