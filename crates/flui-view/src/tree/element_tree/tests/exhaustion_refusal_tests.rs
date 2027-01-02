//! Sealed `ElementId` isolation and slot-exhaustion retirement (ADR-0636).
//!
//! - An `ElementId` minted by one `ElementTree` resolves nowhere in another
//!   `ElementTree` or its `BuildOwner` (and neither does a fixture id with seal 0).
//! - A slot whose count reaches `Count::LAST` retires cleanly on single-node
//!   removal, subtree finalization, `DeactivateKeyed` teardown, and keyed
//!   finalization without panicking, and is never returned to the free list.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use flui_foundation::ValueKey;
use flui_foundation::generation::Count;

use super::*;
use crate::owner::RebuildReason;

fn seed_terminal_count(tree: &mut ElementTree, id: ElementId) -> ElementId {
    let seeded = tree.nodes.seed_count_for_test(id, Count::LAST);
    tree.get_mut(seeded)
        .expect("seeded terminal occupant")
        .element_mut()
        .set_self_id(seeded);
    seeded
}

fn exhausted_slot_retires_on_removal(mode: u8) {
    let mut tree = ElementTree::new();
    let mut owner = BuildOwner::new();
    let view = TestView {
        name: "live".into(),
    };
    let root = tree.mount_root(&view.clone().boxed(), &mut owner.element_owner_mut());
    let candidate = tree.insert(
        &view.clone().boxed(),
        root,
        0,
        &mut owner.element_owner_mut(),
    );
    let candidate = seed_terminal_count(&mut tree, candidate);
    tree.get_mut(root)
        .expect("root")
        .set_child_ids(&[candidate]);

    let removed = match mode {
        0 => tree.remove(candidate, &mut owner.element_owner_mut()),
        1 => tree.remove_finalized(candidate, &mut owner.element_owner_mut()),
        _ => tree.discard_unannounced(candidate, &mut owner.element_owner_mut()),
    };
    assert!(
        removed,
        "removing an exhausted slot succeeds and retires it"
    );
    assert!(!tree.contains(candidate), "retired slot is no longer live");
    assert!(tree.get(candidate).is_none());

    let next = tree.insert(&view.boxed(), root, 0, &mut owner.element_owner_mut());
    assert_ne!(
        next.index(),
        candidate.index(),
        "a retired slot never returns to the free list"
    );
    assert!(tree.contains(next));
}

#[test]
fn an_exhausted_slot_retires_on_removal_and_is_never_reused() {
    for mode in 0..3 {
        exhausted_slot_retires_on_removal(mode);
    }
}

#[test]
fn exhausted_subtree_retires_its_slot_and_tears_down_the_rest() {
    for target in 0..3 {
        let mut tree = ElementTree::new();
        let mut owner = BuildOwner::new();
        let view = TestView {
            name: "node".into(),
        };
        let root = tree.mount_root(&view.clone().boxed(), &mut owner.element_owner_mut());
        let mid = tree.insert(
            &view.clone().boxed(),
            root,
            0,
            &mut owner.element_owner_mut(),
        );
        let leaf = tree.insert(
            &view.clone().boxed(),
            mid,
            0,
            &mut owner.element_owner_mut(),
        );
        tree.get_mut(root).expect("root").set_child_ids(&[mid]);
        tree.get_mut(mid).expect("mid").set_child_ids(&[leaf]);

        let (root, mid, leaf, retired_slot) = match target {
            0 => {
                let r = seed_terminal_count(&mut tree, root);
                tree.root = Some(r);
                tree.get_mut(mid).expect("mid").parent = Some(r);
                (r, mid, leaf, r.index())
            }
            1 => {
                let m = seed_terminal_count(&mut tree, mid);
                tree.get_mut(root).expect("root").set_child_ids(&[m]);
                tree.get_mut(leaf).expect("leaf").parent = Some(m);
                (root, m, leaf, m.index())
            }
            _ => {
                let l = seed_terminal_count(&mut tree, leaf);
                tree.get_mut(mid).expect("mid").set_child_ids(&[l]);
                (root, mid, l, l.index())
            }
        };

        tree.remove_subtree(
            root,
            &mut owner.element_owner_mut(),
            SubtreeRemoval::Finalize,
        );
        assert!(!tree.contains(root));
        assert!(!tree.contains(mid));
        assert!(!tree.contains(leaf));
        assert!(tree.is_empty());

        // Re-inserting three elements must never reuse the retired slot.
        let r2 = tree.mount_root(&view.clone().boxed(), &mut owner.element_owner_mut());
        let c1 = tree.insert(&view.clone().boxed(), r2, 0, &mut owner.element_owner_mut());
        let c2 = tree.insert(&view.boxed(), r2, 1, &mut owner.element_owner_mut());
        for id in [r2, c1, c2] {
            assert_ne!(
                id.index(),
                retired_slot,
                "retired slot {retired_slot} was reused for target={target}"
            );
        }
    }
}

