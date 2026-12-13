//! Integration coverage for the semantics assembly walk.
//!
//! Exercises `PipelineOwner::run_semantics` through the real
//! pipeline (`RenderTester::run_to_semantics`) against small test-only
//! render objects that override `describe_semantics_configuration` /
//! `excludes_semantics_subtree` directly. The boundary-vs-merge distinction —
//! a naive `is_semantics_boundary() || has_been_annotated()` predicate, or a
//! boundary decision that ignores `is_merging_semantics_of_descendants`,
//! would leave a nested boundary child as its own node — is pinned by
//! `harness_merge_semantics_collapses_descendant_boundaries` in
//! `flui-objects/tests/render_object_harness.rs`.

use std::rc::Rc;
use std::sync::Arc;

use flui_foundation::RenderId;
use flui_foundation::geometry::{Offset, Point, Rect, Size};
use flui_foundation::{Leaf, Variable};
use flui_objects::{RenderFractionalTranslation, TranslationFraction};
use flui_rendering::{
    constraints::BoxConstraints,
    context::BoxLayoutContext,
    parent_data::BoxParentData,
    testing::{FrameRun, Probe, RenderTester, SceneHost, box_node, edit_render_object},
    traits::RenderBox,
};
use flui_semantics::{
    AccessibilityNodeId, SemanticsAction, SemanticsConfiguration, SemanticsNode, SemanticsRole,
    States,
};

pub(crate) fn nonfinite_reading_order_is_refused_before_publication() {
    use flui_semantics::SemanticsSortKey;
    for order in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        let mut config = SemanticsConfiguration::new();
        config.set_label("invalid ordering");
        config.set_sort_key(SemanticsSortKey::new(order));
        let result = RenderTester::mount(box_node(SemanticsLeaf {
            side: 20.0,
            configuration: Some(config),
            ..Default::default()
        }))
        .with_constraints(constraints())
        .with_semantics_enabled()
        .try_run_frame();
        let error = result.expect_err("nonfinite reading order must be refused");
        assert!(
            error
                .to_string()
                .contains("non-finite semantics sort order"),
            "{error}"
        );
    }
}

/// A panic in authored semantics code leaves the semantics phase, so a host
/// driving the phases that catches it keeps an owner that routes later marks
/// normally.
pub(crate) fn a_panicking_semantics_callback_leaves_the_phase() {
    #[derive(Debug)]
    struct Panicking;
    impl flui_foundation::inspect::Inspect for Panicking {
        fn kind(&self) -> &'static str {
            "Panicking"
        }

        fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
    }
    impl RenderBox for Panicking {
        type Arity = Leaf;
        type ParentData = BoxParentData;
        fn perform_layout(
            &mut self,
            ctx: &mut BoxLayoutContext<'_, Leaf, BoxParentData>,
        ) -> flui_rendering::RenderResult<Size> {
            Ok(ctx.constraints().constrain(Size::new(20.0, 20.0)))
        }
        fn describe_semantics_configuration(&self, _config: &mut SemanticsConfiguration) {
            std::panic::panic_any("semantics callback failed");
        }
    }
    let mut owner =
        flui_rendering::PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
    owner.set_semantics_update_callback(Rc::new(|_: &flui_semantics::TreeUpdate| {}));
    owner.set_root_render_object(Box::new(Panicking));
    owner.set_root_constraints(Some(constraints()));
    owner.set_semantics_enabled(true);
    owner.layout_pass().run_layout().expect("layout");
    owner.layout_pass().into_compositing().run_compositing();
    let mut scene = SceneHost::new();
    let (painted, _) = scene.drive(&mut owner, |owner, writer| {
        owner
            .layout_pass()
            .into_compositing()
            .into_paint()
            .run_paint(writer)
    });
    painted.expect("paint");
    let payload = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        owner
            .layout_pass()
            .into_compositing()
            .into_paint()
            .into_semantics()
            .run_semantics()
    }))
    .expect_err("the callback's panic propagates");
    assert_eq!(
        payload.downcast_ref::<&str>(),
        Some(&"semantics callback failed")
    );
    assert!(
        !owner.is_assembling_semantics(),
        "the semantics phase is left on unwind"
    );
}

/// The wake after enabling semantics, or the owner's teardown on disabling,
/// panics: the transition is already committed, so the root's first assembly
/// is queued and announced, and the panic reaches the caller.
pub(crate) fn a_failing_semantics_transition_keeps_it() {
    use parking_lot::Mutex;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    /// Panics as it is destroyed while armed.
    struct PanicsOnDrop(Arc<AtomicBool>);
    impl Drop for PanicsOnDrop {
        fn drop(&mut self) {
            if self.0.swap(false, Ordering::SeqCst) {
                std::panic::panic_any("teardown failed");
            }
        }
    }

    /// A leaf whose tap action captures a value that panics as it is
    /// destroyed while `armed`.
    #[derive(Debug)]
    struct ActionLeaf(Arc<AtomicBool>);
    impl flui_foundation::inspect::Inspect for ActionLeaf {
        fn kind(&self) -> &'static str {
            "ActionLeaf"
        }

        fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
    }
    impl RenderBox for ActionLeaf {
        type Arity = Leaf;
        type ParentData = BoxParentData;
        fn perform_layout(
            &mut self,
            ctx: &mut BoxLayoutContext<'_, Leaf, BoxParentData>,
        ) -> flui_rendering::RenderResult<Size> {
            Ok(ctx.constraints().constrain(Size::new(20.0, 20.0)))
        }
        fn describe_semantics_configuration(&self, config: &mut SemanticsConfiguration) {
            config.set_label("root");
            let capture = PanicsOnDrop(Arc::clone(&self.0));
            config.add_action(
                SemanticsAction::Click,
                std::rc::Rc::new(move |_| {
                    let _ = &capture;
                }),
            );
        }
    }

    /// An owner that painted one frame with semantics off and has nothing
    /// left to do, publishing its semantics updates' sizes into the returned
    /// list.
    fn painted(
        teardown: &Arc<AtomicBool>,
        scene: &mut SceneHost,
    ) -> (flui_rendering::PipelineOwner, Arc<Mutex<Vec<usize>>>) {
        let published = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&published);
        let mut owner =
            flui_rendering::PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
        owner.set_semantics_update_callback(Rc::new(move |update: &flui_semantics::TreeUpdate| {
            sink.lock().push(update.nodes.len());
        }));
        owner.set_root_render_object(Box::new(ActionLeaf(Arc::clone(teardown))));
        owner.set_root_constraints(Some(constraints()));
        let frame = scene.run_frame(&mut owner);
        frame.expect("the first frame paints");
        assert!(
            !owner.has_dirty_nodes(),
            "the first frame left nothing to do"
        );
        (owner, published)
    }

    fn counter(
        owner: &mut flui_rendering::PipelineOwner,
        panics: Option<&'static str>,
    ) -> Arc<AtomicUsize> {
        let count = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&count);
        owner.set_on_need_visual_update(move || {
            counted.fetch_add(1, Ordering::SeqCst);
            if let Some(message) = panics {
                std::panic::panic_any(message);
            }
        });
        count
    }

    for wake_panics in [false, true] {
        let mut scene = SceneHost::new();
        let (mut owner, published) = painted(&Arc::new(AtomicBool::new(false)), &mut scene);
        let wakes = counter(&mut owner, wake_panics.then_some("wake failed"));
        let enabled = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            owner.set_semantics_enabled(true);
        }));
        match (enabled, wake_panics) {
            (Ok(()), false) => {}
            (Err(payload), true) => assert_eq!(
                flui_foundation::panic::payload_text(payload.as_ref()),
                Some("wake failed"),
                "the wake's panic reaches the caller"
            ),
            _ => panic!("the wake's panic reaches the caller exactly when the wake panics"),
        }
        assert!(owner.semantics_enabled(), "semantics stays enabled");
        assert!(
            owner.has_dirty_nodes(),
            "the root's first assembly is queued before the wake runs"
        );
        assert_eq!(
            wakes.load(Ordering::SeqCst),
            1,
            "the queued assembly is announced"
        );

        let _ = counter(&mut owner, None);
        let frame = scene.run_frame(&mut owner);
        frame.expect("the next frame runs");
        assert!(
            published.lock().last().is_some_and(|nodes| *nodes > 0),
            "the next frame publishes the first semantics tree"
        );
    }

    let teardown = Arc::new(AtomicBool::new(false));
    let mut scene = SceneHost::new();
    let (mut owner, _) = painted(&teardown, &mut scene);
    owner.set_semantics_enabled(true);
    let frame = scene.run_frame(&mut owner);
    frame.expect("the frame assembles semantics");
    teardown.store(true, Ordering::SeqCst);
    let payload = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        owner.set_semantics_enabled(false);
    }))
    .expect_err("the teardown's panic reaches the caller");
    assert_eq!(
        flui_foundation::panic::payload_text(payload.as_ref()),
        Some("teardown failed")
    );
    assert!(!owner.semantics_enabled(), "semantics stays disabled");
}

