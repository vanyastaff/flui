//! A render id carries its owner's seal: an id of another owner, or of an owner that dropped,
//! names no node and mints no capability in the receiver, and is kept nowhere (ADR-0565).
//!
//! Each case builds its owners on a seal table of its own, a `static` inside the test, so the
//! seals it holds leased never reach a neighbour.

use flui_foundation::RenderId;
use flui_foundation::generation::{Count, SealLease, SealPool, SlotName};
use flui_foundation::geometry::{Offset, Point, Size};
use flui_foundation::markers::Render;
use flui_interaction::events::PointerKind;
use flui_interaction::pointer::HitTestResult;
use flui_objects::{RenderColoredBox, RenderFlex};
use flui_rendering::constraints::BoxConstraints;
use flui_rendering::error::RenderError;
use flui_rendering::layout::Mounted;
use flui_rendering::pipeline::{PipelineCell, PipelineOwner};
use flui_rendering::protocol::BoxProtocol;
use flui_rendering::storage::IntrinsicDimension;
use flui_rendering::testing::scene::SceneHost;
use flui_rendering::{RenderUpdateImpact, TextContextHandle};

/// An owner on `table` with a row of three leaves, laid out and painted once: the root, then
/// the leaves `[a, b, c]`.
fn mounted(table: &'static SealPool<Render>) -> (PipelineOwner, RenderId, [RenderId; 3]) {
    let mut owner = PipelineOwner::new_in(TextContextHandle::standalone(), table);
    let root = owner.set_root_render_object(Box::new(Mounted::new(RenderFlex::row())));
    let leaves = [0, 1, 2].map(|_| {
        owner
            .insert_child_render_object(root, Box::new(RenderColoredBox::red(10.0, 10.0)))
            .expect("the row takes a leaf")
    });
    owner.set_root_constraints(Some(BoxConstraints::tight(Size::new(100.0, 100.0))));
    SceneHost::new()
        .run_frame(&mut owner)
        .expect("the first frame");
    assert!(
        !owner.has_dirty_nodes(),
        "the first frame leaves nothing owed"
    );
    (owner, root, leaves)
}

/// Every seal of `table` still free, held as bare leases.
fn hold_every_free_seal(table: &'static SealPool<Render>) -> Vec<SealLease<Render>> {
    std::iter::from_fn(|| table.lease().ok()).collect()
}

