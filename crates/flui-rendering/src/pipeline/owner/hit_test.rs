//! Hit testing of the render tree: a pointer position walked down box and sliver nodes, with the
//! expanded areas of hit slop.

use flui_foundation::geometry::{Matrix4, Offset, Point, Rect};
use flui_foundation::{RenderId, ensure_stack};
use flui_interaction::pointer::HitRevision;
use flui_layer::TrackTime;

use crate::{
    constraints::{SliverConstraints, SliverGeometry},
    protocol::MainAxisPosition,
    storage::RenderNode,
};

use super::{
    HitQuery, PipelineOwner,
    follower_places::FollowerPlace,
    hit_slop::{HitWalk, expanded_probes},
};

impl PipelineOwner {
    /// The [`HitRevision`] of what [`hit_test`](Self::hit_test) and
    /// [`hit_test_from`](Self::hit_test_from) read, for a query about the time `at`:
    /// while it holds, a walk from the same position for the same kind of pointer answers
    /// the same, so a resting pointer need not be hit-tested again.
    ///
    /// It counts every write to the render tree (each edit, each layout, each track a node
    /// was told came to rest), each change of the root slot, each paint pass's committed
    /// child paint orders and each applied scene's follower tables. `None` while a track of
    /// the scene last applied still moves at `at`: the walk reads it at that time, so its
    /// answer changes with time alone (ADR-0439 §4).
    ///
    /// A render object whose hit test reads state the tree does not hold marks itself when
    /// that state changes, as it must for paint: the layout or paint that follows counts.
    #[must_use]
    pub fn hit_revision(&self, at: flui_layer::TrackTime) -> Option<HitRevision> {
        if self.tracks_settle_at.is_some_and(|settles| at < settles) {
            return None;
        }
        let tree = self.render_tree.revision();
        // Two counts that only grow: their sum grows whenever either does and holds only
        // while both do. It wraps rather than overflows, which no count of writes reaches.
        Some(HitRevision::new(
            tree.wrapping_add(self.hit_records_revision),
        ))
    }

    /// Hit-tests the render tree at `position` (root-local
    /// coordinates), appending leaf-first entries to `result`.
    ///
    /// The walk mirrors the paint walk's shape: per node, the
    /// protocol blanket wraps a driver-supplied child-recursion
    /// callback in the typed, arity-gated hit-test context and calls
    /// the object's `hit_test`. `None` child overrides resolve to the
    /// child's laid-out `RenderState.offset` — parents no longer
    /// mirror offsets in their own fields to hit-test children.
    ///
    /// Returns whether anything was hit. O(visited nodes) average;
    /// worst case O(tree) when nothing claims the position.
    ///
    /// Expanded hit areas (`RenderHitSlop`) never take a position in this
    /// visual walk. When the walk passes through one whose area holds the
    /// position, the walk is repeated for the best such area, which replaces
    /// the visual path only if no other interactive target, no content in
    /// another composited layer and no pointer barrier was hit visually
    /// (`hit_slop` module docs). A tree without slop pays one `None` hook call
    /// per visited box. `query` names the pointer asking: an expanded area sizes its
    /// minimum target for that kind of pointer (ADR-0207 §6, ADR-0212).
    /// The query also names the time the walk reads tracks at: a node whose transform
    /// follows one is hit where the track puts it then (ADR-0439 §4), and a query made from a
    /// [`PointerKind`](flui_interaction::events::PointerKind) alone reads every track at rest.
    ///
    /// # Panics
    ///
    /// A render object's hit test is user code. One that panics counts as a
    /// miss — its subtree adds no entry and blocks nothing below — and the
    /// walk goes on. Once the path is complete, the first such panic resumes
    /// here, so `result` already holds every other hit; a caller that
    /// catches it delivers the event to that path and reports the panic
    /// afterwards.
    pub fn hit_test(
        &self,
        position: Offset,
        query: impl Into<HitQuery>,
        result: &mut flui_interaction::pointer::HitTestResult,
    ) -> bool {
        let Some(root_id) = self.root_id() else {
            return false;
        };
        self.hit_test_walk(root_id, position, Into::<HitQuery>::into(query), result)
    }