/// A root that leaves the root slot takes the semantics nodes it built with it at the next
/// frame, whether it is removed or replaced: neither leaves a node marked, and a tree kept past
/// it would publish to assistive technology what the window no longer shows. The stale tree is
/// work the next frame owes until that frame removes it.
pub(crate) fn a_removed_root_empties_the_semantics_tree() {
    let mut scene = SceneHost::new();
    let mut owner =
        flui_rendering::PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
    owner.set_semantics_enabled(true);
    let leaf = |label: &'static str| {
        Box::new(SemanticsLeaf {
            side: 20.0,
            configuration: Some(labelled(label)),
            ..Default::default()
        })
    };
    let labels = |owner: &flui_rendering::PipelineOwner| -> Vec<String> {
        owner
            .semantics_owner()
            .expect("semantics is enabled")
            .tree()
            .iter()
            .filter_map(|(_, node)| node.label().map(str::to_owned))
            .collect()
    };
    let root = owner.set_root_render_object(leaf("first"));
    owner.set_root_constraints(Some(constraints()));
    scene.run_frame(&mut owner).expect("the first frame runs");
    assert_eq!(labels(&owner), ["first"]);
    assert!(!owner.has_stale_semantics());

    owner.remove_render_object(root);
    assert!(
        owner.has_stale_semantics(),
        "the removed root's nodes are owed to the next frame"
    );
    scene
        .run_frame(&mut owner)
        .expect("the frame after the removal runs");
    assert_eq!(owner.root_id(), None);
    assert_eq!(
        owner
            .semantics_owner()
            .expect("semantics is enabled")
            .tree()
            .len(),
        0,
        "no node outlives the root it described"
    );

    owner.set_root_render_object(leaf("second"));
    scene
        .run_frame(&mut owner)
        .expect("the new root's frame runs");
    assert_eq!(labels(&owner), ["second"]);
    assert!(
        !owner.has_stale_semantics(),
        "the frame that removed the old tree settled what the removal owed"
    );

    owner.set_root_render_object(leaf("third"));
    assert!(
        owner.has_stale_semantics(),
        "a replaced root's nodes are owed to the next frame"
    );
    scene
        .run_frame(&mut owner)
        .expect("the replacing frame runs");
    assert_eq!(labels(&owner), ["third"]);
    assert!(!owner.has_stale_semantics());

    // A detach of the root that the same batch reattaches brings back the root that built
    // the tree, so nothing is owed.
    let third = owner.root_id().expect("the third root is in the slot");
    let token = owner
        .detach_render_subtrees(&[third])
        .expect("the root detaches");
    assert!(
        owner.has_stale_semantics(),
        "a detached root's nodes are stale"
    );
    owner
        .attach_render_subtrees(token)
        .expect("the root reattaches");
    assert_eq!(owner.root_id(), Some(third));
    assert!(
        !owner.has_stale_semantics(),
        "the reattached root still owns the tree it built"
    );
    owner.set_root_id(Some(third));
    assert!(
        !owner.has_stale_semantics(),
        "setting the root the slot already holds owes nothing"
    );

    // Clearing the slot by id is a root that leaves it too.
    owner.set_root_id(None);
    assert!(owner.has_stale_semantics());
    scene
        .run_frame(&mut owner)
        .expect("the frame after the slot is cleared runs");
    assert_eq!(
        owner
            .semantics_owner()
            .expect("semantics is enabled")
            .tree()
            .len(),
        0
    );

    // A root that leaves before any frame assembled its nodes leaves an empty tree, which owes
    // nothing.
    owner.set_root_id(Some(third));
    owner.set_root_id(None);
    assert!(!owner.has_stale_semantics(), "an empty tree is not stale");
}

/// The pass after a root left the slot assembles the whole tree afresh, once: the next pass,
/// after one leaf's label changed, re-assembles only that leaf's group and grafts it in its slot.
///
/// Fails if the pass after the root left plans grafts over the nodes the old root built or
/// assembles nothing, if the vacated root outlives the pass that served it so the next pass
/// rebuilds the tree, or if a small edit falls back to the whole-tree rebuild.
pub(crate) fn a_vacated_root_assembles_afresh_once_and_the_next_edit_grafts() {
    use flui_rendering::pipeline::SemanticsAssemblyKind;
    const GROUPS: usize = 4;
    let mut tree = box_node(SemanticsContainer::default().with_boundary()).label("root");
    for _ in 0..GROUPS {
        tree = tree.child(
            box_node(SemanticsContainer::default().with_boundary()).child(box_node(
                SemanticsLeaf {
                    side: 4.0,
                    boundary: true,
                    label: Some("leaf"),
                    ..Default::default()
                },
            )),
        );
    }
    let mut run = RenderTester::mount(tree)
        .with_constraints(constraints())
        .with_semantics_enabled()
        .run_frame();
    let assembled = |run: &FrameRun| {
        run.owner()
            .last_semantics_assembly()
            .map(|assembly| (assembly.kind, assembly.nodes))
    };
    let tree_len = |run: &FrameRun| {
        run.owner()
            .semantics_owner()
            .expect("semantics is enabled")
            .tree()
            .len()
    };
    let whole = tree_len(&run);
    assert_eq!(whole, 1 + 2 * GROUPS, "the root, each group and each leaf");

    let root = run.id("root");
    run.owner_mut().set_root_id(None);
    run.owner_mut().set_root_id(Some(root));
    assert!(
        run.owner().has_stale_semantics(),
        "the nodes are the vacated root's"
    );
    run.pump();
    assert_eq!(
        assembled(&run),
        Some((SemanticsAssemblyKind::WholeTree, whole)),
        "the pass after the root left assembles the whole tree afresh"
    );
    assert!(!run.owner().has_stale_semantics());

    let group = run.owner().render_tree().children(root)[0];
    let leaf = run.owner().render_tree().children(group)[0];
    edit_render_object::<SemanticsLeaf, _>(run.owner_mut(), leaf, |leaf| {
        leaf.label = Some("edited");
    });
    run.owner_mut().mark_needs_semantics(leaf);
    run.pump();
    assert_eq!(
        assembled(&run),
        Some((
            SemanticsAssemblyKind::Grafts {
                anchors: 1,
                placed: 0
            },
            2
        )),
        "the next edit re-assembles the leaf's group alone, grafted in its slot"
    );
    assert_eq!(tree_len(&run), whole, "the graft keeps every other node");
}