/// Puts `foreign` to every public method of the owner that takes an id, on `cell`, whose tree
/// is `root` over `[a, b, c]` and owes nothing: each refuses it and leaves the receiver as it
/// was. `foreign` is no id of this tree.
#[expect(
    clippy::many_single_char_names,
    reason = "the row's leaves, in their order"
)]
fn refused_in_every_row(
    cell: &PipelineCell,
    root: RenderId,
    [a, b, c]: [RenderId; 3],
    foreign: RenderId,
) {
    assert!(!cell.with(|owner| owner.render_tree().contains(foreign)));
    let constraints = BoxConstraints::tight(Size::new(10.0, 10.0));
    let point = Point::new(1.0, 1.0);

    cell.with_mut(|owner| {
        // The two mints of a capability.
        assert!(
            owner.render_invalidation_handle(foreign).is_none(),
            "render_invalidation_handle"
        );
        assert!(
            owner.local_render_invalidation_handle(foreign).is_none(),
            "local_render_invalidation_handle"
        );

        // Marks: none reaches the receiver's queues.
        owner.mark_needs_layout(foreign);
        owner.mark_needs_paint(foreign);
        owner.mark_needs_semantics(foreign);
        owner.mark_needs_composited_layer_update(foreign);
        owner.apply_render_update_impact(foreign, RenderUpdateImpact::LAYOUT);
        owner.note_render_children_reordered(foreign);
        owner.set_creation_site(foreign, flui_foundation::CreationSite::here());
        owner.settle_lazy_host(foreign);
        assert!(
            !owner.has_dirty_nodes(),
            "a mark of a foreign id leaves the receiver clean"
        );

        // Queries that answer `None` or `false`.
        assert_eq!(owner.box_size(foreign), None, "box_size");
        assert!(owner.sliver_layout(foreign).is_none(), "sliver_layout");
        assert!(
            owner.boundary_content(foreign).is_none(),
            "boundary_content"
        );
        assert_eq!(
            owner.boundary_scene_node(foreign),
            None,
            "boundary_scene_node"
        );
        assert!(
            owner.presented_placement(foreign).is_none(),
            "presented_placement"
        );
        assert_eq!(owner.surface_to_root(foreign), None, "surface_to_root");
        assert_eq!(
            owner.transform_to(foreign, root),
            None,
            "transform_to (descendant)"
        );
        assert_eq!(
            owner.transform_to(a, foreign),
            None,
            "transform_to (ancestor)"
        );
        assert_eq!(
            owner.local_to_global(foreign, point, None),
            None,
            "local_to_global"
        );
        assert_eq!(
            owner.global_to_local(foreign, point, None),
            None,
            "global_to_local"
        );
        assert!(
            owner.render_object::<RenderColoredBox>(foreign).is_none(),
            "render_object"
        );
        assert!(
            owner
                .update_render_object::<RenderColoredBox>(foreign, |_| RenderUpdateImpact::PAINT)
                .is_none(),
            "update_render_object"
        );
        assert!(
            owner
                .update_parent_data(foreign, |_| RenderUpdateImpact::LAYOUT)
                .is_none(),
            "update_parent_data"
        );
        assert!(!owner.is_layout_poisoned(foreign), "is_layout_poisoned");
        assert!(!owner.is_paint_poisoned(foreign), "is_paint_poisoned");
        assert!(!owner.layout_failed_within(foreign), "layout_failed_within");
        assert!(!owner.shows(foreign), "shows");
        assert!(!owner.painted_before(foreign, a), "painted_before (first)");
        assert!(!owner.painted_before(a, foreign), "painted_before (second)");
        assert!(
            !owner.presents_to_semantics(foreign, root),
            "presents_to_semantics"
        );
        assert!(!owner.is_pending_lazy_host(foreign), "is_pending_lazy_host");
        assert!(
            !owner.can_rebox_render_object::<BoxProtocol, RenderColoredBox>(foreign),
            "can_rebox_render_object"
        );
        assert!(
            !owner.rebox_render_object::<BoxProtocol, RenderColoredBox>(foreign),
            "rebox_render_object"
        );
        assert!(
            !owner.rebox_parent_data::<flui_rendering::parent_data::BoxParentData>(foreign),
            "rebox_parent_data"
        );
        assert_eq!(
            owner.tree_context(foreign),
            owner.tree_context(RenderId::fixture(1_000, Count::FIRST)),
            "tree_context names no node"
        );
        let mut hits = HitTestResult::new();
        assert!(
            !owner.hit_test_from(
                foreign,
                Offset::new(1.0, 1.0),
                PointerKind::Mouse,
                &mut hits
            ),
            "hit_test_from"
        );

        // Queries that answer `NodeNotFound`.
        for (row, refused) in [
            (
                "box_intrinsic_dimension",
                owner
                    .box_intrinsic_dimension(foreign, IntrinsicDimension::MinWidth, 10.0)
                    .err(),
            ),
            (
                "box_dry_layout",
                owner.box_dry_layout(foreign, constraints).err(),
            ),
            (
                "box_dry_baseline",
                owner
                    .box_dry_baseline(
                        foreign,
                        constraints,
                        flui_rendering::traits::TextBaseline::Alphabetic,
                    )
                    .err(),
            ),
            (
                "layout_dirty_root",
                owner
                    .layout_pass()
                    .layout_dirty_root(foreign, constraints)
                    .err(),
            ),
        ] {
            assert!(
                matches!(refused, Some(RenderError::NodeNotFound(id)) if id == foreign),
                "{row} answers NodeNotFound, not {refused:?}"
            );
        }

        // Edits: none writes the receiver's tree.
        let before = owner.render_tree().len();
        assert!(
            !owner.set_render_children(foreign, &[]),
            "set_render_children"
        );
        owner.edit_render_children(|edit| {
            assert!(
                !edit.set_children(foreign, &[]),
                "RenderChildrenEdit::set_children"
            );
            edit.detach_child(foreign, a);
            edit.detach_child(root, foreign);
        });
        assert_eq!(
            owner.render_tree().children(root),
            &[a, b, c],
            "the row keeps its leaves"
        );
        assert!(
            owner
                .insert_child_render_object(foreign, Box::new(RenderColoredBox::red(1.0, 1.0)))
                .is_none(),
            "insert_child_render_object"
        );
        assert_eq!(
            owner.remove_render_object(foreign),
            0,
            "remove_render_object"
        );
        assert!(
            matches!(
                owner.detach_render_subtrees(&[foreign]),
                Err(flui_rendering::pipeline::DetachRenderSubtreesError::NodeNotFound {
                    render_id
                }) if render_id == foreign
            ),
            "detach_render_subtrees"
        );
        assert_eq!(owner.render_tree().len(), before, "no edit wrote the tree");

        // The root slot keeps its root.
        assert!(
            !owner.set_root_id(Some(foreign)),
            "set_root_id answers false"
        );
        assert_eq!(owner.root_id(), Some(root), "set_root_id leaves the root");
        assert!(!owner.has_dirty_nodes(), "the refused root marks nothing");
    });

    // The cell's own methods.
    assert!(
        cell.insert_child_render_object(foreign, Box::new(RenderColoredBox::red(1.0, 1.0)))
            .is_none(),
        "PipelineCell::insert_child_render_object"
    );
    assert_eq!(
        cell.remove_render_object(foreign),
        0,
        "PipelineCell::remove_render_object"
    );
    assert!(
        cell.update_render_object::<RenderColoredBox>(foreign, |_| RenderUpdateImpact::PAINT)
            .is_none(),
        "PipelineCell::update_render_object"
    );
    assert!(
        cell.update_render_object_any(
            foreign,
            std::any::TypeId::of::<RenderColoredBox>(),
            &mut |_| RenderUpdateImpact::PAINT
        )
        .is_none(),
        "PipelineCell::update_render_object_any"
    );
    // Two leaves of the row's own, for the rows that remove: the row is `[a, b, c]` again after.
    let [d, e] = [0, 1].map(|_| {
        cell.insert_child_render_object(root, Box::new(RenderColoredBox::red(10.0, 10.0)))
            .expect("the row takes a leaf")
            .id
    });
    // A batch for a foreign parent opens nothing: a removal inside it writes its parent's list
    // at once.
    cell.with_batched_removals(foreign, || {
        assert_eq!(cell.remove_render_object(e), 1);
        cell.with(|owner| {
            assert_eq!(
                owner.render_tree().children(root),
                &[a, b, c, d],
                "the removal wrote the row's list at once"
            );
        });
    });
    // A foreign member of a teardown is no member and evicts nothing.
    cell.with_teardown(&[d, foreign], || {
        assert_eq!(cell.remove_render_object(d), 1);
    });
    cell.with(|owner| {
        assert!(
            !owner.render_tree().contains(d),
            "the teardown took its own member"
        );
        assert_eq!(owner.render_tree().children(root), &[a, b, c]);
    });

    // The next frame lays out and paints the receiver's own root.
    let mut scene = SceneHost::new();
    let painted = scene.run_cell_frame(cell).expect("the receiver's frame");
    assert!(painted.is_some(), "the root is painted as the root");
    cell.with(|owner| {
        assert_eq!(owner.root_id(), Some(root));
        assert!(owner.box_size(root).is_some(), "the root is laid out");
    });
}