    /// [`hit_test`](Self::hit_test) of the subtree under `root`, at `position`
    /// in `root`'s own local coordinates: the walk an embedded surface showing
    /// that subtree asks for (ADR-0207 §5). `root`'s own hit-test transform
    /// applies as at the tree's root; its offset in its parent does not.
    ///
    /// Expanded hit areas resolve within the subtree, and a render object's
    /// panic is contained and resumed as [`hit_test`](Self::hit_test) states.
    /// A `root` the window does not show hits nothing: one not in the tree
    /// (removed, or a stale generation) or not under its root, one that its
    /// parent's last layout, or an ancestor's, did not place, one that its
    /// parent's last paint, or an ancestor's, left out (an `Offstage` child),
    /// and one under a follower the last composite hid. A sliver `root` hits
    /// nothing too: its coordinates are not a box's local space. What an
    /// ancestor's own hit test declines (`IgnorePointer`, `AbsorbPointer`, a
    /// clip) does not govern the subtree: the surface shows it on its own.
    ///
    /// # Panics
    ///
    /// As [`hit_test`](Self::hit_test): the first render-object panic, after
    /// `result` holds every other hit.
    pub fn hit_test_from(
        &self,
        root_id: RenderId,
        position: Offset,
        query: impl Into<HitQuery>,
        result: &mut flui_interaction::pointer::HitTestResult,
    ) -> bool {
        if !self.shows(root_id) {
            return false;
        }
        self.hit_test_walk(root_id, position, Into::<HitQuery>::into(query), result)
    }

    /// Whether `id` is a box node the window shows: its ancestors end at the
    /// tree's root, each one's last layout placed the node below it (the gate
    /// the child walk applies at each level) and its last paint drew it, and
    /// none of them is a follower the last composite hid. O(depth × the
    /// ancestors' child counts), allocating nothing.
    ///
    /// This is the hit test's own gate, read from the records of the last frame: unlike
    /// [`presented_placement`](Self::presented_placement) it does not read `needs_layout`,
    /// so a node marked for layout since that frame is still shown. The gesture binding
    /// reads it for a tap region's liveness at a down (ADR-0424 §3).
    #[must_use]
    pub fn shows(&self, id: RenderId) -> bool {
        let Some(node) = self.render_tree.get(id) else {
            return false;
        };
        if node.as_box().is_none() {
            return false;
        }
        let (mut child_id, mut child) = (id, node);
        loop {
            if child.layout_unsettled() || self.follower_places.is_hidden(child_id) {
                return false;
            }
            let Some(parent_id) = self.render_tree.parent(child_id) else {
                // A detached subtree is not under the walk's root.
                return self.root_id() == Some(child_id);
            };
            let Some(parent) = self.render_tree.get(parent_id) else {
                return false;
            };
            if !child.was_placed_by(parent_id, parent.layout_generation()) {
                return false;
            }
            let drawn = self
                .render_tree
                .child_index(parent_id, child_id)
                .is_some_and(|slot| self.last_paint_drew_slot(parent_id, slot));
            if !drawn {
                return false;
            }
            (child_id, child) = (parent_id, parent);
        }
    }

    /// The walk of [`hit_test`](Self::hit_test) from `root_id`, with the
    /// expanded areas it found resolved.
    fn hit_test_walk(
        &self,
        root_id: RenderId,
        position: Offset,
        query: HitQuery,
        result: &mut flui_interaction::pointer::HitTestResult,
    ) -> bool {
        let base = result.len();
        let mut walk = HitWalk::visual(root_id, query);
        let mut hit = self.hit_test_subtree(root_id, position, result, &mut walk);
        if walk.has_candidates() {
            hit = self
                .resolve_hit_slop(root_id, position, result, base, &mut walk)
                .unwrap_or(hit);
        }
        walk.finish();
        hit
    }

    pub(super) fn hit_test_subtree(
        &self,
        id: RenderId,
        position: Offset,
        result: &mut flui_interaction::pointer::HitTestResult,
        walk: &mut HitWalk,
    ) -> bool {
        let Some(node) = self.render_tree.get(id) else {
            return false;
        };
        if node.layout_unsettled() {
            return false;
        }
        // Fast-path AABB reject for standard boxes before entering `ensure_stack`
        // and `contain_node` (`catch_unwind`). Preserves popup-boundary, hidden
        // follower, and probe-count semantics identically.
        if let Some(entry) = node.as_box() {
            if node.is_popup_boundary() && !walk.starts_from(id) {
                return false;
            }
            if node.hit_test_stays_in_size_flag() {
                if matches!(self.follower_places.get(id), Some(FollowerPlace::Hidden)) {
                    #[cfg(any(test, feature = "testing"))]
                    self.probes.hit_test_node_visited();
                    return false;
                }
                let own_size = entry
                    .state()
                    .geometry()
                    .unwrap_or(flui_foundation::geometry::Size::ZERO);
                if !(position.dx >= 0.0
                    && position.dx < own_size.width
                    && position.dy >= 0.0
                    && position.dy < own_size.height)
                {
                    #[cfg(any(test, feature = "testing"))]
                    self.probes.hit_test_node_visited();
                    return false;
                }
            }
        }
        ensure_stack(|| {
            contain_node(result, walk, |result, walk| {
                self.hit_test_subtree_impl(id, node, position, result, walk)
            })
        })
    }

