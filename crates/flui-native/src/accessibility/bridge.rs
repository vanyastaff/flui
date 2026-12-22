//! State shared between a platform accessibility adapter and its handlers.
//!
//! Every OS adapter (AT-SPI on Linux, UIA on Windows, NSAccessibility on
//! macOS) has the same shape: the platform library owns handler objects that
//! live on its own thread(s), while the [`PlatformAccessibility`] capability
//! is called from the composition root. What both sides share (whether
//! assistive technology is attached, what the adapter holds of the tree, and
//! the two listeners) is this struct, so the rules of what reaches an adapter
//! are written and tested once, on Linux, where tests run. The Web's
//! semantics host shares it too.
//!
//! [`PlatformAccessibility`]: flui_semantics::platform::PlatformAccessibility

#[cfg(not(target_arch = "wasm32"))]
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};

#[cfg(not(target_arch = "wasm32"))]
use accesskit::{ActionHandler, ActivationHandler};
use accesskit::{ActionRequest, Node, NodeId, Role, TreeId, TreeInfo, TreeUpdate};
use flui_foundation::sync::CrossThreadMutex;

#[cfg(not(target_arch = "wasm32"))]
use crate::owner::panic_boundary::{AfterPanic, os_entry};
use flui_semantics::{
    platform::AccessibilityActionListener, platform::AccessibilityActivationListener,
};

// Each handler runs the composition root's listener inside the adapter's
// own OS entry (a UIA vtable method, an NSAccessibility or UIAccessibility
// method, an AT-SPI call on the adapter's thread): a panic in it is
// contained here and answers as if no listener ran.

/// AccessKit's activation handler over a bridge's shared state.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) struct Activation(pub(crate) Arc<BridgeShared>);

#[cfg(not(target_arch = "wasm32"))]
impl ActivationHandler for Activation {
    /// Marks the bridge active, tells the composition root, then answers the
    /// tree kept for it. A tree the listener publishes while it is told is the
    /// answer: the adapter is in the middle of this call, so the publish is
    /// not handed to it ([`BridgeShared::publish`]).
    fn request_initial_tree(&mut self) -> Option<TreeUpdate> {
        os_entry(
            "AccessKit's activation",
            (),
            AfterPanic::Answer(|()| None),
            || {
                // Order matters: mark active and tell the composition root
                // *before* taking the answer. The listener typically
                // enables semantics, and on a cold start that is what will
                // produce the first tree at all; reading first would answer
                // `None` even when a synchronous listener supplied one.
                let _activating = self.0.activating();
                self.0.notify_activation(true);
                self.0.answer()
            },
        )
    }
}

/// AccessKit's deactivation handler, for the adapters whose platform says
/// when assistive technology leaves (AT-SPI, UIAccessibility).
#[cfg(any(target_os = "ios", linux_host))]
pub(crate) struct Deactivation(pub(crate) Arc<BridgeShared>);

#[cfg(any(target_os = "ios", linux_host))]
impl accesskit::DeactivationHandler for Deactivation {
    fn deactivate_accessibility(&mut self) {
        os_entry(
            "AccessKit's deactivation",
            (),
            AfterPanic::Answer(|()| ()),
            || self.0.deactivate(),
        );
    }
}

/// AccessKit's action handler over a bridge's shared state.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) struct Action(pub(crate) Arc<BridgeShared>);

#[cfg(not(target_arch = "wasm32"))]
impl ActionHandler for Action {
    fn do_action(&mut self, request: ActionRequest) {
        os_entry(
            "an AccessKit action",
            (),
            AfterPanic::Answer(|()| ()),
            || self.0.notify_action(request),
        );
    }
}

/// Whether assistive technology is attached to a bridge, as the bridge last
/// told the composition root.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
enum Attachment {
    /// No assistive technology asked yet.
    NotYet = 0,
    /// Assistive technology asked, and none left since.
    Attached = 1,
    /// The last one left.
    Ended = 2,
}

impl Attachment {
    fn from_u8(raw: u8) -> Self {
        match raw {
            1 => Self::Attached,
            2 => Self::Ended,
            _ => Self::NotYet,
        }
    }
}