/// Each graft pass plans from its own marks: the sets and lists the plan keeps between passes
/// start empty, so the edit of one group re-assembles that group alone however many groups the
/// passes before it grafted, and an anchor inside another anchor's subtree is covered by it.
///
/// Fails if a pass plans over the last pass's marks, anchors or survivors (each edit would
/// re-assemble every group edited before it), or if an anchor under another one is assembled
/// as a graft of its own.
pub(crate) fn a_graft_pass_plans_from_its_own_marks_alone() {
    use flui_rendering::pipeline::SemanticsAssemblyKind;
    const GROUPS: usize = 4;
    let mut tree = box_node(SemanticsContainer::default().with_boundary()).label("root");
    for _ in 0..GROUPS {
        tree = tree.child(
            box_node(SemanticsContainer::default().with_boundary()).child(box_node(
                SemanticsLeaf {
                    side: 4.0,
                    boundary: true,
                    label: Some("leaf"),
                    ..Default::default()
                },
            )),
        );
    }
    let mut run = RenderTester::mount(tree)
        .with_constraints(constraints())
        .with_semantics_enabled()
        .run_frame();
    let whole = 1 + 2 * GROUPS;
    let root = run.id("root");
    let groups = run.owner().render_tree().children(root).to_vec();
    let leaf_of = |run: &FrameRun, group: RenderId| run.owner().render_tree().children(group)[0];

    for (edit, &group) in groups.iter().enumerate() {
        let leaf = leaf_of(&run, group);
        edit_render_object::<SemanticsLeaf, _>(run.owner_mut(), leaf, |leaf| {
            leaf.label = Some(if edit % 2 == 0 { "edited" } else { "leaf" });
        });
        run.owner_mut().mark_needs_semantics(leaf);
        run.pump();
        let assembly = run
            .owner()
            .last_semantics_assembly()
            .expect("the edit ran a semantics pass");
        assert_eq!(
            (assembly.kind, assembly.nodes),
            (
                SemanticsAssemblyKind::Grafts {
                    anchors: 1,
                    placed: 0
                },
                2
            ),
            "edit {edit} re-assembles its own group alone"
        );
    }

    // The first leaf's anchor is its group; the second group's anchor is the root, which
    // holds the first group, so the pass re-assembles the root alone.
    let leaf = leaf_of(&run, groups[0]);
    run.owner_mut().mark_needs_semantics(leaf);
    run.owner_mut().mark_needs_semantics(groups[1]);
    run.pump();
    let assembly = run
        .owner()
        .last_semantics_assembly()
        .expect("the marks ran a semantics pass");
    assert_eq!(
        (assembly.kind, assembly.nodes),
        (
            SemanticsAssemblyKind::Grafts {
                anchors: 1,
                placed: 0
            },
            whole
        ),
        "the group's anchor inside the root's subtree is covered by the root's graft"
    );
}

/// A graft whose subtree holds a set is refused for the whole tree, and the check that refused
/// it leaves nothing behind: the next edit, in a group with no set, grafts. An edit that gives a
/// node a set is refused too, since the set's members are counted across the graft's edge.
///
/// Fails if the collection check starts from the nodes a refused check had yet to look at (the
/// next edit would meet the first group's sets and rebuild the whole tree), or if a graft that
/// builds a new set is committed.
pub(crate) fn a_refused_collection_check_leaves_the_next_graft_alone() {
    use flui_rendering::pipeline::SemanticsAssemblyKind;
    use flui_semantics::SetSize;
    fn set(label: &'static str) -> SemanticsLeaf {
        let mut configuration = SemanticsConfiguration::new();
        configuration.set_label(label);
        configuration.set_size_of_set(SetSize::Known(2));
        SemanticsLeaf {
            side: 4.0,
            boundary: true,
            configuration: Some(configuration),
            ..Default::default()
        }
    }
    // The first group holds a set beside a container that holds another, so a check that stops
    // at either still has the other to look at.
    let tree = box_node(SemanticsContainer::default().with_boundary())
        .label("root")
        .child(
            box_node(SemanticsContainer::default().with_boundary())
                .label("sets")
                .child(
                    box_node(SemanticsContainer::default().with_boundary())
                        .label("holder")
                        .child(box_node(set("inner"))),
                )
                .child(box_node(set("outer"))),
        )
        .child(
            box_node(SemanticsContainer::default().with_boundary()).child(
                box_node(SemanticsLeaf {
                    side: 4.0,
                    boundary: true,
                    label: Some("plain"),
                    ..Default::default()
                })
                .label("plain"),
            ),
        );
    let mut run = RenderTester::mount(tree)
        .with_constraints(constraints())
        .with_semantics_enabled()
        .run_frame();
    let kind = |run: &FrameRun| {
        run.owner()
            .last_semantics_assembly()
            .expect("the mark ran a semantics pass")
            .kind
    };

    let holder = run.id("holder");
    run.owner_mut().mark_needs_semantics(holder);
    run.pump();
    assert_eq!(
        kind(&run),
        SemanticsAssemblyKind::WholeTree,
        "a graft over the first group's sets is refused"
    );

    let plain = run.id("plain");
    edit_render_object::<SemanticsLeaf, _>(run.owner_mut(), plain, |leaf| {
        leaf.label = Some("edited");
    });
    run.owner_mut().mark_needs_semantics(plain);
    run.pump();
    assert_eq!(
        kind(&run),
        SemanticsAssemblyKind::Grafts {
            anchors: 1,
            placed: 0
        },
        "the edit in the group with no set grafts"
    );

    edit_render_object::<SemanticsLeaf, _>(run.owner_mut(), plain, |leaf| {
        let mut configuration = SemanticsConfiguration::new();
        configuration.set_label("now a set");
        configuration.set_size_of_set(SetSize::Known(1));
        leaf.configuration = Some(configuration);
    });
    run.owner_mut().mark_needs_semantics(plain);
    run.pump();
    assert_eq!(
        kind(&run),
        SemanticsAssemblyKind::WholeTree,
        "a graft that builds a new set is refused"
    );
}

/// A field the pass rebuilds forgets the runs it no longer has: the run that stays keeps its
/// identity, and a run that leaves and comes back takes a new one (ADR-0204).
///
/// Fails if the pass stops recording which fields it rebuilt while runs are kept, so a run
/// that left keeps its identity and hands the old one back when it returns.
pub(crate) fn a_rebuilt_field_forgets_the_runs_it_no_longer_has() {
    use flui_foundation::TextDirection;
    use flui_semantics::{TextContent, TextRun, TextRunParts};
    fn field(lines: &[&str]) -> SemanticsLeaf {
        let mut start = 0;
        let mut runs = Vec::new();
        for (line, text) in lines.iter().enumerate() {
            let top = 10.0 * f64::from(u8::try_from(line).expect("a few lines"));
            let mut parts = TextRunParts::new(
                text,
                start,
                line,
                TextDirection::Ltr,
                semantics_rect(0.0, top, 40.0, 10.0),
            );
            // One byte and ten pixels to a character: the lines are ASCII.
            parts.character_lengths = vec![1; text.len()];
            parts.character_positions = (0..text.len()).map(|at| 10.0 * at as f32).collect();
            parts.character_widths = vec![10.0; text.len()];
            runs.push(TextRun::try_new(parts).expect("a run of plain text"));
            start += text.len();
        }
        let mut configuration = SemanticsConfiguration::new();
        configuration.set_label(lines.concat());
        configuration.set_text_content(TextContent::try_new(runs).expect("contiguous runs"));
        SemanticsLeaf {
            side: 40.0,
            boundary: true,
            configuration: Some(configuration),
            ..Default::default()
        }
    }
    let tree = box_node(SemanticsContainer::default().with_boundary())
        .label("root")
        .child(box_node(field(&["one", "two"])).label("field"));
    let mut run = RenderTester::mount(tree)
        .with_constraints(constraints())
        .with_semantics_enabled()
        .run_frame();
    let identities = |run: &FrameRun| -> Vec<AccessibilityNodeId> {
        let owner = run.owner().semantics_owner().expect("semantics enabled");
        owner
            .tree()
            .iter()
            .find_map(|(_, node)| node.config().text_content()?.run_identities())
            .expect("the field publishes its runs")
            .to_vec()
    };
    let first = identities(&run);
    assert_eq!(first.len(), 2, "one identity per run");

    let field_id = run.id("field");
    let mut edit = |run: &mut FrameRun, lines: &[&str]| {
        let edited = field(lines);
        edit_render_object::<SemanticsLeaf, _>(run.owner_mut(), field_id, |leaf| {
            leaf.configuration = edited.configuration;
        });
        run.owner_mut().mark_needs_semantics(field_id);
        run.pump();
    };
    edit(&mut run, &["one"]);
    assert_eq!(
        identities(&run),
        first[..1],
        "the run that stays keeps its identity"
    );

    edit(&mut run, &["one", "two"]);
    let again = identities(&run);
    assert_eq!(again[0], first[0]);
    assert_ne!(
        again[1], first[1],
        "a run that left and came back is a new run"
    );
}