    /// Body of [`Self::hit_test_subtree`]; split out so every
    /// recursion level enters through the [`ensure_stack`] probe.
    fn hit_test_subtree_impl(
        &self,
        id: RenderId,
        node: &RenderNode,
        position: Offset,
        result: &mut flui_interaction::pointer::HitTestResult,
        walk: &mut HitWalk,
    ) -> bool {
        let Some(entry) = node.as_box() else {
            if node.as_sliver().is_some() {
                let sliver_position = Self::sliver_hit_position_from_offset(node, position);
                return self.hit_test_sliver_subtree(id, sliver_position, result, walk);
            }
            return false;
        };
        // The page of a popup is on a surface of its own, over the window or past its edge: a
        // position on this one meets what lies under it (ADR-0536 §6).
        if node.is_popup_boundary() && !walk.starts_from(id) {
            return false;
        }
        #[cfg(any(test, feature = "testing"))]
        self.probes.hit_test_node_visited();

        let follower_transform = match self.follower_places.get(id) {
            None => None,
            // As the engine does, which does not descend into a hidden follower.
            Some(FollowerPlace::Hidden) => return false,
            Some(FollowerPlace::At(transform)) => Some(transform),
        };

        // Borrowed, not copied: the walk only reads the tree.
        let children = node.children();
        // A node whose paint panicked is a filled box in the frame, its
        // subtree left out (ADR-0478): it is hit itself, and none of its
        // children is. Its object still sees its children, as its arity
        // promises, and finds none of them hit.
        let hole = self.paint_poison.contains(id);
        // The generation this node's last layout stamped onto the children it
        // laid out; anything else was not part of that pass.
        let parent_generation = node.layout_generation();
        let render_object = entry.render_object();
        // Box bounds gate size, resolved from RenderState (geometry's
        // sole owner — 2B field dedup); threaded into hit_test_raw so the
        // default gate reads `ctx.is_within_own_size()`.
        let own_size = entry
            .state()
            .geometry()
            .unwrap_or(flui_foundation::geometry::Size::ZERO);

        // A node that declares it is hit only inside its size is held to it
        // here, before its transform, its expanded area or its `hit_test` is
        // asked, so neither it nor anything below it is hit outside its size.
        // A parent counts on that when it searches its children's rects
        // instead of entering each (ADR-0440); `ChildRects` decides with the
        // same subtraction and comparisons, so the two agree on every edge.
        let stays_in_size = node.hit_test_stays_in_size();
        if stays_in_size
            && !(position.dx >= 0.0
                && position.dx < own_size.width
                && position.dy >= 0.0
                && position.dy < own_size.height)
        {
            return false;
        }
        // Lent while every child declares it and this node has not been
        // marked for layout since it placed them: a membership edit or a
        // reorder marks it, so a stale child list is tested child by child.
        let child_rects = if node.children_stay_in_size() && !node.needs_layout() {
            let rects = crate::protocol::ChildRects::lent(
                &self.render_tree,
                id,
                parent_generation,
                children,
            );
            #[cfg(any(test, feature = "testing"))]
            let rects = rects.counted_by(&self.probes);
            rects
        } else {
            crate::protocol::ChildRects::NONE
        };

        // Push the node's hit-test transform onto the HitTestResult
        // stack BEFORE recursing, so child entries captured during
        // hit_test_raw see the correct accumulated transform. The
        // transform stays on the stack until after the parent entry
        // is added. The hook gets `own_size` from RenderState for
        // alignment-relative origins.
        //
        // Pushed as the INVERSE of `hit_test_transform`: `HitTestResult`
        // composes the global-to-local mapping by left-multiplying each
        // level's own inverse in descent order (see `HitTestEntry::transform`),
        // so a caller pushing the forward (paint-direction) matrix here
        // recorded the wrong composition for any chain mixing this transform
        // with an outer offset -- correct only when the whole chain
        // commutes (pure translations). A transform without an admitted finite
        // inverse refuses this subtree before any descendant can publish an
        // entry; its forward matrix is never used as a substitute (ADR-0113).
        //
        // The walk inverts it ONCE: the same inverse localizes the entries
        // and maps the position, so the node's `hit_test` receives its
        // position already in the transformed (child) space and no object
        // re-derives or re-inverts its own matrix.
        //
        // It is the map the matrix makes of the plane: the renderer keeps no depth from one
        // layer to the next (ADR-0437), and a depth left in the inverse would move the entries
        // of a subtree under a second turn out of the plane.
        //
        // The fill of a hole is painted where its node lies, so a hole has no transform.
        let hit_transform = (!hole)
            .then(|| render_object.hit_test_transform(own_size, walk.time()))
            .flatten()
            .map(|transform| transform.flattened());
        // A resolved follower offset rides the SAME transform-stack
        // lifecycle as `hit_test_transform` (flui-rendering ARCHITECTURE.md, follower hit-testing) — the same
        // translation the paint/GPU path applies via
        // `backend.push_offset(resolved)` (renderer.rs:1586), lifted to a
        // `Matrix4` (exact and lossless — the composer only ever
        // shifts coordinate space via translation). Pushed as the inverse
        // translation for the same reason as `hit_test_transform` above.
        //
        // The position handed into this node's own subtree is shifted by the
        // resolved offset in `hit_follower` below — the SAME position-shift
        // pattern `hit_child` applies for ordinary child offsets, applied by
        // the WALK rather than the object: `RenderFollowerLayer`'s hit test
        // stays a plain structural forward (flui-rendering ARCHITECTURE.md, follower hit-testing).
        let slop_area = render_object.hit_slop_area(own_size, walk.kind());
        // The size gate above tests the position this node's parent handed
        // down; a transform, a follower's shift or an expanded area would
        // move it or widen it after the gate, so a type that declares it has
        // none of them.
        debug_assert!(
            !stays_in_size
                || (hit_transform.is_none() && follower_transform.is_none() && slop_area.is_none()),
            "BUG: {} declares RenderBox::HIT_TEST_STAYS_IN_SIZE but has a hit-test transform, a \
             follower shift or an expanded hit area, which hit outside its size (ADR-0440)",
            render_object.kind()
        );

        let hit_node = |result: &mut flui_interaction::pointer::HitTestResult,
                        walk: &mut HitWalk,
                        position: Offset| {
            // Entries already on the path: a node that joins the hits below it
            // joins when its subtree added any, blocking or not.
            let entries_before = result.len();
            let at = walk.time();
            let keeps_hit = at != TrackTime::REST
                && Rect::from_origin_size(Point::ZERO, own_size).contains(position.to_point())
                && render_object.keeps_hits_at(at);
            let mut hit_child = |index: usize,
                                 override_pos: Option<Offset>,
                                 local_transform: Option<Matrix4>|
             -> bool {
                if hole {
                    return false;
                }
                let Some(&child_id) = children.get(index) else {
                    return false;
                };
                let Some(child_node) = self.render_tree.get(child_id) else {
                    return false;
                };
                // Skip a child this pass did not lay out, exactly as paint does.
                // Its committed offset describes a pass that no longer holds, so
                // hitting it would return something the user cannot see — and
                // paint already skips it, so allowing the hit would make the two
                // disagree, which is worse than the stale rect either alone.
                if !child_node.was_placed_by(id, parent_generation) {
                    return false;
                }
                // `local_transform` is the object's own FORWARD (paint-direction)
                // transform, composed of the scopes (`with_transform`, `with_offset`) its
                // `BoxHitTestContext` holds open around this child call.
                // `with_paint_transform` pushes its INVERSE onto the shared
                // `HitTestResult`, matching every other forward-transform push
                // in this walk (`hit_test_transform` above, the follower offset),
                // for exactly this one child recursion.
                let mut dispatch_child =
                    |result: &mut flui_interaction::pointer::HitTestResult| -> bool {
                        if child_node.as_sliver().is_some() {
                            // Explicit positions are already child-local; the layout-offset
                            // fallback starts from the child's physical paint offset.
                            return if let Some(position) = override_pos {
                                let child_position =
                                    Self::sliver_hit_position_from_offset(child_node, position);
                                self.hit_test_sliver_subtree(child_id, child_position, result, walk)
                            } else {
                                if !Self::sliver_child_is_visible(child_node) {
                                    return false;
                                }
                                let child_offset = child_node.offset();
                                result
                                    .with_paint_offset(child_offset, |result| {
                                        let child_position =
                                            Self::sliver_hit_position_from_paint_offset(
                                                child_node,
                                                position - child_offset,
                                            );
                                        self.hit_test_sliver_subtree(
                                            child_id,
                                            child_position,
                                            result,
                                            walk,
                                        )
                                    })
                                    .unwrap_or(false)
                            };
                        }
                        if let Some(child_position) = override_pos {
                            self.hit_test_subtree(child_id, child_position, result, walk)
                        } else {
                            let child_offset = child_node.offset();
                            result
                                .with_paint_offset(child_offset, |result| {
                                    self.hit_test_subtree(
                                        child_id,
                                        position - child_offset,
                                        result,
                                        walk,
                                    )
                                })
                                .unwrap_or(false)
                        }
                    };

                match local_transform {
                    Some(local_transform) => result
                        .with_paint_transform(local_transform, dispatch_child)
                        .unwrap_or(false),
                    None => dispatch_child(result),
                }
            };

            let hit = if keeps_hit {
                result.await_frame();
                crate::traits::HitTestOutcome::new(true, true)
            } else {
                render_object.hit_test_raw_with_child_rects(
                    position,
                    children.len(),
                    own_size,
                    child_rects,
                    &mut hit_child,
                )
            };
            let joins_below =
                !hit.add_self && render_object.joins_hits_below() && result.len() > entries_before;
            if hit.add_self || joins_below {
                // Leaf-first path: children pushed their entries during
                // the callback above; the ancestor follows. The transform
                // is still on the stack, so this entry captures it.
                //
                // A hit that chose its own target and cursor (a paragraph's
                // link) overrides the node-wide ones.
                let mut targets = render_object.targets();
                targets.pointer = hit.pointer_target.or(targets.pointer);
                targets.cursor = hit.cursor.unwrap_or(targets.cursor);
                result.add(
                    targets
                        .into_entry(id)
                        .subtree_entries(result.len() - entries_before),
                );
                if render_object.blocks_hit_slop() {
                    walk.record_barrier();
                }
            }

            hit.blocks_below
        };
        // A node with an expanded area hit-tests visually unless this is the
        // walk that expands it; then it is probed inside its own bounds so its
        // child's path is built (`hit_slop` module docs).
        let visit = |result: &mut flui_interaction::pointer::HitTestResult,
                     walk: &mut HitWalk,
                     position: Offset| {
            let Some(area) = slop_area else {
                return hit_node(result, walk, position);
            };
            if walk.expands(id) {
                for probe in expanded_probes(position, own_size) {
                    let mark = result.len();
                    let slop = walk.mark();
                    if hit_node(result, walk, probe) {
                        return true;
                    }
                    walk.discard(result.path_mut().split_off(mark));
                    walk.roll_back(slop);
                }
                return false;
            }
            let hit = hit_node(result, walk, position);
            if !hit {
                walk.record_miss(id, area, position, own_size);
            }
            hit
        };
        let mut hit_follower = |result: &mut flui_interaction::pointer::HitTestResult,
                                position: Offset| {
            let Some(transform) = follower_transform else {
                return visit(result, walk, position);
            };
            // The resolver only publishes invertible transforms; a refusal
            // here still misses rather than hit-testing in the wrong space.
            let Some(inverse) = transform.try_inverse() else {
                return false;
            };
            let Some((x, y)) = inverse.unproject_to_plane(position.dx, position.dy) else {
                return false;
            };
            result.with_inverse_transform(inverse, |result| visit(result, walk, Offset::new(x, y)))
        };
        let Some(transform) = hit_transform else {
            return hit_follower(result, position);
        };
        let Some(inverse) = transform.try_inverse() else {
            return false;
        };
        let Some((x, y)) = inverse.unproject_to_plane(position.dx, position.dy) else {
            // The position's ray never meets the child's plane: nothing of
            // the child is under it.
            return false;
        };
        result.with_inverse_transform(inverse, |result| hit_follower(result, Offset::new(x, y)))
    }

