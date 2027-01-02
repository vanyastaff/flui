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
use rustc_hash::FxHashMap;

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
/// the bridge never says the composition root heard what it did not; for an
/// end, also what the bridge held before it, so an end the root did not take
/// in leaves the tree it ended.
struct RestoreOnUnwind<'a> {
    attachment: &'a AtomicU8,
    previous: Attachment,
    adapter_tree: Option<(&'a CrossThreadMutex<Holding>, AdapterTree)>,
}

impl Drop for RestoreOnUnwind<'_> {
    fn drop(&mut self) {
        self.attachment.store(self.previous as u8, Ordering::SeqCst);
        if let Some((holding, adapter_tree)) = self.adapter_tree {
            holding.lock().adapter_tree = adapter_tree;
        }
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

/// What an adapter holds of the published tree.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum AdapterTree {
    /// Nothing: it was not asked for a tree since it was made or its last
    /// assistive technology left, and drops every update.
    #[default]
    Nothing,
    /// The placeholder an adapter shows when its activation answered no
    /// tree. Only a whole tree replaces it: AccessKit panics on a fragment.
    Placeholder,
    /// A tree, which the next fragment applies to.
    Tree,
}

/// The published tree, kept for an adapter that has not asked for one yet: the last whole tree
/// with the changes published after it.
struct Answer {
    whole: TreeUpdate,
    /// The changes not folded into `whole` yet, fewer than it has nodes: changes to a tree
    /// nobody asks for are kept no longer than the tree is large.
    changed: FxHashMap<NodeId, Node>,
}

impl Answer {
    /// Keeps `whole` (an update that carries [`TreeUpdate::tree`]).
    fn new(whole: &TreeUpdate) -> Self {
        Self {
            whole: whole.clone(),
            changed: FxHashMap::default(),
        }
    }

    /// Applies `fragment`, as the adapter would to the tree it held.
    fn change(&mut self, fragment: &TreeUpdate) {
        self.whole.focus = fragment.focus;
        self.changed.extend(fragment.nodes.iter().cloned());
        if self.changed.len() >= self.whole.nodes.len() {
            self.fold();
        }
    }

    /// Folds the changes into the tree. A node its parent no longer names is left out:
    /// AccessKit panics on one that hangs from nothing.
    fn fold(&mut self) {
        let Some(tree) = self
            .whole
            .tree
            .as_ref()
            .filter(|_| !self.changed.is_empty())
        else {
            return;
        };
        let mut nodes: FxHashMap<NodeId, Node> = self.whole.nodes.drain(..).collect();
        nodes.extend(self.changed.drain());
        let mut next = vec![tree.root];
        while let Some(id) = next.pop() {
            if let Some(node) = nodes.remove(&id) {
                next.extend_from_slice(node.children());
                self.whole.nodes.push((id, node));
            }
        }
    }

    /// The tree as one update.
    fn into_tree(mut self) -> TreeUpdate {
        self.fold();
        self.whole
    }
}

/// What the adapter holds of the tree the composition root publishes, and what it would be
/// answered: one record, so no fragment reaches an adapter without the tree it changes.
#[derive(Default)]
struct Holding {
    adapter_tree: AdapterTree,
    /// The answer to the next activation, so that a screen reader that asks once hears the
    /// application as it is.
    ///
    /// Kept only while the adapter holds nothing and may still ask: one that asked holds the
    /// tree itself, and nobody is left to ask after the last assistive technology left
    /// ([`Attachment::Ended`]).
    answer: Option<Answer>,
    name: RootName,
    /// How many activations began, so that a later read can tell a client
    /// that asked after it from the state it read. Stops at `u64::MAX`.
    #[cfg(not(target_arch = "wasm32"))]
    begun: u64,
}

/// An update offered to the adapter, copied when the adapter takes it.
#[must_use = "the adapter applies it"]
pub(crate) struct OfferedUpdate<'a> {
    shared: &'a BridgeShared,
    update: &'a TreeUpdate,
}

