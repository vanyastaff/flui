//! The tree an Android view's node provider answers from: the AccessKit
//! adapter, the handlers it calls, and whether an accessibility service is
//! enabled to read it. Pure Rust over [`ProvidedAdapter`], so its rules run on
//! every host; `accessibility::android` holds it over `accesskit_android`'s
//! adapter.
//!
//! # One thread
//!
//! Every call reaches it on the Java main thread: the node provider's
//! native methods, the updates and hovers the owner posts there, and the
//! accessibility manager's report. The adapter is checked out of a
//! [`CrossThreadMutex<Option<_>>`] for the duration of a call, and a call that
//! finds it already checked out is a call made from inside another one on the
//! same thread: it answers [`Busy`].
//!
//! # When the tree is built
//!
//! The tree is built only while Android reports an accessibility service
//! enabled ([`ProvidedTree::services_changed`], the only writer of that
//! fact). The report itself tells the composition root, which builds the
//! whole tree before the service asks for a node: a reader that connects,
//! waits for the screen to settle, reads it once and leaves, as
//! `uiautomator dump` does, gets no second question in. The bridge keeps
//! that tree and applies what is published after it. The first question
//! that reaches the adapter (a node provider call, a touch-exploration
//! hover) runs its activation, which answers the tree as it is and tells the
//! root again. When the report turns to none, the adapter goes back to
//! its first state, which holds no tree and drops every update, the bridge
//! keeps no tree, and the root is told, which stops building the
//! tree until a service is reported again.
//!
//! A question while no service is enabled (Assist structure, the autofill
//! framework's compatibility mode, a hover posted before the report) is
//! answered from a placeholder tree, the composition root is not told, and
//! the placeholder is dropped before the call returns: nothing outside a
//! service's presence turns the root's semantics on.
//!
//! # What the adapter takes
//!
//! An adapter that answered its activation with no tree holds a placeholder,
//! which only a whole tree replaces: a fragment handed to it would be taken
//! for a whole tree. A fragment reaching it then is dropped, and the root is
//! asked for the whole tree again.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use accesskit::{ActivationHandler, TreeUpdate};
use flui_foundation::sync::CrossThreadMutex;

use crate::accessibility::bridge::{Action, Activation, AdapterTree, BridgeShared};
use crate::owner::panic_boundary::{AfterPanic, os_entry};

/// What the tree needs of an AccessKit adapter: its first state, which holds
/// no tree, and an update applied only while a tree is held.
pub(crate) trait ProvidedAdapter: Default + Send {
    /// The events an applied update raises, which the caller raises once the
    /// adapter is no longer borrowed.
    type Events;

    /// Apply `update` while the adapter holds a tree; drop it otherwise. An
    /// adapter holding a placeholder takes only a whole tree.
    fn update_if_active(&mut self, update: TreeUpdate) -> Option<Self::Events>;
}

/// What the tree and its activation handler share on the one thread.
struct Watch {
    /// Whether Android reports an accessibility service enabled.
    services_enabled: AtomicBool,
    adapter_tree: CrossThreadMutex<AdapterTree>,
}

/// The adapter's activation handler: the bridge's own while a service is
/// enabled, and otherwise one that answers no tree and tells nobody.
pub(crate) struct ServiceActivation {
    activation: Activation,
    watch: Arc<Watch>,
}

impl ActivationHandler for ServiceActivation {
    fn request_initial_tree(&mut self) -> Option<TreeUpdate> {
        os_entry(
            "AccessKit's activation",
            (),
            AfterPanic::Answer(|()| None),
            || {
                let answer = if self.watch.services_enabled.load(Ordering::Acquire) {
                    self.activation.request_initial_tree()
                } else {
                    None
                };
                *self.watch.adapter_tree.lock() = if answer.is_some() {
                    AdapterTree::Tree
                } else {
                    AdapterTree::Placeholder
                };
                answer
            },
        )
    }
}

/// The adapter with the handlers it calls.
pub(crate) struct AdapterWithHandlers<A> {
    pub(crate) adapter: A,
    pub(crate) activation: ServiceActivation,
    pub(crate) action: Action,
}

/// A call made from inside another call into the adapter, on the same thread:
/// TalkBack answering an event by asking for node info while the adapter is
/// still borrowed, or a listener re-entering it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Busy;