    fn sliver_hit_position_from_offset(node: &RenderNode, position: Offset) -> MainAxisPosition {
        let axis_direction = node
            .as_sliver()
            .and_then(|entry| entry.state().constraints())
            .map(|constraints| constraints.axis_direction);

        match axis_direction {
            Some(
                crate::constraints::AxisDirection::LeftToRight
                | crate::constraints::AxisDirection::RightToLeft,
            ) => MainAxisPosition::from_horizontal_offset(position),
            _ => MainAxisPosition::from_vertical_offset(position),
        }
    }

    fn sliver_hit_position_from_paint_offset(
        node: &RenderNode,
        position: Offset,
    ) -> MainAxisPosition {
        let Some(entry) = node.as_sliver() else {
            return MainAxisPosition::from_vertical_offset(position);
        };
        let Some(constraints) = entry.state().constraints() else {
            return MainAxisPosition::from_vertical_offset(position);
        };

        let (raw_main, cross_axis) = match constraints.axis_direction {
            crate::constraints::AxisDirection::LeftToRight
            | crate::constraints::AxisDirection::RightToLeft => (position.dx, position.dy),
            crate::constraints::AxisDirection::TopToBottom
            | crate::constraints::AxisDirection::BottomToTop => (position.dy, position.dx),
        };
        let effective_axis_direction = match constraints.growth_direction {
            crate::constraints::GrowthDirection::Forward => constraints.axis_direction,
            crate::constraints::GrowthDirection::Reverse => constraints.axis_direction.opposite(),
        };
        let main_axis = if effective_axis_direction.is_reversed() {
            entry
                .state()
                .geometry()
                .map_or(raw_main, |geometry| geometry.paint_extent - raw_main)
        } else {
            raw_main
        };

        MainAxisPosition::new(main_axis, cross_axis)
    }

