//! A configuration as the render tree holds it.

use flui_foundation::geometry::Size;
use flui_foundation::inspect::{Fields, Inspect};
use flui_foundation::panic::FirstPanic;
use flui_layer::TrackTime;

use super::memory::{Contribution, Draft, DueDraft, MemoryOf, Recall, Settled, Verdict};
use super::shown::{ChildPlace, ChildRecord, SliverLaid};
use super::{Children, Hooks, RenderConfig, Sampling, SubtreeAnchor};
use crate::RenderUpdateImpact;
use crate::pipeline::LocalRenderInvalidationHandle;

/// A render object, written as the struct it is configured with.
///
/// The tree holds it in a [`Mounted`], which is the
/// [`RenderObject`](crate::traits::RenderObject) of each protocol its kind of children allows.
#[diagnostic::on_unimplemented(
    message = "`{Self}` is not a render configuration with children",
    note = "implement `flui_rendering::layout::Render` for it, beside `#[derive(RenderConfig, Inspect)]`"
)]
pub trait Render: RenderConfig + Inspect + Sized + 'static {
    /// The kind of children the node has.
    type Children: Children;

    /// The optional behaviour the node adds.
    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE;
}

/// The node of a [`Render`] in the render tree.
///
/// Its configuration is read through [`configuration`](Self::configuration) and changes by
/// [`update`](Self::update) alone, so a change cannot leave out the mark it needs.
#[derive(Debug)]
pub struct Mounted<T: Render> {
    configuration: T,
    /// The node, from its insertion to its removal.
    node: Option<LocalRenderInvalidationHandle>,
    child: <T::Children as Children>::Record,
    /// What its last layout left for the hooks, by `#[keeps(..)]`.
    left: T::Left,
    /// What the configuration `#[remembers(..)]`, and the draft of its last layout.
    recall: T::Recall,
}

impl<T: Render> Mounted<T> {
    /// A node of `configuration`, to be inserted into a render tree.
    #[must_use]
    pub fn new(configuration: T) -> Self {
        Self {
            configuration,
            node: None,
            child: <T::Children as Children>::Record::EMPTY,
            left: T::Left::default(),
            recall: T::Recall::default(),
        }
    }

    /// The configuration the node shows.
    #[must_use]
    pub const fn configuration(&self) -> &T {
        &self.configuration
    }

    /// Takes over what differs in `next`, and answers the work the change needs.
    ///
    /// The replaced values are left in `next`. Their `Drop` is user code: drop `next` once the
    /// render tree is no longer borrowed and the impact is applied.
    pub fn update(&mut self, next: &mut T) -> RenderUpdateImpact {
        let from = self.node.as_ref().and_then(|_| self.anchor().cloned());
        // A comparison is user code. One that panics has taken over some fields and told of none:
        // the node is due everything, by the name and the sources its configuration holds by then.
        let mut failure = FirstPanic::new();
        let judged = failure.contain(|| self.configuration.update(next));
        let mut impact =
            judged.unwrap_or(RenderUpdateImpact::LAYOUT | RenderUpdateImpact::SEMANTICS);
        if let Some(node) = &self.node {
            SubtreeAnchor::hand_over(from.as_ref(), self.anchor(), node.id());
        }
        // The draft that waits may name a listener the update has replaced.
        if self.recall.void_draft() {
            impact |= RenderUpdateImpact::LAYOUT;
        }
        self.listen(impact, failure)
    }

    /// Where the last layout placed the child.
    pub(super) fn child_place(&self) -> ChildPlace {
        self.child.place()
    }

    /// What the last layout of a sliver was given and gave, where its hooks read it.
    pub(super) fn laid(&self) -> Option<&SliverLaid> {
        self.child.laid()
    }

    /// Whether its hooks read a layout that has not ended.
    pub(super) fn is_awaiting_layout(&self) -> bool {
        self.child.is_awaited()
    }

    /// A layout begins, and until it ends nothing says what it leaves.
    pub(super) fn begin_layout(&mut self) {
        self.child.begin();
    }

    /// A layout of `size` ended with the child at `place`, or the children in those bounds.
    pub(super) fn end_layout(&mut self, place: ChildPlace, size: Size) {
        self.child.commit(place, size);
    }

    /// The layout of a sliver ended with `laid`.
    pub(super) fn end_sliver_layout(&mut self, laid: SliverLaid) {
        self.child.commit_sliver(laid);
    }

    pub(super) const fn left(&self) -> &T::Left {
        &self.left
    }

    /// Shows what the layout that has ended left for the hooks. What it replaces is dropped last, with
    /// the node complete.
    pub(super) fn show(&mut self, left: T::Left) {
        let _before = std::mem::replace(&mut self.left, left);
    }

