//! Serving the lazy hosts between two layout passes: each takes its render object's demand,
//! evicts what the object's region left and builds what the object wants.

use super::BuildOwner;
use crate::element::Lifecycle;
use crate::element::child_manager::{ChildManager, ServicePass, ServiceResult};
use crate::tree::ElementTree;
use flui_foundation::RenderId;
use flui_foundation::panic::FirstPanic;
use flui_rendering::pipeline::PipelineCell;
use std::cell::RefCell;
use std::rc::Rc;

/// What a service pass keeps between frames.
#[derive(Debug, Default)]
pub(super) struct LazyServiceState {
    /// The hosts of the pass under way, empty between passes.
    hosts: Vec<RenderId>,
    /// Whether a host of the last pass left keys unbuilt at its cap.
    left_unbuilt: bool,
}

impl BuildOwner {
    /// Serves every lazy host whose render object stated a demand no service
    /// has met.
    ///
    /// Called by the layout↔build fixpoint and `WidgetsBinding::service_child_requests`
    /// immediately **after** a layout pass and the pipeline borrow
    /// is released, so the render tree is quiescent and no node of it is
    /// entered.
    ///
    /// # Ordering
    ///
    /// 1. Clear the keep-alive table's mark of a release, before any host
    ///    resolves its leases.
    /// 2. Copy the ids of the render objects whose demand is owed. They are
    ///    read, not taken.
    /// 3. For each one that is owed still, clone its manager out of the registry
    ///    and call `ChildManager::service`. A building service that left no key
    ///    unbuilt ends what is owed.
    /// 4. A second `build_scope` expands the newly-built children's subtrees
    ///    (the items' own views, e.g. `Padding(Text)`, need their own build
    ///    pass since a service only mounts the top-level node).
    /// 5. Mark each host whose children changed as needing layout, so the next
    ///    pass measures the render nodes now present.
    /// 6. `finalize_tree` cleans up the evicted children.
    ///
    /// # Every frame path
    ///
    /// `UiRuntime::draw_frame` reaches it through
    /// `WidgetsBinding::service_child_requests` after each `run_frame` drops
    /// the pipeline write-lock, on a platform runner and a headless host alike.
    ///
    /// Returns `true` iff a host did work: its render object was then marked
    /// `needs_layout`, and the caller (the layout↔build fixpoint
    /// in `run_frame_with_layout_builders`) must run another layout pass so
    /// the change is laid out and painted in this same frame.
    pub fn service_child_requests(
        &mut self,
        tree: &mut ElementTree,
        pipeline: &PipelineCell,
    ) -> bool {
        let mut failure = FirstPanic::new();
        let worked = failure
            .contain(|| self.service_child_requests_impl(tree, pipeline, ServicePass::Build));
        // The end of the frame: the evicted children, and those of a host a reconcile removed.
        // With nothing to unmount the `GlobalKey` declarations of the frame have their verdict still.
        failure.contain(|| self.finalize_tree(tree));
        failure.resume();
        worked.unwrap_or(false)
    }

    /// [`Self::service_child_requests`] as run between two layout passes of
    /// the same frame's fixpoint.
    ///
    /// Identical servicing with no finalize step: the fixpoint finalizes once,
    /// after its last pass. Verification of the `GlobalKey` reservations is a
    /// per-*frame* verdict (ADR-0050): two lazy slivers that both declare one
    /// key in the same frame must be seen by one verification, and the fixpoint
    /// may service them in different passes. So is the unmount of a child that
    /// carries a key, which another host may take in a later pass.
    pub(crate) fn service_child_requests_between_passes(
        &mut self,
        tree: &mut ElementTree,
        pipeline: &PipelineCell,
    ) -> bool {
        self.service_child_requests_impl(tree, pipeline, ServicePass::Build)
    }

    /// Evict by the regions of the last layout pass and leave the wanted keys
    /// with their render objects: the evict-before-paint step of a frame whose
    /// lazy band did not settle within its pass budget.
    ///
    /// The fixpoint stops servicing when the budget trips, so the residents
    /// the last pass's region no longer covers would otherwise stay attached
    /// through the frame's final layout and paint: positioned nowhere by
    /// that layout (the walk positions the region's children only) yet painted,
    /// hit-tested, and assembled into semantics at whatever offset they
    /// last had. Evicting them here, and marking their sliver for the
    /// final layout, means nothing outside the committed region exists when
    /// the frame paints, but for a resident a reconcile moved, which waits for
    /// the wanted keys to be built (ADR-0453 §6): a sliver paints, hit-tests and
    /// describes the children its layout showed alone. The hosts stay owed, so
    /// the post-frame service builds the wanted keys for the next frame: the
    /// deferral the budget asked for, without the stale residents.
    pub(crate) fn service_child_requests_evict_only(
        &mut self,
        tree: &mut ElementTree,
        pipeline: &PipelineCell,
    ) -> bool {
        self.service_child_requests_impl(tree, pipeline, ServicePass::EvictOnly)
    }