/// The tree one view's node provider answers from (see the module doc).
pub(crate) struct ProvidedTree<A: Send> {
    shared: Arc<BridgeShared>,
    adapter: CrossThreadMutex<Option<AdapterWithHandlers<A>>>,
    watch: Arc<Watch>,
    /// Set by a report of no service that must tell the composition root;
    /// it takes effect once no call is inside the adapter.
    stop_pending: AtomicBool,
}

impl<A: ProvidedAdapter> ProvidedTree<A> {
    /// A tree not started yet, over the bridge's `shared` state, with no
    /// service reported enabled.
    pub(crate) fn new(shared: Arc<BridgeShared>) -> Self {
        let watch = Arc::new(Watch {
            services_enabled: AtomicBool::new(false),
            adapter_tree: CrossThreadMutex::new(AdapterTree::Nothing),
        });
        Self {
            adapter: CrossThreadMutex::new(Some(AdapterWithHandlers {
                adapter: A::default(),
                activation: ServiceActivation {
                    activation: Activation(Arc::clone(&shared)),
                    watch: Arc::clone(&watch),
                },
                action: Action(Arc::clone(&shared)),
            })),
            shared,
            watch,
            stop_pending: AtomicBool::new(false),
        }
    }

    /// Run `f` with the adapter. Then, with no call inside it, a tree no
    /// service may read ends, as a stop that arrived meanwhile does.
    ///
    /// # Errors
    ///
    /// [`Busy`] when a call on this thread is already inside the adapter.
    pub(crate) fn with<R>(
        &self,
        f: impl FnOnce(&mut AdapterWithHandlers<A>) -> R,
    ) -> Result<R, Busy> {
        struct Lease<'a, A: Send> {
            slot: &'a CrossThreadMutex<Option<AdapterWithHandlers<A>>>,
            adapter: Option<AdapterWithHandlers<A>>,
        }
        impl<A: Send> Drop for Lease<'_, A> {
            fn drop(&mut self) {
                if let Some(adapter_with_handlers) = self.adapter.take() {
                    *self.slot.lock() = Some(adapter_with_handlers);
                }
            }
        }
        let Some(taken) = self.adapter.lock().take() else {
            return Err(Busy);
        };
        let answer = {
            let mut lease = Lease {
                slot: &self.adapter,
                adapter: Some(taken),
            };
            f(lease.adapter.as_mut().expect("checked out"))
        };
        self.settle();
        Ok(answer)
    }

    /// Apply an update the owner published: dropped by an adapter that holds
    /// nothing, as after a stop; a fragment for a placeholder is dropped and
    /// the whole tree asked for again.
    ///
    /// # Errors
    ///
    /// [`Busy`] when a call on this thread is inside the adapter. Posted work
    /// runs from the Java main thread's looper, never from inside a call into
    /// the adapter, so a posted update does not meet it.
    pub(crate) fn apply(&self, update: TreeUpdate) -> Result<Option<A::Events>, Busy> {
        let mut fragment_refused = false;
        let events = self.with(|adapter_with_handlers| {
            let adapter_tree = *self.watch.adapter_tree.lock();
            match adapter_tree {
                AdapterTree::Nothing => None,
                AdapterTree::Placeholder if update.tree.is_none() => {
                    fragment_refused = true;
                    None
                }
                AdapterTree::Placeholder | AdapterTree::Tree => {
                    let events = adapter_with_handlers.adapter.update_if_active(update);
                    *self.watch.adapter_tree.lock() = AdapterTree::Tree;
                    events
                }
            }
        })?;
        if fragment_refused {
            self.shared.request_whole_tree();
        }
        Ok(events)
    }

    /// Android reports whether any accessibility service is enabled; the
    /// only writer of that fact. The first report of one tells the
    /// composition root to build the whole tree (see the module doc), and a
    /// repeated one tells nobody. With none, the tree ends: the root is told
    /// when a service was reported before or the bridge reads attached, and a
    /// repeated report of none tells nobody. With a call inside the adapter,
    /// the tree ends as that call returns.
    pub(crate) fn services_changed(&self, enabled: bool) {
        let was_enabled = self.watch.services_enabled.swap(enabled, Ordering::AcqRel);
        if !enabled && (was_enabled || self.shared.is_active()) {
            self.stop_pending.store(true, Ordering::Release);
        }
        self.settle();
        // A stop still waiting for a call inside the adapter tells the root
        // of both, in their order, as it ends the tree.
        if enabled && !was_enabled && !self.stop_pending.load(Ordering::Acquire) {
            self.shared.notify_activation(true);
        }
    }

    /// End the tree when a stop is pending or no service may read what the
    /// adapter holds, unless a call is inside the adapter. The adapter's tree
    /// is dropped and the borrow released before the composition root is
    /// told: its listener is user code, which may call back in. A service
    /// reported while the stop was pending is told after it.
    fn settle(&self) {
        let tell = self.stop_pending.load(Ordering::Acquire);
        let unread = !self.watch.services_enabled.load(Ordering::Acquire)
            && *self.watch.adapter_tree.lock() != AdapterTree::Nothing;
        if !tell && !unread {
            return;
        }
        let ended = {
            let mut slot = self.adapter.lock();
            let Some(adapter_with_handlers) = slot.as_mut() else {
                return;
            };
            self.stop_pending.store(false, Ordering::Release);
            *self.watch.adapter_tree.lock() = AdapterTree::Nothing;
            std::mem::take(&mut adapter_with_handlers.adapter)
        };
        drop(ended);
        if tell {
            self.shared.deactivate();
            if self.watch.services_enabled.load(Ordering::Acquire) {
                self.shared.notify_activation(true);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;
    use std::sync::Arc;

    use accesskit::{ActivationHandler, Node, NodeId, Role, TreeId, TreeInfo, TreeUpdate};
    use flui_foundation::sync::CrossThreadMutex;

    use super::{AdapterWithHandlers, Busy, ProvidedAdapter, ProvidedTree};
    use crate::accessibility::bridge::BridgeShared;

    /// What `accesskit_android`'s adapter holds.
    #[derive(Debug, Default)]
    enum AdapterState {
        #[default]
        Inactive,
        Placeholder,
        Active(TreeUpdate),
    }

    /// An adapter that refuses what `accesskit_android`'s does: it holds
    /// nothing until its activation, drops every update then, and takes a
    /// fragment for its placeholder as the whole tree, which its tree
    /// refuses with a panic (`TreeUpdate::tree must be Some`).
    #[derive(Default)]
    struct HeldTree {
        state: AdapterState,
        applied: usize,
    }

    impl ProvidedAdapter for HeldTree {
        type Events = ();

        fn update_if_active(&mut self, update: TreeUpdate) -> Option<()> {
            match self.state {
                AdapterState::Inactive => return None,
                AdapterState::Placeholder => assert!(
                    update.tree.is_some(),
                    "TreeUpdate::tree must be Some when a placeholder is replaced"
                ),
                AdapterState::Active(_) => {}
            }
            self.state = AdapterState::Active(update);
            self.applied += 1;
            Some(())
        }
    }

    /// A question reaching the adapter (node info, a hover), as
    /// `accesskit_android` runs it: the activation when it holds nothing.
    fn question(adapter_with_handlers: &mut AdapterWithHandlers<HeldTree>) {
        if matches!(adapter_with_handlers.adapter.state, AdapterState::Inactive) {
            adapter_with_handlers.adapter.state =
                match adapter_with_handlers.activation.request_initial_tree() {
                    Some(tree) => AdapterState::Active(tree),
                    None => AdapterState::Placeholder,
                };
        }
    }

    /// A whole tree of one button labelled `label`.
    fn whole(label: &str) -> TreeUpdate {
        let root = NodeId(1);
        let mut node = Node::new(Role::Button);
        node.set_label(label.to_owned());
        TreeUpdate {
            nodes: vec![(root, node)],
            tree: Some(TreeInfo::new(root)),
            tree_id: TreeId::ROOT,
            focus: root,
        }
    }

    /// The fragment of `whole(label)`.
    fn fragment(label: &str) -> TreeUpdate {
        TreeUpdate {
            tree: None,
            ..whole(label)
        }
    }

    /// What the composition root was told, in order.
    type Heard = Arc<CrossThreadMutex<Vec<bool>>>;

    /// A tree over a bridge whose composition root records what it is told,
    /// with a service reported enabled.
    fn heard_tree() -> (Rc<ProvidedTree<HeldTree>>, Arc<BridgeShared>, Heard) {
        let shared = Arc::new(BridgeShared::new());
        let heard = Arc::new(CrossThreadMutex::new(Vec::new()));
        let log = Arc::clone(&heard);
        shared.set_activation_listener(Arc::new(move |active| log.lock().push(active)));
        let tree = Rc::new(ProvidedTree::new(Arc::clone(&shared)));
        tree.services_changed(true);
        (tree, shared, heard)
    }

    /// A service's question from the looper.
    fn ask(tree: &ProvidedTree<HeldTree>) {
        tree.with(question)
            .expect("a question from the looper finds the adapter free");
    }

    /// Whether the adapter holds anything.
    fn holds_tree(tree: &ProvidedTree<HeldTree>) -> bool {
        tree.with(|adapter_with_handlers| {
            !matches!(adapter_with_handlers.adapter.state, AdapterState::Inactive)
        })
        .expect("the adapter is free")
    }

    /// The label the adapter's tree shows, if it holds one.
    fn shown(tree: &ProvidedTree<HeldTree>) -> Option<String> {
        tree.with(
            |adapter_with_handlers| match &adapter_with_handlers.adapter.state {
                AdapterState::Active(update) => update
                    .nodes
                    .first()
                    .and_then(|(_, node)| node.label().map(str::to_owned)),
                AdapterState::Inactive | AdapterState::Placeholder => None,
            },
        )
        .expect("the adapter is free")
    }

    /// The last service stops: the adapter's tree is dropped and the bridge keeps
    /// none, the root is told once, and nothing the owner posted
    /// before it heard is applied. A repeated report tells nobody.
    /// Red-check: let the stop only tell the root (the adapter keeps its
    /// tree).
    /// ```diff
    /// src/accessibility/provided_tree.rs
    /// -            std::mem::take(&mut adapter_with_handlers.adapter)
    /// +            A::default()
    /// ```
    #[test]
    fn the_last_service_stopping_ends_the_tree_and_tells_the_root_once() {
        let (tree, shared, heard) = heard_tree();
        // A report that says what the last one did tells nobody.
        tree.services_changed(true);
        let _ = shared.publish(&whole("Submit"));
        ask(&tree);
        assert!(shared.is_active() && holds_tree(&tree));
        assert!(matches!(tree.apply(whole("Count 1")), Ok(Some(()))));

        tree.services_changed(false);
        assert!(!holds_tree(&tree), "the adapter's tree is dropped");
        let _ = shared.publish(&whole("racing the stop"));
        assert!(!shared.keeps_an_answer(), "no tree outlives the stop");
        assert!(!shared.is_active(), "a publish is posted no more");
        assert!(
            matches!(tree.apply(whole("Count 2")), Ok(None)),
            "an update posted before the root heard is not applied"
        );
        assert_eq!(
            tree.with(|adapter_with_handlers| adapter_with_handlers.adapter.applied),
            Ok(0),
            "the adapter after the stop applied nothing"
        );

        tree.services_changed(false);
        assert_eq!(
            *heard.lock(),
            [true, true, false],
            "the report and the question are told, then the stop once"
        );
    }

    /// A touch-exploration hover the owner posted while the tree was live
    /// runs after the report of no service: it is answered, the root is not
    /// told, and the adapter holds nothing once it returns, so no frame
    /// builds semantics again. Red-check: let the activation tell the root
    /// whatever the services (the root hears `true` again and stays on).
    /// ```diff
    /// src/accessibility/provided_tree.rs
    /// -                let answer = if self.watch.services_enabled.load(Ordering::Acquire) {
    /// +                let answer = if true {
    /// ```
    #[test]
    fn a_hover_posted_before_the_last_service_stopped_starts_nothing() {
        let (tree, shared, heard) = heard_tree();
        ask(&tree);
        tree.services_changed(false);

        let answered = tree
            .with(|adapter_with_handlers| {
                question(adapter_with_handlers);
                !matches!(adapter_with_handlers.adapter.state, AdapterState::Inactive)
            })
            .expect("the posted hover finds the adapter free");
        assert!(answered, "the hover is answered from a placeholder");
        assert!(
            !holds_tree(&tree),
            "the placeholder is gone once it returned"
        );
        assert!(!shared.is_active());
        assert_eq!(*heard.lock(), [true, true, false]);
    }

    /// A question from no service at all (Assist structure, autofill
    /// compatibility) before any service was reported: answered, nothing
    /// told, nothing kept. Red-check: let the activation tell the root
    /// whatever the services (the root hears `true`).
    /// ```diff
    /// src/accessibility/provided_tree.rs
    /// -                let answer = if self.watch.services_enabled.load(Ordering::Acquire) {
    /// +                let answer = if true {
    /// ```
    #[test]
    fn a_question_with_no_service_enabled_tells_nobody_and_keeps_nothing() {
        let shared = Arc::new(BridgeShared::new());
        let heard: Heard = Arc::new(CrossThreadMutex::new(Vec::new()));
        let log = Arc::clone(&heard);
        shared.set_activation_listener(Arc::new(move |active| log.lock().push(active)));
        let _ = shared.publish(&whole("Submit"));
        let tree = ProvidedTree::<HeldTree>::new(Arc::clone(&shared));

        ask(&tree);
        assert!(!holds_tree(&tree));
        assert!(!shared.is_active());
        assert!(heard.lock().is_empty());
    }

    /// The hover restarts the tree after the stop (order: no service, hover,
    /// fragment), and a fragment posted before reaches an adapter that holds
    /// nothing: dropped. With a service, an activation that had no tree to
    /// answer leaves a placeholder: a fragment is dropped and the whole tree
    /// asked again, and the whole tree then replaces the placeholder.
    /// Red-check: hand every update to the adapter (the placeholder takes the
    /// fragment and the adapter panics).
    /// ```diff
    /// src/accessibility/provided_tree.rs
    /// -                AdapterTree::Placeholder if update.tree.is_none() => {
    /// +                AdapterTree::Placeholder if false => {
    /// ```
    #[test]
    fn a_fragment_never_reaches_a_placeholder() {
        let (tree, shared, heard) = heard_tree();
        ask(&tree);
        tree.services_changed(false);
        tree.with(question)
            .expect("the hover finds the adapter free");
        assert_eq!(tree.apply(fragment("Count 1")).map(|_| ()), Ok(()));
        assert!(!holds_tree(&tree));

        tree.services_changed(true);
        ask(&tree);
        assert!(holds_tree(&tree) && shown(&tree).is_none(), "a placeholder");
        assert!(matches!(tree.apply(fragment("Count 2")), Ok(None)));
        assert_eq!(
            *heard.lock(),
            [true, true, false, true, true, true],
            "the root is asked for the whole tree again"
        );
        assert!(matches!(tree.apply(whole("Count 3")), Ok(Some(()))));
        assert_eq!(shown(&tree).as_deref(), Some("Count 3"));
        assert!(matches!(tree.apply(fragment("Count 4")), Ok(Some(()))));
        assert!(shared.is_active());
    }

    thread_local! {
        /// The tree the root's listener reads back while it is told.
        static TOLD_TREE: RefCell<Option<Rc<ProvidedTree<HeldTree>>>> = const { RefCell::new(None) };
    }

    /// The root is told with the tree already ended and the adapter free: a
    /// listener that reads the bridge or calls back into the adapter finds
    /// the state it is told of. Red-check: tell the root inside the borrow
    /// of the adapter (the listener's call answers `Busy`).
    /// ```diff
    /// src/accessibility/provided_tree.rs
    /// -            self.shared.deactivate();
    /// +            let _ = self.with(|_| self.shared.deactivate());
    /// ```
    #[test]
    fn the_root_is_told_once_the_tree_ended_and_the_adapter_is_free() {
        let shared = Arc::new(BridgeShared::new());
        let tree = Rc::new(ProvidedTree::<HeldTree>::new(Arc::clone(&shared)));
        tree.services_changed(true);
        TOLD_TREE.with(|told| *told.borrow_mut() = Some(Rc::clone(&tree)));
        let seen = Arc::new(CrossThreadMutex::new(Vec::new()));
        let (log, bridge) = (Arc::clone(&seen), Arc::clone(&shared));
        shared.set_activation_listener(Arc::new(move |active| {
            if active {
                return;
            }
            let reached = TOLD_TREE.with(|told| {
                told.borrow().as_ref().map(|tree| {
                    tree.with(|adapter_with_handlers| {
                        !matches!(adapter_with_handlers.adapter.state, AdapterState::Inactive)
                    })
                })
            });
            log.lock()
                .push((reached, bridge.is_active(), bridge.keeps_an_answer()));
        }));
        let _ = shared.publish(&whole("Submit"));
        ask(&tree);

        tree.services_changed(false);
        TOLD_TREE.with(|told| told.borrow_mut().take());
        assert_eq!(*seen.lock(), [(Some(Ok(false)), false, false)]);
    }

    /// A report of no service that arrives while a call is inside the adapter
    /// waits for that call, and every call it nests, to return. Red-check:
    /// drop the pending stop when the adapter is borrowed (the root never
    /// hears of it).
    /// ```diff
    /// src/accessibility/provided_tree.rs
    ///              let Some(adapter_with_handlers) = slot.as_mut() else {
    /// +                self.stop_pending.store(false, Ordering::Release);
    /// ```
    #[test]
    fn a_stop_during_a_call_into_the_adapter_ends_the_tree_as_the_call_returns() {
        let (tree, shared, heard) = heard_tree();
        ask(&tree);
        tree.with(|adapter_with_handlers| {
            tree.services_changed(false);
            assert!(
                !matches!(adapter_with_handlers.adapter.state, AdapterState::Inactive),
                "not under the call"
            );
            assert_eq!(*heard.lock(), [true, true], "the root is not told yet");
        })
        .expect("the adapter is free");
        assert!(!holds_tree(&tree));
        assert!(!shared.is_active());
        assert_eq!(*heard.lock(), [true, true, false]);
    }

    /// A call from inside another one answers `Busy` and leaves the outer
    /// call's adapter and handlers alone: an action the outer call performs
    /// after it still reaches the root.
    #[test]
    fn a_call_from_inside_the_adapter_answers_busy() {
        use accesskit::ActionHandler as _;

        let (tree, shared, _) = heard_tree();
        let actions = Arc::new(CrossThreadMutex::new(Vec::new()));
        let log = Arc::clone(&actions);
        shared.set_action_listener(Arc::new(move |request| log.lock().push(request.action)));
        let inner = tree
            .with(|adapter_with_handlers| {
                let inner = tree.with(|_| ());
                adapter_with_handlers
                    .action
                    .do_action(accesskit::ActionRequest {
                        action: accesskit::Action::Click,
                        target_tree: TreeId::ROOT,
                        target_node: NodeId(1),
                        data: None,
                    });
                inner
            })
            .expect("the outer call reaches the adapter");
        assert_eq!(inner, Err(Busy));
        assert_eq!(*actions.lock(), [accesskit::Action::Click]);
    }

    /// A service enabled again asks again: the root is told, the activation
    /// answers no stale tree, and the whole tree the root then builds once
    /// replaces the placeholder. Red-check: leave the adapter its tree at the
    /// stop (the reader reads `Submit`).
    /// ```diff
    /// src/accessibility/provided_tree.rs
    /// -            std::mem::take(&mut adapter_with_handlers.adapter)
    /// +            A::default()
    /// ```
    #[test]
    fn a_service_starting_again_gets_the_whole_tree_built_for_it() {
        let (tree, shared, heard) = heard_tree();
        let _ = shared.publish(&whole("Submit"));
        ask(&tree);
        tree.services_changed(false);

        tree.services_changed(true);
        ask(&tree);
        assert_eq!(*heard.lock(), [true, true, false, true, true]);
        assert!(holds_tree(&tree) && shown(&tree).is_none(), "a placeholder");

        let update = whole("Count 0");
        let handed = shared
            .publish(&update)
            .expect("a publish outside the activation is handed on");
        assert!(matches!(tree.apply(handed.take()), Ok(Some(()))));
        assert_eq!(
            tree.with(|adapter_with_handlers| adapter_with_handlers.adapter.applied),
            Ok(1)
        );
    }

    /// A service that reads the screen once and leaves reads all of it: the
    /// root is told as the service is reported, before its first question,
    /// and the tree published since, with its changes, is the answer. Red-check: tell the root
    /// from the first question alone (the answer is a placeholder).
    /// ```diff
    /// src/accessibility/provided_tree.rs
    /// -        if enabled && !was_enabled && !self.stop_pending.load(Ordering::Acquire) {
    /// +        if false {
    /// ```
    #[test]
    fn a_service_that_asks_once_reads_the_tree_built_as_it_was_reported() {
        let (tree, shared, heard) = heard_tree();
        for _ in 0..2 {
            assert_eq!(heard.lock().last(), Some(&true), "told before the question");
            assert!(!holds_tree(&tree), "the report asks the adapter nothing");
            assert!(
                shared.publish(&whole("Count 1")).is_none(),
                "kept, not posted"
            );
            assert!(shared.publish(&fragment("Count 2")).is_none());
            ask(&tree);
            assert_eq!(shown(&tree).as_deref(), Some("Count 2"));

            tree.services_changed(false);
            assert!(!shared.keeps_an_answer() && !holds_tree(&tree));
            tree.services_changed(true);
        }
    }

    /// A service that stops and starts while a call is inside the adapter:
    /// the root hears the stop and then the start as the call returns, so it
    /// is left building the tree. Red-check: tell the start at once (the
    /// root hears of it while the call still runs).
    /// ```diff
    /// src/accessibility/provided_tree.rs
    /// -        if enabled && !was_enabled && !self.stop_pending.load(Ordering::Acquire) {
    /// +        if enabled && !was_enabled {
    /// ```
    #[test]
    fn a_start_during_a_pending_stop_is_told_after_it() {
        let (tree, shared, heard) = heard_tree();
        ask(&tree);
        tree.with(|_| {
            tree.services_changed(false);
            tree.services_changed(true);
            assert_eq!(*heard.lock(), [true, true], "nothing is told yet");
        })
        .expect("the adapter is free");
        assert_eq!(*heard.lock(), [true, true, false, true]);
        assert!(shared.is_active() && !holds_tree(&tree));
    }

    /// A root whose listener committed the activation and then panicked
    /// (the bridge reads inactive) is still told when the last service stops,
    /// and a root that panicked on the stop is told again by the next report
    /// of none. Red-check: tell only an active bridge (neither is told).
    /// ```diff
    /// src/accessibility/provided_tree.rs
    /// -        if !enabled && (was_enabled || self.shared.is_active()) {
    /// +        if !enabled && self.shared.is_active() {
    /// ```
    #[test]
    fn a_stop_reaches_a_root_that_failed_to_take_a_change_whole() {
        let shared = Arc::new(BridgeShared::new());
        let heard: Heard = Arc::new(CrossThreadMutex::new(Vec::new()));
        let log = Arc::clone(&heard);
        shared.set_activation_listener(Arc::new(move |active| {
            log.lock().push(active);
            let told = log.lock().len();
            assert!(told > 3, "the root's wake failed after it took the change");
        }));
        let tree = ProvidedTree::<HeldTree>::new(Arc::clone(&shared));
        let report = |enabled: bool| {
            flui_foundation::panic::catch(|| {
                tree.services_changed(enabled);
            })
        };
        assert!(report(true).is_err(), "the start's listener panicked");
        ask(&tree);
        assert!(!shared.is_active(), "both panics left it inactive");
        assert!(holds_tree(&tree), "the question left a placeholder");

        assert!(report(false).is_err(), "the stop's listener panicked");
        assert!(!holds_tree(&tree), "the adapter's tree is gone");

        assert!(report(true).is_ok() && report(false).is_ok());
        assert_eq!(*heard.lock(), [true, true, false, true, false]);
    }

    /// `FluiView` reports the manager's present answer, not the notice's
    /// argument, so a stale notice cannot end a running service's tree; it
    /// registers the listener before it asks, so a change in between is
    /// heard, reports again as the bridge arrives, and removes the listener
    /// with the other observers.
    #[test]
    fn fluiview_reports_what_the_manager_says_now() {
        let view = crate::owner::android::java_host::java_source("dev.flui.platform.FluiView");
        let at = |needle: &str| {
            view.find(needle)
                .unwrap_or_else(|| panic!("{needle:?} in FluiView"))
        };
        let _ = at(
            "nativeAccessibilityServices(handle, accessibility != null && accessibility.isEnabled());",
        );
        let registered = at("accessibility.addAccessibilityStateChangeListener(services);");
        let reported = at("        servicesChanged();\n    }");
        assert!(registered < reported, "registered, then asked once");
        let provided = at("setAccessibilityDelegate(new NodesDelegate());");
        let reported_to_the_bridge = at("            servicesChanged();\n        } else {");
        assert!(provided < reported_to_the_bridge);
        let _ = at("accessibility.removeAccessibilityStateChangeListener(services);");
        assert!(
            !view.contains("onAccessibilityStateChanged(boolean enabled) {\n                nativeAccessibilityServices"),
            "the notice's argument decides nothing"
        );
    }
}