#[test]
fn exhausted_wrapper_retires_while_keyed_descendant_stays_inactive_and_finalizes() {
    let mut tree = ElementTree::new();
    let mut owner = BuildOwner::new();
    let view = TestView {
        name: "node".into(),
    };
    let root = tree.mount_root(&view.clone().boxed(), &mut owner.element_owner_mut());
    let wrapper = tree.insert(
        &view.clone().boxed(),
        root,
        0,
        &mut owner.element_owner_mut(),
    );
    let keyed = tree.insert(
        &view.clone().boxed(),
        wrapper,
        0,
        &mut owner.element_owner_mut(),
    );
    let wrapper = seed_terminal_count(&mut tree, wrapper);
    let keyed = seed_terminal_count(&mut tree, keyed);
    tree.get_mut(root).expect("root").set_child_ids(&[wrapper]);
    tree.get_mut(wrapper)
        .expect("wrapper")
        .set_child_ids(&[keyed]);
    tree.get_mut(keyed).expect("keyed").parent = Some(wrapper);

    let key = ValueKey::new("k-exhausted");
    owner.register_global_key(&key, keyed);
    let index = tree.resolve_index(keyed).expect("keyed");
    tree.nodes.set_global_key(index, Box::new(key));

    tree.remove_subtree(
        wrapper,
        &mut owner.element_owner_mut(),
        SubtreeRemoval::DeactivateKeyed,
    );
    assert!(
        !tree.contains(wrapper),
        "exhausted unkeyed wrapper retired on deactivation"
    );
    assert!(
        tree.contains(keyed),
        "keyed descendant stays live and inactive until finalize"
    );

    assert!(tree.remove_finalized(keyed, &mut owner.element_owner_mut()));
    assert!(!tree.contains(keyed), "keyed slot retired on finalization");

    let fresh = tree.insert(&view.boxed(), root, 0, &mut owner.element_owner_mut());
    assert_ne!(fresh.index(), wrapper.index());
    assert_ne!(fresh.index(), keyed.index());
}

#[test]
fn an_element_id_of_another_tree_resolves_nowhere() {
    let mut tree_a = ElementTree::new();
    let mut owner_a = BuildOwner::new();
    let mut tree_b = ElementTree::new();
    let mut owner_b = BuildOwner::new();
    let wakes_b = Arc::new(AtomicUsize::new(0));
    {
        let wakes = Arc::clone(&wakes_b);
        owner_b.set_on_build_scheduled(move || {
            wakes.fetch_add(1, Ordering::Relaxed);
        });
    }

    let view = TestView {
        name: "node".into(),
    };
    let root_a = tree_a.mount_root(&view.clone().boxed(), &mut owner_a.element_owner_mut());
    let root_b = tree_b.mount_root(&view.clone().boxed(), &mut owner_b.element_owner_mut());
    let child_a = tree_a.insert(
        &view.clone().boxed(),
        root_a,
        0,
        &mut owner_a.element_owner_mut(),
    );
    let child_b = tree_b.insert(&view.boxed(), root_b, 0, &mut owner_b.element_owner_mut());

    // Both trees occupy slot 0 and slot 1 at the same count, under distinct seals.
    assert_eq!(root_a.index(), root_b.index());
    assert_eq!(child_a.index(), child_b.index());
    assert_ne!(root_a, root_b);
    assert_ne!(child_a, child_b);

    // Foreign ids resolve nowhere in ElementTree.
    assert!(!tree_b.contains(root_a));
    assert!(!tree_b.contains(child_a));
    assert!(tree_b.get(root_a).is_none());
    assert!(tree_b.get_mut(child_a).is_none());
    assert!(tree_b.take_element(child_a).is_none());
    assert!(!tree_b.remove(child_a, &mut owner_b.element_owner_mut()));
    assert!(!tree_b.remove_finalized(child_a, &mut owner_b.element_owner_mut()));

    // Foreign ids are rejected by BuildOwner by-id methods without spurious wakes.
    let wakes_before = wakes_b.load(Ordering::Relaxed);
    owner_b.schedule_build_for(child_a, 1, RebuildReason::ParentUpdate);
    assert_eq!(wakes_b.load(Ordering::Relaxed), wakes_before);
    assert!(!owner_b.has_dirty_elements());
    assert_eq!(owner_b.dirty_count(), 0);
    assert!(owner_b.pending_rebuild_reasons(child_a).is_none());

    let foreign_key = ValueKey::new("foreign-elem-key");
    owner_b.register_global_key(&foreign_key, child_a);
    assert_eq!(owner_b.element_for_global_key(&foreign_key), None);

    // Scheduling a foreign id at the same slot must not overwrite a live element's rebuild.
    owner_b.schedule_build_for(child_b, 1, RebuildReason::StateChange);
    assert!(owner_b.pending_rebuild_reasons(child_b).is_some());
    owner_b.schedule_build_for(child_a, 1, RebuildReason::ParentUpdate);
    let reasons = owner_b
        .pending_rebuild_reasons(child_b)
        .expect("live child_b rebuild must survive foreign schedule on same slot");
    assert!(reasons.contains(RebuildReason::StateChange));
    assert!(!reasons.contains(RebuildReason::ParentUpdate));

    // Fixture ids (seal 0) also resolve nowhere in a live tree or bound BuildOwner.
    let fixture = ElementId::fixture(child_b.index(), child_b.name().count());
    assert!(!tree_b.contains(fixture));
    assert!(tree_b.get(fixture).is_none());
    assert!(owner_b.pending_rebuild_reasons(fixture).is_none());

    // Live tree_b nodes remain untouched.
    assert!(tree_b.contains(root_b));
    assert!(tree_b.contains(child_b));

    // Named resolution maps SlotName back to this tree's own sealed id.
    assert_eq!(tree_a.named(child_a.name()), Some(child_a));
    assert_eq!(tree_b.named(child_b.name()), Some(child_b));
}