    /// Whether a host of the last service pass left keys unbuilt at its cap: a
    /// window that takes several services to fill, and no sign of a band that
    /// does not settle.
    pub(in crate::owner) fn left_lazy_keys_unbuilt(&self) -> bool {
        self.lazy_service.left_unbuilt
    }

    fn service_child_requests_impl(
        &mut self,
        tree: &mut ElementTree,
        pipeline: &PipelineCell,
        pass: ServicePass,
    ) -> bool {
        // Before any early return: this pass follows a layout, with or without a host to serve.
        self.keep_alive.clear_mark();
        self.lazy_service.left_unbuilt = false;

        let mut hosts = std::mem::take(&mut self.lazy_service.hosts);
        let mut failure = FirstPanic::new();
        pipeline.with(|pipeline_owner| pipeline_owner.copy_pending_lazy_hosts(&mut hosts));
        hosts.retain(|&id| !self.waits_out_of_tree(tree, id));
        // A subscriber that panics here is held until the hosts ask again.
        if !hosts.is_empty() {
            failure.contain(|| {
                tracing::debug!(
                    hosts = hosts.len(),
                    "service_child_requests: draining lazy-sliver pending buffers"
                );
            });
        }
        if failure.is_held() {
            // No host was served, and none asked for the frame that serves it.
            hosts.retain(|id| self.child_manager_registry.borrow().contains_key(id));
            mark_hosts_for_layout(pipeline, &hosts, &mut failure);
            self.keep_host_buffer(hosts);
            failure.resume();
            return false;
        }
        if hosts.is_empty() {
            self.lazy_service.hosts = hosts;
            return false;
        }

        // `hosts[..worked]` are the ones to lay out again; the pass is past them.
        let mut worked = 0;
        let mut failed_host = None;
        for at in 0..hosts.len() {
            let id = hosts[at];
            // The service of an earlier host may have removed this one.
            if !pipeline.with(|pipeline_owner| pipeline_owner.is_pending_lazy_host(id))
                || self.waits_out_of_tree(tree, id)
            {
                continue;
            }
            // The registry's borrow ends here: a service registers and unregisters managers.
            let manager = self.child_manager_registry.borrow().get(&id).map(Rc::clone);
            let Some(manager) = manager else {
                // No host to serve it yet: its demand waits for one.
                continue;
            };
            let service_result =
                failure.contain(|| self.serve_host(&manager, pass, tree, pipeline));
            let unbuilt = match service_result {
                Some(ServiceResult::Settled) => false,
                Some(ServiceResult::Worked { unbuilt }) => {
                    hosts[worked] = id;
                    worked += 1;
                    unbuilt
                }
                None => {
                    failure.contain(|| manager.borrow_mut().restore_unserved(pipeline));
                    failed_host = manager.borrow().host();
                    hosts[worked] = id;
                    worked += 1;
                    break;
                }
            };
            self.lazy_service.left_unbuilt |= unbuilt;
            if pass == ServicePass::Build && !unbuilt {
                pipeline.with_mut(|pipeline_owner| pipeline_owner.settle_lazy_host(id));
            }
        }
        hosts.truncate(worked);

        // `build_scope_impl`, not `build_scope`: this can run more than
        // once per frame (once per fixpoint pass), and must NOT reset the
        // mid-drain absorb budget each time. That reset is exactly once
        // per frame, in `build_scope` itself.
        if !failure.is_held() {
            failure.contain(|| self.build_scope_impl(tree));
        }
        if let Some(host) = failed_host {
            self.withdraw_error_view(tree, host, &mut failure);
        }
        // The failed host asks again for what it lacks. Those the pass did not reach are owed
        // still, with their demands untaken, and the frame this mark asks for serves them.
        mark_hosts_for_layout(pipeline, &hosts, &mut failure);
        self.keep_host_buffer(hosts);
        failure.resume();
        worked > 0
    }

    /// Whether the lazy host at `id` left the tree and waits to be claimed or unmounted. It is owed
    /// its service still, and has it where it is claimed: until then its render object is detached,
    /// and the token of that batch would not hold a child built under it.
    fn waits_out_of_tree(&self, tree: &ElementTree, id: RenderId) -> bool {
        if self.inactive_elements.is_empty() {
            return false;
        }
        let manager = self.child_manager_registry.borrow().get(&id).map(Rc::clone);
        manager
            .and_then(|manager| manager.borrow().host())
            .and_then(|host| tree.get(host))
            .is_some_and(|node| node.element().lifecycle() == Lifecycle::Inactive)
    }

    fn keep_host_buffer(&mut self, mut hosts: Vec<RenderId>) {
        hosts.clear();
        self.lazy_service.hosts = hosts;
    }