#[test]
fn a_render_id_of_another_owner_resolves_nowhere() {
    static TABLE: SealPool<Render> = SealPool::new();
    let (other, other_root, other_leaves) = mounted(&TABLE);
    let (receiver, root, leaves) = mounted(&TABLE);
    for (own, foreign) in
        std::iter::once((root, other_root)).chain(leaves.into_iter().zip(other_leaves))
    {
        assert_eq!(own.index(), foreign.index(), "one slot");
        assert_eq!(own.name(), foreign.name(), "one slot and count");
        assert_ne!(own, foreign, "two seals");
    }
    let cell = PipelineCell::new(receiver);
    refused_in_every_row(&cell, root, leaves, other_leaves[0]);
    drop(other);
}

#[test]
fn an_owner_on_a_returned_seal_refuses_every_id_of_the_owner_before_it() {
    static TABLE: SealPool<Render> = SealPool::new();
    let mut first = PipelineOwner::new_in(TextContextHandle::standalone(), &TABLE);
    let root = first.set_root_render_object(Box::new(Mounted::new(RenderFlex::row())));
    let removed = first
        .insert_child_render_object(root, Box::new(RenderColoredBox::red(1.0, 1.0)))
        .expect("the row takes a leaf");
    assert_eq!(first.remove_render_object(removed), 1);
    let refilled = first
        .insert_child_render_object(root, Box::new(RenderColoredBox::red(1.0, 1.0)))
        .expect("the row takes a leaf");
    assert_eq!(
        refilled.index(),
        removed.index(),
        "the freed slot is taken again"
    );
    assert!(
        refilled.name().count() > removed.name().count(),
        "the refilled slot holds an id at a committed count"
    );
    let earlier = [root, removed, refilled];

    // Every other seal held, so the next owner takes the one `first` returns.
    let held = hold_every_free_seal(&TABLE);
    drop(first);
    let (receiver, own_root, own_leaves) = mounted(&TABLE);
    drop(held);
    let minted: Vec<RenderId> = std::iter::once(own_root).chain(own_leaves).collect();
    assert_eq!(
        own_root.seal(),
        root.seal(),
        "the receiver took the returned seal"
    );
    for id in earlier {
        assert!(!minted.contains(&id), "{id:?} was not minted again");
    }
    let cell = PipelineCell::new(receiver);
    for id in earlier {
        refused_in_every_row(&cell, own_root, own_leaves, id);
    }
    // Each earlier id resolves nowhere in the receiver.
    cell.with(|owner| {
        for id in earlier {
            assert!(!owner.render_tree().contains(id), "{id:?} resolves nowhere");
            assert!(owner.render_invalidation_handle(id).is_none());
        }
    });
}