    /// The inverse of [`Self::sliver_hit_position_from_paint_offset`]: where `position`, in the
    /// sliver's own main and cross axes, is in the space the sliver is painted in.
    fn sliver_paint_offset_from_hit_position(
        constraints: &SliverConstraints,
        geometry: &SliverGeometry,
        position: MainAxisPosition,
    ) -> Offset {
        let main = if constraints
            .growth_direction
            .apply_to_axis_direction(constraints.axis_direction)
            .is_reversed()
        {
            geometry.paint_extent - position.main_axis
        } else {
            position.main_axis
        };
        match constraints.axis_direction {
            crate::constraints::AxisDirection::LeftToRight
            | crate::constraints::AxisDirection::RightToLeft => {
                Offset::new(main, position.cross_axis)
            }
            crate::constraints::AxisDirection::TopToBottom
            | crate::constraints::AxisDirection::BottomToTop => {
                Offset::new(position.cross_axis, main)
            }
        }
    }

    /// Visits a sliver's child in its own space, given `position` where the child would stand if
    /// its parent had only offset it: carried through the inverse of the transform it was placed
    /// under, which goes onto the result for the entries below. A child whose transform has no
    /// admitted inverse, or whose plane the position's ray never meets, is missed.
    fn hit_through_child_transform(
        transform: Matrix4,
        position: Offset,
        result: &mut flui_interaction::pointer::HitTestResult,
        visit: impl FnOnce(&mut flui_interaction::pointer::HitTestResult, Offset) -> bool,
    ) -> bool {
        let Some(inverse) = transform.try_inverse() else {
            return false;
        };
        let Some((x, y)) = inverse.unproject_to_plane(position.dx, position.dy) else {
            return false;
        };
        result.with_inverse_transform(inverse, |result| visit(result, Offset::new(x, y)))
    }