/// A subtree that moves while nothing it describes changes is placed: the pass re-assembles the
/// semantics node inside it in its own slot, not the node above the move.
///
/// Fails if a move falls back to an ordinary mark, which re-assembles the root's whole tree
/// through the anchor above the moved node, or if the placement is not committed.
pub(crate) fn a_moved_subtree_is_placed_in_its_slot_without_its_parent() {
    use flui_rendering::pipeline::SemanticsAssemblyKind;
    const GROUPS: usize = 3;
    let group = || {
        box_node(
            SemanticsContainer::default()
                .with_boundary()
                .with_side(50.0),
        )
        .child(box_node(SemanticsLeaf {
            side: 4.0,
            boundary: true,
            label: Some("leaf"),
            ..Default::default()
        }))
    };
    let mut tree = box_node(SemanticsContainer::default().with_boundary())
        .label("root")
        // Forms no semantics node: it only translates the group under it at paint time.
        .child(
            box_node(RenderFractionalTranslation::translated(TranslationFraction::new(
                0.0, 0.0,
            )))
                .label("shift")
                .child(group().label("moved")),
        );
    for _ in 1..GROUPS {
        tree = tree.child(group());
    }
    let mut run = RenderTester::mount(tree)
        .with_constraints(constraints())
        .with_semantics_enabled()
        .run_frame();
    let whole = run
        .owner()
        .semantics_owner()
        .expect("semantics is enabled")
        .tree()
        .len();
    assert_eq!(whole, 1 + 2 * GROUPS, "the root, each group and each leaf");
    let moved = run.id("moved");
    let placement = |run: &FrameRun| {
        let tree = run
            .owner()
            .semantics_owner()
            .expect("semantics is enabled")
            .tree();
        let node = tree
            .find_by_accessibility_id(accessibility_id(moved))
            .and_then(|sid| tree.get(sid))
            .expect("the moved group forms a semantics node");
        (node.rect(), node.transform().copied())
    };
    let before = placement(&run);

    let shift = run.id("shift");
    flui_rendering::testing::update_render_object::<RenderFractionalTranslation>(
        run.owner_mut(),
        shift,
        |translation| translation.set_translation(TranslationFraction::new(0.1, 0.1)),
    );
    run.pump();
    assert_eq!(
        run.owner()
            .last_semantics_assembly()
            .map(|assembly| (assembly.kind, assembly.nodes)),
        Some((
            SemanticsAssemblyKind::Grafts {
                anchors: 1,
                placed: 1
            },
            2
        )),
        "the pass re-assembles the moved group and its leaf in the group's slot"
    );
    assert_ne!(placement(&run), before, "the group moved");
    assert_eq!(
        run.owner()
            .semantics_owner()
            .expect("semantics is enabled")
            .tree()
            .len(),
        whole,
        "the placement keeps every other node"
    );
}

/// A fixed-size leaf that reports a configurable `SemanticsConfiguration`.
///
/// Stands in for a `Semantics`/button-like leaf widget — the real
/// `RenderSemanticsAnnotations` is not built yet.
#[derive(Debug, Default)]
struct SemanticsLeaf {
    side: f64,
    configuration: Option<SemanticsConfiguration>,
    label: Option<&'static str>,
    button: bool,
    boundary: bool,
    tap_action: bool,
    block_user_actions: bool,
    role: Option<SemanticsRole>,
}

impl SemanticsLeaf {
    fn new(side: f64) -> Self {
        Self {
            side,
            ..Default::default()
        }
    }

    fn with_label(mut self, label: &'static str) -> Self {
        self.label = Some(label);
        self
    }

    fn with_button(mut self) -> Self {
        self.button = true;
        self
    }

    /// Declares this leaf its own semantics boundary — simulates a nested
    /// `container: true` `Semantics` widget (or another accidental
    /// boundary) appearing *inside* a `MergeSemantics` subtree.
    fn with_boundary(mut self) -> Self {
        self.boundary = true;
        self
    }
}

impl flui_foundation::inspect::Inspect for SemanticsLeaf {
    fn kind(&self) -> &'static str {
        "SemanticsLeaf"
    }

    fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
}

impl RenderBox for SemanticsLeaf {
    type Arity = Leaf;
    type ParentData = BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Leaf, BoxParentData>,
    ) -> flui_rendering::RenderResult<Size> {
        Ok(ctx.constraints().constrain(Size::new(self.side, self.side)))
    }

    fn describe_semantics_configuration(&self, config: &mut SemanticsConfiguration) {
        if let Some(configuration) = &self.configuration {
            *config = configuration.clone();
        }
        if self.boundary {
            config.set_semantics_boundary(true);
        }
        if let Some(label) = self.label {
            config.set_label(label);
        }
        if self.button {
            config.set_role(SemanticsRole::Button);
        }
        if self.tap_action {
            config.add_action(SemanticsAction::Click, std::rc::Rc::new(|_| {}));
        }
        if self.block_user_actions {
            config.set_blocks_user_actions(true);
        }
        if let Some(role) = self.role {
            config.set_role(role);
        }
    }
}

/// A pass-through container (`Variable` arity) standing in for the
/// not-yet-built `RenderMergeSemantics` / `RenderExcludeSemantics`:
/// it can declare itself a semantics boundary, a
/// merge-descendants boundary, or an excluded subtree, purely to exercise
/// the assembly walk's boundary/merge decisions.
#[derive(Debug, Default)]
struct SemanticsContainer {
    configuration: Option<SemanticsConfiguration>,
    boundary: bool,
    explicit_child_nodes: bool,
    merging_descendants: bool,
    excludes_subtree: bool,
    block_user_actions: bool,
    side: Option<f64>,
    child_offset: Option<Offset>,
    semantics_clip: Option<Rect<f64>>,
    paint_clip: Option<Rect<f64>>,
}

impl SemanticsContainer {
    /// `RenderMergeSemantics` parity: `isSemanticBoundary = true` and
    /// `isMergingSemanticsOfDescendants = true`.
    fn merge_semantics() -> Self {
        Self {
            boundary: true,
            merging_descendants: true,
            ..Default::default()
        }
    }

    fn with_configuration(mut self, configuration: SemanticsConfiguration) -> Self {
        self.configuration = Some(configuration);
        self
    }

    fn with_boundary(mut self) -> Self {
        self.boundary = true;
        self
    }

    fn with_explicit_child_nodes(mut self, value: bool) -> Self {
        self.explicit_child_nodes = value;
        self
    }

    fn with_side(mut self, side: f64) -> Self {
        self.side = Some(side);
        self
    }

    fn with_child_offset(mut self, dx: f64, dy: f64) -> Self {
        self.child_offset = Some(Offset::new(dx, dy));
        self
    }

    /// Reported from `describe_semantics_clip`, in this node's coordinates.
    fn with_semantics_clip(mut self, top: f64, bottom: f64) -> Self {
        self.semantics_clip = Some(Rect::from_ltrb(0.0, top, 200.0, bottom));
        self
    }

    /// `RenderExcludeSemantics` parity: drops the child subtree from the
    /// walk without itself becoming a boundary.
    fn exclude_semantics() -> Self {
        Self {
            excludes_subtree: true,
            ..Default::default()
        }
    }
}

impl flui_foundation::inspect::Inspect for SemanticsContainer {
    fn kind(&self) -> &'static str {
        "SemanticsContainer"
    }

    fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
}