    /// One service of the host `manager` manages, with this owner lent to it field by field. A
    /// frame the service comes to owe is asked for when it returns, or unwinds.
    fn serve_host(
        &mut self,
        manager: &Rc<RefCell<dyn ChildManager>>,
        pass: ServicePass,
        tree: &mut ElementTree,
        pipeline: &PipelineCell,
    ) -> ServiceResult {
        struct OwedWakeGuard<'a> {
            inbox: &'a super::super::external_build_inbox::ExternalBuildInbox,
            owed: bool,
        }
        impl Drop for OwedWakeGuard<'_> {
            fn drop(&mut self) {
                if self.owed {
                    self.inbox.owe_frame(true);
                }
            }
        }
        let mut wake_guard = OwedWakeGuard {
            inbox: &self.external_inbox,
            owed: false,
        };

        // Inline split-borrow (same pattern as `build_scope` catch_unwind).
        let partitioned_dirty_count = self.partitioned_dirty_count();
        let mut inline_owner = super::super::ElementOwner {
            tree_seal: &mut self.tree_seal,
            global_keys: &mut self.global_keys,
            global_key_reservations: &mut self.global_key_reservations,
            dirty_elements: &mut self.dirty_elements,
            partitioned_dirty_count,
            dirty_reasons: &mut self.dirty_reasons,
            inactive_elements: &mut self.inactive_elements,
            retired_stack: &mut self.retired_stack,
            pending_dependency_changes: &mut self.pending_dependency_changes,
            keep_alive: &self.keep_alive,
            unmount_hooks: &self.unmount_hooks,
            frame_wake: super::super::element_owner::FrameWake::AfterPass(&mut wake_guard.owed),
            external_inbox: &self.external_inbox,
            external_scheduler: &self.scheduler,
            build_view: None,
            child_manager_registry: &self.child_manager_registry,
            layout_builder_registry: &self.layout_builder_registry,
            focus_manager: &self.focus_manager,
            tap_regions: &self.tap_regions,
            lifecycle_handle: &self.lifecycle_handle,
            window_handle: &self.window_handle,
            async_driver: &self.async_driver,
            post_frame_handle: &self.post_frame_handle,
            capabilities: &self.capabilities,
            flush_registry: &self.flush_registry,
            interaction_dispatch: &self.interaction_dispatch,
            collects_semantics: self.collects_semantics,
            hit_test_handle: &self.hit_test_handle,
            global_key_scope: &mut self.global_key_scope,
            owner_tag: self.owner_tag,
            tree_observer: &mut self.tree_observer,
            recovered_panics: &mut self.recovered_panics,
            element_counts: &self.element_counts,
            build_profiles: &self.build_profiles,
            #[cfg(any(flui_dev_reload, feature = "testing"))]
            kept_image: &mut self.kept_image,
            child_views_scratch: &mut self.child_views_scratch,
            expected_child_views: 0,
            build_recovered: None,
            reactive: &self.reactive,
            lifecycle_panic_handoff: &self.lifecycle_panic_handoff,
        };
        manager
            .borrow_mut()
            .service(pass, tree, &mut inline_owner, pipeline)
    }
}

/// Has every host in `hosts` laid out again.
///
/// A mark wakes the host of the window. A panic of the wake goes to `failure`, and every other
/// render object is marked all the same.
fn mark_hosts_for_layout(pipeline: &PipelineCell, hosts: &[RenderId], failure: &mut FirstPanic) {
    if hosts.is_empty() {
        return;
    }
    pipeline.with_mut(|pipeline_owner| {
        for &id in hosts {
            failure.contain(|| pipeline_owner.mark_needs_layout(id));
        }
    });
}

#[cfg(test)]
mod tests {
    use std::rc::Rc;

    use crate::testing::lazy_page::LazyPage;
    use crate::testing::lazy_window::{LazyWindow, lazy_window};
    use crate::view::{ErrorView, ViewExt};

    /// A service that finds no manager for a host takes nothing from it: the demand waits, owed,
    /// and is met by the first service after the manager registers.
    #[test]
    fn a_host_without_a_manager_keeps_its_demand_until_one_registers() {
        let row = Rc::new(|_| Some(ErrorView::new("a row").boxed()));
        let mut page = LazyPage::new(vec![lazy_window(LazyWindow::new(0..3), 3, row).boxed()]);
        page.layout();
        let managers = page.owner.child_manager_registry.take();
        assert_eq!(managers.len(), 1);

        for _ in 0..2 {
            assert!(!page.service());
            assert_eq!(page.rows(0), [0; 0]);
            assert_eq!(page.wanted(0), Some(vec![0, 1, 2]));
            assert!(page.is_owed(0));
        }

        page.owner.child_manager_registry.replace(managers);
        assert!(page.service());
        assert_eq!(page.rows(0), [0, 1, 2]);
        assert!(!page.is_owed(0));
    }
}