    /// Visits `child_node`, a sliver child of a sliver, at `position` in its own axes before the
    /// transform it was placed under.
    fn hit_test_sliver_child(
        &self,
        (child_id, child_node): (RenderId, &RenderNode),
        position: MainAxisPosition,
        result: &mut flui_interaction::pointer::HitTestResult,
        walk: &mut HitWalk,
    ) -> bool {
        let Some(transform) = self.render_tree.child_transform(child_id, child_node) else {
            return self.hit_test_sliver_subtree(child_id, position, result, walk);
        };
        let Some(state) = child_node
            .as_sliver()
            .map(crate::storage::RenderEntry::state)
        else {
            return false;
        };
        let (Some(constraints), Some(geometry)) = (state.constraints(), state.geometry()) else {
            return false;
        };
        let painted = Self::sliver_paint_offset_from_hit_position(constraints, &geometry, position);
        Self::hit_through_child_transform(transform, painted, result, |result, point| {
            let position = Self::sliver_hit_position_from_paint_offset(child_node, point);
            self.hit_test_sliver_subtree(child_id, position, result, walk)
        })
    }

    fn sliver_child_is_visible(node: &RenderNode) -> bool {
        node.as_sliver()
            .and_then(|entry| entry.state().geometry())
            .is_some_and(|geometry| geometry.visible)
    }

    fn sliver_hit_position_minus_paint_offset(
        parent_constraints: &SliverConstraints,
        parent_geometry: &SliverGeometry,
        child_node: &RenderNode,
        position: MainAxisPosition,
        offset: Offset,
    ) -> MainAxisPosition {
        let Some(child_entry) = child_node.as_sliver() else {
            return position;
        };
        let Some(child_constraints) = child_entry.state().constraints() else {
            return position;
        };
        let Some(child_geometry) = child_entry.state().geometry() else {
            return position;
        };

        let (offset_main, offset_cross) = match child_constraints.axis_direction {
            crate::constraints::AxisDirection::LeftToRight
            | crate::constraints::AxisDirection::RightToLeft => (offset.dx, offset.dy),
            crate::constraints::AxisDirection::TopToBottom
            | crate::constraints::AxisDirection::BottomToTop => (offset.dy, offset.dx),
        };
        let parent_physical_main = if parent_constraints
            .growth_direction
            .apply_to_axis_direction(parent_constraints.axis_direction)
            .is_reversed()
        {
            parent_geometry.paint_extent - position.main_axis
        } else {
            position.main_axis
        };
        let child_physical_main = parent_physical_main - offset_main;
        let child_main = if child_constraints
            .growth_direction
            .apply_to_axis_direction(child_constraints.axis_direction)
            .is_reversed()
        {
            child_geometry.paint_extent - child_physical_main
        } else {
            child_physical_main
        };

        MainAxisPosition::new(child_main, position.cross_axis - offset_cross)
    }

