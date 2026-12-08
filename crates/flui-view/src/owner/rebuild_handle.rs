//! [`RebuildHandle`] — the `'static` "rebuild this element later" token
//! (ADR-0018).
//!
//! # What this is
//!
//! An owned, cloneable, thread-safe capability to schedule **one specific
//! element** for rebuild on the next frame. It is what a `ViewState` captures in
//! `create_state` so that a callback firing later — an async completion, a stream
//! event, a worker thread — can ask for a rebuild without holding any borrow of
//! the tree, the owner, or the context.
//!
//! # It invents nothing
//!
//! `RebuildHandle` is a thin newtype over the channel `AnimatedView` has always
//! used: [`ExternalBuildScheduler`] + an [`ElementId`]. Calling
//! [`schedule`](RebuildHandle::schedule) inserts the id and a typed
//! [`RebuildReason`] into `BuildOwner::external_inbox`.
//! A burst of calls between frames collapses to one entry while retaining every
//! distinct cause; only the first asks the binding for a frame.
//! `BuildOwner::build_scope` absorbs that inbox throughout the drain — at the
//! top of every heap pop, not only once at the start — so a
//! `schedule` call made from a build already in progress joins that SAME
//! drain instead of waiting for the next frame. Either way, the element is
//! marked dirty and rebuilt on the frame thread, never inline at `schedule`
//! time.
//!
//! So `schedule(reason)` **never touches the element tree, the render tree, or the
//! pipeline**. It writes to a mutex-guarded map and calls one `Fn()`. Everything
//! that mutates a tree happens later, synchronously, inside `build_scope`.
//!
//! # Where it may be acquired
//!
//! From `create_state` / `init_state` / `did_change_dependencies` — lifecycle hooks, not
//! `build`. Acquiring a handle inside `build` (or any layout/paint path) and
//! scheduling from it is how you write an unbounded rebuild loop.
//! An out-of-catalog `mark_needs_build` driver is allowed only when it
//! cannot be reached from `build`/`layout`/`paint`. Here the type system
//! is that gate (ADR-0078): the
//! handle comes from `LifecycleContext::rebuild_handle`, and `build`
//! receives a `BuildContext`, which has no such method.
//!
//! # Stale handles are inert
//!
//! A handle can outlive its element (the subtree was reconciled away while an
//! async task was still in flight). Scheduling then queues an id whose node is
//! gone; the `build_scope` drain looks the node up (`tree.get(id)`), finds
//! nothing, and the processing loop skips it (`let Some(node) = tree.get_mut(id)
//! else { continue }`). No panic, no resurrection. A handle taken before mount
//! (no scheduler, no id yet) is inert by construction — see
//! [`RebuildHandle::is_active`].

use flui_foundation::ElementId;

use super::RebuildReason;
use super::build_owner::ExternalBuildScheduler;

/// The live half of a [`RebuildHandle`].
#[derive(Clone)]
struct Active {
    /// Shared inbox + frame-request hook. Cloneable and `Send + Sync`.
    scheduler: ExternalBuildScheduler,
    /// The element to rebuild.
    element: ElementId,
}

/// A `Clone + Send + Sync + 'static` capability to schedule one element's
/// rebuild.
///
/// Obtain one from [`LifecycleContext::rebuild_handle`](crate::context::LifecycleContext::rebuild_handle)
/// in `StatefulView::create_state`, keep it in your `ViewState`, and call
/// [`schedule`](Self::schedule) from a completion callback on any thread.
///
/// The rebuild itself runs on the frame thread during the next frame's build
/// phase. Nothing is mutated at `schedule(reason)` time beyond the shared inbox.
///
/// # Example
///
/// ```rust,ignore
/// struct WorkerState {
///     rebuild: RebuildHandle,
///     result: Arc<Mutex<Option<Value>>>,
/// }
///
/// impl StatefulView for Worker {
///     type State = WorkerState;
///
///     fn create_state(&self, ctx: &dyn LifecycleContext) -> WorkerState {
///         // The state is born bound: the handle is a field, not an `Option`.
///         WorkerState { rebuild: ctx.rebuild_handle(), result: Arc::default() }
///     }
/// }
///
/// impl ViewState<Worker> for WorkerState {
///     fn init_state(&mut self, _ctx: &dyn LifecycleContext) {
///         let rebuild = self.rebuild.clone();
///         let result = Arc::clone(&self.result);
///         std::thread::spawn(move || {
///             *result.lock() = Some(expensive());
///             rebuild.schedule(RebuildReason::StateChange);
///             // Rebuilds on the next frame, on the frame thread.
///         });
///     }
///     // `build` reads `self.result`.
/// }
/// ```
#[derive(Clone)]
pub struct RebuildHandle {
    /// `None` when the handle was minted before the element was mounted (no
    /// scheduler / no stamped id). Such a handle is permanently inert.
    inner: Option<Active>,
}