/// Puts the attachment back when the listener told of a change panics, so
/// the bridge never says the composition root heard what it did not.
struct RestoreOnUnwind<'a> {
    attachment: &'a AtomicU8,
    previous: Attachment,
}

impl Drop for RestoreOnUnwind<'_> {
    fn drop(&mut self) {
        self.attachment.store(self.previous as u8, Ordering::SeqCst);
    }
}

/// What names the root to assistive technology that has no window of its own to read a name
/// from, as on AT-SPI: the window's title. Every copy that leaves the bridge is given it.
#[derive(Default)]
struct RootName {
    title: String,
    /// The root of the last whole tree published: an update of a few nodes
    /// names no root, and may carry it.
    root: Option<NodeId>,
}

impl RootName {
    /// Names the root in `copy` by the title, unless the application named it.
    fn give(&self, copy: &mut TreeUpdate) {
        if self.title.is_empty() {
            return;
        }
        if let Some((_, root)) = copy.nodes.iter_mut().find(|(id, _)| Some(*id) == self.root)
            && root.label().is_none()
            && root.labelled_by().is_empty()
        {
            root.set_label(self.title.as_str());
        }
    }
}

/// What the adapter holds of the tree the composition root publishes, and what it would be
/// answered: one record, so no fragment reaches an adapter without the tree it changes.
#[derive(Default)]
struct Holding {
    /// The answer to the next activation: the last update, when it stands alone (it carries
    /// [`TreeUpdate::tree`]) and assistive technology has not asked yet, so that a screen
    /// reader started later hears the application at once. A fragment published after it
    /// drops it, since the tree it changed is no longer the application's.
    ///
    /// Nothing is kept while assistive technology is attached, whose adapter holds the tree
    /// itself, nor after the last one left ([`Attachment::Ended`]).
    answer: Option<TreeUpdate>,
    /// Whether the adapter holds the tree the last update left, so that the next fragment
    /// applies to it.
    in_step: bool,
    name: RootName,
}

/// An update offered to the adapter, copied when the adapter takes it.
#[must_use = "the adapter applies it"]
pub(crate) struct Handed<'a> {
    shared: &'a BridgeShared,
    update: &'a TreeUpdate,
}

impl Handed<'_> {
    /// The copy the adapter applies: the factory of its `update_if_active`, which runs with
    /// the adapter's state held and only while an assistive technology is attached.
    pub(crate) fn take(self) -> TreeUpdate {
        let mut holding = self.shared.holding.lock();
        if self.update.tree.is_some() {
            holding.in_step = true;
        } else if !holding.in_step {
            // Between the offer and here the last assistive technology left and another
            // came, on the adapter's thread. The adapter holds a placeholder again, which
            // an empty tree leaves as it was, and the root was told to publish the whole.
            return empty_tree();
        }
        let mut copy = self.update.clone();
        holding.name.give(&mut copy);
        copy
    }
}

/// A tree of one unnamed root, whose id no node of FLUI's has.
fn empty_tree() -> TreeUpdate {
    let root = NodeId(0);
    TreeUpdate {
        nodes: vec![(root, Node::new(Role::Window))],
        tree: Some(TreeInfo::new(root)),
        tree_id: TreeId::ROOT,
        focus: root,
    }
}

/// The adapter-side shared state: activation, retention, listeners.
#[derive(Default)]
pub(crate) struct BridgeShared {
    /// The [`Attachment`], as its `u8`.
    attachment: AtomicU8,
    /// What the adapter holds of the published tree. The attachment ends under this lock, so
    /// a publish racing the end keeps nothing.
    holding: CrossThreadMutex<Holding>,
    /// The threads running the adapter's activation ([`Activation`]), each
    /// with how deep it is in it. The adapter holds its own state across that
    /// call (a `RefCell` borrow under UIA and NSAccessibility, a mutex under
    /// AT-SPI), so a publish the listener makes there must not reach it. Each
    /// thread counts only its own entry, so activations of one bridge on two
    /// threads, ending in either order, leave each other's marks alone.
    #[cfg(not(target_arch = "wasm32"))]
    activations: CrossThreadMutex<smallvec::SmallVec<[(std::thread::ThreadId, u32); 1]>>,
    activation_listener: CrossThreadMutex<Option<AccessibilityActivationListener>>,
    action_listener: CrossThreadMutex<Option<AccessibilityActionListener>>,
}