impl RenderBox for SemanticsContainer {
    type Arity = Variable;
    type ParentData = BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Variable, BoxParentData>,
    ) -> flui_rendering::RenderResult<Size> {
        Ok({
            let constraints = *ctx.constraints();
            for i in 0..ctx.child_count() {
                ctx.layout_child(i, constraints.loosen())?;
                ctx.position_child(i, self.child_offset.unwrap_or(Offset::ZERO));
            }
            self.side.map_or_else(
                || constraints.biggest(),
                |side| constraints.constrain(Size::new(side, side)),
            )
        })
    }

    fn describe_semantics_configuration(&self, config: &mut SemanticsConfiguration) {
        if let Some(configuration) = &self.configuration {
            *config = configuration.clone();
        }
        if self.boundary {
            config.set_semantics_boundary(true);
        }
        if self.explicit_child_nodes {
            config.set_explicit_child_nodes(true);
        }
        if self.merging_descendants {
            config.set_merging_semantics_of_descendants(true);
        }
        if self.block_user_actions {
            config.set_blocks_user_actions(true);
        }
    }

    fn excludes_semantics_subtree(&self) -> bool {
        self.excludes_subtree
    }

    fn describe_semantics_clip(
        &self,
        _child_slot: usize,
        _size: Size,
    ) -> Option<flui_rendering::traits::SemanticsClip> {
        self.semantics_clip
            .map(flui_rendering::traits::SemanticsClip::Bounds)
    }

    fn describe_approximate_paint_clip(
        &self,
        _child_slot: usize,
        _size: Size,
    ) -> Option<Rect<f64>> {
        self.paint_clip
    }
}

fn constraints() -> BoxConstraints {
    BoxConstraints::new(0.0, 200.0, 0.0, 200.0)
}

/// The assembled tree as the owner holds it, in render preorder, keyed by the
/// stable identities it publishes under.
struct Published {
    root: AccessibilityNodeId,
    nodes: Vec<PublishedNode>,
}

impl Published {
    fn root(&self) -> AccessibilityNodeId {
        self.root
    }

    fn nodes(&self) -> &[PublishedNode] {
        &self.nodes
    }

    fn node(&self, id: AccessibilityNodeId) -> Option<&PublishedNode> {
        self.nodes.iter().find(|node| node.id == id)
    }
}

/// One assembled node: its identity, its edges and the payload a test pins.
struct PublishedNode {
    id: AccessibilityNodeId,
    parent: Option<AccessibilityNodeId>,
    children: Vec<AccessibilityNodeId>,
    label: Option<String>,
    role: SemanticsRole,
    states: States,
    actions: u64,
    rect: Rect<f64>,
}

impl PublishedNode {
    fn id(&self) -> AccessibilityNodeId {
        self.id
    }
    fn parent(&self) -> Option<AccessibilityNodeId> {
        self.parent
    }
    fn children(&self) -> &[AccessibilityNodeId] {
        &self.children
    }
    fn label(&self) -> Option<&str> {
        self.label.as_deref()
    }
    fn role(&self) -> SemanticsRole {
        self.role
    }
    fn states(&self) -> States {
        self.states
    }
    fn actions(&self) -> u64 {
        self.actions
    }
    fn rect(&self) -> Rect<f64> {
        self.rect
    }
}

fn snapshot(run: &FrameRun) -> Published {
    let owner = run
        .owner()
        .semantics_owner()
        .expect("semantics must remain enabled");
    let tree = owner.tree();
    let identity = |sid| {
        tree.get(sid)
            .and_then(SemanticsNode::accessibility_id)
            .expect("rendering assembly must assign every semantics boundary a stable identity")
    };
    let root_sid = tree.root().expect("an assembled tree is rooted");
    let mut nodes = Vec::new();
    let mut pending = vec![(root_sid, None)];
    while let Some((sid, parent)) = pending.pop() {
        let node = tree.get(sid).expect("a child of a live node is live");
        let id = identity(sid);
        pending.extend(node.children().iter().rev().map(|&child| (child, Some(id))));
        nodes.push(PublishedNode {
            id,
            parent,
            children: node
                .children()
                .iter()
                .map(|&child| identity(child))
                .collect(),
            label: node.config().label().map(str::to_owned),
            role: node.config().role(),
            states: *node.config().states(),
            actions: node.config().effective_actions_as_bits(),
            rect: node.rect(),
        });
    }
    Published {
        root: identity(root_sid),
        nodes,
    }
}

fn accessibility_id(render_id: RenderId) -> AccessibilityNodeId {
    render_id.into()
}

fn semantics_rect(x: f64, y: f64, width: f64, height: f64) -> Rect<f64> {
    Rect::from_origin_size(Point::new(x, y), Size::new(width, height))
}

fn assert_snapshot_preorder(snapshot: &Published, expected: &[AccessibilityNodeId]) {
    let (&expected_root, _) = expected
        .split_first()
        .expect("a complete semantics snapshot always has a root");
    assert_eq!(
        snapshot.root(),
        expected_root,
        "wrong snapshot root identity"
    );
    assert_eq!(
        snapshot.nodes().len(),
        expected.len(),
        "snapshot must contain exactly the expected semantics nodes",
    );
    assert_eq!(
        snapshot
            .nodes()
            .iter()
            .map(PublishedNode::id)
            .collect::<Vec<_>>(),
        expected,
        "snapshot nodes must remain in deterministic render preorder",
    );
}

// The test oracle names each independently observable node field explicitly.
#[expect(
    clippy::too_many_arguments,
    reason = "the oracle names each independently observable node field"
)]
fn assert_snapshot_node(
    snapshot: &Published,
    id: AccessibilityNodeId,
    parent: Option<AccessibilityNodeId>,
    children: &[AccessibilityNodeId],
    label: Option<&str>,
    role: SemanticsRole,
    states: States,
    actions: u64,
    rect: Rect<f64>,
) {
    let node = snapshot
        .node(id)
        .expect("every expected accessibility identity must resolve");
    assert_eq!(node.parent(), parent, "wrong parent for {id}");
    assert_eq!(node.children(), children, "wrong children for {id}");
    assert_eq!(node.label(), label, "wrong label payload for {id}");
    assert_eq!(node.role(), role, "wrong role payload for {id}");
    assert_eq!(node.states(), states, "wrong state payload for {id}");
    assert_eq!(node.actions(), actions, "wrong action payload for {id}");
    assert_eq!(node.rect(), rect, "wrong source geometry for {id}");
}

// ============================================================================
// Disabled semantics: no owner is created lazily.
// ============================================================================

// ============================================================================
// A labeled leaf becomes exactly one SemanticsNode with the right label.
// ============================================================================

// ============================================================================
// MergeSemantics-equivalent collapses its whole subtree into one node.
// ============================================================================

pub(crate) fn merge_semantics_boundary_collapses_plain_children_into_one_node() {
    let run = RenderTester::mount(
        box_node(SemanticsContainer::merge_semantics())
            .child(box_node(SemanticsLeaf::new(20.0).with_label("Alpha")))
            .child(box_node(
                SemanticsLeaf::new(20.0).with_label("Beta").with_button(),
            )),
    )
    .with_constraints(constraints())
    .with_semantics_enabled()
    .run_to_semantics();

    let owner = run.semantics_owner().expect("semantics enabled");
    let root_id = owner.root().expect("merge boundary forms the root node");
    let node = owner.get(root_id).expect("root id must resolve");

    assert_eq!(
        owner.tree().len(),
        1,
        "is_merging_semantics_of_descendants must collapse both children \
         into the boundary's single node — neither leaf gets its own \
         SemanticsNode",
    );
    assert_eq!(node.children(), []);
    assert_eq!(
        node.config().role(),
        SemanticsRole::Button,
        "Beta's button flag absorbs up into the merged node",
    );
    let label = node.label().expect("merged label present");
    assert!(
        label.contains("Alpha") && label.contains("Beta"),
        "both descendants' labels absorb into the single merged node, got {label:?}",
    );
}

/// A merge inside a merge keeps its own node: a card that merges its content
/// still lets a screen reader stop on the tile inside it, which merges its own
/// label and button into one node (ADR-0206, decision 4).
pub(crate) fn nested_merge_semantics_keeps_its_own_node() {
    let run = RenderTester::mount(
        box_node(SemanticsContainer::merge_semantics())
            .child(box_node(SemanticsLeaf::new(20.0).with_label("Card")))
            .child(
                box_node(SemanticsContainer::merge_semantics())
                    .child(box_node(SemanticsLeaf::new(20.0).with_label("Tile")))
                    .child(box_node(
                        SemanticsLeaf::new(20.0).with_label("Open").with_button(),
                    )),
            ),
    )
    .with_constraints(constraints())
    .with_semantics_enabled()
    .run_to_semantics();

    let owner = run.semantics_owner().expect("semantics enabled");
    let root = owner
        .get(owner.root().expect("the outer merge forms the root"))
        .expect("root id must resolve");
    assert_eq!(
        owner.tree().len(),
        2,
        "the outer and the inner merge, nothing else"
    );
    assert_eq!(root.label(), Some("Card"));
    assert_ne!(
        root.config().role(),
        SemanticsRole::Button,
        "the tile's button stays in the tile"
    );

    let [tile] = root.children() else {
        panic!("the inner merge is the outer node's one child");
    };
    let tile = owner.get(*tile).expect("child id must resolve");
    assert_eq!(tile.config().role(), SemanticsRole::Button);
    let label = tile.label().expect("merged tile label");
    assert!(
        label.contains("Tile") && label.contains("Open"),
        "{label:?}"
    );
}