impl RebuildHandle {
    /// A handle bound to `element`, scheduling through `scheduler`.
    pub(crate) fn new(scheduler: ExternalBuildScheduler, element: ElementId) -> Self {
        Self {
            inner: Some(Active { scheduler, element }),
        }
    }

    /// A handle that does nothing.
    ///
    /// Minted when no scheduler or element id is available yet — an
    /// `ElementCore` before `ElementTree::insert` stamps it. Calling
    /// [`schedule`](Self::schedule) on one is a no-op, not a panic: the
    /// pre-mount window is a legitimate state, not a bug.
    pub(crate) fn inert() -> Self {
        Self { inner: None }
    }

    /// Schedule the owning element for rebuild, and request a frame if one is
    /// not already pending.
    ///
    /// Called between frames, the rebuild runs on the next `build_scope`.
    /// Called from a build already in progress (this handle's owner, or any
    /// other element, calling it synchronously on the owner thread), the
    /// rebuild joins that SAME `build_scope` drain instead — absorbed at the
    /// top of the drain's next heap pop, not deferred a whole frame. Either way
    /// this call itself only writes to the shared inbox
    /// the tree inline.
    ///
    /// Callable from **any thread**. Idempotent within one absorption window:
    /// repeated calls collapse to a single queued rebuild and a single frame
    /// request, because the inbox is a map keyed by element id. Distinct
    /// reasons are retained even though the element itself is rebuilt only
    /// once per absorption.
    ///
    /// Inert when the handle is inert, and harmless when the element has since
    /// been unmounted — `build_scope` skips ids whose node is gone.
    ///
    /// Never unwinds when the frame-request hook fails: the failure is
    /// reported, the rebuild stays queued and the frame request stays owed,
    /// so code that schedules and then keeps working always finishes.
    pub fn schedule(&self, reason: RebuildReason) {
        if let Some(active) = &self.inner {
            active.scheduler.schedule(active.element, reason);
        }
    }

    /// The element this handle rebuilds, or `None` if inert.
    #[must_use]
    pub fn element_id(&self) -> Option<ElementId> {
        self.inner.as_ref().map(|active| active.element)
    }

    /// Whether [`schedule`](Self::schedule) can do anything at all.
    ///
    /// `false` for a handle minted before mount or whose owner has closed. It does **not** report
    /// whether the element is still in the tree — a handle cannot know that, and
    /// scheduling a dead element is already a safe no-op.
    #[must_use]
    pub fn is_active(&self) -> bool {
        self.inner
            .as_ref()
            .is_some_and(|active| active.scheduler.is_active())
    }
}

impl std::fmt::Debug for RebuildHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.inner {
            Some(active) => f
                .debug_struct("RebuildHandle")
                .field("element", &active.element)
                .finish_non_exhaustive(),
            None => f
                .debug_struct("RebuildHandle")
                .field("inert", &true)
                .finish(),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use flui_objects::RenderSizedBox;
    use flui_rendering::{
        pipeline::{PipelineCell, PipelineOwner},
        protocol::BoxProtocol,
    };

    use crate::{
        LifecycleContext, RebuildHandle, RebuildReason,
        context::BuildContext,
        owner::BuildOwner,
        tree::ElementTree,
        view::{IntoView, RenderView, RootRenderView, StatefulView, View, ViewExt, ViewState},
    };

    /// A stateful view whose state hands the `RebuildHandle` it was created
    /// with to the test.
    #[derive(Clone, Debug)]
    struct Capturing {
        /// Where `create_state` parks the handle it was given.
        captured: Arc<flui_foundation::sync::CrossThreadMutex<Option<RebuildHandle>>>,
        /// Counts `build` calls, to observe that a schedule caused a rebuild.
        builds: Arc<AtomicUsize>,
    }

    #[derive(Debug)]
    struct CapturingState {
        builds: Arc<AtomicUsize>,
    }

    impl StatefulView for Capturing {
        type State = CapturingState;

        fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
            // The capability outlives the borrow of `ctx`.
            let _prev = self.captured.lock().replace(ctx.rebuild_handle());
            CapturingState {
                builds: Arc::clone(&self.builds),
            }
        }
    }
    impl ViewState<Capturing> for CapturingState {
        fn build(&self, _view: &Capturing, _ctx: &dyn BuildContext) -> impl IntoView {
            self.builds.fetch_add(1, Ordering::Relaxed);
            Leaf
        }
    }

    impl View for Capturing {
        fn create_element(self: std::rc::Rc<Self>) -> crate::element::ElementKind {
            crate::element::ElementKind::stateful(self)
        }
    }

    /// A render leaf so the stateful view has something to build.
    #[derive(Clone, Debug)]
    struct Leaf;

    impl RenderView for Leaf {
        type Protocol = BoxProtocol;
        type RenderObject = RenderSizedBox;

        fn create_render_object(
            &self,
            _ctx: &crate::RenderObjectContext<'_>,
        ) -> Self::RenderObject {
            RenderSizedBox::new(Some(1.0), Some(1.0))
        }

        fn update_render_object(
            &self,
            _ctx: &crate::RenderObjectContext<'_>,
            _render_object: &mut Self::RenderObject,
        ) -> flui_rendering::RenderUpdateImpact {
            flui_rendering::RenderUpdateImpact::NONE
        }
    }

    impl View for Leaf {
        fn create_element(self: std::rc::Rc<Self>) -> crate::element::ElementKind {
            crate::element::ElementKind::render_variable(self)
        }
    }

    /// Mount `Capturing` under a render root and return the owner, tree, the
    /// captured handle, the build counter, and the *stateful* element's id.
    fn mount() -> (
        BuildOwner,
        ElementTree,
        RebuildHandle,
        Arc<AtomicUsize>,
        flui_foundation::ElementId,
    ) {
        let captured = Arc::new(flui_foundation::sync::CrossThreadMutex::new(None));
        let builds = Arc::new(AtomicUsize::new(0));
        let view = Capturing {
            captured: Arc::clone(&captured),
            builds: Arc::clone(&builds),
        };

        let mut owner = BuildOwner::new();
        let mut tree = ElementTree::new();
        // Production shape (the bootstrap idiom): a render root carries the
        // stateful view, so every render descendant mounts with a render
        // parent — the component element pass-throughs `RootRenderElement`'s
        // render id down to `Leaf`. A render-less root with a pipeline owner
        // would orphan `Leaf`'s render object (the mount-time refusal shape).
        let render_root = RootRenderView::new(view);
        let render_root_element = tree.mount_root_with_pipeline_owner(
            &render_root.boxed(),
            Some(PipelineCell::new(PipelineOwner::new(
                flui_rendering::TextContextHandle::standalone(),
            ))),
            &mut owner.element_owner_mut(),
        );

        // `create_state` runs during the first build, which also reconciles the
        // content child under the render root.
        owner.schedule_build_for(render_root_element, 0, RebuildReason::InitialMount);
        owner.build_scope(&mut tree);

        let root = tree
            .get(render_root_element)
            .map(|node| node.child_ids()[0])
            .expect("the stateful element must sit under the render root after the mount build");
        let handle = captured
            .lock()
            .clone()
            .expect("create_state must have captured a handle");
        (owner, tree, handle, builds, root)
    }

    // ── 1. captured in create_state, usable afterwards ──────────────────────

    // ── 2. coalescing ───────────────────────────────────────────────────────

    // ── 3. cross-thread ─────────────────────────────────────────────────────

    /// `schedule(reason)` is callable from another thread and rebuilds on the frame
    /// thread. Nothing is built off-thread: the build counter cannot move until
    /// `build_scope` runs here.
    fn rebuild_handle_schedules_from_another_thread_and_builds_on_the_frame_thread() {
        let (mut owner, mut tree, handle, builds, _root) = mount();
        let before = builds.load(Ordering::Relaxed);

        let worker = std::thread::spawn(move || {
            handle.schedule(RebuildReason::AsyncCompletion);
            std::thread::current().id()
        });
        let worker_thread = worker.join().expect("worker must not panic");
        assert_ne!(worker_thread, std::thread::current().id());

        assert_eq!(owner.pending_external_builds(), 1);
        assert_eq!(
            builds.load(Ordering::Relaxed),
            before,
            "no build may happen off the frame thread"
        );

        owner.build_scope(&mut tree);
        assert_eq!(builds.load(Ordering::Relaxed), before + 1);
    }

    // ── 4. stale handle ─────────────────────────────────────────────────────

    /// A handle outliving its element is inert: scheduling queues an id whose
    /// node is gone, and the drain skips it. No panic, no resurrection.
    fn rebuild_handle_outliving_its_element_is_inert() {
        let (mut owner, mut tree, handle, builds, root) = mount();
        let before = builds.load(Ordering::Relaxed);

        tree.remove(root, &mut owner.element_owner_mut());
        assert!(tree.get(root).is_none(), "element is gone");

        handle.schedule(RebuildReason::StateChange);
        owner.build_scope(&mut tree);

        assert_eq!(
            builds.load(Ordering::Relaxed),
            before,
            "a dead element must not rebuild"
        );
        assert_eq!(owner.pending_external_builds(), 0, "inbox still drained");
    }

    #[test]
    fn rebuild_handle_matrix() {
        crate::table_test::run_table(
            "rebuild_handle_matrix",
            &[
                (
                    "rebuild_handle_schedules_from_another_thread_and_builds_on_the_frame_thread",
                    rebuild_handle_schedules_from_another_thread_and_builds_on_the_frame_thread
                        as fn(),
                ),
                (
                    "rebuild_handle_outliving_its_element_is_inert",
                    rebuild_handle_outliving_its_element_is_inert as fn(),
                ),
            ],
        );
    }

    // ── 5. frame request ────────────────────────────────────────────────────
}