impl OfferedUpdate<'_> {
    /// The copy the adapter applies: the factory of its `update_if_active`, which runs with
    /// the adapter's state held and only while an assistive technology is attached.
    pub(crate) fn take(self) -> TreeUpdate {
        let mut holding = self.shared.holding.lock();
        match (self.update.tree.is_some(), holding.adapter_tree) {
            (true, AdapterTree::Placeholder) => holding.adapter_tree = AdapterTree::Tree,
            // Taken after the last assistive technology left on the adapter's thread, a whole
            // tree is dropped by the adapter.
            (true, AdapterTree::Nothing | AdapterTree::Tree) | (false, AdapterTree::Tree) => {}
            // One left and another came between the offer and here. An empty tree leaves the
            // new placeholder as it was, and the root was told to publish the whole.
            (false, AdapterTree::Nothing | AdapterTree::Placeholder) => return empty_tree(),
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
        self.tell(active, previous, None);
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
    /// it took the first. A `false` whose listener panics puts back the
    /// attachment and what the bridge held, so the next end tells the root
    /// again; a kept answer stays dropped, and the root's next `true` publishes
    /// a whole tree again.
    #[cfg(any(
        windows,
        target_os = "macos",
        target_os = "ios",
        target_os = "android",
        linux_host,
        all(test, not(target_arch = "wasm32"))
    ))]
    pub(crate) fn deactivate(&self) {
        let (previous, adapter_tree, answer) = {
            let mut holding = self.holding.lock();
            let previous = self
                .attachment
                .swap(Attachment::Ended as u8, Ordering::SeqCst);
            let adapter_tree = std::mem::replace(&mut holding.adapter_tree, AdapterTree::Nothing);
            (
                Attachment::from_u8(previous),
                adapter_tree,
                holding.answer.take(),
            )
        };
        drop(answer);
        self.tell(false, previous, Some(adapter_tree));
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
    /// that asks again finds the state that makes it tell the root again. An
    /// end passes what the bridge `adapter_tree` before it, which goes back too.
    fn tell(&self, active: bool, previous: Attachment, adapter_tree: Option<AdapterTree>) {
        let listener = self.activation_listener.lock().clone();
        if let Some(listener) = listener {
            let restore = RestoreOnUnwind {
                attachment: &self.attachment,
                previous,
                adapter_tree: adapter_tree.map(|adapter_tree| (&self.holding, adapter_tree)),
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
        {
            let mut holding = self.holding.lock();
            // What it holds from here on, unless this call answers a tree.
            holding.adapter_tree = AdapterTree::Placeholder;
            holding.begun = holding.begun.saturating_add(1);
        }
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

    /// How many activations began on this bridge: a later read that finds
    /// more knows a client asked after the state it read.
    #[cfg(any(target_os = "macos", all(test, not(target_arch = "wasm32"))))]
    pub(crate) fn activations_begun(&self) -> u64 {
        self.holding.lock().begun
    }

    /// Whether the adapter's activation runs on the calling thread, which
    /// means the adapter is inside a call and holds its own state.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn activating_here(&self) -> bool {
        let activations = self.activations.lock();
        !activations.is_empty() && {
            let thread = std::thread::current().id();
            activations.iter().any(|(running, _)| *running == thread)
        }
    }

    /// Offers a published `update` to the adapter: what comes back is copied only when the
    /// adapter takes it ([`OfferedUpdate::take`]).
    ///
    /// Nothing comes back for an adapter that has not asked for a tree. While one may still
    /// ask, a whole tree (one carrying [`TreeUpdate::tree`]) and the changes to it are kept as
    /// its answer; once the last assistive technology left, an update costs nothing here. A
    /// fragment is offered only to an adapter that holds the tree it changes.
    ///
    /// Nor does anything come back for an update published on the thread running the adapter's
    /// activation, from inside the listener: the adapter holds its state across that call and
    /// would be re-entered. What is published there is the activation's answer.
    pub(crate) fn publish<'a>(&'a self, update: &'a TreeUpdate) -> Option<OfferedUpdate<'a>> {
        // The web host has no adapter that calls into an activation.
        #[cfg(target_arch = "wasm32")]
        let inside = false;
        #[cfg(not(target_arch = "wasm32"))]
        let inside = self.activating_here();

        let mut outdated = None;
        let offered = {
            let mut holding = self.holding.lock();
            let adapter_tree = holding.adapter_tree;
            if let Some(tree) = &update.tree {
                holding.name.root = Some(tree.root);
                let asks = inside
                    || (adapter_tree == AdapterTree::Nothing
                        && self.attachment() != Attachment::Ended);
                let answer = asks.then(|| Answer::new(update));
                outdated = std::mem::replace(&mut holding.answer, answer);
            } else if let Some(answer) = &mut holding.answer {
                answer.change(update);
            }
            match adapter_tree {
                AdapterTree::Nothing => false,
                AdapterTree::Placeholder => update.tree.is_some(),
                AdapterTree::Tree => true,
            }
        };
        drop(outdated);
        (offered && !inside).then_some(OfferedUpdate {
            shared: self,
            update,
        })
    }

    /// Takes the tree an activation is answered with, as the last update left it. The adapter
    /// holds a placeholder after `None`, and the composition root publishes a whole tree once
    /// told of the activation.
    pub(crate) fn answer(&self) -> Option<TreeUpdate> {
        let mut holding = self.holding.lock();
        let mut answer = holding.answer.take().map(Answer::into_tree);
        holding.adapter_tree = if answer.is_some() {
            AdapterTree::Tree
        } else {
            AdapterTree::Placeholder
        };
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

    /// Whether the composition root may be building the tree: assistive
    /// technology is attached, or an activation began that its last
    /// assistive technology has not ended. The second covers a root whose
    /// listener turned semantics on and then panicked: the bridge reads
    /// inactive, the adapter holds a placeholder that takes the root's next
    /// whole tree, and only [`deactivate`](Self::deactivate) turns it off. The
    /// macOS end of a tree asks this, not [`is_active`](Self::is_active),
    /// which misses that order; the Windows end still asks `is_active`.
    #[cfg(any(target_os = "macos", all(test, not(target_arch = "wasm32"))))]
    pub(crate) fn may_hold_a_tree(&self) -> bool {
        // The attachment ends under this lock (`deactivate`).
        let holding = self.holding.lock();
        self.attachment() == Attachment::Attached || holding.adapter_tree != AdapterTree::Nothing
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
        let unwound = flui_foundation::panic::catch(|| shared.notify_activation(true));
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

    use super::{Activation, Answer, BridgeShared, OfferedUpdate, RootName};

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
            if let Some(offered_update) = shared.publish(update) {
                self.take(offered_update);
            }
        }

        fn take(&mut self, offered_update: OfferedUpdate<'_>) {
            match self {
                Self::Inactive => {}
                Self::Placeholder => {
                    let tree = offered_update.take();
                    assert!(tree.tree.is_some(), "AccessKit panics on this fragment");
                    *self = Self::Active(tree);
                }
                Self::Active(tree) => *tree = offered_update.take(),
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
    /// publish reaches the adapter again. A fragment published there changes the
    /// answer. Red-check: let `publish` hand the update on
    /// during the activation (the listener sees it come back, as the adapter
    /// would).
    /// ```diff
    /// src/accessibility/bridge.rs
    /// -        (offered && !inside).then_some(OfferedUpdate {
    /// +        offered.then_some(OfferedUpdate {
    /// ```
    #[test]
    fn a_tree_published_from_inside_the_activation_is_its_answer() {
        for (published, answered) in [
            ([fragment("fragment"), tree("Submit")], Some("Submit")),
            ([tree("Submit"), fragment("Submitted")], Some("Submitted")),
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

    /// The tree is kept, with the changes published after it, until the adapter
    /// asks: a screen reader that comes late is answered the application as it
    /// is. From then on the adapter holds the tree, and nothing is kept, also
    /// not after the last screen reader left. A fragment reaches the adapter
    /// only after the tree it changes did, in each of the adapter's lives.
    /// Red-check: leave the answer as it was when a fragment comes, or offer
    /// every fragment (an empty tree replaces the placeholder).
    /// ```diff
    /// src/accessibility/bridge.rs
    /// -                answer.change(update);
    /// +                let _ = answer;
    /// ```
    /// ```diff
    /// src/accessibility/bridge.rs
    /// -                AdapterTree::Placeholder => update.tree.is_some(),
    /// +                AdapterTree::Placeholder => true,
    /// ```
    #[test]
    fn a_fragment_follows_the_tree_it_changes_to_the_adapter() {
        let shared = Arc::new(BridgeShared::new());
        let mut adapter = Adapter::Inactive;
        adapter.publish(&shared, &fragment("of no tree"));
        assert!(!shared.keeps_an_answer());
        adapter.publish(&shared, &tree("one"));
        adapter.publish(&shared, &fragment("two"));
        adapter.ask(&shared);
        assert_eq!(adapter.shown(), Some("two"), "the first screen reader");
        assert!(!shared.keeps_an_answer(), "the adapter holds it");
        adapter.publish(&shared, &fragment("three"));
        assert_eq!(adapter.shown(), Some("three"));

        for life in ["the next one", "the one after it"] {
            adapter = Adapter::Inactive;
            shared.deactivate();
            adapter.publish(&shared, &tree("four"));
            assert!(!shared.keeps_an_answer(), "{life}: nobody is left to ask");
            adapter.ask(&shared);
            assert_eq!(adapter.shown(), None, "{life}: a placeholder");
            adapter.publish(&shared, &fragment("five"));
            assert!(
                matches!(adapter, Adapter::Placeholder),
                "{life}: no tree to change"
            );
            adapter.publish(&shared, &tree("six"));
            adapter.publish(&shared, &fragment("seven"));
            assert_eq!(adapter.shown(), Some("seven"), "{life}");
        }
    }

    /// The platform says an assistive technology is there before it asks, as
    /// Android does, in each of the adapter's lives: the tree built for it is
    /// kept until the question, also when the one before it was taken as the
    /// last assistive technology left. Red-check: keep a tree only before the
    /// first attachment, or let a late take mark the adapter as holding it.
    /// ```diff
    /// src/accessibility/bridge.rs
    /// -                    || (adapter_tree == AdapterTree::Nothing
    /// -                        && self.attachment() != Attachment::Ended);
    /// +                    || (adapter_tree == AdapterTree::Nothing && self.attachment() == Attachment::NotYet);
    /// ```
    /// ```diff
    /// src/accessibility/bridge.rs
    /// -            (true, AdapterTree::Placeholder) => holding.adapter_tree = AdapterTree::Tree,
    /// +            (true, AdapterTree::Placeholder | AdapterTree::Nothing) => holding.adapter_tree = AdapterTree::Tree,
    /// @@
    /// -            (true, AdapterTree::Nothing | AdapterTree::Tree) | (false, AdapterTree::Tree) => {}
    /// +            (true, AdapterTree::Tree) | (false, AdapterTree::Tree) => {}
    /// ```
    #[test]
    fn a_tree_built_before_the_question_is_its_answer_in_each_life() {
        let shared = Arc::new(BridgeShared::new());
        let mut adapter = Adapter::Inactive;
        for life in ["the first service", "the next one", "the one after it"] {
            shared.notify_activation(true);
            assert!(shared.publish(&tree("one")).is_none(), "{life}: kept");
            adapter.ask(&shared);
            assert_eq!(adapter.shown(), Some("one"), "{life}");

            let late = tree("late");
            let offered = shared.publish(&late).expect("the adapter holds a tree");
            adapter = Adapter::Inactive;
            shared.deactivate();
            let _ = offered.take();
        }
    }

    /// An answer holds the nodes that hang from its root and no other, since
    /// AccessKit panics on a node that hangs from nothing: a child taken out
    /// by a later change is not in it, nor what hung from that child. Its
    /// focus is the last one published. Red-check: answer every node kept.
    /// ```diff
    /// src/accessibility/bridge.rs
    ///          nodes.extend(self.changed.drain());
    /// +        self.whole.nodes.extend(nodes.drain());
    /// ```
    #[test]
    fn an_answer_leaves_out_what_a_later_change_took_out() {
        let node = |id: u64, children: &[u64]| {
            let mut node = Node::new(Role::Group);
            node.set_children(
                children
                    .iter()
                    .copied()
                    .map(NodeId)
                    .collect::<Vec<NodeId>>(),
            );
            (NodeId(id), node)
        };
        let update = |nodes: Vec<(NodeId, Node)>, focus: u64, whole: bool| TreeUpdate {
            nodes,
            tree: whole.then(|| TreeInfo::new(NodeId(1))),
            tree_id: TreeId::ROOT,
            focus: NodeId(focus),
        };
        let shared = BridgeShared::new();
        let whole = vec![node(1, &[2, 4]), node(2, &[3]), node(3, &[]), node(4, &[])];
        let _ = shared.publish(&update(whole, 3, true));
        let _ = shared.publish(&update(vec![node(1, &[5, 4]), node(5, &[])], 4, false));

        let answer = shared.answer().expect("a tree is kept");
        let mut ids: Vec<u64> = answer.nodes.iter().map(|(id, _)| id.0).collect();
        ids.sort_unstable();
        assert_eq!(ids, [1, 4, 5]);
        assert_eq!(answer.focus, NodeId(4));
        assert_eq!(answer.tree.map(|tree| tree.root), Some(NodeId(1)));
    }

    /// A list scrolled while nobody asks keeps no more than twice its nodes,
    /// however many rows went by. Red-check: fold only for the answer.
    /// ```diff
    /// src/accessibility/bridge.rs
    /// -        if self.changed.len() >= self.whole.nodes.len() {
    /// -            self.fold();
    /// -        }
    /// ```
    #[test]
    fn an_answer_nobody_asks_for_stays_the_size_of_its_tree() {
        let list = |rows: std::ops::Range<u64>| {
            let mut list = Node::new(Role::List);
            list.set_children(rows.clone().map(NodeId).collect::<Vec<NodeId>>());
            let rows = rows.map(|row| (NodeId(row), Node::new(Role::ListItem)));
            std::iter::once((NodeId(1), list)).chain(rows).collect()
        };
        let mut answer = Answer::new(&TreeUpdate {
            nodes: list(10..20),
            ..tree("")
        });
        for first in 11..500 {
            answer.change(&TreeUpdate {
                nodes: list(first..first + 10),
                tree: None,
                ..tree("")
            });
            assert!(answer.whole.nodes.len() + answer.changed.len() <= 22);
        }
        assert_eq!(answer.into_tree().nodes.len(), 11);
    }

    /// The last screen reader leaves and another comes on the adapter's
    /// thread between the offer of a fragment and the adapter's taking it:
    /// the new placeholder is given an empty tree, and the whole tree that
    /// follows replaces it. Red-check: copy the fragment whatever the adapter
    /// holds.
    /// ```diff
    /// src/accessibility/bridge.rs
    /// -            (false, AdapterTree::Nothing | AdapterTree::Placeholder) => return empty_tree(),
    /// +            (false, AdapterTree::Nothing | AdapterTree::Placeholder) => {}
    /// ```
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
    /// ```diff
    /// src/accessibility/bridge.rs
    /// -        (offered && !inside).then_some(OfferedUpdate {
    /// +        (offered && !inside && self.is_active()).then_some(OfferedUpdate {
    /// ```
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
    /// ```diff
    /// src/accessibility/bridge.rs
    /// -        self.tell(false, previous, Some(adapter_tree));
    /// +        if previous == Attachment::Attached {
    /// +            self.tell(false, previous, Some(adapter_tree));
    /// +        }
    /// ```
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

    /// The bridge may hold a tree while assistive technology is attached and
    /// after an activation whose listener panicked, and holds none before any
    /// activation and after the last assistive technology left. Red-check:
    /// answer `is_active` (the half-taken activation reads as none).
    /// ```diff
    /// src/accessibility/bridge.rs
    /// -        self.attachment() == Attachment::Attached || holding.adapter_tree != AdapterTree::Nothing
    /// +        self.attachment() == Attachment::Attached
    /// ```
    #[test]
    fn a_half_taken_activation_may_hold_a_tree() {
        let shared = Arc::new(BridgeShared::new());
        assert!(!shared.may_hold_a_tree(), "before any activation");

        shared.set_activation_listener(Arc::new(|active| {
            assert!(
                !active,
                "the root's wake failed after it turned semantics on"
            );
        }));
        assert!(
            Activation(Arc::clone(&shared))
                .request_initial_tree()
                .is_none()
        );
        assert!(
            !shared.is_active(),
            "the panicked activation reads inactive"
        );
        assert!(shared.may_hold_a_tree(), "after the panicked activation");

        shared.deactivate();
        assert!(!shared.may_hold_a_tree(), "after the deactivation");

        shared.set_activation_listener(Arc::new(|_| {}));
        let _ = Activation(Arc::clone(&shared)).request_initial_tree();
        assert!(shared.is_active() && shared.may_hold_a_tree(), "attached");
    }

    /// An end whose `false` the root did not take in leaves the bridge as the
    /// end found it, after a half-taken activation as after an attached one,
    /// so the next end tells the root again. Red-check: put back only the
    /// attachment (what the bridge held is lost in both orders, and after the
    /// half-taken activation no end tells the root again).
    /// ```diff
    /// src/accessibility/bridge.rs
    /// -            holding.lock().adapter_tree = adapter_tree;
    /// +            let _ = (holding, adapter_tree);
    /// ```
    #[test]
    fn an_end_the_root_did_not_take_in_is_told_again() {
        use std::sync::atomic::AtomicBool;

        for half_taken in [true, false] {
            let shared = Arc::new(BridgeShared::new());
            let heard = Arc::new(CrossThreadMutex::new(Vec::new()));
            let refuses = Arc::new(AtomicBool::new(half_taken));
            let (log, refusing) = (Arc::clone(&heard), Arc::clone(&refuses));
            shared.set_activation_listener(Arc::new(move |active| {
                log.lock().push(active);
                assert!(
                    !refusing.load(Ordering::SeqCst),
                    "the root's wake failed after it took the change"
                );
            }));
            let _ = Activation(Arc::clone(&shared)).request_initial_tree();
            assert_eq!(shared.is_active(), !half_taken, "half-taken {half_taken}");

            let adapter_tree = shared.holding.lock().adapter_tree;
            refuses.store(true, Ordering::SeqCst);
            let unwound = flui_foundation::panic::catch(|| {
                shared.deactivate();
            });
            assert!(
                unwound.is_err(),
                "half-taken {half_taken}: the end panicked"
            );
            assert_eq!(
                shared.holding.lock().adapter_tree,
                adapter_tree,
                "half-taken {half_taken}: what the bridge held is back"
            );
            assert!(
                shared.may_hold_a_tree(),
                "half-taken {half_taken}: an end not taken in leaves the tree"
            );

            refuses.store(false, Ordering::SeqCst);
            shared.deactivate();
            assert!(
                !shared.may_hold_a_tree(),
                "half-taken {half_taken}: the second end took it"
            );
            assert_eq!(
                *heard.lock(),
                [true, false, false],
                "half-taken {half_taken}: the root was told again"
            );
        }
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
    /// answer, and once both ended no thread is left marked. Red-check: clear
    /// every mark as an activation ends, and the second's
    /// publish reaches the adapter while it is held.
    /// ```diff
    /// src/accessibility/bridge.rs
    /// -                activations.swap_remove(index);
    /// +                activations.clear();
    /// ```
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