/// A configuration naming its node, with `label` when one is given.
fn identified(identifier: &str, label: Option<&str>) -> SemanticsConfiguration {
    let mut config = SemanticsConfiguration::new();
    config.set_identifier(identifier);
    if let Some(label) = label {
        config.set_label(label);
    }
    config
}
/// An identifier names the node its configuration forms or joins
/// (ADR-0407): a boundary keeps its own, a contributor absorbed into its
/// ancestor names that ancestor when it has none, a merged parent keeps its
/// own over its merged child's, and an identifier alone forms and joins no
/// node.
pub(crate) fn an_identifier_names_the_node_its_configuration_forms_or_joins() {
    // The walk root's own children always form nodes, so the cases sit under
    // a plain boundary, where contributors are absorbed.
    let run = RenderTester::mount(
        box_node(SemanticsContainer::default()).label("root").child(
            box_node(SemanticsContainer::default().with_boundary())
                .label("group")
                .child(
                    box_node(SemanticsLeaf {
                        configuration: Some(identified("save-id", Some("Save"))),
                        ..SemanticsLeaf::new(20.0).with_boundary()
                    })
                    .label("save"),
                )
                // Before the note, so a bare identifier that joined would win.
                .child(box_node(SemanticsLeaf {
                    configuration: Some(identified("bare-id", None)),
                    ..SemanticsLeaf::new(20.0)
                }))
                .child(box_node(SemanticsLeaf {
                    configuration: Some(identified("note-id", Some("Note"))),
                    ..SemanticsLeaf::new(20.0)
                }))
                .child(
                    box_node(
                        SemanticsContainer::merge_semantics()
                            .with_configuration(identified("card-id", None)),
                    )
                    .label("card")
                    .child(box_node(SemanticsLeaf {
                        configuration: Some(identified("open-id", Some("Open"))),
                        ..SemanticsLeaf::new(20.0).with_boundary().with_button()
                    })),
                ),
        ),
    )
    .with_constraints(constraints())
    .with_semantics_enabled()
    .run_frame();

    let root = accessibility_id(run.id("root"));
    let group = accessibility_id(run.id("group"));
    let save = accessibility_id(run.id("save"));
    let card = accessibility_id(run.id("card"));
    assert_snapshot_preorder(&snapshot(&run), &[root, group, save, card]);

    let owner = run
        .owner()
        .semantics_owner()
        .expect("semantics must remain enabled");
    let node_of = |id: AccessibilityNodeId| {
        owner
            .tree()
            .iter()
            .find(|(_, node)| node.accessibility_id() == Some(id))
            .map(|(_, node)| node)
            .expect("every expected accessibility identity resolves")
    };
    assert_eq!(node_of(save).config().identifier(), Some("save-id"));
    assert_eq!(
        node_of(group).config().identifier(),
        Some("note-id"),
        "an absorbed contributor names the ancestor that has no identifier; \
         the bare identifier beside it is absorbed by nobody"
    );
    assert_eq!(
        node_of(group).label(),
        Some("Note"),
        "the absorbed label arrives without its identifier as text"
    );
    assert_eq!(
        node_of(card).config().identifier(),
        Some("card-id"),
        "a merged parent keeps its own identifier, not its merged child's"
    );
    assert_eq!(node_of(card).label(), Some("Open"));
}

// ============================================================================
// ExcludeSemantics-equivalent drops its subtree entirely from the walk.
// ============================================================================

pub(crate) fn excludes_semantics_subtree_drops_descendant_content() {
    let run = RenderTester::mount(
        box_node(SemanticsContainer::exclude_semantics())
            .child(box_node(SemanticsLeaf::new(20.0).with_label("Hidden"))),
    )
    .with_constraints(constraints())
    .with_semantics_enabled()
    .run_to_semantics();

    let owner = run.semantics_owner().expect("semantics enabled");
    // The container itself sets no content and is not a boundary, but IS
    // the walk root, so it still forms the (empty) root node; its excluded
    // child never contributes.
    let root_id = owner.root().expect("root always forms a node");
    let node = owner.get(root_id).expect("root id must resolve");

    assert_eq!(
        owner.tree().len(),
        1,
        "excludes_semantics_subtree must drop the child's subtree entirely \
         — no node for the hidden leaf",
    );
    assert!(
        node.label().is_none(),
        "the excluded child's label never merges up",
    );
}

pub(crate) fn explicit_child_nodes_forms_direct_contributors() {
    let mut group_configuration = SemanticsConfiguration::new();
    group_configuration.set_label("Group");
    let run = RenderTester::mount(
        box_node(SemanticsContainer::default()).label("root").child(
            box_node(
                SemanticsContainer::default()
                    .with_configuration(group_configuration)
                    .with_boundary()
                    .with_explicit_child_nodes(true)
                    .with_side(80.0)
                    .with_child_offset(5.0, 6.0),
            )
            .label("group")
            .child(box_node(SemanticsLeaf::new(10.0).with_label("Alpha")).label("alpha"))
            .child(box_node(SemanticsLeaf::new(12.0).with_label("Beta")).label("beta")),
        ),
    )
    .with_constraints(constraints())
    .with_semantics_enabled()
    .run_frame();

    let root = accessibility_id(run.id("root"));
    let group = accessibility_id(run.id("group"));
    let alpha = accessibility_id(run.id("alpha"));
    let beta = accessibility_id(run.id("beta"));
    let snapshot = snapshot(&run);

    assert_snapshot_preorder(&snapshot, &[root, group, alpha, beta]);
    assert_snapshot_node(
        &snapshot,
        root,
        None,
        &[group],
        None,
        SemanticsRole::None,
        States::default(),
        0,
        semantics_rect(0.0, 0.0, 200.0, 200.0),
    );
    assert_snapshot_node(
        &snapshot,
        group,
        Some(root),
        &[alpha, beta],
        Some("Group"),
        SemanticsRole::None,
        States::default(),
        0,
        semantics_rect(0.0, 0.0, 80.0, 80.0),
    );
    assert_snapshot_node(
        &snapshot,
        alpha,
        Some(group),
        &[],
        Some("Alpha"),
        SemanticsRole::None,
        States::default(),
        0,
        semantics_rect(5.0, 6.0, 10.0, 10.0),
    );
    assert_snapshot_node(
        &snapshot,
        beta,
        Some(group),
        &[],
        Some("Beta"),
        SemanticsRole::None,
        States::default(),
        0,
        semantics_rect(5.0, 6.0, 12.0, 12.0),
    );
}