#[test]
fn a_first_occupant_on_a_returned_seal_is_named_with_its_count() {
    static TABLE: SealPool<Render> = SealPool::new();
    let mut first = PipelineOwner::new_in(TextContextHandle::standalone(), &TABLE);
    let root = first.set_root_render_object(Box::new(Mounted::new(RenderFlex::row())));
    let leaf = first
        .insert_child_render_object(root, Box::new(RenderColoredBox::red(1.0, 1.0)))
        .expect("the row takes a leaf");
    first.remove_render_object(leaf);
    let floor = first
        .insert_child_render_object(root, Box::new(RenderColoredBox::red(1.0, 1.0)))
        .expect("the row takes a leaf")
        .name()
        .count();
    let held = hold_every_free_seal(&TABLE);
    drop(first);
    let mut later = PipelineOwner::new_in(TextContextHandle::standalone(), &TABLE);
    drop(held);
    let occupant = later.set_root_render_object(Box::new(Mounted::new(RenderFlex::row())));
    let expected = floor.next().expect("the floor is below the last count");
    assert_eq!(
        occupant.name().count(),
        expected,
        "a first occupant mints at the floor plus one"
    );
    assert_eq!(
        later.render_id_named(occupant.name()),
        Some(occupant),
        "the name resolves back"
    );
    let first_count = SlotName::new(occupant.index(), Count::FIRST).expect("within the width");
    assert_eq!(
        later.render_id_named(first_count),
        None,
        "count 1 is gone at that slot"
    );
}