/// Marks an activation running on the current thread until it drops, panic
/// included.
#[cfg(not(target_arch = "wasm32"))]
struct Activating<'a> {
    activations: &'a CrossThreadMutex<smallvec::SmallVec<[(std::thread::ThreadId, u32); 1]>>,
    thread: std::thread::ThreadId,
}

#[cfg(not(target_arch = "wasm32"))]
impl Drop for Activating<'_> {
    fn drop(&mut self) {
        let mut activations = self.activations.lock();
        if let Some(index) = activations
            .iter()
            .position(|(thread, _)| *thread == self.thread)
        {
            let depth = &mut activations[index].1;
            *depth = depth.saturating_sub(1);
            if *depth == 0 {
                activations.swap_remove(index);
            }
        }
    }
}

impl BridgeShared {
    /// Fresh state: inactive, nothing published, no listeners.
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Mark the attachment state and tell the composition root.
    ///
    /// The state is stored **before** the listener runs: the listener's
    /// natural response to "attached" is to enable semantics and publish,
    /// and a publish that consulted a stale state would be dropped by the
    /// adapter it was meant to initialize. Telling `false` is the job of
    /// `deactivate`, which exists only on hosts whose bridge can be
    /// deactivated.
    pub(crate) fn notify_activation(&self, active: bool) {
        let to = if active {
            Attachment::Attached
        } else {
            Attachment::Ended
        };
        let previous = Attachment::from_u8(self.attachment.swap(to as u8, Ordering::SeqCst));
        self.tell(active, previous);
    }