pub(crate) fn sibling_insert_and_reorder_preserve_existing_accessibility_ids() {
    let mut run = RenderTester::mount(
        box_node(SemanticsContainer::default())
            .label("root")
            .child(
                box_node(SemanticsLeaf::new(20.0).with_label("Alpha").with_boundary())
                    .label("alpha"),
            )
            .child(
                box_node(SemanticsLeaf::new(20.0).with_label("Beta").with_boundary()).label("beta"),
            ),
    )
    .with_constraints(constraints())
    .with_semantics_enabled()
    .run_frame();

    let root = run.id("root");
    let alpha = run.id("alpha");
    let beta = run.id("beta");
    let root_accessibility_id = accessibility_id(root);
    let alpha_accessibility_id = accessibility_id(alpha);
    let beta_accessibility_id = accessibility_id(beta);

    let gamma = run
        .owner_mut()
        .insert_child_render_object(
            root,
            Box::new(SemanticsLeaf::new(20.0).with_label("Gamma").with_boundary()),
        )
        .expect("root must accept a third child");
    run.owner_mut().mark_needs_semantics(root);
    run.pump();

    let inserted = snapshot(&run);
    assert!(inserted.node(alpha_accessibility_id).is_some());
    assert!(inserted.node(beta_accessibility_id).is_some());

    let alpha_last: Vec<RenderId> = run
        .owner()
        .render_tree()
        .children(root)
        .iter()
        .copied()
        .filter(|&child| child != alpha)
        .chain([alpha])
        .collect();
    assert!(run.owner_mut().set_render_children(root, &alpha_last));
    run.owner_mut().mark_needs_layout(root);
    run.owner_mut().mark_needs_semantics(root);
    run.pump();

    let reordered = snapshot(&run);
    let root_node = reordered
        .node(root_accessibility_id)
        .expect("root identity must still resolve");
    assert_eq!(
        root_node.children(),
        &[
            beta_accessibility_id,
            accessibility_id(gamma),
            alpha_accessibility_id,
        ],
        "snapshot child order must follow current render preorder without reminting IDs",
    );
    assert_eq!(
        reordered
            .nodes()
            .iter()
            .map(PublishedNode::id)
            .collect::<Vec<_>>(),
        vec![
            root_accessibility_id,
            beta_accessibility_id,
            accessibility_id(gamma),
            alpha_accessibility_id,
        ],
    );
}

// ============================================================================
// Ancestor clips: what a screen reader is told about content that has been
// scrolled or clipped out of sight.
// ============================================================================

/// A child with nothing left after its ancestor's semantics clip contributes
/// no node at all — it is not on screen and not reachable, so announcing it
/// would point a screen reader at empty space.
pub(crate) fn a_semantics_clip_drops_a_child_that_falls_entirely_outside_it() {
    let run = RenderTester::mount(
        box_node(
            SemanticsContainer::default()
                .with_side(200.0)
                .with_semantics_clip(0.0, 100.0)
                .with_child_offset(0.0, 150.0),
        )
        .child(box_node(
            SemanticsLeaf::new(20.0).with_label("Out of reach"),
        )),
    )
    .with_constraints(constraints())
    .with_semantics_enabled()
    .run_to_semantics();

    let owner = run.semantics_owner().expect("semantics enabled");
    assert_eq!(
        owner.tree().len(),
        1,
        "only the walk root survives; the clipped-away child contributes nothing",
    );
}

/// A table shape the node's role does not support is dropped from the
/// published node, so it bounds no cell below it: a list that declares one
/// does not clear a cell the published tree has no table for. An application
/// only logs the dropped shape, so the cell must still reach the platform.
pub(crate) fn a_table_shape_the_role_drops_bounds_no_cell() {
    use std::num::NonZeroUsize;

    use flui_semantics::{CellPosition, SetSize, TableShape};

    let mut list = SemanticsConfiguration::new();
    list.set_role(SemanticsRole::List);
    list.set_table_shape(TableShape::new(SetSize::Known(1), SetSize::Known(1)));
    let mut cell = SemanticsConfiguration::new();
    cell.set_role(SemanticsRole::Cell);
    cell.set_label("cell");
    let two = NonZeroUsize::new(2).expect("two is non-zero");
    cell.set_cell_position(CellPosition::new(two, two));
    let run = RenderTester::mount(
        box_node(SemanticsContainer::default()).label("root").child(
            box_node(
                SemanticsContainer::default()
                    .with_boundary()
                    .with_configuration(list),
            )
            .child(
                box_node(SemanticsLeaf {
                    configuration: Some(cell),
                    ..SemanticsLeaf::new(20.0).with_boundary()
                })
                .label("cell"),
            ),
        ),
    )
    .with_constraints(constraints())
    .with_semantics_enabled()
    .run_frame();

    let id = accessibility_id(run.id("cell"));
    let owner = run
        .owner()
        .semantics_owner()
        .expect("semantics must remain enabled");
    let (_, node) = owner
        .tree()
        .iter()
        .find(|(_, node)| node.accessibility_id() == Some(id))
        .expect("the cell is published");
    assert_eq!(
        node.config().cell_position(),
        Some(CellPosition::new(two, two))
    );
}

/// Re-assembling several marked subtrees reports the same refusal as
/// assembling the whole tree: the marked anchors are visited in render
/// preorder, not in the order a hash set yields them or the order they were
/// marked in.
///
/// Eight sibling groups each hold a leaf that authors a non-finite reading
/// order. The whole-tree assembly names the last leaf in preorder; marking all
/// eight leaves on a mounted tree re-assembles under eight group anchors and
/// must name that same host.
pub(crate) fn re_assembling_marked_subtrees_refuses_like_the_whole_tree() {
    use flui_semantics::SemanticsSortKey;
    const GROUPS: usize = 8;
    fn invalid() -> SemanticsConfiguration {
        let mut config = SemanticsConfiguration::new();
        config.set_label("invalid ordering");
        config.set_sort_key(SemanticsSortKey::new(f64::NAN));
        config
    }
    fn tree(configuration: impl Fn() -> Option<SemanticsConfiguration>) -> RenderTester {
        let mut root = box_node(SemanticsContainer::default().with_boundary()).label("root");
        for _ in 0..GROUPS {
            root = root.child(
                box_node(SemanticsContainer::default().with_boundary()).child(box_node(
                    SemanticsLeaf {
                        side: 4.0,
                        configuration: configuration(),
                        boundary: true,
                        label: Some("leaf"),
                        ..Default::default()
                    },
                )),
            );
        }
        RenderTester::mount(root)
            .with_constraints(constraints())
            .with_semantics_enabled()
    }

    let whole_tree = tree(|| Some(invalid()))
        .try_run_frame()
        .expect_err("the whole-tree assembly must refuse a non-finite reading order")
        .to_string();

    let mut run = tree(|| None).run_frame();
    let root = run.id("root");
    let leaves: Vec<RenderId> = {
        let tree = run.owner_mut().render_tree();
        tree.children(root)
            .iter()
            .flat_map(|&group| tree.children(group).iter().copied())
            .collect()
    };
    assert_eq!(leaves.len(), GROUPS);
    // Marked last leaf first: the plan must not follow the order its marks came in either.
    for &leaf in leaves.iter().rev() {
        edit_render_object::<SemanticsLeaf, _>(run.owner_mut(), leaf, |leaf| {
            leaf.configuration = Some(invalid());
        });
        run.owner_mut().mark_needs_semantics(leaf);
    }
    let marked = run
        .try_pump()
        .expect_err("re-assembling the marked subtrees must refuse a non-finite reading order")
        .to_string();

    assert_eq!(
        marked, whole_tree,
        "the marked re-assembly must name the host the whole-tree assembly names",
    );
}