    /// Hands over what the layout that has ended measured for others. A node in no tree has none.
    pub(super) fn contribute(&self, contribution: Option<Contribution>) {
        if let (Some(contribution), Some(node)) = (contribution, &self.node) {
            contribution(node.id());
        }
    }

    pub(super) fn memory(&self) -> &MemoryOf<T> {
        self.recall.memory()
    }

    /// Keeps what a layout left, in place of what the one before it did.
    pub(super) fn leave(&mut self, draft: Draft<MemoryOf<T>>) {
        if self.recall.leave(draft)
            && let Some(node) = &self.node
        {
            node.note_draft();
        }
    }

    pub(super) fn take_draft(&mut self) -> Option<DueDraft> {
        self.recall.take_draft()
    }

    pub(super) fn settle_draft(&mut self, draft: DueDraft, verdict: Verdict) -> Option<Settled> {
        self.recall.settle(draft, verdict)
    }

    pub(super) fn inspect_memory(&self, out: &mut Fields<'_>) {
        self.recall.inspect(out);
    }

    /// Names the inserted node to whoever its configuration says, and listens to its sources.
    pub(super) fn mount(&mut self, node: LocalRenderInvalidationHandle) {
        if let Some(anchor) = self.anchor() {
            anchor.publish(node.id());
        }
        if self.recall.arrive() {
            node.note_draft();
        }
        // What it had asked for went with the tree it left.
        let has_asked = self.recall.has_asked();
        self.node = Some(node);
        let impact = self.listen(RenderUpdateImpact::NONE, FirstPanic::new());
        self.mark(impact);
        if has_asked && let Some(node) = &self.node {
            // The node is in the tree by now, so its mark is taken.
            let _ = node.request_rerun();
        }
    }

    /// Takes back the name of the node that leaves the tree, and ends its subscriptions.
    pub(super) fn unmount(&mut self) {
        if let Some(node) = self.node.take()
            && let Some(anchor) = self.anchor()
        {
            anchor.withdraw(node.id());
        }
        // A withdrawal runs code of the source: one that panics leaves no other in place.
        let mut failure = FirstPanic::new();
        self.configuration
            .visit_watched(&mut |field| field.silence(&mut failure));
        failure.resume();
    }

    /// Reads the animations of its configuration, and answers what their changes mark.
    pub(super) fn sample(&mut self, sampling: &mut Sampling) -> RenderUpdateImpact {
        let mut impact = RenderUpdateImpact::NONE;
        self.configuration
            .visit_watched(&mut |field| impact |= field.sample(sampling));
        impact
    }

    /// Leaves out each track of its configuration drawn to its end at `at`, and answers what that
    /// marks.
    pub(super) fn settle(&mut self, at: TrackTime) -> RenderUpdateImpact {
        // Settled between frames, so a layout is still to come.
        let mut sampling = Sampling::before_layout();
        let mut impact = RenderUpdateImpact::NONE;
        self.configuration
            .visit_watched(&mut |field| impact |= field.settle(at, &mut sampling));
        if sampling.failure.is_held() {
            // The answer is lost in the unwind, and what it marks has changed already.
            sampling.failure.contain(|| self.mark(impact));
        }
        sampling.finish();
        impact
    }

    /// Listens, while the node is mounted, to each source of its configuration it does not hear,
    /// and answers `owed` with what the values read by that mark.
    ///
    /// Listening runs code of the source: one that panics keeps no other unheard. Where `failure`
    /// holds a panic by the end, the marks, lost with the answer, are made before it goes on.
    fn listen(&mut self, owed: RenderUpdateImpact, mut failure: FirstPanic) -> RenderUpdateImpact {
        let mut impact = owed;
        if let Some(node) = &self.node {
            self.configuration.visit_watched(&mut |field| {
                if let Some(read) = failure.contain(|| field.listen(node)) {
                    impact |= read;
                }
            });
            if failure.is_held() {
                failure.contain(|| self.mark(impact));
            }
        }
        failure.resume();
        impact
    }

    fn mark(&self, impact: RenderUpdateImpact) {
        if let Some(node) = &self.node {
            // A node that left the tree refuses the mark, and shows nothing.
            let _ = node.request_update(impact);
        }
    }

    fn anchor(&self) -> Option<&SubtreeAnchor> {
        T::HOOKS
            .identity
            .and_then(|identity| identity(&self.configuration))
    }
}

impl<T: Render> Inspect for Mounted<T> {
    fn kind(&self) -> &'static str {
        self.configuration.kind()
    }

    fn kind_args(&self, args: &mut dyn FnMut(&'static str)) {
        self.configuration.kind_args(args);
    }

    fn inspect(&self, out: &mut Fields<'_>) {
        self.configuration.inspect(out);
    }
}