    /// The last assistive technology left: the bridge is marked so and the tree
    /// kept for an activation dropped (under one lock, so a publish racing this
    /// keeps nothing), then the composition root, which stops building the tree,
    /// is told.
    ///
    /// The root is told on every call, whatever the bridge's state: a root
    /// whose listener committed part of an activation before it panicked
    /// (the bridge then reads inactive) still holds that part, and only a
    /// `false` takes it back. The root's listener takes a repeated `false` as
    /// it took the first.
    #[cfg(any(
        windows,
        target_os = "ios",
        target_os = "android",
        linux_host,
        all(test, not(target_arch = "wasm32"))
    ))]
    pub(crate) fn deactivate(&self) {
        let (previous, answer) = {
            let mut holding = self.holding.lock();
            let previous = self
                .attachment
                .swap(Attachment::Ended as u8, Ordering::SeqCst);
            holding.in_step = false;
            (Attachment::from_u8(previous), holding.answer.take())
        };
        drop(answer);
        self.tell(false, previous);
    }

    /// Ask the composition root for the whole tree again, as on an
    /// activation, while assistive technology is attached: the adapter holds
    /// a placeholder and can take no fragment.
    #[cfg(any(
        target_os = "android",
        linux_host,
        all(test, not(target_arch = "wasm32"))
    ))]
    pub(crate) fn request_whole_tree(&self) {
        if self.is_active() {
            self.notify_activation(true);
        }
    }

    /// Names the root by the window's `title` in every copy from here on. Assistive technology
    /// that holds a tree has it under the old name, so the whole tree is asked for again.
    #[cfg(any(linux_host, all(test, not(target_arch = "wasm32"))))]
    pub(crate) fn name_root(&self, title: &str) {
        {
            let mut holding = self.holding.lock();
            if holding.name.title == title {
                return;
            }
            title.clone_into(&mut holding.name.title);
        }
        self.request_whole_tree();
    }

    /// Tell the listener `active`, after the state was stored.
    ///
    /// The listener is cloned out of its lock, then called — a listener
    /// re-entering the adapter (publishing is the expected re-entry) would
    /// deadlock against a held guard. Same discipline as the semantics
    /// owner's callback dispatch.
    ///
    /// A listener that panics leaves the state as it was before the call:
    /// the composition root did not take in the whole change, and an adapter
    /// that asks again finds the state that makes it tell the root again.
    fn tell(&self, active: bool, previous: Attachment) {
        let listener = self.activation_listener.lock().clone();
        if let Some(listener) = listener {
            let restore = RestoreOnUnwind {
                attachment: &self.attachment,
                previous,
            };
            listener(active);
            #[expect(
                clippy::mem_forget,
                reason = "disarms the restore guard once the listener returned"
            )]
            std::mem::forget(restore);
        }
    }

    /// Forward an inbound action request (clone-and-release, as above).
    pub(crate) fn notify_action(&self, request: ActionRequest) {
        let listener = self.action_listener.lock().clone();
        if let Some(listener) = listener {
            listener(request);
        }
    }

    /// Mark the adapter's activation running on this thread until the guard
    /// drops.
    #[cfg(not(target_arch = "wasm32"))]
    fn activating(&self) -> Activating<'_> {
        // The adapter asks because it holds nothing.
        self.holding.lock().in_step = false;
        let thread = std::thread::current().id();
        let mut activations = self.activations.lock();
        match activations
            .iter_mut()
            .find(|(running, _)| *running == thread)
        {
            Some((_, depth)) => *depth = depth.saturating_add(1),
            None => activations.push((thread, 1)),
        }
        Activating {
            activations: &self.activations,
            thread,
        }
    }

    /// Whether the adapter's activation runs on the calling thread.
    #[cfg(not(target_arch = "wasm32"))]
    fn activating_here(&self) -> bool {
        let activations = self.activations.lock();
        !activations.is_empty() && {
            let thread = std::thread::current().id();
            activations.iter().any(|(running, _)| *running == thread)
        }
    }

    /// Offers a published `update` to the adapter: what comes back is copied only when the
    /// adapter takes it ([`Handed::take`]), so an update nobody listens to costs nothing here.
    ///
    /// A whole tree (one carrying [`TreeUpdate::tree`]) is always offered. A fragment is
    /// offered only to an adapter that holds the tree it changes: AccessKit panics on one that
    /// reaches a placeholder.
    ///
    /// Nothing comes back for an update published on the thread running the adapter's
    /// activation, from inside the listener: the adapter holds its state across that call and
    /// would be re-entered. A whole tree published there is the activation's answer.
    pub(crate) fn publish<'a>(&'a self, update: &'a TreeUpdate) -> Option<Handed<'a>> {
        // The web host has no adapter that calls into an activation.
        #[cfg(target_arch = "wasm32")]
        let inside = false;
        #[cfg(not(target_arch = "wasm32"))]
        let inside = self.activating_here();

        let whole = update.tree.is_some();
        let (outdated, follows) = {
            let mut holding = self.holding.lock();
            if let Some(tree) = &update.tree {
                holding.name.root = Some(tree.root);
            }
            let answers = whole && (inside || self.attachment() == Attachment::NotYet);
            let outdated = std::mem::replace(&mut holding.answer, answers.then(|| update.clone()));
            (outdated, whole || holding.in_step)
        };
        drop(outdated);
        (follows && !inside).then_some(Handed {
            shared: self,
            update,
        })
    }

    /// Takes the tree an activation is answered with: the last one published, when it stood
    /// alone and nothing changed it since. The adapter holds a placeholder after `None`, and
    /// the composition root publishes a whole tree once told of the activation.
    pub(crate) fn answer(&self) -> Option<TreeUpdate> {
        let mut holding = self.holding.lock();
        let mut answer = holding.answer.take();
        holding.in_step = answer.is_some();
        if let Some(answer) = &mut answer {
            holding.name.give(answer);
        }
        answer
    }

    /// Whether a tree is kept for the next activation.
    #[cfg(all(test, not(target_arch = "wasm32")))]
    pub(crate) fn keeps_an_answer(&self) -> bool {
        self.holding.lock().answer.is_some()
    }

    /// Whether assistive technology is currently attached.
    pub(crate) fn is_active(&self) -> bool {
        self.attachment() == Attachment::Attached
    }

    fn attachment(&self) -> Attachment {
        Attachment::from_u8(self.attachment.load(Ordering::SeqCst))
    }

    /// Register the attach/detach listener, replacing any previous one.
    pub(crate) fn set_activation_listener(&self, listener: AccessibilityActivationListener) {
        let _prev = self.activation_listener.lock().replace(listener);
    }

    /// Register the inbound-action listener, replacing any previous one.
    pub(crate) fn set_action_listener(&self, listener: AccessibilityActionListener) {
        let _prev = self.action_listener.lock().replace(listener);
    }
}