/// A handler a graft replaces panics as the graft destroys it. The pass that
/// unwinds leaves its containment table unknown, so the next pass assembles
/// afresh: the holder whose last uncontained child became contained then
/// clips its children. Deciding that pass's graft from the table the unwind
/// emptied would keep the holder's flag off.
pub(crate) fn a_handler_that_panics_in_a_graft_leaves_containment_to_a_rebuild() {
    use std::cell::Cell;
    use std::rc::Rc;

    /// Panics as it is destroyed while armed.
    struct PanicsOnDrop(Rc<Cell<bool>>);
    impl Drop for PanicsOnDrop {
        fn drop(&mut self) {
            if self.0.replace(false) {
                std::panic::panic_any("handler teardown failed");
            }
        }
    }

    fn pressable(armed: &Rc<Cell<bool>>) -> SemanticsConfiguration {
        let mut config = SemanticsConfiguration::new();
        config.set_label("Alpha");
        let capture = PanicsOnDrop(Rc::clone(armed));
        config.add_action(
            SemanticsAction::Click,
            Rc::new(move |_| {
                let _ = &capture;
            }),
        );
        config
    }

    fn edit_leaf(run: &mut FrameRun, id: RenderId, edit: impl FnOnce(&mut SemanticsLeaf)) {
        edit_render_object::<SemanticsLeaf, _>(run.owner_mut(), id, edit);
    }

    fn clips_children(run: &FrameRun, id: RenderId) -> bool {
        let tree = run
            .owner()
            .semantics_owner()
            .expect("semantics must remain enabled")
            .tree();
        let mut pending = vec![tree.root().expect("an assembled tree is rooted")];
        while let Some(sid) = pending.pop() {
            let node = tree.get(sid).expect("a child of a live node is live");
            if node.accessibility_id() == Some(accessibility_id(id)) {
                return node.clips_children();
            }
            pending.extend(node.children().iter().copied());
        }
        panic!("the holder is published");
    }

    let armed = Rc::new(Cell::new(false));
    let mut holder = SemanticsContainer::default()
        .with_boundary()
        .with_side(100.0);
    holder.paint_clip = Some(Rect::from_ltrb(0.0, 0.0, 100.0, 100.0));
    let mut run = RenderTester::mount(
        box_node(SemanticsContainer::default()).label("root").child(
            box_node(holder)
                .label("holder")
                .child(
                    // Alpha's marks re-form sigma, apart from beta's subtree.
                    box_node(
                        SemanticsContainer::default()
                            .with_boundary()
                            .with_side(20.0),
                    )
                    .label("sigma")
                    .child(
                        box_node(SemanticsLeaf {
                            side: 20.0,
                            configuration: Some(pressable(&armed)),
                            boundary: true,
                            ..Default::default()
                        })
                        .label("alpha"),
                    ),
                )
                .child(
                    // Beta lies inside the holder, but kappa below it merges
                    // gamma's label from past its own rect, so neither beta
                    // nor kappa is contained.
                    box_node(
                        SemanticsContainer::default()
                            .with_boundary()
                            .with_side(30.0),
                    )
                    .label("beta")
                    .child(
                        box_node(
                            SemanticsContainer::default()
                                .with_boundary()
                                .with_side(20.0)
                                .with_child_offset(0.0, 50.0),
                        )
                        .label("kappa")
                        .child(
                            box_node(SemanticsLeaf::new(10.0).with_label("Gamma")).label("gamma"),
                        ),
                    ),
                ),
        ),
    )
    .with_constraints(constraints())
    .with_semantics_enabled()
    .run_frame();
    let (holder, alpha, gamma) = (run.id("holder"), run.id("alpha"), run.id("gamma"));
    assert!(
        !clips_children(&run, holder),
        "a child that is not contained keeps the holder's flag off"
    );

    // The graft anchored at alpha destroys its old handler, which panics.
    armed.set(true);
    edit_leaf(&mut run, alpha, |leaf| {
        leaf.configuration = Some(pressable(&Rc::new(Cell::new(false))));
    });
    run.owner_mut().mark_needs_semantics(alpha);
    #[expect(
        clippy::disallowed_methods,
        reason = "ADR-0287: the test observes the handler's panic reaching the frame's caller"
    )]
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run.pump()));
    let payload = outcome.expect_err("the handler's panic reaches the caller");
    assert_eq!(
        flui_foundation::panic::payload_text(payload.as_ref()),
        Some("handler teardown failed")
    );

    // The next frame finishes the work the panicked one left.
    run.pump();

    // Gamma stops contributing, so kappa and beta are contained. The graft
    // is anchored at kappa, gamma's published parent, below the holder.
    edit_leaf(&mut run, gamma, |leaf| leaf.label = None);
    run.owner_mut().mark_needs_semantics(gamma);
    run.pump();
    assert!(
        clips_children(&run, holder),
        "every child of the holder is contained now, so it clips them"
    );
}

/// A change below a control an annotation names keeps the annotation on the control's node
/// (ADR-0407 §2): the mark re-assembles the annotation, whose assembly is what names the node,
/// not only the control's subtree.
///
/// Fails if a graft anchored at the control assembles it without the annotation above it, which
/// drops the annotation's label and identifier from the node.
pub(crate) fn a_change_below_a_named_control_keeps_the_annotation_on_its_node() {
    let mut control = labelled("Go");
    control.set_role(SemanticsRole::Button);
    let mut annotation = labelled("Send");
    annotation.set_identifier("send");
    let mut run = RenderTester::mount(
        box_node(SemanticsContainer::default()).label("root").child(
            box_node(SemanticsContainer::default().with_boundary())
                .label("group")
                .child(
                    box_node(SemanticsContainer::default().with_configuration(annotation)).child(
                        box_node(
                            SemanticsContainer::default()
                                .with_boundary()
                                .with_configuration(control),
                        )
                        .label("button")
                        .child(
                            box_node(SemanticsLeaf::new(20.0).with_label("Draft")).label("text"),
                        ),
                    ),
                ),
        ),
    )
    .with_constraints(constraints())
    .with_semantics_enabled()
    .run_frame();
    let button = accessibility_id(run.id("button"));
    let text = run.id("text");
    let named = |run: &FrameRun| {
        let node = run
            .owner()
            .semantics_owner()
            .expect("semantics must remain enabled")
            .tree()
            .iter()
            .find(|(_, node)| node.accessibility_id() == Some(button))
            .map(|(_, node)| node)
            .expect("the control forms its node");
        (
            node.label().map(str::to_owned),
            node.config().identifier().map(str::to_owned),
        )
    };
    assert_eq!(
        named(&run),
        (Some("Send Go Draft".to_owned()), Some("send".to_owned())),
        "the annotation names the control's node"
    );

    edit_render_object::<SemanticsLeaf, _>(run.owner_mut(), text, |leaf| {
        leaf.label = Some("Final");
    });
    run.owner_mut().mark_needs_semantics(text);
    run.pump();
    assert_eq!(
        named(&run),
        (Some("Send Go Final".to_owned()), Some("send".to_owned())),
        "the annotation still names the control's node after a change below it"
    );
}

/// A configuration with `label` and nothing else.
fn labelled(label: &str) -> SemanticsConfiguration {
    let mut config = SemanticsConfiguration::new();
    config.set_label(label);
    config
}

/// An annotation whose only content is a control's node names that node
/// (ADR-0407 §2): the control's node takes the annotation's label before its
/// own, and no node forms above it. An annotation over the control and other
/// content still forms the node above both.
pub(crate) fn an_annotation_around_a_control_alone_names_the_controls_node() {
    let run = RenderTester::mount(
        box_node(SemanticsContainer::default()).label("root").child(
            box_node(SemanticsContainer::default().with_boundary())
                .label("group")
                .child(
                    box_node(SemanticsContainer::default().with_configuration(labelled("Send")))
                        .label("label")
                        .child(
                            box_node(SemanticsLeaf {
                                configuration: Some(labelled("Go")),
                                ..SemanticsLeaf::new(20.0).with_boundary().with_button()
                            })
                            .label("button"),
                        ),
                )
                .child(
                    box_node(SemanticsContainer::default().with_configuration(labelled("Row")))
                        .label("row")
                        .child(box_node(SemanticsLeaf {
                            configuration: Some(labelled("Draft")),
                            ..SemanticsLeaf::new(20.0)
                        }))
                        .child(
                            box_node(SemanticsLeaf {
                                configuration: Some(labelled("Open")),
                                ..SemanticsLeaf::new(20.0).with_boundary().with_button()
                            })
                            .label("open"),
                        ),
                ),
        ),
    )
    .with_constraints(constraints())
    .with_semantics_enabled()
    .run_frame();

    let root = accessibility_id(run.id("root"));
    let group = accessibility_id(run.id("group"));
    let button = accessibility_id(run.id("button"));
    let open = accessibility_id(run.id("open"));
    assert_snapshot_preorder(&snapshot(&run), &[root, group, button, open]);

    let owner = run
        .owner()
        .semantics_owner()
        .expect("semantics must remain enabled");
    let node_of = |id: AccessibilityNodeId| {
        owner
            .tree()
            .iter()
            .find(|(_, node)| node.accessibility_id() == Some(id))
            .map(|(_, node)| node)
            .expect("every expected accessibility identity resolves")
    };
    assert_eq!(
        node_of(button).label(),
        Some("Send Go"),
        "the annotation's label reads first, on the control's node"
    );
    assert_eq!(
        node_of(group).label(),
        Some("Row Draft"),
        "an annotation over more than the control is absorbed above it"
    );
    assert_eq!(node_of(open).label(), Some("Open"));
}