    fn box_hit_offset_from_sliver_position(
        constraints: &SliverConstraints,
        geometry: &SliverGeometry,
        child_size: flui_foundation::geometry::Size,
        position: MainAxisPosition,
        offset: Offset,
    ) -> Offset {
        let right_way_up = crate::constraints::right_way_up(
            constraints.axis_direction,
            constraints.growth_direction,
        );

        let (paint_main, paint_cross, child_main_extent) = match constraints.axis_direction {
            crate::constraints::AxisDirection::LeftToRight
            | crate::constraints::AxisDirection::RightToLeft => {
                (offset.dx, offset.dy, child_size.width)
            }
            crate::constraints::AxisDirection::TopToBottom
            | crate::constraints::AxisDirection::BottomToTop => {
                (offset.dy, offset.dx, child_size.height)
            }
        };
        let child_main_axis_position = if right_way_up {
            paint_main
        } else {
            geometry.paint_extent - child_main_extent - paint_main
        };
        let mut local_main = position.main_axis - child_main_axis_position;
        if !right_way_up {
            local_main = child_main_extent - local_main;
        }
        let local_cross = position.cross_axis - paint_cross;

        match constraints.axis_direction {
            crate::constraints::AxisDirection::LeftToRight
            | crate::constraints::AxisDirection::RightToLeft => {
                Offset::new(local_main, local_cross)
            }
            crate::constraints::AxisDirection::TopToBottom
            | crate::constraints::AxisDirection::BottomToTop => {
                Offset::new(local_cross, local_main)
            }
        }
    }

    fn hit_test_sliver_subtree(
        &self,
        id: RenderId,
        position: MainAxisPosition,
        result: &mut flui_interaction::pointer::HitTestResult,
        walk: &mut HitWalk,
    ) -> bool {
        ensure_stack(|| {
            contain_node(result, walk, |result, walk| {
                self.hit_test_sliver_subtree_impl(id, position, result, walk)
            })
        })
    }