#[test]
fn a_detached_batch_and_a_layout_premise_of_another_owner_are_refused() {
    static TABLE: SealPool<Render> = SealPool::new();
    let (mut a, _, a_leaves) = mounted(&TABLE);
    let (mut b, _, _) = mounted(&TABLE);
    let token = a
        .detach_render_subtrees(&[a_leaves[0]])
        .expect("a leaf of `a` detaches");
    let failure = b
        .attach_render_subtrees(token)
        .expect_err("another owner's batch does not attach");
    assert_eq!(
        failure.kind(),
        &flui_rendering::pipeline::AttachRenderSubtreesError::WrongOwner
    );
    let token = failure.into_token();
    let released = b
        .release_detached_render_subtrees_for_finalization(token)
        .expect_err("another owner's batch is not released");
    assert_eq!(
        released.kind(),
        &flui_rendering::pipeline::ReleaseDetachedRenderSubtreesError::WrongOwner
    );
    a.attach_render_subtrees(released.into_token())
        .expect("its own owner takes the batch back");
    let premise = a.layout_premise();
    assert!(
        a.accepts_layout_premise(&premise),
        "an owner accepts its own premise"
    );
    assert!(
        !b.accepts_layout_premise(&premise),
        "another owner refuses it"
    );
}

#[test]
fn a_render_object_is_named_outside_its_owner_by_slot_and_count() {
    static TABLE: SealPool<Render> = SealPool::new();
    let (a, a_root, a_leaves) = mounted(&TABLE);
    let (b, _, b_leaves) = mounted(&TABLE);
    let id = a_leaves[0];
    assert_ne!(id, b_leaves[0]);
    assert_eq!(
        id.name(),
        b_leaves[0].name(),
        "two owners' nodes at one slot and count"
    );
    let name = id.name();
    assert_eq!(
        name.as_u64(),
        (1 << 32) | u64::from(id.index()),
        "at floor 0 the number is the one a first generation packed"
    );
    let link = flui_foundation::inspect::InspectId::from(id).to_string();
    assert_eq!(
        link,
        format!("r{}", id.index()),
        "the inspector's link reads `r12`"
    );
    let accessibility = flui_semantics::AccessibilityNodeId::from(id);
    assert_eq!(
        accessibility.as_u64(),
        name.as_u64(),
        "the AccessKit number is the name's"
    );
    assert_eq!(
        a.render_id_named(name),
        Some(id),
        "each owner resolves the name to its own id"
    );
    assert_eq!(b.render_id_named(name), Some(b_leaves[0]));
    assert_eq!(a.render_id_named(a_root.name()), Some(a_root));
}

#[test]
fn a_fixture_id_that_names_an_occupant_panics_in_a_testing_build() {
    static TABLE: SealPool<Render> = SealPool::new();
    let (owner, _, leaves) = mounted(&TABLE);
    let fixture = RenderId::fixture(leaves[0].index(), leaves[0].name().count());
    let panicked = flui_foundation::panic::catch(|| owner.render_tree().get(fixture).is_some());
    let message = panicked.expect_err("a fixture that names an occupant panics");
    let message = message
        .payload()
        .downcast_ref::<String>()
        .map_or("", String::as_str);
    assert!(
        message.contains("the tree minted"),
        "the panic names the fix: {message}"
    );

    let vacant = RenderId::fixture(1_000, Count::FIRST);
    assert!(
        owner.render_tree().get(vacant).is_none(),
        "a vacant slot refuses without a panic"
    );
    let later = RenderId::fixture(
        leaves[0].index(),
        leaves[0].name().count().next().expect("a later count"),
    );
    assert!(
        owner.render_tree().get(later).is_none(),
        "another count refuses without a panic"
    );
}

#[test]
fn the_testing_constructor_names_the_owner_bound_when_no_seal_is_free() {
    static TABLE: SealPool<Render> = SealPool::new();
    let held = hold_every_free_seal(&TABLE);
    assert_eq!(held.len(), 4095);
    let panicked = flui_foundation::panic::catch(|| {
        PipelineOwner::new_in(TextContextHandle::standalone(), &TABLE)
    });
    let message = panicked.expect_err("no seal is free");
    let message = message
        .payload()
        .downcast_ref::<String>()
        .map_or("", String::as_str);
    for part in [
        "4095",
        "BatchSize::NumIterations",
        "BatchSize::PerIteration",
    ] {
        assert!(message.contains(part), "the panic names {part}: {message}");
    }
    assert!(
        matches!(
            PipelineOwner::try_new_in(TextContextHandle::standalone(), &TABLE),
            Err(flui_foundation::generation::SealRefused::AllLeased)
        ),
        "the fallible constructor answers the refusal"
    );
    drop(held);
}