impl std::fmt::Debug for BridgeShared {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BridgeShared")
            .field("active", &self.is_active())
            .field("has_answer", &self.holding.lock().answer.is_some())
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use std::panic::{AssertUnwindSafe, catch_unwind};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::BridgeShared;

    /// The composition root never took in an activation whose listener
    /// panicked, so the bridge does not report itself active, and the next
    /// activation is told again.
    #[test]
    fn an_activation_whose_listener_panicked_leaves_the_bridge_inactive() {
        let shared = BridgeShared::new();
        shared.set_activation_listener(Arc::new(|_| panic!("the listener failed")));
        let unwound = catch_unwind(AssertUnwindSafe(|| shared.notify_activation(true)));
        assert!(
            unwound.is_err(),
            "the listener's panic unwinds to the entry"
        );
        assert!(
            !shared.is_active(),
            "the root never heard of the activation"
        );

        let heard = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&heard);
        shared.set_activation_listener(Arc::new(move |active| {
            if active {
                counted.fetch_add(1, Ordering::SeqCst);
            }
        }));
        shared.notify_activation(true);
        assert!(shared.is_active());
        assert_eq!(
            heard.load(Ordering::SeqCst),
            1,
            "the next activation is told"
        );
    }
}

/// The activation as AccessKit's adapters run it, which the web host has none
/// of.
#[cfg(all(test, not(target_arch = "wasm32")))]
mod activation_tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use accesskit::{ActivationHandler, Node, NodeId, Role, TreeId, TreeInfo, TreeUpdate};
    use flui_foundation::sync::CrossThreadMutex;

    use super::{Activation, BridgeShared, Handed, RootName};

    /// A whole tree of one button labelled `label`.
    fn tree(label: &str) -> TreeUpdate {
        let root = NodeId(1);
        let mut node = Node::new(Role::Button);
        node.set_label(label.to_string());
        TreeUpdate {
            nodes: vec![(root, node)],
            tree: Some(TreeInfo::new(root)),
            tree_id: TreeId::ROOT,
            focus: root,
        }
    }

    /// The label of the root of `update`.
    fn label(update: &TreeUpdate) -> Option<&str> {
        update.nodes.first().and_then(|(_, node)| node.label())
    }

    /// `update` as a change to the tree before it.
    fn fragment(label: &str) -> TreeUpdate {
        TreeUpdate {
            tree: None,
            ..tree(label)
        }
    }

    /// An adapter as AccessKit's are: inactive until it is asked, then a
    /// placeholder, which only a whole tree replaces and a fragment panics
    /// on, or the tree it was answered.
    enum Adapter {
        Inactive,
        Placeholder,
        Active(TreeUpdate),
    }

    impl Adapter {
        fn ask(&mut self, shared: &Arc<BridgeShared>) {
            *self = match Activation(Arc::clone(shared)).request_initial_tree() {
                Some(tree) => Self::Active(tree),
                None => Self::Placeholder,
            };
        }

        /// What the bridge does with each update of the composition root.
        fn publish(&mut self, shared: &BridgeShared, update: &TreeUpdate) {
            if let Some(handed) = shared.publish(update) {
                self.take(handed);
            }
        }

        fn take(&mut self, handed: Handed<'_>) {
            match self {
                Self::Inactive => {}
                Self::Placeholder => {
                    let tree = handed.take();
                    assert!(tree.tree.is_some(), "AccessKit panics on this fragment");
                    *self = Self::Active(tree);
                }
                Self::Active(tree) => *tree = handed.take(),
            }
        }

        /// The label of the tree it holds.
        fn shown(&self) -> Option<&str> {
            match self {
                Self::Active(tree) => label(tree),
                Self::Inactive | Self::Placeholder => None,
            }
        }
    }

    /// The adapters hold their own state across the activation (a `RefCell`
    /// borrow under UIA and NSAccessibility, a mutex under AT-SPI), so a tree
    /// the listener publishes from inside it is the activation's answer and
    /// never reaches the adapter there; once the activation returned, a
    /// publish reaches the adapter again. A fragment published there answers
    /// nothing, and one that changes the answer withdraws it: the adapter
    /// waits for a whole tree. Red-check: let `publish` hand the update on
    /// during the activation (the listener sees it come back, as the adapter
    /// would).
    #[test]
    fn a_tree_published_from_inside_the_activation_is_its_answer() {
        for (published, answered) in [
            ([fragment("fragment"), tree("Submit")], Some("Submit")),
            ([tree("Submit"), fragment("fragment")], None),
        ] {
            let shared = Arc::new(BridgeShared::new());
            let _ = shared.publish(&tree("stale"));
            let passed_on = Arc::new(AtomicUsize::new(0));
            let inside = Arc::clone(&shared);
            let counted = Arc::clone(&passed_on);
            shared.set_activation_listener(Arc::new(move |active| {
                if !active {
                    return;
                }
                for update in &published {
                    if inside.publish(update).is_some() {
                        counted.fetch_add(1, Ordering::SeqCst);
                    }
                }
            }));

            let mut adapter = Adapter::Inactive;
            adapter.ask(&shared);
            assert_eq!(adapter.shown(), answered, "the tree published inside");
            assert_eq!(
                passed_on.load(Ordering::SeqCst),
                0,
                "nothing published inside the activation reached the adapter"
            );
            assert!(shared.is_active());

            adapter.publish(&shared, &fragment("a change"));
            assert_eq!(adapter.shown(), answered.map(|_| "a change"));
            adapter.publish(&shared, &tree("later"));
            assert_eq!(adapter.shown(), Some("later"));
        }
    }

    /// A tree is kept for the next activation only until assistive technology
    /// attaches, and only while no fragment changed it: a late screen reader
    /// is never answered an application that is gone. A fragment reaches the
    /// adapter only after the tree it changes did, in each of the adapter's
    /// lives. Red-check: keep the answer when a fragment comes, or offer every
    /// fragment (an empty tree replaces the placeholder).
    #[test]
    fn a_fragment_follows_the_tree_it_changes_to_the_adapter() {
        let shared = Arc::new(BridgeShared::new());
        let mut adapter = Adapter::Inactive;
        adapter.publish(&shared, &tree("one"));
        assert!(shared.keeps_an_answer());
        adapter.publish(&shared, &fragment("two"));
        assert!(!shared.keeps_an_answer(), "a tree since changed");

        for life in ["the first screen reader", "the next one"] {
            adapter.ask(&shared);
            assert_eq!(adapter.shown(), None, "{life}: a placeholder");
            adapter.publish(&shared, &fragment("three"));
            assert!(
                matches!(adapter, Adapter::Placeholder),
                "{life}: no tree to change"
            );
            adapter.publish(&shared, &tree("four"));
            assert!(!shared.keeps_an_answer(), "{life}: the adapter holds it");
            adapter.publish(&shared, &fragment("five"));
            assert_eq!(adapter.shown(), Some("five"), "{life}");

            adapter = Adapter::Inactive;
            shared.deactivate();
            adapter.publish(&shared, &fragment("six"));
            adapter.publish(&shared, &tree("seven"));
            assert!(!shared.keeps_an_answer(), "{life}: nobody is left to ask");
        }
    }

    /// The last screen reader leaves and another comes on the adapter's
    /// thread between the offer of a fragment and the adapter's taking it:
    /// the new placeholder is given an empty tree, and the whole tree that
    /// follows replaces it. Red-check: copy the fragment whatever the adapter
    /// holds.
    #[test]
    fn a_fragment_offered_to_an_adapter_that_started_over_changes_nothing() {
        let shared = Arc::new(BridgeShared::new());
        let mut adapter = Adapter::Inactive;
        adapter.ask(&shared);
        adapter.publish(&shared, &tree("one"));
        let late = fragment("two");
        let offered = shared
            .publish(&late)
            .expect("the adapter holds the tree it changes");

        shared.deactivate();
        adapter.ask(&shared);
        adapter.take(offered);
        assert_eq!(adapter.shown(), None, "an unnamed root");
        adapter.publish(&shared, &fragment("three"));
        assert_eq!(adapter.shown(), None);
        adapter.publish(&shared, &tree("four"));
        assert_eq!(adapter.shown(), Some("four"));
    }

    /// A listener that panicked leaves the bridge inactive while the adapter
    /// holds a placeholder: the next whole tree still reaches it, and the
    /// changes after that. Red-check: offer updates only to an active bridge.
    #[test]
    fn an_adapter_whose_activation_panicked_still_takes_the_tree() {
        let shared = Arc::new(BridgeShared::new());
        shared.set_activation_listener(Arc::new(|_| panic!("the listener failed")));
        let _ = shared.publish(&tree("before"));
        let mut adapter = Adapter::Inactive;
        adapter.ask(&shared);
        assert!(!shared.is_active());

        adapter.publish(&shared, &fragment("one"));
        assert_eq!(adapter.shown(), None);
        adapter.publish(&shared, &tree("two"));
        adapter.publish(&shared, &fragment("three"));
        assert_eq!(adapter.shown(), Some("three"));
    }

    /// A root whose listener turned semantics on and then panicked holds
    /// what it committed while the bridge reads inactive: the deactivation
    /// still tells it, and it turns semantics off. Red-check: tell only an
    /// active bridge (the root keeps building).
    #[test]
    fn a_deactivation_reaches_a_root_that_half_took_the_activation() {
        let shared = Arc::new(BridgeShared::new());
        let building = Arc::new(CrossThreadMutex::new(false));
        let root = Arc::clone(&building);
        shared.set_activation_listener(Arc::new(move |active| {
            *root.lock() = active;
            assert!(
                !active,
                "the root's wake failed after it turned semantics on"
            );
        }));
        // The activation's entry contains the panic and answers no tree.
        assert!(
            Activation(Arc::clone(&shared))
                .request_initial_tree()
                .is_none()
        );
        assert!(!shared.is_active() && *building.lock());

        shared.deactivate();
        assert!(!*building.lock(), "the root stopped building");
    }

    /// The activation marks only its own thread: a publish another thread
    /// makes while it runs reaches the adapter, which serializes it itself.
    #[test]
    fn a_publish_on_another_thread_during_the_activation_reaches_the_adapter() {
        let shared = Arc::new(BridgeShared::new());
        let inside = Arc::clone(&shared);
        let passed_on = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&passed_on);
        shared.set_activation_listener(Arc::new(move |_| {
            let elsewhere = Arc::clone(&inside);
            let counted = Arc::clone(&counted);
            std::thread::spawn(move || {
                if elsewhere.publish(&tree("elsewhere")).is_some() {
                    counted.fetch_add(1, Ordering::SeqCst);
                }
            })
            .join()
            .expect("the publishing thread");
        }));
        let _ = Activation(Arc::clone(&shared)).request_initial_tree();
        assert_eq!(passed_on.load(Ordering::SeqCst), 1);
    }

    /// Two activations of one bridge on two threads overlap and the first
    /// ends first: the second's publish from inside its listener is still its
    /// answer, and once both ended no thread is left marked. Red-check: one
    /// slot for the activating thread, restored on drop, and the second's
    /// publish reaches the adapter while it is held.
    #[test]
    fn overlapping_activations_on_two_threads_keep_each_others_marks() {
        use std::sync::{Barrier, mpsc};

        let shared = Arc::new(BridgeShared::new());
        let both_inside = Arc::new(Barrier::new(2));
        let (first_ended, first_has_ended) = mpsc::channel::<()>();
        let first_has_ended = CrossThreadMutex::new(first_has_ended);
        let reached_adapter = Arc::new(CrossThreadMutex::new(Vec::new()));
        let (inside, log) = (Arc::clone(&shared), Arc::clone(&reached_adapter));
        shared.set_activation_listener(Arc::new(move |active| {
            if !active {
                return;
            }
            both_inside.wait();
            if std::thread::current().name() == Some("second") {
                first_has_ended
                    .lock()
                    .recv()
                    .expect("the first activation ends");
                log.lock().push(inside.publish(&tree("second")).is_some());
            }
        }));
        let activate = |name: &str, ended: Option<mpsc::Sender<()>>| {
            let shared = Arc::clone(&shared);
            std::thread::Builder::new()
                .name(name.to_owned())
                .spawn(move || {
                    let answer = Activation(shared).request_initial_tree();
                    if let Some(ended) = ended {
                        let _ = ended.send(());
                    }
                    answer
                })
                .expect("an activating thread")
        };
        let first = activate("first", Some(first_ended));
        let second = activate("second", None);
        let _ = first.join().expect("the first activation");
        let answer = second.join().expect("the second activation");

        assert_eq!(
            *reached_adapter.lock(),
            [false],
            "the second activation's publish stayed out of its adapter"
        );
        assert_eq!(answer.as_ref().and_then(label), Some("second"));
        assert!(
            shared.activations.lock().is_empty(),
            "no thread left marked"
        );
    }

    /// The title names the root alone: not another node of its update, not a
    /// root that a label or the nodes labelling it name already.
    #[test]
    fn a_title_names_only_a_root_without_a_name() {
        let names = |title: &str, configure: fn(&mut Node)| {
            let mut root = Node::new(Role::Window);
            configure(&mut root);
            let mut update = TreeUpdate {
                nodes: vec![(NodeId(2), Node::new(Role::Button)), (NodeId(1), root)],
                ..tree("")
            };
            let name = RootName {
                title: title.to_owned(),
                root: Some(NodeId(1)),
            };
            name.give(&mut update);
            let labels = update.nodes.iter();
            labels
                .map(|(_, node)| node.label().map(str::to_owned))
                .collect::<Vec<Option<String>>>()
        };
        let named = |name: &str| Some(name.to_owned());
        assert_eq!(names("Draft", |_| {}), [None, named("Draft")]);
        assert_eq!(names("", |_| {}), [None, None]);
        assert_eq!(
            names("Draft", |root| root.set_label("Editor")),
            [None, named("Editor")]
        );
        assert_eq!(
            names("Draft", |root| root.set_labelled_by(vec![NodeId(2)])),
            [None, None]
        );
    }

    /// The root goes to assistive technology under the title the window has at
    /// that moment: in the tree kept for the first one, in a whole tree and in
    /// a fragment that carries the root.
    #[test]
    fn every_copy_names_the_root_by_the_present_title() {
        let unnamed = |whole: bool| TreeUpdate {
            nodes: vec![(NodeId(1), Node::new(Role::Window))],
            tree: whole.then(|| TreeInfo::new(NodeId(1))),
            ..tree("")
        };
        let shared = Arc::new(BridgeShared::new());
        let mut adapter = Adapter::Inactive;
        shared.name_root("Draft");
        adapter.publish(&shared, &unnamed(true));
        shared.name_root("Report");
        adapter.ask(&shared);
        assert_eq!(adapter.shown(), Some("Report"), "the answer kept for it");

        shared.name_root("Report, page 2");
        adapter.publish(&shared, &unnamed(true));
        assert_eq!(adapter.shown(), Some("Report, page 2"), "a whole tree");

        shared.name_root("Report, page 3");
        adapter.publish(&shared, &unnamed(false));
        assert_eq!(adapter.shown(), Some("Report, page 3"), "a fragment");
    }
}