    fn hit_test_sliver_subtree_impl(
        &self,
        id: RenderId,
        position: MainAxisPosition,
        result: &mut flui_interaction::pointer::HitTestResult,
        walk: &mut HitWalk,
    ) -> bool {
        let Some(node) = self.render_tree.get(id) else {
            return false;
        };
        if node.layout_unsettled() {
            return false;
        }
        let Some(entry) = node.as_sliver() else {
            return false;
        };
        #[cfg(any(test, feature = "testing"))]
        self.probes.hit_test_node_visited();
        let Some(geometry) = entry.state().geometry() else {
            return false;
        };
        let Some(constraints) = entry.state().constraints() else {
            return false;
        };
        if !(position.main_axis >= 0.0
            && position.main_axis < geometry.hit_test_extent
            && position.cross_axis >= 0.0
            && position.cross_axis < constraints.cross_axis_extent)
        {
            return false;
        }
        let children = node.children();
        // A sliver whose paint panicked hits as a box does (ADR-0478): none of
        // its children is hit.
        let hole = self.paint_poison.contains(id);
        let parent_generation = node.layout_generation();
        let render_object = entry.render_object();
        // Absolute paint size from RenderState — threaded into
        // hit_test_raw for signature uniformity; the sliver hit gate is
        // driver-owned (checked above), so the sliver context ignores it.
        let own_size = entry.state().absolute_paint_size();

        let entries_before = result.len();
        let mut hit_child = |index: usize,
                             override_pos: Option<MainAxisPosition>,
                             // The transform a sliver places a child under is committed with the
                             // child's offset, not handed over by the hit hook, so this is always
                             // `None`: the shared `RenderObject::hit_test_raw` carries it for boxes.
                             _local_transform: Option<Matrix4>|
         -> bool {
            if hole {
                return false;
            }
            let Some(&child_id) = children.get(index) else {
                return false;
            };
            let Some(child_node) = self.render_tree.get(child_id) else {
                return false;
            };
            // See the box walk: a child this pass did not lay out is skipped,
            // matching paint so the two cannot disagree about what is there.
            if !child_node.was_placed_by(id, parent_generation) {
                return false;
            }
            // Rule for whether this closure pushes the child's paint offset
            // onto the `HitTestResult` transform stack: push iff the
            // position handed to the child below was moved into the
            // child's own frame. A sliver protocol without an
            // override-position concept always pushes `paintOffset`
            // regardless of how the caller derived the position, because
            // every call site both repositions and pushes.
            if child_node.as_sliver().is_some() {
                if !Self::sliver_child_is_visible(child_node) {
                    return false;
                }
                if let Some(child_position) = override_pos {
                    // NOT moved into a new frame: a sliver that names the position itself
                    // hands back sliver-local coordinates, of a child it never repositioned.
                    debug_assert_eq!(
                        child_node.offset(),
                        Offset::ZERO,
                        "sliver hit-test override skips the transform-stack push, which is \
                         only sound while the child's committed paint offset is zero; a \
                         supplier with a nonzero offset must route through the non-override \
                         path so the offset gets pushed"
                    );
                    self.hit_test_sliver_child((child_id, child_node), child_position, result, walk)
                } else {
                    let child_offset = child_node.offset();
                    let child_position = Self::sliver_hit_position_minus_paint_offset(
                        constraints,
                        &geometry,
                        child_node,
                        position,
                        child_offset,
                    );
                    result
                        .with_paint_offset(child_offset, |result| {
                            self.hit_test_sliver_child(
                                (child_id, child_node),
                                child_position,
                                result,
                                walk,
                            )
                        })
                        .unwrap_or(false)
                }
            } else if let Some(child_entry) = child_node.as_box() {
                let Some(child_size) = child_entry.state().geometry() else {
                    return false;
                };
                // Moved into the child's own box frame in both branches:
                // `box_hit_offset_from_sliver_position` always decomposes
                // into box-local coordinates, override or not. Both push.
                let child_offset = child_node.offset();
                let child_main_position = override_pos.unwrap_or(position);
                let child_position = Self::box_hit_offset_from_sliver_position(
                    constraints,
                    &geometry,
                    child_size,
                    child_main_position,
                    child_offset,
                );
                result
                    .with_paint_offset(child_offset, |result| {
                        let transform = self.render_tree.child_transform(child_id, child_node);
                        match transform {
                            None => self.hit_test_subtree(child_id, child_position, result, walk),
                            Some(transform) => Self::hit_through_child_transform(
                                transform,
                                child_position,
                                result,
                                |result, position| {
                                    self.hit_test_subtree(child_id, position, result, walk)
                                },
                            ),
                        }
                    })
                    .unwrap_or(false)
            } else {
                false
            }
        };

        let hit = render_object.hit_test_raw(position, children.len(), own_size, &mut hit_child);
        let joins_below =
            !hit.add_self && render_object.joins_hits_below() && result.len() > entries_before;
        if hit.add_self || joins_below {
            let mut targets = render_object.targets();
            targets.pointer = hit.pointer_target.or(targets.pointer);
            targets.cursor = hit.cursor.unwrap_or(targets.cursor);
            result.add(
                targets
                    .into_entry(id)
                    .subtree_entries(result.len() - entries_before),
            );
            if render_object.blocks_hit_slop() {
                walk.record_barrier();
            }
        }
        hit.blocks_below
    }
}

/// Visits one node of a hit walk with its user code contained.
///
/// Every hook the walk calls on a node — `hit_test_transform`, the expanded
/// area, `hit_test` itself (path clippers, flow delegates), the entry's
/// targets — is user code. A panic in any of them makes the node a miss: what
/// its subtree added to the path is taken off it and destroyed under containment (driver and context scopes restore
/// their transforms on unwind), it blocks nothing below, and the payload waits
/// in `walk` until the path is complete. A descendant's panic is contained at
/// the descendant, so its ancestors still decide for themselves.
fn contain_node(
    result: &mut flui_interaction::pointer::HitTestResult,
    walk: &mut HitWalk,
    visit: impl FnOnce(&mut flui_interaction::pointer::HitTestResult, &mut HitWalk) -> bool,
) -> bool {
    let mark = result.len();
    let slop = walk.mark();
    #[expect(
        clippy::disallowed_methods,
        reason = "ADR-0287: a hit-test visit runs contained so ancestors still decide"
    )]
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| visit(result, walk))) {
        Ok(hit) => hit,
        Err(payload) => {
            // The payload is held before anything else runs, so a discarded
            // entry whose metadata destructor panics too cannot replace the
            // failure being reported (ADR-0281).
            walk.contain_panic(payload);
            walk.discard(result.path_mut().split_off(mark));
            // Nor does the failed subtree keep a say in expanded areas: a
            // barrier it hit, or a candidate it recorded, is no longer there.
            walk.roll_back(slop);
            false
        }
    }
}