/// Where the receiver's own id at the colliding slot and count answers, the foreign one does
/// not: each row first shows what the own id gets, so a resolve by slot or by count alone fails
/// the row instead of passing it.
#[test]
fn a_foreign_id_misses_where_the_own_id_of_its_slot_and_count_answers() {
    static TABLE: SealPool<Render> = SealPool::new();
    let (other, other_root, other_leaves) = mounted(&TABLE);
    let (receiver, root, [a, b, _]) = mounted(&TABLE);
    let foreign = other_leaves[0];
    assert_eq!(foreign.name(), a.name(), "the foreign id collides with `a`");
    let cell = PipelineCell::new(receiver);

    cell.with_mut(|owner| {
        // The creation site reads back through the tree context.
        let before = owner.tree_context(a);
        owner.set_creation_site(foreign, flui_foundation::CreationSite::here());
        assert_eq!(owner.tree_context(a), before, "set_creation_site (foreign)");
        let site = flui_foundation::CreationSite::here();
        owner.set_creation_site(a, site);
        if site != flui_foundation::CreationSite::unknown() {
            assert_ne!(owner.tree_context(a), before, "set_creation_site (own)");
        }

        // The row painted `a` before `b`.
        assert!(owner.painted_before(a, b), "painted_before (own)");
        assert!(!owner.painted_before(foreign, b), "painted_before (first)");
        assert!(
            !owner.painted_before(b, a),
            "painted_before (own, reversed)"
        );
        assert!(!owner.painted_before(a, foreign), "painted_before (second)");

        // The root slot takes the receiver's root, and takes none, but not a foreign root.
        assert!(owner.set_root_id(Some(root)), "set_root_id (own)");
        assert!(owner.set_root_id(None), "set_root_id (none)");
        assert_eq!(owner.root_id(), None);
        assert!(
            !owner.set_root_id(Some(other_root)),
            "set_root_id (foreign)"
        );
        assert_eq!(owner.root_id(), None, "the foreign root is not taken");
        assert!(owner.set_root_id(Some(root)), "set_root_id (own, again)");
    });

    // A foreign id in a teardown evicts no member of its slot: with the foreign root beside the
    // receiver's, the receiver's root still takes `d` with it.
    let d = cell
        .insert_child_render_object(root, Box::new(RenderColoredBox::red(10.0, 10.0)))
        .expect("the row takes a leaf")
        .id;
    cell.with_teardown(&[root, d, other_root], || {
        assert_eq!(
            cell.remove_render_object(d),
            0,
            "the teardown takes `d` with its parent"
        );
        cell.with(|owner| assert!(owner.render_tree().contains(d)));
    });
    cell.with(|owner| {
        assert!(
            !owner.render_tree().contains(d) && !owner.render_tree().contains(root),
            "the teardown's end took its members"
        );
    });
    drop(other);
}

/// A batch for a foreign parent opens none, and a batch for the receiver's own parent nested in
/// it opens: a removal inside the inner batch leaves the row's list to the batch's end.
#[test]
fn a_batch_of_the_own_parent_opens_inside_a_batch_of_a_foreign_one() {
    static TABLE: SealPool<Render> = SealPool::new();
    let (other, other_root, _) = mounted(&TABLE);
    let (receiver, root, [a, b, c]) = mounted(&TABLE);
    let cell = PipelineCell::new(receiver);
    cell.with_batched_removals(other_root, || {
        cell.with_batched_removals(root, || {
            assert_eq!(cell.remove_render_object(c), 1);
            cell.with(|owner| {
                assert!(
                    owner.render_tree().children(root).contains(&c),
                    "the batch for the row leaves its list to the batch's end"
                );
            });
        });
    });
    cell.with(|owner| {
        assert_eq!(owner.render_tree().children(root), &[a, b]);
    });
    drop(other);
}
